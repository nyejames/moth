//! Borrow-checker metadata construction helpers.
//!
//! WHAT: builds the retained public-call summaries and per-function layouts that the fixed-point
//! driver needs before it can run transfer over reachable blocks.
//! WHY: HIR remains immutable during borrow validation, so signature and layout facts are cached
//! beside the analysis rather than written back into HIR nodes.

use super::diagnostics::BorrowDiagnostics;
use super::engine::BorrowChecker;
use super::return_alias::index::SparseFunction;
use super::state::{
    layout::{FunctionLayout, FunctionLayoutInputs},
    roots::RootSet,
};
use super::transfer::InlineVec;
use super::types::SiteValueFacts;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalAccessKind};
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::hir_datatypes::classify_hir_type;
use crate::compiler_frontend::hir::hir_side_table::{CallOperandStageKind, HirLocalOriginKind};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirValueId, LocalId, RegionId};
use crate::compiler_frontend::hir::module::{BlockIdRemap, HirModule};
use crate::compiler_frontend::hir::numeric::HirNumericOperands;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatement, HirStatementKind, HirWriteTarget, for_each_statement_result,
};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::hir::utils::{for_each_terminator_target, terminator_targets};
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{add_frontend_counter, frontend_counters_active};
use crate::compiler_frontend::public_call_summary::typed::lane::OrderedDescriptor;
use crate::compiler_frontend::public_call_summary::{
    CallAllocationAdmission, FunctionReturnAliasSummary, PublicCallMutationEffect,
    PublicCallParameterAccess, PublicCallParameterSummary, PublicCallSummary,
    PublicCallSummaryTransition, allocation_outcomes,
};
#[cfg(feature = "detailed_timers")]
use crate::timing::TimingMetric;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

type ReturnAliasIndices = FxHashMap<FunctionId, SparseFunction>;

pub(super) fn scoped_operand_holders(module: &HirModule) -> FxHashSet<LocalId> {
    let schedule = module.side_table.call_operands();
    let scoped_pin = |kind| {
        matches!(
            kind,
            CallOperandStageKind::ProjectedPin | CallOperandStageKind::SharedPin
        )
    };
    if !schedule
        .sites()
        .any(|(_, site)| site.stages().any(|stage| scoped_pin(stage.kind)))
    {
        return FxHashSet::default();
    }
    module
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter_map(|statement| {
            let HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(local),
                ..
            } = statement.kind
            else {
                return None;
            };
            schedule
                .at_stage(statement.id)
                .is_some_and(|stage| scoped_pin(stage.kind))
                .then_some(local)
        })
        .collect()
}

#[cfg(test)]
type ReturnAliasCallers = FxHashMap<FunctionId, Vec<usize>>;

/// `FunctionId` is stable within this module; block coordinates are not.
#[derive(Debug, Clone, Default)]
pub(crate) struct BorrowMetadataCache {
    bodies: FxHashMap<FunctionId, FunctionMetadata>,
    indices: ReturnAliasIndices,
    callers: FxHashMap<FunctionId, BTreeSet<usize>>,
    pending: FxHashSet<FunctionId>,
    #[cfg(test)]
    total_visits: FxHashMap<FunctionId, usize>,
    unindexed: BTreeSet<usize>,
    #[cfg(test)]
    visits: FxHashMap<FunctionId, usize>,
}

#[derive(Debug, Clone)]
struct FunctionMetadata {
    position: usize,
    #[cfg(any(feature = "detailed_timers", feature = "benchmark_counters"))]
    extracted: bool,
}

impl BorrowMetadataCache {
    pub(super) fn bootstrap(module: &HirModule) -> Self {
        let function_count = module.functions.len();
        let mut cache = Self {
            bodies: FxHashMap::with_capacity_and_hasher(function_count, Default::default()),
            pending: FxHashSet::with_capacity_and_hasher(function_count, Default::default()),
            ..Self::default()
        };
        for (position, function) in module.functions.iter().enumerate() {
            cache.bodies.insert(
                function.id,
                FunctionMetadata {
                    position,
                    #[cfg(any(feature = "detailed_timers", feature = "benchmark_counters"))]
                    extracted: false,
                },
            );
            cache.unindexed.insert(position);
            cache.pending.insert(function.id);
        }
        cache
    }

    #[cfg(test)]
    pub(super) fn from_cold_indices(module: &HirModule, indices: ReturnAliasIndices) -> Self {
        let mut cache = Self::bootstrap(module);
        for (position, function) in module.functions.iter().enumerate() {
            for &callee in indices[&function.id].callees() {
                cache.callers.entry(callee).or_default().insert(position);
            }
        }
        cache.indices = indices;
        cache.unindexed.clear();
        cache.pending.clear();
        cache
    }

    /// Same-epoch input delivery changes transfer rows, never the structural index.
    pub(in crate::compiler_frontend) fn refresh_inputs(
        &mut self,
        functions: impl IntoIterator<Item = FunctionId>,
    ) {
        for id in functions {
            assert!(
                self.bodies.contains_key(&id),
                "unknown metadata function {id:?}"
            );
            self.pending.insert(id);
        }
    }

    /// A different scope may have indexed these callers before the stable
    /// input settled. Only Pending rows can still choose a different schema.
    pub(crate) fn refresh_forwarding_indices(
        &mut self,
        module: &HirModule,
        summaries: &FxHashMap<FunctionId, PublicCallSummary>,
        target: &CallTarget,
        callers: &[FunctionId],
    ) {
        let pending = |id| {
            matches!(
                summaries[&id].return_alias,
                FunctionReturnAliasSummary::Pending
            )
        };
        let provisional: Vec<_> = callers
            .iter()
            .copied()
            .filter(|id| {
                if !pending(*id)
                    || self
                        .indices
                        .get(id)
                        .is_none_or(|index| index.ordered_descriptor().is_some())
                {
                    return false;
                }
                let function = &module.functions[self.bodies[id].position];
                module.block(function.entry).is_some_and(|entry| {
                    super::may_order_stable_forward(module, function, entry, |callee| {
                        callee == target
                    })
                })
            })
            .collect();
        self.invalidate_bodies(module, provisional, pending);
    }

