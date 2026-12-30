//! Borrow-checker fixed-point engine.
//!
//! WHAT: runs the per-function forward dataflow analysis, state joins, and fact persistence.
//! WHY: separating the algorithm from the module seam keeps `mod.rs` a structural map and makes
//!      the engine independently readable.

use super::BorrowCheckError;
use super::diagnostics::BorrowDiagnostics;
use super::return_alias::index::SparseFunction;
use super::return_alias::support::ProjectedSupport;
#[cfg(test)]
use super::state::allocation_layer::bindings::BindingTarget;
#[cfg(test)]
use super::state::allocation_layer::identity::WrapperId;
use super::state::allocation_layer::identity::{AllocId, CellId, FieldKey};
use super::state::layout::{FunctionLayout, OrderKey};
use super::state::store::TypedStore;
use super::state::{BorrowState, LocalState};
use super::transfer::access::call_match::permission_may_edit_map_key;
use super::transfer::access::call_sparse::replay_sparse_call;
use super::transfer::access::overlap::{AccessFootprint, PlaceUse};
use super::transfer::call_publication::{
    CapturedCallBatch, CapturedLane, apply_captured_call_batch_from,
};
use super::transfer::facts::{Carrier, CarrierValue, Demand, ValueFactBuffer};
use super::transfer::observations::{
    ObservationBoundary, ObservationCheckpoint, ReadDemand, ValueObservations, join_witness,
};
use super::transfer::{
    BlockTransferStats, BorrowTransferContext, InlineVec, InvokeTransfer, OperationView,
    PermissionEntries, ReplayCondition, ReplayReach, ReplayState, ReplayStates, SparseExecution,
    SparsePermissions, transfer_block,
};
use super::types::{
    BorrowAnalysis, BorrowCheckReport, BorrowCheckStats, BorrowDropSite, BorrowDropSiteKind,
    FunctionBorrowSummary, LocalMode, OptionalTransferStatus, StatementBorrowFact,
    TerminatorBorrowFact, ValueBorrowFact,
};
use crate::borrow_log;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity, CanonicalTypeProjectionContext,
    project_type_id_to_canonical_identity,
};
use crate::compiler_frontend::compiler_messages::{DiagnosticPlace, InvalidMutableAccessReason};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionOrigin};
use crate::compiler_frontend::hir::hir_datatypes::{
    HirTypeClass, classify_hir_type, reachable_types,
};
use crate::compiler_frontend::hir::hir_side_table::CallOperandSchedule;
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirValueId, LocalId, RegionId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::statements::CallOperandSiteId;
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::hir::utils::try_for_each_terminator_target;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::add_frontend_counter_lazy;
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::public_call_summary::typed::guard::{GuardFacts, Role};
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, EntryStore, PermissionTarget, PortId, ReachKind, TypedCallAllocationFacts,
};
use crate::compiler_frontend::public_call_summary::{
    PublicCallMutationEffect, PublicCallParameterAccess, PublicCallSummary,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
#[cfg(feature = "detailed_timers")]
use crate::timing::TimingMetric;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
#[cfg(test)]
use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, BinaryHeap, VecDeque};
use std::rc::Rc;

#[cfg(test)]
#[path = "transfer/tests/invoke_edge_tests.rs"]
mod invoke_edge_tests;

pub(super) struct ForwardEdgeSource<'a> {
    pub(super) function: FunctionId,
    pub(super) block: BlockId,
    pub(super) terminator: &'a HirTerminator,
    pub(super) view: OperationView<'a>,
    pub(super) order: OrderKey,
}

pub(super) struct SparseEvaluation {
    pub exits: FxHashMap<BlockId, ReplayStates<()>>,
    pub retained: BTreeSet<usize>,
    pub permissions: SparsePermissions,
}

#[derive(Default)]
struct EntrySeed<'a> {
    aliases: &'a [(usize, usize, Role)],
    identity: Option<(&'a SparseFunction, &'a GuardFacts)>,
    publish_snapshots: bool,
}

