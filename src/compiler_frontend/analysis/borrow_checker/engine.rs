//! Borrow-checker fixed-point engine.
//!
//! WHAT: runs the per-function forward dataflow analysis, state joins, and fact persistence.
//! WHY: separating the algorithm from the module seam keeps `mod.rs` a structural map and makes
//!      the engine independently readable.

use crate::borrow_log;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::diagnostics::BorrowDiagnostics;
use crate::compiler_frontend::analysis::borrow_checker::metadata::SparseFunction;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    AllocId, AllocationRetirement, BorrowState, CapturedValue, CellId, FunctionLayout, LocalState,
    OrderKey, RootSet, SmallSet, StoreReceipt, TypedStore, UNKNOWN_ORDER_KEY, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::facts::{
    AccessFootprint, Carrier, Demand, ObservationBoundary, ObservationCheckpoint, PlaceUse,
    ValueFactBuffer, ValueObservations,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::typed_call::{
    CapturedPosts, MatchedComponent, MatchedLane, MatchedStratum,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::{
    BlockTransferStats, BorrowTransferContext, CapturedCallBatch, CapturedDestination,
    CapturedDetachment, EdgeTransferView, InlineVec, InvokeLayerOp, InvokeTransfer, OperationView,
    ReplayStates, transfer_block,
};
use crate::compiler_frontend::analysis::borrow_checker::types::{
    BorrowAnalysis, BorrowCheckReport, BorrowCheckStats, BorrowDropSite, BorrowDropSiteKind,
    FunctionBorrowSummary, LocalMode, OptionalTransferStatus, StatementBorrowFact,
    TerminatorBorrowFact, ValueBorrowFact,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeIdentity, CanonicalTypeProjectionContext, project_type_id_to_canonical_identity,
};
use crate::compiler_frontend::compiler_messages::{DiagnosticPlace, InvalidMutableAccessReason};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::hir_side_table::CallOperandSchedule;
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirValueId, LocalId, RegionId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::statements::CallOperandSiteId;
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::hir::utils::try_for_each_terminator_target;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::add_frontend_counter_lazy;
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::public_call_summary::typed::Role;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
#[cfg(feature = "detailed_timers")]
use crate::timing::TimingMetric;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
#[cfg(test)]
use std::cell::RefCell;
use std::collections::{BTreeSet, BinaryHeap, VecDeque, hash_map::Entry};
use std::rc::Rc;

#[cfg(test)]
#[path = "transfer/tests/invoke_edge_tests.rs"]
mod invoke_edge_tests;

pub(super) struct ForwardEdgeSource<'a> {
    pub(super) function: FunctionId,
    pub(super) block: BlockId,
    pub(super) terminator: &'a HirTerminator,
    pub(super) view: EdgeTransferView<'a>,
    pub(super) order: OrderKey,
}

pub(super) struct SparseEvaluation {
    pub exits: FxHashMap<BlockId, ReplayStates>,
    pub retained: BTreeSet<usize>,
    pub permissions:
        BTreeSet<crate::compiler_frontend::public_call_summary::typed::PermissionTarget>,
}

#[derive(Default)]
struct FunctionObservations {
    blocks: FxHashMap<BlockId, ValueObservations>,
    edges: FxHashMap<(BlockId, usize), ValueObservations>,
    diverges: FxHashSet<BlockId>,
    reached: FxHashSet<BlockId>,
    unreachable_invokes: FxHashMap<BlockId, [bool; 2]>,
    carrier_origins: FxHashMap<AllocId, usize>,
}

impl FunctionObservations {
    fn record_block(
        &mut self,
        block: BlockId,
        observations: ValueObservations,
        diverges: bool,
    ) -> bool {
        let divergence_changed = if diverges {
            self.diverges.insert(block)
        } else {
            self.diverges.remove(&block)
        };
        if observations.is_empty() {
            self.blocks.remove(&block);
        } else {
            self.blocks.insert(block, observations);
        }
        divergence_changed
    }

    fn record_origins(&mut self, observations: &ValueObservations, state: &BorrowState) {
        for (_, boundary) in &observations.splits {
            if let ObservationBoundary::Checkpoint(checkpoint) = boundary {
                for candidate in &checkpoint.candidates {
                    if let Carrier::Cell(CellId::Projected(holder, _), ..) = candidate
                        && let Some(local) = state.alloc_origin_local(*holder)
                    {
                        self.carrier_origins.insert(*holder, local);
                    }
                }
            }
        }
    }

    fn solve<'s>(
        &'s self,
        layout: &FunctionLayout,
    ) -> Option<(BlockId, &'s ObservationCheckpoint, &'s Carrier)> {
        if !self
            .blocks
            .values()
            .chain(self.edges.values())
            .any(ValueObservations::has_obligations)
        {
            return None;
        }
        let executable = |block: BlockId, edge: usize| {
            !self.diverges.contains(&block)
                && self
                    .unreachable_invokes
                    .get(&block)
                    .is_none_or(|lanes| !lanes[edge])
        };
        let successors = |block| {
            layout.block_successors[&block]
                .iter()
                .copied()
                .enumerate()
                .filter(move |&(edge, successor)| {
                    executable(block, edge) && self.reached.contains(&successor)
                })
        };

        let mut predecessors = FxHashMap::<BlockId, Vec<BlockId>>::default();
        for &block in &self.reached {
            for (_, successor) in successors(block) {
                predecessors.entry(successor).or_default().push(block);
            }
        }
        let mut pending: FxHashSet<_> = self
            .blocks
            .keys()
            .copied()
            .chain(self.edges.keys().map(|&(block, _)| block))
            .collect();
        let mut worklist: VecDeque<_> = pending.iter().copied().collect();
        let mut entry_demand = FxHashMap::<BlockId, Demand>::default();
        let mut conflict: Option<(BlockId, &ObservationCheckpoint, &Carrier)> = None;
        while let Some(block) = worklist.pop_front() {
            pending.remove(&block);
            let mut check = |checkpoint: &'s ObservationCheckpoint, demand: &Demand| {
                let offender = checkpoint
                    .candidates
                    .iter()
                    .filter(|carrier| {
                        demand.contains(*carrier) || checkpoint.pending.contains(*carrier)
                    })
                    .min();
                if let Some(offender) = offender
                    && conflict.is_none_or(|(prior_block, prior, prior_offender)| {
                        (checkpoint.order, checkpoint.span, block.0, offender)
                            < (prior.order, prior.span, prior_block.0, prior_offender)
                    })
                {
                    conflict = Some((block, checkpoint, offender));
                }
            };
            let mut demand = Demand::default();
            for (edge, successor) in successors(block) {
                let next = entry_demand.get(&successor);
                if let Some(summary) = self.edges.get(&(block, edge)) {
                    let mut edge_demand = next.cloned().unwrap_or_default();
                    summary.backward(&mut edge_demand, &mut check);
                    demand.extend(edge_demand);
                } else if let Some(next) = next {
                    demand.extend(next.iter().cloned());
                }
            }
            if let Some(summary) = self.blocks.get(&block) {
                summary.backward(&mut demand, check);
            }
            if !demand.is_empty() && entry_demand.get(&block) != Some(&demand) {
                entry_demand.insert(block, demand);
                if let Some(predecessors) = predecessors.get(&block) {
                    for &pred in predecessors {
                        if pending.insert(pred) {
                            worklist.push_back(pred);
                        }
                    }
                }
            }
        }
        conflict
    }
}

pub(super) struct BorrowChecker<'a> {
    pub(super) module: &'a HirModule,
    pub(super) type_environment: &'a TypeEnvironment,
    type_projection: CanonicalTypeProjectionContext<'a>,
    pub(super) external_package_registry: &'a ExternalPackageRegistry,
    pub(super) string_table: &'a StringTable,
    pub(super) path_fork: &'a PathInternerFork,
    pub(super) diagnostics: BorrowDiagnostics<'a>,
    // Fast ID lookups used throughout analysis.
    pub(super) block_index_by_id: FxHashMap<BlockId, usize>,
    pub(super) region_parent_by_id: FxHashMap<RegionId, Option<RegionId>>,
    // One frontend-owned local call contract used by transfer and retained for semantic consumers.
    pub(super) public_call_summaries: FxHashMap<FunctionId, PublicCallSummary>,
    pub(super) local_types: FxHashMap<LocalId, TypeId>,
    scoped_operand_holders: FxHashSet<LocalId>,
    scheduled_functions: FxHashSet<FunctionId>,
    #[cfg(feature = "detailed_timers")]
    pub(super) timing: Option<super::transfer::BorrowTiming>,
    #[cfg(test)]
    pub(super) forward_probe: Option<RefCell<ForwardProbe>>,
}

impl<'a> BorrowChecker<'a> {
    pub(super) fn new(
        module: &'a HirModule,
        type_environment: &'a TypeEnvironment,
        external_package_registry: &'a ExternalPackageRegistry,
        path_fork: &'a PathInternerFork,
        string_table: &'a StringTable,
    ) -> Self {
        Self::without_transfer_indices(
            module,
            type_environment,
            external_package_registry,
            path_fork,
            string_table,
        )
        .with_local_types()
        .with_region_parents()
    }

    pub(super) fn without_transfer_indices(
        module: &'a HirModule,
        type_environment: &'a TypeEnvironment,
        external_package_registry: &'a ExternalPackageRegistry,
        path_fork: &'a PathInternerFork,
        string_table: &'a StringTable,
    ) -> Self {
        let block_index_by_id = module
            .blocks
            .iter()
            .enumerate()
            .map(|(index, block)| (block.id, index))
            .collect::<FxHashMap<_, _>>();

        Self {
            module,
            type_environment,
            type_projection:
                crate::compiler_frontend::ast::generic_functions::registered_type_projection(
                    type_environment,
                    external_package_registry,
                ),
            external_package_registry,
            string_table,
            path_fork,
            diagnostics: BorrowDiagnostics::new(module, path_fork, string_table),
            block_index_by_id,
            region_parent_by_id: FxHashMap::default(),
            public_call_summaries: FxHashMap::default(),
            local_types: FxHashMap::default(),
            scoped_operand_holders: super::metadata::scoped_operand_holders(module),
            scheduled_functions: module
                .side_table
                .call_operands()
                .sites()
                .map(|(_, site)| site.owner)
                .collect(),
            #[cfg(feature = "detailed_timers")]
            timing: None,
            #[cfg(test)]
            forward_probe: None,
        }
    }

