//! Frozen HIR snapshots, replay coordinates and structural index rebuilding.

#[cfg(test)]
#[path = "tests/index.rs"]
mod tests;

use super::super::metadata::{
    collect_statement_loaded_locals, collect_statement_writes, collect_terminator_loaded_locals,
};
use super::demand::{DemandBuilder, DemandKind, ResultSources, StructuralOutput};
use super::is_heap;
use crate::compiler_frontend::analysis::borrow_checker::state::layout::{
    OrderKey, UNKNOWN_ORDER_KEY, cyclic_blocks,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::InlineVec;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::statement::{
    AssignmentRoute, AssignmentSource, assignment_source,
};
use crate::compiler_frontend::analysis::borrow_checker::{BorrowCheckError, BorrowChecker};
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::expressions::HirMapOp;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandDispatch, CallOperandEdge, CallOperandSuccessor,
};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirValueId, LocalId, RegionId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatementKind, HirWriteTarget, for_each_statement_result,
};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::hir::utils::for_each_terminator_target;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::frontend_counters::{
    AuthoredCounter, FrontendCounter, add_frontend_counter, frontend_counters_active,
};
use crate::compiler_frontend::public_call_summary::typed::declaration::{
    AllocationDeclaration, EntryObservations,
};
use crate::compiler_frontend::public_call_summary::typed::lane::Lane;
use crate::compiler_frontend::public_call_summary::typed::validation::Layout;
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, PortId, SupportId, guard::ProjectionCongruence,
};
use crate::compiler_frontend::public_call_summary::{CallAllocationAdmission, CallField};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

/// A HIR revision owns these coordinates. Published contracts use the typed
/// ports, not the local, operation or block IDs of the producer.
#[derive(Debug, Clone)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct SparseFunction {
    pub(super) ports: Vec<EntryPort>,
    pub(super) port_supports: Rc<[SupportId]>,
    pub(super) support_count: usize,
    pub(super) result_supports: BTreeMap<(bool, usize), SupportId>,
    pub(super) ports_by_support: Vec<Vec<PortId>>,
    pub(super) replay_supports: Box<[SupportId]>,
    pub(super) observations: BTreeMap<SupportId, EntryObservations>,
    pub(super) congruence: ProjectionCongruence,
    pub(super) validation: Box<[EntryObservations]>,
    pub(super) validation_parameters: Box<[usize]>,
    #[cfg(test)]
    pub(super) operations: BTreeMap<IndexedSite, Box<[SupportId]>>,
    pub(super) operations_by_support: BTreeMap<(SupportId, BlockId), Box<[usize]>>,
    pub(super) call_components: BTreeMap<(SupportId, BlockId), BTreeMap<usize, Vec<SupportId>>>,
    pub(super) reach_supports: BTreeMap<OrderKey, SupportId>,
    pub(super) linear: Option<LinearReplay>,
    #[cfg(test)]
    pub(super) conditional_supports: BTreeSet<SupportId>,
    #[cfg(test)]
    pub(super) counts: IndexCounts,
    pub(super) transfer: Rc<SparseTransferIndex>,
    pub(super) envelope: BTreeMap<(usize, Box<[CallField]>, DemandKind), SupportId>,
    pub(super) boundary_sources: BTreeMap<StructuralOutput, ResultSources>,
    pub(super) authored: AuthoredEvidence,
    pub(super) call_routes: Box<[CallRoute]>,
    pub(super) structural_call_reach: bool,
    pub(super) total: bool,
    pub(super) dependencies_acyclic: bool,
}

/// Within a frozen structural epoch, pending < a growing set of supported
/// witnesses and presentations < unsupported. The latter is absorbing: a
/// reachable unrepresentable operation cannot become unreachable when more
/// positive evidence arrives. Height is finite: posts refer only to the
/// frozen ports, supports and bounded caller-side writer coordinates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum AuthoredEvidence {
    #[default]
    Pending,
    Supported(Arc<AllocationDeclaration>),
    Unsupported,
    NotApplicable,
}

impl AuthoredEvidence {
    pub(super) fn declaration(&self) -> Option<&Arc<AllocationDeclaration>> {
        match self {
            Self::Supported(declaration) => Some(declaration),
            Self::Pending | Self::Unsupported | Self::NotApplicable => None,
        }
    }

    fn advance(&mut self, next: Self) -> Result<bool, &'static str> {
        if *self == next {
            return Ok(false);
        }
        match (&*self, &next) {
            (Self::Pending | Self::Supported(_), Self::Supported(_) | Self::Unsupported)
            | (Self::Pending, Self::NotApplicable) => {}
            _ => return Err("authored allocation convergence changed settled eligibility"),
        }
        *self = next;
        Ok(true)
    }
}

pub(super) fn check_authored_growth(
    old: &AllocationDeclaration,
    new: &AllocationDeclaration,
    congruence: &ProjectionCongruence,
    explicit: bool,
) -> Result<(), &'static str> {
    if old.ports != new.ports
        || old.port_supports != new.port_supports
        || old.support_count != new.support_count
        || old.result_supports != new.result_supports
        || old.observations != new.observations
        || old.validation != new.validation
    {
        return Err("authored allocation convergence changed frozen coordinates");
    }
    let covers = |upper: &Lane, lower: &Lane| {
        let widened;
        let upper = if explicit {
            upper
        } else {
            widened = upper.explicit_reach_upper();
            widened.as_ref()
        };
        upper == lower
            || lower
                .subtract_reach(upper, &new.ports, congruence)
                .is_empty()
    };
    // The post key must survive even if its new reach cannot be checked
    // without expanding a circuit that is ineligible for publication.
    let covers_boundary = old.boundary.iter().zip(&new.boundary).all(|(old, new)| {
        old.iter().all(|component| {
            let Ok(at) =
                new.binary_search_by(|candidate| candidate.supports.cmp(&component.supports))
            else {
                return false;
            };
            let alternatives = &new[at].alternatives;
            component.alternatives.iter().all(|witness| {
                alternatives
                    .binary_search_by(|candidate| candidate.post.cmp(&witness.post))
                    .is_ok_and(|at| covers(&alternatives[at].condition, &witness.condition))
            })
        })
    });
    if !covers_boundary
        || !old
            .outcome_reach
            .iter()
            .zip(&new.outcome_reach)
            .all(|(old, new)| covers(new, old))
        || !new.covers_executed(old, congruence, explicit)
    {
        return Err("authored allocation convergence narrowed evidence");
    }
    Ok(())
}

/// Data routes share a predecessor only within each component. Sequential
/// control communicates returning guard classes between those components.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LinearReplay {
    pub(super) calls: BTreeMap<SupportId, Box<[usize]>>,
    pub(super) projected_calls: BTreeMap<usize, Rc<[SupportId]>>,
    pub(super) pure: BTreeSet<SupportId>,
}

/// Transfer coordinates are unchanged when a callee's structural envelope widens.
#[derive(Debug)]
pub(super) struct SparseTransferIndex {
    pub(super) local_ids: Vec<LocalId>,
    pub(super) local_indices: FxHashMap<LocalId, usize>,
    pub(super) parameters: FxHashMap<LocalId, usize>,
    callees: Vec<FunctionId>,
    pub(super) mutable: Vec<bool>,
    pub(super) heap: Vec<bool>,
    pub(super) first_write: Vec<i32>,
    pub(super) last_match_read: Vec<usize>,
    pub(super) successors: FxHashMap<BlockId, Vec<BlockId>>,
    pub(super) predecessors: FxHashMap<BlockId, Vec<(BlockId, usize)>>,
    pub(super) local_regions: Vec<RegionId>,
    pub(super) exits_by_region: FxHashMap<RegionId, Vec<BlockId>>,
    pub(super) recurring: Rc<FxHashSet<BlockId>>,
    pub(super) ranks: Rc<FxHashMap<BlockId, usize>>,
    pub(super) postdom_jumps: Vec<FxHashMap<BlockId, BlockId>>,
    pub(super) structural_barriers: BTreeSet<usize>,
    pub(super) acyclic_entry: Option<BlockId>,
    pub(super) scheduled_positions: FxHashMap<BlockId, Box<[usize]>>,
    pub(super) blocks: FxHashMap<BlockId, SparseBlockOrders>,
}