impl EntrySeed<'_> {
    const BASELINE: Self = Self {
        aliases: &[],
        identity: None,
        publish_snapshots: true,
    };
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
    ) -> Option<(
        BlockId,
        &'s ObservationCheckpoint,
        &'s Carrier,
        Option<SourceSpan>,
    )> {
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
        let mut entry_demand = FxHashMap::<BlockId, ReadDemand>::default();
        let mut conflict: Option<(
            BlockId,
            &ObservationCheckpoint,
            &Carrier,
            Option<SourceSpan>,
        )> = None;
        while let Some(block) = worklist.pop_front() {
            pending.remove(&block);
            let mut check = |checkpoint: &'s ObservationCheckpoint, demand: &ReadDemand| {
                let offender = checkpoint
                    .candidates
                    .iter()
                    .filter(|carrier| {
                        demand.contains(carrier) || checkpoint.pending.contains(carrier)
                    })
                    .min();
                if let Some(offender) = offender {
                    let witness = join_witness(
                        demand.witness(offender),
                        checkpoint.pending.witness(offender),
                    );
                    let rank = (checkpoint.order, checkpoint.span, block.0, offender);
                    match &mut conflict {
                        Some((prior_block, prior, prior_offender, prior_witness))
                            if rank
                                == (prior.order, prior.span, prior_block.0, *prior_offender) =>
                        {
                            *prior_witness = join_witness(*prior_witness, witness);
                        }
                        Some((prior_block, prior, prior_offender, _))
                            if rank > (prior.order, prior.span, prior_block.0, *prior_offender) => {
                        }
                        _ => conflict = Some((block, checkpoint, offender, witness)),
                    }
                }
            };
            let mut demand = ReadDemand::default();
            for (edge, successor) in successors(block) {
                let next = entry_demand.get(&successor);
                if let Some(summary) = self.edges.get(&(block, edge)) {
                    let mut edge_demand = next.cloned().unwrap_or_default();
                    summary.backward(&mut edge_demand, &mut check);
                    demand.merge(&edge_demand);
                } else if let Some(next) = next {
                    demand.merge(next);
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
    #[cfg(test)]
    entry_alias_routes: Option<RefCell<Vec<(LocalId, BindingTarget)>>>,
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
            #[cfg(test)]
            entry_alias_routes: None,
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
            callback_call_summaries: &self.module.callback_call_summaries,
            module_private_call_summaries: &self.module.module_private_call_summaries,
            generated_call_summaries: &self.module.generated_call_summaries,
            local_types: &self.local_types,
            structs: &self.module.structs,
            choices: &self.module.choices,
            expressions: &self.module.expressions,
            call_operands: schedule,
            guard_selections: &self.module.side_table,
            retention_ports: None,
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
        self.check_closure_retention()?;
        self.check_closure_effects()?;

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

    /// Reject closures that store a value between their captures and their inputs, or keep an
    /// input that they only read.
    ///
    /// WHY: a receiver sees neither the captures nor the body, and the forming call sees none of
    ///      the values the receiver passes. Only the body knows that such a store joins them.
    fn check_closure_retention(&self) -> Result<(), BorrowCheckError> {
        for function in &self.module.functions {
            let Some(HirFunctionOrigin::Closure { captures }) =
                self.module.function_origins.get(&function.id)
            else {
                continue;
            };
            let captures = *captures as usize;
            let Some(summary) = self.public_call_summaries.get(&function.id) else {
                return Err(self
                    .diagnostics
                    .internal_error("closure body has no call summary"));
            };
            let Some(facts) = summary.return_alias.facts() else {
                return Err(self
                    .diagnostics
                    .internal_error("closure body summary is still pending after validation"));
            };
            let allocations = function
                .params
                .iter()
                .map(|parameter| self.reachable_allocations(self.local_types[parameter]))
                .collect::<Result<Vec<_>, _>>()?;
            for (source, parameter) in function.params.iter().enumerate() {
                // Only a type that both can contain can end up shared between them. A callback
                // lends its results, which its own type doesn't list as parts.
                let is_callback =
                    classify_hir_type(self.local_types[parameter], self.type_environment)?
                        == HirTypeClass::Function;
                let is_shared_input = source >= captures
                    && summary.parameters[source].access == PublicCallParameterAccess::Shared;
                let is_stored_across =
                    summary
                        .parameters
                        .iter()
                        .enumerate()
                        .any(|(target, effect)| {
                            let crosses = (target < captures) != (source < captures);
                            target != source
                                && (crosses || is_shared_input)
                                && effect.mutation == PublicCallMutationEffect::Writes
                                && allocations[target]
                                    .iter()
                                    .any(|ty| is_callback || allocations[source].contains(ty))
                                && facts.may_store_in(source, target)
                        });
                if is_stored_across {
                    return Err(self.diagnostics.invalid_mutable_access(
                        self.diagnostics.local_place(*parameter),
                        InvalidMutableAccessReason::RetainedByClosure,
                        None,
                        None,
                        self.diagnostics.function_source_span(function.id),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Reject closures that edit a capture in a way that their published effect leaves out.
    ///
    /// WHY: HIR derives the effect from how a body names its captures, so an edit through a value
    ///      that shares part of one is missing there. The settled body summary knows every write.
    fn check_closure_effects(&self) -> Result<(), BorrowCheckError> {
        let mut effects: Vec<_> = self.module.closure_effects.iter().collect();
        if effects.is_empty() {
            return Ok(());
        }
        effects.sort_unstable_by_key(|(contract, _)| **contract);
        let functions: FxHashMap<_, _> = self
            .module
            .functions
            .iter()
            .map(|function| (function.id, function))
            .collect();
        for (contract, effect) in effects {
            let published = self.module.callback_call_summaries.get(contract);
            let body = self.public_call_summaries.get(&effect.body);
            let (Some(published), Some(body), Some(function)) = (
                published.and_then(|summary| summary.return_alias.facts()),
                body.and_then(|summary| summary.return_alias.facts()),
                functions.get(&effect.body),
            ) else {
                return Err(self
                    .diagnostics
                    .internal_error("closure effect has no settled summary or no body"));
            };
            for (index, capture) in effect.captures.clone().enumerate() {
                // Nothing can share a part of a plain value, so its name shows every write.
                let ty = self.local_types[&function.params[capture]];
                if !classify_hir_type(ty, self.type_environment)?.has_in_place_mutation_surface() {
                    continue;
                }
                let mut written = Vec::new();
                for requirement in &published.permissions {
                    if let PermissionTarget::Reach(bound) = &requirement.target
                        && bound
                            .roots
                            .iter()
                            .any(|root| root.parameter(&published.ports) == index)
                    {
                        written.extend(&bound.types);
                    }
                }
                let is_published = self.publishes_every_write(function, body, capture, &written);
                if !is_published {
                    return Err(self.diagnostics.invalid_mutable_access(
                        self.diagnostics.local_place(function.params[capture]),
                        InvalidMutableAccessReason::EditedIndirectlyByClosure,
                        None,
                        None,
                        self.diagnostics.function_source_span(function.id),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Whether `written`, the types of the cells that a closure's effect writes, covers everything
    /// that its body writes through one capture.
    fn publishes_every_write(
        &self,
        function: &HirFunction,
        body: &TypedCallAllocationFacts,
        capture: usize,
        written: &[&CanonicalTypeIdentity],
    ) -> bool {
        let starts_here = |port: PortId| port.parameter(&body.ports) == capture;
        let character = CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Char);
        let byte =
            CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(FixedScalar::Byte));
        let byte_type = builtin_type_ids::fixed_scalar(FixedScalar::Byte);
        // Shrinking text or encoding bytes need not store a reference. In that case
        // the body's permission is the only evidence of an edit through a capture.
        let mut is_published = body.permissions.iter().all(|requirement| {
            match &requirement.target {
                PermissionTarget::Referent(port) if starts_here(*port) => {
                    match self.port_type(function, &body.ports, *port)
                        .and_then(|ty| self.type_environment.collection_element_type(ty))
                    {
                        Some(builtin_type_ids::CHAR) => written.contains(&&character),
                        Some(element) if element == byte_type => written.contains(&&byte),
                        _ => true,
                    }
                }
                target @ PermissionTarget::Reach(bound)
                    if bound.roots.iter().copied().any(starts_here) =>
                {
                    let edits_bytes = match bound.region {
                        ReachKind::Cell => false,
                        ReachKind::Referent => bound.types.iter().any(|ty| {
                            matches!(ty, CanonicalTypeIdentity::Collection { element, .. } if **element == byte)
                        }),
                        ReachKind::EntryStructure => bound.types.contains(&byte),
                    };
                    (!edits_bytes || written.contains(&&byte))
                        && (!permission_may_edit_map_key(target) || written.contains(&&character))
                }
                _ => true,
            }
        });
        body.visit_entry_stores(&mut |store| {
            is_published &= match store {
                EntryStore::Cell(port, field) => {
                    !starts_here(port)
                        || self
                            .port_type(function, &body.ports, port)
                            .and_then(|ty| match field {
                                Some(field) => field.type_child(ty, self.type_environment),
                                None => Some(ty),
                            })
                            .and_then(|ty| self.project_type(ty))
                            .is_some_and(|ty| written.contains(&&ty))
                }
                EntryStore::Reach(bound) => {
                    !bound.roots.iter().copied().any(starts_here)
                        || bound.types.iter().all(|ty| written.contains(&ty))
                }
            };
        });
        is_published
    }

    /// The type of the cell or value that an entry port names.
    fn port_type(
        &self,
        function: &HirFunction,
        ports: &[EntryPort],
        port: PortId,
    ) -> Option<TypeId> {
        let input = |parameter: usize| self.local_types[&function.params[parameter]];
        match &ports[port.0 as usize] {
            EntryPort::Wrapper(parameter)
            | EntryPort::Immediate(parameter)
            | EntryPort::Terminal(parameter) => Some(input(*parameter)),
            EntryPort::Value { parameter, path } => {
                path.iter().try_fold(input(*parameter), |ty, field| {
                    field.type_child(ty, self.type_environment)
                })
            }
            EntryPort::Edge(holder, field) => field.type_child(
                self.port_type(function, ports, *holder)?,
                self.type_environment,
            ),
        }
    }

    /// Every type inside `ty` whose values can be shared and edited in place.
    fn reachable_allocations(&self, ty: TypeId) -> Result<Vec<TypeId>, BorrowCheckError> {
        let mut allocations = reachable_types(ty, self.type_environment);
        let mut failure = None;
        allocations.retain(|&ty| match classify_hir_type(ty, self.type_environment) {
            Ok(class) => class.has_in_place_mutation_surface(),
            Err(error) => {
                failure = Some(error);
                false
            }
        });
        match failure {
            Some(error) => Err(error.into()),
            None => Ok(allocations),
        }
    }

    fn validate_function<'index>(
        &self,
        function: &HirFunction,
        index: impl FnOnce() -> Option<&'index SparseFunction>,
        report: &mut BorrowCheckReport,
    ) -> Result<FunctionBorrowSummary, BorrowCheckError> {
        let reachable_blocks = self.collect_reachable_blocks(function)?;
        let index = index();
        if index.is_none() && !function.params.is_empty() {
            return Err(self.diagnostics.internal_error(format!(
                "borrow validation has no fresh entry plan for '{}'",
                self.diagnostics.function_name(function.id)
            )));
        }
        let mut layout =
            self.build_function_layout_with_index(function, &reachable_blocks, index)?;
        let alternatives = index.filter(|index| index.has_validation_entries());

        // Stage facts only when separate presentations need to be merged.
        let mut staged = alternatives.map(|index| {
            layout.append_entry_anchors(
                index
                    .validation_parameters()
                    .iter()
                    .map(|&parameter| function.params[parameter]),
            );
            BorrowCheckReport::default()
        });
        let mut summary = self
            .analyze_presentation(
                function,
                &reachable_blocks,
                &layout,
                EntrySeed::BASELINE,
                staged.as_mut().unwrap_or(&mut *report),
            )?
            .expect("the canonical entry has no cross-formal authority restriction");
        if let Some((index, mut base)) = alternatives.zip(staged) {
            index.visit_validation_entries(function, |entry| {
                let mut alternative = BorrowCheckReport::default();
                let Some(work) = self.analyze_presentation(
                    function,
                    &reachable_blocks,
                    &layout,
                    EntrySeed {
                        aliases: entry.aliases,
                        identity: Some((index, entry.identity)),
                        publish_snapshots: false,
                    },
                    &mut alternative,
                )?
                else {
                    return Ok(());
                };
                if !entry.aliases.is_empty() {
                    add_frontend_counter(FrontendCounter::BorrowEntryRoleAlternativeRuns, 1);
                    add_frontend_counter(
                        FrontendCounter::BorrowEntryRoleAlternativeBlockVisits,
                        work.worklist_iterations,
                    );
                }
                if entry.equal_alternative {
                    add_frontend_counter(FrontendCounter::BorrowEntryIdentityAlternativeRuns, 1);
                    add_frontend_counter(
                        FrontendCounter::BorrowEntryIdentityAlternativeBlockVisits,
                        work.worklist_iterations,
                    );
                }
                summary.worklist_iterations += work.worklist_iterations;
                Self::merge_presentation_stats(&mut base.stats, &alternative.stats);
                Self::merge_entry_facts(&mut base.analysis, alternative.analysis);
                Ok(())
            })?;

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
        Ok(self
            .analyze_presentation(
                function,
                &reachable_blocks,
                &layout,
                EntrySeed::BASELINE,
                report,
            )?
            .expect("the canonical entry has no cross-formal authority restriction"))
    }

    fn analyze_presentation(
        &self,
        function: &HirFunction,
        reachable_blocks: &[BlockId],
        layout: &FunctionLayout,
        seed: EntrySeed<'_>,
        report: &mut BorrowCheckReport,
    ) -> Result<Option<FunctionBorrowSummary>, BorrowCheckError> {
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
        for &(anchor, parameter, role) in seed.aliases {
            let local = layout
                .index_of(function.params[parameter])
                .expect("validated parameter");
            initial_state.initialize_entry_alias(
                local,
                layout.authored_locals().len() + anchor,
                role,
                layout.local_mutable[local],
            );
            #[cfg(test)]
            if let Some(routes) = &self.entry_alias_routes {
                let binding = initial_state.boundary_binding(WrapperId::current(local));
                routes.borrow_mut().extend(
                    binding
                        .alternatives
                        .iter()
                        .map(|alternative| (function.params[parameter], alternative.target)),
                );
            }
        }
        if let Some((index, facts)) = seed.identity {
            let view = OperationView::from_layout(layout);
            if index.seed_entry_allocations(self, function, view, &mut initial_state, facts)?
                && !index.entry_permissions_admit(self, function, view, &initial_state)?
            {
                // A verified guarded boundary obligation rules out this
                // synthetic entry before the actual caller enters the body.
                return Ok(None);
            }
        }
        #[cfg(not(any(test, feature = "show_borrow_checker")))]
        let _ = seed.publish_snapshots;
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
                if seed.publish_snapshots {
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
                seed.publish_snapshots,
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
            if consume_states && seed.publish_snapshots {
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
                    || !crate::compiler_frontend::analysis::borrow_checker::transfer::access::layer::option_edge_is_possible(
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
                        .and_then(|lane| lane.captured.take())
                        .map(Cow::Owned)
                } else {
                    lane.as_deref()
                        .and_then(|lane| lane.captured.as_ref())
                        .map(Cow::Borrowed)
                };
                let mut edge_observations = self.apply_forward_edge(
                    &ForwardEdgeSource {
                        function: function.id,
                        block: block.id,
                        terminator: &block.terminator,
                        view: OperationView::from_layout(layout),
                        order: layout.terminator_order_or_unknown(block_id),
                    },
                    successor,
                    transfer_context.call_operand_edge_exits(block_id, edge_index),
                    invoked,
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
        if let Some((_, at, carrier, witness)) = observations.solve(layout) {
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
            if let Carrier::Cell(
                CellId::Projected(_, FieldKey::MapKey),
                CarrierValue::Allocation(_),
                _,
            ) = carrier
            {
                return Err(diagnostics.invalid_mutable_access(
                    at.actor.map_or(DiagnosticPlace::Unknown, name),
                    InvalidMutableAccessReason::RetainedMapKey,
                    None,
                    witness,
                    at.span,
                ));
            }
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
        if seed.publish_snapshots {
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

        Ok(Some(summary))
    }

    fn merge_entry_facts(base: &mut BorrowAnalysis, alt: BorrowAnalysis) {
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

        // Only parameter mutation changes below. The return facts that decide lane reachability
        // are already final, so one traversal per function serves every iteration.
        let module = self.module;
        let mut summary_blocks = Vec::with_capacity(module.functions.len());
        for function in &module.functions {
            if !function.params.is_empty() {
                summary_blocks.push((function, self.collect_summary_reachable_blocks(function)?));
            }
        }

        for _ in 0..max_iterations {
            let mut changed = false;
            for (function, reachable_blocks) in &summary_blocks {
                changed |=
                    self.finalize_public_call_summary_effects(function, reachable_blocks, report)?;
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
        entry: BorrowState,
        support: &ProjectedSupport<'_>,
        execution: SparseExecution<'_>,
        replay: Option<super::transfer::SparseReplayOverrides<'_>>,
    ) -> Result<SparseEvaluation, BorrowCheckError> {
        if let Some(entry_projection) = execution.entry {
            self.evaluate_sparse_replay::<ReplayReach>(
                context,
                function,
                entry,
                support,
                entry_projection,
                execution.permissions,
                replay,
                execution.ordered,
            )
        } else {
            self.evaluate_sparse_replay::<()>(
                context,
                function,
                entry,
                support,
                (),
                execution.permissions,
                replay,
                execution.ordered,
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_sparse_replay<R: ReplayCondition>(
        &self,
        context: &BorrowTransferContext<'_>,
        function: &HirFunction,
        mut entry: BorrowState,
        support: &ProjectedSupport<'_>,
        entry_projection: R::Entry<'_>,
        permission_entries: Option<&PermissionEntries>,
        replay: Option<super::transfer::SparseReplayOverrides<'_>>,
        ordered: Option<&super::transfer::OrderedCapture<'_>>,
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
        let mut inputs = FxHashMap::<_, ReplayStates<R>>::default();
        inputs.entry(entry_block).or_default().insert(
            Rc::new(entry).into(),
            !acyclic,
            entry_projection,
        );
        let mut result = SparseEvaluation {
            exits: FxHashMap::default(),
            retained: BTreeSet::new(),
            permissions: SparsePermissions::new(),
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
                let mut view = support.block_view(block_id);
                view.replay = replay;
                let source = ForwardEdgeSource {
                    function: function.id,
                    block: block.id,
                    terminator: &block.terminator,
                    view: view.operations,
                    order: view.terminator_order,
                };
                let transfer_terminator = view.transfer_terminator
                    || view.scheduled_terminator
                    || view.structural_terminator;
                for (state, mut invoke) in transfer_sparse_block(
                    context,
                    view,
                    block,
                    state,
                    &mut result.retained,
                    entry_projection,
                    permission_entries,
                    &mut result.permissions,
                    ordered,
                )? {
                    if matches!(
                        block.terminator,
                        HirTerminator::Return(_) | HirTerminator::ReturnError(_)
                    ) {
                        result.exits.entry(block_id).or_default().insert(
                            state.state.into(),
                            false,
                            (),
                        );
                        continue;
                    }
                    #[cfg(test)]
                    result.exits.entry(block_id).or_default().insert(
                        Rc::clone(&state.state).into(),
                        false,
                        (),
                    );
                    self.transfer_sparse_successors(
                        context,
                        &source,
                        transfer_terminator.then_some(&mut invoke),
                        state,
                        support,
                        entry_projection,
                        |successor, incoming| {
                            if inputs.entry(successor).or_default().insert(
                                incoming,
                                !acyclic,
                                entry_projection,
                            ) {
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
        support: &ProjectedSupport<'_>,
    ) -> Result<FxHashMap<BlockId, Rc<BorrowState>>, BorrowCheckError> {
        Ok(self
            .evaluate_sparse_support(
                &self.transfer_context(function.id),
                function,
                entry,
                support,
                SparseExecution::default(),
                None,
            )?
            .exits
            .into_iter()
            .map(|(block, states)| {
                let mut states = states.into_iter().map(|branch| branch.state);
                let mut joined = states.next().expect("exits are nonempty");
                for incoming in states {
                    Rc::make_mut(&mut joined).join_in_place(&incoming);
                }
                (block, joined)
            })
            .collect())
    }

    #[allow(clippy::too_many_arguments)]
    fn transfer_sparse_successors<R: ReplayCondition>(
        &self,
        context: &BorrowTransferContext<'_>,
        source: &ForwardEdgeSource<'_>,
        terminator_effects: Option<&mut InvokeTransfer>,
        state: ReplayState<R>,
        support: &ProjectedSupport<'_>,
        entry: R::Entry<'_>,
        mut deliver: impl FnMut(BlockId, ReplayState<R>),
    ) -> Result<(), BorrowCheckError> {
        let terminator = source.terminator;
        let ReplayState { state, reach } = state;
        let jump_rebinds = terminator_effects.is_some()
            && matches!(terminator, HirTerminator::Jump { args, .. } if !args.is_empty());
        let mut lanes = terminator_effects
            .filter(|_| matches!(terminator, HirTerminator::Invoke { .. }))
            .map(|invoke| [&mut invoke.success, &mut invoke.error]);
        let mut feasible = InlineVec::Empty;
        let mut edge_index = 0;
        try_for_each_terminator_target(terminator, |successor| {
            let index = edge_index;
            edge_index += 1;
            if lanes
                .as_ref()
                .and_then(|lanes| lanes.get(index))
                .is_some_and(|lane| lane.unreachable)
            {
                return Ok(());
            }
            if !crate::compiler_frontend::analysis::borrow_checker::transfer::access::layer::option_edge_is_possible(
                source.view,
                &state,
                &self.module.expressions,
                terminator,
                index,
            ) {
                return Ok(());
            }
            feasible.push((index, successor));
            Ok::<_, BorrowCheckError>(())
        })?;
        let mut remaining = feasible.len();
        let mut state = Some(state);
        let mut reach = Some(reach);
        // Determine feasibility before moving the state into an edge, but
        // keep the invocation's captures in place until that edge needs them.
        for (index, successor) in feasible {
            let mut lane = lanes
                .as_mut()
                .and_then(|lanes| lanes.get_mut(index))
                .map(|lane| &mut **lane);
            remaining -= 1;
            let state = if remaining == 0 {
                state.take().expect("last sparse edge owns its state")
            } else {
                Rc::clone(state.as_ref().expect("shared sparse output"))
            };
            let reach = if remaining == 0 {
                reach.take().expect("last sparse edge owns its reach")
            } else {
                reach.as_ref().expect("shared sparse reach").clone()
            };
            let exits = context.call_operand_edge_exits(source.block, index);
            let mut deliver = |mut incoming: Rc<BorrowState>, reach| {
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
                deliver(
                    target,
                    ReplayState {
                        state: incoming,
                        reach,
                    },
                );
            };
            if let Some(batch) = lane.as_mut().and_then(|lane| lane.sparse.take())
                && let HirTerminator::Invoke {
                    success_results,
                    error_result,
                    ..
                } = terminator
            {
                let outcomes: InlineVec<_> = success_results
                    .iter()
                    .chain(std::iter::once(error_result))
                    .filter_map(|&local| source.view.index_of(local))
                    .collect();
                replay_sparse_call::<R>(
                    context,
                    source.block,
                    exits,
                    source.view,
                    batch,
                    &outcomes,
                    source.order,
                    state,
                    entry,
                    None,
                    |state, continuation| {
                        deliver(state, reach.extend(entry, continuation));
                    },
                    #[cfg(feature = "detailed_timers")]
                    self.timing,
                )?;
            } else {
                let mut incoming = state;
                let changes_outcomes = lane.as_ref().is_some_and(|lane| {
                    let operations = source.view;
                    lane.captured.is_some()
                        || matches!(terminator, HirTerminator::Invoke { success_results, error_result, .. }
                            if success_results.iter().chain(std::iter::once(error_result))
                                .any(|&local| operations.index_of(local).is_some()))
                });
                if jump_rebinds || changes_outcomes {
                    self.apply_forward_edge(
                        source,
                        successor,
                        exits,
                        lane.is_some(),
                        lane.as_ref()
                            .and_then(|lane| lane.captured.as_ref())
                            .map(Cow::Borrowed),
                        Rc::make_mut(&mut incoming),
                    )?;
                } else if incoming.has_call_operand_exits(exits) {
                    Rc::make_mut(&mut incoming).close_call_operand_sites(exits);
                }
                deliver(incoming, reach);
            }
        }
        Ok(())
    }

    fn apply_forward_edge(
        &self,
        source: &ForwardEdgeSource<'_>,
        successor: BlockId,
        exits: &[CallOperandSiteId],
        invoke: bool,
        captured: Option<Cow<'_, CapturedCallBatch<CapturedLane>>>,
        state: &mut BorrowState,
    ) -> Result<ValueObservations, BorrowCheckError> {
        let ForwardEdgeSource {
            terminator,
            view,
            order,
            ..
        } = *source;
        if invoke
            && let HirTerminator::Invoke {
                success_results,
                error_result,
                ..
            } = terminator
        {
            state.close_call_operand_sites(exits);
            let outcomes = success_results
                .iter()
                .chain(std::iter::once(error_result))
                .filter_map(|&local| view.index_of(local));
            // Schedule-only replay still retires the old outcomes if they
            // are present in this support, but publishes no selected values.
            let batch = captured.unwrap_or_else(|| {
                Cow::Owned(CapturedCallBatch {
                    post: CapturedLane::Single(Default::default()),
                    destinations: InlineVec::Empty,
                    member_reads: Demand::default(),
                    checkpoints: Vec::new(),
                    detachment: None,
                })
            });
            Ok(apply_captured_call_batch_from(
                view,
                batch,
                outcomes,
                order,
                state,
                #[cfg(feature = "detailed_timers")]
                self.timing,
            )?)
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
        let layout = view;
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
                    observations.tail.observe(successor_input, &access, true, Some(source_index), None);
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
                value.remap_wrappers(|slot| slot.retired(retires));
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
                observations.publish(successor_input.publish_store(&store));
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

#[cfg(test)]
#[path = "tests/borrow_checker_role_tests.rs"]
mod role_tests;
