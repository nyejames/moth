//! Function-level allocation epochs, dependency closure and atomic summary delivery.

#[cfg(test)]
mod tests;

use super::{
    ConvergenceModel, ConvergenceNode, ConvergenceNodeId, direct_callers_by_target,
    generated_root_summary,
};
use crate::compiler_frontend::CompilerFrontend;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;
#[cfg(feature = "detailed_timers")]
use crate::compiler_frontend::analysis::borrow_checker::{BorrowTiming, BorrowTimingOwner};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeProjectionContext;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, PreparedFailure};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::functions::HirFunctionReturnContract;
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::private_failure_lane::PrivateFailureLaneReceipt;
use crate::compiler_frontend::hir::reachability::HirModuleLinkFacts;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::module_compilation::generated::transaction::GeneratedFunctionTransaction;
use crate::compiler_frontend::module_compilation::stages::stabilize_call_metadata;
use crate::compiler_frontend::public_call_summary::{
    CallAllocationAdmission, PublicCallSummary, PublicCallSummaryTransition,
    validate_call_allocation_transition, validate_call_effect_transition,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedFunctionIdentity, ModulePrivateExecutableIdentity, OriginFunctionId,
};
use crate::compiler_frontend::source::FrozenIdentityHandle;
use crate::timed_stage_attributed;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct AllocationFunction(ConvergenceNodeId, FunctionId);

struct StableAllocationInput {
    owner: ConvergenceNodeId,
    target: CallTarget,
    callers: Vec<FunctionId>,
}

/// Function identities for allocation convergence. A stable target is resolved to the active
/// source of its summary, but its spelling is retained to address each installed HIR input.
/// The old and new reverse edges establish the dirty closure; every installed copy
/// of a dirty provider is cleared before the next structural epoch can publish.
#[derive(Default)]
pub(super) struct AllocationGraph {
    callers: FxHashMap<AllocationFunction, Vec<AllocationFunction>>,
    stable_inputs: FxHashMap<AllocationFunction, Vec<StableAllocationInput>>,
}

impl AllocationGraph {
    pub(super) fn new(
        base: &HirModule,
        links: &HirModuleLinkFacts,
        transaction: &GeneratedFunctionTransaction<'_>,
        model: &ConvergenceModel,
    ) -> Self {
        let generated_roots: FxHashMap<_, _> = model
            .generated_nodes()
            .map(|(owner, identity)| {
                let hir = &transaction.sidecar(identity).module.executable.hir;
                (
                    identity,
                    AllocationFunction(owner, hir.function_ids_by_generated[identity]),
                )
            })
            .collect();
        let mut graph = Self::default();
        let mut add_owner =
            |owner, links: &HirModuleLinkFacts| {
                for (target, callers) in direct_callers_by_target(links, |origin| {
                    base.function_ids_by_origin.contains_key(origin)
                }) {
                    let source = match &target {
                        CallTarget::Local(id) => Some(AllocationFunction(owner, *id)),
                        CallTarget::CrossModule(origin) => base
                            .function_ids_by_origin
                            .get(origin)
                            .map(|&id| AllocationFunction(ConvergenceNodeId(0), id)),
                        CallTarget::ModulePrivate(identity) => base
                            .function_ids_by_private_origin
                            .get(identity)
                            .map(|&id| AllocationFunction(ConvergenceNodeId(0), id)),
                        CallTarget::Generated(identity) => {
                            generated_roots.get(identity.as_ref()).copied()
                        }
                        CallTarget::External(_) => None,
                    };
                    let Some(source) = source else { continue };
                    graph
                        .callers
                        .entry(source)
                        .or_default()
                        .extend(callers.iter().map(|&id| AllocationFunction(owner, id)));
                    if !matches!(target, CallTarget::Local(_)) {
                        graph.stable_inputs.entry(source).or_default().push(
                            StableAllocationInput {
                                owner,
                                target,
                                callers,
                            },
                        );
                    }
                }
            };
        add_owner(ConvergenceNodeId(0), links);
        for (owner, identity) in model.generated_nodes() {
            add_owner(
                owner,
                &transaction.sidecar(identity).module.link_facts.functions,
            );
        }
        for callers in graph.callers.values_mut() {
            callers.sort_unstable_by_key(|&AllocationFunction(owner, id)| (owner, id.0));
            callers.dedup();
        }
        graph
    }

