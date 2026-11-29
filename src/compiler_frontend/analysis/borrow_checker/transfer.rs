//! Borrow-checker transfer driver.
//!
//! WHAT: coordinates one-block transfer for the fixed-point borrow analysis.
//! Statement/terminator rules live in submodules so external call semantics,
//! access validation, and fact buffering stay inspectable.
//! WHY: transfer owns borrow-rule effects and side-table fact emission; it must
//! not mutate HIR or perform backend ownership lowering.

pub(super) mod access;
pub(super) mod call_semantics;
pub(super) mod facts;

use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::diagnostics::BorrowDiagnostics;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    AllocId, BorrowState, CellId, FieldKey, FunctionLayout, RootSet, SmallSet,
};
#[cfg(any(test, feature = "show_borrow_checker"))]
use crate::compiler_frontend::analysis::borrow_checker::types::BorrowStateSnapshot;
use crate::compiler_frontend::analysis::borrow_checker::types::{
    StatementBorrowFact, TerminatorBorrowFact,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandEdge, CallOperandSchedule, CallOperandSuccessor,
};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirNodeId, LocalId};
use crate::compiler_frontend::hir::module::HirChoice;
use crate::compiler_frontend::hir::statements::CallOperandSiteId;
use crate::compiler_frontend::hir::structs::HirStruct;
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::public_call_summary::typed::{
    Lane, PermissionTarget, PortId, SupportId,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedFunctionIdentity, ModulePrivateExecutableIdentity, OriginFunctionId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

pub(super) use access::{call_member_result, call_member_writes};

pub(super) use access::typed_call;
use access::{
    AggregateTransferContext, CallTransferContext, transfer_aggregate_expression_ownership,
    transfer_statement, transfer_statement_operation, transfer_terminator,
    transfer_terminator_operation,
};
use facts::{
    Demand, ObservationCheckpoint, StatementAccessTracker, ValueFactBuffer, ValueObservations,
};

#[cfg(test)]
#[path = "transfer/tests/value_fact_buffer_tests.rs"]
mod value_fact_buffer_tests;

/// Ordered scratch that needs no allocation for zero or one item.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum InlineVec<T> {
    #[default]
    Empty,
    One(T),
    Many(Vec<T>),
}

impl<T> InlineVec<T> {
    pub(super) fn push(&mut self, value: T) {
        match self {
            Self::Empty => *self = Self::One(value),
            Self::Many(values) => values.push(value),
            Self::One(_) => {
                let Self::One(first) = std::mem::take(self) else {
                    unreachable!()
                };
                *self = Self::Many(vec![first, value]);
            }
        }
    }

    pub(super) fn pop(&mut self) -> Option<T> {
        match self {
            Self::Many(values) => values.pop(),
            _ => match std::mem::take(self) {
                Self::One(value) => Some(value),
                _ => None,
            },
        }
    }
}

impl<T> Deref for InlineVec<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        match self {
            Self::Empty => &[],
            Self::One(value) => std::slice::from_ref(value),
            Self::Many(values) => values,
        }
    }
}

impl<T> DerefMut for InlineVec<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        match self {
            Self::Empty => &mut [],
            Self::One(value) => std::slice::from_mut(value),
            Self::Many(values) => values,
        }
    }
}

impl<T> FromIterator<T> for InlineVec<T> {
    fn from_iter<I: IntoIterator<Item = T>>(values: I) -> Self {
        let mut values = values.into_iter();
        match (values.next(), values.next()) {
            (None, _) => Self::Empty,
            (Some(first), None) => Self::One(first),
            (Some(first), Some(second)) => {
                Self::Many([first, second].into_iter().chain(values).collect())
            }
        }
    }
}

impl<T> IntoIterator for InlineVec<T> {
    type Item = T;
    type IntoIter = std::iter::Chain<std::option::IntoIter<T>, std::vec::IntoIter<T>>;

    fn into_iter(self) -> Self::IntoIter {
        let (one, many) = match self {
            Self::Empty => (None, Vec::new()),
            Self::One(value) => (Some(value), Vec::new()),
            Self::Many(values) => (None, values),
        };
        one.into_iter().chain(many)
    }
}