    #[cfg(feature = "detailed_timers")]
    pub(super) fn with_timing(mut self, timing: Option<super::transfer::BorrowTiming>) -> Self {
        self.timing = timing;
        self
    }

    pub(super) fn with_type_projection(
        mut self,
        projection: &CanonicalTypeProjectionContext<'a>,
    ) -> Self {
        self.type_projection = *projection;
        self
    }

    pub(super) fn project_type(&self, ty: TypeId) -> Option<CanonicalTypeIdentity> {
        project_type_id_to_canonical_identity(ty, self.type_environment, &self.type_projection).ok()
    }

    pub(super) fn with_local_types(mut self) -> Self {
        self.local_types = self
            .module
            .blocks
            .iter()
            .flat_map(|block| &block.locals)
            .map(|local| (local.id, local.ty))
            .collect();
        self
    }

    fn with_region_parents(mut self) -> Self {
        self.region_parent_by_id = self
            .module
            .regions
            .iter()
            .map(|region| (region.id(), region.parent()))
            .collect();
        self
    }

    pub(super) fn call_operand_schedule(
        &self,
        function: FunctionId,
    ) -> Option<&CallOperandSchedule> {
        (!self.scheduled_functions.is_empty() && self.scheduled_functions.contains(&function))
            .then(|| self.module.side_table.call_operands())
    }