#[derive(Debug)]
pub(super) struct SparseBlockOrders {
    pub(super) statements: Box<[i32]>,
    pub(super) operands: Box<[OperationLocals]>,
    pub(super) terminator: i32,
    pub(super) structural_calls: Box<[usize]>,
    pub(super) structural_terminator: bool,
}

#[derive(Debug)]
pub(super) struct OperationLocals {
    pub(super) slots: Box<[usize]>,
    load_count: usize,
}

impl OperationLocals {
    fn record(mut loads: Vec<usize>, add_writes: impl FnOnce(&mut Vec<usize>)) -> Self {
        loads.sort_unstable();
        loads.dedup();
        let load_count = loads.len();
        add_writes(&mut loads);
        // Sparse replay uses a set of locals; dense liveness uses only the load prefix.
        loads[load_count..].sort_unstable();
        let mut retained = load_count;
        for index in load_count..loads.len() {
            let local = loads[index];
            if (retained == load_count || loads[retained - 1] != local)
                && loads[..load_count].binary_search(&local).is_err()
            {
                loads[retained] = local;
                retained += 1;
            }
        }
        loads.truncate(retained);
        Self {
            slots: loads.into_boxed_slice(),
            load_count,
        }
    }

    pub(super) fn loads(&self) -> &[usize] {
        &self.slots[..self.load_count]
    }
}

impl SparseTransferIndex {
    fn new(checker: &BorrowChecker<'_>, snapshot: &Snapshot<'_>) -> Result<Self, BorrowCheckError> {
        let blocks = || {
            snapshot
                .blocks
                .iter()
                .map(|id| &checker.module.blocks[checker.block_index_by_id[id]])
        };
        let schedule = checker.call_operand_schedule(snapshot.function.id);
        let mut callees: Vec<_> = snapshot
            .calls
            .iter()
            .filter_map(|call| match call.target {
                CallTarget::Local(function) => Some(*function),
                _ => None,
            })
            .collect();
        callees.sort_unstable_by_key(|function| function.0);
        callees.dedup();
        let mut locals: Vec<_> = blocks().flat_map(|block| &block.locals).collect();
        locals.sort_unstable_by_key(|local| local.id.0);
        let mut result = Self {
            local_ids: locals.iter().map(|local| local.id).collect(),
            local_indices: locals
                .iter()
                .enumerate()
                .map(|(i, local)| (local.id, i))
                .collect(),
            parameters: snapshot
                .function
                .params
                .iter()
                .copied()
                .enumerate()
                .map(|(index, local)| (local, index))
                .collect(),
            callees,
            mutable: locals.iter().map(|local| local.mutable).collect(),
            heap: locals
                .iter()
                .map(|local| is_heap(checker, local.ty))
                .collect::<Result<_, _>>()?,
            first_write: vec![UNKNOWN_ORDER_KEY; locals.len()],
            last_match_read: vec![usize::MAX; locals.len()],
            successors: FxHashMap::default(),
            predecessors: FxHashMap::default(),
            local_regions: locals.iter().map(|local| local.region).collect(),
            exits_by_region: FxHashMap::default(),
            recurring: Rc::default(),
            acyclic_entry: Some(snapshot.function.entry),
            blocks: FxHashMap::default(),
            ranks: Rc::default(),
            scheduled_positions: FxHashMap::default(),
            postdom_jumps: Vec::new(),
            structural_barriers: BTreeSet::new(),
        };
        let mut prior_statements = 0;
        let mut scoped_edge_sources = Vec::new();
        for (block_index, block) in blocks().enumerate() {
            // The preceding blocks each contribute one terminator in addition to their statements.
            let first_order = (prior_statements + block_index) as OrderKey;
            prior_statements += block.statements.len();
            let order = (prior_statements + block_index) as OrderKey;
            let mut first_write = |local, order| {
                let slot = &mut result.first_write[result.local_indices[&local]];
                if *slot == UNKNOWN_ORDER_KEY {
                    *slot = order;
                }
            };
            let mut operands = Vec::with_capacity(block.statements.len() + 1);
            let mut structural_calls = Vec::new();
            let statements = block
                .statements
                .iter()
                .enumerate()
                .map(|(position, statement)| {
                    let at = first_order + position as OrderKey;
                    if matches!(statement.kind, HirStatementKind::Call { .. }) {
                        structural_calls.push(position);
                    }
                    let mut loads = Vec::new();
                    collect_statement_loaded_locals(
                        &checker.module.expressions,
                        statement,
                        &mut |local| {
                            loads.push(result.local_indices[&local]);
                        },
                    );
                    operands.push(OperationLocals::record(loads, |slots| {
                        collect_statement_writes(&statement.kind, |target| {
                            let local = match target {
                                HirWriteTarget::DefineLocal(local) => local,
                                HirWriteTarget::AssignPlace(place) => place.root,
                            };
                            first_write(local, at);
                            slots.push(result.local_indices[&local]);
                        });
                    }));
                    at
                })
                .collect();
            let mut loads = Vec::new();
            collect_terminator_loaded_locals(
                &checker.module.expressions,
                &block.terminator,
                &mut |local| loads.push(result.local_indices[&local]),
            );
            operands.push(OperationLocals::record(loads, |slots| {
                match &block.terminator {
                    HirTerminator::Jump { args, .. } => {
                        for argument in args {
                            first_write(argument.destination, order);
                            slots.push(result.local_indices[&argument.source]);
                            slots.push(result.local_indices[&argument.destination]);
                        }
                    }
                    HirTerminator::Invoke {
                        success_results,
                        error_result,
                        ..
                    } => {
                        for &local in success_results.iter().chain(std::iter::once(error_result)) {
                            first_write(local, order);
                            slots.push(result.local_indices[&local]);
                        }
                    }
                    _ => {}
                }
            }));
            let successors = result.successors.entry(block.id).or_default();
            for_each_terminator_target(&block.terminator, |next| successors.push(next));
            if let Some(schedule) = schedule {
                let mut scheduled: Vec<_> = block
                    .statements
                    .iter()
                    .enumerate()
                    .filter_map(|(position, statement)| {
                        (schedule.at_stage(statement.id).is_some()
                            || schedule
                                .at_dispatch(CallOperandDispatch::Statement(statement.id))
                                .is_some())
                        .then_some(position)
                    })
                    .collect();
                if !schedule
                    .exits(CallOperandEdge {
                        source: block.id,
                        successor: CallOperandSuccessor::Terminal,
                    })
                    .is_empty()
                    || schedule
                        .at_dispatch(CallOperandDispatch::Terminator(block.id))
                        .is_some()
                {
                    scheduled.push(block.statements.len());
                }
                if (0..successors.len())
                    .any(|index| !schedule.successor_exits(block.id, index).is_empty())
                {
                    scoped_edge_sources.push(block.id);
                }
                if !scheduled.is_empty() {
                    result
                        .scheduled_positions
                        .insert(block.id, scheduled.into_boxed_slice());
                }
            }
            for (edge, &next) in successors.iter().enumerate() {
                result
                    .predecessors
                    .entry(next)
                    .or_default()
                    .push((block.id, edge));
                let target_region = checker.module.blocks[checker.block_index_by_id[&next]].region;
                let mut source_region = block.region;
                while !checker.is_region_ancestor_of(source_region, target_region, next)? {
                    result
                        .exits_by_region
                        .entry(source_region)
                        .or_default()
                        .push(next);
                    let Some(parent) = checker.region_parent_by_id[&source_region] else {
                        break;
                    };
                    source_region = parent;
                }
            }
            if successors.contains(&snapshot.function.entry) {
                result.acyclic_entry = None;
            }
            result.blocks.insert(
                block.id,
                SparseBlockOrders {
                    statements,
                    operands: operands.into_boxed_slice(),
                    terminator: order,
                    structural_calls: structural_calls.into_boxed_slice(),
                    structural_terminator: matches!(
                        block.terminator,
                        HirTerminator::NeverCall { .. }
                            | HirTerminator::Invoke {
                                operation: HirFallibleOperation::Call { .. },
                                ..
                            }
                    ),
                },
            );
        }
        for exits in result.exits_by_region.values_mut() {
            exits.sort_unstable_by_key(|block| block.0);
            exits.dedup();
        }
        result.ranks = Rc::new(
            crate::compiler_frontend::analysis::borrow_checker::engine::reverse_postorder_ranks(
                snapshot.function.entry,
                &result.successors,
            ),
        );
        for block in blocks() {
            let orders = &result.blocks[&block.id];
            if let HirTerminator::Match { .. } = block.terminator
                && let Some(&rank) = result.ranks.get(&block.id)
            {
                for &local in &orders.operands.last().expect("terminator operands").slots {
                    let last = &mut result.last_match_read[local];
                    *last = (*last).min(rank);
                }
            }
            if matches!(block.terminator, HirTerminator::Uninitialized)
                || !orders.structural_calls.is_empty()
                || orders.structural_terminator
            {
                result.structural_barriers.insert(result.ranks[&block.id]);
            }
        }
        result.structural_barriers.extend(
            scoped_edge_sources
                .into_iter()
                .chain(result.scheduled_positions.keys().copied())
                .map(|block| result.ranks[&block]),
        );
        result.recurring = Rc::new(cyclic_blocks(&result.successors));
        if result.recurring.is_empty() && snapshot.blocks.len() > 1 {
            let cfg = SparseCfg::new(
                checker,
                snapshot,
                |_| false,
                false,
                #[cfg(any(test, feature = "benchmark_counters"))]
                |_| (),
            );
            let parents = cfg.postdominators(
                #[cfg(any(test, feature = "benchmark_counters"))]
                |_| (),
            );
            let immediate: FxHashMap<_, _> = snapshot
                .blocks
                .iter()
                .copied()
                .enumerate()
                .filter_map(|(i, block)| snapshot.blocks.get(parents[i]).map(|&next| (block, next)))
                .collect();
            result.postdom_jumps.push(immediate);
            // Jump along the postdominator chain without walking each identity diamond.
            while let Some(previous) = result.postdom_jumps.last() {
                let next: FxHashMap<_, _> = previous
                    .iter()
                    .filter_map(|(&from, through)| previous.get(through).map(|&to| (from, to)))
                    .collect();
                if next.is_empty() {
                    break;
                }
                result.postdom_jumps.push(next);
            }
        }
        Ok(result)
    }