const INLINE_REPLAY_STATES: usize = 3;

pub(super) enum PendingReplayStates {
    Inline([Option<Rc<BorrowState>>; INLINE_REPLAY_STATES]),
    Many(Vec<Rc<BorrowState>>),
}

impl Default for PendingReplayStates {
    fn default() -> Self {
        Self::Inline(Default::default())
    }
}

impl PendingReplayStates {
    fn push(&mut self, state: Rc<BorrowState>) {
        match self {
            Self::Inline(inline) => {
                if let Some(empty) = inline.iter_mut().find(|slot| slot.is_none()) {
                    *empty = Some(state);
                } else {
                    let mut states = Vec::with_capacity(inline.len() * 2);
                    states.extend(inline.iter_mut().filter_map(Option::take));
                    states.push(state);
                    *self = Self::Many(states);
                }
            }
            Self::Many(states) => states.push(state),
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Self::Inline([None, ..]))
    }
}

impl IntoIterator for PendingReplayStates {
    type Item = Rc<BorrowState>;
    type IntoIter = std::iter::Chain<
        std::iter::Flatten<std::array::IntoIter<Option<Rc<BorrowState>>, INLINE_REPLAY_STATES>>,
        std::vec::IntoIter<Self::Item>,
    >;

    fn into_iter(self) -> Self::IntoIter {
        let (inline, many) = match self {
            Self::Inline(inline) => (inline, Vec::new()),
            Self::Many(states) => (Default::default(), states),
        };
        inline.into_iter().flatten().chain(many)
    }
}

/// Pending replay inputs retain first-arrival order. Small acyclic sets use
/// exact equality; recurring blocks keep processed keys alive.
#[derive(Default)]
pub(super) struct ReplayStates {
    pending: PendingReplayStates,
    seen: FxHashSet<Rc<BorrowState>>,
}

impl ReplayStates {
    pub(super) fn insert(&mut self, state: Rc<BorrowState>, revisits: bool) -> bool {
        if !revisits
            && self.seen.is_empty()
            && let PendingReplayStates::Inline(inline) = &mut self.pending
        {
            for slot in inline.iter_mut() {
                match slot {
                    Some(prior) if *prior == state => return false,
                    Some(_) => continue,
                    None => {
                        *slot = Some(state);
                        return true;
                    }
                }
            }
            self.seen.extend(inline.iter().flatten().cloned());
        }
        if !self.seen.insert(Rc::clone(&state)) {
            return false;
        }
        self.pending.push(state);
        true
    }

    pub(super) fn take_pending(&mut self) -> PendingReplayStates {
        std::mem::take(&mut self.pending)
    }

    pub(super) fn into_pending(self) -> PendingReplayStates {
        self.pending
    }
}

impl IntoIterator for ReplayStates {
    type Item = Rc<BorrowState>;
    type IntoIter = <PendingReplayStates as IntoIterator>::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        self.into_pending().into_iter()
    }
}

#[cfg(feature = "detailed_timers")]
#[derive(Clone, Copy)]
pub(crate) enum BorrowTimingOwner {
    BaseConverge,
    GeneratedRecheck,
}

#[cfg(feature = "detailed_timers")]
#[derive(Clone, Copy)]
pub(crate) struct BorrowTiming {
    pub(crate) owner: BorrowTimingOwner,
    pub(crate) context: Option<crate::timing::TimingContext>,
}

#[cfg(feature = "detailed_timers")]
impl BorrowTiming {
    /// All nested borrow metrics use the same Detailed channel and command scope.
    pub(crate) fn when_detailed(
        owner: BorrowTimingOwner,
        context: Option<crate::timing::TimingContext>,
    ) -> Option<Self> {
        crate::timing::timing_metric_active(
            crate::timing::TimingMetric::FrontendBorrowConvergeFirstExtraction,
        )
        .then_some(Self { owner, context })
    }

    pub(crate) fn for_generated_recheck(self) -> Self {
        Self {
            owner: BorrowTimingOwner::GeneratedRecheck,
            ..self
        }
    }