    pub(super) fn transfer_context(&self, function: FunctionId) -> BorrowTransferContext<'_> {
        let schedule = self.call_operand_schedule(function);
        BorrowTransferContext {
            external_package_registry: self.external_package_registry,
            public_call_summaries: &self.public_call_summaries,
            imported_call_summaries: &self.module.imported_call_summaries,
            module_private_call_summaries: &self.module.module_private_call_summaries,
            generated_call_summaries: &self.module.generated_call_summaries,
            local_types: &self.local_types,
            structs: &self.module.structs,
            choices: &self.module.choices,
            expressions: &self.module.expressions,
            call_operands: schedule,
            scoped_operand_holders: (schedule.is_some() && !self.scoped_operand_holders.is_empty())
                .then_some(&self.scoped_operand_holders),
            type_environment: self.type_environment,
            type_projection: self.type_projection,
            diagnostics: BorrowDiagnostics::new(self.module, self.path_fork, self.string_table),
            typed_call_cache: Default::default(),
            #[cfg(feature = "detailed_timers")]
            timing: self.timing,
        }
    }

    #[cfg(test)]
    pub(super) fn run(
        mut self,
        summaries: FxHashMap<FunctionId, PublicCallSummary>,
    ) -> Result<BorrowCheckReport, BorrowCheckError> {
        self.public_call_summaries = summaries;
        let indices = SparseFunction::build_sparse(&self)?;
        self.run_validation(|id| indices.get(&id))
    }

    #[cfg(test)]
    pub(super) fn run_cold(mut self) -> Result<BorrowCheckReport, BorrowCheckError> {
        let indices = self.build_public_call_summaries()?;
        self.run_validation(|id| indices.get(&id))
    }

    pub(super) fn run_validation<'index>(
        mut self,
        index: impl Fn(FunctionId) -> Option<&'index SparseFunction>,
    ) -> Result<BorrowCheckReport, BorrowCheckError> {
        #[cfg(feature = "detailed_timers")]
        let _validation_timing = self.timing.map(|timing| {
            timing.start(
                TimingMetric::FrontendBorrowConvergeValidation,
                TimingMetric::FrontendGeneratedBorrowValidation,
            )
        });
        let mut report = BorrowCheckReport::default();

        for function in &self.module.functions {
            let function_stats =
                self.validate_function(function, || index(function.id), &mut report)?;
            report.stats.functions_analyzed += 1;
            report.stats.blocks_analyzed += function_stats.reachable_blocks;
            report.stats.worklist_iterations += function_stats.worklist_iterations;
        }

        self.finalize_public_call_summary_effects_to_fixed_point(&mut report)?;

        report.analysis.public_call_summaries = self.public_call_summaries;

        borrow_log!(format!(
            "[Borrow] Completed borrow checking: functions={} blocks={} states={} facts={{stmt:{} term:{} value:{}}}",
            report.stats.functions_analyzed,
            report.stats.blocks_analyzed,
            report.analysis.total_state_snapshots(),
            report.analysis.statement_facts.len(),
            report.analysis.terminator_facts.len(),
            report.analysis.value_facts.len()
        ));

        Ok(report)
    }

    fn validate_function<'index>(
        &self,
        function: &HirFunction,
        index: impl FnOnce() -> Option<&'index SparseFunction>,
        report: &mut BorrowCheckReport,
    ) -> Result<FunctionBorrowSummary, BorrowCheckError> {
        let reachable_blocks = self.collect_reachable_blocks(function)?;
        let mut layout = self.build_function_layout(function, &reachable_blocks)?;
        let role_parameters = if layout.has_mutable_formals {
            index()
                .ok_or_else(|| {
                    self.diagnostics.internal_error(format!(
                        "borrow validation has no fresh entry-role index for '{}'",
                        self.diagnostics.function_name(function.id)
                    ))
                })?
                .validation_parameters()
        } else {
            &[]
        };

        // Stage facts only when separate presentations need to be merged.
        let mut staged = (!role_parameters.is_empty()).then(|| {
            layout.append_entry_anchors(
                role_parameters
                    .iter()
                    .map(|&parameter| function.params[parameter]),
            );
            BorrowCheckReport::default()
        });
        let mut summary = self.analyze_presentation(
            function,
            &reachable_blocks,
            &layout,
            &[],
            staged.as_mut().unwrap_or(&mut *report),
        )?;
        if let Some(mut base) = staged {
            for (anchor, &parameter) in role_parameters.iter().enumerate() {
                for role in [Role::WholeAlias, Role::ProjectedAlias] {
                    let mut alternative = BorrowCheckReport::default();
                    let work = self.analyze_presentation(
                        function,
                        &reachable_blocks,
                        &layout,
                        &[(anchor, parameter, role)],
                        &mut alternative,
                    )?;
                    add_frontend_counter(FrontendCounter::BorrowEntryRoleAlternativeRuns, 1);
                    add_frontend_counter(
                        FrontendCounter::BorrowEntryRoleAlternativeBlockVisits,
                        work.worklist_iterations,
                    );
                    summary.worklist_iterations += work.worklist_iterations;
                    Self::merge_presentation_stats(&mut base.stats, &alternative.stats);
                    Self::merge_role_facts(&mut base.analysis, alternative.analysis);
                }
            }

            // Only accepted facts leave the staged report; its snapshots are baseline-only.
            Self::merge_presentation_stats(&mut report.stats, &base.stats);
            let facts = base.analysis;
            report
                .analysis
                .statement_facts
                .extend(facts.statement_facts);
            report
                .analysis
                .terminator_facts
                .extend(facts.terminator_facts);
            report
                .analysis
                .advisory_drop_sites
                .extend(facts.advisory_drop_sites);
            merge_value_facts(&mut report.analysis.value_facts, facts.value_facts);
            #[cfg(any(test, feature = "show_borrow_checker"))]
            {
                report
                    .analysis
                    .block_entry_states
                    .extend(facts.block_entry_states);
                report
                    .analysis
                    .block_exit_states
                    .extend(facts.block_exit_states);
                report
                    .analysis
                    .statement_entry_states
                    .extend(facts.statement_entry_states);
            }
        }
        report
            .analysis
            .function_summaries
            .insert(function.id, summary.clone());
        Ok(summary)
    }

    fn merge_presentation_stats(base: &mut BorrowCheckStats, extra: &BorrowCheckStats) {
        base.statements_analyzed += extra.statements_analyzed;
        base.terminators_analyzed += extra.terminators_analyzed;
        base.conflicts_checked += extra.conflicts_checked;
        base.state_joins += extra.state_joins;
    }

    /// Low-level tests exercise a deliberately supplied entry and worklist schedule, not the
    /// function-signature verdict. Source and cold entry points call `validate_function`.
    #[cfg(test)]
    pub(super) fn analyze_function(
        &self,
        function_index: usize,
        report: &mut BorrowCheckReport,
    ) -> Result<FunctionBorrowSummary, BorrowCheckError> {
        let function = &self.module.functions[function_index];
        let reachable_blocks = self.collect_reachable_blocks(function)?;
        let layout = self.build_function_layout(function, &reachable_blocks)?;
        self.analyze_presentation(function, &reachable_blocks, &layout, &[], report)
    }

    fn analyze_presentation(
        &self,
        function: &HirFunction,
        reachable_blocks: &[BlockId],
        layout: &FunctionLayout,
        entry_roles: &[(usize, usize, Role)],
        report: &mut BorrowCheckReport,
    ) -> Result<FunctionBorrowSummary, BorrowCheckError> {
        let visible_locals_by_block = &layout.visible_locals_by_block;
        let transfer_context = self.transfer_context(function.id);

        let mut in_states: FxHashMap<BlockId, BorrowState> = FxHashMap::default();
        let mut out_states: FxHashMap<BlockId, BorrowState> = FxHashMap::default();
        let mut invoke_by_block = FxHashMap::<BlockId, InvokeTransfer>::default();
        let mut observations = FunctionObservations::default();
        // HIR expression rows are immutable and may be shared across blocks. Keep only the
        // latest facts for each block during fixed-point iteration, then merge those surviving
        // snapshots after the state has stabilized.
        let mut final_value_facts_by_block: FxHashMap<BlockId, Vec<(HirValueId, ValueBorrowFact)>> =
            FxHashMap::default();
        let mut value_fact_buffer = ValueFactBuffer::new(layout.local_count());

        // Entry state starts as UNINIT, with parameters immediately initialized.
        let mut initial_state = BorrowState::new_uninitialized(layout.local_count());
        #[cfg(test)]
        if let Some(probe) = &self.forward_probe {
            initial_state = probe.borrow().entry.clone();
        }
        #[cfg(test)]
        let supplied_entry = self.forward_probe.is_some();
        #[cfg(not(test))]
        let supplied_entry = false;
        for param in &function.params {
            let Some(param_index) = layout.index_of(*param) else {
                return Err(self.diagnostics.internal_error(format!(
                    "Borrow checker could not map parameter '{}' into function state layout",
                    self.diagnostics.local_name(*param)
                )));
            };

            if !supplied_entry {
                initial_state.initialize_parameter(param_index);
            }
        }
        if let Some(mask) = visible_locals_by_block.get(&function.entry) {
            initial_state.kill_invisible(mask);
        }
        for &(anchor, parameter, role) in entry_roles {
            let local = layout
                .index_of(function.params[parameter])
                .expect("validated parameter");
            initial_state.initialize_entry_alias(
                local,
                layout.authored_locals().len() + anchor,
                role,
                layout.local_mutable[local],
            );
        }
        in_states.insert(function.entry, initial_state);

        let mut worklist = ForwardWorklist::new(function.entry, &layout.block_successors);
        let revisitable_until = worklist.revisitable_until(&layout.block_successors);
        #[cfg(test)]
        if let Some(probe) = &self.forward_probe {
            let probe = probe.borrow();
            worklist.fifo = probe.fifo.then(|| VecDeque::from([function.entry]));
            worklist.reverse_siblings = probe.reverse_siblings;
        }
        #[cfg(test)]
        let use_rank_proof = worklist.fifo.is_none();

        let mut summary = FunctionBorrowSummary {
            reachable_blocks: reachable_blocks.len(),
            mutable_call_sites: 0,
            worklist_iterations: 0,
        };

        borrow_log!(format!(
            "[Borrow] Analyzing function '{}' (entry={} blocks={})",
            self.diagnostics.function_name(function.id),
            function.entry,
            reachable_blocks.len()
        ));

        // Keep diagnostic priority independent of fact publication order.
        while let Some(block_id) = worklist.pop() {
            #[cfg(test)]
            if let Some(probe) = &self.forward_probe {
                probe.borrow_mut().dequeues.push(block_id);
            }
            summary.worklist_iterations += 1;
            let rank = worklist.ranks[&block_id];
            let consume_states = rank >= revisitable_until.get(rank).copied().unwrap_or(0);
            #[cfg(test)]
            let consume_states = use_rank_proof && consume_states;

            // Stored inputs are already narrowed to this block's visibility: the entry state and
            // every incoming edge are narrowed before insertion or join, and joining states
            // narrowed to the same mask stays narrowed.
            let mut output_state = if consume_states {
                let Some(state) = in_states.remove(&block_id) else {
                    continue;
                };
                #[cfg(any(test, feature = "show_borrow_checker"))]
                if entry_roles.is_empty() {
                    report
                        .analysis
                        .block_entry_states
                        .insert(block_id, state.to_snapshot(layout.authored_locals()));
                }
                state
            } else {
                let Some(state) = in_states.get(&block_id) else {
                    continue;
                };
                clone_validation_state(state)
            };

            let block = self.block_by_id_or_error(block_id, function.id)?;

            // Transfer the block once and collect facts while the state is hot.
            let block_stats = transfer_block(
                &transfer_context,
                layout,
                block,
                &mut output_state,
                &mut value_fact_buffer,
                #[cfg(any(test, feature = "show_borrow_checker"))]
                entry_roles.is_empty(),
            )?;
            self.merge_block_stats(&mut report.stats, &block_stats);
            summary.mutable_call_sites += block_stats.mutable_call_sites;

            #[cfg(any(test, feature = "show_borrow_checker"))]
            for (statement_id, snapshot) in block_stats.statement_entry_states {
                report
                    .analysis
                    .statement_entry_states
                    .insert(statement_id, snapshot);
            }
            for (statement_id, fact) in block_stats.statement_facts {
                report.analysis.statement_facts.insert(statement_id, fact);
            }
            let executes_terminator = block_stats.terminator_fact.is_some();
            if let Some((terminator_block, fact)) = block_stats.terminator_fact {
                report
                    .analysis
                    .terminator_facts
                    .insert(terminator_block, fact);
            } else {
                report.analysis.terminator_facts.remove(&block_id);
                report.analysis.advisory_drop_sites.remove(&block_id);
            }
            let value_facts = value_fact_buffer.drain_serialized(layout);
            if consume_states {
                merge_value_facts(&mut report.analysis.value_facts, value_facts);
            } else {
                final_value_facts_by_block.insert(block_id, value_facts.collect());
            }
            #[cfg(any(test, feature = "show_borrow_checker"))]
            if consume_states && entry_roles.is_empty() {
                report
                    .analysis
                    .block_exit_states
                    .insert(block_id, output_state.to_snapshot(layout.authored_locals()));
            }
            observations.record_origins(&block_stats.observations, &output_state);
            let divergence_changed =
                observations.record_block(block_id, block_stats.observations, block_stats.diverges);
            let mut invoke = block_stats.invoke;
            let previous_invoke = invoke_by_block.get(&block_id);
            let has_invoke_effects = !invoke.is_empty();
            let changed_out = consume_states
                || out_states.get(&block_id) != Some(&output_state)
                || divergence_changed
                || previous_invoke.map_or(has_invoke_effects, |previous| previous != &invoke);

            // If output state is unchanged, successor joins cannot change either.
            if !changed_out {
                continue;
            }
            observations.reached.insert(block_id);
            let unreachable = [invoke.success.unreachable, invoke.error.unreachable];
            if unreachable.iter().any(|&lane| lane) {
                observations
                    .unreachable_invokes
                    .insert(block_id, unreachable);
            } else {
                observations.unreachable_invokes.remove(&block_id);
            }
            if executes_terminator {
                self.record_advisory_drop_sites(function, block, layout, &output_state, report)?;
            }

            // Check feasibility against the common predecessor, not a state
            // already changed by a sibling edge.
            #[cfg(test)]
            let reverse_delivery = self
                .forward_probe
                .as_ref()
                .is_some_and(|probe| probe.borrow().reverse_delivery);
            #[cfg(not(test))]
            let reverse_delivery = false;
            let successors = &layout.block_successors[&block_id];
            let invoked = matches!(block.terminator, HirTerminator::Invoke { .. });
            let mut feasible = InlineVec::Empty;
            for index in 0..successors.len() {
                let edge_index = if reverse_delivery {
                    successors.len() - 1 - index
                } else {
                    index
                };
                let successor = successors[edge_index];
                let edge = (block_id, edge_index);
                #[cfg(test)]
                if let Some(probe) = &self.forward_probe {
                    probe.borrow_mut().deliveries.push(edge);
                }
                let invoke_lane = invoked.then(|| [&invoke.success, &invoke.error][edge_index]);
                if block_stats.diverges
                    || invoke_lane.is_some_and(|lane| lane.unreachable)
                    || !super::transfer::access::option_edge_is_possible(
                        OperationView::from_layout(layout),
                        &output_state,
                        &self.module.expressions,
                        &block.terminator,
                        edge_index,
                    )
                {
                    observations.edges.remove(&edge);
                    #[cfg(test)]
                    if let Some(probe) = &self.forward_probe {
                        probe.borrow_mut().edges.remove(&edge);
                    }
                    continue;
                }
                feasible.push((edge_index, successor));
            }
            let mut output = Some(output_state);
            let mut remaining = feasible.len();
            for (edge_index, successor) in feasible {
                let edge = (block_id, edge_index);
                remaining -= 1;

                let mut successor_input = if consume_states && remaining == 0 {
                    output.take().expect("last edge owns the output")
                } else {
                    clone_validation_state(output.as_ref().expect("shared output"))
                };
                let mut lane = invoked.then_some(if edge_index == 0 {
                    &mut invoke.success
                } else {
                    &mut invoke.error
                });
                // A single-visit block does not retain its invoke for later comparison.
                let captured = if consume_states {
                    lane.as_mut()
                        .and_then(|lane| lane.typed.take())
                        .map(Cow::Owned)
                } else {
                    lane.as_deref()
                        .and_then(|lane| lane.typed.as_ref())
                        .map(Cow::Borrowed)
                };
                let mut edge_observations = self.apply_forward_edge(
                    &ForwardEdgeSource {
                        function: function.id,
                        block: block.id,
                        terminator: &block.terminator,
                        view: EdgeTransferView::from(layout),
                        order: layout.terminator_order_or_unknown(block_id),
                    },
                    successor,
                    transfer_context.call_operand_edge_exits(block_id, edge_index),
                    lane.as_deref(),
                    captured,
                    &mut successor_input,
                )?;

                // Apply lexical visibility kills before join to prevent
                // branch-local aliases from leaking into outer regions.
                if let Some(mask) = visible_locals_by_block.get(&successor)
                    && successor_input.needs_visibility_narrowing(mask)
                {
                    let before = edge_observations.before_rekey(&successor_input);
                    successor_input.kill_invisible(mask);
                    edge_observations.after_rekey(
                        before,
                        &successor_input,
                        |slot| slot.retired(|local| !mask.contains(local)),
                        |id| successor_input.visible_allocation(id, mask),
                    );
                }
                #[cfg(test)]
                if let Some(probe) = &self.forward_probe {
                    probe
                        .borrow_mut()
                        .edges
                        .insert(edge, successor_input.clone());
                }
                if !edge_observations.is_empty() {
                    // Allocation IDs retain their diagnostic origin after rekeying.
                    observations.record_origins(&edge_observations, &successor_input);
                    observations.edges.insert(edge, edge_observations);
                } else {
                    observations.edges.remove(&edge);
                }

                // Revisit successors only when their input state grows.
                let changed_in = match in_states.get_mut(&successor) {
                    Some(existing) => {
                        report.stats.state_joins += 1;
                        #[cfg(feature = "benchmark_counters")]
                        add_frontend_counter_lazy(
                            FrontendCounter::BorrowValidationRowsJoined,
                            || {
                                existing.validation_row_count()
                                    + successor_input.validation_row_count()
                            },
                        );
                        existing.join_in_place(&successor_input)
                    }
                    None => {
                        in_states.insert(successor, successor_input);
                        true
                    }
                };
                if changed_in {
                    worklist.push(successor);
                }
            }
            #[cfg(test)]
            worklist.finish_successors();

            if !consume_states {
                out_states.insert(block_id, output.expect("revisits retain the output"));
                if has_invoke_effects {
                    invoke_by_block.insert(block_id, invoke);
                } else {
                    invoke_by_block.remove(&block_id);
                }
            }
        }
        #[cfg(test)]
        if let Some(probe) = &self.forward_probe {
            let mut probe = probe.borrow_mut();
            probe.block_observations = observations.blocks.clone();
            probe.observations = observations
                .edges
                .iter()
                .map(|(&edge, observations)| (edge, observations.clone()))
                .collect();
        }

        // The verdict uses final executable edges and cannot change forward state.
        if let Some((_, at, carrier)) = observations.solve(layout) {
            let local = match carrier {
                Carrier::Cell(CellId::Slot(slot), ..) | Carrier::Route(slot, ..) => {
                    Some(slot.local)
                }
                Carrier::Cell(CellId::Projected(holder, _), ..) => {
                    observations.carrier_origins.get(holder).copied()
                }
            };
            let diagnostics = &transfer_context.diagnostics;
            let name = |local: usize| diagnostics.local_place(layout.local_ids[local]);
            return Err(diagnostics.invalid_mutable_access(
                at.actor.map_or(DiagnosticPlace::Unknown, name),
                InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
                local.map(name),
                local.and_then(|local| diagnostics.local_source_span(layout.local_ids[local])),
                at.span,
            ));
        }

        if !final_value_facts_by_block.is_empty() {
            // Only merge the last visit to each block. Joins across final contexts are
            // order-independent (classification, sorted root union and transfer status).
            for block_id in reachable_blocks {
                if let Some(value_facts) = final_value_facts_by_block.remove(block_id) {
                    merge_value_facts(&mut report.analysis.value_facts, value_facts);
                }
            }
        }

        // Borrow-state snapshots support developer presentation only; downstream analyses use
        // the immutable semantic facts and fixed-point states above.
        #[cfg(any(test, feature = "show_borrow_checker"))]
        if entry_roles.is_empty() {
            for block_id in reachable_blocks {
                if let Some(state) = in_states.get(block_id) {
                    report
                        .analysis
                        .block_entry_states
                        .insert(*block_id, state.to_snapshot(layout.authored_locals()));
                }
                if let Some(state) = out_states.get(block_id) {
                    report
                        .analysis
                        .block_exit_states
                        .insert(*block_id, state.to_snapshot(layout.authored_locals()));
                }
            }
        }

        Ok(summary)
    }

    fn merge_role_facts(base: &mut BorrowAnalysis, alt: BorrowAnalysis) {
        for (id, fact) in alt.statement_facts {
            match base.statement_facts.entry(id) {
                Entry::Occupied(mut entry) => union_statement_fact(entry.get_mut(), &fact),
                Entry::Vacant(entry) => {
                    entry.insert(fact);
                }
            }
        }
        let mut alt_drops = alt.advisory_drop_sites;
        for (block, fact) in alt.terminator_facts {
            // Reaching the block is not enough: an earlier call can diverge before the
            // drop site. Only executed terminators vote, even when they have no candidates.
            match base.terminator_facts.entry(block) {
                Entry::Occupied(mut entry) => {
                    union_terminator_fact(entry.get_mut(), &fact);
                    Self::intersect_drop_sites(
                        base,
                        block,
                        alt_drops.get(&block).map(Vec::as_slice),
                    );
                }
                Entry::Vacant(entry) => {
                    entry.insert(fact);
                    if let Some(sites) = alt_drops.remove(&block) {
                        base.advisory_drop_sites.insert(block, sites);
                    }
                }
            }
        }

        let mut alt_values = alt.value_facts;
        let veto_missing_proof = |fact: &mut ValueBorrowFact| {
            // Value rows don't carry a complete execution certificate for absent facts.
            fact.optional_transfer = fact
                .optional_transfer
                .merge_completed_use(OptionalTransferStatus::NotAttempted);
        };
        for (id, fact) in &mut base.value_facts {
            if let Some(other) = alt_values.remove(id) {
                fact.merge(other);
            } else {
                veto_missing_proof(fact);
            }
        }
        for (id, mut fact) in alt_values {
            veto_missing_proof(&mut fact);
            base.value_facts.insert(id, fact);
        }
    }

    fn intersect_drop_sites(
        base: &mut BorrowAnalysis,
        block: BlockId,
        alternative: Option<&[BorrowDropSite]>,
    ) {
        let Entry::Occupied(mut entry) = base.advisory_drop_sites.entry(block) else {
            return;
        };
        let Some(alternative) = alternative else {
            entry.remove();
            return;
        };
        let sites = entry.get_mut();
        sites.retain_mut(|site| {
            let Some(other) = alternative.iter().find(|other| other.kind == site.kind) else {
                return false;
            };
            site.locals.retain(|local| other.locals.contains(local));
            !site.locals.is_empty()
        });
        if sites.is_empty() {
            entry.remove();
        }
    }

    pub(super) fn finalize_public_call_summary_effects_to_fixed_point(
        &mut self,
        report: &mut BorrowCheckReport,
    ) -> Result<(), BorrowCheckError> {
        let parameter_count = self
            .module
            .functions
            .iter()
            .map(|function| function.params.len())
            .sum::<usize>();
        let max_iterations = parameter_count.saturating_add(1);

        for _ in 0..max_iterations {
            let mut changed = false;
            let module = self.module;
            for function in &module.functions {
                if function.params.is_empty() {
                    continue;
                }
                let reachable_blocks = self.collect_reachable_blocks(function)?;
                changed |=
                    self.finalize_public_call_summary_effects(function, &reachable_blocks, report)?;
            }

            if !changed {
                return Ok(());
            }
        }

        Err(self
            .diagnostics
            .internal_error("Borrow checker could not stabilize local mutation summaries"))
    }

    fn record_advisory_drop_sites(
        &self,
        function: &HirFunction,
        block: &HirBlock,
        layout: &FunctionLayout,
        state: &BorrowState,
        report: &mut BorrowCheckReport,
    ) -> Result<(), BorrowCheckError> {
        let terminal = match block.terminator {
            HirTerminator::Return(_) | HirTerminator::ReturnError(_) => {
                Some(BorrowDropSiteKind::Return)
            }
            HirTerminator::Break { .. } => Some(BorrowDropSiteKind::Break),
            _ => None,
        };
        let region_exit = self.block_has_region_exit_edge(block, function.id)?;
        if terminal.is_none() && !region_exit {
            return Ok(());
        }
        let sites = &mut report.analysis.advisory_drop_sites;
        let locals = self.drop_candidate_locals_from_state(state, layout);
        if locals.is_empty() {
            sites.remove(&block.id);
            return Ok(());
        }
        let block_sites = match (region_exit, terminal) {
            (true, Some(kind)) => vec![
                BorrowDropSite {
                    kind: BorrowDropSiteKind::BlockExit,
                    locals: locals.clone(),
                },
                BorrowDropSite { kind, locals },
            ],
            (true, None) => vec![BorrowDropSite {
                kind: BorrowDropSiteKind::BlockExit,
                locals,
            }],
            (false, Some(kind)) => vec![BorrowDropSite { kind, locals }],
            (false, None) => unreachable!("blocks without drop sites were skipped"),
        };
        sites.insert(block.id, block_sites);

        Ok(())
    }

    fn drop_candidate_locals_from_state(
        &self,
        state: &BorrowState,
        layout: &FunctionLayout,
    ) -> Vec<LocalId> {
        let mut locals = Vec::new();

        for (index, local_id) in layout.authored_locals().iter().enumerate() {
            if state.binding_mode(index).contains(LocalMode::SLOT) {
                locals.push(*local_id);
            }
        }

        locals.sort_by_key(|local| local.0);
        locals.dedup_by_key(|local| local.0);
        locals
    }

    fn block_has_region_exit_edge(
        &self,
        block: &HirBlock,
        function_id: FunctionId,
    ) -> Result<bool, BorrowCheckError> {
        let mut has_region_exit_edge = false;

        try_for_each_terminator_target(&block.terminator, |successor| {
            let successor_block = self.block_by_id_or_error(successor, function_id)?;
            if !self.is_same_or_descendant_region(successor_block.region, block.region) {
                has_region_exit_edge = true;
            }

            Ok::<(), BorrowCheckError>(())
        })?;

        Ok(has_region_exit_edge)
    }

    fn is_same_or_descendant_region(&self, region: RegionId, ancestor: RegionId) -> bool {
        let mut current = Some(region);
        while let Some(region_id) = current {
            if region_id == ancestor {
                return true;
            }

            current = self.region_parent_by_id.get(&region_id).copied().flatten();
        }

        false
    }

    pub(super) fn block_by_id_or_error(
        &self,
        block_id: BlockId,
        function_id: FunctionId,
    ) -> Result<&crate::compiler_frontend::hir::blocks::HirBlock, BorrowCheckError> {
        let Some(index) = self.block_index_by_id.get(&block_id).copied() else {
            return Err(self.diagnostics.internal_error(format!(
                "Borrow checker could not resolve block '{}' while analyzing function '{}'",
                block_id,
                self.diagnostics.function_name(function_id)
            )));
        };

        Ok(&self.module.blocks[index])
    }

    fn merge_block_stats(&self, total: &mut BorrowCheckStats, block: &BlockTransferStats) {
        total.statements_analyzed += block.statements_analyzed;
        total.terminators_analyzed += block.terminators_analyzed;
        total.conflicts_checked += block.conflicts_checked;
    }

    /// Keep alternatives of the fixed support separate until boundary export.
    pub(super) fn evaluate_sparse_support(
        &self,
        context: &BorrowTransferContext<'_>,
        function: &HirFunction,
        mut entry: BorrowState,
        support: &super::metadata::ProjectedSupport<'_>,
        permission_entries: Option<&super::transfer::PermissionEntries>,
    ) -> Result<SparseEvaluation, BorrowCheckError> {
        use super::transfer::transfer_sparse_block;

        let recurring = support.recurring_blocks();
        let acyclic = recurring.is_empty();
        entry.use_indexed_recurring_blocks(recurring);
        if let Some(mask) = support.visibility(function.entry) {
            entry.kill_invisible(mask);
        }
        let entry_block = support.continuation(function.entry);
        let mut worklist = ForwardWorklist::with_ranks(entry_block, support.ranks());
        let mut inputs = FxHashMap::<_, ReplayStates>::default();
        inputs
            .entry(entry_block)
            .or_default()
            .insert(Rc::new(entry), !acyclic);
        let mut result = SparseEvaluation {
            exits: FxHashMap::default(),
            retained: BTreeSet::new(),
            permissions: BTreeSet::new(),
        };
        while let Some(block_id) = worklist.pop() {
            let block = self.block_by_id_or_error(block_id, function.id)?;
            if matches!(block.terminator, HirTerminator::Uninitialized) {
                return Err(context
                    .diagnostics
                    .internal_error("Missing terminator during sparse borrow transfer"));
            }
            let pending = if acyclic {
                // Every predecessor has already run in topological order.
                inputs
                    .remove(&block_id)
                    .expect("queued sparse inputs")
                    .into_pending()
            } else {
                inputs
                    .get_mut(&block_id)
                    .expect("queued sparse inputs")
                    .take_pending()
            };
            for state in pending {
                let view = support.block_view(block_id);
                let source = ForwardEdgeSource {
                    function: function.id,
                    block: block.id,
                    terminator: &block.terminator,
                    view: EdgeTransferView {
                        operations: view.operations,
                    },
                    order: view.terminator_order,
                };
                let transfer_terminator = view.transfer_terminator
                    || view.scheduled_terminator
                    || view.structural_terminator.is_some();
                for (state, invoke) in transfer_sparse_block(
                    context,
                    view,
                    block,
                    state,
                    &mut result.retained,
                    permission_entries.map(|entries| (entries, &mut result.permissions)),
                )? {
                    if matches!(
                        block.terminator,
                        HirTerminator::Return(_) | HirTerminator::ReturnError(_)
                    ) {
                        result
                            .exits
                            .entry(block_id)
                            .or_default()
                            .insert(state, false);
                        continue;
                    }
                    #[cfg(test)]
                    result
                        .exits
                        .entry(block_id)
                        .or_default()
                        .insert(Rc::clone(&state), false);
                    self.transfer_sparse_successors(
                        context,
                        &source,
                        transfer_terminator.then_some(&invoke),
                        state,
                        support,
                        |successor, incoming| {
                            if inputs
                                .entry(successor)
                                .or_default()
                                .insert(incoming, !acyclic)
                            {
                                worklist.push(successor);
                            }
                        },
                    )?;
                }
            }
        }
        Ok(result)
    }

    #[cfg(test)]
    pub(super) fn drive_sparse_support(
        &self,
        function: &HirFunction,
        entry: BorrowState,
        support: &super::metadata::ProjectedSupport<'_>,
    ) -> Result<FxHashMap<BlockId, Rc<BorrowState>>, BorrowCheckError> {
        Ok(self
            .evaluate_sparse_support(
                &self.transfer_context(function.id),
                function,
                entry,
                support,
                None,
            )?
            .exits
            .into_iter()
            .map(|(block, states)| {
                let mut states = states.into_iter();
                let mut joined = states.next().expect("exits are nonempty");
                for incoming in states {
                    Rc::make_mut(&mut joined).join_in_place(&incoming);
                }
                (block, joined)
            })
            .collect())
    }

    fn transfer_sparse_successors(
        &self,
        context: &BorrowTransferContext<'_>,
        source: &ForwardEdgeSource<'_>,
        terminator_effects: Option<&InvokeTransfer>,
        state: Rc<BorrowState>,
        support: &super::metadata::ProjectedSupport<'_>,
        mut deliver: impl FnMut(BlockId, Rc<BorrowState>),
    ) -> Result<(), BorrowCheckError> {
        let terminator = source.terminator;
        let mut lanes = terminator_effects
            .filter(|_| matches!(terminator, HirTerminator::Invoke { .. }))
            .map(|invoke| [&invoke.success, &invoke.error].into_iter());
        let jump_rebinds = terminator_effects.is_some()
            && matches!(terminator, HirTerminator::Jump { args, .. } if !args.is_empty());
        let mut feasible = InlineVec::Empty;
        let mut edge_index = 0;
        try_for_each_terminator_target(terminator, |successor| {
            let index = edge_index;
            edge_index += 1;
            let lane = lanes.as_mut().and_then(Iterator::next);
            if lane.is_some_and(|lane| lane.unreachable) {
                return Ok(());
            }
            if !super::transfer::access::option_edge_is_possible(
                source.view.operations,
                &state,
                &self.module.expressions,
                terminator,
                index,
            ) {
                return Ok(());
            }
            feasible.push((index, successor, lane));
            Ok::<_, BorrowCheckError>(())
        })?;
        let mut remaining = feasible.len();
        let mut state = Some(state);
        for (index, successor, lane) in feasible {
            remaining -= 1;
            let state = if remaining == 0 {
                state.take().expect("last sparse edge owns its state")
            } else {
                Rc::clone(state.as_ref().expect("shared sparse output"))
            };
            let exits = context.call_operand_edge_exits(source.block, index);
            let mut deliver = |mut incoming: Rc<BorrowState>| {
                let target = support.continuation(successor);
                match (
                    support.visibility(successor),
                    support.replay_visibility(source.block, target),
                ) {
                    (Some(lexical), Some(mut replay)) => {
                        replay.intersect_with(lexical);
                        if incoming.needs_visibility_narrowing(&replay) {
                            Rc::make_mut(&mut incoming).kill_invisible(&replay);
                        }
                    }
                    (Some(visible), None) if incoming.needs_visibility_narrowing(visible) => {
                        Rc::make_mut(&mut incoming).kill_invisible(visible);
                    }
                    (None, Some(visible)) if incoming.needs_visibility_narrowing(&visible) => {
                        Rc::make_mut(&mut incoming).kill_invisible(&visible);
                    }
                    _ => {}
                }
                deliver(target, incoming);
            };
            if let Some(batch) = lane.and_then(|lane| lane.typed.as_ref())
                && let HirTerminator::Invoke {
                    success_results,
                    error_result,
                    ..
                } = terminator
            {
                let outcomes: InlineVec<_> = success_results
                    .iter()
                    .chain(std::iter::once(error_result))
                    .filter_map(|&local| source.view.operations.index_of(local))
                    .collect();
                replay_captured_sparse_support(
                    exits,
                    source.view,
                    Cow::Borrowed(batch),
                    &outcomes,
                    source.order,
                    state,
                    deliver,
                    #[cfg(feature = "detailed_timers")]
                    self.timing,
                )?;
            } else {
                let mut incoming = state;
                let changes_outcomes = lane.is_some_and(|lane| {
                    let operations = source.view.operations;
                    !lane.operations.is_empty()
                        || lane.results.iter().any(|(local, _)| operations.index_of(*local).is_some())
                        || matches!(terminator, HirTerminator::Invoke { success_results, error_result, .. }
                            if success_results.iter().chain(std::iter::once(error_result))
                                .any(|&local| operations.index_of(local).is_some()))
                });
                if jump_rebinds || changes_outcomes {
                    self.apply_forward_edge(
                        source,
                        successor,
                        exits,
                        lane,
                        None,
                        Rc::make_mut(&mut incoming),
                    )?;
                } else if incoming.has_call_operand_exits(exits) {
                    Rc::make_mut(&mut incoming).close_call_operand_sites(exits);
                }
                deliver(incoming);
            }
        }
        Ok(())
    }

    fn apply_forward_edge(
        &self,
        source: &ForwardEdgeSource<'_>,
        successor: BlockId,
        exits: &[CallOperandSiteId],
        invoke: Option<&super::transfer::InvokeLaneTransfer>,
        captured: Option<Cow<'_, CapturedCallBatch<MatchedLane>>>,
        state: &mut BorrowState,
    ) -> Result<ValueObservations, BorrowCheckError> {
        let ForwardEdgeSource {
            terminator,
            block,
            view,
            order,
            ..
        } = *source;
        if let Some(lane) = invoke {
            state.close_call_operand_sites(exits);
            if let Some(batch) = captured
                && let HirTerminator::Invoke {
                    success_results,
                    error_result,
                    ..
                } = terminator
            {
                let outcomes = success_results
                    .iter()
                    .chain(std::iter::once(error_result))
                    .filter_map(|&local| view.operations.index_of(local));
                return Ok(apply_captured_call_batch_from(
                    view,
                    batch,
                    outcomes,
                    order,
                    state,
                    #[cfg(feature = "detailed_timers")]
                    self.timing,
                )?);
            }
            let operations = view.operations;
            let fresh = lane.operations.is_empty()
                && !state.layer_is_empty()
                && !state.block_may_repeat(block, operations.block_successors);
            Ok(apply_invoke_edge_transfer(
                view,
                terminator,
                lane,
                order,
                |index| {
                    fresh && operations.local_first_write_order[index] == order
                        && matches!(
                            self.diagnostics.local_origin_kind(operations.local_ids[index]),
                            Some(crate::compiler_frontend::hir::hir_side_table::HirLocalOriginKind::CompilerTemp)
                        )
                },
                state,
            ))
        } else {
            self.apply_jump_argument_transfer(source, successor, exits, state)
        }
    }

    pub(super) fn apply_jump_argument_transfer(
        &self,
        source: &ForwardEdgeSource<'_>,
        successor: BlockId,
        exits: &[CallOperandSiteId],
        successor_input: &mut BorrowState,
    ) -> Result<ValueObservations, BorrowCheckError> {
        let ForwardEdgeSource {
            function,
            terminator,
            view,
            order,
            ..
        } = *source;
        let layout = view.operations;
        let mut observations = ValueObservations::default();
        let HirTerminator::Jump { target, args } = terminator else {
            successor_input.close_call_operand_sites(exits);
            return Ok(observations);
        };

        if *target != successor || args.is_empty() {
            successor_input.close_call_operand_sites(exits);
            return Ok(observations);
        }

        let mut destination_states = args
            .iter()
            .map(|argument| {
                let Some(source_index) = layout.index_of(argument.source) else {
                    return Err(self.diagnostics.internal_error(
                        format!(
                            "Borrow checker could not map jump argument local '{}' into function state layout",
                            self.diagnostics.local_name(argument.source)
                        ),
                    ));
                };

                if successor_input.has_dependency_carriers() {
                    let mut resolved =
                        successor_input.resolve_place_path(source_index, layout.local_mutable, []);
                    if layout.local_has_in_place_mutation_surface[source_index] {
                        successor_input.load_place_content(&mut resolved, layout.local_mutable, false);
                    }
                    let mut access = AccessFootprint::cells(resolved.address, PlaceUse::Read);
                    access.content = resolved.content;
                    observations.tail.observe(successor_input, &access, true, Some(source_index));
                }
                let payload = successor_input.capture_jump_value(
                    source_index,
                    !layout.local_has_in_place_mutation_surface[source_index],
                    false,
                );
                let detached = successor_input.detached_holders(source_index).collect::<Vec<_>>();
                let destination_state = if successor_input
                    .binding_mode(source_index)
                    .is_definitely_uninit()
                {
                    LocalState::uninit(layout.local_count())
                } else {
                    // A jump transports the selected value into an independent slot, not the
                    // source's cell or route. Preserve its provenance and must derivation so a
                    // read through the destination still derives from the loan on every path
                    // that supplied that proof.
                    let mut destination = LocalState::slot_from_value_roots(
                        successor_input.effective_roots(source_index),
                    );
                    destination.derived_from_roots =
                        successor_input.derived_roots_from_source(source_index);
                    destination
                };

                Ok((source_index, destination_state, payload, detached))
            })
            .collect::<Result<Vec<_>, BorrowCheckError>>()?;

        let successor_block = self.block_by_id_or_error(successor, function)?;
        let destination_indices = args
            .iter()
            .map(|argument| {
                if !successor_block
                    .locals
                    .iter()
                    .any(|local| local.id == argument.destination)
                {
                    return Err(self.diagnostics.internal_error(
                        format!(
                            "Borrow checker saw jump edge into block '{}' defining local '{}' that the block does not own",
                            successor,
                            self.diagnostics.local_name(argument.destination)
                        ),
                    ));
                }
                let Some(destination_index) = layout.index_of(argument.destination) else {
                    return Err(self.diagnostics.internal_error(
                        format!(
                            "Borrow checker could not map jump destination local '{}' into function state layout",
                            self.diagnostics.local_name(argument.destination)
                        ),
                    ));
                };

                Ok(destination_index)
            })
            .collect::<Result<Vec<_>, BorrowCheckError>>()?;

        let retires = |local| destination_indices.contains(&local);
        for (source, destination_state, payload, _) in &mut destination_states {
            for &retired in &destination_indices {
                destination_state.derived_from_roots.remove(retired);
            }
            if payload.is_none() && destination_state.value_roots.iter_ones().any(retires) {
                // A root-only source also needs an override when the edge overwrites its root.
                *payload = successor_input.capture_jump_value(
                    *source,
                    !layout.local_has_in_place_mutation_surface[*source],
                    true,
                );
            }
        }
        successor_input.close_call_operand_sites(exits);

        if !successor_input.layer_is_empty()
            || destination_states
                .iter()
                .any(|(_, _, payload, detached)| payload.is_some() || !detached.is_empty())
        {
            for &index in &destination_indices {
                let before = observations.before_retirement(successor_input, index, true);
                let retirement = successor_input.retire_binding_allocation(index, order);
                successor_input.update_local_state(index, LocalState::uninit(layout.local_count()));
                observations.after_retirement(before, successor_input, retirement);
            }
        }

        // No destination is installed until all sources and their detachments have been captured
        // and every old destination has been retired.
        for ((_, destination_state, payload, mut detached), &destination_index) in
            destination_states.into_iter().zip(&destination_indices)
        {
            successor_input.update_local_state(destination_index, destination_state);
            let remap = |id| successor_input.remap_retired_alloc_id(id, order, retires);
            for holder in &mut detached {
                *holder = remap(*holder);
            }
            if let Some(mut value) = payload {
                value.remap_allocations(remap);
                let readonly = value.readonly();
                let explicit_allocation = value.alternatives.is_empty() || !value.values.is_empty();
                let store = TypedStore::receive_result(
                    successor_input.resolve_cells(destination_index),
                    value,
                    destination_index,
                    readonly,
                );
                let store = if explicit_allocation {
                    store.with_explicit_slot_payload()
                } else {
                    store
                };
                observations.publish(successor_input.publish_store(&store, order, None));
            }
            if !detached.is_empty() {
                successor_input.bind_detached_holders(destination_index, detached);
            }
        }
        observations.prune_retired_wrappers(successor_input);
        Ok(observations)
    }
}

