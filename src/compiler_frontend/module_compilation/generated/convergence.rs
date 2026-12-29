//! HIR-derived generated-summary convergence for one module compilation.
//!
//! WHAT: builds the transient call-dependency model and runs the monotone dirty queue that
//!       propagates exact base and generated call summaries through materialised sidecars, plus
//!       the exact-summary installation each pass depends on. Immutable semantic failure facts
//!       join the same queue; only private no-slot functions infer an escaping builtin-failure bit.
//! WHY: validated HIR owns executable call topology, and the generated store never analyses it.
//!       Allocation and failure facts settle before diagnostic transfer; subsequent mutation
//!       widening reuses those transfer facts rather than checking borrows again.
//! Failure boundary diagnostics run before lane installation. An explicit Error! slot consumes
//! implicit builtin failure, a custom error slot requires local handling, and exported no-slot
//! functions may not publish an inferred contract.

mod allocation;

use super::failure_validation::{FailureValidationInput, ModuleFailureValidation, capture_failure};
use super::materialisation::SelectedGeneratedFailureFacts;
use super::never_proofs::GeneratedNeverProofs;
use super::requests::{
    GeneratedRequestProjectionFailure, PendingMethodConstraint,
    canonicalize_selected_method_constraints,
};
use super::transaction::{GeneratedFunctionTransaction, GeneratedSpecializationWork};
use crate::compiler_frontend::CompilerFrontend;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;
#[cfg(feature = "detailed_timers")]
use crate::compiler_frontend::analysis::borrow_checker::{BorrowTiming, BorrowTimingOwner};
use crate::compiler_frontend::analysis::numeric_proofs::analyse_numeric_proofs;
use crate::compiler_frontend::ast::expressions::failure_classification::{
    EquationPredicate, FailurePredicateEvaluation, PredicateNode, predicate_reachability,
};
use crate::compiler_frontend::ast::expressions::failure_facts::{
    WitnessCandidates, retain_bounded_witness_hops, select_failure_witness,
};
use crate::compiler_frontend::ast::generic_functions::{
    ModuleMaterialisationPreparation, ModuleMaterialisationPreparedBuilder, StableFunctionTarget,
};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeProjectionContext;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::{
    custom_catch_mixed_failure, invalid_fallible_handling,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::infallible_conversion_failure;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    BuiltinFailureOriginKind, BuiltinFailureWitness, DiagnosticBag, InvalidFallibleHandlingReason,
    PreparedFailure,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::execution_constraints::{
    SelectedMethod, SelectedMethodConstraint, SelectedMethodConsumer,
};
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::constraint_verification::{
    ConstraintFailure, ConstraintModuleSite, ConstraintUniverse,
};
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;
use crate::compiler_frontend::hir::failure_facts::{
    HirBuiltinFailureBoundary, HirBuiltinFailureContributor, HirBuiltinFailureSource,
    HirDeferredCustomCatchCheck, HirFunctionFailureFacts,
};
use crate::compiler_frontend::hir::functions::HirFunctionOrigin;
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::private_failure_lane::{
    PrivateFailureLaneReceipt, install_private_failure_lanes,
};
use crate::compiler_frontend::hir::reachability::{
    HirModuleLinkFacts, PendingCatchEdges, collect_module_function_link_facts,
    collect_reachability_from_function_link_facts,
};
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::hir::utils::for_each_terminator_target;
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::module_compilation::artefact::Module;
use crate::compiler_frontend::module_compilation::context::ModuleCompilationContext;
use crate::compiler_frontend::module_compilation::external_imports::{
    collect_external_import_candidates_for_packages, collect_external_import_package_ids,
};
use crate::compiler_frontend::public_call_summary::typed::lane::OrderedDescriptor;
use crate::compiler_frontend::public_call_summary::{
    PublicCallMutationEffect, PublicCallSummary, PublicCallSummaryTransition, allocation_error,
    validate_public_call_summary_transition_with_ordered,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedFunctionIdentity, ModulePrivateExecutableIdentity, OriginFunctionId,
};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use allocation::{
    AllocationGraph, CommittedInputLayouts, preflight_allocation_input_with_ordered,
    reset_final_call_metadata, stabilize_final_call_metadata,
};

use crate::compiler_frontend::hir::ids::FunctionId;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use std::sync::Arc;

use crate::compiler_frontend::module_compilation::stages::{
    check_borrows, refresh_call_mutation_effects,
};
use crate::timed_stage_attributed;

/// Validation roots retained until executable failure and closure reachability settle.
pub(in crate::compiler_frontend::module_compilation) struct GeneratedValidation<'a> {
    pub(in crate::compiler_frontend::module_compilation) validation:
        Option<ModuleFailureValidation>,
    pub(in crate::compiler_frontend::module_compilation) never_proofs: GeneratedNeverProofs,
    pub(in crate::compiler_frontend::module_compilation) selected: SelectedGeneratedFailureFacts,
    pub(in crate::compiler_frontend::module_compilation) requester:
        &'a ModuleMaterialisationPreparation,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ConvergenceNode {
    BaseModule,
    Generated(Box<GeneratedFunctionIdentity>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ConvergenceNodeId(pub(crate) usize);

impl ConvergenceNodeId {
    pub(crate) fn index(self) -> usize {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ConvergenceNodeRecord {
    node: ConvergenceNode,
    generated_callees: Vec<GeneratedFunctionIdentity>,
    active_public_callees: Vec<OriginFunctionId>,
    module_private_callees: Vec<ModulePrivateExecutableIdentity>,
}

/// Construction-only reverse-call model for one module convergence observation.
///
/// WHAT: assigns dense deterministic nodes to the base module and newly materialised local
///       sidecars, then stores sorted reverse callers for each node.
/// WHY: convergence scheduling needs one inspectable dependency model derived from validated HIR
///      link facts. It is never retained in an artefact and owns only this module's transient
///      queue inputs.
#[derive(Debug)]
pub(crate) struct ConvergenceModel {
    nodes: Vec<ConvergenceNodeRecord>,
    callers: Vec<Vec<ConvergenceNodeId>>,
    ids_by_generated: FxHashMap<GeneratedFunctionIdentity, ConvergenceNodeId>,
}

impl ConvergenceModel {
    #[cfg(test)]
    pub(crate) fn from_link_facts<'a>(
        base: &HirModuleLinkFacts,
        generated: impl IntoIterator<Item = (&'a GeneratedFunctionIdentity, &'a HirModuleLinkFacts)>,
    ) -> Self {
        Self::build(base, generated, &FxHashSet::default(), None)
    }

    pub(crate) fn from_link_facts_for_base_callees<'a>(
        base: &HirModuleLinkFacts,
        generated: impl IntoIterator<Item = (&'a GeneratedFunctionIdentity, &'a HirModuleLinkFacts)>,
        base_public_origins: &FxHashSet<OriginFunctionId>,
        base_private_identities: &FxHashSet<ModulePrivateExecutableIdentity>,
    ) -> Self {
        Self::build(
            base,
            generated,
            base_public_origins,
            Some(base_private_identities),
        )
    }

    fn build<'a>(
        base: &HirModuleLinkFacts,
        generated: impl IntoIterator<Item = (&'a GeneratedFunctionIdentity, &'a HirModuleLinkFacts)>,
        base_public_origins: &FxHashSet<OriginFunctionId>,
        base_private_identities: Option<&FxHashSet<ModulePrivateExecutableIdentity>>,
    ) -> Self {
        let mut generated = generated.into_iter().collect::<Vec<_>>();
        generated.sort_by_key(|(identity, _)| *identity);
        for pair in generated.windows(2) {
            if pair[0].0 == pair[1].0 {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "convergence model received duplicate generated identity {:?}",
                    pair[0].0
                );
            }
        }

        let mut nodes = vec![ConvergenceNodeRecord {
            node: ConvergenceNode::BaseModule,
            generated_callees: Vec::new(),
            active_public_callees: Vec::new(),
            module_private_callees: Vec::new(),
        }];
        nodes.extend(generated.iter().map(|(identity, _)| ConvergenceNodeRecord {
            node: ConvergenceNode::Generated(Box::new((*identity).clone())),
            generated_callees: Vec::new(),
            active_public_callees: Vec::new(),
            module_private_callees: Vec::new(),
        }));

        let ids_by_generated = generated
            .iter()
            .enumerate()
            .map(|(index, (identity, _))| ((*identity).clone(), ConvergenceNodeId(index + 1)))
            .collect::<FxHashMap<_, _>>();
        let mut callers = vec![Vec::new(); nodes.len()];

        add_model_edges(
            &mut callers,
            &ids_by_generated,
            &mut nodes[0],
            ConvergenceNodeId(0),
            base_public_origins,
            base_private_identities,
            base.direct_call_targets(),
        );
        for (identity, link_facts) in generated {
            let caller = ids_by_generated[identity];
            add_model_edges(
                &mut callers,
                &ids_by_generated,
                &mut nodes[caller.index()],
                caller,
                base_public_origins,
                base_private_identities,
                link_facts.direct_call_targets(),
            );
        }

        for record in &mut nodes {
            record.generated_callees.sort_unstable();
            record.generated_callees.dedup();
            record.active_public_callees.sort_unstable();
            record.active_public_callees.dedup();
            record.module_private_callees.sort_unstable();
            record.module_private_callees.dedup();
        }
        for caller_ids in &mut callers {
            caller_ids.sort_unstable();
            caller_ids.dedup();
        }

        Self {
            nodes,
            callers,
            ids_by_generated,
        }
    }

    pub(crate) fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub(crate) fn node(&self, id: ConvergenceNodeId) -> Option<&ConvergenceNode> {
        self.nodes.get(id.index()).map(|record| &record.node)
    }

    #[cfg(test)]
    pub(crate) fn node_id(&self, node: &ConvergenceNode) -> Option<ConvergenceNodeId> {
        self.nodes
            .iter()
            .position(|record| &record.node == node)
            .map(ConvergenceNodeId)
    }

    pub(crate) fn callers(&self, node: ConvergenceNodeId) -> Option<&[ConvergenceNodeId]> {
        self.callers.get(node.index()).map(Vec::as_slice)
    }

    pub(crate) fn all_node_ids(&self) -> impl Iterator<Item = ConvergenceNodeId> + '_ {
        (0..self.nodes.len()).map(ConvergenceNodeId)
    }

    fn generated_nodes(
        &self,
    ) -> impl Iterator<Item = (ConvergenceNodeId, &GeneratedFunctionIdentity)> {
        self.nodes
            .iter()
            .enumerate()
            .filter_map(|(index, record)| match &record.node {
                ConvergenceNode::BaseModule => None,
                ConvergenceNode::Generated(identity) => {
                    Some((ConvergenceNodeId(index), identity.as_ref()))
                }
            })
    }

    pub(crate) fn generated_callees(
        &self,
        node: ConvergenceNodeId,
    ) -> Option<&[GeneratedFunctionIdentity]> {
        self.nodes
            .get(node.index())
            .map(|record| record.generated_callees.as_slice())
    }

    pub(crate) fn module_private_callees(
        &self,
        node: ConvergenceNodeId,
    ) -> Option<&[ModulePrivateExecutableIdentity]> {
        self.nodes
            .get(node.index())
            .map(|record| record.module_private_callees.as_slice())
    }

    pub(crate) fn active_public_callees(
        &self,
        node: ConvergenceNodeId,
    ) -> Option<&[OriginFunctionId]> {
        self.nodes
            .get(node.index())
            .map(|record| record.active_public_callees.as_slice())
    }

    pub(crate) fn generated_node_ids(&self) -> impl Iterator<Item = ConvergenceNodeId> + '_ {
        (1..self.nodes.len()).map(ConvergenceNodeId)
    }

    /// Return the changed nodes and every reverse-reachable caller in dense ID order.
    #[cfg(test)]
    pub(crate) fn dirty_nodes(
        &self,
        changed_nodes: impl IntoIterator<Item = ConvergenceNodeId>,
    ) -> Vec<ConvergenceNodeId> {
        let mut dirty = vec![false; self.nodes.len()];
        let mut queue = VecDeque::new();
        for node in changed_nodes {
            if node.index() < dirty.len() && !dirty[node.index()] {
                dirty[node.index()] = true;
                queue.push_back(node);
            }
        }

        while let Some(changed) = queue.pop_front() {
            for caller in &self.callers[changed.index()] {
                if !dirty[caller.index()] {
                    dirty[caller.index()] = true;
                    queue.push_back(*caller);
                }
            }
        }

        dirty
            .into_iter()
            .enumerate()
            .filter_map(|(index, is_dirty)| is_dirty.then_some(ConvergenceNodeId(index)))
            .collect()
    }

    /// Include failure dependencies not yet linked in the runtime CFG. In particular, the
    /// installer follows a newly routed catch immediately and needs current lane decisions for
    /// any statement calls it encounters there. Return whether any non-executable edges were
    /// added, so the next phase can discard them.
    fn include_failure_dependencies(
        &mut self,
        base: &HirModule,
        transaction: &GeneratedFunctionTransaction<'_>,
        base_public_origins: &FxHashSet<OriginFunctionId>,
        base_private_identities: &FxHashSet<ModulePrivateExecutableIdentity>,
    ) -> bool {
        let callee_count = |record: &ConvergenceNodeRecord| {
            record.generated_callees.len()
                + record.active_public_callees.len()
                + record.module_private_callees.len()
        };
        let mut added = false;
        for index in 0..self.nodes.len() {
            let hir = match &self.nodes[index].node {
                ConvergenceNode::BaseModule => base,
                ConvergenceNode::Generated(identity) => {
                    &transaction.sidecar(identity).module.executable.hir
                }
            };
            let mut targets = deferred_validation_call_targets(hir);
            append_latent_handler_calls(hir, &mut targets);
            // Retained contributors and latent statement calls must resolve even if there is
            // no runtime edge yet. Assertion-only calls may lack a summary and diagnose at the
            // boundary instead of forcing an executable dependency.
            targets.retain(|target| {
                let CallTarget::Generated(identity) = &target.target else {
                    return true;
                };
                if transaction.summary(identity).is_some() {
                    return true;
                }
                if matches!(target.summary_requirement, SummaryRequirement::Required) {
                    crate::compiler_bug!(
                        CompilerStage::ProjectBuildAssembly,
                        "required failure-lane dependency has no materialised generated summary for {identity:?}"
                    );
                }
                false
            });
            if targets.is_empty() {
                continue;
            }
            let record = &mut self.nodes[index];
            let executable_callees = callee_count(record);
            add_model_edges(
                &mut self.callers,
                &self.ids_by_generated,
                record,
                ConvergenceNodeId(index),
                base_public_origins,
                Some(base_private_identities),
                targets.into_iter().map(|target| target.target),
            );
            record.generated_callees.sort_unstable();
            record.generated_callees.dedup();
            record.active_public_callees.sort_unstable();
            record.active_public_callees.dedup();
            record.module_private_callees.sort_unstable();
            record.module_private_callees.dedup();
            added |= callee_count(record) != executable_callees;
        }
        for callers in &mut self.callers {
            callers.sort_unstable();
            callers.dedup();
        }
        added
    }
}

