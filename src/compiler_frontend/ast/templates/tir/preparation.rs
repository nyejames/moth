//! WHAT: prepares one exact TIR view into exclusive Foldable, Runtime, or SlotInsertHelper facts.
//! WHY: this is the sole final-value semantic owner; folding emits values and
//!      handoff owns runtime materialization after consuming the prepared result.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::const_execution::ConstFunctionExecutable;
use crate::compiler_frontend::ast::const_values::required_calls::has_required_call;
use crate::compiler_frontend::ast::const_values::store::{ConstValuePayload, ConstValueStore};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{TemplateConstValueKind, TemplateType};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    AuthoredBindingTest, BindingTest, binding_projection,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader, collect_pattern_capture_binding_paths,
    loop_body_const_evaluation_bindings,
};
use crate::compiler_frontend::ast::templates::tir::expression_constness::{
    ConstExpressionLane, classify_expression_const_evaluable_with_nested_template,
    const_conditional_loop_condition_value, effective_branch_selector_for_view,
    effective_loop_header_for_view,
};
use crate::compiler_frontend::ast::templates::tir::ids::{
    TemplateIrId, TemplateIrNodeId, TemplateSlotPlanId,
};
use crate::compiler_frontend::ast::templates::tir::node::TemplateIrNodeKind;
use crate::compiler_frontend::ast::templates::tir::overlays::{
    TemplateViewContext, TirSlotResolutionKind,
};
use crate::compiler_frontend::ast::templates::tir::refs::TemplateTirReference;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;

use crate::compiler_frontend::ast::templates::tir::view::{
    TemplateTirPhase, TirView, TirViewIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    InvalidTemplateStructureReason, SlotLoopOperation,
};
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;

use rustc_hash::{FxHashMap, FxHashSet};

