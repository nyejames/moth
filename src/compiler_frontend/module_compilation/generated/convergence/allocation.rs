//! Function-level allocation epochs, dependency closure and atomic summary delivery.

#[cfg(test)]
mod tests;

use super::{ConvergenceModel, ConvergenceNode, ConvergenceNodeId, direct_callers_by_target};
use crate::compiler_frontend::CompilerFrontend;
use crate::compiler_frontend::analysis::borrow_checker::{
    BorrowCheckReport, final_hir_void_helper, hir_call_allocation_layout, may_order_scalar,
};
#[cfg(feature = "detailed_timers")]
use crate::compiler_frontend::analysis::borrow_checker::{BorrowTiming, BorrowTimingOwner};
use crate::compiler_frontend::ast::generic_functions::registered_type_projection;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeProjectionContext, project_type_id_to_canonical_identity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, PreparedFailure};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalPackageRegistry};
use crate::compiler_frontend::hir::functions::HirFunctionReturnContract;
use crate::compiler_frontend::hir::ids::{FunctionId, HirValueId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::private_failure_lane::PrivateFailureLaneReceipt;
use crate::compiler_frontend::hir::reachability::HirModuleLinkFacts;
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::hir::utils::for_each_terminator_target;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::module_compilation::generated::known::KnownGeneratedFunctions;
use crate::compiler_frontend::module_compilation::generated::transaction::GeneratedFunctionTransaction;
use crate::compiler_frontend::module_compilation::stages::stabilize_call_metadata;
use crate::compiler_frontend::public_call_summary::typed::TypedCallAllocationFacts;
use crate::compiler_frontend::public_call_summary::typed::lane::OrderedDescriptor;
use crate::compiler_frontend::public_call_summary::{
    CallAllocationAdmission, FunctionReturnAliasSummary, PublicCallSummary,
    PublicCallSummaryTransition, allocation_error, allocation_outcomes,
    validate_call_allocation_transition_with_ordered, validate_call_effect_transition,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedFunctionIdentity, ModulePrivateExecutableIdentity, OriginFunctionId,
};
use crate::compiler_frontend::source::FrozenIdentityHandle;
use crate::timed_stage_attributed;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::OnceCell;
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

fn allocation_owner<'a>(
    hir: &'a HirModule,
    report: &'a BorrowCheckReport,
    transaction: &'a GeneratedFunctionTransaction<'_>,
    model: &ConvergenceModel,
    owner: ConvergenceNodeId,
) -> (&'a HirModule, &'a BorrowCheckReport) {
    match model.node(owner).expect("allocation owner") {
        ConvergenceNode::BaseModule => (hir, report),
        ConvergenceNode::Generated(identity) => {
            let executable = &transaction.sidecar(identity).module.executable;
            (&executable.hir, &executable.borrow_analysis)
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

/// Resolve only helper prefixes of potential final scalar writers. A locally
/// materialised revision is published by the provider; a committed provider
/// without a token can instead be proved from its immutable final HIR.
fn install_final_helper_proofs(
    hir: &mut HirModule,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    model: &ConvergenceModel,
    receipts: &[PrivateFailureLaneReceipt],
    mut dirty: impl FnMut(AllocationFunction),
) {
    use crate::compiler_frontend::hir::statements::HirStatementKind::Call;

    let mut resolved = FxHashMap::<GeneratedFunctionIdentity, Option<Arc<()>>>::default();
    let mut had_self_proof = false;
    for owner in model.all_node_ids() {
        let node = model.node(owner).expect("helper receiver");
        let (receiver, self_identity) = match node {
            ConvergenceNode::BaseModule => (&*hir, None),
            ConvergenceNode::Generated(identity) => (
                &transaction.sidecar(identity).module.executable.hir,
                Some(identity.as_ref()),
            ),
        };
        if receiver.ordered_void_helpers.is_empty()
            && receiver.generated_call_summaries.is_empty()
            && model
                .generated_callees(owner)
                .expect("helper receiver callees")
                .is_empty()
        {
            continue;
        }
        let mut proofs = FxHashMap::default();
        for function in &receiver.functions {
            let Some(entry) = receiver.block(function.entry) else {
                continue;
            };
            // One prefix call plus two writes is the minimum candidate. Do not
            // resolve a prefix until the rest of the candidate syntax passes.
            if entry.statements.len() < 3
                || !matches!(
                    entry.statements[0].kind,
                    Call {
                        target: CallTarget::Generated(_),
                        ..
                    }
                )
                || !may_order_scalar(receiver, function, entry, |_| true)
            {
                continue;
            }
            let mut had_prefix = true;
            let mut has_prefix = true;
            let mut changed = false;
            for statement in &entry.statements {
                let Call {
                    target: CallTarget::Generated(identity),
                    ..
                } = &statement.kind
                else {
                    break;
                };
                let identity = identity.as_ref();
                let current = receiver.ordered_void_helpers.get(identity);
                if !resolved.contains_key(identity) {
                    let expected =
                        resolve_final_helper_proof(transaction, model, receipts, identity, current);
                    resolved.insert(identity.clone(), expected);
                }
                let expected = resolved[identity].as_ref();
                had_prefix &= current.is_some();
                has_prefix &= expected.is_some();
                changed |= match (current, expected) {
                    (Some(current), Some(expected)) => !Arc::ptr_eq(current, expected),
                    (None, None) => false,
                    _ => true,
                };
                if let Some(expected) = expected
                    && !proofs.contains_key(identity)
                {
                    proofs.insert(identity.clone(), expected.clone());
                }
            }
            if changed && (had_prefix || has_prefix) {
                dirty(AllocationFunction(owner, function.id));
            }
        }
        if proofs.is_empty() && receiver.ordered_void_helpers.is_empty() {
            continue;
        }
        let receiver = match node {
            ConvergenceNode::BaseModule => &mut *hir,
            ConvergenceNode::Generated(identity) => {
                &mut transaction.sidecar_mut(identity).module.executable.hir
            }
        };
        // Keep the previous self proof available while other receivers resolve
        // their inputs. It is replaced only after the demand scan is complete.
        if let Some(identity) = self_identity
            && let Some((identity, proof)) = receiver.ordered_void_helpers.remove_entry(identity)
        {
            had_self_proof = true;
            proofs.insert(identity, proof);
        }
        receiver.ordered_void_helpers = proofs;
    }
    if resolved.is_empty() && !had_self_proof {
        return;
    }
    for (_, identity) in model.generated_nodes() {
        let proofs = &mut transaction
            .sidecar_mut(identity)
            .module
            .executable
            .hir
            .ordered_void_helpers;
        if let Some((identity, Some(proof))) = resolved.remove_entry(identity) {
            proofs.insert(identity, proof);
        } else {
            proofs.remove(identity);
        }
    }
}

fn resolve_final_helper_proof(
    transaction: &GeneratedFunctionTransaction<'_>,
    model: &ConvergenceModel,
    receipts: &[PrivateFailureLaneReceipt],
    identity: &GeneratedFunctionIdentity,
    current: Option<&Arc<()>>,
) -> Option<Arc<()>> {
    let record = transaction.summary_record(identity)?;
    let published = record.ordered_void_helper();
    let local = model.ids_by_generated.get(identity);
    if local.is_none()
        && let Some(published) = published
    {
        return Some(published.clone());
    }
    let provider = &record.sidecar.module.executable.hir;
    let &id = provider.function_ids_by_generated.get(identity)?;
    if !final_hir_void_helper(provider, id) {
        return None;
    }
    let previous = match local {
        // The committed boundary is immutable throughout this transaction.
        None => current,
        Some(owner) => published.filter(|_| {
            !receipts[owner.index()]
                .changed_functions()
                .any(|changed| changed == id)
        }),
    };
    Some(previous.cloned().unwrap_or_else(|| Arc::new(())))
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
    install_final_helper_proofs(hir, transaction, model, receipts, |source| {
        if dirty[source.0.index()].insert(source.1) {
            pending.push(source);
        }
    });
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
        let clear_ordered = |descriptors: &mut FxHashMap<CallTarget, Arc<OrderedDescriptor>>| {
            descriptors.retain(|target, _| !match target {
                CallTarget::CrossModule(origin) => dirty_public(origin),
                CallTarget::ModulePrivate(identity) => dirty_private(identity),
                CallTarget::Generated(identity) => dirty_generated(identity),
                CallTarget::Local(_) | CallTarget::External(_) => false,
            });
        };
        reset_matching_inputs(&mut hir.imported_call_summaries, dirty_public);
        reset_matching_inputs(&mut hir.module_private_call_summaries, dirty_private);
        reset_matching_inputs(&mut hir.generated_call_summaries, dirty_generated);
        clear_ordered(&mut hir.ordered_call_descriptors);
        for (_, identity) in model.generated_nodes() {
            let caller_hir = &mut transaction.sidecar_mut(identity).module.executable.hir;
            reset_matching_inputs(&mut caller_hir.imported_call_summaries, dirty_public);
            reset_matching_inputs(&mut caller_hir.module_private_call_summaries, dirty_private);
            reset_matching_inputs(&mut caller_hir.generated_call_summaries, dirty_generated);
            clear_ordered(&mut caller_hir.ordered_call_descriptors);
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

pub(super) fn preflight_allocation_input_with_ordered<'a>(
    previous: Option<&PublicCallSummary>,
    next: &PublicCallSummary,
    expected: Option<&Arc<OrderedDescriptor>>,
    contract: impl FnOnce() -> Option<&'a HirFunctionReturnContract>,
) -> Result<bool, InfrastructureFailure> {
    let outcomes = if expected.is_some() || next.return_alias.facts().is_some() {
        contract().map(allocation_outcomes)
    } else {
        None
    };
    Ok(
        validate_call_allocation_transition_with_ordered(previous, next, outcomes, expected)?
            == PublicCallSummaryTransition::Widened,
    )
}

pub(super) fn preflight_ordered_revision(
    installed: Option<&Arc<OrderedDescriptor>>,
    expected: Option<&Arc<OrderedDescriptor>>,
) -> Result<(), InfrastructureFailure> {
    if let Some(installed) = installed
        && !expected.is_some_and(|expected| Arc::ptr_eq(installed, expected))
    {
        return Err(allocation_error(
            "ordered descriptor revision changed without an allocation epoch reset",
        ));
    }
    Ok(())
}

struct MirrorReplacement<'a> {
    owner: ConvergenceNodeId,
    target: Cow<'a, CallTarget>,
    install_descriptor: bool,
    notify: &'a [FunctionId],
}

#[derive(Default)]
struct AllocationDelivery<'a> {
    root: Option<(&'a GeneratedFunctionIdentity, PublicCallSummary)>,
    descriptor: Option<Arc<OrderedDescriptor>>,
    alias: Option<FunctionReturnAliasSummary>,
    earlier_replacements: Vec<MirrorReplacement<'a>>,
    last_replacement: Option<MirrorReplacement<'a>>,
}

impl<'a> AllocationDelivery<'a> {
    fn replace(&mut self, replacement: MirrorReplacement<'a>) {
        if let Some(earlier) = self.last_replacement.replace(replacement) {
            self.earlier_replacements.push(earlier);
        }
    }

    fn commit(
        mut self,
        hir: &mut HirModule,
        report: &mut BorrowCheckReport,
        transaction: &mut GeneratedFunctionTransaction<'_>,
        model: &ConvergenceModel,
    ) {
        self.commit_replacements(hir, report, transaction, model);
        self.notify_callers(hir, report, transaction, model);
    }

    fn commit_replacements(
        &mut self,
        hir: &mut HirModule,
        report: &mut BorrowCheckReport,
        transaction: &mut GeneratedFunctionTransaction<'_>,
        model: &ConvergenceModel,
    ) {
        if let Some((identity, summary)) = self.root.take() {
            *transaction.summary_mut(identity) = summary;
        }
        for (replacement, last) in self
            .earlier_replacements
            .iter()
            .map(|replacement| (replacement, false))
            .chain(
                self.last_replacement
                    .as_ref()
                    .map(|replacement| (replacement, true)),
            )
        {
            let (caller_hir, _) =
                allocation_owner_mut(hir, report, transaction, model, replacement.owner);
            if replacement.install_descriptor {
                caller_hir.ordered_call_descriptors.insert(
                    replacement.target.as_ref().clone(),
                    self.descriptor
                        .as_ref()
                        .expect("preflighted descriptor")
                        .clone(),
                );
            }
            if let Some(next) = self.alias.as_ref() {
                let installed = installed_allocation_input_mut(caller_hir, &replacement.target)
                    .expect("preflighted allocation input");
                if last {
                    installed.return_alias = self.alias.take().expect("last replacement row");
                } else {
                    installed.return_alias.clone_from(next);
                }
            }
        }
    }

    fn notify_callers(
        self,
        hir: &mut HirModule,
        report: &mut BorrowCheckReport,
        transaction: &mut GeneratedFunctionTransaction<'_>,
        model: &ConvergenceModel,
    ) {
        let write_only = self
            .descriptor
            .as_ref()
            .is_some_and(|descriptor| descriptor.is_write_only());
        for replacement in self
            .earlier_replacements
            .into_iter()
            .chain(self.last_replacement)
        {
            if !replacement.notify.is_empty() {
                let (caller_hir, caller_report) =
                    allocation_owner_mut(hir, report, transaction, model, replacement.owner);
                caller_report
                    .metadata
                    .refresh_inputs(replacement.notify.iter().copied());
                if write_only {
                    caller_report.metadata.refresh_forwarding_indices(
                        caller_hir,
                        &caller_report.analysis.public_call_summaries,
                        replacement.target.as_ref(),
                        replacement.notify,
                    );
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct AllocationLayoutOwner<'a> {
    types: &'a TypeEnvironment,
    projection: CanonicalTypeProjectionContext<'a>,
}

impl<'a> AllocationLayoutOwner<'a> {
    fn registered(types: &'a TypeEnvironment, registry: &'a ExternalPackageRegistry) -> Self {
        Self {
            types,
            projection: registered_type_projection(types, registry),
        }
    }
}

pub(super) struct CommittedInputLayouts<'a> {
    pub(super) known: KnownGeneratedFunctions<'a>,
    pub(super) links: &'a HirModuleLinkFacts,
    pub(super) types: &'a TypeEnvironment,
    pub(super) base_projection: Option<&'a CanonicalTypeProjectionContext<'a>>,
    pub(super) registry: &'a ExternalPackageRegistry,
}

impl CommittedInputLayouts<'_> {
    pub(super) fn preflight(
        &self,
        hir: &HirModule,
        target: &CallTarget,
        identity: &GeneratedFunctionIdentity,
        contract: Option<&HirFunctionReturnContract>,
    ) -> Result<(), InfrastructureFailure> {
        // Newly completed providers deliver through the allocation graph. Committed
        // providers are immutable leaves of that graph, with their own HIR and types.
        let Some(record) = self.known.record(identity) else {
            return Ok(());
        };
        let mut callers: Vec<_> = self.links.direct_generated_callers(identity).collect();
        if contract.is_none() && callers.is_empty() {
            return Ok(());
        }
        callers.sort_unstable_by_key(|caller| caller.0);
        callers.dedup();

        let executable = &record.sidecar.module.executable;
        let provider_hir = &executable.hir;
        let root = provider_hir.function_ids_by_generated[identity];
        let provider_return = &provider_hir
            .functions
            .iter()
            .find(|function| function.id == root)
            .expect("committed generated provider declaration")
            .return_contract;
        let receiver = AllocationLayoutOwner {
            types: self.types,
            projection: self
                .base_projection
                .copied()
                .unwrap_or_else(|| registered_type_projection(self.types, self.registry)),
        };
        preflight_ordered_receiver_layout(
            hir,
            target,
            &callers,
            (contract, receiver),
            (
                provider_return,
                AllocationLayoutOwner::registered(&executable.type_environment, self.registry),
            ),
            false,
            &record.summary,
        )
    }
}

struct AllocationLayouts<'a> {
    base: AllocationLayoutOwner<'a>,
    registry: &'a ExternalPackageRegistry,
}

impl AllocationLayouts<'_> {
    fn owner<'a>(
        &'a self,
        transaction: &'a GeneratedFunctionTransaction<'_>,
        model: &ConvergenceModel,
        owner: ConvergenceNodeId,
    ) -> AllocationLayoutOwner<'a> {
        match model.node(owner).expect("allocation layout owner") {
            ConvergenceNode::BaseModule => self.base,
            ConvergenceNode::Generated(identity) => {
                let types = &transaction
                    .sidecar(identity)
                    .module
                    .executable
                    .type_environment;
                AllocationLayoutOwner::registered(types, self.registry)
            }
        }
    }
}

fn preflight_ordered_result_declaration(
    (receiver, receiver_layout): (&HirFunctionReturnContract, AllocationLayoutOwner<'_>),
    (provider, provider_layout): (&HirFunctionReturnContract, AllocationLayoutOwner<'_>),
) -> Result<(), InfrastructureFailure> {
    let matches = if std::ptr::eq(receiver_layout.types, provider_layout.types) {
        receiver == provider
    } else if let (Some(receiver), Some(provider)) = (receiver.ordinary(), provider.ordinary())
        && receiver.success().len() == provider.success().len()
        && receiver.is_fallible() == provider.is_fallible()
    {
        let mut matches = true;
        for (receiver, provider) in receiver
            .success()
            .iter()
            .copied()
            .chain(receiver.error())
            .zip(provider.success().iter().copied().chain(provider.error()))
        {
            if project_type_id_to_canonical_identity(
                receiver,
                receiver_layout.types,
                &receiver_layout.projection,
            )? != project_type_id_to_canonical_identity(
                provider,
                provider_layout.types,
                &provider_layout.projection,
            )? {
                matches = false;
                break;
            }
        }
        matches
    } else {
        false
    };
    if !matches {
        return Err(allocation_error(
            "incompatible ordered mirror result declaration layout",
        ));
    }
    Ok(())
}

fn preflight_ordered_receiver_layout(
    hir: &HirModule,
    target: &CallTarget,
    callers: &[FunctionId],
    (contract, receiver): (
        Option<&HirFunctionReturnContract>,
        AllocationLayoutOwner<'_>,
    ),
    provider: (&HirFunctionReturnContract, AllocationLayoutOwner<'_>),
    same_owner: bool,
    summary: &PublicCallSummary,
) -> Result<(), InfrastructureFailure> {
    if let Some(contract) = contract {
        preflight_ordered_result_declaration((contract, receiver), provider)?;
    }
    // Without a call site, the retained return declaration (if any) and the
    // independently checked provider own the available layout.
    if !callers.is_empty() {
        let contract = contract
            .or_else(|| same_owner.then_some(provider.0))
            .ok_or_else(|| allocation_error("ordered mirror has no result declaration"))?;
        if let Some(facts) = summary.return_alias.facts() {
            preflight_ordered_call_sites(
                hir,
                target,
                callers,
                contract,
                receiver,
                facts,
                summary.parameters.len(),
            )?;
        }
    }
    Ok(())
}

fn preflight_ordered_call_sites(
    hir: &HirModule,
    target: &CallTarget,
    callers: &[FunctionId],
    contract: &HirFunctionReturnContract,
    owner: AllocationLayoutOwner<'_>,
    facts: &TypedCallAllocationFacts,
    parameter_count: usize,
) -> Result<(), InfrastructureFailure> {
    let mut first_args: Option<&[HirValueId]> = None;
    let arg_type = |arg: &HirValueId| Some(hir.expressions.expression(*arg).ty);
    let mut pending: Vec<_> = hir
        .functions
        .iter()
        .filter(|function| {
            callers
                .binary_search_by_key(&function.id.0, |id| id.0)
                .is_ok()
        })
        .map(|function| function.entry)
        .collect();
    let mut visited = FxHashSet::default();
    while let Some(block) = pending.pop() {
        if !visited.insert(block) {
            continue;
        }
        let block = hir
            .block(block)
            .ok_or_else(|| allocation_error("ordered mirror call site has no HIR block"))?;
        for_each_terminator_target(&block.terminator, |next| pending.push(next));
        for statement in &block.statements {
            let HirStatementKind::Call {
                target: call, args, ..
            } = &statement.kind
            else {
                continue;
            };
            if call != target {
                continue;
            }
            let args = hir.expressions.values(*args);
            if args.len() != parameter_count {
                return Err(allocation_error(
                    "ordered mirror call argument count changed",
                ));
            }
            if first_args
                .is_some_and(|first| first.iter().map(arg_type).eq(args.iter().map(arg_type)))
            {
                continue;
            }
            facts.validate_layout_after_shape(&hir_call_allocation_layout(
                owner.types,
                contract,
                args.iter().map(arg_type),
                |ty| project_type_id_to_canonical_identity(ty, owner.types, &owner.projection).ok(),
            ))?;
            first_args.get_or_insert(args);
        }
        match &block.terminator {
            HirTerminator::Invoke {
                operation: HirFallibleOperation::Call { target: call, .. },
                ..
            }
            | HirTerminator::NeverCall { target: call, .. }
                if call == target =>
            {
                return Err(allocation_error(
                    "ordered mirror has a non-ordinary call site",
                ));
            }
            _ => {}
        }
    }
    if first_args.is_none() {
        return Err(allocation_error(
            "ordered mirror has no executable call site",
        ));
    }
    Ok(())
}

#[cfg(test)]
impl<'a> AllocationLayouts<'a> {
    fn fixture(
        fixture: &'a crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture,
    ) -> Self {
        Self {
            base: AllocationLayoutOwner {
                types: &fixture.hir.type_environment,
                projection: fixture.type_projection(),
            },
            registry: &fixture.packages,
        }
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn publish_allocation_row(
    hir: &mut HirModule,
    report: &mut BorrowCheckReport,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    model: &ConvergenceModel,
    graph: &AllocationGraph,
    layouts: &AllocationLayouts<'_>,
    source: AllocationFunction,
) -> Result<(), InfrastructureFailure> {
    let delivery = preflight_allocation_row(
        hir,
        report,
        transaction,
        model,
        graph,
        layouts,
        source,
        None,
    )?;
    delivery.commit(hir, report, transaction, model);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn preflight_allocation_row<'a>(
    hir: &HirModule,
    report: &BorrowCheckReport,
    transaction: &GeneratedFunctionTransaction<'_>,
    model: &'a ConvergenceModel,
    graph: &'a AllocationGraph,
    layouts: &AllocationLayouts<'_>,
    source: AllocationFunction,
    staged: Option<&BorrowCheckReport>,
) -> Result<AllocationDelivery<'a>, InfrastructureFailure> {
    let AllocationFunction(owner, id) = source;
    let provider_owner = owner;
    let (provider_hir, provider_report) = allocation_owner(hir, report, transaction, model, owner);
    let root = match model.node(owner).expect("allocation provider") {
        ConvergenceNode::BaseModule => None,
        ConvergenceNode::Generated(identity) => {
            if provider_hir.function_ids_by_generated[identity.as_ref()] != id {
                return Ok(AllocationDelivery::default());
            }
            Some(identity.as_ref())
        }
    };
    let provider_report = staged.unwrap_or(provider_report);
    let summary = &provider_report.analysis.public_call_summaries[&id];
    let expected = provider_report.metadata.ordered_descriptor(id);
    let mut delivery = AllocationDelivery {
        descriptor: expected.cloned(),
        ..AllocationDelivery::default()
    };
    let provider_signature = OnceCell::new();
    let provider_signature = || {
        *provider_signature.get_or_init(|| {
            let contract = &provider_hir
                .functions
                .iter()
                .find(|function| function.id == id)
                .expect("allocated provider declaration")
                .return_contract;
            (contract, allocation_outcomes(contract))
        })
    };
    let provider_outcomes = || provider_signature().1;
    // A batch checks candidate shape once per ABI view, but always
    // compares every retained row before changing the root or a mirror.
    let mut admitted = Vec::new();
    let mut first_admitted = None;
    // Transfer presence is independent of the destination's ABI view. Compute
    // it at most once for all pending mirrors and carry the decision to commit.
    let mut first_transfer = None;
    let mut preflight = |previous: &PublicCallSummary, outcomes, is_mirror| {
        increment_frontend_counter(FrontendCounter::BorrowAllocationPreflights);
        let admit = || {
            CallAllocationAdmission::new_with_ordered(
                &summary.parameters,
                summary.return_alias.facts(),
                Some(outcomes),
                expected,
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
    if let Some(identity) = root {
        if expected.is_some_and(|descriptor| {
            !descriptor
                .provider
                .matches_target(&CallTarget::Generated(Box::new(identity.clone())))
        }) {
            return Err(allocation_error(
                "ordered descriptor belongs to a different generated root",
            ));
        }
        let previous = transaction
            .summary(identity)
            .expect("completed allocation root");
        let (allocation_changed, _) = preflight(previous, provider_outcomes(), false)?;
        if validate_call_effect_transition(previous, summary)? || allocation_changed {
            delivery.root = Some((identity, summary.clone()));
        }
    } else if expected.is_some() {
        // The staged local row was checked in the checker against its compiled layout.
        preflight(summary, provider_outcomes(), false)?;
    }

    // Graph input keys identify the provider, not just the port count. Epoch reset cleared
    // every affected copy via the old and new edges before any provider could emit here.
    let inputs = graph
        .stable_inputs
        .get(&source)
        .map_or(&[][..], Vec::as_slice);
    let mut preflight_mirror = |owner, target: Cow<'a, CallTarget>, callers: &'a [FunctionId]| {
        let (caller_hir, _) = allocation_owner(hir, report, transaction, model, owner);
        let previous = installed_allocation_input(caller_hir, &target)
            .expect("stable allocation input is installed");
        let installed = caller_hir.ordered_call_descriptors.get(target.as_ref());
        preflight_ordered_revision(installed, expected)?;
        if expected.is_some_and(|descriptor| !descriptor.provider.matches_target(&target)) {
            return Err(allocation_error(
                "ordered descriptor belongs to a different stable provider",
            ));
        }
        let contract = caller_hir.call_result_contracts.get(target.as_ref());
        let outcomes = contract.map_or_else(provider_outcomes, allocation_outcomes);
        let (changed, notify) = preflight(previous, outcomes, !callers.is_empty())?;
        if expected.is_some() && (contract.is_some() || !callers.is_empty()) {
            let receiver = layouts.owner(transaction, model, owner);
            let provider = if owner == provider_owner {
                receiver
            } else {
                layouts.owner(transaction, model, provider_owner)
            };
            preflight_ordered_receiver_layout(
                caller_hir,
                &target,
                callers,
                (contract, receiver),
                (provider_signature().0, provider),
                owner == provider_owner,
                summary,
            )?;
        }
        let install_descriptor = expected.is_some() && installed.is_none();
        if changed || install_descriptor {
            delivery.replace(MirrorReplacement {
                owner,
                target,
                install_descriptor,
                notify: if notify { callers } else { &[] },
            });
        }
        Ok::<_, InfrastructureFailure>(())
    };
    for input in inputs {
        preflight_mirror(input.owner, Cow::Borrowed(&input.target), &input.callers)?;
    }
    if expected.is_some() {
        // The executable graph is intentionally not the retained-key inventory.
        for caller in model.all_node_ids() {
            let (caller_hir, _) = allocation_owner(hir, report, transaction, model, caller);
            let mut latent = |target: CallTarget| {
                if !inputs
                    .iter()
                    .any(|input| input.owner == caller && input.target == target)
                {
                    preflight_mirror(caller, Cow::Owned(target), &[])?;
                }
                Ok::<_, InfrastructureFailure>(())
            };
            if let Some(identity) = root {
                if caller_hir.generated_call_summaries.contains_key(identity) {
                    latent(CallTarget::Generated(Box::new(identity.clone())))?;
                }
            } else {
                for origin in caller_hir.imported_call_summaries.keys() {
                    if hir.function_ids_by_origin.get(origin) == Some(&id) {
                        latent(CallTarget::CrossModule(origin.clone()))?;
                    }
                }
                for identity in caller_hir.module_private_call_summaries.keys() {
                    if hir.function_ids_by_private_origin.get(identity) == Some(&id) {
                        latent(CallTarget::ModulePrivate(identity.clone()))?;
                    }
                }
            }
        }
    }
    if delivery.last_replacement.is_some() {
        delivery.alias = Some(summary.return_alias.clone());
    }
    Ok(delivery)
}

#[allow(clippy::too_many_arguments)]
fn commit_staged_allocation(
    hir: &mut HirModule,
    report: &mut BorrowCheckReport,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    model: &ConvergenceModel,
    graph: &AllocationGraph,
    layouts: &AllocationLayouts<'_>,
    owner: ConvergenceNodeId,
    staged: BorrowCheckReport,
    changed: &[(FunctionId, bool)],
) -> Result<(), InfrastructureFailure> {
    let (_, committed) = allocation_owner(hir, report, transaction, model, owner);
    let preflight = |id| {
        preflight_allocation_row(
            hir,
            report,
            transaction,
            model,
            graph,
            layouts,
            AllocationFunction(owner, id),
            Some(&staged),
        )
    };
    let mut batch = Vec::new();
    for &(id, _) in changed {
        batch.push(preflight(id)?);
    }
    // Index refresh can freeze a descriptor ahead of its semantic scope. Install
    // the independent authority now, while its row is still Pending.
    for id in staged.metadata.ordered_descriptors() {
        if committed.metadata.ordered_descriptor(id).is_none()
            && !changed.iter().any(|&(changed, _)| changed == id)
        {
            batch.push(preflight(id)?);
        }
    }
    let (_, committed) = allocation_owner_mut(hir, report, transaction, model, owner);
    committed.metadata = staged.metadata;
    committed.analysis.public_call_summaries = staged.analysis.public_call_summaries;
    for delivery in &mut batch {
        delivery.commit_replacements(hir, report, transaction, model);
    }
    for delivery in batch {
        delivery.notify_callers(hir, report, transaction, model);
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
    if model.node_count() == 1
        && graph.stable_inputs.is_empty()
        && !hir
            .imported_call_summaries
            .keys()
            .any(|key| hir.function_ids_by_origin.contains_key(key))
        && !hir
            .module_private_call_summaries
            .keys()
            .any(|key| hir.function_ids_by_private_origin.contains_key(key))
    {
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
    let layouts = AllocationLayouts {
        base: AllocationLayoutOwner {
            types,
            projection: *base_projection,
        },
        registry: &registry,
    };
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
                let (provider_hir, committed) =
                    allocation_owner(hir, report, transaction, model, *owner);
                // The plain path never copies the report. A prospective ordered publication
                // stays checker-local until every installed key's preflight has succeeded.
                let mut staged = committed
                    .metadata
                    .needs_ordered_stage(provider_hir, scope)
                    .then(|| {
                        let mut staged = BorrowCheckReport {
                            metadata: committed.metadata.clone(),
                            ..BorrowCheckReport::default()
                        };
                        staged
                            .analysis
                            .public_call_summaries
                            .clone_from(&committed.analysis.public_call_summaries);
                        staged
                    });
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
                            staged.as_mut().unwrap_or(report),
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
                                        staged.as_mut().unwrap_or(&mut executable.borrow_analysis),
                                        Some(scope),
                                        #[cfg(feature = "detailed_timers")]
                                        generated_borrow_timing,
                                    )
                                },
                            )
                        )?
                    }
                };
                let had_stage = staged.is_some();
                if let Some(staged) = staged {
                    commit_staged_allocation(
                        hir,
                        report,
                        transaction,
                        model,
                        graph,
                        &layouts,
                        *owner,
                        staged,
                        &changed,
                    )
                    .map_err(PreparedFailure::from)?;
                }
                for (id, notify) in changed {
                    if !had_stage {
                        let delivery = preflight_allocation_row(
                            hir,
                            report,
                            transaction,
                            model,
                            graph,
                            &layouts,
                            AllocationFunction(*owner, id),
                            None,
                        )
                        .map_err(PreparedFailure::from)?;
                        delivery.commit(hir, report, transaction, model);
                    }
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