/// Local targets are scoped to this HIR. Stable targets keep their HIR spelling so a summary
/// change can look up the same key in the base and every sidecar.
fn direct_callers_by_target(
    link_facts: &HirModuleLinkFacts,
    is_active_public_origin: impl Fn(&OriginFunctionId) -> bool,
) -> FxHashMap<CallTarget, Vec<FunctionId>> {
    let mut callers_by_target = FxHashMap::<_, Vec<_>>::default();
    for (caller, target) in link_facts.direct_call_edges() {
        match &target {
            CallTarget::CrossModule(origin) if !is_active_public_origin(origin) => continue,
            CallTarget::External(_) | CallTarget::Callback(_) => continue,
            CallTarget::Local(_)
            | CallTarget::CrossModule(_)
            | CallTarget::ModulePrivate(_)
            | CallTarget::Generated(_) => {}
        }
        let callers = callers_by_target.entry(target).or_default();
        if callers.last() != Some(&caller) {
            callers.push(caller);
        }
    }
    for callers in callers_by_target.values_mut() {
        callers.sort_unstable_by_key(|caller| caller.0);
        callers.dedup();
    }
    callers_by_target
}

/// Whether convergence must find a materialised summary for one collected call target.
///
/// WHAT: runtime contributors and catch candidates require an exact summary; assertion-message
///       calls use one only when it already exists.
/// WHY: naming the two cases keeps collection and availability filtering from depending on an
///      opaque boolean literal.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SummaryRequirement {
    Required,
    Tolerated,
}

struct DeferredValidationTarget {
    target: CallTarget,
    summary_requirement: SummaryRequirement,
}

/// Call targets whose summaries convergence needs before it can judge failure.
///
/// WHAT: runtime contributors and deferred catch candidates require a materialised summary, while
///       assertion-message calls keep the existing tolerance for an absent one.
/// WHY: the first two decide an escaping-failure verdict; the third only validates an inert
///      message and must not invent a runtime dependency just to make its validation possible.
fn deferred_validation_call_targets(hir: &HirModule) -> Vec<DeferredValidationTarget> {
    let mut targets = Vec::new();
    let mut push = |contributor: &HirBuiltinFailureContributor, summary_requirement| {
        if let HirBuiltinFailureSource::Call(target) = &contributor.source {
            targets.push(DeferredValidationTarget {
                target: target.clone(),
                summary_requirement,
            });
        }
    };
    for facts in hir.function_failure_facts.values() {
        for contributor in &facts.contributors {
            push(contributor, SummaryRequirement::Required);
        }
        for check in &facts.deferred_custom_catches {
            for candidate in &check.candidates {
                push(candidate, SummaryRequirement::Required);
            }
        }
        for contributor in &facts.assertion_message_calls {
            push(contributor, SummaryRequirement::Tolerated);
        }
    }
    for facts in hir.function_failure_facts.values() {
        let required = predicate_reachability(
            &facts.predicates,
            facts
                .contributors
                .iter()
                .chain(
                    facts
                        .deferred_custom_catches
                        .iter()
                        .flat_map(|check| &check.candidates),
                )
                .map(|contributor| contributor.condition),
        );
        targets.extend(facts.predicates.iter().zip(required).filter_map(
            |(predicate, required)| {
                let PredicateNode::Call { target, .. } = predicate else {
                    return None;
                };
                Some(DeferredValidationTarget {
                    target: target.clone(),
                    summary_requirement: if required {
                        SummaryRequirement::Required
                    } else {
                        SummaryRequirement::Tolerated
                    },
                })
            },
        ));
    }
    targets
}

fn append_latent_handler_calls(hir: &HirModule, targets: &mut Vec<DeferredValidationTarget>) {
    // Protected-call edges are not linked until lane installation. Overlapping handlers share
    // one walk, and only statement calls need their lane contract before the rewrite.
    let mut pending = hir
        .catch_handlers
        .iter()
        .map(|record| record.handler.block)
        .collect::<Vec<_>>();
    let mut visited = FxHashSet::default();
    while let Some(block_id) = pending.pop() {
        if !visited.insert(block_id) {
            continue;
        }
        let block = hir.block(block_id).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "latent catch handler reaches unknown HIR block {block_id:?}"
            )
        });
        for statement in &block.statements {
            if let HirStatementKind::Call { target, .. } = &statement.kind
                && !matches!(target, CallTarget::Local(_) | CallTarget::External(_))
            {
                targets.push(DeferredValidationTarget {
                    target: target.clone(),
                    summary_requirement: SummaryRequirement::Required,
                });
            }
        }
        for_each_terminator_target(&block.terminator, |target| pending.push(target));
    }
}

fn add_model_edges(
    callers: &mut [Vec<ConvergenceNodeId>],
    ids_by_generated: &FxHashMap<GeneratedFunctionIdentity, ConvergenceNodeId>,
    record: &mut ConvergenceNodeRecord,
    caller: ConvergenceNodeId,
    base_public_origins: &FxHashSet<OriginFunctionId>,
    base_private_identities: Option<&FxHashSet<ModulePrivateExecutableIdentity>>,
    targets: impl IntoIterator<Item = CallTarget>,
) {
    for target in targets {
        let callee = match target {
            CallTarget::Local(_) | CallTarget::External(_) | CallTarget::Callback(_) => None,
            CallTarget::CrossModule(origin) => {
                if !base_public_origins.contains(&origin) {
                    None
                } else {
                    record.active_public_callees.push(origin);
                    match caller.index() {
                        0 => None,
                        _ => Some(ConvergenceNodeId(0)),
                    }
                }
            }
            CallTarget::ModulePrivate(identity) => {
                let is_base_private =
                    base_private_identities.is_none_or(|identities| identities.contains(&identity));
                if !is_base_private {
                    None
                } else {
                    record.module_private_callees.push(identity);
                    match caller.index() {
                        0 => None,
                        _ => Some(ConvergenceNodeId(0)),
                    }
                }
            }
            CallTarget::Generated(identity) => {
                let callee = ids_by_generated.get(identity.as_ref()).copied();
                record.generated_callees.push(*identity);
                callee
            }
        };
        let Some(callee) = callee else {
            continue;
        };
        callers[callee.index()].push(caller);
    }
}