type PreparationNodeKey = (TemplateIrNodeId, TirViewIdentity);
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum RuntimeTemplateReason {
    RuntimeSlotPlan,
    SlotResolution,
    SlotContribution,
    RuntimeSlotSite,
    AggregateOutput,
    RuntimeExpression,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TemplatePreparationMode {
    Value,
    ConstRequired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TemplatePreparationFacts {
    pub(crate) is_const_evaluable_shape: bool,
    /// Early folding would erase a const consumer's obligation: checking
    /// discarded argument eligibility or rejecting a const-only loop violation.
    /// Executable-aware value preparation can settle the former before selection.
    pub(crate) needs_const_validation: bool,
    pub(crate) has_retained_numeric_intakes: bool,
    pub(crate) has_unfilled_slot_occurrences: bool,
    pub(crate) has_open_slots: bool,
    /// True when nested `in` contributions remain unconsumed in this exact view.
    ///
    /// A standalone root helper is represented by `final_value_kind` and `outcome` instead. This
    /// fact gates the runtime control-flow scan for nested contributions only.
    pub(crate) has_escaped_insert_helpers: bool,
    pub(crate) final_value_kind: TemplateConstValueKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TemplatePreparationOutcome {
    Foldable,
    Runtime(RuntimeTemplateReason),
    SlotInsertHelper,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TemplatePreparation {
    pub(crate) identity: TirViewIdentity,
    pub(crate) facts: TemplatePreparationFacts,
    pub(crate) outcome: TemplatePreparationOutcome,
}

impl TemplatePreparation {
    pub(crate) fn stored_template_kind(
        &self,
    ) -> Option<crate::compiler_frontend::ast::templates::template::StoredTemplateKind> {
        use crate::compiler_frontend::ast::templates::template::StoredTemplateKind;
        if self.outcome == TemplatePreparationOutcome::SlotInsertHelper {
            Some(StoredTemplateKind::Insert)
        } else if self.facts.has_open_slots {
            Some(StoredTemplateKind::OpenWrapper)
        } else {
            None
        }
    }
}

/// Refreshes a parser-owned generic template kind from complete preparation facts.
///
/// Structural helper kinds (`in`, `from`, `if from`) keep their parser-assigned identity: an
/// enclosing body owns their resolution, and finalization rejects a surviving `in` helper before
/// HIR.
pub(crate) fn refresh_kind_from_preparation(
    kind: &mut TemplateType,
    facts: &TemplatePreparationFacts,
) {
    if matches!(
        *kind,
        TemplateType::SlotInsert(_) | TemplateType::SlotDefinition(_) | TemplateType::Supplied(_)
    ) {
        return;
    }

    *kind = if facts.is_const_evaluable_shape && !facts.has_escaped_insert_helpers {
        TemplateType::String
    } else {
        TemplateType::StringFunction
    };
}

/// Mutable state for the one exhaustive preparation traversal.
struct PreparationWalk<'scope> {
    // Path sets: membership-only (insert on entry, remove on exit), never iterated, probed for
    // every node. Fx hashing keeps that per-node probe cheap; iteration order never reaches output.
    visiting_templates: FxHashSet<TirViewIdentity>,
    visiting_nodes: FxHashSet<PreparationNodeKey>,
    prepared_sources: FxHashMap<TemplateIrNodeId, PreparationFacts>,
    // Only slot-loop captures must survive publication as direct reads. Ordinary
    // loop bindings can still participate in executable expressions.
    slot_captures: Vec<SlotCapture>,
    runtime_reason: Option<RuntimeTemplateReason>,
    has_retained_numeric_intakes: bool,
    needs_const_validation: bool,
    mode: TemplatePreparationMode,
    const_diagnostic: Option<DiagnosticDraft>,
    source_scope: Option<&'scope ScopeContext>,
    external_package_registry: Option<&'scope ExternalPackageRegistry>,
    expressions: &'scope AstExpressionBuilder,
    const_values: &'scope ConstValueStore,
    prepared_const_executables: Option<&'scope FxHashMap<PathId, ConstFunctionExecutable>>,
}

/// A lexical binding which only a published slot pattern can supply.
#[derive(Clone, Copy)]
struct SlotCapture {
    path: PathId,
    header: Option<SourceSpan>,
    /// A value predicate's item or present capture: a slot's captured value, which a direct
    /// test may select on.
    from_predicate: bool,
}

#[derive(Clone, Copy, Default)]
struct PreparationFacts {
    const_evaluable: bool,
    has_unresolved_slots: bool,
    /// Occurrences with neither a routed value nor a default in this exact view.
    has_unfilled_slots: bool,
    has_slot_insertions: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct PreparationTraversalRole {
    presence_only: bool,
    in_aggregate_wrapper: bool,
    active_slot_plan: Option<TemplateSlotPlanId>,
}

impl PreparationFacts {
    fn const_value() -> Self {
        Self {
            const_evaluable: true,
            ..Self::default()
        }
    }

    fn merge(&mut self, other: Self) {
        self.const_evaluable &= other.const_evaluable;
        self.has_unresolved_slots |= other.has_unresolved_slots;
        self.has_unfilled_slots |= other.has_unfilled_slots;
        self.has_slot_insertions |= other.has_slot_insertions;
    }
}

impl<'scope> PreparationWalk<'scope> {
    fn new(
        mode: TemplatePreparationMode,
        source_scope: Option<&'scope ScopeContext>,
        external_package_registry: Option<&'scope ExternalPackageRegistry>,
        expressions: &'scope AstExpressionBuilder,
        const_values: &'scope ConstValueStore,
        prepared_const_executables: Option<&'scope FxHashMap<PathId, ConstFunctionExecutable>>,
    ) -> Self {
        Self {
            visiting_templates: FxHashSet::default(),
            visiting_nodes: FxHashSet::default(),
            prepared_sources: FxHashMap::default(),
            // A nested value may fold away a guard-only argument before its
            // parent loop is assembled. Check those uses in the lexical scope.
            slot_captures: source_scope
                .into_iter()
                .flat_map(ScopeContext::template_loop_bindings)
                .filter(|(_, slot_header)| slot_header.is_some())
                .map(|(path, header)| SlotCapture {
                    path,
                    header,
                    from_predicate: false,
                })
                .collect(),
            runtime_reason: None,
            has_retained_numeric_intakes: false,
            needs_const_validation: false,
            mode,
            const_diagnostic: None,
            source_scope,
            external_package_registry,
            expressions,
            const_values,
            prepared_const_executables,
        }
    }

    /// A parsed template checks the declaring file's visibility. A prepared body already
    /// resolved its references there and can execute under a different caller's scope.
    fn source_constant_operand(&self) -> impl Fn(PathId) -> bool + use<'scope> {
        let scope = self.source_scope;
        let constants = self.const_values;
        let prepared_body = self.prepared_const_executables.is_some();
        move |path| {
            scope.is_some_and(|scope| {
                if prepared_body {
                    scope
                        .prepared_module_constant_value(&path, constants)
                        .is_some()
                } else {
                    scope
                        .resolved_module_constant_value(&path, constants)
                        .is_some()
                }
            })
        }
    }

    fn record_runtime(&mut self, reason: RuntimeTemplateReason) {
        if self.runtime_reason.is_none() {
            self.runtime_reason = Some(reason);
        }
    }

    fn record_const_diagnostic(&mut self, diagnostic: DiagnosticDraft) {
        if self.const_diagnostic.is_none() {
            self.const_diagnostic = Some(diagnostic);
        }
    }
}

/// The scope facts one preparation consults.
///
/// WHAT: a module view owns its external-package registry; a parser-owned view names the registry
///       directly because it has no module scope.
/// WHY: preparation always needs both the module scope and the registry that classifies registered
///      external constant calls. Pairing them in one value stops a caller passing a registry that
///      does not belong to its scope.
#[derive(Clone, Copy)]
enum PreparationScope<'a> {
    Module(&'a ScopeContext),
    Registry(Option<&'a ExternalPackageRegistry>),
}

impl<'a> PreparationScope<'a> {
    fn module(self) -> Option<&'a ScopeContext> {
        match self {
            Self::Module(scope) => Some(scope),
            Self::Registry(_) => None,
        }
    }

    fn registry(self) -> Option<&'a ExternalPackageRegistry> {
        match self {
            Self::Module(scope) => Some(&scope.external_package_registry),
            Self::Registry(registry) => registry,
        }
    }
}

/// Prepares one exact TIR view into its exclusive preparation facts.
///
/// The registry is the package owner consulted for registered external constant calls, so
/// classification and folding agree on which calls are compile-time evaluable.
pub(crate) fn prepare_tir_view(
    view: &TirView<'_>,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    mode: TemplatePreparationMode,
    external_package_registry: Option<&ExternalPackageRegistry>,
) -> Result<TemplatePreparation, TemplateError> {
    prepare_tir_view_in_scope(
        view,
        expressions,
        const_values,
        mode,
        PreparationScope::Registry(external_package_registry),
        &[],
        None,
    )
}

/// Prepares a parser-owned view with access to the scope's visible resolved constants.
pub(crate) fn prepare_tir_view_with_source_scope(
    view: &TirView<'_>,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    mode: TemplatePreparationMode,
    source_scope: &ScopeContext,
) -> Result<TemplatePreparation, TemplateError> {
    prepare_tir_view_with_source_scope_and_bindings(
        view,
        expressions,
        const_values,
        mode,
        source_scope,
        &[],
        None,
    )
}

/// The executor supplies live binding paths and prepared callees. Ordinary
/// argument classification can borrow the same registry without live bindings.
/// Required declarations and discarded payloads can validate a typed call
/// before its executable exists. Only selected execution invokes the callee.
pub(crate) fn prepare_tir_view_with_source_scope_and_bindings(
    view: &TirView<'_>,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    mode: TemplatePreparationMode,
    source_scope: &ScopeContext,
    const_bound_paths: &[PathId],
    prepared_const_executables: Option<&FxHashMap<PathId, ConstFunctionExecutable>>,
) -> Result<TemplatePreparation, TemplateError> {
    prepare_tir_view_in_scope(
        view,
        expressions,
        const_values,
        mode,
        PreparationScope::Module(source_scope),
        const_bound_paths,
        prepared_const_executables,
    )
}

fn prepare_tir_view_in_scope(
    view: &TirView<'_>,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    mode: TemplatePreparationMode,
    scope: PreparationScope<'_>,
    const_bound_paths: &[PathId],
    prepared_const_executables: Option<&FxHashMap<PathId, ConstFunctionExecutable>>,
) -> Result<TemplatePreparation, TemplateError> {
    if !view.phase().is_at_least(TemplateTirPhase::Composed) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "TIR preparation requires Composed-or-later TIR, but root {} is at phase {}.",
                view.root_ref(),
                view.phase()
            ),
        )
        .into());
    }

    increment_ast_counter(AstCounter::TirPreparationAttempts);
    let mut walk = PreparationWalk::new(
        mode,
        scope.module(),
        scope.registry(),
        expressions,
        const_values,
        prepared_const_executables,
    );
    let facts = walk.walk_template(
        view.root_ref(),
        view,
        const_bound_paths,
        // A template argument can be prepared independently before the
        // enclosing application walks its discarded payload.
        PreparationTraversalRole {
            presence_only: mode == TemplatePreparationMode::ConstRequired
                && walk
                    .source_scope
                    .is_some_and(ScopeContext::in_discarded_payload),
            ..PreparationTraversalRole::default()
        },
    )?;
    if let Some(diagnostic) = walk.const_diagnostic {
        return Err(TemplateError::Diagnostic(diagnostic));
    }
    let template = view
        .store()
        .get_template(view.root_ref())
        .ok_or_else(|| missing_template_error(view.root_ref()))?;

    // A helper keeps its key even when its payload needs runtime evaluation.
    let slot_insert = matches!(template.kind, TemplateType::SlotInsert(_));
    let const_evaluable_helper = slot_insert && facts.const_evaluable;
    let value_mode_helper = slot_insert && matches!(mode, TemplatePreparationMode::Value);
    // A structural directive is never a compile-time value. A const-evaluable standalone helper
    // was already classified above; every other structural shape is non-const.
    let not_a_const_value = !facts.const_evaluable
        || matches!(
            template.kind,
            TemplateType::SlotInsert(_) | TemplateType::SlotDefinition(_)
        );

    let const_value_kind = if const_evaluable_helper {
        TemplateConstValueKind::SlotInsertHelper
    } else if not_a_const_value {
        TemplateConstValueKind::NonConst
    } else if facts.has_unresolved_slots {
        TemplateConstValueKind::WrapperTemplate
    } else if facts.has_slot_insertions {
        TemplateConstValueKind::NonConst
    } else {
        TemplateConstValueKind::RenderableString
    };

    let outcome = match const_value_kind {
        TemplateConstValueKind::SlotInsertHelper => TemplatePreparationOutcome::SlotInsertHelper,
        TemplateConstValueKind::RenderableString | TemplateConstValueKind::WrapperTemplate => {
            if let Some(reason) = walk.runtime_reason
                && !matches!(reason, RuntimeTemplateReason::SlotResolution)
            {
                TemplatePreparationOutcome::Runtime(reason)
            } else {
                TemplatePreparationOutcome::Foldable
            }
        }
        TemplateConstValueKind::NonConst => {
            if value_mode_helper {
                TemplatePreparationOutcome::SlotInsertHelper
            } else {
                TemplatePreparationOutcome::Runtime(if facts.has_slot_insertions {
                    RuntimeTemplateReason::SlotContribution
                } else {
                    walk.runtime_reason
                        .unwrap_or(RuntimeTemplateReason::RuntimeExpression)
                })
            }
        }
    };

    Ok(TemplatePreparation {
        identity: view.identity(),
        facts: TemplatePreparationFacts {
            is_const_evaluable_shape: facts.const_evaluable,
            needs_const_validation: walk.needs_const_validation,
            has_retained_numeric_intakes: walk.has_retained_numeric_intakes,
            has_unfilled_slot_occurrences: facts.has_unfilled_slots,
            has_open_slots: facts.has_unresolved_slots,
            // Standalone root helpers are represented by the final kind and outcome above.
            // This fact reports only unconsumed nested contributions.
            has_escaped_insert_helpers: facts.has_slot_insertions,
            final_value_kind: const_value_kind,
        },
        outcome,
    })
}