fn clone_validation_state(state: &BorrowState) -> BorrowState {
    #[cfg(feature = "benchmark_counters")]
    add_frontend_counter_lazy(FrontendCounter::BorrowValidationRowsCloned, || {
        state.validation_row_count()
    });
    state.clone()
}

struct ForwardWorklist {
    ranks: Rc<FxHashMap<BlockId, usize>>,
    rpo: BinaryHeap<(usize, u32)>,
    pending: FxHashSet<BlockId>,
    #[cfg(test)]
    fifo: Option<VecDeque<BlockId>>,
    #[cfg(test)]
    reverse_siblings: bool,
    #[cfg(test)]
    siblings: Vec<BlockId>,
}

impl ForwardWorklist {
    fn new(entry: BlockId, successors: &FxHashMap<BlockId, Vec<BlockId>>) -> Self {
        Self::with_ranks(entry, Rc::new(reverse_postorder_ranks(entry, successors)))
    }

    fn with_ranks(entry: BlockId, ranks: Rc<FxHashMap<BlockId, usize>>) -> Self {
        let rpo = BinaryHeap::from([(ranks[&entry], entry.0)]);
        Self {
            ranks,
            rpo,
            pending: [entry].into_iter().collect(),
            #[cfg(test)]
            fifo: None,
            #[cfg(test)]
            reverse_siblings: false,
            #[cfg(test)]
            siblings: Vec::new(),
        }
    }