/// Run monotone summary convergence for one base HIR and its completed local sidecars.
#[allow(
    clippy::too_many_arguments,
    reason = "convergence keeps shared compilation context and independently mutable stage owners as separate borrows"
)]
pub(in crate::compiler_frontend::module_compilation) fn run_generated_summary_convergence(
    context: &ModuleCompilationContext<'_>,
    compiler: &mut CompilerFrontend<'_>,
    hir_module: &mut HirModule,
    function_link_facts: &mut HirModuleLinkFacts,
    generated_transaction: &mut GeneratedFunctionTransaction<'_>,
    bootstrap_borrow_analysis: BorrowCheckReport,
    type_environment: &mut TypeEnvironment,
    warnings: &mut DiagnosticBag,
    base_projection: &crate::compiler_frontend::canonical_type_identity::CanonicalTypeProjectionContext<'_>,
    deferred_validation: GeneratedValidation<'_>,
    selected_method_constraints: Vec<PendingMethodConstraint>,
    #[cfg(feature = "timers")] timing_context: Option<crate::timing::TimingContext>,
) -> Result<BorrowCheckReport, PreparedFailure> {
    #[cfg(feature = "detailed_timers")]
    let borrow_timing =
        BorrowTiming::when_detailed(BorrowTimingOwner::BaseConverge, timing_context);
    #[cfg(feature = "detailed_timers")]
    let generated_borrow_timing = borrow_timing.map(BorrowTiming::for_generated_recheck);
    let projection_registry = std::sync::Arc::clone(compiler.external_package_registry);
    let known = generated_transaction.known_functions();
    let base_public_origins = hir_module
        .function_ids_by_origin
        .keys()
        .cloned()
        .collect::<FxHashSet<_>>();
    let base_private_identities = hir_module
        .function_ids_by_private_origin
        .keys()
        .cloned()
        .collect::<FxHashSet<_>>();
    let failure_graph =
        |function_link_facts: &HirModuleLinkFacts,
         hir_module: &HirModule,
         generated_transaction: &GeneratedFunctionTransaction<'_>| {
            let mut convergence_model = ConvergenceModel::from_link_facts_for_base_callees(
                function_link_facts,
                generated_transaction.completed_link_facts(),
                &base_public_origins,
                &base_private_identities,
            );
            let has_failure_only_dependencies = convergence_model.include_failure_dependencies(
                hir_module,
                generated_transaction,
                &base_public_origins,
                &base_private_identities,
            );
            (convergence_model, has_failure_only_dependencies)
        };
    let (mut convergence_model, mut has_failure_only_dependencies) =
        failure_graph(function_link_facts, hir_module, generated_transaction);
    let mut checking = None;
    let mut pending_validation = Some(deferred_validation);
    let mut base_method_constraints =
        MethodConstraintSelections::Pending(selected_method_constraints);
    let mut generated_method_constraints = FxHashMap::default();
    let mut convergence_queue = VecDeque::new();
    let mut queued_nodes = vec![false; convergence_model.node_count()];
    for node_id in convergence_model.all_node_ids() {
        convergence_queue.push_back(node_id);
        queued_nodes[node_id.index()] = true;
    }

    let mut borrow_analysis = bootstrap_borrow_analysis;
    let mut phase = ConvergencePhase::Failure;
    let mut first_visits = convergence_model.node_count();
    loop {
        let Some(node_id) = convergence_queue.pop_front() else {
            if matches!(phase, ConvergencePhase::Diagnostics) {
                break;
            }
            // Unwind the executable DFS first. The settled lanes identify which
            // consumers are active, including closures formed in live handlers.
            let mut deferred = pending_validation
                .take()
                .expect("one pre-install proof barrier");
            let base_lanes = PendingFailureLanes {
                links: function_link_facts,
                hir: hir_module,
                report: &borrow_analysis,
            };
            base_method_constraints.retain_active(base_lanes);
            base_method_constraints
                .project(
                    Some(deferred.requester),
                    &mut generated_transaction.specialization_work,
                )
                .map_err(|failure| {
                    failure.prepare(&deferred.requester.frozen_identity_handle, compiler)
                })?;
            let base_checks = base_method_constraints.resolved();
            if deferred.selected.has_method_constraints()
                || base_checks
                    .iter()
                    .any(|check| matches!(check.method, SelectedMethod::Generic(_)))
            {
                let active = reachable_generated_sidecars(
                    function_link_facts,
                    generated_transaction,
                    Some(base_lanes),
                    |owner, transaction, pending| {
                        let checks = match owner {
                            None => base_checks,
                            Some(identity) => {
                                let Some((checks, validation)) =
                                    deferred.selected.method_projection_inputs(identity)
                                else {
                                    return Ok(());
                                };
                                let module = &transaction.sidecar(identity).module;
                                checks.retain_active(PendingFailureLanes {
                                    links: &module.link_facts.functions,
                                    hir: &module.executable.hir,
                                    report: &module.executable.borrow_analysis,
                                });
                                checks
                                    .project(
                                        validation.requester.as_ref(),
                                        &mut transaction.specialization_work,
                                    )
                                    .map_err(|failure| {
                                        failure.prepare(&validation.source_owner, compiler)
                                    })?;
                                checks.resolved()
                            }
                        };
                        pending.extend(checks.iter().filter_map(|check| match &check.method {
                            SelectedMethod::Generic(identity) => {
                                Some((identity.clone(), check.constraint.is_some()))
                            }
                            SelectedMethod::Source(_) | SelectedMethod::FallibleBuiltin(_) => None,
                        }));
                        Ok(())
                    },
                )?;
                if deferred.selected.materialise_method_proofs(
                    &active.all,
                    base_checks,
                    deferred.requester,
                    context,
                    generated_transaction,
                    &mut deferred.never_proofs,
                    compiler,
                    #[cfg(feature = "timers")]
                    timing_context,
                )? {
                    pending_validation = Some(deferred);
                    (convergence_model, has_failure_only_dependencies) =
                        failure_graph(function_link_facts, hir_module, generated_transaction);
                    first_visits = convergence_model.node_count();
                    queued_nodes.resize(first_visits, true);
                    queued_nodes.fill(true);
                    convergence_queue.extend(convergence_model.all_node_ids());
                    continue;
                }
                checking = Some(active);
            }
            if let Some((first_cyclic, diagnostic)) = deferred.never_proofs.cycle() {
                if first_cyclic >= deferred.never_proofs.requester_count() {
                    return Err(InfrastructureFailure::internal(CompilerStage::ProjectBuildAssembly,
                        "generated Never proof cycle has no requester declaration; recursive instantiation should have rejected it during materialisation").into());
                }
                return Err(capture_failure(diagnostic, warnings, None, None, compiler));
            }
            generated_method_constraints = deferred.selected.take_method_constraints();
            validate_convergence_failure_boundaries(
                compiler,
                base_lanes,
                generated_transaction,
                type_environment,
                warnings,
                &convergence_model,
                &mut checking,
            )?;
            if let Some(validation) = deferred.validation {
                validation.validate(
                    deferred.selected,
                    generated_transaction,
                    hir_module,
                    type_environment,
                    warnings,
                    FailureValidationInput {
                        context,
                        compiler,
                        base_requester: Some(deferred.requester),
                    },
                )?;
            }
            let receipts = install_convergence_lanes(
                compiler,
                hir_module,
                generated_transaction,
                &borrow_analysis,
                type_environment,
                &convergence_model,
                #[cfg(feature = "timers")]
                timing_context,
            )?;
            // Capture old executable edges before replacing any block-indexed link facts.
            let links_changed = receipts
                .iter()
                .any(|receipt| receipt.link_facts_need_refresh);
            let old_edges = links_changed.then(|| {
                AllocationGraph::new(
                    hir_module,
                    function_link_facts,
                    generated_transaction,
                    &convergence_model,
                )
            });
            if receipts[0].link_facts_need_refresh {
                *function_link_facts = collect_module_function_link_facts(hir_module)
                    .map_err(PreparedFailure::from)?;
            }
            for (node, identity) in convergence_model.generated_nodes() {
                if receipts[node.index()].link_facts_need_refresh {
                    let module = &mut generated_transaction.sidecar_mut(identity).module;
                    module.link_facts.functions =
                        collect_module_function_link_facts(&module.executable.hir)
                            .map_err(PreparedFailure::from)?;
                }
            }
            // Failure inference can read a dormant call's escape bit without installing an
            // error ABI at that site. After lane installation, deliver allocation facts only
            // along the final executable edges, whose result contracts were rewritten with HIR.
            if has_failure_only_dependencies
                || receipts
                    .iter()
                    .any(|receipt| !receipt.newly_executable_handlers.is_empty())
            {
                convergence_model = ConvergenceModel::from_link_facts_for_base_callees(
                    function_link_facts,
                    generated_transaction.completed_link_facts(),
                    &base_public_origins,
                    &base_private_identities,
                );
            }
            let edges = AllocationGraph::new(
                hir_module,
                function_link_facts,
                generated_transaction,
                &convergence_model,
            );
            {
                #[cfg(feature = "detailed_timers")]
                crate::timing_scope_attributed!(
                    _graph_reset,
                    crate::timing::TimingMetric::FrontendBorrowGraphReset,
                    timing_context,
                );
                reset_final_call_metadata(
                    hir_module,
                    generated_transaction,
                    &mut borrow_analysis,
                    &convergence_model,
                    old_edges.as_ref().unwrap_or(&edges),
                    &edges,
                    &receipts,
                );
            }
            for (index, receipt) in receipts.iter().enumerate() {
                if receipt.newly_executable_handlers.is_empty() {
                    continue;
                }
                // A routed handler can expose Invoke/NeverCall targets that did not need
                // an installed contract in the earlier failure-inference graph.
                let owner = ConvergenceNodeId(index);
                let inputs = direct_convergence_summaries(
                    &convergence_model,
                    owner,
                    generated_transaction,
                    hir_module,
                    &borrow_analysis,
                )
                .map_err(PreparedFailure::from)?;
                let (hir, types, projection) =
                    match convergence_model.node(owner).expect("receipt owner") {
                        ConvergenceNode::BaseModule => {
                            (&mut *hir_module, &*type_environment, Some(base_projection))
                        }
                        ConvergenceNode::Generated(identity) => {
                            let module = &mut generated_transaction.sidecar_mut(identity).module;
                            (
                                &mut module.executable.hir,
                                &module.executable.type_environment,
                                None,
                            )
                        }
                    };
                install_convergence_summaries_with_ordered(
                    hir,
                    &inputs.generated,
                    &inputs.active_public,
                    &inputs.module_private,
                    &inputs.ordered,
                    Some(CommittedInputLayouts {
                        known,
                        types,
                        base_projection: projection,
                        registry: &projection_registry,
                    }),
                )
                .map_err(PreparedFailure::from)?;
            }
            stabilize_final_call_metadata(
                compiler,
                hir_module,
                type_environment,
                generated_transaction,
                &mut borrow_analysis,
                warnings,
                &convergence_model,
                &edges,
                base_projection,
                #[cfg(feature = "timers")]
                timing_context,
            )?;
            phase = ConvergencePhase::Diagnostics;
            first_visits = convergence_model.node_count();
            for node_id in convergence_model.all_node_ids() {
                enqueue_convergence_node(node_id, &mut convergence_queue, &mut queued_nodes);
            }
            continue;
        };
        queued_nodes[node_id.index()] = false;
        let first_visit = first_visits != 0;
        first_visits = first_visits.saturating_sub(1);
        let node = convergence_model.node(node_id).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "convergence queue received unknown node {node_id:?}"
            )
        });
        let direct_summaries = direct_convergence_summaries(
            &convergence_model,
            node_id,
            generated_transaction,
            hir_module,
            &borrow_analysis,
        )
        .map_err(PreparedFailure::from)?;

        match node {
            ConvergenceNode::BaseModule => {
                let input_changes = install_convergence_summaries_with_ordered(
                    hir_module,
                    &direct_summaries.generated,
                    &direct_summaries.active_public,
                    &direct_summaries.module_private,
                    &direct_summaries.ordered,
                    Some(CommittedInputLayouts {
                        known,
                        types: type_environment,
                        base_projection: Some(base_projection),
                        registry: &projection_registry,
                    }),
                )
                .map_err(PreparedFailure::from)?;
                let Some(visit) = BorrowVisit::select(phase, first_visit, &input_changes) else {
                    continue;
                };
                if let BorrowVisit::Check = visit {
                    increment_convergence_counter(
                        FrontendCounter::ConvergenceInitialBaseBorrowPasses,
                    );
                } else if matches!(visit, BorrowVisit::RefreshMutation) {
                    increment_convergence_counter(FrontendCounter::ConvergenceBaseBorrowPasses);
                }
                let previous_summaries = timed_stage_attributed!(
                    crate::timing::TimingMetric::FrontendBorrowConverge,
                    timing_context,
                    visit.update(
                        compiler,
                        hir_module,
                        type_environment,
                        warnings,
                        None,
                        &mut borrow_analysis,
                        base_projection,
                        true,
                        #[cfg(feature = "detailed_timers")]
                        borrow_timing,
                    )
                )?;
                let Some(previous_summaries) = previous_summaries else {
                    continue;
                };
                let summary_changes = base_summary_changes_with_ordered(
                    hir_module,
                    &previous_summaries,
                    &borrow_analysis.analysis.public_call_summaries,
                    |id| borrow_analysis.metadata.ordered_descriptor(id),
                )
                .map_err(PreparedFailure::from)?;
                if !summary_changes.is_empty() {
                    enqueue_base_dependents(
                        &convergence_model,
                        &summary_changes,
                        &mut convergence_queue,
                        &mut queued_nodes,
                    );
                }
            }
            ConvergenceNode::Generated(identity) => {
                let identity = identity.as_ref();
                let source_identity_handle = FrozenIdentityHandle::for_domain(
                    identity.declaration().module_origin().package().clone(),
                );
                let summary = {
                    let (sidecar, sidecar_warnings) =
                        generated_transaction.sidecar_and_warnings_mut(identity);
                    let input_changes = install_convergence_summaries_with_ordered(
                        &mut sidecar.module.executable.hir,
                        &direct_summaries.generated,
                        &direct_summaries.active_public,
                        &direct_summaries.module_private,
                        &direct_summaries.ordered,
                        Some(CommittedInputLayouts {
                            known,
                            types: &sidecar.module.executable.type_environment,
                            base_projection: None,
                            registry: &projection_registry,
                        }),
                    )
                    .map_err(PreparedFailure::from)?;
                    let Some(visit) = BorrowVisit::select(phase, first_visit, &input_changes)
                    else {
                        continue;
                    };
                    if matches!(visit, BorrowVisit::Check | BorrowVisit::RefreshMutation) {
                        increment_convergence_counter(
                            FrontendCounter::ConvergenceGeneratedSidecarBorrowPasses,
                        );
                    }
                    let executable = &mut sidecar.module.executable;
                    timed_stage_attributed!(
                        crate::timing::TimingMetric::FrontendGeneratedBorrowRecheck,
                        timing_context,
                        crate::compiler_frontend::ast::generic_functions::with_registered_type_projection(
                            &executable.type_environment,
                            &projection_registry,
                            |projection| visit.update(
                                compiler,
                                &executable.hir,
                                &executable.type_environment,
                                sidecar_warnings,
                                Some(&source_identity_handle),
                                &mut executable.borrow_analysis,
                                projection,
                                false,
                                #[cfg(feature = "detailed_timers")]
                                generated_borrow_timing,
                            ),
                        )
                    )?;
                    let summary = generated_root_summary(identity, &sidecar.module);
                    if (first_visit
                        && matches!(visit, BorrowVisit::InferFailure)
                        && !summary.escapes_builtin_failure)
                        || (matches!(visit, BorrowVisit::Check)
                            && summary.parameters.iter().all(|parameter| {
                                parameter.mutation == PublicCallMutationEffect::NoWrite
                            }))
                    {
                        // The first failure/diagnostic visit can only set its own component.
                        continue;
                    }
                    summary.clone()
                };
                if update_generated_summary(generated_transaction, identity, summary)
                    .map_err(PreparedFailure::from)?
                {
                    enqueue_convergence_callers(
                        &convergence_model,
                        node_id,
                        &mut convergence_queue,
                        &mut queued_nodes,
                    );
                }
            }
        }
    }

    settle_failure_facts(hir_module, &borrow_analysis);
    for node_id in convergence_model.generated_node_ids() {
        let Some(ConvergenceNode::Generated(identity)) = convergence_model.node(node_id) else {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "generated convergence node has no generated identity"
            );
        };
        let executable = &mut generated_transaction
            .sidecar_mut(identity)
            .module
            .executable;
        settle_failure_facts(&mut executable.hir, &executable.borrow_analysis);
    }

    // Phase B owns the proof bits. Run it only after allocation, diagnostic transfer, and
    // mutation effects are settled, and do not rebuild a summary afterwards.
    crate::compiler_frontend::module_compilation::generated::constraint_convergence::
        converge_constraint_summaries(
            hir_module,
            &mut borrow_analysis,
            generated_transaction,
            compiler.external_package_registry.as_ref(),
        )
        .map_err(PreparedFailure::from)?;

    // Proof-only bodies discharge contracts but never become executable dependencies.
    let reachable_sidecars = if generated_transaction
        .completed_link_facts()
        .next()
        .is_some()
    {
        reachable_generated_sidecars(
            function_link_facts,
            generated_transaction,
            None,
            |_, _, _| Ok(()),
        )?
        .all
    } else {
        FxHashSet::default()
    };
    let active = |identity: &GeneratedFunctionIdentity| {
        checking
            .as_ref()
            .is_some_and(|set| set.all.contains(identity))
    };
    let method_constraints_for = |site: &ConstraintModuleSite| match site {
        ConstraintModuleSite::Base => base_method_constraints.resolved(),
        ConstraintModuleSite::Sidecar(identity) if active(identity) => generated_method_constraints
            .get(identity)
            .map_or(&[][..], MethodConstraintSelections::resolved),
        ConstraintModuleSite::Sidecar(_) => &[][..],
    };
    let has_method_constraints = !base_method_constraints.resolved().is_empty()
        || generated_method_constraints.keys().any(active);

    // Both boundary types read final HIR and settled summaries, never the backend proof table.
    // Report a failed selection before its caller's own boundary so the violation identifies
    // the method and the requirement.
    let verification = ConstraintUniverse::build(
        hir_module,
        &borrow_analysis,
        generated_transaction,
        compiler.external_package_registry.as_ref(),
        has_method_constraints,
    )
    .map_err(PreparedFailure::from)?
    .and_then(|universe| {
        universe.verify(
            method_constraints_for,
            generated_transaction,
            compiler.source_files.as_ref(),
            &mut compiler.string_table,
            &compiler.path_fork,
        )
    });
    if let Some(failure) = verification {
        let ConstraintFailure { site, diagnostics } = failure;
        let environment = match &site {
            ConstraintModuleSite::Base => Some(&*type_environment),
            ConstraintModuleSite::Sidecar(identity) => Some(
                &generated_transaction
                    .sidecar(identity)
                    .module
                    .executable
                    .type_environment,
            ),
        };
        return Err(PreparedFailure::capture_diagnosed(
            diagnostics,
            compiler.string_table.take_for_handoff(),
            environment,
            Some(Arc::new(compiler.path_fork.shared_table())),
        ));
    }

    for node_id in convergence_model.generated_node_ids() {
        let Some(ConvergenceNode::Generated(identity)) = convergence_model.node(node_id) else {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "generated convergence node has no generated identity"
            );
        };
        if !reachable_sidecars.contains(identity.as_ref()) {
            continue;
        }
        let sidecar = generated_transaction.sidecar_mut(identity);
        retain_live_call_summaries(
            &mut sidecar.module.executable.hir,
            &sidecar.module.link_facts.functions,
        );
        // The publication owner computes the proof table once, from the final HIR after every
        // rewrite and summary refresh above, so the paired facts match what gets published.
        sidecar.module.executable.numeric_proofs = analyse_numeric_proofs(
            &sidecar.module.executable.hir,
            &sidecar.module.executable.type_environment,
        );
        // The unchanged lane shares this barrier: every newly completed sidecar
        // releases spare construction capacity before the transaction publishes it.
        sidecar.module.executable.hir.expressions.freeze();
    }
    retain_live_call_summaries(hir_module, function_link_facts);
    generated_transaction.retain_reachable_sidecars(&reachable_sidecars);
    // Only executable sidecars survive this transaction. Rebuild their availability facts from
    // the final selected root, after failure-lane rewrites and validation-only demand removal.
    for node_id in convergence_model.generated_node_ids() {
        let Some(ConvergenceNode::Generated(identity)) = convergence_model.node(node_id) else {
            continue;
        };
        if !reachable_sidecars.contains(identity.as_ref()) {
            continue;
        }
        let sidecar = generated_transaction.sidecar_mut(identity);
        let root = sidecar
            .module
            .executable
            .hir
            .function_ids_by_generated
            .get(identity.as_ref())
            .copied()
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated sidecar {identity:?} lost its selected root before publication"
                )
            });
        let reachability = collect_reachability_from_function_link_facts(
            &sidecar.module.link_facts.functions,
            &[root],
        )?;
        let registry = &sidecar.module.link_facts.external_package_registry;
        let package_ids = collect_external_import_package_ids(
            reachability.reachable_external_calls.iter(),
            registry,
        );
        sidecar.module.link_facts.external_import_candidates =
            collect_external_import_candidates_for_packages(
                &package_ids,
                context.external_dependency_resolution_table,
                context.builder_runtime_packages,
                registry,
            )?;
    }
    Ok(borrow_analysis)
}