impl PreparationWalk<'_> {
    fn checks_const_payloads(&self) -> bool {
        self.mode == TemplatePreparationMode::ConstRequired
            || self.prepared_const_executables.is_some()
    }

    fn walk_template(
        &mut self,
        template_id: TemplateIrId,
        view: &TirView<'_>,
        loop_binding_paths: &[PathId],
        role: PreparationTraversalRole,
    ) -> Result<PreparationFacts, TemplateError> {
        let traversal_key = view.identity();
        if !self.visiting_templates.insert(traversal_key) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR preparation: exact view {traversal_key:?} re-entered while still active."
                ),
            )
            .into());
        }
        let result = (|| {
            let store = view.store();
            let (root, kind, runtime_slot_plan) = store
                .get_template(template_id)
                .map(|template| {
                    (
                        template.root,
                        template.kind.clone(),
                        template.runtime_slot_plan,
                    )
                })
                .ok_or_else(|| missing_template_error(template_id))?;

            self.validate_template_identity(template_id, root, view)?;
            let mut node_role = role;
            let runtime_slot_plan_facts = if let Some(slot_plan_id) = runtime_slot_plan {
                node_role.active_slot_plan = Some(slot_plan_id);
                let facts = self.walk_slot_plan(slot_plan_id, view, &node_role)?;
                self.record_runtime(RuntimeTemplateReason::RuntimeSlotPlan);
                facts
            } else {
                PreparationFacts::const_value()
            };
            // An absent guard can erase the last rendered occurrence of a
            // consumed argument. Prepare its source before replay so value
            // preparation cannot fold past a pending call in that argument.
            let sources = store.retained_slot_sources(template_id);
            let mut facts = runtime_slot_plan_facts;
            for &source in sources {
                let source_facts = self.walk_node(source, view, loop_binding_paths, &node_role)?;
                // Consumption requires a valid value even when a surrounding
                // guard removes every replay. Only a surviving occurrence
                // contributes open slots and guards to the resulting pattern.
                facts.const_evaluable &= source_facts.const_evaluable;
                self.prepared_sources.insert(source, source_facts);
            }
            facts.merge(self.walk_node(root, view, loop_binding_paths, &node_role)?);
            // An authored guard may have no executable node after publication.
            // It still keeps the result open until its receiving application.
            if node_role.active_slot_plan.is_none()
                && let Some(events) = store.slot_declarations(template_id)
            {
                facts.has_unresolved_slots = true;
                facts.has_unfilled_slots |= events
                    .iter()
                    .any(|event| matches!(event, super::TirSlotDeclaration::Guard { .. }));
            }
            for source in sources {
                self.prepared_sources.remove(source);
            }
            // A presence-only argument never renders, but a fixed receiver
            // inside it can still depend on a retained numeric operand. Keep
            // that obligation without making the result runtime-dependent.
            let payloads = store.presence_only_payloads(template_id);
            if !payloads.is_empty() {
                let check_const = self.checks_const_payloads();
                self.needs_const_validation |= !check_const;
                let runtime_reason = self.runtime_reason;
                let validation = PreparationTraversalRole {
                    presence_only: true,
                    ..node_role
                };
                for &payload in payloads {
                    let payload_facts =
                        self.walk_node(payload, view, loop_binding_paths, &validation)?;
                    if check_const {
                        facts.const_evaluable &= payload_facts.const_evaluable;
                    }
                }
                self.runtime_reason = runtime_reason;
            }
            if matches!(
                kind,
                crate::compiler_frontend::ast::templates::template::TemplateType::SlotInsert(_)
            ) {
                self.record_runtime(RuntimeTemplateReason::SlotContribution);
            }

            Ok(facts)
        })();
        self.visiting_templates.remove(&traversal_key);
        result
    }

    fn validate_template_identity(
        &self,
        template_id: TemplateIrId,
        root_node_id: TemplateIrNodeId,
        view: &TirView<'_>,
    ) -> Result<(), InfrastructureFailure> {
        if view.root_ref() != template_id {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR preparation: view root {} does not match walked template {}.",
                    view.root_ref(),
                    template_id
                ),
            ));
        }
        let view_template = view.root_template()?;
        if view_template.root != root_node_id {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR preparation: view root {} does not match supplied template root node {}.",
                    view.root_ref(),
                    root_node_id
                ),
            ));
        }
        validate_view_context_dimensions(view)?;
        Ok(())
    }

    fn walk_node(
        &mut self,
        node_id: TemplateIrNodeId,
        view: &TirView<'_>,
        loop_binding_paths: &[PathId],
        role: &PreparationTraversalRole,
    ) -> Result<PreparationFacts, TemplateError> {
        increment_ast_counter(AstCounter::TirPreparationNodesVisited);
        let traversal_key = (node_id, view.identity());
        if !self.visiting_nodes.insert(traversal_key) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR preparation: node {} is recursively referenced directly.",
                    node_id
                ),
            )
            .into());
        }
        let result = (|| {
            let node = view
                .effective_node(node_id)
                .map_err(|_| missing_node_error(node_id))?;
            if node.ordered_slot_capture.is_some()
                && let Some(facts) = self.prepared_sources.get(&node_id)
            {
                return Ok(*facts);
            }

            match &node.kind {
                TemplateIrNodeKind::Sequence { children } => {
                    let mut facts = PreparationFacts::const_value();
                    for child in children {
                        facts.merge(self.walk_node(*child, view, loop_binding_paths, role)?);
                    }
                    Ok(facts)
                }

                TemplateIrNodeKind::ChildTemplate { reference } => {
                    let mut facts = PreparationFacts::const_value();
                    let child_template_id = reference.root;
                    let child_view = view.structural_child(*reference)?;
                    // Expansion closes the applied receiver's defaults. A new
                    // occurrence inside a stored text row still accepts fills,
                    // even when it also declares a fallback.
                    facts.merge(self.walk_template(
                        child_template_id,
                        &child_view,
                        loop_binding_paths,
                        *role,
                    )?);
                    if view
                        .store()
                        .get_template(child_template_id)
                        .is_some_and(|template| {
                            matches!(template.kind, TemplateType::SlotInsert(_))
                        })
                    {
                        facts.has_slot_insertions = true;
                    }
                    Ok(facts)
                }

                TemplateIrNodeKind::SuppliedGuard { body, .. } => {
                    let mut facts = self.walk_node(*body, view, loop_binding_paths, role)?;
                    facts.has_unresolved_slots = true;
                    facts.has_unfilled_slots = true;
                    Ok(facts)
                }

                TemplateIrNodeKind::Slot { placeholder } => {
                    let mut facts = PreparationFacts::const_value();
                    let slot_resolution =
                        view.effective_slot_resolution(placeholder.occurrence_id)?;
                    // Closed occurrences and explicit resolutions no longer accept contributions.
                    facts.has_unresolved_slots = !placeholder.closed && slot_resolution.is_none();
                    if slot_resolution.is_none() && placeholder.default.is_none() {
                        facts.has_unfilled_slots = true;
                    }
                    if let Some(resolution) = &slot_resolution
                        && let TirSlotResolutionKind::Resolved { sources } = &resolution.kind
                    {
                        for source in sources {
                            let source_view = view.resolved_slot_source(*source)?;
                            facts.merge(self.walk_template(
                                *source,
                                &source_view,
                                loop_binding_paths,
                                *role,
                            )?);
                        }
                    }
                    if view.context().slot_resolution.is_none() && placeholder.default.is_none() {
                        // A defaulted occurrence with no routing overlay is a foldable
                        // compile-time fallback, not unresolved runtime work.
                        self.record_runtime(RuntimeTemplateReason::SlotResolution);
                    }
                    Ok(facts)
                }
                TemplateIrNodeKind::InsertContribution { template } => {
                    let helper_view = view.structural_helper(*template)?;
                    let mut facts =
                        self.walk_template(*template, &helper_view, loop_binding_paths, *role)?;
                    facts.has_slot_insertions = true;
                    self.record_runtime(RuntimeTemplateReason::SlotContribution);
                    Ok(facts)
                }
                TemplateIrNodeKind::Conditional {
                    selector,
                    selector_site_id,
                    body,
                } => {
                    let mut facts = PreparationFacts::const_value();
                    let effective_selector_override = effective_branch_selector_for_view(
                        view,
                        self.expressions,
                        selector,
                        *selector_site_id,
                    )?;
                    let effective_selector =
                        effective_selector_override.as_ref().unwrap_or(selector);
                    let tested = if self.slot_captures.is_empty() {
                        None
                    } else {
                        effective_selector
                            .binding_test(
                                effective_selector.condition_expression(),
                                self.expressions,
                                self.const_values,
                            )?
                            .filter(|(read, _)| {
                                self.slot_captures
                                    .iter()
                                    .rev()
                                    .any(|capture| capture.path == read.subject)
                            })
                    };
                    // A value predicate's capture admits direct tests only. A loop item and its
                    // fields admit a Boolean read and the optional read that interpolates them.
                    let tested = match tested {
                        Some((read, test)) => {
                            let admitted = if self.is_predicate_capture(read.subject) {
                                read.fields.is_empty()
                            } else {
                                matches!(test, BindingTest::Is(_))
                                    || self.selects_only_payload(view, *body, &test)?
                            };
                            admitted.then_some(test)
                        }
                        None => None,
                    };
                    if tested.is_none() {
                        self.validate_slot_operation(
                            view,
                            effective_selector.condition_expression(),
                            Some(SlotLoopOperation::Condition),
                        )?;
                    }
                    let (body_binding_paths, selector_const, selector_facts) = self
                        .const_required_branch_selector(
                            view,
                            effective_selector,
                            node.span,
                            loop_binding_paths,
                            role,
                        )?;
                    facts.merge(selector_facts);
                    if !selector_const {
                        facts.const_evaluable = false;
                        self.record_runtime(RuntimeTemplateReason::RuntimeExpression);
                    }
                    let inherited = self.slot_captures.len();
                    if let Some(BindingTest::Present((path, _))) = tested {
                        self.slot_captures.push(SlotCapture {
                            path,
                            header: node.span,
                            from_predicate: true,
                        });
                    }
                    let body_facts = self.walk_node(*body, view, &body_binding_paths, role)?;
                    self.slot_captures.truncate(inherited);
                    if !body_facts.const_evaluable {
                        self.record_runtime(RuntimeTemplateReason::RuntimeExpression);
                        if matches!(self.mode, TemplatePreparationMode::ConstRequired) {
                            self.record_const_diagnostic(templates::invalid_template_structure(
                                InvalidTemplateStructureReason::TemplateIfBranchNotConst,
                                node.span,
                            ));
                        }
                    }
                    facts.merge(body_facts);
                    Ok(facts)
                }
                TemplateIrNodeKind::Loop {
                    header,
                    header_sites,
                    slot_source,
                    body,
                    aggregate_wrapper,
                    ..
                } => {
                    let mut facts = PreparationFacts::const_value();
                    if let Some(slot_source) = slot_source {
                        facts.merge(self.walk_node(
                            slot_source.source,
                            view,
                            loop_binding_paths,
                            role,
                        )?);
                    }
                    let effective_header_override = effective_loop_header_for_view(
                        view,
                        self.expressions,
                        header,
                        *header_sites,
                    )?;
                    let effective_header = effective_header_override.as_ref().unwrap_or(header);
                    facts.merge(self.walk_loop_header(
                        view,
                        effective_header,
                        node.span,
                        loop_binding_paths,
                        role,
                    )?);
                    let body_binding_paths =
                        loop_body_const_evaluation_bindings(effective_header, loop_binding_paths);
                    let inherited = self.slot_captures.len();
                    if let Some(slot_source) = slot_source {
                        self.slot_captures.extend(
                            body_binding_paths[loop_binding_paths.len()..]
                                .iter()
                                .map(|&path| SlotCapture {
                                    path,
                                    header: node.span,
                                    from_predicate: slot_source.value_lane,
                                }),
                        );
                    }
                    let body_facts = self.walk_node(*body, view, &body_binding_paths, role)?;
                    self.slot_captures.truncate(inherited);
                    if !body_facts.const_evaluable
                        && matches!(self.mode, TemplatePreparationMode::ConstRequired)
                    {
                        self.record_const_diagnostic(templates::invalid_template_structure(
                            InvalidTemplateStructureReason::TemplateLoopBodyNotConst,
                            node.span,
                        ));
                    }
                    facts.merge(body_facts);
                    if let Some(aggregate_wrapper) = aggregate_wrapper {
                        let aggregate_role = PreparationTraversalRole {
                            in_aggregate_wrapper: true,
                            ..*role
                        };
                        facts.merge(self.walk_node(
                            *aggregate_wrapper,
                            view,
                            loop_binding_paths,
                            &aggregate_role,
                        )?);
                    }
                    Ok(facts)
                }
                TemplateIrNodeKind::RuntimeSlotSite { plan, site } => {
                    self.validate_runtime_slot_site(*plan, *site, view, role)?;
                    // A marker may be in a descendant view. Only its owner walks the plan roots.
                    let facts = PreparationFacts::default();
                    self.record_runtime(RuntimeTemplateReason::RuntimeSlotSite);
                    Ok(facts)
                }
                TemplateIrNodeKind::RuntimeSlotContributionSource { plan, source } => {
                    self.validate_contribution_source_marker(*plan, *source, view, role)?;
                    let facts = PreparationFacts::default();
                    self.record_runtime(RuntimeTemplateReason::RuntimeSlotSite);
                    Ok(facts)
                }
                TemplateIrNodeKind::DynamicExpression {
                    expression,
                    site_id,
                    ..
                } => {
                    let effective_expression = view
                        .effective_expression_for_site(self.expressions, *site_id)?
                        .map(ExpressionView::id)
                        .unwrap_or(*expression);
                    self.validate_slot_operation(view, effective_expression, None)?;
                    self.walk_expression(view, effective_expression, loop_binding_paths, role)
                }

                TemplateIrNodeKind::Text { .. } => Ok(PreparationFacts::const_value()),
                TemplateIrNodeKind::AggregateOutput => {
                    if role.in_aggregate_wrapper {
                        Ok(PreparationFacts::const_value())
                    } else {
                        let facts = PreparationFacts::default();
                        self.record_runtime(RuntimeTemplateReason::AggregateOutput);
                        Ok(facts)
                    }
                }
                // A retained position holds no value yet: body-root completion installs the
                // selected numeric value, so preparation must treat it as runtime rather than
                // reading a payload that does not exist. A pending numeric value is a runtime
                // body-local, so a const-required template rejects it with the reason its
                // position's ready form would report.
                TemplateIrNodeKind::Provenance(_) => Ok(PreparationFacts::const_value()),
                TemplateIrNodeKind::RetainedNumericIntake(intake_role) => {
                    self.has_retained_numeric_intakes = true;
                    let facts = PreparationFacts::default();
                    self.record_runtime(RuntimeTemplateReason::RuntimeExpression);
                    if matches!(self.mode, TemplatePreparationMode::ConstRequired) {
                        self.record_const_diagnostic(templates::invalid_template_structure(
                            intake_role.required_const_rejection(),
                            node.span,
                        ));
                    }
                    Ok(facts)
                }
            }
        })();

        self.visiting_nodes.remove(&traversal_key);
        result
    }

    /// Validate every dense ID before preparing roots under the caller's active plan.
    fn walk_slot_plan(
        &mut self,
        slot_plan_id: TemplateSlotPlanId,
        view: &TirView<'_>,
        role: &PreparationTraversalRole,
    ) -> Result<PreparationFacts, TemplateError> {
        let store = view.store();
        let slot_plan = store
            .get_slot_plan(slot_plan_id)
            .ok_or_else(|| missing_slot_plan_error(slot_plan_id))?;

        for (index, source) in slot_plan.contribution_sources.iter().enumerate() {
            if source.source.0 != index {
                return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                    "TIR preparation: contribution source {} in plan {} does not match its index {}.",
                    source.source.0, slot_plan_id, index
                ))
                .into());
            }
        }
        for (index, site) in slot_plan.slot_sites.iter().enumerate() {
            if site.site.0 != index {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "TIR preparation: slot site {} in plan {} does not match its index {}.",
                        site.site.0, slot_plan_id, index
                    ),
                )
                .into());
            }
        }

        let mut facts = PreparationFacts::const_value();
        for render_root in slot_plan.render_roots() {
            facts.merge(self.walk_node(render_root, view, &[], role)?);
        }
        Ok(facts)
    }

    fn validate_contribution_source_marker(
        &self,
        plan: TemplateSlotPlanId,
        source: crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotContributionSourceId,
        view: &TirView<'_>,
        role: &PreparationTraversalRole,
    ) -> Result<(), InfrastructureFailure> {
        let Some(active_plan) = role.active_slot_plan else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR preparation: runtime slot contribution marker appeared outside its owning plan.",
            ));
        };
        if plan != active_plan {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR preparation: runtime slot contribution marker plan {} differs from the active plan {}.",
                    plan, active_plan
                ),
            ));
        }
        let slot_plan = view
            .store()
            .get_slot_plan(active_plan)
            .ok_or_else(|| missing_slot_plan_error(active_plan))?;
        let Some(stored) = slot_plan.contribution_sources.get(source.0) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR preparation: runtime slot contribution source {} is outside plan {}.",
                    source.0, active_plan
                ),
            ));
        };
        if stored.source != source {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR preparation: contribution source {} in plan {} does not match its stored identity {}.",
                    source.0, active_plan, stored.source.0
                ),
            ));
        }
        Ok(())
    }

    fn validate_runtime_slot_site(
        &self,
        plan: TemplateSlotPlanId,
        site: crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotSiteId,
        view: &TirView<'_>,
        role: &PreparationTraversalRole,
    ) -> Result<(), InfrastructureFailure> {
        let Some(active_plan) = role.active_slot_plan else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR preparation: runtime slot site appeared outside its owning plan.",
            ));
        };
        if plan != active_plan {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR preparation: runtime slot site plan {} differs from the active plan {}.",
                    plan, active_plan
                ),
            ));
        }

        let slot_plan = view
            .store()
            .get_slot_plan(active_plan)
            .ok_or_else(|| missing_slot_plan_error(active_plan))?;
        let Some(stored) = slot_plan.slot_sites.get(site.0) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR preparation: runtime slot site {} is outside plan {}.",
                    site.0, active_plan
                ),
            ));
        };
        if stored.site != site {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR preparation: slot site {} in plan {} does not match its stored identity {}.",
                    site.0, active_plan, stored.site.0
                ),
            ));
        }

        Ok(())
    }

    /// Validate the typed operation before const selection, zero trips or a
    /// discarded payload can erase it. Report the outer use once, not each
    /// capture inside a call or field chain.
    fn validate_slot_operation(
        &self,
        view: &TirView<'_>,
        expression: ExprId,
        header_use: Option<SlotLoopOperation>,
    ) -> Result<(), TemplateError> {
        if self.slot_captures.is_empty() {
            return Ok(());
        }
        let mut operation = self.expressions.view(expression)?;
        while let ExpressionOperationView::Coerce { value, .. } = operation.operation() {
            operation = value;
        }
        let usage = match header_use {
            Some(usage) => usage,
            None => match operation.operation() {
                // A nested body places its own expressions. Its captures were
                // checked before conversion to an owned runtime handoff.
                ExpressionOperationView::Reference(_)
                | ExpressionOperationView::Template(_)
                | ExpressionOperationView::RuntimeTemplate(_)
                | ExpressionOperationView::RuntimeSlotApplication(_) => return Ok(()),
                ExpressionOperationView::FieldAccess { .. } => {
                    // A loop item's common-field chain is placed like the item itself.
                    if binding_projection(operation)?
                        .is_some_and(|read| !self.is_predicate_capture(read.subject))
                    {
                        return Ok(());
                    }
                    SlotLoopOperation::Field
                }
                ExpressionOperationView::Call(_)
                | ExpressionOperationView::MethodCall { .. }
                | ExpressionOperationView::CollectionBuiltin { .. }
                | ExpressionOperationView::MapBuiltin { .. } => SlotLoopOperation::Call,
                ExpressionOperationView::NumericUnary { .. }
                | ExpressionOperationView::NumericBinary { .. } => SlotLoopOperation::Arithmetic,
                _ => SlotLoopOperation::Other,
            },
        };
        let mut pending = Vec::new();
        let mut nested_views = FxHashSet::default();
        let mut current = operation;
        loop {
            let reference = match current.operation() {
                ExpressionOperationView::Reference(path) => Some(path),
                ExpressionOperationView::Copy(place) => Some(place.metadata().root),
                ExpressionOperationView::Template(template) => {
                    // A template used as an operand still feeds the outer
                    // operation. Its TIR payloads aren't expression edges.
                    let nested = view.nested_template_value(template.tir_reference)?;
                    if nested_views.insert(nested.identity()) {
                        super::expression_sites::walk_tir_view_expression_payloads(
                            &nested,
                            self.expressions,
                            &mut |child| {
                                pending.push(child);
                                Ok(())
                            },
                        )?;
                    }
                    None
                }
                _ => None,
            };
            if let Some(path) = reference
                && let Some(capture) = self
                    .slot_captures
                    .iter()
                    .rev()
                    .find(|capture| capture.path == path)
            {
                let site = match operation.operation() {
                    ExpressionOperationView::NumericUnary { facts, .. }
                    | ExpressionOperationView::NumericBinary { facts, .. }
                    | ExpressionOperationView::Compare { facts, .. }
                    | ExpressionOperationView::Range { facts, .. } => facts.span,
                    _ => None,
                };
                let (reason, label) = if capture.from_predicate {
                    (
                        InvalidTemplateStructureReason::SlotCaptureUnsupportedOperation {
                            operation: usage,
                        },
                        LabelDraftMessage::SlotValueCapturedHere,
                    )
                } else {
                    (
                        InvalidTemplateStructureReason::SlotLoopUnsupportedOperation {
                            operation: usage,
                        },
                        LabelDraftMessage::SlotLoopStartsHere,
                    )
                };
                return Err(templates::invalid_template_structure(
                    reason,
                    site.or(operation.span()),
                )
                .with_label(capture.header, Some(label))
                .into());
            }
            current.visit_children(|child| pending.push(child));
            let Some(child) = pending.pop() else {
                return Ok(());
            };
            current = child;
        }
    }

    fn walk_expression(
        &mut self,
        view: &TirView<'_>,
        expression: ExprId,
        loop_binding_paths: &[PathId],
        role: &PreparationTraversalRole,
    ) -> Result<PreparationFacts, TemplateError> {
        self.walk_expression_with_bindings(
            view,
            expression,
            loop_binding_paths,
            loop_binding_paths,
            role,
        )
    }

    /// Classifies with extra expression-local bindings without exposing those bindings to
    /// nested templates re-entered by the same expression.
    fn walk_expression_with_bindings(
        &mut self,
        view: &TirView<'_>,
        expression: ExprId,
        const_binding_paths: &[PathId],
        nested_template_binding_paths: &[PathId],
        role: &PreparationTraversalRole,
    ) -> Result<PreparationFacts, TemplateError> {
        // Ordinary discarded arguments need the structural walk for retained
        // numeric positions, not const classification of completed operands.
        // Required arguments and prepared bodies still validate every cast.
        let expression = self.expressions.view(expression)?;
        if role.presence_only && !self.checks_const_payloads() {
            if !self.slot_captures.is_empty()
                && let ExpressionOperationView::Template(template) = expression.operation()
            {
                let nested = view.nested_template_value(template.tir_reference)?;
                self.walk_template(
                    template.tir_reference.root,
                    &nested,
                    nested_template_binding_paths,
                    *role,
                )?;
            }
            return Ok(PreparationFacts::default());
        }
        let external_package_registry = self.external_package_registry;
        // A scheduled declaration will execute selected calls later. A discarded
        // payload also retains typed calls, but has no execution site at all.
        let deferred = self.mode == TemplatePreparationMode::ConstRequired
            && (role.presence_only
                || self
                    .source_scope
                    .is_some_and(ScopeContext::retains_required_calls));
        let prepared = self.prepared_const_executables;
        let source_call_evaluable =
            |path| deferred || prepared.is_some_and(|rows| rows.contains_key(&path));
        let source_constant_operand = self.source_constant_operand();
        let ordered = view.root_template()?.output.is_ordered();
        let lane = ConstExpressionLane {
            named_operands: ordered || prepared.is_some(),
            required_casts: deferred,
            // An ordinary body keeps casts at runtime, where a failing operand is recoverable.
            foldable_casts: self.mode == TemplatePreparationMode::ConstRequired
                || self.source_scope.is_some_and(|scope| {
                    scope.kind.is_constant_context() || scope.in_required_declaration()
                }),
            typed_operations: role.presence_only
                || prepared.is_some()
                || deferred && !nested_template_binding_paths.is_empty()
                || ordered && self.source_scope.is_some_and(ScopeContext::is_const_body),
        };
        let mut nested_facts = PreparationFacts::const_value();
        let mut visit_nested_template =
            |reference: TemplateTirReference, _nested_binding_paths: &[PathId]| {
                let nested_view = view.nested_template_value(reference)?;
                let facts = self.walk_template(
                    reference.root,
                    &nested_view,
                    nested_template_binding_paths,
                    *role,
                )?;
                let const_evaluable = facts.const_evaluable;
                nested_facts.merge(facts);
                Ok(const_evaluable)
            };

        let expression_const = classify_expression_const_evaluable_with_nested_template(
            expression,
            const_binding_paths,
            external_package_registry,
            &source_call_evaluable,
            &source_constant_operand,
            lane,
            &mut visit_nested_template,
        )?;
        nested_facts.const_evaluable &= expression_const;
        if !expression_const {
            self.record_runtime(RuntimeTemplateReason::RuntimeExpression);
        }
        Ok(nested_facts)
    }

    fn const_required_branch_selector(
        &mut self,
        view: &TirView<'_>,
        selector: &TemplateBranchSelector,
        node_span: Option<SourceSpan>,
        loop_binding_paths: &[PathId],
        role: &PreparationTraversalRole,
    ) -> Result<(Vec<PathId>, bool, PreparationFacts), TemplateError> {
        let mut branch_binding_paths = loop_binding_paths.to_owned();
        let mut selector_facts = PreparationFacts::const_value();
        let result = match selector {
            TemplateBranchSelector::Bool(condition) => {
                let condition_facts =
                    self.walk_expression(view, *condition, loop_binding_paths, role)?;
                let is_const = condition_facts.const_evaluable;
                selector_facts.merge(condition_facts);
                if is_const {
                    Ok(())
                } else {
                    Err(templates::invalid_template_structure(
                        InvalidTemplateStructureReason::TemplateIfConditionNotConst,
                        self.expressions.view(*condition)?.span().or(node_span),
                    ))
                }
            }
            TemplateBranchSelector::Pattern { scrutinee, pattern } => {
                let scrutinee_view = self.expressions.view(*scrutinee)?;
                let is_const = match scrutinee_view.operation() {
                    ExpressionOperationView::Constant(id)
                        if matches!(pattern.as_ref(), crate::compiler_frontend::ast::statements::match_patterns::MatchPattern::Custom { .. }) =>
                    {
                        matches!(self.const_values.payload(id), Some(ConstValuePayload::Record(_) | ConstValuePayload::Choice { .. }))
                    }
                    ExpressionOperationView::Struct { .. }
                    | ExpressionOperationView::Choice { .. }
                    | ExpressionOperationView::FieldAccess { .. }
                        if matches!(pattern.as_ref(), crate::compiler_frontend::ast::statements::match_patterns::MatchPattern::Custom { .. }) =>
                    {
                        let facts = self.walk_expression(view, *scrutinee, loop_binding_paths, role)?;
                        let is_const = facts.const_evaluable;
                        selector_facts.merge(facts);
                        is_const
                    }
                    ExpressionOperationView::Constant(id) => matches!(
                        self.const_values.payload(id),
                        Some(
                            ConstValuePayload::OptionNone
                                | ConstValuePayload::OptionSome(_)
                                | ConstValuePayload::Coerced(_)
                        )
                    ),
                    ExpressionOperationView::Reference(path) => loop_binding_paths.contains(&path),
                    // Folding projects the field once its root binding is substituted.
                    ExpressionOperationView::FieldAccess { .. } => {
                        let facts =
                            self.walk_expression(view, *scrutinee, loop_binding_paths, role)?;
                        let is_const = facts.const_evaluable;
                        selector_facts.merge(facts);
                        is_const
                    }
                    ExpressionOperationView::Coerce { value, .. } => {
                        let value_facts =
                            self.walk_expression(view, value.id(), loop_binding_paths, role)?;
                        let is_const = value_facts.const_evaluable;
                        selector_facts.merge(value_facts);
                        is_const
                    }
                    _ => {
                        let scrutinee_facts =
                            self.walk_expression(view, *scrutinee, loop_binding_paths, role)?;
                        // The site rewriter evaluates a retained call before pattern selection.
                        let is_const = scrutinee_facts.const_evaluable
                            && self.has_required_call_site(view, *scrutinee, role)?;
                        selector_facts.merge(scrutinee_facts);
                        is_const
                    }
                };
                if is_const {
                    collect_pattern_capture_binding_paths(pattern, &mut branch_binding_paths);
                    Ok(())
                } else {
                    Err(templates::invalid_template_structure(
                        InvalidTemplateStructureReason::TemplatePatternSubjectNotConst,
                        scrutinee_view.span().or(node_span),
                    ))
                }
            }
        };
        let selector_const = result.is_ok();
        if !selector_const {
            self.record_runtime(RuntimeTemplateReason::RuntimeExpression);
        }
        if matches!(self.mode, TemplatePreparationMode::ConstRequired)
            && let Err(diagnostic) = result
        {
            self.record_const_diagnostic(diagnostic);
        }
        Ok((branch_binding_paths, selector_const, selector_facts))
    }

    fn has_required_call_site(
        &self,
        view: &TirView<'_>,
        expression: ExprId,
        role: &PreparationTraversalRole,
    ) -> Result<bool, TemplateError> {
        let Some(scope) = self.source_scope else {
            return Ok(false);
        };
        if self.prepared_const_executables.is_none()
            && !scope.retains_required_calls()
            && !role.presence_only
        {
            return Ok(false);
        }
        Ok(has_required_call(
            expression,
            self.expressions,
            view.store(),
        )?)
    }

    /// Whether the innermost capture of `path` was introduced by a value predicate.
    fn is_predicate_capture(&self, path: PathId) -> bool {
        self.slot_captures
            .iter()
            .rev()
            .find(|capture| capture.path == path)
            .is_some_and(|capture| capture.from_predicate)
    }

    /// Whether this is what an optional interpolation builds: the body contributes the present
    /// payload and nothing else. A receiver may decide that for any captured value.
    fn selects_only_payload(
        &mut self,
        view: &TirView<'_>,
        body: TemplateIrNodeId,
        test: &AuthoredBindingTest,
    ) -> Result<bool, TemplateError> {
        let BindingTest::Present((payload, _)) = test else {
            return Ok(false);
        };
        let mut node = view.effective_node(body)?;
        while let TemplateIrNodeKind::Sequence { children } = &node.kind
            && let [child] = children.as_slice()
        {
            node = view.effective_node(*child)?;
        }
        let TemplateIrNodeKind::DynamicExpression { expression, .. } = &node.kind else {
            return Ok(false);
        };
        let mut value = self.expressions.view(*expression)?;
        while let ExpressionOperationView::Coerce { value: inner, .. } = value.operation() {
            value = inner;
        }
        Ok(
            matches!(value.operation(), ExpressionOperationView::Reference(path) if path == *payload),
        )
    }

    fn walk_loop_header(
        &mut self,
        view: &TirView<'_>,
        header: &TemplateLoopHeader,
        loop_span: Option<SourceSpan>,
        loop_binding_paths: &[PathId],
        role: &PreparationTraversalRole,
    ) -> Result<PreparationFacts, TemplateError> {
        if !self.slot_captures.is_empty() {
            match header {
                TemplateLoopHeader::Conditional { condition } => self.validate_slot_operation(
                    view,
                    *condition,
                    Some(SlotLoopOperation::Condition),
                )?,
                TemplateLoopHeader::Range { range, .. } => {
                    self.validate_slot_operation(
                        view,
                        range.start,
                        Some(SlotLoopOperation::Source),
                    )?;
                    self.validate_slot_operation(view, range.end, Some(SlotLoopOperation::Source))?;
                    if let Some(step) = range.step {
                        self.validate_slot_operation(view, step, Some(SlotLoopOperation::Step))?;
                    }
                }
                TemplateLoopHeader::Collection { iterable, step, .. } => {
                    self.validate_slot_operation(view, *iterable, Some(SlotLoopOperation::Source))?;
                    if let Some(step) = step {
                        self.validate_slot_operation(view, *step, Some(SlotLoopOperation::Step))?;
                    }
                }
                TemplateLoopHeader::SlotCollection { .. } => {}
            }
        }
        // Do not gather expression-local constant paths for a discarded
        // runtime header. The caller still walks its body and aggregate head.
        if role.presence_only && !self.checks_const_payloads() {
            return Ok(PreparationFacts::default());
        }
        let mut facts = PreparationFacts::const_value();
        let diagnostic = match header {
            TemplateLoopHeader::Conditional { condition } => {
                let condition_facts =
                    self.walk_expression(view, *condition, loop_binding_paths, role)?;
                facts.merge(condition_facts);

                let mut diagnostic_condition = self.expressions.view(*condition)?;
                while let ExpressionOperationView::Coerce { value, .. } =
                    diagnostic_condition.operation()
                {
                    diagnostic_condition = value;
                }

                let condition_value = const_conditional_loop_condition_value(
                    self.expressions.view(*condition)?,
                    self.const_values,
                );
                // Calls and live bindings have a typed Bool before they have a value.
                // The selected fold diagnoses a true loop after resolving the condition.
                let pending_condition = condition_value.is_none()
                    && facts.const_evaluable
                    && (self.mode == TemplatePreparationMode::ConstRequired
                        && !loop_binding_paths.is_empty()
                        || self.has_required_call_site(view, *condition, role)?);
                let diagnostic = match condition_value {
                    None if pending_condition => None,
                    Some(false) => None,
                    Some(true) if self.mode == TemplatePreparationMode::Value => {
                        self.needs_const_validation = true;
                        None
                    }
                    Some(true) => Some(templates::invalid_template_structure(
                        InvalidTemplateStructureReason::TemplateConditionalLoopConstTrue,
                        condition_span_or_loop_span(diagnostic_condition, loop_span),
                    )),
                    None => Some(templates::invalid_template_structure(
                        InvalidTemplateStructureReason::TemplateLoopConditionNotConst,
                        condition_span_or_loop_span(diagnostic_condition, loop_span),
                    )),
                };

                if condition_value.is_none() && !pending_condition {
                    facts.const_evaluable = false;
                    self.record_runtime(RuntimeTemplateReason::RuntimeExpression);
                }

                diagnostic
            }
            TemplateLoopHeader::Range { range, .. } => {
                let mut range_operands = vec![
                    self.expressions.view(range.start)?,
                    self.expressions.view(range.end)?,
                ];
                if let Some(step) = &range.step {
                    range_operands.push(self.expressions.view(*step)?);
                }
                let const_binding_paths =
                    self.const_binding_paths_for_operands(&range_operands, loop_binding_paths);
                let start_facts = self.walk_expression_with_bindings(
                    view,
                    range.start,
                    &const_binding_paths,
                    loop_binding_paths,
                    role,
                )?;
                let end_facts = self.walk_expression_with_bindings(
                    view,
                    range.end,
                    &const_binding_paths,
                    loop_binding_paths,
                    role,
                )?;
                let mut bounds_const = start_facts.const_evaluable;
                bounds_const &= end_facts.const_evaluable;
                facts.merge(start_facts);
                facts.merge(end_facts);
                let mut step_span = None;
                let mut step_const = true;
                if let Some(step) = &range.step {
                    let step_facts = self.walk_expression_with_bindings(
                        view,
                        *step,
                        &const_binding_paths,
                        loop_binding_paths,
                        role,
                    )?;
                    step_const = step_facts.const_evaluable;
                    facts.merge(step_facts);
                    step_span = self.expressions.view(*step)?.span().or(loop_span);
                }
                (!(bounds_const && step_const)).then(|| {
                    if bounds_const {
                        templates::invalid_template_structure(
                            InvalidTemplateStructureReason::TemplateLoopStepNotConst,
                            step_span,
                        )
                    } else {
                        templates::invalid_template_structure(
                            InvalidTemplateStructureReason::TemplateLoopRangeBoundsNotConst,
                            loop_span,
                        )
                    }
                })
            }
            TemplateLoopHeader::Collection { iterable, step, .. } => {
                let source = self.expressions.view(*iterable)?;
                let iterable_span = source.span().or(loop_span);
                // Named text reaches the scalar cursor through its canonical folded value,
                // including imported text. General named collection sources keep their boundary.
                let iterable_facts = if source.success_types() == [builtin_type_ids::STRING]
                    && let ExpressionOperationView::Reference(path) = source.operation()
                    && self.const_values.value_for_path(&path).is_some()
                {
                    PreparationFacts::const_value()
                } else {
                    self.walk_expression(view, *iterable, loop_binding_paths, role)?
                };
                let iterable_const = iterable_facts.const_evaluable;
                facts.merge(iterable_facts);
                let mut header_const = iterable_const;
                let mut step_span = None;
                if let Some(step) = step {
                    // A collection step may name a module constant exactly like a range step.
                    let const_binding_paths = self.const_binding_paths_for_operands(
                        &[self.expressions.view(*step)?],
                        loop_binding_paths,
                    );
                    let step_facts = self.walk_expression_with_bindings(
                        view,
                        *step,
                        &const_binding_paths,
                        loop_binding_paths,
                        role,
                    )?;
                    header_const &= step_facts.const_evaluable;
                    facts.merge(step_facts);
                    step_span = self.expressions.view(*step)?.span().or(loop_span);
                }
                (!header_const).then(|| {
                    if iterable_const {
                        templates::invalid_template_structure(
                            InvalidTemplateStructureReason::TemplateLoopStepNotConst,
                            step_span,
                        )
                    } else {
                        templates::invalid_template_structure(
                            InvalidTemplateStructureReason::TemplateLoopSourceNotConst,
                            iterable_span,
                        )
                    }
                })
            }
            TemplateLoopHeader::SlotCollection { .. } => None,
        };

        if matches!(self.mode, TemplatePreparationMode::ConstRequired)
            && let Some(diagnostic) = diagnostic
        {
            self.record_const_diagnostic(diagnostic);
        }
        Ok(facts)
    }

    /// The expression-local const bindings of one loop-header operand.
    ///
    /// WHAT: collects the module constants the operands name and appends the inherited loop
    ///       bindings.
    /// WHY: a header operand that names a module constant is const-evaluable once that reference
    ///      is accepted, and the accepted paths stay expression-local so nested templates
    ///      re-entered by the same expression do not see them.
    fn const_binding_paths_for_operands(
        &self,
        operands: &[ExpressionView<'_>],
        loop_binding_paths: &[PathId],
    ) -> Vec<PathId> {
        let mut paths = Vec::new();
        let is_constant = self.source_constant_operand();
        let mut pending = Vec::new();
        // Membership only: these paths do not select or execute an operand.
        let mut roots = operands.iter().copied();
        while let Some(expression) = pending.pop().or_else(|| roots.next()) {
            match expression.operation() {
                ExpressionOperationView::Coerce { .. }
                | ExpressionOperationView::NumericUnary { .. }
                | ExpressionOperationView::NumericBinary { .. }
                | ExpressionOperationView::LogicalNot { .. }
                | ExpressionOperationView::LogicalBinary { .. }
                | ExpressionOperationView::Compare { .. }
                | ExpressionOperationView::Range { .. } => {
                    expression.visit_children(|child| pending.push(child));
                }
                ExpressionOperationView::Reference(path)
                    if is_constant(path) && !paths.contains(&path) =>
                {
                    paths.push(path)
                }
                _ => {}
            }
        }
        for inherited in loop_binding_paths {
            if !paths.contains(inherited) {
                paths.push(*inherited);
            }
        }
        paths
    }
}