    pub(crate) fn start(
        self,
        base: crate::timing::TimingMetric,
        generated: crate::timing::TimingMetric,
    ) -> crate::timing::PipelineTimingGuardAttributed {
        let metric = match self.owner {
            BorrowTimingOwner::BaseConverge => base,
            BorrowTimingOwner::GeneratedRecheck => generated,
        };
        crate::timing::PipelineTimingGuardAttributed::new(metric, || self.context)
    }
}

pub(super) struct BorrowTransferContext<'a> {
    // WHAT: shared lookup/diagnostic tables for one function transfer pass.
    // WHY: avoids repeated module scans while statements/terminators are analyzed.
    pub external_package_registry: &'a ExternalPackageRegistry,
    pub public_call_summaries: &'a FxHashMap<FunctionId, PublicCallSummary>,
    pub imported_call_summaries: &'a FxHashMap<OriginFunctionId, PublicCallSummary>,
    pub module_private_call_summaries:
        &'a FxHashMap<ModulePrivateExecutableIdentity, PublicCallSummary>,
    pub generated_call_summaries: &'a FxHashMap<GeneratedFunctionIdentity, PublicCallSummary>,
    pub local_types: &'a FxHashMap<LocalId, TypeId>,
    pub structs: &'a [HirStruct],
    pub choices: &'a [HirChoice],
    pub expressions: &'a HirExpressionStore,
    pub call_operands: Option<&'a CallOperandSchedule>,
    pub scoped_operand_holders: Option<&'a FxHashSet<LocalId>>,
    pub type_environment: &'a TypeEnvironment,
    pub type_projection:
        crate::compiler_frontend::canonical_type_identity::CanonicalTypeProjectionContext<'a>,
    pub diagnostics: BorrowDiagnostics<'a>,
    pub typed_call_cache: typed_call::TypedCallCache,
    #[cfg(feature = "detailed_timers")]
    pub timing: Option<BorrowTiming>,
}

impl BorrowTransferContext<'_> {
    pub(super) fn is_scoped_operand_holder(&self, local: LocalId) -> bool {
        self.scoped_operand_holders
            .is_some_and(|holders| holders.contains(&local))
    }

    pub(super) fn call_operand_edge_exits(
        &self,
        source: BlockId,
        index: usize,
    ) -> &[CallOperandSiteId] {
        self.call_operands
            .map_or(&[], |schedule| schedule.successor_exits(source, index))
    }
}

/// The storage queries use local indices, not validation's dense liveness tables.
#[derive(Clone, Copy)]
pub(super) struct OperationView<'a> {
    pub local_ids: &'a [LocalId],
    pub local_indices: &'a FxHashMap<LocalId, usize>,
    pub local_mutable: &'a [bool],
    pub local_has_in_place_mutation_surface: &'a [bool],
    pub block_successors: &'a FxHashMap<BlockId, Vec<BlockId>>,
    pub local_first_write_order: &'a [i32],
    pub acyclic_entry_block: Option<BlockId>,
    pub entry_roots: Option<&'a RootSet>,
}

impl<'a> OperationView<'a> {
    pub(super) fn from_layout(layout: &'a FunctionLayout) -> Self {
        Self {
            local_ids: &layout.local_ids,
            local_indices: &layout.local_index_by_id,
            local_mutable: &layout.local_mutable,
            local_has_in_place_mutation_surface: &layout.local_has_in_place_mutation_surface,
            block_successors: &layout.block_successors,
            local_first_write_order: &layout.local_first_write_order,
            acyclic_entry_block: layout.acyclic_entry_block,
            entry_roots: None,
        }
    }

    pub(super) fn index_of(self, local: LocalId) -> Option<usize> {
        self.local_indices.get(&local).copied()
    }

    pub(super) fn local_count(self) -> usize {
        self.local_ids.len()
    }
}

/// Captures and retirement use the same coordinate queries even when no diagnostic sink exists.
#[derive(Clone, Copy)]
pub(super) struct EdgeTransferView<'a> {
    pub operations: OperationView<'a>,
}