/// Discard closed routes and keep the ordered executable witnesses for the settled world.
fn settle_failure_facts(hir: &mut HirModule, report: &BorrowCheckReport) {
    let mut functions = std::mem::take(&mut hir.function_failure_facts);
    for facts in functions.values_mut() {
        let mut evaluation = FailurePredicateEvaluation::new(&facts.predicates, &[]);
        facts.contributors.retain_mut(|contributor| {
            let live = failure_condition_holds(
                hir,
                report,
                &mut evaluation,
                contributor.condition,
                SummaryRequirement::Required,
            );
            contributor.condition = EquationPredicate::Always;
            live
        });
        facts.assertion_message_calls = Vec::new();
        facts.deferred_custom_catches = Vec::new();
        facts.predicates = Vec::new();
    }
    hir.function_failure_facts = functions;
}

fn retain_live_call_summaries(hir: &mut HirModule, link_facts: &HirModuleLinkFacts) {
    let mut live_imported = FxHashSet::default();
    let mut live_private = FxHashSet::default();
    let mut live_generated = FxHashSet::default();
    for target in link_facts.direct_call_targets() {
        match target {
            CallTarget::CrossModule(identity) => {
                live_imported.insert(identity);
            }
            CallTarget::ModulePrivate(identity) => {
                live_private.insert(identity);
            }
            CallTarget::Generated(identity) => {
                live_generated.insert(*identity);
            }
            CallTarget::Local(_) | CallTarget::External(_) | CallTarget::Callback(_) => {}
        }
    }
    hir.imported_call_summaries
        .retain(|identity, _| live_imported.contains(identity));
    hir.module_private_call_summaries
        .retain(|identity, _| live_private.contains(identity));
    hir.generated_call_summaries
        .retain(|identity, _| live_generated.contains(identity));
    let live_ordered = |target: &CallTarget| match target {
        CallTarget::CrossModule(origin) => live_imported.contains(origin),
        CallTarget::ModulePrivate(identity) => live_private.contains(identity),
        CallTarget::Generated(identity) => live_generated.contains(identity.as_ref()),
        CallTarget::Callback(_) => true,
        CallTarget::Local(_) | CallTarget::External(_) => false,
    };
    hir.ordered_call_descriptors
        .retain(|target, _| live_ordered(target));
    hir.ordered_formal_abis
        .retain(|target, _| live_ordered(target));
    hir.ordered_void_helpers.retain(|identity, _| {
        live_generated.contains(identity) || hir.function_ids_by_generated.contains_key(identity)
    });
}

#[derive(Clone, Copy)]
pub(super) struct PendingFailureLanes<'a> {
    pub(super) links: &'a HirModuleLinkFacts,
    pub(super) hir: &'a HirModule,
    pub(super) report: &'a BorrowCheckReport,
}

impl PendingFailureLanes<'_> {
    fn opens_handler(self, target: &CallTarget) -> bool {
        if require_call_failure(target, retained_call_failure(self.hir, self.report, target)) {
            return true;
        }
        let CallTarget::Local(function) = target else {
            return false;
        };
        // Local closures retain their declared callback lane even without inferred failure.
        matches!(
            self.hir.function_origins.get(function),
            Some(HirFunctionOrigin::Closure { .. })
        ) && matches!(
            function_failure_facts(self.hir, *function).boundary,
            HirBuiltinFailureBoundary::InferPrivate
        )
    }
}

/// Holds the requester's local selections until both that owner and its consumers are active.
/// Each owner's proof keys are projected once, even when new proof bodies extend convergence.
pub(super) enum MethodConstraintSelections {
    Pending(Vec<PendingMethodConstraint>),
    Resolved(Vec<SelectedMethodConstraint>),
}

impl MethodConstraintSelections {
    pub(super) fn retain_active(&mut self, lanes: PendingFailureLanes<'_>) {
        match self {
            Self::Pending(checks) => retain_active_selections(checks, lanes),
            Self::Resolved(checks) => retain_active_selections(checks, lanes),
        }
    }