    pub(super) fn visit_predecessor_edges(
        &self,
        block: BlockId,
        mut visit: impl FnMut(BlockId, usize),
    ) {
        for &(source, edge) in self.predecessors.get(&block).into_iter().flatten() {
            visit(source, edge);
        }
    }
}

impl SparseFunction {
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn validation_parameters(
        &self,
    ) -> &[usize] {
        &self.validation_parameters
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn has_validation_entries(
        &self,
    ) -> bool {
        !self.validation.is_empty()
    }
}

#[cfg(any(test, feature = "benchmark_counters"))]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct IndexCounts {
    #[cfg(test)]
    pub(super) blocks: usize,
    #[cfg(test)]
    pub(super) index_builds: usize,
    #[cfg(test)]
    pub(super) authored_builds: usize,
    #[cfg(test)]
    pub(super) authored_waves: usize,
    #[cfg(test)]
    pub(super) statements: usize,
    /// HIR operands counted once per snapshot, not probes on every build.
    #[cfg(test)]
    pub(super) arguments: usize,
    pub(super) access_incidences: usize,
    pub(super) selector_incidences: usize,
    pub(super) reach_incidences: usize,
    pub(super) compatibility_candidates: usize,
    pub(super) support_candidates: usize,
    pub(super) reverse_visits: usize,
    pub(super) writer_lookups: usize,
    pub(super) writer_edges: usize,
    pub(super) writer_identities: usize,
    pub(super) binding_attempts: usize,
    pub(super) binding_evidence: usize,
    pub(super) joint_attempts: usize,
    pub(super) joint_evidence: usize,
    pub(super) joint_coverage: usize,
}

#[cfg(test)]
impl std::ops::AddAssign for IndexCounts {
    fn add_assign(&mut self, other: Self) {
        self.blocks += other.blocks;
        self.index_builds += other.index_builds;
        self.authored_builds += other.authored_builds;
        self.authored_waves = self.authored_waves.max(other.authored_waves);
        self.statements += other.statements;
        self.arguments += other.arguments;
        self.access_incidences += other.access_incidences;
        self.selector_incidences += other.selector_incidences;
        self.reach_incidences += other.reach_incidences;
        self.compatibility_candidates += other.compatibility_candidates;
        self.support_candidates += other.support_candidates;
        self.reverse_visits += other.reverse_visits;
        self.writer_lookups += other.writer_lookups;
        self.writer_edges += other.writer_edges;
        self.writer_identities += other.writer_identities;
        self.binding_attempts += other.binding_attempts;
        self.binding_evidence += other.binding_evidence;
        self.joint_attempts += other.joint_attempts;
        self.joint_evidence += other.joint_evidence;
        self.joint_coverage += other.joint_coverage;
    }
}