    fn callers(&self, source: AllocationFunction) -> impl Iterator<Item = AllocationFunction> + '_ {
        self.callers.get(&source).into_iter().flatten().copied()
    }

    fn inputs(&self, source: AllocationFunction) -> impl Iterator<Item = &StableAllocationInput> {
        self.stable_inputs.get(&source).into_iter().flatten()
    }

    /// SCCs of the forward work closure, with every dependency component before its callers.
    /// Two iterative DFS passes keep deep authored call chains off the thread stack.
    fn dependency_components(
        &self,
        mut roots: Vec<AllocationFunction>,
    ) -> VecDeque<Vec<AllocationFunction>> {
        roots.sort_unstable_by_key(|&AllocationFunction(owner, id)| (owner, id.0));
        let mut visited = FxHashSet::default();
        let mut finished = Vec::new();
        let mut stack = Vec::new();
        for root in roots {
            if !visited.insert(root) {
                continue;
            }
            stack.push((root, self.callers(root)));
            while let Some((function, callers)) = stack.last_mut() {
                if let Some(caller) = callers.next() {
                    if visited.insert(caller) {
                        stack.push((caller, self.callers(caller)));
                    }
                } else {
                    finished.push(*function);
                    stack.pop();
                }
            }
        }
        let mut dependencies = FxHashMap::<_, Vec<_>>::default();
        for &source in &finished {
            for caller in self.callers(source) {
                dependencies.entry(caller).or_default().push(source);
            }
        }
        let mut components = VecDeque::new();
        let mut pending = Vec::new();
        for root in finished.into_iter().rev() {
            if !visited.remove(&root) {
                continue;
            }
            let mut component = vec![root];
            pending.push(root);
            while let Some(function) = pending.pop() {
                for &callee in dependencies.get(&function).into_iter().flatten() {
                    if visited.remove(&callee) {
                        pending.push(callee);
                        component.push(callee);
                    }
                }
            }
            components.push_back(component);
        }
        components
    }
}

fn allocation_owner_mut<'a>(
    hir: &'a mut HirModule,
    report: &'a mut BorrowCheckReport,
    transaction: &'a mut GeneratedFunctionTransaction<'_>,
    model: &ConvergenceModel,
    owner: ConvergenceNodeId,
) -> (&'a mut HirModule, &'a mut BorrowCheckReport) {
    match model.node(owner).expect("allocation input owner") {
        ConvergenceNode::BaseModule => (hir, report),
        ConvergenceNode::Generated(identity) => {
            let executable = &mut transaction.sidecar_mut(identity).module.executable;
            (&mut executable.hir, &mut executable.borrow_analysis)
        }
    }
}

fn installed_allocation_input<'a>(
    hir: &'a HirModule,
    target: &CallTarget,
) -> Option<&'a PublicCallSummary> {
    match target {
        CallTarget::Generated(identity) => hir.generated_call_summaries.get(identity.as_ref()),
        CallTarget::CrossModule(origin) => hir.imported_call_summaries.get(origin),
        CallTarget::ModulePrivate(identity) => hir.module_private_call_summaries.get(identity),
        CallTarget::Local(_) | CallTarget::External(_) => None,
    }
}

fn installed_allocation_input_mut<'a>(
    hir: &'a mut HirModule,
    target: &CallTarget,
) -> Option<&'a mut PublicCallSummary> {
    match target {
        CallTarget::Generated(identity) => hir.generated_call_summaries.get_mut(identity.as_ref()),
        CallTarget::CrossModule(origin) => hir.imported_call_summaries.get_mut(origin),
        CallTarget::ModulePrivate(identity) => hir.module_private_call_summaries.get_mut(identity),
        CallTarget::Local(_) | CallTarget::External(_) => None,
    }
}