    /// Drop selected indexes and their accepted local reverse closure.
    /// The predicate may reset each body on an epoch change.
    pub(super) fn invalidate_bodies(
        &mut self,
        module: &HirModule,
        functions: impl IntoIterator<Item = FunctionId>,
        mut invalidate: impl FnMut(FunctionId) -> bool,
    ) {
        let mut pending: Vec<_> = functions.into_iter().collect();
        let mut seen = FxHashSet::default();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) || !invalidate(id) {
                continue;
            }
            // Read the old reverse edges before dropping this body's outgoing edges.
            pending.extend(
                self.callers
                    .get(&id)
                    .into_iter()
                    .flatten()
                    .map(|&position| module.functions[position].id),
            );
            let body = &self.bodies[&id];
            self.unindexed.insert(body.position);
            self.pending.insert(id);
            if let Some(index) = self.indices.remove(&id) {
                remove_reverse_callers(&mut self.callers, body.position, index.callees());
            }
        }
    }

    /// Renumbering invalidates coordinates only. Rebuilding must prove the canonical
    /// descriptor is unchanged before the retained summary can be used again.
    pub(in crate::compiler_frontend) fn apply_block_remap(&mut self, remap: &BlockIdRemap) {
        for (&id, index) in &self.indices {
            if index.has_moved_blocks(remap) {
                self.unindexed.insert(self.bodies[&id].position);
            }
        }
    }

    pub(super) fn validation_index(&self, id: FunctionId) -> Option<&SparseFunction> {
        let body = self.bodies.get(&id)?;
        if self.unindexed.contains(&body.position) {
            return None;
        }
        self.indices.get(&id)
    }

    pub(crate) fn ordered_descriptor(&self, id: FunctionId) -> Option<&Arc<OrderedDescriptor>> {
        // A coordinate-only remap hides the transfer index, not its stable publication.
        // A body/metadata epoch reset removes the old index and authority together.
        self.indices.get(&id)?.ordered_descriptor()
    }

    pub(crate) fn needs_ordered_stage(
        &self,
        module: &HirModule,
        scope: &FxHashSet<FunctionId>,
    ) -> bool {
        scope
            .iter()
            .any(|&id| self.pending.contains(&id) && self.ordered_descriptor(id).is_some())
            || self.unindexed.iter().any(|&position| {
                let function = &module.functions[position];
                module.block(function.entry).is_some_and(|entry| {
                    super::may_order_stable_writes(module, function, entry, |identity| {
                        module.ordered_void_helpers.contains_key(identity)
                    }) || super::may_order_stable_forward(module, function, entry, |target| {
                        let descriptor = match target {
                            CallTarget::Local(id) => self.ordered_descriptor(*id),
                            target => module.ordered_call_descriptors.get(target),
                        };
                        descriptor.is_some_and(|descriptor| descriptor.is_write_only())
                    })
                })
            })
    }

    pub(crate) fn ordered_descriptors(&self) -> impl Iterator<Item = FunctionId> + '_ {
        self.indices
            .iter()
            .filter_map(|(&id, index)| index.ordered_descriptor().is_some().then_some(id))
    }

    #[cfg(test)]
    pub(in crate::compiler_frontend) fn has_same_canonical_schema(
        &self,
        other: &Self,
        id: FunctionId,
    ) -> bool {
        self.validation_index(id)
            .zip(other.validation_index(id))
            .is_some_and(|(left, right)| left.same_canonical_schema(right))
    }

    #[cfg(test)]
    pub(in crate::compiler_frontend) fn pending(&self) -> &FxHashSet<FunctionId> {
        &self.pending
    }

    #[cfg(test)]
    pub(in crate::compiler_frontend) fn visit_count(&self, id: FunctionId) -> usize {
        self.total_visits.get(&id).copied().unwrap_or_default()
    }

    pub(in crate::compiler_frontend) fn work_functions<'a>(
        &'a self,
        module: &'a HirModule,
    ) -> impl Iterator<Item = FunctionId> + 'a {
        self.pending.iter().copied().chain(
            self.unindexed
                .iter()
                .map(|&position| module.functions[position].id)
                .filter(|id| !self.pending.contains(id)),
        )
    }

    pub(in crate::compiler_frontend) fn has_work_for(&self, scope: &FxHashSet<FunctionId>) -> bool {
        scope.iter().any(|id| {
            self.pending.contains(id) || self.unindexed.contains(&self.bodies[id].position)
        })
    }

    pub(super) fn has_work(&self) -> bool {
        !self.unindexed.is_empty() || !self.pending.is_empty()
    }

    pub(super) fn solve(
        &mut self,
        checker: &mut BorrowChecker<'_>,
        scope: Option<&FxHashSet<FunctionId>>,
    ) -> Result<Vec<(FunctionId, bool)>, BorrowCheckError> {
        self.refresh_indices(checker)?;
        let queue = self.dependency_ready(checker.module, scope);
        #[cfg(test)]
        let on_visit = {
            self.visits.clear();
            let visits = &mut self.visits;
            let total_visits = &mut self.total_visits;
            move |id| {
                *visits.entry(id).or_default() += 1;
                *total_visits.entry(id).or_default() += 1;
            }
        };
        #[cfg(not(test))]
        let on_visit = |_| {};
        let result = checker.stabilize_return_alias_summaries(
            &self.indices,
            |id| self.callers.get(&id).into_iter().flatten(),
            scope,
            queue,
            on_visit,
            #[cfg(any(feature = "detailed_timers", feature = "benchmark_counters"))]
            Some(&mut self.bodies),
        );
        if result.is_ok() {
            if let Some(scope) = scope {
                for id in scope {
                    self.pending.remove(id);
                }
            } else {
                self.pending.clear();
            }
        }
        result
    }

    /// Local callers outside this scope can run only after the stable handoff accepts the row.
    pub(in crate::compiler_frontend) fn notify_scoped_callers(
        &mut self,
        module: &HirModule,
        scope: &FxHashSet<FunctionId>,
        source: FunctionId,
    ) {
        for &caller in self.callers.get(&source).into_iter().flatten() {
            let id = module.functions[caller].id;
            if !scope.contains(&id) {
                self.pending.insert(id);
            }
        }
    }

    fn refresh_indices(&mut self, checker: &BorrowChecker<'_>) -> Result<(), BorrowCheckError> {
        if self.unindexed.is_empty() {
            return Ok(());
        }
        // Close the dirty structural graph before extracting any scoped row. A dependency
        // outside the semantic scope may still contribute to the caller's fixed descriptor.
        let rebuilding = &self.unindexed;
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(
            FrontendCounter::BorrowIndexRebuildFunctions,
            rebuilding.len(),
        );
        #[cfg(feature = "detailed_timers")]
        let _rebuild_timing = checker.timing.map(|timing| {
            timing.start(
                TimingMetric::FrontendBorrowConvergeIndexRebuild,
                TimingMetric::FrontendGeneratedBorrowIndexRebuild,
            )
        });
        let mut remapped = ReturnAliasIndices::default();
        for &position in rebuilding {
            let id = checker.module.functions[position].id;
            // Actual rewrites discarded their old descriptors at the epoch reset.
            if let Some(index) = self.indices.remove(&id) {
                remapped.insert(id, index);
            }
        }
        let result = SparseFunction::rebuild_sparse_for(
            checker,
            rebuilding.iter().copied(),
            &mut self.indices,
            &remapped,
        )
        .and_then(|()| {
            for &position in rebuilding {
                let id = checker.module.functions[position].id;
                if let Some(old) = remapped.get(&id) {
                    let rebuilt = self.indices.get(&id).expect("rebuilt metadata index");
                    if !old.same_canonical_schema(rebuilt) {
                        return Err(checker.diagnostics.internal_error(format!(
                            "Block remap changed the borrow metadata schema for function '{}'",
                            checker.diagnostics.function_name(id)
                        )));
                    }
                }
            }
            Ok(())
        });
        if let Err(error) = result {
            // Do not leave a retained row paired with a mismatched descriptor.
            for &position in rebuilding {
                self.indices.remove(&checker.module.functions[position].id);
            }
            self.indices.extend(remapped);
            return Err(error);
        }
        for &position in rebuilding {
            let id = checker.module.functions[position].id;
            if !remapped.contains_key(&id) {
                for &callee in self.indices[&id].callees() {
                    self.callers.entry(callee).or_default().insert(position);
                }
            }
        }
        self.unindexed.clear();
        Ok(())
    }

    fn dependency_ready(
        &self,
        module: &HirModule,
        scope: Option<&FxHashSet<FunctionId>>,
    ) -> VecDeque<usize> {
        let in_scope = |id: &FunctionId| scope.is_none_or(|scope| scope.contains(id));
        let mut roots: Vec<_> = if let Some(scope) = scope {
            scope
                .iter()
                .filter(|id| self.pending.contains(*id))
                .map(|id| self.bodies[id].position)
                .collect()
        } else {
            self.pending
                .iter()
                .map(|id| self.bodies[id].position)
                .collect()
        };
        roots.sort_unstable();
        let mut seen = FxHashSet::default();
        let mut stack = Vec::new();
        let mut ready = VecDeque::with_capacity(roots.len());
        // DFS finish order puts all pending callees outside a caller's SCC first.
        // Backedges within the SCC are handled by the existing fair requeue.
        for root in roots
            .into_iter()
            .map(|position| module.functions[position].id)
        {
            if !seen.insert(root) {
                continue;
            }
            stack.push((root, self.indices[&root].callees().iter()));
            while let Some((id, callees)) = stack.last_mut() {
                if let Some(&callee) = callees.next() {
                    if in_scope(&callee) && self.pending.contains(&callee) && seen.insert(callee) {
                        stack.push((callee, self.indices[&callee].callees().iter()));
                    }
                } else {
                    ready.push_back(self.bodies[id].position);
                    stack.pop();
                }
            }
        }
        ready
    }
}