    fn revisitable_until(&self, successors: &FxHashMap<BlockId, Vec<BlockId>>) -> Vec<usize> {
        let mut interval_ends = Vec::new();
        for (source, targets) in successors {
            let start = self.ranks[source];
            for target in targets {
                let end = self.ranks[target];
                if start <= end {
                    if interval_ends.is_empty() {
                        interval_ends.resize(successors.len(), 0);
                    }
                    interval_ends[start] = interval_ends[start].max(end + 1);
                }
            }
        }
        // Once rank r is popped, no higher rank is pending. Outside every back-edge
        // interval [source, target], no later dequeue at or below r can enqueue r
        // or anything above it. Thus every contribution to r is already present.
        let mut end = 0;
        for interval_end in &mut interval_ends {
            end = end.max(*interval_end);
            *interval_end = end;
        }
        interval_ends
    }

    fn push(&mut self, block: BlockId) {
        if !self.pending.insert(block) {
            return;
        }
        #[cfg(test)]
        if let Some(fifo) = &mut self.fifo {
            if self.reverse_siblings {
                self.siblings.push(block);
            } else {
                fifo.push_back(block);
            }
            return;
        }
        self.rpo.push((self.ranks[&block], block.0));
    }

    fn pop(&mut self) -> Option<BlockId> {
        #[cfg(test)]
        if let Some(fifo) = &mut self.fifo {
            let block = fifo.pop_front()?;
            self.pending.remove(&block);
            return Some(block);
        }
        // Clear before transfer so a self-edge can queue this block again.
        let (_, index) = self.rpo.pop()?;
        let block = BlockId(index);
        self.pending.remove(&block);
        Some(block)
    }