impl<'a> From<&'a FunctionLayout> for EdgeTransferView<'a> {
    fn from(layout: &'a FunctionLayout) -> Self {
        Self {
            operations: OperationView::from_layout(layout),
        }
    }
}

/// Per-block orders are packed alongside the HIR operations, not across every local.
pub(super) struct SparseBlockView<'a> {
    pub operations: OperationView<'a>,
    pub statement_orders: &'a [i32],
    pub statement_positions: &'a [usize],
    pub scheduled_positions: &'a [usize],
    pub terminator_order: i32,
    pub transfer_terminator: bool,
    pub scheduled_terminator: bool,
    pub structural_calls: &'a [(usize, usize)],
    pub structural_terminator: Option<usize>,
    pub call_components: Option<&'a BTreeMap<usize, Vec<SupportId>>>,
    pub replay: Option<SparseReplayOverrides<'a>>,
}

/// Independently replayed linear components retain their executed-prefix
/// effects separately from the post-state that returns from each call.
#[derive(Clone, Copy)]
pub(super) struct SparseReplayOverrides<'a> {
    pub projected_calls: &'a BTreeMap<usize, SparseCallProjection>,
    pub statement_effects: &'a RefCell<BTreeMap<i32, SparseStatementEffects>>,
}

pub(super) struct SparseCallProjection {
    pub success: Lane,
    pub ports: Rc<[SupportId]>,
    pub permissions: BTreeMap<usize, SparsePermissionProjection>,
    pub observed: BTreeSet<Lane>,
}

pub(super) struct SparsePermissionProjection {
    pub local: Option<Lane>,
    pub foreign: Option<Lane>,
}

/// Executed effects precede the returning arm at the same statement.
#[derive(Default)]
pub(super) struct SparseStatementEffects {
    pub retained: BTreeSet<usize>,
    pub permissions: BTreeSet<PermissionTarget>,
    pub conditioned_permissions: BTreeMap<Lane, BTreeSet<PermissionTarget>>,
    pub returning_conditions: BTreeSet<Lane>,
    pub returns: bool,
}

/// The mutable portion of one seeded predecessor's boundary vocabulary.
#[derive(Default)]
pub(super) struct PermissionEntries {
    pub cells: FxHashMap<CellId, SmallSet<PortId>>,
    pub allocations: FxHashMap<AllocId, SmallSet<PortId>>,
    pub views: FxHashMap<AllocId, PortId>,
    pub edges: FxHashMap<(PortId, FieldKey), PortId>,
}

impl PermissionEntries {
    pub(super) fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.allocations.is_empty()
    }

    /// A quotient identifies storage, not authority. Use a known occurrence
    /// to select its own route, never another entry route to the same allocation.
    fn observed_views(
        &self,
        candidates: &SmallSet<PortId>,
        views: &[AllocId],
    ) -> Option<SmallSet<PortId>> {
        let mut observed = SmallSet::Empty;
        for view in views {
            let &port = self.views.get(view)?;
            if candidates.as_slice().contains(&port) {
                observed.insert(port);
            }
        }
        (!observed.as_slice().is_empty()).then_some(observed)
    }
}

pub(super) type PermissionSink<'a> =
    Option<(&'a PermissionEntries, &'a mut BTreeSet<PermissionTarget>)>;

pub(super) fn transfer_sparse_block(
    context: &BorrowTransferContext<'_>,
    view: SparseBlockView<'_>,
    block: &HirBlock,
    state: Rc<BorrowState>,
    retained: &mut BTreeSet<usize>,
    permissions: PermissionSink<'_>,
) -> Result<InlineVec<(Rc<BorrowState>, InvokeTransfer)>, BorrowCheckError> {
    if view.scheduled_positions.is_empty() && view.structural_calls.is_empty() {
        let positions = view
            .statement_positions
            .iter()
            .map(|&position| (position, false));
        return transfer_sparse_positions(
            context,
            view,
            block,
            state,
            retained,
            permissions,
            positions,
        );
    }
    let mut selected = view.statement_positions.iter().copied().peekable();
    let mut scheduled = view.scheduled_positions.iter().copied().peekable();
    let mut structural = view
        .structural_calls
        .iter()
        .map(|&(position, _)| position)
        .peekable();
    let positions = std::iter::from_fn(|| {
        let position = selected
            .peek()
            .into_iter()
            .chain(scheduled.peek())
            .chain(structural.peek())
            .copied()
            .min()?;
        scheduled.next_if_eq(&position);
        structural.next_if_eq(&position);
        Some((position, selected.next_if_eq(&position).is_none()))
    });
    transfer_sparse_positions(
        context,
        view,
        block,
        state,
        retained,
        permissions,
        positions,
    )
}