fn remove_reverse_callers(
    callers: &mut FxHashMap<FunctionId, BTreeSet<usize>>,
    position: usize,
    callees: &[FunctionId],
) {
    for callee in callees {
        let owners = callers.get_mut(callee).expect("indexed reverse edge");
        owners.remove(&position);
        if owners.is_empty() {
            callers.remove(callee);
        }
    }
}

/// Per-block read liveness and direct-assignment facts for one function.
///
/// Read liveness kills the incoming value at a definition so rebound locals do not stay live
/// across backedges. Direct assignments remain separate: the borrow-state consumer decides
/// whether assigning a local writes through a source alias rather than rebinding storage.
struct BlockLiveness {
    upward_exposed_reads: RootSet,
    definitions: RootSet,
    direct_assignments: RootSet,
}

impl BlockLiveness {
    fn new(local_count: usize) -> Self {
        Self {
            upward_exposed_reads: RootSet::empty(local_count),
            definitions: RootSet::empty(local_count),
            direct_assignments: RootSet::empty(local_count),
        }
    }

    fn record_read(&mut self, local_index: usize) {
        // A read that follows a definition in the same block observes the new value, so it says
        // nothing about whether the value arriving at block entry is still needed.
        if !self.definitions.contains(local_index) {
            self.upward_exposed_reads.insert(local_index);
        }
    }

    fn record_definition(&mut self, local_index: usize) {
        self.definitions.insert(local_index);
    }
}

/// Selects successor combination and the owned block facts to propagate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockPropagation {
    /// MAY future read, with definition kills.
    AnyPath,
    /// MUST future read, with definition kills.
    EveryPath,
    /// MAY direct assignment reachability, without definition kills.
    AnyAssignment,
}

/// Per-local facts gathered while the dense local index is built.
///
/// WHY: the layout projects three parallel per-local vectors from these facts, and positional
///      access to two adjacent booleans makes the projection easy to misread.
struct LocalLayoutFacts {
    mutable: bool,
    region: RegionId,
    has_in_place_mutation_surface: bool,
}

impl<'a> BorrowChecker<'a> {
    pub(super) fn seed_public_call_summaries(
        module: &HirModule,
        diagnostics: &BorrowDiagnostics<'_>,
    ) -> Result<FxHashMap<FunctionId, PublicCallSummary>, BorrowCheckError> {
        // Parameter mutability is stored on locals. Gather it once globally, then project
        // parameter-order access and transfer facts into the single retained call contract.
        let mut local_mutability_by_id = FxHashMap::default();
        for block in &module.blocks {
            for local in &block.locals {
                local_mutability_by_id.insert(local.id, local.mutable);
            }
        }

        let mut summaries = FxHashMap::default();
        let mut parameter_owner_locals = FxHashSet::default();

        for function in &module.functions {
            if summaries.contains_key(&function.id) {
                return Err(diagnostics.internal_error(
                    format!(
                        "Borrow checker found duplicate local function id '{}' while building public call summaries",
                        function.id
                    ),
                ));
            }

            let mut parameters = Vec::with_capacity(function.params.len());
            let mut parameter_locals = FxHashSet::default();

            for (position, param) in function.params.iter().enumerate() {
                if !parameter_locals.insert(*param) {
                    return Err(diagnostics.internal_error(
                        format!(
                            "Borrow checker found duplicate parameter local '{}' at position {} in function '{}'",
                            diagnostics.local_name(*param),
                            position,
                            diagnostics.function_name(function.id)
                        ),
                    ));
                }
                if !parameter_owner_locals.insert(*param) {
                    return Err(diagnostics.internal_error(format!(
                        "Borrow checker found parameter local '{}' owned by more than one function",
                        diagnostics.local_name(*param)
                    )));
                }

                let Some(is_mutable) = local_mutability_by_id.get(param).copied() else {
                    return Err(diagnostics.internal_error(
                        format!(
                            "Borrow checker could not resolve mutability for parameter local '{}' in function '{}'",
                            diagnostics.local_name(*param),
                            diagnostics.function_name(function.id)
                        ),
                    ));
                };

                let access = if is_mutable {
                    PublicCallParameterAccess::Mutable
                } else {
                    PublicCallParameterAccess::Shared
                };

                parameters.push(PublicCallParameterSummary {
                    access,
                    mutation: PublicCallMutationEffect::NoWrite,
                });
            }

            summaries.insert(
                function.id,
                PublicCallSummary {
                    parameters,
                    return_alias: FunctionReturnAliasSummary::Pending,
                    escapes_builtin_failure: false,
                    uses_fast_semantics: false,
                    may_trap: false,
                    may_fail: false,
                    may_suspend: false,
                },
            );
        }

        Ok(summaries)
    }

    #[cfg(test)]
    pub(super) fn build_public_call_summaries(
        &mut self,
    ) -> Result<ReturnAliasIndices, BorrowCheckError> {
        self.public_call_summaries =
            Self::seed_public_call_summaries(self.module, &self.diagnostics)?;

        let indices = SparseFunction::build_sparse(self)?;
        let mut callers = ReturnAliasCallers::default();
        for (position, function) in self.module.functions.iter().enumerate() {
            for &callee in indices[&function.id].callees() {
                callers.entry(callee).or_default().push(position);
            }
        }
        self.stabilize_return_alias_summaries(
            &indices,
            |id| callers.get(&id).into_iter().flatten(),
            None,
            (0..self.module.functions.len()).collect(),
            |_| {},
            #[cfg(any(feature = "detailed_timers", feature = "benchmark_counters"))]
            None,
        )
        .map(|_| indices)
    }