    #[cfg(test)]
    fn finish_successors(&mut self) {
        if let Some(fifo) = &mut self.fifo {
            fifo.extend(self.siblings.drain(..).rev());
        }
    }
}

#[cfg(test)]
pub(super) struct ForwardProbe {
    pub entry: BorrowState,
    pub fifo: bool,
    pub reverse_siblings: bool,
    pub reverse_delivery: bool,
    pub deliveries: Vec<(BlockId, usize)>,
    pub dequeues: Vec<BlockId>,
    pub edges: FxHashMap<(BlockId, usize), BorrowState>,
    pub observations: FxHashMap<(BlockId, usize), ValueObservations>,
    pub block_observations: FxHashMap<BlockId, ValueObservations>,
}

/// A larger finishing rank means earlier reverse-postorder priority.
pub(super) fn reverse_postorder_ranks(
    entry: BlockId,
    successors: &FxHashMap<BlockId, Vec<BlockId>>,
) -> FxHashMap<BlockId, usize> {
    let mut ranks = FxHashMap::default();
    ranks.reserve(successors.len());
    ranks.insert(entry, 0);
    // DFS follows successors backwards so independent successors keep their authored order
    // when postorder is reversed.
    let mut stack = vec![(entry, successors[&entry].iter().rev())];
    let mut rank = 0;
    while let Some((block, children)) = stack.last_mut() {
        if let Some(&child) = children.next() {
            if let Entry::Vacant(seen) = ranks.entry(child) {
                seen.insert(0);
                stack.push((child, successors[&child].iter().rev()));
            }
        } else {
            ranks.insert(*block, rank);
            rank += 1;
            stack.pop();
        }
    }
    ranks
}