fn transfer_sparse_positions(
    context: &BorrowTransferContext<'_>,
    view: SparseBlockView<'_>,
    block: &HirBlock,
    state: Rc<BorrowState>,
    retained: &mut BTreeSet<usize>,
    mut permissions: PermissionSink<'_>,
    positions: impl Iterator<Item = (usize, bool)>,
) -> Result<InlineVec<(Rc<BorrowState>, InvokeTransfer)>, BorrowCheckError> {
    assert_eq!(block.statements.len(), view.statement_orders.len());
    let mut states = PendingReplayStates::Inline([Some(state), None, None]);
    for (position, schedule_only) in positions {
        let statement = &block.statements[position];
        let order = view.statement_orders[position];
        let call_components = view
            .call_components
            .and_then(|calls| calls.get(&position))
            .map(Vec::as_slice);
        let projected_call = view
            .replay
            .and_then(|replay| replay.projected_calls.get(&position));
        let mut effects = SparseStatementEffects::default();
        let mut next = ReplayStates::default();
        for mut state in states {
            let mut stats = BlockTransferStats {
                sparse: true,
                schedule_only,
                ..Default::default()
            };
            let mut transfer = CallTransferContext::new(
                context,
                view.operations,
                Rc::make_mut(&mut state),
                block.id,
                order,
                context.diagnostics.statement_error_span(statement),
                &mut stats,
                None,
            );
            transfer.call_components = call_components;
            transfer.projected_call = projected_call;
            transfer.permissions = permissions.as_mut().map(|(entries, targets)| {
                let targets = if view.replay.is_some() {
                    &mut effects.permissions
                } else {
                    &mut **targets
                };
                (*entries, targets)
            });
            transfer_statement_operation(&mut transfer, statement)?;
            if view.replay.is_some() {
                for (condition, mut targets) in stats.conditioned_permissions {
                    effects
                        .conditioned_permissions
                        .entry(condition)
                        .or_default()
                        .append(&mut targets);
                }
                effects
                    .returning_conditions
                    .append(&mut stats.returning_conditions);
                effects.retained.append(&mut stats.executed_retention);
            } else {
                retained.append(&mut stats.executed_retention);
            }
            if !stats.diverges && !stats.deferred {
                if let Some(batch) = stats.sparse_call {
                    super::engine::replay_sparse_call(
                        context,
                        block.id,
                        &[],
                        EdgeTransferView {
                            operations: view.operations,
                        },
                        batch,
                        &[],
                        order,
                        state,
                        |branch| {
                            next.insert(branch, false);
                        },
                        #[cfg(feature = "detailed_timers")]
                        context.timing,
                    )?;
                } else {
                    next.insert(state, false);
                }
            }
        }
        states = next.into_pending();
        if let Some(replay) = view.replay {
            effects.returns = !states.is_empty();
            replay.statement_effects.borrow_mut().insert(order, effects);
        }
        if states.is_empty() {
            return Ok(InlineVec::Empty);
        }
    }
    let mut exits = InlineVec::Empty;
    let call_components = view
        .call_components
        .and_then(|calls| calls.get(&view.statement_orders.len()))
        .map(Vec::as_slice);
    for mut state in states {
        let mut stats = BlockTransferStats {
            sparse: true,
            schedule_only: !view.transfer_terminator,
            ..Default::default()
        };
        if view.transfer_terminator
            || view.scheduled_terminator
            || view.structural_terminator.is_some()
        {
            let mut transfer = CallTransferContext::new(
                context,
                view.operations,
                Rc::make_mut(&mut state),
                block.id,
                view.terminator_order,
                context.diagnostics.terminator_error_span(block.id),
                &mut stats,
                None,
            );
            transfer.call_components = call_components;
            transfer.permissions = permissions
                .as_mut()
                .map(|(entries, targets)| (*entries, &mut **targets));
            transfer_terminator_operation(&mut transfer, context, &block.terminator)?;
            retained.append(&mut stats.executed_retention);
        }
        if !stats.diverges && !stats.deferred {
            if let Some(schedule) = context.call_operands {
                let terminal = schedule.exits(CallOperandEdge {
                    source: block.id,
                    successor: CallOperandSuccessor::Terminal,
                });
                if state.has_call_operand_exits(terminal) {
                    Rc::make_mut(&mut state).close_call_operand_sites(terminal);
                }
            }
            exits.push((state, stats.invoke));
        }
    }
    Ok(exits)
}