    fn stabilize_return_alias_summaries<'b, I: IntoIterator<Item = &'b usize>>(
        &mut self,
        indices: &ReturnAliasIndices,
        callers: impl Fn(FunctionId) -> I,
        scope: Option<&FxHashSet<FunctionId>>,
        mut queue: VecDeque<usize>,
        mut on_visit: impl FnMut(FunctionId),
        #[cfg(any(feature = "detailed_timers", feature = "benchmark_counters"))] mut bodies: Option<
            &mut FxHashMap<FunctionId, FunctionMetadata>,
        >,
    ) -> Result<Vec<(FunctionId, bool)>, BorrowCheckError> {
        if queue.is_empty() {
            return Ok(Vec::new());
        }
        #[cfg(feature = "benchmark_counters")]
        let count_extractions = frontend_counters_active();
        #[cfg(any(feature = "detailed_timers", feature = "benchmark_counters"))]
        let track_extractions = {
            #[cfg(feature = "benchmark_counters")]
            let counters = count_extractions;
            #[cfg(not(feature = "benchmark_counters"))]
            let counters = false;
            #[cfg(feature = "detailed_timers")]
            let timers = self.timing.is_some();
            #[cfg(not(feature = "detailed_timers"))]
            let timers = false;
            counters || timers
        };
        let record_changes = scope.is_some();
        let mut changed = FxHashMap::<FunctionId, bool>::default();
        let mut queued = FxHashSet::default();
        for &position in &queue {
            queued.insert(position);
        }
        while let Some(position) = queue.pop_front() {
            queued.remove(&position);
            let function = &self.module.functions[position];
            let previous = &self.public_call_summaries[&function.id];
            let index = &indices[&function.id];
            if index.awaiting_ordered_callee(self) {
                // A local structural candidate may be indexed before its row.
                // Its existing reverse edge will requeue it when the row settles.
                continue;
            }
            on_visit(function.id);
            let facts = {
                #[cfg(any(feature = "detailed_timers", feature = "benchmark_counters"))]
                let first = track_extractions
                    && bodies.as_deref_mut().is_some_and(|bodies| {
                        !std::mem::replace(
                            &mut bodies.get_mut(&function.id).expect("known body").extracted,
                            true,
                        )
                    });
                #[cfg(feature = "benchmark_counters")]
                if count_extractions && bodies.is_some() {
                    let counter = if first {
                        FrontendCounter::BorrowFirstExtractions
                    } else if matches!(previous.return_alias, FunctionReturnAliasSummary::Pending) {
                        FrontendCounter::BorrowDirtyReextractions
                    } else {
                        FrontendCounter::BorrowDependencyRevisits
                    };
                    add_frontend_counter(counter, 1);
                }
                #[cfg(feature = "detailed_timers")]
                let _extraction_timing = self.timing.map(|timing| {
                    if first {
                        timing.start(
                            TimingMetric::FrontendBorrowConvergeFirstExtraction,
                            TimingMetric::FrontendGeneratedBorrowFirstExtraction,
                        )
                    } else {
                        timing.start(
                            TimingMetric::FrontendBorrowConvergeReextraction,
                            TimingMetric::FrontendGeneratedBorrowReextraction,
                        )
                    }
                });
                index.evaluate_canonical(self, function)?
            };
            let prior = previous.return_alias.facts();
            increment_frontend_counter(FrontendCounter::BorrowAllocationPreflights);
            let admission = CallAllocationAdmission::new_with_ordered(
                &previous.parameters,
                Some(&facts),
                Some(allocation_outcomes(&function.return_contract)),
                index.ordered_descriptor(),
            )?;
            let widened =
                admission.transition(Some(previous))? == PublicCallSummaryTransition::Widened;
            // The index already proved the ordered descriptor's cells and results.
            // Admission matched this row's entire layout-bearing payload to it.
            if widened && index.ordered_descriptor().is_none() {
                facts.validate_layout_after_shape(&self.local_allocation_layout(function))?;
            }
            if !widened {
                if record_changes && index.ordered_descriptor().is_some() {
                    changed.entry(function.id).or_default();
                }
                continue;
            }
            // Settling a bottom row records admission but does not change callers' transfer.
            let notify = prior.is_some() || admission.has_transfer();
            let return_alias = FunctionReturnAliasSummary::Known(Box::new(facts));
            self.public_call_summaries
                .get_mut(&function.id)
                .expect("prior summary")
                .return_alias = return_alias;
            if record_changes {
                *changed.entry(function.id).or_default() |= notify;
            }
            if notify {
                for &caller in callers(function.id) {
                    if scope.is_none_or(|scope| scope.contains(&self.module.functions[caller].id))
                        && queued.insert(caller)
                    {
                        queue.push_back(caller);
                    }
                }
            }
        }
        Ok(changed.into_iter().collect())
    }

    pub(super) fn finalize_public_call_summary_effects(
        &mut self,
        function: &HirFunction,
        reachable_blocks: &[BlockId],
        report: &mut super::types::BorrowCheckReport,
    ) -> Result<bool, BorrowCheckError> {
        let mut parameter_positions = FxHashMap::default();
        for (position, parameter) in function.params.iter().enumerate() {
            parameter_positions.insert(*parameter, position);
        }

        let mut mutation_positions = FxHashSet::default();
        let record_parameter_mutation = |positions: &mut FxHashSet<_>, root: &LocalId| {
            if let Some(position) = parameter_positions.get(root) {
                positions.insert(*position);
            }
        };
        let record_call = |target: &CallTarget,
                           args: &[HirValueId],
                           values: &SiteValueFacts,
                           terminator,
                           positions: &mut FxHashSet<_>| {
            for (index, argument) in args.iter().enumerate() {
                if self.call_argument_writes(target, index)? {
                    let fact = values.get(*argument).ok_or_else(|| {
                        if terminator {
                            self.diagnostics.internal_error(
                                "Missing call argument borrow fact during call-summary publication",
                            )
                        } else {
                            self.diagnostics.internal_error(format!(
                                "Borrow checker is missing value facts for argument {} while finalizing public call summary for function '{}'",
                                index,
                                self.diagnostics.function_name(function.id)
                            ))
                        }
                    })?;
                    for root in &fact.roots {
                        record_parameter_mutation(positions, root);
                    }
                }
            }
            Ok::<(), BorrowCheckError>(())
        };
        let record_map = |receiver: &HirValueId,
                          values: &SiteValueFacts,
                          terminator,
                          positions: &mut FxHashSet<_>| {
            let fact = values.get(*receiver).ok_or_else(|| {
                if terminator {
                    self.diagnostics.internal_error(
                        "Missing Invoke map receiver borrow fact during call-summary publication",
                    )
                } else {
                    self.diagnostics.internal_error(format!(
                        "Borrow checker is missing map receiver value facts while finalizing public call summary for function '{}'",
                        self.diagnostics.function_name(function.id)
                    ))
                }
            })?;
            // Keys and stored values are borrowed inputs, not mutated parameters.
            for root in &fact.roots {
                record_parameter_mutation(positions, root);
            }
            Ok::<(), BorrowCheckError>(())
        };
        for block_id in reachable_blocks {
            let block = self.block_by_id_or_error(*block_id, function.id)?;
            let mut block_diverged = false;
            for statement in &block.statements {
                // A call with no reachable success lane can stop transfer inside this block.
                // Do not ascribe effects to a syntactically present but unexecuted suffix.
                let Some(statement_fact) = report.analysis.statement_facts.get(&statement.id)
                else {
                    block_diverged = true;
                    break;
                };

                match &statement.kind {
                    // Only a write to an existing place mutates a parameter. HIR validation keeps
                    // definitions off parameter locals. `written_roots` excludes roots accessed
                    // exclusively to issue a mutation-capable alias, so a slot rebind does not
                    // publish a write to its source.
                    HirStatementKind::Write {
                        target: HirWriteTarget::AssignPlace(_),
                        ..
                    } => {
                        for root in &statement_fact.written_roots {
                            record_parameter_mutation(&mut mutation_positions, root);
                        }
                    }
                    HirStatementKind::Call { target, args, .. } => {
                        record_call(
                            target,
                            self.module.expressions.values(*args),
                            &statement_fact.values,
                            false,
                            &mut mutation_positions,
                        )?;
                        if !self.call_lane_can_return(target, false) {
                            block_diverged = true;
                            break;
                        }
                    }
                    HirStatementKind::MapOp { op, receiver, .. }
                        if op.requires_mutable_receiver() =>
                    {
                        record_map(
                            receiver,
                            &statement_fact.values,
                            false,
                            &mut mutation_positions,
                        )?;
                    }
                    _ => {}
                }
            }
            if block_diverged {
                continue;
            }
            let Some(terminator_fact) = report.analysis.terminator_facts.get(block_id) else {
                continue;
            };
            // A terminating call mutates its arguments before divergence exactly like an ordinary
            // call. Its effects must still reach this function's public summary even though the
            // block has no successor.
            if let HirTerminator::Invoke {
                operation: HirFallibleOperation::Call { target, args },
                ..
            }
            | HirTerminator::NeverCall { target, args } = &block.terminator
            {
                record_call(
                    target,
                    self.module.expressions.values(*args),
                    &terminator_fact.values,
                    true,
                    &mut mutation_positions,
                )?;
            }
            if let HirTerminator::Invoke {
                operation: HirFallibleOperation::MapOp { op, receiver, .. },
                ..
            } = &block.terminator
                && op.requires_mutable_receiver()
            {
                record_map(
                    receiver,
                    &terminator_fact.values,
                    true,
                    &mut mutation_positions,
                )?;
            }
        }

        let Some(summary) = self.public_call_summaries.get_mut(&function.id) else {
            return Err(self.diagnostics.internal_error(format!(
                "Borrow checker is missing the public call summary for function '{}'",
                self.diagnostics.function_name(function.id)
            )));
        };

        let mut changed = false;
        for (position, parameter) in summary.parameters.iter_mut().enumerate() {
            if mutation_positions.contains(&position)
                && parameter.mutation != PublicCallMutationEffect::Writes
            {
                parameter.mutation = PublicCallMutationEffect::Writes;
                changed = true;
            }
        }

        Ok(changed)
    }