pub(super) fn reset_final_call_metadata(
    hir: &mut HirModule,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    report: &mut BorrowCheckReport,
    model: &ConvergenceModel,
    old_edges: &AllocationGraph,
    final_edges: &AllocationGraph,
    receipts: &[PrivateFailureLaneReceipt],
) {
    let mut dirty = vec![FxHashSet::default(); receipts.len()];
    let old = (!std::ptr::eq(old_edges, final_edges)).then_some(old_edges);
    let mut pending = Vec::new();
    for (index, receipt) in receipts.iter().enumerate() {
        for id in receipt.changed_functions() {
            if dirty[index].insert(id) {
                pending.push(AllocationFunction(ConvergenceNodeId(index), id));
            }
        }
    }
    while let Some(source) = pending.pop() {
        for caller in final_edges
            .callers(source)
            .chain(old.into_iter().flat_map(|graph| graph.callers(source)))
        {
            if dirty[caller.0.index()].insert(caller.1) {
                pending.push(caller);
            }
        }
    }
    let dirty_roots: FxHashSet<_> = model
        .generated_nodes()
        .filter_map(|(owner, identity)| {
            let provider_hir = &transaction.sidecar(identity).module.executable.hir;
            dirty[owner.index()]
                .contains(&provider_hir.function_ids_by_generated[identity])
                .then_some(identity)
        })
        .collect();
    if !dirty[0].is_empty() || !dirty_roots.is_empty() {
        // The installed maps also retain latent copies with no executable reverse edge.
        // Bind those copies by the same stable provider keys used to build the graph.
        let dirty_public = |origin: &OriginFunctionId| {
            hir.function_ids_by_origin
                .get(origin)
                .is_some_and(|id| dirty[0].contains(id))
        };
        let dirty_private = |identity: &ModulePrivateExecutableIdentity| {
            hir.function_ids_by_private_origin
                .get(identity)
                .is_some_and(|id| dirty[0].contains(id))
        };
        let dirty_generated = |identity: &GeneratedFunctionIdentity| dirty_roots.contains(identity);
        reset_matching_inputs(&mut hir.imported_call_summaries, dirty_public);
        reset_matching_inputs(&mut hir.module_private_call_summaries, dirty_private);
        reset_matching_inputs(&mut hir.generated_call_summaries, dirty_generated);
        for (_, identity) in model.generated_nodes() {
            let caller_hir = &mut transaction.sidecar_mut(identity).module.executable.hir;
            reset_matching_inputs(&mut caller_hir.imported_call_summaries, dirty_public);
            reset_matching_inputs(&mut caller_hir.module_private_call_summaries, dirty_private);
            reset_matching_inputs(&mut caller_hir.generated_call_summaries, dirty_generated);
        }
    }
    reset_module_call_metadata(hir, report, &dirty[0], &receipts[0]);
    for (owner, identity) in model.generated_nodes() {
        let executable = &mut transaction.sidecar_mut(identity).module.executable;
        reset_module_call_metadata(
            &executable.hir,
            &mut executable.borrow_analysis,
            &dirty[owner.index()],
            &receipts[owner.index()],
        );
    }
    transaction.reset_graph_payloads(dirty_roots);
}

fn reset_matching_inputs<K>(
    installed: &mut FxHashMap<K, PublicCallSummary>,
    provider_dirty: impl Fn(&K) -> bool,
) {
    for (key, summary) in installed {
        if provider_dirty(key) {
            summary.reset_graph_payload();
        }
    }
}