fn validate_view_context_dimensions(view: &TirView<'_>) -> Result<(), InfrastructureFailure> {
    let store = view.store();
    let context = view.context();
    if let Some(overlay_id) = context.expression_overlay
        && store.expression_overlay(overlay_id).is_none()
    {
        return Err(missing_overlay_dimension_error(
            context,
            "expression",
            overlay_id,
        ));
    }

    if let Some(overlay_id) = context.slot_resolution
        && store.slot_resolution_overlay(overlay_id).is_none()
    {
        return Err(missing_overlay_dimension_error(
            context,
            "slot-resolution",
            overlay_id,
        ));
    }

    Ok(())
}

fn missing_template_error(template_id: TemplateIrId) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!(
            "TIR preparation: template {} is not present in the module store.",
            template_id
        ),
    )
}

fn missing_node_error(node_id: TemplateIrNodeId) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!(
            "TIR preparation: node {} does not exist in the module store.",
            node_id
        ),
    )
}

fn missing_slot_plan_error(slot_plan_id: TemplateSlotPlanId) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!(
            "TIR preparation: slot plan {} is not present in the module store.",
            slot_plan_id
        ),
    )
}

fn missing_overlay_dimension_error(
    context: TemplateViewContext,
    dimension: &str,
    overlay_id: impl std::fmt::Display,
) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!(
            "TIR preparation: context {:?} references missing {} overlay {}.",
            context, dimension, overlay_id
        ),
    )
}

fn condition_span_or_loop_span(
    condition: ExpressionView<'_>,
    loop_span: Option<SourceSpan>,
) -> Option<SourceSpan> {
    condition.span().or(loop_span)
}