    fn call_argument_writes(
        &self,
        target: &CallTarget,
        argument_index: usize,
    ) -> Result<bool, BorrowCheckError> {
        if let CallTarget::External(function_id) = target {
            let Some(definition) = self
                .external_package_registry
                .get_function_by_id(*function_id)
            else {
                return Err(self.diagnostics.internal_error(format!(
                    "Borrow checker could not resolve host call target '{}' while finalizing public call summary",
                    function_id.name(),
                )));
            };
            let Some(parameter) = definition.parameters.get(argument_index) else {
                return Err(self.diagnostics.internal_error(format!(
                    "Borrow checker found out-of-range argument {} while finalizing host call summary for '{}'",
                    argument_index, definition.name
                )));
            };
            return Ok(parameter.access_kind == ExternalAccessKind::Mutable);
        }
        let summary = self.call_signatures().summary(target).ok_or_else(|| {
            self.diagnostics.internal_error(match target {
                CallTarget::Local(id) => format!(
                    "Borrow checker is missing the public call summary for function '{}'",
                    self.diagnostics.function_name(*id)
                ),
                CallTarget::CrossModule(origin) => format!(
                    "Borrow checker is missing the provider call summary for imported function {origin:?}"
                ),
                CallTarget::ModulePrivate(identity) => format!(
                    "Borrow checker is missing the call summary for module-private function {identity:?}"
                ),
                CallTarget::Generated(identity) => format!(
                    "Borrow checker is missing the call summary for generated function {identity:?}"
                ),
                CallTarget::Callback(contract) => format!(
                    "Borrow checker is missing the call summary for callback contract {contract:?}"
                ),
                CallTarget::External(_) => unreachable!("host mutation is checked separately"),
            })
        })?;
        let parameter = summary.parameters.get(argument_index).ok_or_else(|| {
            let target = match target {
                CallTarget::Local(id) => {
                    format!("call summary for function '{}'", self.diagnostics.function_name(*id))
                }
                CallTarget::CrossModule(origin) => format!("imported call summary for {origin:?}"),
                CallTarget::ModulePrivate(identity) => format!("module-private call summary for {identity:?}"),
                CallTarget::Generated(identity) => format!("generated call summary for {identity:?}"),
                CallTarget::Callback(contract) => format!("callback call summary for {contract:?}"),
                CallTarget::External(_) => unreachable!("host mutation is checked separately"),
            };
            self.diagnostics.internal_error(format!(
                "Borrow checker found out-of-range argument {argument_index} while finalizing {target}"
            ))
        })?;
        Ok(parameter.mutation == PublicCallMutationEffect::Writes)
    }

    /// Classifies one local's type for mutable-access root selection.
    ///
    /// WHY: production HIR always registers its type ids. An unregistered id means the layout
    ///      consumer was handed a module without its defining `TypeEnvironment`, which is an
    ///      infrastructure failure rather than a conservative semantic answer.
    fn local_has_in_place_mutation_surface(
        &self,
        type_id: TypeId,
    ) -> Result<bool, BorrowCheckError> {
        let class = classify_hir_type(type_id, self.type_environment)?;
        Ok(class.has_in_place_mutation_surface())
    }

    #[cfg(test)]
    pub(super) fn build_function_layout(
        &self,
        function: &HirFunction,
        reachable_blocks: &[BlockId],
    ) -> Result<FunctionLayout, BorrowCheckError> {
        self.build_function_layout_with_index(function, reachable_blocks, None)
    }