fn reset_module_call_metadata(
    hir: &HirModule,
    report: &mut BorrowCheckReport,
    dirty: &FxHashSet<FunctionId>,
    receipt: &PrivateFailureLaneReceipt,
) {
    report.invalidate_call_metadata(hir, dirty.iter().copied());
    // Pruning an unreachable suffix does not invalidate any indexed CFG block.
    if receipt.block_remap.renumbered() {
        report.metadata.apply_block_remap(&receipt.block_remap);
    }
}

pub(super) fn preflight_allocation_input<'a>(
    previous: Option<&PublicCallSummary>,
    next: &PublicCallSummary,
    contract: impl FnOnce() -> Option<&'a HirFunctionReturnContract>,
) -> Result<bool, InfrastructureFailure> {
    let outcomes = if next.return_alias.facts().is_some() || next.allocation_declaration.is_some() {
        contract().map(allocation_outcomes)
    } else {
        None
    };
    Ok(
        validate_call_allocation_transition(previous, next, outcomes)?
            == PublicCallSummaryTransition::Widened,
    )
}

fn allocation_outcomes(contract: &HirFunctionReturnContract) -> (Option<usize>, bool) {
    let ordinary = contract.ordinary();
    (
        ordinary.map(|shape| shape.success().len()),
        ordinary.is_some_and(|shape| shape.is_fallible()),
    )
}