    pub(super) fn project(
        &mut self,
        requester: Option<&ModuleMaterialisationPreparation>,
        work: &mut GeneratedSpecializationWork,
    ) -> Result<(), GeneratedRequestProjectionFailure> {
        if let Self::Pending(checks) = self {
            *self = Self::Resolved(canonicalize_selected_method_constraints(
                std::mem::take(checks),
                requester,
                work,
            )?);
        }
        Ok(())
    }

    pub(super) fn resolved(&self) -> &[SelectedMethodConstraint] {
        let Self::Resolved(checks) = self else {
            crate::compiler_bug!(
                CompilerStage::GenericMaterialisation,
                "Unprojected method selections reached constraint verification"
            );
        };
        checks
    }
}

/// Late failure convergence may close recovery containing a call, a nominal application or
/// their enclosing closure. Unconditional declaration obligations have no executable owner.
fn retain_active_selections<Method>(
    checks: &mut Vec<SelectedMethodConstraint<Method>>,
    lanes: PendingFailureLanes<'_>,
) {
    if !checks.iter().any(|check| check.consumer.is_some()) {
        return;
    }
    let mut generated = FxHashMap::default();
    let mut handlers = FxHashSet::default();
    let opens_handler = |target: &CallTarget| lanes.opens_handler(target);
    let pending = PendingCatchEdges {
        hir: lanes.hir,
        opens_handler: &opens_handler,
    };
    lanes
        .links
        .for_each_executable_method_consumer(pending, |consumer| match consumer {
            SelectedMethodConsumer::Generated((identity, span)) => {
                if !generated.contains_key(identity) {
                    generated.insert(identity.clone(), span);
                }
            }
            SelectedMethodConsumer::CatchHandler(scope) => {
                handlers.insert(scope);
            }
        });
    checks.retain_mut(|check| match &check.consumer {
        Some(SelectedMethodConsumer::Generated(identity)) => {
            // A single materialisation can be requested at several sites. The first AST
            // spelling may be a closed handler or a call erased by constant folding.
            let Some(span) = generated.get(identity) else {
                return false;
            };
            if let Some(span) = span {
                check.site.span = *span;
            }
            true
        }
        Some(SelectedMethodConsumer::CatchHandler(scope)) => handlers.contains(scope),
        None => true,
    });
}

#[derive(Default)]
struct ActiveSidecars {
    all: FxHashSet<GeneratedFunctionIdentity>,
    // A guarantee on an uncalled method named `to_string` does not promise a cast.
    // An executable edge or an infallible core bound supersedes that weaker demand.
    guarantee_only: FxHashSet<GeneratedFunctionIdentity>,
}

fn reachable_generated_sidecars(
    base_link_facts: &HirModuleLinkFacts,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    base_lanes: Option<PendingFailureLanes<'_>>,
    mut append_proofs: impl FnMut(
        Option<&GeneratedFunctionIdentity>,
        &mut GeneratedFunctionTransaction<'_>,
        &mut VecDeque<(GeneratedFunctionIdentity, bool)>,
    ) -> Result<(), PreparedFailure>,
) -> Result<ActiveSidecars, PreparedFailure> {
    let mut pending = VecDeque::new();
    append_proofs(None, transaction, &mut pending)?;
    append_reachable_generated_calls(base_link_facts, base_lanes, &mut pending);

    let mut reachable = ActiveSidecars::default();
    while let Some((identity, guarantee_only)) = pending.pop_front() {
        if reachable.all.contains(&identity) {
            if !guarantee_only {
                reachable.guarantee_only.remove(&identity);
            }
            continue;
        }
        if guarantee_only {
            reachable.guarantee_only.insert(identity.clone());
        }
        // Published dependencies are already retained by their immutable owner.
        if transaction.request_id(&identity).is_some() {
            append_proofs(Some(&identity), transaction, &mut pending)?;
            if let Some(record) = transaction.summary_record(&identity) {
                let module = &record.sidecar.module;
                let lanes = base_lanes.map(|_| PendingFailureLanes {
                    links: &module.link_facts.functions,
                    hir: &module.executable.hir,
                    report: &module.executable.borrow_analysis,
                });
                append_reachable_generated_calls(&module.link_facts.functions, lanes, &mut pending);
            }
        }
        reachable.all.insert(identity);
    }
    Ok(reachable)
}

fn append_reachable_generated_calls(
    link_facts: &HirModuleLinkFacts,
    pending_lanes: Option<PendingFailureLanes<'_>>,
    pending: &mut VecDeque<(GeneratedFunctionIdentity, bool)>,
) {
    let append =
        |identity: &GeneratedFunctionIdentity| pending.push_back((identity.clone(), false));
    if let Some(lanes) = pending_lanes.filter(|lanes| !lanes.hir.catch_protected_calls.is_empty()) {
        // Project latent catch edges without rewriting invalid closed boundaries before diagnostics.
        let opens_handler = |target: &CallTarget| lanes.opens_handler(target);
        let catch_edges = PendingCatchEdges {
            hir: lanes.hir,
            opens_handler: &opens_handler,
        };
        link_facts.for_each_executable_generated_call(Some(catch_edges), append);
    } else {
        link_facts.for_each_executable_generated_call(None, append);
    }
}

fn validate_convergence_failure_boundaries(
    compiler: &mut CompilerFrontend<'_>,
    base_lanes: PendingFailureLanes<'_>,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    type_environment: &TypeEnvironment,
    warnings: &mut DiagnosticBag,
    model: &ConvergenceModel,
    reachable_sidecars: &mut Option<ActiveSidecars>,
) -> Result<(), PreparedFailure> {
    // First report an invalid conversion at its method, not a downstream consequence at a
    // different closed boundary. This order also applies when its caller is in the base HIR.
    for check in [
        FailureBoundaryDiagnostic::Conversion,
        FailureBoundaryDiagnostic::Ordinary,
    ] {
        validate_builtin_failure_boundaries(
            compiler,
            base_lanes.hir,
            base_lanes.report,
            type_environment,
            warnings,
            None,
            check,
        )?;
        for (_, identity) in model.generated_nodes() {
            // A conversion is demanded by an executable call or an infallible core bound.
            // Ordinary source obligations still apply to validation-only sidecars.
            if matches!(check, FailureBoundaryDiagnostic::Conversion) {
                let hir = &transaction.sidecar(identity).module.executable.hir;
                let has_conversion = hir
                    .function_failure_facts
                    .values()
                    .any(|facts| facts.infallible_cast_evidence.is_some());
                if !has_conversion {
                    continue;
                }
                if reachable_sidecars.is_none() {
                    *reachable_sidecars = Some(reachable_generated_sidecars(
                        base_lanes.links,
                        transaction,
                        Some(base_lanes),
                        |_, _, _| Ok(()),
                    )?);
                }
                let reachable = reachable_sidecars
                    .as_ref()
                    .expect("reachability was installed above");
                if !reachable.all.contains(identity) || reachable.guarantee_only.contains(identity)
                {
                    continue;
                }
            }
            let (sidecar, sidecar_warnings) = transaction.sidecar_and_warnings_mut(identity);
            let executable = &sidecar.module.executable;
            validate_builtin_failure_boundaries(
                compiler,
                &executable.hir,
                &executable.borrow_analysis,
                &executable.type_environment,
                sidecar_warnings,
                Some(sidecar.source_owner()),
                check,
            )?;
        }
    }
    Ok(())
}

/// Install lanes only after source obligations are closed, retaining each exact receipt.
fn install_convergence_lanes(
    compiler: &mut CompilerFrontend<'_>,
    hir: &mut HirModule,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    report: &BorrowCheckReport,
    type_environment: &mut TypeEnvironment,
    model: &ConvergenceModel,
    #[cfg(feature = "timers")] timing_context: Option<crate::timing::TimingContext>,
) -> Result<Vec<PrivateFailureLaneReceipt>, PreparedFailure> {
    let mut receipts = Vec::with_capacity(model.node_count());
    receipts.push(install_validated_failure_lanes(
        compiler,
        hir,
        report,
        type_environment,
        None,
        #[cfg(feature = "timers")]
        timing_context,
    )?);
    for (_, identity) in model.generated_nodes() {
        let source_owner = FrozenIdentityHandle::for_domain(
            identity.declaration().module_origin().package().clone(),
        );
        let sidecar = transaction.sidecar_mut(identity);
        let executable = &mut sidecar.module.executable;
        receipts.push(install_validated_failure_lanes(
            compiler,
            &mut executable.hir,
            &executable.borrow_analysis,
            &mut executable.type_environment,
            Some(&source_owner),
            #[cfg(feature = "timers")]
            timing_context,
        )?);
    }
    Ok(receipts)
}

fn install_validated_failure_lanes(
    compiler: &mut CompilerFrontend<'_>,
    hir: &mut HirModule,
    report: &BorrowCheckReport,
    type_environment: &mut TypeEnvironment,
    source_owner: Option<&FrozenIdentityHandle>,
    #[cfg(feature = "timers")] timing_context: Option<crate::timing::TimingContext>,
) -> Result<PrivateFailureLaneReceipt, PreparedFailure> {
    timed_stage_attributed!(
        if source_owner.is_some() {
            crate::timing::TimingMetric::FrontendGeneratedBorrowRecheck
        } else {
            crate::timing::TimingMetric::FrontendBorrowConverge
        },
        timing_context,
        {
            #[cfg(feature = "detailed_timers")]
            crate::timing_scope_attributed!(
                _lane_install,
                if source_owner.is_some() {
                    crate::timing::TimingMetric::FrontendGeneratedBorrowLaneInstall
                } else {
                    crate::timing::TimingMetric::FrontendBorrowConvergeLaneInstall
                },
                timing_context,
            );
            install_private_failure_lanes(
                hir,
                report,
                type_environment,
                compiler.external_package_registry.as_ref(),
            )
        }
    )
    .map_err(|failure| match failure {
        HirConstructionFailure::Diagnosed(mut diagnostic) => {
            if let Some(owner) = source_owner {
                diagnostic.attach_frozen_identity_handle_if_missing(owner.clone());
            }
            PreparedFailure::capture_diagnosed(
                DiagnosticBag::from(diagnostic),
                compiler.string_table.take_for_handoff(),
                Some(type_environment),
                Some(Arc::new(compiler.path_fork.shared_table())),
            )
        }
        HirConstructionFailure::Infrastructure(error) => PreparedFailure::from(error),
    })
}

#[derive(Clone, Copy)]
enum ConvergencePhase {
    Failure,
    Diagnostics,
}

#[derive(Clone, Copy)]
enum BorrowVisit {
    InferFailure,
    Check,
    RefreshMutation,
}

impl BorrowVisit {
    fn select(
        phase: ConvergencePhase,
        first_visit: bool,
        changes: &CallInputChanges,
    ) -> Option<Self> {
        match phase {
            ConvergencePhase::Failure if first_visit || changes.failure => Some(Self::InferFailure),
            ConvergencePhase::Diagnostics if first_visit => Some(Self::Check),
            ConvergencePhase::Diagnostics if changes.mutation => Some(Self::RefreshMutation),
            _ => None,
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "convergence shares the same update for base and generated reports"
    )]
    fn update(
        self,
        compiler: &mut CompilerFrontend<'_>,
        hir: &HirModule,
        types: &TypeEnvironment,
        warnings: &mut DiagnosticBag,
        owner: Option<&FrozenIdentityHandle>,
        report: &mut BorrowCheckReport,
        projection: &CanonicalTypeProjectionContext<'_>,
        compare_base_summaries: bool,
        #[cfg(feature = "detailed_timers")] timing: Option<BorrowTiming>,
    ) -> Result<Option<FxHashMap<FunctionId, PublicCallSummary>>, PreparedFailure> {
        let previous =
            compare_base_summaries.then(|| report.analysis.public_call_summaries.clone());
        match self {
            Self::InferFailure => infer_builtin_failure_summaries(hir, report),
            Self::Check => check_borrows(
                compiler,
                hir,
                types,
                warnings,
                owner,
                report,
                projection,
                #[cfg(feature = "detailed_timers")]
                timing,
            )?,
            Self::RefreshMutation => refresh_call_mutation_effects(
                compiler,
                hir,
                types,
                warnings,
                owner,
                report,
                #[cfg(feature = "detailed_timers")]
                timing,
            )?,
        }
        Ok(previous)
    }
}