fn union_ids(left: &mut Vec<LocalId>, right: &[LocalId]) {
    if right.is_empty() {
        return;
    }
    left.extend_from_slice(right);
    left.sort_unstable_by_key(|local| local.0);
    left.dedup_by_key(|local| local.0);
}

fn union_statement_fact(left: &mut StatementBorrowFact, right: &StatementBorrowFact) {
    union_ids(&mut left.shared_roots, &right.shared_roots);
    union_ids(&mut left.mutable_roots, &right.mutable_roots);
    union_ids(&mut left.written_roots, &right.written_roots);
    left.conflicts_checked += right.conflicts_checked;
}

fn union_terminator_fact(left: &mut TerminatorBorrowFact, right: &TerminatorBorrowFact) {
    union_ids(&mut left.shared_roots, &right.shared_roots);
    union_ids(&mut left.mutable_roots, &right.mutable_roots);
    left.conflicts_checked += right.conflicts_checked;
}

fn merge_value_facts(
    published: &mut FxHashMap<HirValueId, ValueBorrowFact>,
    facts: impl IntoIterator<Item = (HirValueId, ValueBorrowFact)>,
) {
    for (value_id, fact) in facts {
        match published.entry(value_id) {
            Entry::Occupied(mut existing) => existing.get_mut().merge(fact),
            Entry::Vacant(vacant) => {
                vacant.insert(fact);
            }
        }
    }
}

