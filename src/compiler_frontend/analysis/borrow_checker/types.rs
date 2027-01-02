//! Borrow-checker snapshots, facts, and summary data structures.
//!
//! WHAT: defines the immutable analysis records produced while validating HIR borrows.
//! WHY: transfer and diagnostics need a shared vocabulary for states, facts, and summaries.

use super::metadata::BorrowMetadataCache;
#[cfg(test)]
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirNodeId, HirValueId, LocalId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::symbols::string_interning::StringIdRemap;
use rustc_hash::FxHashMap;

#[derive(Debug, Clone, Default)]
pub(crate) struct BorrowCheckReport {
    pub analysis: BorrowAnalysis,
    pub stats: BorrowCheckStats,
    pub(crate) metadata: BorrowMetadataCache,
    /// Declaring arena used for canonical projection of the base module. Its stable identities
    /// are keyed by dense type IDs, which do not change when executable strings and paths remap.
    #[cfg(test)]
    pub(crate) declaring_types_for_cold_check: Option<TypeEnvironment>,
}

impl BorrowCheckReport {
    /// Start a new graph epoch for the affected bodies and their local reverse dependants.
    /// Cross-owner callers and installed copies are reset by the generated allocation graph.
    pub(crate) fn invalidate_call_metadata(
        &mut self,
        module: &HirModule,
        functions: impl IntoIterator<Item = FunctionId>,
    ) {
        let summaries = &mut self.analysis.public_call_summaries;
        self.metadata.invalidate_bodies(module, functions, |id| {
            summaries
                .get_mut(&id)
                .expect("seeded declaration")
                .reset_graph_payload();
            true
        });
    }

    /// Validation produces fresh final facts, not a new metadata convergence epoch.
    pub(crate) fn replace_validation(&mut self, checked: Self) {
        self.analysis = checked.analysis;
        self.stats = checked.stats;
    }

    pub(crate) fn borrow_facts(&self) -> &BorrowAnalysis {
        &self.analysis
    }

    /// Remap source identities retained by immutable borrow-analysis facts.
    pub(crate) fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.analysis.remap_string_ids(remap);
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct BorrowAnalysis {
    /// Complete local function call contracts retained for semantic consumers.
    ///
    /// WHAT: stores parameter access, mutation, optional transfer and return-alias facts in one
    /// local-function summary.
    /// WHY: call transfer and the public-interface draft consume the same frontend-owned semantic
    /// contract instead of reconstructing it from separate HIR metadata caches.
    pub public_call_summaries: FxHashMap<FunctionId, PublicCallSummary>,
    pub function_summaries: FxHashMap<FunctionId, FunctionBorrowSummary>,
    #[cfg(any(test, feature = "show_borrow_checker"))]
    pub block_entry_states: FxHashMap<BlockId, BorrowStateSnapshot>,
    #[cfg(any(test, feature = "show_borrow_checker"))]
    pub block_exit_states: FxHashMap<BlockId, BorrowStateSnapshot>,
    #[cfg(any(test, feature = "show_borrow_checker"))]
    pub statement_entry_states: FxHashMap<HirNodeId, BorrowStateSnapshot>,
    pub statement_facts: FxHashMap<HirNodeId, StatementBorrowFact>,
    pub terminator_facts: FxHashMap<BlockId, TerminatorBorrowFact>,
    /// Advisory drop insertion points for later lowering stages.
    ///
    /// WHY: borrow checking must not mutate HIR, but lowering still needs
    /// deterministic drop-site guidance for ownership-aware optimizations.
    pub advisory_drop_sites: FxHashMap<BlockId, Vec<BorrowDropSite>>,
}

impl BorrowAnalysis {
    /// Borrow facts contain only HIR IDs and exact spans owned by their source context.
    pub(crate) fn remap_string_ids(&mut self, _remap: &StringIdRemap) {}

    #[cfg(any(test, feature = "show_borrow_checker"))]
    pub(crate) fn total_state_snapshots(&self) -> usize {
        self.block_entry_states.len()
            + self.block_exit_states.len()
            + self.statement_entry_states.len()
    }

    #[cfg(test)]
    pub(crate) fn statement_fact(&self, id: HirNodeId) -> Option<&StatementBorrowFact> {
        self.statement_facts.get(&id)
    }

    #[cfg(test)]
    pub(crate) fn terminator_fact(&self, block: BlockId) -> Option<&TerminatorBorrowFact> {
        self.terminator_facts.get(&block)
    }