/// Only mandatory validation needs a borrow verdict, liveness or value facts.
pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) struct ValidationSink<
    'a,
    'tracker,
    'facts,
> {
    pub layout: &'a FunctionLayout,
    pub tracker: &'tracker mut StatementAccessTracker,
    pub value_facts: &'facts mut ValueFactBuffer,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum InvokeLane {
    Success,
    Error,
}

/// Evaluation fixes the address of an update; a definition instead creates
/// a new slot whose incoming value can still name predecessor storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CapturedDestination {
    Define(usize),
    Update {
        actor: usize,
        address: super::state::AddressSet,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CapturedDetachment {
    pub holders: Vec<AllocId>,
    pub map: bool,
    /// The result ordinal, not the actor spelling of the receiving place.
    pub result: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CapturedCallBatch<Post = typed_call::CapturedPost> {
    pub post: Post,
    pub destinations: InlineVec<CapturedDestination>,
    pub member_reads: Demand,
    pub checkpoints: Vec<ObservationCheckpoint>,
    pub detachment: Option<CapturedDetachment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SparseCall {
    pub actuals: Rc<typed_call::SparseActuals>,
    pub lane: crate::compiler_frontend::public_call_summary::typed::Lane,
    pub error: bool,
    pub result_types: InlineVec<TypeId>,
    pub destinations: InlineVec<CapturedDestination>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct InvokeLaneTransfer {
    pub captured: Option<CapturedCallBatch<typed_call::CapturedLane>>,
    pub sparse: Option<SparseCall>,
    pub unreachable: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct InvokeTransfer {
    pub success: InvokeLaneTransfer,
    pub error: InvokeLaneTransfer,
}

impl InvokeTransfer {
    pub(super) fn is_empty(&self) -> bool {
        [&self.success, &self.error]
            .into_iter()
            .all(|lane| lane.captured.is_none() && lane.sparse.is_none() && !lane.unreachable)
    }
}

/// Accumulated statistics and emitted facts for one block transfer.
#[derive(Debug, Default)]
pub(super) struct BlockTransferStats {
    // Counters.
    pub statements_analyzed: usize,
    pub terminators_analyzed: usize,
    pub conflicts_checked: usize,
    pub mutable_call_sites: usize,

    // Per-statement snapshots are diagnostic presentation data, not borrow facts.
    #[cfg(any(test, feature = "show_borrow_checker"))]
    pub statement_entry_states: Vec<(HirNodeId, BorrowStateSnapshot)>,

    // Emitted borrow facts.
    pub statement_facts: Vec<(HirNodeId, StatementBorrowFact)>,
    pub terminator_fact: Option<(BlockId, TerminatorBorrowFact)>,
    // Captured operation payloads are installed only after the outgoing edge kills old outcomes.
    pub invoke: InvokeTransfer,
    pub observations: ValueObservations,
    pub diverges: bool,
    pub deferred: bool,
    pub sparse: bool,
    pub schedule_only: bool,
    pub sparse_call: Option<SparseCall>,
    pub executed_retention: BTreeSet<usize>,
    pub conditioned_permissions: BTreeMap<Lane, BTreeSet<PermissionTarget>>,
    pub returning_conditions: BTreeSet<Lane>,
}

/// Executes one forward transfer step for a single basic block.
///
/// The caller owns fixed-point scheduling. This function only applies local
/// transfer rules and emits borrow facts for the processed block.
pub(super) fn transfer_block(
    context: &BorrowTransferContext<'_>,
    layout: &FunctionLayout,
    block: &HirBlock,
    state: &mut BorrowState,
    value_fact_buffer: &mut ValueFactBuffer,
    #[cfg(any(test, feature = "show_borrow_checker"))] capture_snapshots: bool,
) -> Result<BlockTransferStats, BorrowCheckError> {
    let mut stats = BlockTransferStats::default();

    for statement in &block.statements {
        #[cfg(any(test, feature = "show_borrow_checker"))]
        if capture_snapshots {
            stats
                .statement_entry_states
                .push((statement.id, state.to_snapshot(layout.authored_locals())));
        }
        transfer_statement(
            context,
            layout,
            state,
            block.id,
            statement,
            &mut stats,
            value_fact_buffer,
        )?;
        value_fact_buffer.finish_use();
        stats.statements_analyzed += 1;
        if stats.diverges {
            #[cfg(test)]
            state.assert_allocation_incidence();
            return Ok(stats);
        }
    }

    transfer_terminator(
        context,
        layout,
        state,
        block.id,
        &block.terminator,
        &mut stats,
        value_fact_buffer,
    )?;
    stats.terminators_analyzed += 1;

    // Aggregate literal children in return terminators receive optional transfer analysis.
    let mut aggregate_context = AggregateTransferContext {
        diagnostics: &context.diagnostics,
        expressions: context.expressions,
        value_fact_buffer,
    };

    match &block.terminator {
        HirTerminator::Return(values) => {
            let terminator_order = layout.terminator_order_or_unknown(block.id);
            let location = context.diagnostics.terminator_error_span(block.id);
            for value in context.expressions.values(*values) {
                transfer_aggregate_expression_ownership(
                    layout,
                    state,
                    *value,
                    block.id,
                    terminator_order,
                    location,
                    &mut aggregate_context,
                )?;
            }
        }
        HirTerminator::ReturnError(value) => {
            let terminator_order = layout.terminator_order_or_unknown(block.id);
            let location = context.diagnostics.terminator_error_span(block.id);
            transfer_aggregate_expression_ownership(
                layout,
                state,
                *value,
                block.id,
                terminator_order,
                location,
                &mut aggregate_context,
            )?;
        }
        HirTerminator::Invoke { operation, .. } => {
            let terminator_order = layout.terminator_order_or_unknown(block.id);
            let location = context.diagnostics.terminator_error_span(block.id);
            for value in operation.operands(context.expressions) {
                transfer_aggregate_expression_ownership(
                    layout,
                    state,
                    value,
                    block.id,
                    terminator_order,
                    location,
                    &mut aggregate_context,
                )?;
            }
        }
        HirTerminator::NeverCall { args, .. } => {
            // Evaluated arguments keep their aggregate ownership and optional-transfer effects
            // before the call diverges, exactly like an ordinary call's arguments.
            let terminator_order = layout.terminator_order_or_unknown(block.id);
            let location = context.diagnostics.terminator_error_span(block.id);
            for value in context.expressions.values(*args) {
                transfer_aggregate_expression_ownership(
                    layout,
                    state,
                    *value,
                    block.id,
                    terminator_order,
                    location,
                    &mut aggregate_context,
                )?;
            }
        }
        _ => {}
    }

    if let Some(schedule) = context.call_operands
        && !stats.deferred
    {
        state.close_call_operand_sites(schedule.exits(CallOperandEdge {
            source: block.id,
            successor: CallOperandSuccessor::Terminal,
        }));
    }
    value_fact_buffer.finish_use();
    #[cfg(test)]
    state.assert_allocation_incidence();
    Ok(stats)
}