    pub(super) fn build_function_layout_with_index(
        &self,
        function: &HirFunction,
        reachable_blocks: &[BlockId],
        index: Option<&SparseFunction>,
    ) -> Result<FunctionLayout, BorrowCheckError> {
        // Borrow state uses dense indices for speed.
        // Build one stable LocalId -> dense index layout from reachable blocks.
        let mut local_info_by_id = FxHashMap::default();

        for block_id in reachable_blocks {
            let block = self.block_by_id_or_error(*block_id, function.id)?;
            for local in &block.locals {
                local_info_by_id.insert(
                    local.id,
                    LocalLayoutFacts {
                        mutable: local.mutable,
                        region: local.region,
                        has_in_place_mutation_surface: self
                            .local_has_in_place_mutation_surface(local.ty)?,
                    },
                );
            }
        }

        let mut local_ids = local_info_by_id.keys().copied().collect::<Vec<_>>();
        local_ids.sort_by_key(|local_id| local_id.0);

        let local_mutable = local_ids
            .iter()
            .map(|local_id| local_info_by_id[local_id].mutable)
            .collect::<Vec<_>>();
        let local_has_in_place_mutation_surface = local_ids
            .iter()
            .map(|local_id| local_info_by_id[local_id].has_in_place_mutation_surface)
            .collect::<Vec<_>>();
        let local_regions = local_ids
            .iter()
            .map(|local_id| local_info_by_id[local_id].region)
            .collect::<Vec<_>>();
        let local_index_by_id = local_ids
            .iter()
            .copied()
            .zip(0..)
            .collect::<FxHashMap<_, _>>();

        // HIR loop lowering materialises an iterable into a compiler temporary so the loop can
        // reuse one stable place across its header and backedge. Future-use analysis works on
        // local IDs, so carry uses of those direct alias carriers back to their source roots.
        // Without this bridge, an item read can look like the final use of the source collection
        // even though the hidden iterable carrier still reads it on the next iteration.
        let compiler_alias_source_roots_by_local = self.compiler_alias_source_roots(
            function,
            reachable_blocks,
            &local_index_by_id,
            local_ids.len(),
        )?;

        let reachable_block_set = reachable_blocks.iter().copied().collect::<FxHashSet<_>>();
        let mut local_first_write_order = vec![-1; local_ids.len()];
        let mut local_last_use_order = vec![-1; local_ids.len()];
        let mut statement_order_by_id = FxHashMap::default();
        let mut terminator_order_by_block = FxHashMap::default();
        let mut block_successors = FxHashMap::default();
        let mut block_local_max_use_order = FxHashMap::default();
        let mut block_liveness = FxHashMap::default();
        let mut entry_has_predecessor = false;
        let mut next_order_key = 0i32;

        for block_id in reachable_blocks {
            let block = self.block_by_id_or_error(*block_id, function.id)?;
            let mut max_use_order = vec![-1; local_ids.len()];
            #[cfg(feature = "benchmark_counters")]
            add_frontend_counter(
                FrontendCounter::BorrowValidationDenseLayoutSlots,
                max_use_order.len(),
            );
            let mut liveness = BlockLiveness::new(local_ids.len());
            let mut indexed_loads = index.map(|index| index.indexed_loads(*block_id));

            for statement in &block.statements {
                // WHAT: assign a deterministic ordinal key for this statement.
                // WHY: same-line source locations are not sufficient for precise move decisions.
                let order_key = next_order_key;
                next_order_key += 1;
                statement_order_by_id.insert(statement.id, order_key);

                let mut read = |index: usize| {
                    local_last_use_order[index] = local_last_use_order[index].max(order_key);
                    max_use_order[index] = max_use_order[index].max(order_key);
                    liveness.record_read(index);
                };
                if let Some(loads) = &mut indexed_loads {
                    loads
                        .next()
                        .expect("indexed statement loads")
                        .iter()
                        .copied()
                        .for_each(read);
                } else {
                    collect_statement_loaded_locals(
                        &self.module.expressions,
                        statement,
                        &mut |id| {
                            if let Some(&index) = local_index_by_id.get(&id) {
                                read(index);
                            }
                        },
                    );
                }
                let mut updates = InlineVec::Empty;
                collect_statement_writes(&statement.kind, |target| {
                    let (local, definition) = match target {
                        HirWriteTarget::DefineLocal(local) => (local, true),
                        HirWriteTarget::AssignPlace(place) => (place.root, false),
                    };
                    if let Some(&index) = local_index_by_id.get(&local) {
                        let first_write = &mut local_first_write_order[index];
                        if *first_write < 0 {
                            *first_write = order_key;
                        }
                        local_last_use_order[index] = local_last_use_order[index].max(order_key);
                        max_use_order[index] = max_use_order[index].max(order_key);
                        if definition {
                            liveness.record_definition(index);
                        } else {
                            updates.push(index);
                        }
                        if matches!(statement.kind, HirStatementKind::Write { .. })
                            && (definition
                                || matches!(target, HirWriteTarget::AssignPlace(place)
                                if place.projections.is_empty()))
                        {
                            liveness.direct_assignments.insert(index);
                        }
                    }
                });
                // Updates need the preceding value unless this statement also defines the slot.
                for index in updates {
                    liveness.record_read(index);
                }
            }

            for (target_index, source_roots) in
                compiler_alias_source_roots_by_local.iter().enumerate()
            {
                let target_use_order = max_use_order[target_index];
                if target_use_order < 0 {
                    continue;
                }

                for source_index in source_roots.iter_ones() {
                    local_last_use_order[source_index] =
                        local_last_use_order[source_index].max(target_use_order);
                    max_use_order[source_index] = max_use_order[source_index].max(target_use_order);
                }
            }

            // WHAT: terminators also participate in future-use classification.
            // WHY: return/branch conditions can be the last read of a root in the block.
            let terminator_order = next_order_key;
            next_order_key += 1;
            terminator_order_by_block.insert(*block_id, terminator_order);

            let mut read = |index: usize| {
                local_last_use_order[index] = local_last_use_order[index].max(terminator_order);
                max_use_order[index] = max_use_order[index].max(terminator_order);
                liveness.record_read(index);
            };
            if let Some(loads) = &mut indexed_loads {
                loads
                    .next()
                    .expect("indexed terminator loads")
                    .iter()
                    .copied()
                    .for_each(read);
            } else {
                collect_terminator_loaded_locals(
                    &self.module.expressions,
                    &block.terminator,
                    &mut |id| {
                        if let Some(&index) = local_index_by_id.get(&id) {
                            read(index);
                        }
                    },
                );
            }
            if let HirTerminator::Jump { args, .. } = &block.terminator {
                // Transport reads the old source occurrences before defining the merge slots.
                // These are liveness dependencies, not additional source-semantic access facts.
                for argument in args {
                    if let Some(index) = local_index_by_id.get(&argument.source).copied() {
                        liveness.record_read(index);
                        local_last_use_order[index] =
                            local_last_use_order[index].max(terminator_order);
                        max_use_order[index] = max_use_order[index].max(terminator_order);
                    }
                }
                for argument in args {
                    if let Some(index) = local_index_by_id.get(&argument.destination).copied() {
                        liveness.record_definition(index);
                        if local_first_write_order[index] < 0 {
                            local_first_write_order[index] = terminator_order;
                        }
                    }
                }
            }
            if let HirTerminator::Invoke {
                success_results,
                error_result,
                ..
            } = &block.terminator
            {
                // Both outcomes replace the preceding iteration's values, after operand reads.
                for local in success_results.iter().chain(std::iter::once(error_result)) {
                    if let Some(index) = local_index_by_id.get(local).copied() {
                        liveness.record_definition(index);
                        if local_first_write_order[index] < 0 {
                            local_first_write_order[index] = terminator_order;
                        }
                    }
                }
            }

            // A read of a direct alias carrier is a read of the roots it carries. Union the source
            // roots in unconditionally: an in-block definition of a source root cannot be proven to
            // precede the carrier read here, and over-approximating liveness is the safe direction.
            for (carrier_index, source_roots) in
                compiler_alias_source_roots_by_local.iter().enumerate()
            {
                if liveness.upward_exposed_reads.contains(carrier_index) {
                    liveness.upward_exposed_reads.union_with(source_roots);
                }
            }

            block_liveness.insert(*block_id, liveness);
            block_local_max_use_order.insert(*block_id, max_use_order);
            let successors = terminator_targets(&block.terminator)
                .into_iter()
                .filter(|successor| reachable_block_set.contains(successor))
                .collect::<Vec<_>>();
            entry_has_predecessor |= successors.contains(&function.entry);
            block_successors.insert(*block_id, successors);
        }

        // Share lexical visibility with forward state kills so a later loop-local declaration
        // cannot keep the previous iteration's alias active across its region exit.
        let visible_locals_by_block =
            self.build_visibility_masks(function.id, &local_regions, reachable_blocks)?;

        let (may_use_from_block, must_use_from_block) = compute_future_use_sets(
            local_ids.len(),
            reachable_blocks,
            &block_successors,
            &block_liveness,
            &visible_locals_by_block,
        );
        let may_assign_from_block = propagate_block_facts(
            local_ids.len(),
            reachable_blocks,
            &block_successors,
            &block_liveness,
            &visible_locals_by_block,
            BlockPropagation::AnyAssignment,
        );

        let mut layout = FunctionLayout::new(FunctionLayoutInputs {
            local_ids,
            local_index_by_id,
            local_mutable,
            local_has_in_place_mutation_surface,
            local_first_write_order,
            local_last_use_order,
            statement_order_by_id,
            terminator_order_by_block,
            block_local_max_use_order,
            block_successors,
            visible_locals_by_block,
            may_use_from_block,
            must_use_from_block,
            may_assign_from_block,
        });
        layout.acyclic_entry_block = (!entry_has_predecessor).then_some(function.entry);
        Ok(layout)
    }

    fn compiler_alias_source_roots(
        &self,
        function: &HirFunction,
        reachable_blocks: &[BlockId],
        local_index_by_id: &FxHashMap<LocalId, usize>,
        local_count: usize,
    ) -> Result<Vec<RootSet>, BorrowCheckError> {
        let mut source_roots_by_local = (0..local_count)
            .map(|_| RootSet::empty(local_count))
            .collect::<Vec<_>>();

        for block_id in reachable_blocks {
            let block = self.block_by_id_or_error(*block_id, function.id)?;
            for statement in &block.statements {
                let (target_local, value) = match &statement.kind {
                    HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(local),
                        value,
                    } => (*local, *value),
                    HirStatementKind::Write {
                        target: HirWriteTarget::AssignPlace(place),
                        value,
                    } if self
                        .module
                        .expressions
                        .projections(place.projections)
                        .is_empty() =>
                    {
                        (place.root, *value)
                    }
                    _ => continue,
                };

                if self.module.side_table.local_origin_kind(target_local)
                    != Some(HirLocalOriginKind::CompilerTemp)
                {
                    continue;
                }

                let HirExpressionKind::Load(place) =
                    &self.module.expressions.expression(value).kind
                else {
                    continue;
                };
                if self.module.expressions.expression(value).value_kind
                    != crate::compiler_frontend::hir::expressions::ValueKind::Place
                {
                    continue;
                }
                let source_local = place.root;

                let Some(target_index) = local_index_by_id.get(&target_local).copied() else {
                    continue;
                };
                let Some(source_index) = local_index_by_id.get(&source_local).copied() else {
                    continue;
                };
                source_roots_by_local[target_index].insert(source_index);
            }
        }