    /// Every value fact in the analysis, without its site.
    #[cfg(any(test, feature = "benchmark_counters", feature = "show_borrow_checker"))]
    pub(crate) fn value_facts(&self) -> impl Iterator<Item = (HirValueId, &ValueBorrowFact)> {
        let statements = self.statement_facts.values().map(|fact| &fact.values);
        let terminators = self.terminator_facts.values().map(|fact| &fact.values);
        statements.chain(terminators).flat_map(SiteValueFacts::iter)
    }

    pub(crate) fn drop_sites_for_block(&self, block: BlockId) -> Option<&[BorrowDropSite]> {
        // Exposed as a read-only view so downstream phases cannot mutate facts.
        self.advisory_drop_sites.get(&block).map(Vec::as_slice)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct BorrowCheckStats {
    pub functions_analyzed: usize,
    pub blocks_analyzed: usize,
    pub statements_analyzed: usize,
    pub terminators_analyzed: usize,
    pub worklist_iterations: usize,
    pub state_joins: usize,
    pub conflicts_checked: usize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct FunctionBorrowSummary {
    pub reachable_blocks: usize,
    pub mutable_call_sites: usize,
    pub worklist_iterations: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct StatementBorrowFact {
    pub shared_roots: Vec<LocalId>,
    pub mutable_roots: Vec<LocalId>,
    /// Roots whose storage this statement writes.
    ///
    /// WHAT: actual write effects, separate from `mutable_roots`' exclusive-access facts.
    /// WHY: acquiring a mutation-capable alias takes exclusive access to its source root without
    /// writing it, so mutation summaries must not treat every exclusive access as a write.
    pub written_roots: Vec<LocalId>,
    pub conflicts_checked: usize,
    pub ruled_out: RuledOutOutcomes,
    pub values: SiteValueFacts,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct TerminatorBorrowFact {
    pub shared_roots: Vec<LocalId>,
    pub mutable_roots: Vec<LocalId>,
    pub conflicts_checked: usize,
    pub ruled_out: RuledOutOutcomes,
    pub values: SiteValueFacts,
}

/// Outcomes that one call site can't reach.
///
/// WHAT: combines what the callee can ever do with what this call's arguments allow.
/// WHY: validation continues past a callee that never returns, so a fact after the call doesn't
///      show that the code runs. Summary publication must not attribute those effects.
///
/// Missing proof leaves an outcome reachable. A call with no error edge has no error outcome, so
/// only its `success` has meaning. A terminating call reaches neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct RuledOutOutcomes {
    pub success: bool,
    pub error: bool,
}

impl RuledOutOutcomes {
    /// Another entry alternative reaches whatever it can't rule out.
    pub(crate) fn merge_alternative(&mut self, other: Self) {
        self.success &= other.success;
        self.error &= other.error;
    }
}

/// What one statement or terminator did with each value it used, sorted by value.
///
/// WHAT: facts from the final validation of that site, one row for each value.
/// WHY: HIR can share a value between sites, blocks and functions. Each use has its own roots and
/// transfer outcome, so a fact has no meaning without its site.
///
/// The checker also validates code after a call that never returns. A row therefore shows that the
/// site was checked, not that it runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SiteValueFacts(Vec<(HirValueId, ValueBorrowFact)>);

impl SiteValueFacts {
    /// Collect rows that name each value once, in any order.
    pub(crate) fn from_unsorted(mut rows: Vec<(HirValueId, ValueBorrowFact)>) -> Self {
        rows.sort_unstable_by_key(|(id, _)| id.0);
        Self(rows)
    }

    pub(crate) fn get(&self, id: HirValueId) -> Option<&ValueBorrowFact> {
        let row = self.0.binary_search_by_key(&id.0, |(value, _)| value.0);
        row.ok().map(|index| &self.0[index].1)
    }

    #[cfg(any(test, feature = "benchmark_counters", feature = "show_borrow_checker"))]
    pub(crate) fn iter(&self) -> impl Iterator<Item = (HirValueId, &ValueBorrowFact)> {
        self.0.iter().map(|(id, fact)| (*id, fact))
    }

    /// Merge the same site checked under another entry alternative.
    ///
    /// A value with a row on only one side has no transfer proof from the other.
    pub(crate) fn merge_alternative(&mut self, other: Self) {
        let mut other = other.0.into_iter().peekable();
        let own_rows = self.0.len();
        for index in 0..own_rows {
            let id = self.0[index].0;
            while let Some(row) = other.next_if(|(value, _)| value.0 < id.0) {
                self.0.push(row);
            }
            let fact = &mut self.0[index].1;
            match other.next_if(|(value, _)| *value == id) {
                Some((_, alternative)) => fact.merge(alternative),
                None => fact.decline_transfer(),
            }
        }
        self.0.extend(other);
        if self.0.len() == own_rows {
            return;
        }
        for (_, fact) in &mut self.0[own_rows..] {
            fact.decline_transfer();
        }
        self.0.sort_unstable_by_key(|(id, _)| id.0);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ValueBorrowFact {
    pub classification: ValueAccessClassification,
    pub roots: Vec<LocalId>,
    /// Advisory ownership optimisation outcome for this value access.
    ///
    /// This fact never changes the mandatory borrow state. A `Borrow` outcome means that the
    /// checker could not prove a transfer on every relevant path, while `Transfer` records a
    /// proven optional destruction-responsibility handoff for a later lowering stage.
    pub optional_transfer: OptionalTransferStatus,
}

impl ValueBorrowFact {
    /// Merge one site's fact for this value from two entry alternatives.
    fn merge(&mut self, other: Self) {
        self.classification = self.classification.merge(other.classification);
        self.roots.extend(other.roots);
        self.roots.sort_unstable_by_key(|local| local.0);
        self.roots.dedup_by_key(|local| local.0);
        self.optional_transfer = self
            .optional_transfer
            .merge_alternative(other.optional_transfer);
    }

    /// Keep this fact without a transfer proof from another entry alternative.
    fn decline_transfer(&mut self) {
        self.optional_transfer = self
            .optional_transfer
            .merge_alternative(OptionalTransferStatus::NotAttempted);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum OptionalTransferStatus {
    #[default]
    NotAttempted,
    Borrow,
    /// Nothing in this function can observe the value after this use. A value that came from a
    /// parameter also needs the caller to have handed it over, which this site can't see.
    /// A part of a larger value only qualifies when it was built as a separate value. A call
    /// result never qualifies without proof that nothing else holds it.
    Transfer,
}

impl OptionalTransferStatus {
    /// Merge one site's outcome from two entry alternatives.
    ///
    /// A missing transfer attempt is neutral only while collecting one use. Once a use is
    /// complete, `NotAttempted` means that this alternative supplied no transfer proof.
    fn merge_alternative(self, other: Self) -> Self {
        match (self, other) {
            (Self::NotAttempted, Self::NotAttempted) => Self::NotAttempted,
            (Self::Transfer, Self::Transfer) => Self::Transfer,
            _ => Self::Borrow,
        }
    }

    /// Accumulate pieces of evidence for one use; an empty accumulator stays neutral.
    pub(crate) fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::NotAttempted, status) | (status, Self::NotAttempted) => status,
            (Self::Borrow, Self::Borrow) => Self::Borrow,
            (Self::Transfer, Self::Transfer) => Self::Transfer,
            // A conservative fallback wins if one traversal cannot prove the transfer.
            (Self::Borrow, Self::Transfer) | (Self::Transfer, Self::Borrow) => Self::Borrow,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ValueAccessClassification {
    #[default]
    None,
    SharedRead,
    MutableArgument,
    Mixed,
}

impl ValueAccessClassification {
    pub(crate) fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::None, rhs) => rhs,
            (lhs, Self::None) => lhs,
            (Self::SharedRead, Self::SharedRead) => Self::SharedRead,
            (Self::MutableArgument, Self::MutableArgument) => Self::MutableArgument,
            _ => Self::Mixed,
        }
    }
}

#[cfg(any(test, feature = "show_borrow_checker"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BorrowStateSnapshot {
    pub locals: Vec<LocalBorrowSnapshot>,
}

#[cfg(any(test, feature = "show_borrow_checker"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalBorrowSnapshot {
    pub local: LocalId,
    pub mode: LocalMode,
    pub alias_roots: Vec<LocalId>,
    /// Cells a write through this binding targets. Separate from observed value provenance.
    pub write_targets: Vec<LocalId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct LocalMode(u8);

impl LocalMode {
    pub(crate) const UNINIT: Self = Self(0b001);
    pub(crate) const SLOT: Self = Self(0b010);
    pub(crate) const ALIAS: Self = Self(0b100);

    pub(crate) fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub(crate) fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) fn is_definitely_uninit(self) -> bool {
        self.0 == Self::UNINIT.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccessKind {
    Shared,
    Mutable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BorrowDropSiteKind {
    /// Edge leaves current lexical region scope.
    BlockExit,
    /// Function return path.
    Return,
    /// Loop break path.
    Break,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BorrowDropSite {
    /// Control-flow reason this site exists.
    pub kind: BorrowDropSiteKind,
    /// Candidate locals sorted by local id for deterministic lowering.
    pub locals: Vec<LocalId>,
}