/// Replay a matched outcome onto a support before another operation reads its effects.
pub(super) fn replay_captured_sparse_support(
    exits: &[CallOperandSiteId],
    view: EdgeTransferView<'_>,
    batch: Cow<'_, CapturedCallBatch<MatchedLane>>,
    outcomes: &[usize],
    order: OrderKey,
    mut state: Rc<BorrowState>,
    mut deliver: impl FnMut(Rc<BorrowState>),
    #[cfg(feature = "detailed_timers")] timing: Option<super::transfer::BorrowTiming>,
) -> Result<(), BorrowCheckError> {
    if let [stratum] = batch.post.as_slice()
        && stratum
            .components
            .iter()
            .all(|component| component.alternatives.len() == 1)
    {
        if outcomes.is_empty()
            && batch.destinations.is_empty()
            && batch.detachment.is_none()
            && batch.post.posts().all(|post| {
                post.bindings.is_empty()
                    && post.edits.is_empty()
                    && post.results.is_empty()
                    && post.uncertainty.is_none()
                    && post.result_views.is_none()
            })
        {
            if state.has_call_operand_exits(exits) {
                Rc::make_mut(&mut state).close_call_operand_sites(exits);
            }
            deliver(state);
            return Ok(());
        }
        let incoming = Rc::make_mut(&mut state);
        incoming.close_call_operand_sites(exits);
        apply_captured_call_batch_from(
            view,
            batch,
            outcomes.iter().copied(),
            order,
            incoming,
            #[cfg(feature = "detailed_timers")]
            timing,
        )?;
        deliver(state);
        return Ok(());
    }
    let mut replays = batch
        .post
        .iter()
        .flat_map(|stratum| {
            let mut varying = stratum
                .components
                .iter()
                .enumerate()
                .filter(|(_, component)| component.alternatives.len() > 1);
            let selected = varying.next().filter(|_| varying.next().is_none());
            // A single varying component retains its joint alternatives. Otherwise
            // apply the independent product without enumerating combinations.
            selected
                .is_none()
                .then_some((stratum, None))
                .into_iter()
                .chain(selected.into_iter().flat_map(move |(index, component)| {
                    component
                        .alternatives
                        .iter()
                        .map(move |post| (stratum, Some((index, post))))
                }))
        })
        .peekable();
    let mut base = Some(state);
    while let Some((stratum, selected)) = replays.next() {
        let components = stratum
            .components
            .iter()
            .enumerate()
            .map(|(index, component)| match selected {
                Some((chosen, post)) if chosen == index => MatchedComponent {
                    support: component.support,
                    alternatives: InlineVec::One(post.clone()),
                },
                _ => component.clone(),
            })
            .collect();
        let mut branch = if replays.peek().is_none() {
            base.take().expect("last replay owns its state")
        } else {
            Rc::clone(base.as_ref().expect("shared replay input"))
        };
        let incoming = Rc::make_mut(&mut branch);
        incoming.close_call_operand_sites(exits);
        apply_captured_call_batch_from(
            view,
            Cow::Owned(CapturedCallBatch {
                post: vec![MatchedStratum {
                    #[cfg(test)]
                    guard: stratum.guard.clone(),
                    components,
                }],
                destinations: batch.destinations.clone(),
                member_reads: batch.member_reads.clone(),
                checkpoints: batch.checkpoints.clone(),
                detachment: batch.detachment.clone(),
            }),
            outcomes.iter().copied(),
            order,
            incoming,
            #[cfg(feature = "detailed_timers")]
            timing,
        )?;
        deliver(branch);
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn apply_captured_call_batch(
    view: EdgeTransferView<'_>,
    batch: CapturedCallBatch<impl CapturedPosts>,
    outcomes: impl IntoIterator<Item = usize>,
    order: OrderKey,
    state: &mut BorrowState,
) -> Result<ValueObservations, crate::compiler_frontend::compiler_errors::InfrastructureFailure> {
    apply_captured_call_batch_from(
        view,
        Cow::Owned(batch),
        outcomes,
        order,
        state,
        #[cfg(feature = "detailed_timers")]
        None,
    )
}

/// Apply the captures of one selected outcome and no effects from its sibling.
/// Reads use entry coordinates; a receiving destination never supplies a
/// source for another captured operation.
pub(super) fn apply_captured_call_batch_from<P: CapturedPosts>(
    view: EdgeTransferView<'_>,
    batch: Cow<'_, CapturedCallBatch<P>>,
    outcomes: impl IntoIterator<Item = usize>,
    order: OrderKey,
    state: &mut BorrowState,
    #[cfg(feature = "detailed_timers")] timing: Option<super::transfer::BorrowTiming>,
) -> Result<ValueObservations, crate::compiler_frontend::compiler_errors::InfrastructureFailure> {
    if batch
        .post
        .posts()
        .flat_map(|post| &post.results)
        .any(|result| result.slot >= batch.destinations.len())
    {
        return Err(
            crate::compiler_frontend::public_call_summary::allocation_error(
                "typed call result has no receiving destination",
            ),
        );
    }
    #[cfg(feature = "detailed_timers")]
    let _publication_timing = timing.map(|timing| {
        timing.start(
            TimingMetric::FrontendBorrowConvergePublication,
            TimingMetric::FrontendGeneratedBorrowPublication,
        )
    });
    let layout = view.operations;
    let mut observations = ValueObservations::default();
    let (mut post, mut destinations, mut detachment) = match batch {
        Cow::Owned(batch) => {
            for checkpoint in batch.checkpoints {
                observations.split(ObservationBoundary::Checkpoint(checkpoint));
            }
            observations.tail.read(batch.member_reads);
            (
                Cow::Owned(batch.post),
                Cow::Owned(batch.destinations),
                batch.detachment.map(Cow::Owned),
            )
        }
        Cow::Borrowed(batch) => {
            for checkpoint in &batch.checkpoints {
                observations.split(ObservationBoundary::Checkpoint(checkpoint.clone()));
            }
            observations.tail.read(batch.member_reads.clone());
            (
                Cow::Borrowed(&batch.post),
                Cow::Borrowed(&batch.destinations),
                batch.detachment.as_ref().map(Cow::Borrowed),
            )
        }
    };
    let mut retired = SmallSet::Empty;
    // Include immediate definitions as well as the predecessor's invoke outcomes.
    let slots = 0..destinations.len();
    let retirement_order = outcomes.into_iter().map(Ok).chain(slots.map(Err));
    for next in retirement_order {
        let index = match next {
            Ok(index) => index,
            Err(slot) => match destinations[slot] {
                CapturedDestination::Define(index) => index,
                CapturedDestination::Update { .. } => continue,
            },
        };
        if retired.as_slice().binary_search(&index).is_ok() {
            continue;
        }
        retired.insert(index);
        let wrapper = WrapperId::current(index);
        let retained = post.posts().any(|post| post.names_wrapper(wrapper))
            || destinations.iter().any(|destination| {
                matches!(destination, CapturedDestination::Update { address, .. }
                    if address.cells().contains(&CellId::Slot(wrapper)))
            });
        if !retained
            && layout.local_first_write_order[index] == order
            && state.can_publish_first_definition(index)
        {
            continue;
        }
        let before = observations.before_retirement(state, index, true);
        if retained {
            state.retain_captured_wrapper(index);
        }
        let retirement = state.retire_binding_allocation(index, order);
        state.update_local_state(index, LocalState::uninit(layout.local_count()));
        observations.after_retirement(before, state, retirement);
        post.to_mut().remap(state, retirement);
        remap_receivers(&mut destinations, &mut detachment, state, retirement);
    }

    let (results, receipt) = P::apply_capture(post, state, layout.local_mutable, order)?;
    observations.publish(receipt);
    let mut receiving = results.into_iter();
    let mut detached_result = None;
    while let Some(mut result) = receiving.next() {
        let replaced_slot = match &destinations[result.slot] {
            CapturedDestination::Define(_) => None,
            CapturedDestination::Update { address, .. } => address.definite(),
        };
        if let Some(CellId::Slot(wrapper)) = replaced_slot
            && !wrapper.is_call_owned()
            && layout.local_has_in_place_mutation_surface[wrapper.local]
        {
            // Replacing an owned value retires its allocation, not the slot.
            let before = observations.before_retirement(state, wrapper.local, false);
            let retirement = state.retire_slot_value(wrapper.local, order);
            observations.after_retirement(before, state, retirement);
            result.remap(state, retirement);
            for pending in receiving.as_mut_slice() {
                pending.remap(state, retirement);
            }
            remap_receivers(&mut destinations, &mut detachment, state, retirement);
        }
        let (actor, address) = match &destinations[result.slot] {
            CapturedDestination::Define(index) => {
                state.update_local_state(*index, LocalState::slot(layout.local_count()));
                (*index, Cow::Owned(state.resolve_cells(*index)))
            }
            CapturedDestination::Update { actor, address } => (*actor, Cow::Borrowed(address)),
        };
        use super::transfer::typed_call::CapturedDerivation;
        let derivation = match result.derivation {
            Some(CapturedDerivation::Roots(roots)) => roots,
            source => {
                let mut roots = RootSet::empty(layout.local_count());
                if let Some(CapturedDerivation::Wrapper(wrapper)) = source
                    && wrapper.local < layout.local_count()
                    && retired.as_slice().binary_search(&wrapper.local).is_err()
                {
                    roots.insert(wrapper.local);
                }
                roots
            }
        };
        let slot = match address.definite() {
            Some(CellId::Slot(wrapper)) if !wrapper.is_call_owned() => wrapper.local,
            _ => actor,
        };
        let readonly = result.value.readonly();
        if detachment
            .as_ref()
            .is_some_and(|removal| removal.result == Some(result.slot))
        {
            detached_result = match address.definite() {
                Some(CellId::Slot(wrapper)) if wrapper.age == super::state::WrapperAge::Current => {
                    Some(wrapper.local)
                }
                _ => None,
            };
        }
        let store = TypedStore::receive_result(address.into_owned(), result.value, actor, readonly)
            .with_explicit_slot_payload()
            .with_slot_roots(
                result
                    .roots
                    .unwrap_or_else(|| RootSet::empty(layout.local_count())),
            );
        observations.publish(state.publish_store(&store, order, None));
        state.mark_slot_derivation(slot, derivation);
    }
    if let Some(detachment) = detachment {
        // Removal observes the newly installed receiver before detaching it.
        observations.publish(state.remove_alloc_element(
            &detachment.holders,
            detachment.map,
            detached_result,
        ));
    }
    observations.prune_retired_wrappers(state);
    Ok(observations)
}

fn remap_receivers(
    destinations: &mut Cow<'_, InlineVec<CapturedDestination>>,
    detachment: &mut Option<Cow<'_, CapturedDetachment>>,
    state: &BorrowState,
    retirement: AllocationRetirement,
) {
    if destinations
        .iter()
        .any(|destination| matches!(destination, CapturedDestination::Update { .. }))
    {
        for destination in destinations.to_mut().iter_mut() {
            if let CapturedDestination::Update { address, .. } = destination {
                address.remap_allocations(state, retirement);
            }
        }
    }
    if let Some(detachment) = detachment {
        for holder in &mut detachment.to_mut().holders {
            retirement.remap_id(state, holder);
        }
    }
}

/// Retire both previous outcomes before installing the selected lane's captures.
fn apply_invoke_edge_transfer(
    view: EdgeTransferView<'_>,
    terminator: &HirTerminator,
    lane: &super::transfer::InvokeLaneTransfer,
    order: OrderKey,
    virgin_outcome: impl Fn(usize) -> bool,
    edge_state: &mut BorrowState,
) -> ValueObservations {
    let HirTerminator::Invoke {
        success_results,
        error_result,
        ..
    } = terminator
    else {
        return ValueObservations::default();
    };
    let layout = view.operations;
    let mut observations = ValueObservations::default();
    for checkpoint in &lane.checkpoints {
        observations.split(ObservationBoundary::Checkpoint(checkpoint.clone()));
    }
    observations.tail.read(lane.member_reads.iter().cloned());
    let apply_layer_effects = !lane.operations.is_empty();
    let outcomes = || success_results.iter().chain(std::iter::once(error_result));
    for local in outcomes() {
        if let Some(index) = layout.index_of(*local) {
            // An acyclic first write to compiler-owned result storage has no old capture.
            if virgin_outcome(index) && edge_state.can_publish_first_definition(index) {
                edge_state.update_local_state(index, LocalState::uninit(layout.local_count()));
                continue;
            }
            let before = observations.before_retirement(edge_state, index, true);
            let retirement = if apply_layer_effects {
                if lane.operations.iter().any(
                    |op| matches!(op, InvokeLayerOp::Store(store) if store.captures_slot(index)),
                ) {
                    edge_state.retain_captured_wrapper(index);
                }
                // Captures can create the first sparse facts on this edge. Still snapshot any
                // existing root-only observers before changing the result binding.
                let retirement = edge_state.retire_binding_allocation(index, order);
                edge_state.update_local_state(index, LocalState::uninit(layout.local_count()));
                retirement
            } else {
                edge_state.rebind_local(index, LocalState::uninit(layout.local_count()), order)
            };
            observations.after_retirement(before, edge_state, retirement);
        }
    }
    for (local, result) in &lane.results {
        if let Some(index) = layout.index_of(*local) {
            let mut result = result.clone();
            for retired in outcomes() {
                if let Some(retired) = layout.index_of(*retired) {
                    result.derived_from_roots.remove(retired);
                }
            }
            edge_state.update_local_state(index, result);
        }
    }
    let retires = |index| {
        let local = layout.local_ids[index];
        local == *error_result || success_results.contains(&local)
    };
    for op in &lane.operations {
        observations.publish(op.apply_with_indices(
            &|local| layout.index_of(local),
            edge_state,
            Some((order, &retires)),
        ));
    }
    observations.prune_retired_wrappers(edge_state);
    observations
}

impl InvokeLayerOp {
    pub(super) fn captures_current(
        &self,
        local: usize,
        names: &impl Fn(super::state::AllocId) -> bool,
    ) -> bool {
        match self {
            Self::Store(store) => store.captures_current(local, names),
            Self::Contribute { holder, value, .. } => names(*holder) || names(value.id),
            Self::Bind { value, .. } => value.names_allocation(names),
        }
    }

    pub(super) fn apply_owned(
        self,
        view: super::transfer::OperationView<'_>,
        state: &mut BorrowState,
    ) -> StoreReceipt {
        let index_of = |local| view.index_of(local);
        match self {
            Self::Bind { local, value } => {
                Self::publish_bound_value(&index_of, state, local, value)
            }
            other => other.apply_with_indices(&index_of, state, None),
        }
    }

    fn publish_bound_value(
        index_of: &impl Fn(LocalId) -> Option<usize>,
        state: &mut BorrowState,
        local: LocalId,
        value: CapturedValue,
    ) -> StoreReceipt {
        let Some(index) = index_of(local) else {
            return StoreReceipt::default();
        };
        // The receiving place is resolved after retirement. Only the value uses entry IDs.
        let readonly = value.readonly();
        let store = TypedStore::receive_result(state.resolve_cells(index), value, index, readonly);
        state.publish_store(&store, UNKNOWN_ORDER_KEY, None)
    }

    fn apply_with_indices(
        &self,
        index_of: &impl Fn(LocalId) -> Option<usize>,
        state: &mut BorrowState,
        rebase: Option<(OrderKey, &dyn Fn(usize) -> bool)>,
    ) -> StoreReceipt {
        let remap_id = |state: &BorrowState, id| match rebase {
            Some((order, retires)) => state.remap_retired_alloc_id(id, order, retires),
            None => id,
        };
        match self {
            Self::Store(store) => {
                let (order, retires) = rebase
                    .map_or((UNKNOWN_ORDER_KEY, None), |(order, retires)| {
                        (order, Some(retires))
                    });
                state.publish_store(store, order, retires)
            }
            Self::Contribute { holder, key, value } => {
                let holder = remap_id(state, *holder);
                let mut value = *value;
                value.id = remap_id(state, value.id);
                let store = TypedStore::write_projected(
                    [holder],
                    *key,
                    super::state::Coverage::Partial,
                    CapturedValue::new(vec![value], Vec::new()),
                    false,
                );
                state.publish_store(&store, UNKNOWN_ORDER_KEY, None)
            }
            Self::Bind { local, value } => {
                let mut value = value.clone();
                if rebase.is_some() {
                    value.remap_allocations(|id| remap_id(state, id));
                }
                Self::publish_bound_value(index_of, state, *local, value)
            }
        }
    }

    /// Carry owned captures across one result rebind before publishing any of their effects.
    pub(super) fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        match self {
            Self::Store(store) => store.remap(state, retirement),
            Self::Contribute { holder, value, .. } => {
                retirement.remap_id(state, holder);
                retirement.remap_value(state, value);
            }
            Self::Bind { value, .. } => value.remap(state, retirement),
        }
    }
}

#[cfg(test)]
#[path = "tests/borrow_checker_role_tests.rs"]
mod role_tests;