        // Compiler temporaries can be assigned from another direct alias carrier. Close that tiny
        // relation once so future-use propagation reaches the original source root without adding a
        // second runtime alias-analysis path.
        let mut changed = true;
        while changed {
            changed = false;
            for target_index in 0..local_count {
                let direct_sources = source_roots_by_local[target_index].clone();
                let mut closed_sources = direct_sources.clone();

                for source_index in direct_sources.iter_ones() {
                    closed_sources.union_with(&source_roots_by_local[source_index]);
                }

                if closed_sources != source_roots_by_local[target_index] {
                    source_roots_by_local[target_index] = closed_sources;
                    changed = true;
                }
            }
        }

        Ok(source_roots_by_local)
    }

    fn build_visibility_masks(
        &self,
        function_id: FunctionId,
        local_regions: &[RegionId],
        reachable_blocks: &[BlockId],
    ) -> Result<FxHashMap<BlockId, RootSet>, BorrowCheckError> {
        // A local is visible in a block when local.region is an ancestor
        // of block.region in the lexical region tree.
        let mut masks = FxHashMap::default();
        let mut by_region = FxHashMap::<RegionId, RootSet>::default();

        for block_id in reachable_blocks {
            let block = self.block_by_id_or_error(*block_id, function_id)?;
            let mask = match by_region.entry(block.region) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let mut mask = RootSet::empty(local_regions.len());
                    for (local_index, &local_region) in local_regions.iter().enumerate() {
                        if self.is_region_ancestor_of(local_region, block.region, *block_id)? {
                            mask.insert(local_index);
                        }
                    }
                    entry.insert(mask)
                }
            };
            masks.insert(*block_id, mask.clone());
        }

        Ok(masks)
    }

    pub(super) fn is_region_ancestor_of(
        &self,
        ancestor: crate::compiler_frontend::hir::ids::RegionId,
        mut region: crate::compiler_frontend::hir::ids::RegionId,
        block_id: BlockId,
    ) -> Result<bool, BorrowCheckError> {
        // Walk parent links from `region` to root.
        loop {
            if region == ancestor {
                return Ok(true);
            }

            let Some(parent) = self.region_parent_by_id.get(&region).copied() else {
                return Err(self.diagnostics.internal_error(format!(
                    "Borrow checker could not resolve region '{}' while analyzing block '{}'",
                    region.0, block_id
                )));
            };

            let Some(parent) = parent else {
                return Ok(false);
            };
            region = parent;
        }
    }

    pub(super) fn collect_reachable_blocks(
        &self,
        function: &HirFunction,
    ) -> Result<Vec<BlockId>, BorrowCheckError> {
        // Breadth-first traversal over explicit terminator successors.
        crate::compiler_frontend::hir::utils::collect_reachable_blocks(
            function.entry,
            |block_id, visit| {
                let block = self.block_by_id_or_error(block_id, function.id)?;
                for_each_terminator_target(&block.terminator, visit);
                Ok(())
            },
        )
    }

    fn call_lane_can_return(&self, target: &CallTarget, error_lane: bool) -> bool {
        if let CallTarget::External(_) = target {
            return true;
        }
        let Some(summary) = self.call_signatures().summary(target) else {
            return true;
        };
        let FunctionReturnAliasSummary::Known(facts) = &summary.return_alias else {
            return true;
        };
        if error_lane {
            facts.error.can_return()
        } else {
            facts.success.can_return()
        }
    }

    pub(super) fn collect_summary_reachable_blocks(
        &self,
        function: &HirFunction,
    ) -> Result<Vec<BlockId>, BorrowCheckError> {
        // Follow only lanes whose callee summary can return so mandatory validation of
        // syntactically present continuations never leaks unexecuted effects into summaries.
        crate::compiler_frontend::hir::utils::collect_reachable_blocks(
            function.entry,
            |block_id, visit| {
                let block = self.block_by_id_or_error(block_id, function.id)?;
                if block.statements.iter().any(|statement| {
                    matches!(
                        &statement.kind,
                        HirStatementKind::Call { target, .. }
                            if !self.call_lane_can_return(target, false)
                    )
                }) {
                    return Ok(());
                }
                if let HirTerminator::Invoke {
                    operation: HirFallibleOperation::Call { target, .. },
                    success,
                    failure,
                    ..
                } = &block.terminator
                {
                    if self.call_lane_can_return(target, false) {
                        visit(*success);
                    }
                    if self.call_lane_can_return(target, true) {
                        visit(*failure);
                    }
                } else {
                    for_each_terminator_target(&block.terminator, visit);
                }
                Ok(())
            },
        )
    }
}

fn compute_future_use_sets(
    local_count: usize,
    reachable_blocks: &[BlockId],
    block_successors: &FxHashMap<BlockId, Vec<BlockId>>,
    block_liveness: &FxHashMap<BlockId, BlockLiveness>,
    visible_locals_by_block: &FxHashMap<BlockId, RootSet>,
) -> (FxHashMap<BlockId, RootSet>, FxHashMap<BlockId, RootSet>) {
    // WHAT: derives per-block MAY/MUST future-use summaries by backward liveness propagation.
    // WHY: transfer needs O(1) future-use classification when deciding borrow versus move, and
    //      alias-conflict checks need to know whether the value arriving at a block is still
    //      required. Both are liveness questions, so the definition kill is what stops a rebound
    //      local from looking used forever once a loop back-edge makes its own body reachable.
    //
    //      live_in[b]  = upward_exposed_reads[b] | (live_out[b] & !definitions[b])
    //      live_out[b] = combine over successors: union for MAY, intersection for MUST
    let may_use_from_block = propagate_block_facts(
        local_count,
        reachable_blocks,
        block_successors,
        block_liveness,
        visible_locals_by_block,
        BlockPropagation::AnyPath,
    );

    let must_use_from_block = propagate_block_facts(
        local_count,
        reachable_blocks,
        block_successors,
        block_liveness,
        visible_locals_by_block,
        BlockPropagation::EveryPath,
    );

    (may_use_from_block, must_use_from_block)
}

fn propagate_block_facts(
    local_count: usize,
    reachable_blocks: &[BlockId],
    block_successors: &FxHashMap<BlockId, Vec<BlockId>>,
    block_liveness: &FxHashMap<BlockId, BlockLiveness>,
    visible_locals_by_block: &FxHashMap<BlockId, RootSet>,
    propagation: BlockPropagation,
) -> FxHashMap<BlockId, RootSet> {
    // MAY grows from nothing; MUST shrinks from everything so loops converge on the roots that
    // survive on every path rather than on the first path visited.
    let seed = match propagation {
        BlockPropagation::AnyPath | BlockPropagation::AnyAssignment => RootSet::empty(local_count),
        BlockPropagation::EveryPath => RootSet::full(local_count),
    };

    let mut live_in = FxHashMap::default();
    for block_id in reachable_blocks {
        live_in.insert(*block_id, seed.clone());
    }

    let mut changed = true;
    while changed {
        changed = false;

        for block_id in reachable_blocks.iter().rev() {
            let successors = block_successors
                .get(block_id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);

            let mut next = combine_successor_facts(local_count, successors, &live_in, propagation);

            if let Some(liveness) = block_liveness.get(block_id) {
                match propagation {
                    BlockPropagation::AnyPath | BlockPropagation::EveryPath => {
                        next.subtract_with(&liveness.definitions);
                        next.union_with(&liveness.upward_exposed_reads);
                    }

                    // Assignment can be a source alias holder use even when no old value is read.
                    // Keep this reachability fact independent of definition-killing read liveness.
                    BlockPropagation::AnyAssignment => {
                        next.union_with(&liveness.direct_assignments);
                        if let Some(mask) = visible_locals_by_block.get(block_id) {
                            next.intersect_with(mask);
                        }
                    }
                }
            }

            let should_update = live_in
                .get(block_id)
                .map(|existing| existing != &next)
                .unwrap_or(true);

            if should_update {
                live_in.insert(*block_id, next);
                changed = true;
            }
        }
    }

    live_in
}