/// Stable base identities whose exact summaries widened during one borrow pass.
#[derive(Debug)]
pub(crate) struct BaseSummaryChanges {
    pub(crate) public: Vec<OriginFunctionId>,
    pub(crate) module_private: Vec<ModulePrivateExecutableIdentity>,
}

impl BaseSummaryChanges {
    pub(crate) fn is_empty(&self) -> bool {
        self.public.is_empty() && self.module_private.is_empty()
    }
}

/// Exact direct-call summaries needed to analyze one convergence node.
pub(crate) struct DirectConvergenceSummaries {
    pub(crate) generated: Vec<(GeneratedFunctionIdentity, PublicCallSummary)>,
    pub(crate) active_public: Vec<(OriginFunctionId, PublicCallSummary)>,
    pub(crate) module_private: Vec<(ModulePrivateExecutableIdentity, PublicCallSummary)>,
    ordered: FxHashMap<CallTarget, Arc<OrderedDescriptor>>,
}

pub(crate) fn direct_convergence_summaries(
    model: &ConvergenceModel,
    node_id: ConvergenceNodeId,
    transaction: &GeneratedFunctionTransaction<'_>,
    base_hir: &HirModule,
    base_borrow_analysis: &BorrowCheckReport,
) -> Result<DirectConvergenceSummaries, InfrastructureFailure> {
    let generated_callees = model.generated_callees(node_id).unwrap_or_else(|| {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "convergence model is missing generated callees for node {node_id:?}"
        )
    });
    let mut ordered = FxHashMap::default();
    let generated_summaries = generated_callees
        .iter()
        .map(|identity| {
            let record = transaction.summary_record(identity).unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "convergence node {node_id:?} has no exact generated summary for {identity:?}"
                )
            });
            if let Some(descriptor) = record.ordered_descriptor() {
                ordered.insert(
                    CallTarget::Generated(Box::new(identity.clone())),
                    descriptor.clone(),
                );
            }
            (identity.clone(), record.summary.clone())
        })
        .collect();

    let active_public_callees = model.active_public_callees(node_id).unwrap_or_else(|| {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "convergence model is missing active public callees for node {node_id:?}"
        )
    });
    let active_public_summaries = active_public_callees
        .iter()
        .map(|origin| {
            let function_id = base_hir
                .function_ids_by_origin
                .get(origin)
                .copied()
                .unwrap_or_else(|| {
                    crate::compiler_bug!(
                        CompilerStage::ProjectBuildAssembly,
                        "active base public origin {origin:?} has no HIR function identity"
                    )
                });
            if let Some(descriptor) = base_borrow_analysis
                .metadata
                .ordered_descriptor(function_id)
            {
                ordered.insert(CallTarget::CrossModule(origin.clone()), descriptor.clone());
            }
            let summary = base_borrow_analysis
                .analysis
                .public_call_summaries
                .get(&function_id)
                .cloned()
                .unwrap_or_else(|| {
                    crate::compiler_bug!(
                        CompilerStage::ProjectBuildAssembly,
                        "active base public function {function_id:?} has no exact borrow summary"
                    )
                });
            Ok::<_, InfrastructureFailure>((origin.clone(), summary))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let private_callees = model.module_private_callees(node_id).unwrap_or_else(|| {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "convergence model is missing module-private callees for node {node_id:?}"
        )
    });
    let private_summaries = private_callees
        .iter()
        .map(|identity| {
            let function_id = base_hir
                .function_ids_by_private_origin
                .get(identity)
                .copied()
                .unwrap_or_else(|| {
                    crate::compiler_bug!(
                        CompilerStage::ProjectBuildAssembly,
                        "active base private identity {identity:?} has no HIR function identity"
                    )
                });
            if let Some(descriptor) = base_borrow_analysis
                .metadata
                .ordered_descriptor(function_id)
            {
                ordered.insert(
                    CallTarget::ModulePrivate(identity.clone()),
                    descriptor.clone(),
                );
            }
            let summary = base_borrow_analysis
                .analysis
                .public_call_summaries
                .get(&function_id)
                .cloned()
                .unwrap_or_else(|| {
                    crate::compiler_bug!(
                        CompilerStage::ProjectBuildAssembly,
                        "active base private function {function_id:?} has no exact borrow summary"
                    )
                });
            Ok::<_, InfrastructureFailure>((identity.clone(), summary))
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(DirectConvergenceSummaries {
        generated: generated_summaries,
        active_public: active_public_summaries,
        module_private: private_summaries,
        ordered,
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
struct CallInputChanges {
    #[cfg(test)]
    allocation: bool,
    failure: bool,
    mutation: bool,
}

#[cfg(test)]
impl CallInputChanges {
    fn allocations_changed(&self) -> bool {
        self.allocation
    }
}

/// Install exact inputs for the two analyses that consume the call contract. Escape bits are
/// installed too, but only failure inference reads them before lane delivery is rewritten.
#[cfg(test)]
fn install_convergence_summaries(
    hir: &mut HirModule,
    generated_summaries: &[(GeneratedFunctionIdentity, PublicCallSummary)],
    active_public_summaries: &[(OriginFunctionId, PublicCallSummary)],
    private_summaries: &[(ModulePrivateExecutableIdentity, PublicCallSummary)],
) -> Result<CallInputChanges, InfrastructureFailure> {
    install_convergence_summaries_with_ordered(
        hir,
        generated_summaries,
        active_public_summaries,
        private_summaries,
        &FxHashMap::default(),
        None,
    )
}

fn install_convergence_summaries_with_ordered(
    hir: &mut HirModule,
    generated_summaries: &[(GeneratedFunctionIdentity, PublicCallSummary)],
    active_public_summaries: &[(OriginFunctionId, PublicCallSummary)],
    private_summaries: &[(ModulePrivateExecutableIdentity, PublicCallSummary)],
    ordered: &FxHashMap<CallTarget, Arc<OrderedDescriptor>>,
    committed: Option<CommittedInputLayouts<'_>>,
) -> Result<CallInputChanges, InfrastructureFailure> {
    // Resolve all retained copies before writing any input in this delivery.
    let check_revision = !ordered.is_empty() || !hir.ordered_call_descriptors.is_empty();
    let validate = |previous: Option<&PublicCallSummary>,
                    summary: &PublicCallSummary,
                    target: &dyn Fn() -> CallTarget| {
        if !check_revision {
            return preflight_allocation_input_with_ordered(previous, summary, None, || {
                hir.call_result_contracts.get(&target())
            });
        }
        let target = target();
        let expected = ordered.get(&target);
        if expected.is_some_and(|descriptor| !descriptor.provider.matches_target(&target)) {
            return Err(allocation_error(
                "ordered descriptor belongs to a different stable provider",
            ));
        }
        allocation::preflight_ordered_revision(
            hir.ordered_call_descriptors.get(&target),
            expected,
        )?;
        if let Some(descriptor) = expected {
            let layouts = committed
                .as_ref()
                .ok_or_else(|| allocation_error("ordered input has no receiver layout owner"))?;
            layouts.preflight(hir, &target, previous, summary, descriptor)
        } else {
            preflight_allocation_input_with_ordered(previous, summary, None, || {
                hir.call_result_contracts.get(&target)
            })
        }
    };
    preflight_call_inputs(
        &hir.generated_call_summaries,
        generated_summaries,
        |previous, summary, identity| {
            validate(previous, summary, &|| {
                CallTarget::Generated(Box::new(identity.clone()))
            })
        },
    )?;
    preflight_call_inputs(
        &hir.imported_call_summaries,
        active_public_summaries,
        |previous, summary, origin| {
            validate(previous, summary, &|| {
                CallTarget::CrossModule(origin.clone())
            })
        },
    )?;
    preflight_call_inputs(
        &hir.module_private_call_summaries,
        private_summaries,
        |previous, summary, identity| {
            validate(previous, summary, &|| {
                CallTarget::ModulePrivate(identity.clone())
            })
        },
    )?;
    for (target, descriptor) in ordered {
        if !hir.ordered_call_descriptors.contains_key(target) {
            hir.ordered_call_descriptors
                .insert(target.clone(), descriptor.clone());
        }
    }
    let mut changes = CallInputChanges::default();
    // Keep latent and validation-only inputs until link pruning. The lists contain only
    // direct generated dependencies and active-base origins; fixed provider leaves stay put.
    install_call_inputs(
        &mut hir.generated_call_summaries,
        generated_summaries,
        &mut changes,
    );
    install_call_inputs(
        &mut hir.imported_call_summaries,
        active_public_summaries,
        &mut changes,
    );
    install_call_inputs(
        &mut hir.module_private_call_summaries,
        private_summaries,
        &mut changes,
    );
    Ok(changes)
}

fn preflight_call_inputs<K: Eq + std::hash::Hash>(
    installed: &FxHashMap<K, PublicCallSummary>,
    incoming: &[(K, PublicCallSummary)],
    validate: impl Fn(
        Option<&PublicCallSummary>,
        &PublicCallSummary,
        &K,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    for (target, summary) in incoming {
        // An uninstalled input is pending at the destination, not already validated there.
        validate(installed.get(target), summary, target)?;
    }
    Ok(())
}

fn install_call_inputs<K: Clone + Eq + std::hash::Hash>(
    installed: &mut FxHashMap<K, PublicCallSummary>,
    incoming: &[(K, PublicCallSummary)],
    changes: &mut CallInputChanges,
) {
    for (target, summary) in incoming {
        let Some(previous) = installed.get_mut(target) else {
            installed.insert(target.clone(), summary.clone());
            #[cfg(test)]
            {
                changes.allocation = true;
            }
            changes.failure |= summary.escapes_builtin_failure;
            changes.mutation = true;
            continue;
        };
        #[cfg(test)]
        {
            changes.allocation |= !previous
                .return_alias
                .same_allocation_transfer_as(&summary.return_alias);
        }
        // Retain the distinction between a pending seed and a proved bottom contract.
        if previous.return_alias != summary.return_alias {
            previous.return_alias.clone_from(&summary.return_alias);
        }
        if previous.parameters != summary.parameters {
            changes.mutation = true;
            previous.parameters.clone_from(&summary.parameters);
        }
        changes.failure |= previous.escapes_builtin_failure != summary.escapes_builtin_failure;
        previous.escapes_builtin_failure = summary.escapes_builtin_failure;
        previous.uses_fast_semantics = summary.uses_fast_semantics;
        previous.may_trap = summary.may_trap;
        previous.may_fail = summary.may_fail;
        previous.may_suspend = summary.may_suspend;
    }
}

/// Resolve a semantic pending-call contributor against its retained summary.
///
/// A missing summary is left to each caller's contract: a required summary is a compiler bug,
/// while a deferred assertion message diagnoses when it cannot prove non-fallibility.
fn retained_call_failure(
    hir: &HirModule,
    report: &BorrowCheckReport,
    target: &CallTarget,
) -> Option<bool> {
    let summary = match target {
        CallTarget::Local(function) => report.analysis.public_call_summaries.get(function),
        CallTarget::CrossModule(origin) => hir.imported_call_summaries.get(origin),
        CallTarget::ModulePrivate(identity) => hir.module_private_call_summaries.get(identity),
        CallTarget::Generated(identity) => hir.generated_call_summaries.get(identity.as_ref()),
        CallTarget::Callback(contract) => hir.callback_call_summaries.get(contract),
        CallTarget::External(_) => {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "external call cannot contribute an implicit builtin failure"
            );
        }
    }?;
    Some(summary.escapes_builtin_failure)
}

fn require_call_failure(target: &CallTarget, failure: Option<bool>) -> bool {
    failure.unwrap_or_else(|| {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "implicit builtin failure contributor has no exact call summary for {target:?}"
        )
    })
}

fn active_builtin_failure_contributor<'a>(
    hir: &'a HirModule,
    report: &BorrowCheckReport,
    function: FunctionId,
) -> Option<&'a HirBuiltinFailureContributor> {
    let facts = function_failure_facts(hir, function);
    let mut evaluation = FailurePredicateEvaluation::new(&facts.predicates, &[]);
    let contributors = facts
        .contributors
        .iter()
        .filter(|contributor| {
            builtin_failure_contributor_is_active(hir, report, &mut evaluation, contributor)
        })
        .map(Ok::<_, std::convert::Infallible>);
    select_failure_witness(contributors, HirBuiltinFailureContributor::witness_site)
        .unwrap_or_else(|never| match never {})
}

fn function_failure_facts(hir: &HirModule, function: FunctionId) -> &HirFunctionFailureFacts {
    hir.function_failure_facts
        .get(&function)
        .unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "implicit builtin failure analysis is missing semantic facts for {function:?}"
            )
        })
}