#[cfg(feature = "benchmark_counters")]
impl IndexCounts {
    pub(super) fn record(self, entry_ports: usize) {
        use FrontendCounter::*;
        for (counter, count) in [
            (BorrowIndexEntryPorts, entry_ports),
            (BorrowIndexAccessIncidences, self.access_incidences),
            (BorrowIndexSelectorIncidences, self.selector_incidences),
            (BorrowIndexReachIncidences, self.reach_incidences),
            (
                BorrowIndexCompatibilityCandidates,
                self.compatibility_candidates,
            ),
            (BorrowIndexSupportCandidates, self.support_candidates),
            (BorrowIndexReverseVisits, self.reverse_visits),
            (BorrowIndexWriterLookups, self.writer_lookups),
            (BorrowIndexWriterEdges, self.writer_edges),
            (BorrowIndexWriterIdentities, self.writer_identities),
            (BorrowIndexBindingAttempts, self.binding_attempts),
            (BorrowIndexBindingEvidence, self.binding_evidence),
            (BorrowIndexJointAttempts, self.joint_attempts),
            (BorrowIndexJointEvidence, self.joint_evidence),
            (BorrowIndexJointCoverage, self.joint_coverage),
        ] {
            add_frontend_counter(counter, count);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Input {
    Value(HirValueId),
    Jump(LocalId),
    Member(HirValueId),
    CallResult(usize, Option<usize>),
    IntrinsicResult,
}

// HIR IDs have no global ordering. This coordinate is only meaningful within
// the owning revision; it names an operation, not an outgoing edge.
pub(super) type IndexedSite = (u32, usize);

/// An edge writer is available on its selected successor only. Its operands
/// still read before the producing terminator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct DefinitionSite {
    pub(super) operation: IndexedSite,
    pub(super) successor: Option<usize>,
    pub(super) defines_binding: bool,
}

impl DefinitionSite {
    fn statement(operation: IndexedSite) -> Self {
        Self {
            operation,
            successor: None,
            defines_binding: true,
        }
    }

    fn edge(operation: IndexedSite, successor: usize) -> Self {
        Self {
            operation,
            successor: Some(successor),
            defines_binding: true,
        }
    }

    fn update(mut self, update: bool) -> Self {
        self.defines_binding = !update;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ReachingDefinition {
    Entry,
    Cleared(DefinitionSite),
    Input(DefinitionSite, Input),
}

#[derive(Default)]
pub(super) struct ReachingWriters {
    at_entry: FxHashMap<(LocalId, BlockId), InlineVec<ReachingDefinition>>,
    pending: Vec<(BlockId, usize)>,
    visited: Vec<usize>,
    generation: usize,
    writers: FxHashSet<ReachingDefinition>,
}

impl ReachingDefinition {
    /// Invoke clears both destination sets before defining its selected arm.
    /// Jump has no opposite edge. Earlier statements are visible only if the
    /// terminator leaves this local alone.
    fn on_edge(
        definitions: &[(DefinitionSite, Input)],
        block: BlockId,
        edge: usize,
    ) -> Option<Self> {
        if let &[(site, input)] = definitions {
            if site.operation.0 != block.0 {
                return None;
            }
            return Some(match site.successor {
                Some(successor) if successor != edge => {
                    Self::Cleared(DefinitionSite::edge(site.operation, edge))
                }
                _ => Self::Input(site, input),
            });
        }
        let end = definitions.partition_point(|(site, _)| site.operation.0 <= block.0);
        let mut clear = None;
        for &(site, input) in definitions[..end]
            .iter()
            .rev()
            .take_while(|(site, _)| site.operation.0 == block.0)
        {
            match site.successor {
                Some(successor) if successor == edge => return Some(Self::Input(site, input)),
                Some(_) => clear = Some(Self::Cleared(DefinitionSite::edge(site.operation, edge))),
                None => return Some(clear.unwrap_or(Self::Input(site, input))),
            }
        }
        clear
    }
}

pub(super) struct IndexedCall<'a> {
    pub(super) site: IndexedSite,
    pub(super) target: &'a CallTarget,
    pub(super) args: &'a [HirValueId],
    pub(super) continuation: CallContinuation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CallContinuation {
    Statement,
    Invoke,
    Never,
}

// Block remapping preserves call order, expression IDs and target identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CallRoute {
    pub(super) order: OrderKey,
    pub(super) target: CallTarget,
    pub(super) args: Box<[HirValueId]>,
    pub(super) continuation: CallContinuation,
}

pub(super) struct Snapshot<'a> {
    pub(super) function: &'a HirFunction,
    pub(super) blocks: Vec<BlockId>,
    pub(super) writes: Vec<(IndexedSite, HirPlace, Option<Input>)>,
    pub(super) returns: Vec<(IndexedSite, bool, &'a [HirValueId])>,
    pub(super) maps: Vec<(IndexedSite, HirMapOp, HirValueId, &'a [HirValueId])>,
    /// Also supplies conservative scheduling marginals; only the reaching
    /// query may attribute a writer to a particular use.
    pub(super) definitions: FxHashMap<LocalId, InlineVec<(DefinitionSite, Input)>>,
    // A Pin entry means at least one projected acquisition, not that all
    // reaching aliases are projected.
    pub(super) alias_locals: FxHashMap<LocalId, AssignmentRoute>,
    pub(super) calls: Vec<IndexedCall<'a>>,
    #[cfg(test)]
    counts: IndexCounts,
}

impl<'a> Snapshot<'a> {
    fn statement_writer(
        definitions: &[(DefinitionSite, Input)],
        before: IndexedSite,
    ) -> Option<ReachingDefinition> {
        let end = definitions.partition_point(|(site, _)| site.operation < before);
        let &(site, input) = definitions[..end].last()?;
        (site.operation.0 == before.0 && site.successor.is_none())
            .then_some(ReachingDefinition::Input(site, input))
    }

    pub(super) fn writer_before(
        &self,
        local: LocalId,
        at: IndexedSite,
    ) -> Option<(DefinitionSite, Input)> {
        match Self::statement_writer(self.definitions.get(&local)?, at)? {
            ReachingDefinition::Input(site, input) => Some((site, input)),
            _ => unreachable!("a statement writer has an input"),
        }
    }

    pub(super) fn edge_writer(
        &self,
        local: LocalId,
        source: BlockId,
        edge: usize,
    ) -> Option<ReachingDefinition> {
        let definitions = self.definitions.get(&local)?;
        ReachingDefinition::on_edge(definitions, source, edge).filter(|writer| {
            !matches!(writer, ReachingDefinition::Input(site, _) if site.successor.is_none())
        })
    }

    /// A local continues backwards only through block entries not masked by a
    /// reaching writer. Joining at such an entry preserves all possibilities
    /// for this local; it does not establish compatibility between outputs.
    pub(super) fn reaching_definitions(
        &self,
        transfer: &SparseTransferIndex,
        local: LocalId,
        definitions: &[(DefinitionSite, Input)],
        before: IndexedSite,
        reaching_writers: &mut ReachingWriters,
        #[cfg(any(test, feature = "benchmark_counters"))] counts: &mut IndexCounts,
    ) -> InlineVec<ReachingDefinition> {
        #[cfg(any(test, feature = "benchmark_counters"))]
        {
            counts.writer_lookups += 1;
        }
        let home = BlockId(before.0);
        let immediate = match definitions {
            // A sole ordinary writer is visible after its statement, or in
            // every other block if the statement belongs to entry.
            &[(site, input)] => (site.successor.is_none()
                && ((site.operation.0 == before.0 && site.operation.1 < before.1)
                    || (site.operation.0 == self.function.entry.0 && home != self.function.entry)))
                .then_some(ReachingDefinition::Input(site, input)),
            _ => Self::statement_writer(definitions, before),
        }
        .or_else(|| {
            (home == self.function.entry && !transfer.predecessors.contains_key(&home))
                .then_some(ReachingDefinition::Entry)
        });
        if let Some(writer) = immediate {
            #[cfg(any(test, feature = "benchmark_counters"))]
            {
                counts.writer_identities += 1;
            }
            return InlineVec::One(writer);
        }

        // A slow lookup starts at the block entry: no statement preceding the
        // use writes this local. Other such uses in the same block share the
        // exact answer, including Invoke clears on each individual edge.
        let ReachingWriters {
            at_entry,
            pending,
            visited,
            generation,
            writers,
        } = reaching_writers;
        let cached = match at_entry.entry((local, home)) {
            Entry::Occupied(entry) => return entry.get().clone(),
            Entry::Vacant(entry) => entry,
        };
        let mut result = InlineVec::Empty;
        debug_assert!(pending.is_empty());
        debug_assert!(writers.is_empty());
        if visited.is_empty() {
            visited.resize(transfer.ranks.len(), 0);
        }
        *generation += 1;
        let generation = *generation;
        visited[transfer.ranks[&home]] = generation;
        if home == self.function.entry {
            result.push(ReachingDefinition::Entry);
        }
        let mut first_writer = None;
        let mut expand = Some(home);
        loop {
            if let Some(block) = expand.take() {
                transfer.visit_predecessor_edges(block, |source, edge| {
                    #[cfg(any(test, feature = "benchmark_counters"))]
                    {
                        counts.writer_edges += 1;
                    }
                    pending.push((source, edge));
                });
            }
            let Some((block, edge)) = pending.pop() else {
                break;
            };
            #[cfg(any(test, feature = "benchmark_counters"))]
            {
                counts.writer_lookups += 1;
            }
            if let Some(writer) = ReachingDefinition::on_edge(definitions, block, edge) {
                let is_new = match first_writer {
                    Some(first) => first != writer && writers.insert(writer),
                    None => {
                        first_writer = Some(writer);
                        true
                    }
                };
                if is_new {
                    result.push(writer);
                }
                continue;
            }
            let mark = &mut visited[transfer.ranks[&block]];
            if *mark == generation {
                continue;
            }
            *mark = generation;
            // Entry contributes an initial value in addition to any backedge.
            if block == self.function.entry {
                result.push(ReachingDefinition::Entry);
            }
            expand = Some(block);
        }
        writers.clear();
        #[cfg(any(test, feature = "benchmark_counters"))]
        {
            counts.writer_identities += result.len();
        }
        cached.insert(result.clone());
        result
    }

    fn define(&mut self, local: LocalId, site: DefinitionSite, input: Input) {
        self.definitions
            .entry(local)
            .or_default()
            .push((site, input));
    }

    fn call(
        &mut self,
        site: IndexedSite,
        target: &'a CallTarget,
        args: &'a [HirValueId],
        continuation: CallContinuation,
        results: impl IntoIterator<Item = (LocalId, Option<usize>)>,
    ) {
        #[cfg(test)]
        {
            self.counts.arguments += args.len();
        }
        let index = self.calls.len();
        self.calls.push(IndexedCall {
            site,
            target,
            args,
            continuation,
        });
        for (local, slot) in results {
            let definition = match continuation {
                CallContinuation::Invoke => DefinitionSite::edge(site, usize::from(slot.is_none())),
                _ => DefinitionSite::statement(site),
            };
            self.define(local, definition, Input::CallResult(index, slot));
        }
    }

    fn map(
        &mut self,
        site: IndexedSite,
        op: HirMapOp,
        receiver: HirValueId,
        args: &'a [HirValueId],
    ) -> Input {
        #[cfg(test)]
        {
            self.counts.arguments += 1 + args.len();
        }
        self.maps.push((site, op, receiver, args));
        if matches!(op, HirMapOp::Get | HirMapOp::Remove) {
            Input::Member(receiver)
        } else {
            Input::IntrinsicResult
        }
    }

    pub(super) fn collect(
        checker: &BorrowChecker<'a>,
        function: &'a HirFunction,
    ) -> Result<Self, BorrowCheckError> {
        let blocks = checker.collect_reachable_blocks(function)?;
        let mut result = Self {
            function,
            blocks: Vec::new(),
            writes: Vec::new(),
            returns: Vec::new(),
            maps: Vec::new(),
            definitions: FxHashMap::default(),
            alias_locals: FxHashMap::default(),
            calls: Vec::new(),
            #[cfg(test)]
            counts: IndexCounts::default(),
        };
        for &id in &blocks {
            let block = checker
                .module
                .blocks
                .get(checker.block_index_by_id[&id])
                .ok_or_else(|| {
                    checker
                        .diagnostics
                        .internal_error("Missing block in sparse borrow index")
                })?;
            let expressions = &checker.module.expressions;
            #[cfg(test)]
            {
                result.counts.blocks += 1;
                result.counts.statements += block.statements.len();
            }
            for (position, statement) in block.statements.iter().enumerate() {
                result.collect_statement((id.0, position), &statement.kind, expressions);
            }
            result.collect_terminator(
                (id.0, block.statements.len()),
                &block.terminator,
                expressions,
            );
        }
        for definitions in result.definitions.values_mut() {
            if let InlineVec::Many(definitions) = definitions {
                definitions.sort_by_key(|(site, _)| site.operation);
            }
        }
        result.blocks = blocks;
        Ok(result)
    }

    fn collect_statement(
        &mut self,
        site: IndexedSite,
        statement: &'a HirStatementKind,
        expressions: &'a HirExpressionStore,
    ) {
        let call = match statement {
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(local),
                value,
            } => {
                self.define_value(site, *local, *value, None, expressions);
                return;
            }
            HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(place),
                value,
            } => {
                self.writes.push((site, *place, Some(Input::Value(*value))));
                if place.projections.is_empty() {
                    self.define_value(site, place.root, *value, Some(*place), expressions);
                }
                return;
            }
            HirStatementKind::Call { target, args, .. } => {
                let call = self.calls.len();
                self.call(
                    site,
                    target,
                    expressions.values(*args),
                    CallContinuation::Statement,
                    [],
                );
                Some(call)
            }
            HirStatementKind::MapOp {
                op,
                receiver,
                args,
                result,
            } => {
                let source = self.map(site, *op, *receiver, expressions.values(*args));
                if let Some(destination) = *result {
                    self.define(
                        destination.local(),
                        DefinitionSite::statement(site)
                            .update(matches!(destination, HirLocalDestination::Update(_))),
                        source,
                    );
                    self.collect_update(site, destination, Some(source));
                }
                return;
            }
            _ => None,
        };
        for_each_statement_result(statement, |slot, destination| {
            let source = call.map_or(Input::IntrinsicResult, |call| {
                Input::CallResult(call, Some(slot))
            });
            self.define(
                destination.local(),
                DefinitionSite::statement(site)
                    .update(matches!(destination, HirLocalDestination::Update(_))),
                source,
            );
            self.collect_update(site, destination, Some(source));
        });
    }

    fn collect_update(
        &mut self,
        site: IndexedSite,
        destination: HirLocalDestination,
        source: Option<Input>,
    ) {
        if let HirLocalDestination::Update(local) = destination {
            self.writes.push((site, HirPlace::local(local), source));
        }
    }

    fn define_value(
        &mut self,
        site: IndexedSite,
        local: LocalId,
        value: HirValueId,
        update_target: Option<HirPlace>,
        expressions: &HirExpressionStore,
    ) {
        let target = update_target.unwrap_or_else(|| HirPlace::local(local));
        let definition = update_target.is_none();
        self.define(
            local,
            DefinitionSite::statement(site).update(!definition),
            Input::Value(value),
        );
        if let AssignmentSource::Place(source) =
            assignment_source(expressions, &target, value, definition)
        {
            let route = AssignmentRoute::for_source(source);
            let prior = self.alias_locals.entry(local).or_insert(route);
            if matches!(route, AssignmentRoute::Pin) {
                *prior = route;
            }
        }
    }

    fn collect_terminator(
        &mut self,
        site: IndexedSite,
        terminator: &'a HirTerminator,
        expressions: &'a HirExpressionStore,
    ) {
        match terminator {
            HirTerminator::Jump { args, .. } => {
                #[cfg(test)]
                {
                    self.counts.arguments += args.len();
                }
                for argument in args {
                    self.define(
                        argument.destination,
                        DefinitionSite::edge(site, 0),
                        Input::Jump(argument.source),
                    );
                }
            }
            HirTerminator::Invoke {
                operation: HirFallibleOperation::Call { target, args },
                success_results,
                error_result,
                ..
            } => self.call(
                site,
                target,
                expressions.values(*args),
                CallContinuation::Invoke,
                success_results
                    .iter()
                    .enumerate()
                    .map(|(slot, &local)| (local, Some(slot)))
                    .chain([(*error_result, None)]),
            ),
            HirTerminator::Invoke {
                operation,
                success_results,
                error_result,
                ..
            } => {
                let mut success = success_results.iter().copied();
                if let HirFallibleOperation::MapOp { op, receiver, args } = operation {
                    let source = self.map(site, *op, *receiver, expressions.values(*args));
                    if let Some(local) = success.next() {
                        self.define(local, DefinitionSite::edge(site, 0), source);
                    }
                }
                for local in success {
                    self.define(local, DefinitionSite::edge(site, 0), Input::IntrinsicResult);
                }
                self.define(
                    *error_result,
                    DefinitionSite::edge(site, 1),
                    Input::IntrinsicResult,
                );
            }
            HirTerminator::NeverCall { target, args } => self.call(
                site,
                target,
                expressions.values(*args),
                CallContinuation::Never,
                [],
            ),
            HirTerminator::Return(values) => {
                self.returns
                    .push((site, false, expressions.values(*values)));
            }
            HirTerminator::ReturnError(value) => {
                self.returns.push((site, true, std::slice::from_ref(value)));
            }
            _ => {}
        }
    }
}

pub(super) struct SparseCfg {
    pub(super) successors: Vec<Vec<usize>>,
    predecessors: Vec<Vec<usize>>,
    pub(super) unproved_continuation: Vec<bool>,
    pub(super) exit: usize,
}

impl SparseCfg {
    pub(super) fn new(
        checker: &BorrowChecker<'_>,
        snapshot: &Snapshot<'_>,
        call_total: impl Fn(&CallTarget) -> bool,
        continuing_only: bool,
        #[cfg(any(test, feature = "benchmark_counters"))] mut visit: impl FnMut(usize),
    ) -> Self {
        let blocks = &snapshot.blocks;
        let indices: FxHashMap<_, _> = blocks.iter().enumerate().map(|(i, &id)| (id, i)).collect();
        let exit = blocks.len();
        let mut successors = vec![Vec::new(); exit + 1];
        let mut predecessors = vec![Vec::new(); exit + 1];
        let mut unproved_continuation = vec![false; exit + 1];
        for call in &snapshot.calls {
            #[cfg(any(test, feature = "benchmark_counters"))]
            visit(1);
            if !call_total(call.target)
                && matches!(
                    call.continuation,
                    CallContinuation::Statement | CallContinuation::Invoke
                )
            {
                // The HIR continuation is executable only if the call returns.
                // Keep the stop edge structural, independent of delivered summaries.
                unproved_continuation[indices[&BlockId(call.site.0)]] = true;
            }
        }
        let mut returning = Vec::new();
        for (i, &id) in blocks.iter().enumerate() {
            let block = &checker.module.blocks[checker.block_index_by_id[&id]];
            for_each_terminator_target(&block.terminator, |target| {
                successors[i].push(indices[&target])
            });
            if continuing_only {
                if matches!(
                    block.terminator,
                    HirTerminator::Return(_) | HirTerminator::ReturnError(_)
                ) {
                    returning.push(i);
                }
                for &target in &successors[i] {
                    predecessors[target].push(i);
                }
            }
        }
        if continuing_only {
            // An aborting arm has executed effects but cannot choose the output
            // of a sibling continuation. Only the support partition erases it.
            let mut reaches_return = vec![false; exit];
            while let Some(block) = returning.pop() {
                #[cfg(any(test, feature = "benchmark_counters"))]
                visit(1);
                if !std::mem::replace(&mut reaches_return[block], true) {
                    returning.extend_from_slice(&predecessors[block]);
                }
            }
            for (i, targets) in successors[..exit].iter_mut().enumerate() {
                if reaches_return[i] {
                    targets.retain(|&target| reaches_return[target]);
                }
            }
            predecessors.iter_mut().for_each(Vec::clear);
        }
        for i in 0..exit {
            if successors[i].is_empty() || unproved_continuation[i] {
                successors[i].push(exit);
            }
            for &j in &successors[i] {
                predecessors[j].push(i);
            }
        }
        let mut reaches_exit = vec![false; exit + 1];
        let mut work = vec![exit];
        while let Some(block) = work.pop() {
            #[cfg(any(test, feature = "benchmark_counters"))]
            visit(1);
            if !std::mem::replace(&mut reaches_exit[block], true) {
                work.extend_from_slice(&predecessors[block]);
            }
        }
        // A closed recurrent region is another possible stop, not proof that
        // all paths through it reach an unrelated continuation.
        for i in 0..exit {
            if !reaches_exit[i] {
                successors[i].push(exit);
                predecessors[exit].push(i);
            }
        }
        Self {
            successors,
            predecessors,
            unproved_continuation,
            exit,
        }
    }

    pub(super) fn may_recur(
        &self,
        #[cfg(any(test, feature = "benchmark_counters"))] mut visit: impl FnMut(usize),
    ) -> bool {
        let mut inbound: Vec<_> = self.predecessors.iter().map(Vec::len).collect();
        let mut ready: Vec<_> = inbound
            .iter()
            .enumerate()
            .filter_map(|(node, &count)| (count == 0).then_some(node))
            .collect();
        let mut visited = 0;
        while let Some(node) = ready.pop() {
            #[cfg(any(test, feature = "benchmark_counters"))]
            visit(1);
            visited += 1;
            for &next in &self.successors[node] {
                #[cfg(any(test, feature = "benchmark_counters"))]
                visit(1);
                inbound[next] -= 1;
                if inbound[next] == 0 {
                    ready.push(next);
                }
            }
        }
        visited != self.successors.len()
    }

    pub(super) fn postdominators(
        &self,
        #[cfg(any(test, feature = "benchmark_counters"))] mut visit: impl FnMut(usize),
    ) -> Vec<usize> {
        let mut visited = vec![false; self.exit + 1];
        let mut order = Vec::new();
        let mut stack = vec![(self.exit, false)];
        while let Some((block, finished)) = stack.pop() {
            #[cfg(any(test, feature = "benchmark_counters"))]
            visit(1);
            if finished {
                order.push(block);
            } else if !std::mem::replace(&mut visited[block], true) {
                stack.push((block, true));
                #[cfg(any(test, feature = "benchmark_counters"))]
                visit(self.predecessors[block].len());
                stack.extend(
                    self.predecessors[block]
                        .iter()
                        .rev()
                        .map(|&predecessor| (predecessor, false)),
                );
            }
        }
        let mut ranks = vec![0; self.exit + 1];
        for (rank, &block) in order.iter().rev().enumerate() {
            ranks[block] = rank;
        }
        let mut parent = vec![usize::MAX; self.exit + 1];
        parent[self.exit] = self.exit;
        loop {
            let mut changed = false;
            for &block in order.iter().rev().skip(1) {
                #[cfg(any(test, feature = "benchmark_counters"))]
                {
                    visit(1);
                    visit(self.successors[block].len());
                }
                let mut known = self.successors[block]
                    .iter()
                    .copied()
                    .filter(|&next| parent[next] != usize::MAX);
                let Some(mut common) = known.next() else {
                    continue;
                };
                for mut other in known {
                    while common != other {
                        #[cfg(any(test, feature = "benchmark_counters"))]
                        visit(1);
                        if ranks[common] > ranks[other] {
                            common = parent[common];
                        } else {
                            other = parent[other];
                        }
                    }
                }
                changed |= parent[block] != common;
                parent[block] = common;
            }
            if !changed {
                return parent;
            }
        }
    }
}

impl SparseFunction {
    pub(in super::super) fn authored_loads(
        &self,
        block: BlockId,
    ) -> impl Iterator<Item = &[usize]> {
        self.transfer.blocks[&block]
            .operands
            .iter()
            .map(OperationLocals::loads)
    }

    pub(in super::super) fn callees(&self) -> &[FunctionId] {
        &self.transfer.callees
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn has_moved_blocks(
        &self,
        remap: &crate::compiler_frontend::hir::module::BlockIdRemap,
    ) -> bool {
        // Successors, ranks, operation sites and region exits all refer to blocks indexed here.
        self.transfer
            .blocks
            .keys()
            .any(|&id| remap.get(id) != Some(id))
    }

    pub(in super::super) fn same_canonical_schema(&self, other: &Self) -> bool {
        fn sites<'a, T>(
            index: &SparseFunction,
            entries: &'a BTreeMap<(SupportId, BlockId), T>,
        ) -> BTreeMap<(SupportId, OrderKey), &'a T> {
            entries
                .iter()
                .map(|(&(support, block), value)| {
                    ((support, index.transfer.blocks[&block].terminator), value)
                })
                .collect()
        }
        self.ports == other.ports
            && self.port_supports == other.port_supports
            && self.ports_by_support == other.ports_by_support
            && self.support_count == other.support_count
            && self.replay_supports == other.replay_supports
            && self.observations == other.observations
            && self.validation_parameters == other.validation_parameters
            && self.validation == other.validation
            && self.result_supports == other.result_supports
            && self.boundary_sources == other.boundary_sources
            && self.envelope == other.envelope
            && self.callees() == other.callees()
            && self.call_routes == other.call_routes
            && self.reach_supports == other.reach_supports
            && self.linear == other.linear
            && self.total == other.total
            && self.dependencies_acyclic == other.dependencies_acyclic
            && self.structural_call_reach == other.structural_call_reach
            && sites(self, &self.operations_by_support)
                == sites(other, &other.operations_by_support)
            && sites(self, &self.call_components) == sites(other, &other.call_components)
    }
}

impl SparseFunction {
    #[cfg(test)]
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn build_sparse(
        checker: &BorrowChecker<'_>,
    ) -> Result<FxHashMap<FunctionId, SparseFunction>, BorrowCheckError> {
        let mut indices = FxHashMap::default();
        Self::build_sparse_for(
            checker,
            0..checker.module.functions.len(),
            &mut indices,
            true,
        )?;
        Ok(indices)
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn build_sparse_for(
        checker: &BorrowChecker<'_>,
        positions: impl IntoIterator<Item = usize>,
        indices: &mut FxHashMap<FunctionId, Self>,
        author: bool,
    ) -> Result<(), BorrowCheckError> {
        if !author {
            return Self::build_sparse_epoch(checker, positions, indices, false);
        }

        // Start selected rows in a fresh epoch. A failed authoring/admission
        // must not leave provisional evidence visible to later callers.
        let selected: Vec<_> = positions.into_iter().collect();
        let mut previous = Vec::new();
        for &position in &selected {
            let id = checker.module.functions[position].id;
            if let Some(index) = indices.remove(&id) {
                previous.push((id, index));
            }
        }
        let result = Self::build_sparse_epoch(checker, selected.iter().copied(), indices, true);
        if result.is_err() {
            for position in selected {
                indices.remove(&checker.module.functions[position].id);
            }
            indices.extend(previous);
        }
        result
    }

    pub(super) fn validate_authored_declaration(
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
        declaration: &Arc<AllocationDeclaration>,
    ) -> Result<(), BorrowCheckError> {
        if declaration.ports.is_empty() {
            return Err(checker
                .diagnostics
                .internal_error("authored allocation declaration has no ports"));
        }
        let returns = function.return_contract.ordinary();
        let layout = checker.local_allocation_layout(function);
        let terminal = |parameter, ty: &_| layout.terminal_type_matches(parameter, ty);
        // Admit the authority even before any executable replay is delivered.
        CallAllocationAdmission::new(
            &checker.public_call_summaries[&function.id].parameters,
            Some(declaration),
            None,
            Some((
                returns.map(|returns| returns.success().len()),
                returns.and_then(|returns| returns.error()).is_some(),
            )),
            Some(&terminal),
        )?;
        Ok(())
    }

    pub(super) fn admit_produced_authored_declaration(
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
        declaration: Arc<AllocationDeclaration>,
        previous: Option<&SparseFunction>,
    ) -> Result<AuthoredEvidence, BorrowCheckError> {
        let returns = function.return_contract.ordinary();
        let layout = checker.local_allocation_layout(function);
        let terminal = |parameter, ty: &_| layout.terminal_type_matches(parameter, ty);
        let explicit = declaration.admit_authored(
            &checker.public_call_summaries[&function.id].parameters,
            returns.map(|returns| returns.success().len()),
            returns.and_then(|returns| returns.error()).is_some(),
            &terminal,
        )?;
        if let Some(previous) = previous
            && let Some(old) = previous.authored.declaration()
        {
            check_authored_growth(old, &declaration, &previous.congruence, explicit).map_err(
                |reason| {
                    checker.diagnostics.internal_error(format!(
                        "{reason} for function '{}'",
                        checker.diagnostics.function_name(function.id)
                    ))
                },
            )?;
        }
        if explicit {
            Ok(AuthoredEvidence::Supported(declaration))
        } else {
            // A shared circuit is an absorbing structural limit. Never let a
            // caller expand it, even if a later wave could have simplified it.
            #[cfg(feature = "benchmark_counters")]
            add_frontend_counter(
                FrontendCounter::BorrowAuthored(AuthoredCounter::SharedGuardPaths),
                1,
            );
            Ok(AuthoredEvidence::Unsupported)
        }
    }

    fn build_sparse_epoch(
        checker: &BorrowChecker<'_>,
        positions: impl IntoIterator<Item = usize>,
        indices: &mut FxHashMap<FunctionId, Self>,
        author: bool,
    ) -> Result<(), BorrowCheckError> {
        let mut fields = FxHashMap::default();
        let mut declaration_routes = FxHashMap::default();
        for layout in &checker.module.structs {
            for (position, field) in layout.fields.iter().enumerate() {
                fields.insert(field.id, CallField::Field(position as u32));
            }
        }
        let snapshots = positions
            .into_iter()
            .map(|position| Snapshot::collect(checker, &checker.module.functions[position]))
            .collect::<Result<Vec<_>, _>>()?;
        let transfer_indices = snapshots
            .iter()
            .map(|snapshot| SparseTransferIndex::new(checker, snapshot).map(Rc::new))
            .collect::<Result<Vec<_>, _>>()?;
        let mut callers = FxHashMap::<FunctionId, Vec<usize>>::default();
        for (caller, transfer) in transfer_indices.iter().enumerate() {
            for &target in &transfer.callees {
                callers.entry(target).or_default().push(caller);
            }
        }
        if author && !indices.is_empty() {
            for function in &checker.module.functions {
                if callers.contains_key(&function.id)
                    && let Some(index) = indices.get(&function.id)
                    && let Some(declaration) = index.authored.declaration()
                {
                    Self::validate_authored_declaration(checker, function, declaration)?;
                    if *declaration.ports != *index.ports
                        || *declaration.port_supports != *index.port_supports
                        || declaration.support_count != index.support_count
                        || declaration.result_supports != index.result_supports
                        || declaration.observations != index.observations
                        || declaration.validation != index.validation
                    {
                        return Err(checker.diagnostics.internal_error(
                            "supplied allocation declaration contradicts its frozen sparse index",
                        ));
                    }
                }
            }
        }
        // Acyclic callees supply their structural envelope before any caller
        // reads it. Only cycles need provisional rows and revisits.
        let mut unscheduled_dependencies = vec![0; snapshots.len()];
        for snapshot in &snapshots {
            for &caller in callers.get(&snapshot.function.id).into_iter().flatten() {
                unscheduled_dependencies[caller] += 1;
            }
        }
        let mut work = VecDeque::with_capacity(snapshots.len());
        work.extend(
            unscheduled_dependencies
                .iter()
                .enumerate()
                .filter_map(|(position, &count)| (count == 0).then_some(position)),
        );
        // Scan the ready prefix in FIFO order, retaining it as the build order.
        let mut next = 0;
        while let Some(&position) = work.get(next) {
            next += 1;
            if let Some(caller_edges) = callers.get(&snapshots[position].function.id) {
                for &caller in caller_edges {
                    unscheduled_dependencies[caller] -= 1;
                    if unscheduled_dependencies[caller] == 0 {
                        work.push_back(caller);
                    }
                }
            }
        }
        work.extend(
            unscheduled_dependencies
                .iter()
                .enumerate()
                .filter_map(|(position, &count)| (count != 0).then_some(position)),
        );
        let mut pending = vec![true; snapshots.len()];
        while let Some(position) = work.pop_front() {
            pending[position] = false;
            let snapshot = &snapshots[position];
            // The local ready queue excludes cached callees. A selected
            // cycle cannot prove acyclicity using stale members, and a
            // cached cycle must withhold the same proof as a rebuilt one.
            let transfer = &transfer_indices[position];
            let dependencies_acyclic = unscheduled_dependencies[position] == 0
                && transfer.callees.iter().all(|callee| {
                    indices
                        .get(callee)
                        .is_some_and(|index| index.dependencies_acyclic)
                });
            let mut builder = DemandBuilder::new(
                checker,
                snapshot,
                &transfer.parameters,
                &fields,
                indices,
                &mut declaration_routes,
                transfer,
            );
            builder.collect_call_roots()?;
            if builder.has_call_guards && snapshot.blocks.len() == 1 && dependencies_acyclic {
                let block =
                    &checker.module.blocks[checker.block_index_by_id[&snapshot.function.entry]];
                let schedule = checker.module.side_table.call_operands();
                let mut dispatches = None;
                builder.linear = matches!(block.terminator, HirTerminator::Return(_))
                    && block.statements.iter().all(|statement| {
                        let Some(stage) = schedule.at_stage(statement.id) else {
                            return true;
                        };
                        let Some(CallOperandDispatch::Statement(dispatch)) =
                            schedule.site(stage.key.site).and_then(|site| site.dispatch)
                        else {
                            return false;
                        };
                        dispatches
                            .get_or_insert_with(|| {
                                block
                                    .statements
                                    .iter()
                                    .filter_map(|candidate| {
                                        matches!(candidate.kind, HirStatementKind::Call { .. })
                                            .then_some(candidate.id)
                                    })
                                    .collect::<FxHashSet<_>>()
                            })
                            .contains(&dispatch)
                    });
            }
            builder.collect_roots();
            builder.collect_stores();
            let index = builder.seal(
                Rc::clone(transfer),
                dependencies_acyclic,
                author && unscheduled_dependencies[position] == 0,
            )?;
            let id = snapshot.function.id;
            let entry = indices.entry(id);
            let previous = match &entry {
                Entry::Occupied(entry) => Some(entry.get()),
                Entry::Vacant(_) => None,
            };
            #[cfg(test)]
            let index = {
                let mut index = index;
                // Work evidence includes previous builds, not just the final reduced graph.
                index.counts += previous.map_or(snapshot.counts, |old| old.counts);
                index
            };
            let changed = previous.is_none_or(|old| {
                old.envelope != index.envelope
                    || old.boundary_sources != index.boundary_sources
                    || old.observations != index.observations
                    // Callers project result rows by the callee's exact support ordinal.
                    || old.result_supports != index.result_supports
                    || old.linear != index.linear
                    || old.total != index.total
                    || old.dependencies_acyclic != index.dependencies_acyclic
            });
            match entry {
                Entry::Occupied(mut entry) => {
                    entry.insert(index);
                }
                Entry::Vacant(entry) => {
                    entry.insert(index);
                }
            }
            if changed && let Some(callers) = callers.get(&snapshot.function.id) {
                for &caller in callers {
                    if !std::mem::replace(&mut pending[caller], true) {
                        work.push_back(caller);
                    }
                }
            }
        }
        if !author {
            return Ok(());
        }
        // Build authored proofs for the cyclic suffix only after the structural
        // fixed point. Acyclic providers in the ready prefix already authored
        // against their final inputs and do not need a second build.
        let mut pending_authored = FxHashSet::default();
        for (position, &unresolved) in unscheduled_dependencies.iter().enumerate() {
            if unresolved != 0 {
                work.push_back(position);
                pending_authored.insert(snapshots[position].function.id);
                pending[position] = true;
            }
        }
        struct AuthoredArrival {
            position: usize,
            evidence: AuthoredEvidence,
            #[cfg(test)]
            counts: IndexCounts,
        }
        let mut arrivals = Vec::new();
        #[cfg(test)]
        let mut wave = 0;
        while !work.is_empty() {
            #[cfg(test)]
            {
                wave += 1;
            }
            // A wave sees one frozen predecessor relation. Immediate
            // publication could make a transient shared-circuit rejection
            // depend on the permutation of the same worklist.
            for position in work.drain(..) {
                pending[position] = false;
                let snapshot = &snapshots[position];
                let index = &indices[&snapshot.function.id];
                if matches!(
                    index.authored,
                    AuthoredEvidence::Unsupported | AuthoredEvidence::NotApplicable
                ) {
                    continue;
                }
                let mut builder = DemandBuilder::new(
                    checker,
                    snapshot,
                    &index.transfer.parameters,
                    &fields,
                    indices,
                    &mut declaration_routes,
                    &index.transfer,
                );
                builder.collect_call_contracts()?;
                #[cfg(test)]
                let mut counts = IndexCounts::default();
                let evidence = builder.author_frozen(
                    index,
                    #[cfg(test)]
                    &mut counts,
                    Some(&pending_authored),
                )?;
                arrivals.push(AuthoredArrival {
                    position,
                    evidence,
                    #[cfg(test)]
                    counts,
                });
            }
            for arrival in arrivals.drain(..) {
                let id = snapshots[arrival.position].function.id;
                let index = indices.get_mut(&id).expect("frozen sparse index");
                #[cfg(test)]
                {
                    index.counts += arrival.counts;
                    index.counts.authored_waves = wave;
                }
                let changed = index.authored.advance(arrival.evidence).map_err(|reason| {
                    checker.diagnostics.internal_error(format!(
                        "{reason} for function '{}'",
                        checker.diagnostics.function_name(id)
                    ))
                })?;
                if changed && let Some(callers) = callers.get(&id) {
                    for &caller in callers {
                        if !std::mem::replace(&mut pending[caller], true) {
                            work.push_back(caller);
                        }
                    }
                }
            }
        }
        #[cfg(feature = "benchmark_counters")]
        if frontend_counters_active() {
            // Count each final lattice row once, not each provisional build.
            let (mut declared, mut pending, mut unsupported, mut not_applicable) = (0, 0, 0, 0);
            for snapshot in &snapshots {
                match &indices[&snapshot.function.id].authored {
                    AuthoredEvidence::Supported(_) => declared += 1,
                    AuthoredEvidence::Pending => pending += 1,
                    AuthoredEvidence::Unsupported => unsupported += 1,
                    AuthoredEvidence::NotApplicable => not_applicable += 1,
                }
            }
            for (site, count) in [
                (AuthoredCounter::Declaration, declared),
                (AuthoredCounter::LatticePending, pending),
                (AuthoredCounter::LatticeUnsupported, unsupported),
                (AuthoredCounter::LatticeNotApplicable, not_applicable),
            ] {
                add_frontend_counter(FrontendCounter::BorrowAuthored(site), count);
            }
        }
        Ok(())
    }
}