fn combine_successor_facts(
    local_count: usize,
    successors: &[BlockId],
    live_in: &FxHashMap<BlockId, RootSet>,
    propagation: BlockPropagation,
) -> RootSet {
    // An exit block has no successor, so nothing is required after it on either lattice.
    if successors.is_empty() {
        return RootSet::empty(local_count);
    }

    match propagation {
        BlockPropagation::AnyPath | BlockPropagation::AnyAssignment => {
            let mut union = RootSet::empty(local_count);
            for successor in successors {
                if let Some(successor_live_in) = live_in.get(successor) {
                    union.union_with(successor_live_in);
                }
            }
            union
        }

        BlockPropagation::EveryPath => {
            let mut intersection = RootSet::full(local_count);
            for successor in successors {
                match live_in.get(successor) {
                    Some(successor_live_in) => {
                        intersection.intersect_with(successor_live_in);
                    }
                    // An unreachable successor contributes no guaranteed future use.
                    None => return RootSet::empty(local_count),
                }
            }
            intersection
        }
    }
}

pub(super) fn collect_statement_writes(
    statement: &HirStatementKind,
    mut visit: impl FnMut(HirWriteTarget),
) {
    if let HirStatementKind::Write { target, .. } = *statement {
        visit(target);
    } else {
        for_each_statement_result(statement, |_, destination| {
            visit(match destination {
                HirLocalDestination::Define(local) => HirWriteTarget::DefineLocal(local),
                HirLocalDestination::Update(local) => {
                    HirWriteTarget::AssignPlace(HirPlace::local(local))
                }
            });
        });
    }
}

pub(super) fn collect_statement_loaded_locals(
    expressions: &HirExpressionStore,
    statement: &HirStatement,
    visitor: &mut impl FnMut(LocalId),
) {
    if let HirStatementKind::PushRuntimeFragment { vec_local, .. } = statement.kind {
        visitor(vec_local);
    }
    for_each_statement_read(expressions, statement, |value| {
        collect_expression_loaded_locals(expressions, value, visitor);
    });
}

pub(super) fn for_each_statement_read(
    expressions: &HirExpressionStore,
    statement: &HirStatement,
    mut reads: impl FnMut(HirValueId),
) {
    match &statement.kind {
        HirStatementKind::Write { target, value } => {
            if let HirWriteTarget::AssignPlace(place) = target {
                for index in expressions.place_index_values(*place) {
                    reads(index);
                }
            }
            reads(*value);
        }
        HirStatementKind::ReserveCallOperand { operand, .. } => reads(*operand),
        HirStatementKind::Call { args, .. } => {
            for arg in expressions.values(*args) {
                reads(*arg);
            }
        }
        HirStatementKind::MapOp { receiver, args, .. } => {
            reads(*receiver);
            for arg in expressions.values(*args) {
                reads(*arg);
            }
        }
        HirStatementKind::NumericOp { operands, .. } => match operands {
            HirNumericOperands::Unary { operand } => {
                reads(*operand);
            }
            HirNumericOperands::Binary { left, right } => {
                reads(*left);
                reads(*right);
            }
        },
        HirStatementKind::RangeCandidate {
            current, step, end, ..
        } => {
            reads(*current);
            reads(*step);
            reads(*end);
        }
        HirStatementKind::FormatFloat { source, .. }
        | HirStatementKind::ValidateFloat { source, .. }
        | HirStatementKind::FastStoreConversion { source, .. } => {
            reads(*source);
        }
        HirStatementKind::Expr(expression) => {
            reads(*expression);
        }
        HirStatementKind::LoopStepFailure { .. } => {}
        HirStatementKind::PushRuntimeFragment { value, .. } => reads(*value),
    }
}

pub(super) fn collect_terminator_loaded_locals(
    expressions: &HirExpressionStore,
    terminator: &HirTerminator,
    visitor: &mut impl FnMut(LocalId),
) {
    for_each_terminator_read(expressions, terminator, |value| {
        collect_expression_loaded_locals(expressions, value, visitor);
    });
}

pub(super) fn for_each_terminator_read(
    expressions: &HirExpressionStore,
    terminator: &HirTerminator,
    mut reads: impl FnMut(HirValueId),
) {
    match terminator {
        // Jump argument passing is CFG plumbing, not a semantic value use.
        HirTerminator::Jump { .. } => {}
        HirTerminator::If { condition, .. } => reads(*condition),
        HirTerminator::Invoke { operation, .. } => {
            for value in operation.operands(expressions) {
                reads(value);
            }
        }
        HirTerminator::Match { scrutinee, arms } => {
            reads(*scrutinee);
            for arm in arms {
                if let Some(value) = arm.pattern.value() {
                    reads(value);
                }
            }
        }
        HirTerminator::Return(values) => {
            for value in expressions.values(*values) {
                reads(*value);
            }
        }
        HirTerminator::ReturnError(value) => reads(*value),
        HirTerminator::NeverCall { args, .. } => {
            for value in expressions.values(*args) {
                reads(*value);
            }
        }
        HirTerminator::AssertFailure { message, .. } => reads(*message),

        HirTerminator::RuntimeFailure { .. } => {
            // Runtime-failure messages are backend-facing text, not HIR expressions.
        }

        HirTerminator::Uninitialized => {
            // Internal placeholder — no expressions to visit.
        }
        HirTerminator::Break { .. } | HirTerminator::Continue { .. } => {}
    }
}

/// Visits every local read by one expression tree, in evaluation order.
///
/// WHAT: walks the tree in pre-order with an explicit stack of child iterators. Each node is
/// visited before its children, and siblings keep source order.
/// WHY: nested arithmetic can be deeper than the thread stack allows, so the walk must not
/// recurse once per nesting level.
fn collect_expression_loaded_locals(
    expressions: &HirExpressionStore,
    expression_id: HirValueId,
    visitor: &mut impl FnMut(LocalId),
) {
    visit_expression_read(expressions, expression_id, visitor);
    let mut frames = vec![expressions.child_values(expression_id)];
    while let Some(frame) = frames.last_mut() {
        match frame.next() {
            Some(child) => {
                visit_expression_read(expressions, child, visitor);
                frames.push(expressions.child_values(child));
            }
            None => {
                frames.pop();
            }
        }
    }
}

/// Reports the local that a load or copy node reads directly.
///
/// WHY: index operands are separate child expressions, so the caller's child iteration walks
/// them; reporting them here as well would count each read twice.
fn visit_expression_read(
    expressions: &HirExpressionStore,
    expression_id: HirValueId,
    visitor: &mut impl FnMut(LocalId),
) {
    if let HirExpressionKind::Load(place) | HirExpressionKind::Copy(place) =
        &expressions.expression(expression_id).kind
    {
        visitor(place.root);
    }
}

#[cfg(test)]
#[path = "tests/borrow_checker_metadata_tests.rs"]
mod borrow_checker_metadata_tests;