fn failure_condition_holds(
    hir: &HirModule,
    report: &BorrowCheckReport,
    evaluation: &mut FailurePredicateEvaluation<'_, CallTarget>,
    condition: EquationPredicate,
    requirement: SummaryRequirement,
) -> bool {
    evaluation
        .evaluate(condition, |target, _| {
            let failure = retained_call_failure(hir, report, target);
            let active = match requirement {
                SummaryRequirement::Required => require_call_failure(target, failure),
                SummaryRequirement::Tolerated => failure.unwrap_or(true),
            };
            Ok::<_, std::convert::Infallible>(active)
        })
        .unwrap_or_else(|never| match never {})
}

/// First require the producer's authored route and then its own exact failure.
fn builtin_failure_contributor_is_active(
    hir: &HirModule,
    report: &BorrowCheckReport,
    evaluation: &mut FailurePredicateEvaluation<'_, CallTarget>,
    contributor: &HirBuiltinFailureContributor,
) -> bool {
    if !failure_condition_holds(
        hir,
        report,
        evaluation,
        contributor.condition,
        SummaryRequirement::Required,
    ) {
        return false;
    }
    match &contributor.source {
        HirBuiltinFailureSource::NumericOperation => {
            if contributor.codes.is_empty()
                || contributor
                    .codes
                    .iter()
                    .any(|code| !code.is_implicit_numeric_or_range_failure())
            {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "implicit numeric failure contributor must carry nonempty implicit builtin failure codes"
                );
            }
            true
        }
        HirBuiltinFailureSource::CompoundWriteBack { .. } => {
            if contributor.codes.is_empty()
                || contributor
                    .codes
                    .iter()
                    .any(|code| !code.is_implicit_cast_failure())
            {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "implicit compound write-back failure contributor must carry nonempty cast failure codes"
                );
            }
            true
        }
        HirBuiltinFailureSource::AuthoredCastConversion => {
            if contributor
                .codes
                .iter()
                .any(|code| !code.is_implicit_cast_failure())
            {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "implicit cast failure contributor carries a non-implicit builtin failure code"
                );
            }
            true
        }
        HirBuiltinFailureSource::Call(target) => {
            require_call_failure(target, retained_call_failure(hir, report, target))
        }
    }
}

/// Retain a bounded source witness without changing the converged failure facts or summaries.
///
/// WHAT: depth-first search with an explicit stack of entered bodies, following each body's
///       candidates in policy order. A numeric or write-back candidate is the origin. A callee
///       this HIR does not own is a summary leaf: its hop stays the visible boundary and the
///       search stops without inventing an origin across it. A body that runs out of
///       candidates is popped with its hop.
/// WHY: a recursive call can precede the real producer in source order, so a call into an
///      already-entered body is skipped rather than ending the search. An entered body is
///      either on the current path (a back-edge) or already exhausted. An exhausted body has
///      no origin or leaf reachable without passing through bodies still on the path, so
///      re-entering it can never change the witness. Each body is therefore expanded at most
///      once per search, recorded in the caller's `entered` set, which starts with `function`.
fn builtin_failure_witness_search<'a>(
    hir: &'a HirModule,
    report: &BorrowCheckReport,
    contributor: &'a HirBuiltinFailureContributor,
    entered: &mut FxHashSet<FunctionId>,
) -> BuiltinFailureWitness {
    let mut witness = BuiltinFailureWitness {
        call_spans: Vec::new(),
        origin_span: None,
        origin: BuiltinFailureOriginKind::Operation,
        elided_call_hops: 0,
    };
    let mut stack = Vec::new();
    let mut hops: Vec<Option<SourceSpan>> = Vec::new();
    let mut next = Some(contributor);
    loop {
        if let Some(contributor) = next.take() {
            let target = match &contributor.source {
                HirBuiltinFailureSource::NumericOperation
                | HirBuiltinFailureSource::AuthoredCastConversion => {
                    witness.origin_span = contributor.span;
                    witness.origin = BuiltinFailureOriginKind::Operation;
                    break;
                }
                HirBuiltinFailureSource::CompoundWriteBack { target, .. } => {
                    witness.origin_span = contributor.span;
                    witness.origin =
                        BuiltinFailureOriginKind::CompoundWriteBack { target: *target };
                    break;
                }
                HirBuiltinFailureSource::Call(target) => target,
            };
            // Stable identities resolve only when this HIR owns the callee's semantic facts.
            // Other generated/provider executables remain summary leaves, not donor-local IDs.
            let callee = match target {
                CallTarget::Local(function) => Some(*function),
                CallTarget::ModulePrivate(identity) => {
                    hir.function_ids_by_private_origin.get(identity).copied()
                }
                CallTarget::Generated(identity) => hir
                    .function_ids_by_generated
                    .get(identity.as_ref())
                    .copied(),
                CallTarget::CrossModule(_) | CallTarget::External(_) | CallTarget::Callback(_) => {
                    None
                }
            };
            let Some(callee) = callee else {
                hops.push(contributor.span);
                break;
            };
            if entered.insert(callee) {
                hops.push(contributor.span);
                let facts = function_failure_facts(hir, callee);
                stack.push((
                    WitnessCandidates::new(&facts.contributors),
                    FailurePredicateEvaluation::new(&facts.predicates, &[]),
                ));
            }
        }

        let Some((candidates, evaluation)) = stack.last_mut() else {
            break;
        };
        next = candidates
            .next_candidate(
                |candidate| {
                    Ok::<_, std::convert::Infallible>(builtin_failure_contributor_is_active(
                        hir, report, evaluation, candidate,
                    ))
                },
                HirBuiltinFailureContributor::witness_site,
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

fn builtin_failure_witness(
    hir: &HirModule,
    report: &BorrowCheckReport,
    function: FunctionId,
    contributor: &HirBuiltinFailureContributor,
) -> BuiltinFailureWitness {
    let mut entered = FxHashSet::from_iter([function]);
    builtin_failure_witness_search(hir, report, contributor, &mut entered)
}

/// Join immutable semantic failure facts into the exact summaries computed for this queue node.
///
/// Local recursion reaches its finite boolean fixed point here; generated and provider calls
/// resolve through the summaries installed by the canonical convergence queue.
pub(crate) fn infer_builtin_failure_summaries(hir: &HirModule, report: &mut BorrowCheckReport) {
    for function in &hir.functions {
        let summary = report
            .analysis
            .public_call_summaries
            .get_mut(&function.id)
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "implicit builtin failure analysis is missing call summary for {:?}",
                    function.id
                )
            });
        summary.escapes_builtin_failure = false;
    }
    loop {
        let mut changed = false;
        for function in &hir.functions {
            let active = active_builtin_failure_contributor(hir, report, function.id).is_some();
            let infer = hir
                .function_failure_facts
                .get(&function.id)
                .is_some_and(|facts| {
                    matches!(facts.boundary, HirBuiltinFailureBoundary::InferPrivate)
                });
            let summary = report
                .analysis
                .public_call_summaries
                .get_mut(&function.id)
                .unwrap_or_else(|| {
                    crate::compiler_bug!(
                        CompilerStage::ProjectBuildAssembly,
                        "implicit builtin failure analysis lost a call summary"
                    )
                });
            if infer && active && !summary.escapes_builtin_failure {
                summary.escapes_builtin_failure = true;
                changed = true;
            }
        }
        if !changed {
            return;
        }
    }
}

fn append_builtin_failure_witness_labels(
    mut draft: DiagnosticDraft,
    call_spans: &[Option<SourceSpan>],
    origin_span: Option<SourceSpan>,
    origin: BuiltinFailureOriginKind,
) -> DiagnosticDraft {
    for span in call_spans.iter().flatten() {
        draft = draft.with_label(Some(*span), Some(LabelDraftMessage::BuiltinFailureCall));
    }
    if let Some(span) = origin_span {
        let message = match origin {
            BuiltinFailureOriginKind::Operation => LabelDraftMessage::BuiltinFailureOrigin,
            BuiltinFailureOriginKind::CompoundWriteBack { target } => {
                LabelDraftMessage::BuiltinWriteBackOrigin {
                    target_type_id: target,
                }
            }
        };
        draft = draft.with_label(Some(span), Some(message));
    }
    draft
}

fn builtin_failure_reason_witness(witness: &BuiltinFailureWitness) -> Box<BuiltinFailureWitness> {
    Box::new(BuiltinFailureWitness {
        call_spans: Vec::new(),
        origin_span: None,
        origin: witness.origin,
        elided_call_hops: witness.elided_call_hops,
    })
}

/// Check source obligations against the exact failure decisions for their call sites.
fn deferred_builtin_failure_diagnostic(
    catches: &[HirDeferredCustomCatchCheck],
    assertion_message_calls: &[HirBuiltinFailureContributor],
    mut call_failure: impl FnMut(&HirBuiltinFailureContributor, SummaryRequirement) -> Option<bool>,
) -> Option<DiagnosticDraft> {
    for check in catches {
        let mut eligible = false;
        for candidate in &check.candidates {
            let HirBuiltinFailureSource::Call(target) = &candidate.source else {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "deferred custom catch contributor is not a private call"
                );
            };
            if require_call_failure(
                target,
                call_failure(candidate, SummaryRequirement::Required),
            ) {
                eligible = true;
                if check.eligibility_only {
                    break;
                }
                return Some(custom_catch_mixed_failure(
                    check.catch_span,
                    check.error_type_id,
                    check.typed_producer_span,
                    candidate.span,
                ));
            }
        }
        if check.eligibility_only && !eligible {
            return Some(invalid_fallible_handling(
                InvalidFallibleHandlingReason::CatchOnNonFallible,
                check.catch_span,
            ));
        }
    }
    for contributor in assertion_message_calls {
        if !matches!(&contributor.source, HirBuiltinFailureSource::Call(_)) {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "deferred assertion message contributor is not a call"
            );
        }
        if call_failure(contributor, SummaryRequirement::Tolerated).unwrap_or(true) {
            return Some(invalid_fallible_handling(
                InvalidFallibleHandlingReason::AssertionMessageCannotEscape,
                contributor.span,
            ));
        }
    }
    None
}