fn publish_allocation_row(
    hir: &mut HirModule,
    report: &mut BorrowCheckReport,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    model: &ConvergenceModel,
    graph: &AllocationGraph,
    source: AllocationFunction,
) -> Result<(), InfrastructureFailure> {
    let AllocationFunction(owner, id) = source;
    let (provider_hir, summary, root) = match model.node(owner).expect("allocation provider") {
        ConvergenceNode::BaseModule => (&*hir, &report.analysis.public_call_summaries[&id], None),
        ConvergenceNode::Generated(identity) => {
            let module = &transaction.sidecar(identity).module;
            let provider_hir = &module.executable.hir;
            if provider_hir.function_ids_by_generated[identity.as_ref()] != id {
                return Ok(());
            }
            (
                provider_hir,
                generated_root_summary(identity, module),
                Some(identity.as_ref()),
            )
        }
    };
    let mut provider_outcomes = None;
    let mut provider_outcomes = || {
        *provider_outcomes.get_or_insert_with(|| {
            allocation_outcomes(
                &provider_hir
                    .functions
                    .iter()
                    .find(|function| function.id == id)
                    .expect("allocated provider declaration")
                    .return_contract,
            )
        })
    };
    // A batch checks candidate shape/authority once per ABI view, but always
    // compares every retained row before changing the root or a mirror.
    let mut admitted = Vec::new();
    let mut first_admitted = None;
    // Transfer presence is independent of the destination's ABI view. Compute
    // it at most once for all pending mirrors and carry the decision to commit.
    let mut first_transfer = None;
    let mut preflight = |previous: &PublicCallSummary, outcomes, is_mirror| {
        increment_frontend_counter(FrontendCounter::BorrowAllocationPreflights);
        let admit = || {
            CallAllocationAdmission::new(
                &summary.parameters,
                summary.allocation_declaration.as_ref(),
                summary.return_alias.facts(),
                Some(outcomes),
                None,
            )
        };
        let (first_outcomes, first) = match &first_admitted {
            Some(first) => first,
            None => first_admitted.insert((outcomes, admit()?)),
        };
        let candidate = if *first_outcomes == outcomes {
            first
        } else {
            let index =
                if let Some(index) = admitted.iter().position(|(shape, _)| *shape == outcomes) {
                    index
                } else {
                    let index = admitted.len();
                    admitted.push((outcomes, admit()?));
                    index
                };
            &admitted[index].1
        };
        let changed = candidate.transition(Some(previous))? == PublicCallSummaryTransition::Widened;
        let notify = changed
            && is_mirror
            && (previous.return_alias.facts().is_some()
                || *first_transfer.get_or_insert_with(|| candidate.has_transfer()));
        Ok::<_, InfrastructureFailure>((changed, notify))
    };
    let root_change = if let Some(identity) = root {
        let previous = transaction
            .summary(identity)
            .expect("completed allocation root");
        let (allocation_changed, _) = preflight(previous, provider_outcomes(), false)?;
        validate_call_effect_transition(previous, summary)? || allocation_changed
    } else {
        false
    };

    // Graph input keys identify the provider, not just the port count. Epoch reset cleared
    // every affected copy via the old and new edges before any provider could emit here.
    let inputs = graph
        .stable_inputs
        .get(&source)
        .map_or(&[][..], Vec::as_slice);
    let mut last_replacement = None;
    let mut earlier_replacements = Vec::new();
    for (index, input) in inputs.iter().enumerate() {
        let caller_hir = match model.node(input.owner).expect("allocation input owner") {
            ConvergenceNode::BaseModule => &*hir,
            ConvergenceNode::Generated(identity) => {
                &transaction.sidecar(identity).module.executable.hir
            }
        };
        let previous = installed_allocation_input(caller_hir, &input.target)
            .expect("stable allocation input is installed");
        let outcomes = caller_hir
            .call_result_contracts
            .get(&input.target)
            .map_or_else(&mut provider_outcomes, allocation_outcomes);
        let (changed, notify) = preflight(previous, outcomes, true)?;
        if changed && let Some(earlier) = last_replacement.replace((index, notify)) {
            earlier_replacements.push(earlier);
        }
    }

    let next_root = root_change.then(|| summary.clone());
    let mut next_alias = last_replacement.map(|_| summary.return_alias.clone());
    if let Some(summary) = next_root {
        *transaction.summary_mut(root.expect("changed transaction root")) = summary;
    }
    for (index, notify) in earlier_replacements.into_iter().chain(last_replacement) {
        let input = &inputs[index];
        let (caller_hir, caller_report) =
            allocation_owner_mut(hir, report, transaction, model, input.owner);
        let installed = installed_allocation_input_mut(caller_hir, &input.target)
            .expect("preflighted allocation input");
        let next = next_alias.as_ref().expect("replacement allocation row");
        if last_replacement.is_some_and(|(last, _)| index == last) {
            installed.return_alias = next_alias.take().expect("last replacement allocation row");
        } else {
            installed.return_alias.clone_from(next);
        }
        if notify {
            caller_report
                .metadata
                .refresh_inputs(input.callers.iter().copied());
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn stabilize_final_call_metadata(
    compiler: &mut CompilerFrontend<'_>,
    hir: &mut HirModule,
    types: &TypeEnvironment,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    report: &mut BorrowCheckReport,
    warnings: &mut DiagnosticBag,
    model: &ConvergenceModel,
    graph: &AllocationGraph,
    base_projection: &CanonicalTypeProjectionContext<'_>,
    #[cfg(feature = "timers")] timing_context: Option<crate::timing::TimingContext>,
) -> Result<(), PreparedFailure> {
    #[cfg(feature = "detailed_timers")]
    let borrow_timing =
        BorrowTiming::when_detailed(BorrowTimingOwner::BaseConverge, timing_context);
    if model.node_count() == 1 && graph.stable_inputs.is_empty() {
        return timed_stage_attributed!(
            crate::timing::TimingMetric::FrontendBorrowConverge,
            timing_context,
            stabilize_call_metadata(
                compiler,
                hir,
                types,
                warnings,
                None,
                base_projection,
                report,
                None,
                #[cfg(feature = "detailed_timers")]
                borrow_timing,
            )
        )
        .map(|_| ());
    }
    #[cfg(feature = "detailed_timers")]
    let generated_borrow_timing = borrow_timing.map(BorrowTiming::for_generated_recheck);
    let mut roots: Vec<_> = report
        .metadata
        .work_functions(hir)
        .map(|id| AllocationFunction(ConvergenceNodeId(0), id))
        .collect();
    for (owner, identity) in model.generated_nodes() {
        let executable = &transaction.sidecar(identity).module.executable;
        roots.extend(
            executable
                .borrow_analysis
                .metadata
                .work_functions(&executable.hir)
                .map(|id| AllocationFunction(owner, id)),
        );
    }
    let mut components = graph.dependency_components(roots);
    let registry = Arc::clone(compiler.external_package_registry);
    while let Some(mut component) = components.pop_front() {
        // Consecutive acyclic work in one module can share a checker. A stable self-module
        // edge needs an installed-input handoff, so do not batch past its source.
        if let [first] = component.as_slice() {
            let owner = first.0;
            while {
                let last = *component.last().expect("nonempty component");
                !graph.callers(last).any(|caller| caller == last)
                    && !graph.inputs(last).any(|input| input.owner == owner)
                    && matches!(components.front().map(Vec::as_slice), Some([next]) if next.0 == owner)
            } {
                component.push(components.pop_front().expect("next component")[0]);
            }
        }
        component.sort_unstable_by_key(|function| function.0);
        let scopes: Vec<_> = component
            .chunk_by(|left, right| left.0 == right.0)
            .map(|group| {
                (
                    group[0].0,
                    group.iter().map(|function| function.1).collect(),
                )
            })
            .collect();
        // A cross-HIR SCC runs each member module in turn. Exact transfer changes enqueue only
        // the callers at that stable target; dependencies outside the SCC have already settled.
        loop {
            for (owner, scope) in &scopes {
                let node = model.node(*owner).expect("allocation scope owner");
                let changed = match node {
                    ConvergenceNode::BaseModule => timed_stage_attributed!(
                        crate::timing::TimingMetric::FrontendBorrowConverge,
                        timing_context,
                        stabilize_call_metadata(
                            compiler,
                            hir,
                            types,
                            warnings,
                            None,
                            base_projection,
                            report,
                            Some(scope),
                            #[cfg(feature = "detailed_timers")]
                            borrow_timing,
                        )
                    )?,
                    ConvergenceNode::Generated(identity) => {
                        let source_owner = FrozenIdentityHandle::for_domain(
                            identity.declaration().module_origin().package().clone(),
                        );
                        let (sidecar, warnings) = transaction.sidecar_and_warnings_mut(identity);
                        let executable = &mut sidecar.module.executable;
                        timed_stage_attributed!(
                            crate::timing::TimingMetric::FrontendGeneratedBorrowRecheck,
                            timing_context,
                            crate::compiler_frontend::ast::generic_functions::with_registered_type_projection(
                                &executable.type_environment, &registry, |projection| {
                                    stabilize_call_metadata(
                                        compiler,
                                        &executable.hir,
                                        &executable.type_environment,
                                        warnings,
                                        Some(&source_owner),
                                        projection,
                                        &mut executable.borrow_analysis,
                                        Some(scope),
                                        #[cfg(feature = "detailed_timers")]
                                        generated_borrow_timing,
                                    )
                                },
                            )
                        )?
                    }
                };
                for (id, notify) in changed {
                    // Accept the root and stable mirrors before waking any outgoing local caller.
                    publish_allocation_row(
                        hir,
                        report,
                        transaction,
                        model,
                        graph,
                        AllocationFunction(*owner, id),
                    )
                    .map_err(PreparedFailure::from)?;
                    if notify {
                        let (provider_hir, provider_report) =
                            allocation_owner_mut(hir, report, transaction, model, *owner);
                        provider_report
                            .metadata
                            .notify_scoped_callers(provider_hir, scope, id);
                    }
                }
            }
            if !scopes.iter().any(|(owner, scope)| {
                let caller_report = match model.node(*owner).expect("allocation scope owner") {
                    ConvergenceNode::BaseModule => &*report,
                    ConvergenceNode::Generated(identity) => {
                        &transaction
                            .sidecar(identity)
                            .module
                            .executable
                            .borrow_analysis
                    }
                };
                caller_report.metadata.has_work_for(scope)
            }) {
                break;
            }
        }
    }
    Ok(())
}