#[cfg(test)]
pub(crate) fn builtin_failure_diagnostic(
    hir: &HirModule,
    report: &BorrowCheckReport,
    function: FunctionId,
) -> Option<DiagnosticDraft> {
    infallible_conversion_diagnostic(hir, report, function)
        .or_else(|| ordinary_builtin_failure_diagnostic(hir, report, function))
}

fn infallible_conversion_diagnostic(
    hir: &HirModule,
    report: &BorrowCheckReport,
    function: FunctionId,
) -> Option<DiagnosticDraft> {
    let contract = function_failure_facts(hir, function).infallible_cast_evidence?;
    let contributor = active_builtin_failure_contributor(hir, report, function)?;
    let witness = builtin_failure_witness(hir, report, function, contributor);
    let draft = infallible_conversion_failure(
        contract.receiver_type,
        contract.target,
        contract.signature_span,
    );
    Some(append_builtin_failure_witness_labels(
        draft,
        &witness.call_spans,
        witness.origin_span,
        witness.origin,
    ))
}

fn ordinary_builtin_failure_diagnostic(
    hir: &HirModule,
    report: &BorrowCheckReport,
    function: FunctionId,
) -> Option<DiagnosticDraft> {
    let facts = function_failure_facts(hir, function);
    let mut required = FailurePredicateEvaluation::new(&facts.predicates, &[]);
    let mut tolerated = FailurePredicateEvaluation::new(&facts.predicates, &[]);
    if let Some(diagnostic) = deferred_builtin_failure_diagnostic(
        &facts.deferred_custom_catches,
        &facts.assertion_message_calls,
        |contributor, requirement| {
            let evaluation = match requirement {
                SummaryRequirement::Required => &mut required,
                SummaryRequirement::Tolerated => &mut tolerated,
            };
            if !failure_condition_holds(hir, report, evaluation, contributor.condition, requirement)
            {
                return Some(false);
            }
            let HirBuiltinFailureSource::Call(target) = &contributor.source else {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "deferred failure candidate is not a call"
                );
            };
            retained_call_failure(hir, report, target)
        },
    ) {
        return Some(diagnostic);
    }
    if matches!(
        facts.boundary,
        HirBuiltinFailureBoundary::InferPrivate | HirBuiltinFailureBoundary::BuiltinErrorSlot
    ) {
        return None;
    }
    let contributor = active_builtin_failure_contributor(hir, report, function)?;
    let witness = builtin_failure_witness(hir, report, function, contributor);
    let reason_witness = builtin_failure_reason_witness(&witness);
    let reason = match facts.boundary {
        HirBuiltinFailureBoundary::CustomErrorSlot(error_type_id) => {
            InvalidFallibleHandlingReason::UnhandledBuiltinFailureInCustomErrorFunction {
                error_type_id,
                witness: reason_witness,
            }
        }
        HirBuiltinFailureBoundary::ExportedNoSlot => {
            InvalidFallibleHandlingReason::UnhandledBuiltinFailureInExportedFunction {
                witness: reason_witness,
            }
        }
        HirBuiltinFailureBoundary::Never => {
            InvalidFallibleHandlingReason::UnhandledBuiltinFailureInNeverFunction {
                witness: reason_witness,
            }
        }
        HirBuiltinFailureBoundary::InferPrivate | HirBuiltinFailureBoundary::BuiltinErrorSlot => {
            crate::compiler_bug!(
                CompilerStage::HirConstruction,
                "InferPrivate and BuiltinErrorSlot return None before this match; arm unreachable"
            )
        }
    };
    let draft = invalid_fallible_handling(reason, facts.span);
    let draft = append_builtin_failure_witness_labels(
        draft,
        &witness.call_spans,
        witness.origin_span,
        witness.origin,
    );
    Some(draft)
}

#[derive(Clone, Copy)]
enum FailureBoundaryDiagnostic {
    Conversion,
    Ordinary,
}

fn validate_builtin_failure_boundaries(
    compiler: &mut CompilerFrontend<'_>,
    hir: &HirModule,
    report: &BorrowCheckReport,
    type_environment: &TypeEnvironment,
    warnings: &mut DiagnosticBag,
    source_owner: Option<&FrozenIdentityHandle>,
    check: FailureBoundaryDiagnostic,
) -> Result<(), PreparedFailure> {
    for function in &hir.functions {
        let diagnostic = match check {
            FailureBoundaryDiagnostic::Conversion => {
                infallible_conversion_diagnostic(hir, report, function.id)
            }
            FailureBoundaryDiagnostic::Ordinary => {
                ordinary_builtin_failure_diagnostic(hir, report, function.id)
            }
        };
        let Some(diagnostic) = diagnostic else {
            continue;
        };
        return Err(capture_failure(
            diagnostic,
            warnings,
            Some(type_environment),
            source_owner,
            compiler,
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn base_summary_changes(
    hir: &HirModule,
    previous: &FxHashMap<FunctionId, PublicCallSummary>,
    next: &FxHashMap<FunctionId, PublicCallSummary>,
) -> Result<BaseSummaryChanges, InfrastructureFailure> {
    base_summary_changes_with_ordered(hir, previous, next, |_| None)
}

fn base_summary_changes_with_ordered<'a>(
    hir: &HirModule,
    previous: &FxHashMap<FunctionId, PublicCallSummary>,
    next: &FxHashMap<FunctionId, PublicCallSummary>,
    expected: impl Fn(FunctionId) -> Option<&'a Arc<OrderedDescriptor>>,
) -> Result<BaseSummaryChanges, InfrastructureFailure> {
    let mut widened_functions = FxHashSet::default();
    for function in &hir.functions {
        let previous_summary = previous.get(&function.id).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "previous base borrow report is missing summary for {:?}",
                function.id
            )
        });
        let next_summary = next.get(&function.id).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "next base borrow report is missing summary for {:?}",
                function.id
            )
        });
        if validate_public_call_summary_transition_with_ordered(
            previous_summary,
            next_summary,
            expected(function.id),
        )? == PublicCallSummaryTransition::Widened
        {
            widened_functions.insert(function.id);
        }
    }

    let mut changes = BaseSummaryChanges {
        public: hir
            .function_ids_by_origin
            .iter()
            .filter(|(_, function_id)| widened_functions.contains(*function_id))
            .map(|(origin, _)| origin.clone())
            .collect(),
        module_private: hir
            .function_ids_by_private_origin
            .iter()
            .filter(|(_, function_id)| widened_functions.contains(*function_id))
            .map(|(identity, _)| identity.clone())
            .collect(),
    };
    changes.public.sort_unstable();
    changes.module_private.sort_unstable();
    Ok(changes)
}

pub(crate) fn enqueue_convergence_node(
    node_id: ConvergenceNodeId,
    queue: &mut VecDeque<ConvergenceNodeId>,
    queued_nodes: &mut [bool],
) {
    let queued = queued_nodes.get_mut(node_id.index()).unwrap_or_else(|| {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "convergence node {node_id:?} is outside the queue bitset"
        )
    });
    if !*queued {
        *queued = true;
        queue.push_back(node_id);
    }
}

pub(crate) fn enqueue_base_dependents(
    model: &ConvergenceModel,
    changes: &BaseSummaryChanges,
    queue: &mut VecDeque<ConvergenceNodeId>,
    queued_nodes: &mut [bool],
) {
    for node_id in model.generated_node_ids() {
        let active_public_callees = model.active_public_callees(node_id).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "convergence model is missing active public callees for node {node_id:?}"
            )
        });
        let private_callees = model.module_private_callees(node_id).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "convergence model is missing module-private callees for node {node_id:?}"
            )
        });
        let public_changed = changes
            .public
            .iter()
            .any(|origin| active_public_callees.binary_search(origin).is_ok());
        let private_changed = changes
            .module_private
            .iter()
            .any(|identity| private_callees.binary_search(identity).is_ok());
        if public_changed || private_changed {
            enqueue_convergence_node(node_id, queue, queued_nodes);
        }
    }
}

pub(crate) fn enqueue_convergence_callers(
    model: &ConvergenceModel,
    changed_node: ConvergenceNodeId,
    queue: &mut VecDeque<ConvergenceNodeId>,
    queued_nodes: &mut [bool],
) {
    let callers = model.callers(changed_node).unwrap_or_else(|| {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "convergence model is missing callers for node {changed_node:?}"
        )
    });
    for caller in callers {
        enqueue_convergence_node(*caller, queue, queued_nodes);
    }
}

pub(crate) fn update_generated_summary(
    transaction: &mut GeneratedFunctionTransaction<'_>,
    identity: &GeneratedFunctionIdentity,
    summary: PublicCallSummary,
) -> Result<bool, InfrastructureFailure> {
    let current = transaction.summary(identity).unwrap_or_else(|| {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Generated transaction cannot update unknown completed request {identity:?}"
        )
    });
    add_frontend_counter(FrontendCounter::ConvergenceSummaryComparisons, 1);
    let transition = validate_public_call_summary_transition_with_ordered(
        current,
        &summary,
        transaction.ordered_descriptor(identity),
    )?;
    if transition != PublicCallSummaryTransition::Widened {
        return Ok(false);
    }

    add_frontend_counter(FrontendCounter::ConvergenceSummaryChanges, 1);
    *transaction.summary_mut(identity) = summary;
    Ok(true)
}

fn increment_convergence_counter(counter: FrontendCounter) {
    add_frontend_counter(counter, 1);
}

pub(super) fn generated_root_summary<'a>(
    identity: &GeneratedFunctionIdentity,
    module: &'a Module,
) -> &'a PublicCallSummary {
    let function_id = module
        .executable
        .hir
        .function_ids_by_generated
        .get(identity)
        .copied()
        .unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated sidecar {identity:?} has no generated root function"
            )
        });
    if module.executable.hir.function_ids_by_generated.len() != 1 {
        crate::compiler_bug!(
            CompilerStage::ProjectBuildAssembly,
            "Generated sidecar {identity:?} contains more than one generated root identity"
        );
    }
    module
        .executable
        .borrow_analysis
        .analysis
        .public_call_summaries
        .get(&function_id)
        .unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated sidecar {identity:?} has no exact root borrow summary"
            )
        })
}

pub(in crate::compiler_frontend) fn install_exact_concrete_call_summaries(
    context: &mut ModuleMaterialisationPreparedBuilder,
    hir: &HirModule,
    borrow_analysis: &BorrowCheckReport,
) -> Result<(), InfrastructureFailure> {
    for index in 0..context.callables().len() {
        let contract = &context.callables()[index];
        let function_id = match &contract.target {
            StableFunctionTarget::Imported(origin) => {
                let Some(function_id) = hir.function_ids_by_origin.get(origin).copied() else {
                    continue;
                };
                function_id
            }
            StableFunctionTarget::ModulePrivate(identity) => hir
                .function_ids_by_private_origin
                .get(identity)
                .copied()
                .unwrap_or_else(|| {
                    crate::compiler_bug!(
                        CompilerStage::ProjectBuildAssembly,
                        "Module materialisation context could not resolve private executable {identity:?}"
                    )
                }),
            StableFunctionTarget::Generated(_) => continue,
        };
        let exact_summary = borrow_analysis
            .analysis
            .public_call_summaries
            .get(&function_id)
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Module materialisation context is missing the exact call summary for {function_id:?}"
                )
            });
        add_frontend_counter(FrontendCounter::ConvergenceSummaryComparisons, 1);
        let expected = borrow_analysis.metadata.ordered_descriptor(function_id);
        let transition = validate_public_call_summary_transition_with_ordered(
            &contract.summary,
            exact_summary,
            expected,
        )?;
        if transition == PublicCallSummaryTransition::Widened {
            add_frontend_counter(FrontendCounter::ConvergenceSummaryChanges, 1);
            let local_path = contract.local_path;
            context.update_callable_summary(&local_path, exact_summary, expected);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/convergence_tests.rs"]
mod tests;
