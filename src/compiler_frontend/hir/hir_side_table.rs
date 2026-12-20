//! HIR source-mapping and human-readable-name side tables.
//!
//! This module owns the reversible AST/HIR location mapping and the canonical path identity used
//! by diagnostics, borrow checking, and debug rendering.
//!
//! The HIR side table is a central repository for metadata that doesn't belong directly in the
//! HIR tree (which is meant to be lean and easy to transform). It allows us to:
//! - Map HIR nodes back to their original AST locations for diagnostics.
//! - Track human-readable names for locals, functions, and types.
//! - Intern source locations to save memory and allow O(1) identity checks.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
#[cfg(any(test, feature = "show_hir"))]
use crate::compiler_frontend::datatypes::generic_identity_bridge::display_generic_instantiation_key_with_fork;
use crate::compiler_frontend::datatypes::generic_identity_bridge::{
    GenericInstantiationKey, TypeIdentityKey,
};
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::blocks::{HirBlock, HirLocal};
use crate::compiler_frontend::hir::expressions::HirMapOp;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::ids::{
    BlockId, ChoiceId, FieldId, FunctionId, HirNodeId, HirValueId, LocalId, StructId,
};
use crate::compiler_frontend::hir::statements::{CallOperandKey, CallOperandSiteId, HirStatement};
use crate::compiler_frontend::source::SourceSpan;
#[cfg(any(test, feature = "show_hir"))]
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathIdRemap};
use crate::compiler_frontend::symbols::string_interning::StringIdRemap;
#[cfg(any(test, feature = "show_hir"))]
use crate::compiler_frontend::symbols::string_interning::StringTable;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::fmt::{Display, Formatter, Result as FmtResult};

#[cfg(test)]
const EMPTY_HIR_LOCATIONS: [HirLocation; 0] = [];

// -------------------------
//  ID & Metadata Types
// -------------------------

/// Defines the origin of a local variable, helping diagnostics distinguish between
/// user-defined variables and compiler-generated temporaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum HirLocalOriginKind {
    /// A variable explicitly declared by the user in the source code.
    User,

    /// A temporary variable created by the compiler during lowering (e.g., for complex expressions).
    CompilerTemp,

    /// Private construction membership, initially empty and appended within its proof.
    CompilerFixedConstruction { upper_bound: usize },

    /// A shared construction-operand pin that preserves incoming permission when stored.
    CompilerAggregateOperandPin,

    /// A special mutable argument created for internal bookkeeping.
    CompilerFreshMutableArg,
}

/// Metadata about where a local variable came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct HirLocalOrigin {
    pub kind: HirLocalOriginKind,

    /// Exact source span of the call/expression that triggered a compiler temporary.
    pub call_span: Option<SourceSpan>,

    /// If this is a function argument, its 0-based index.
    pub argument_index: Option<usize>,
}

// -------------------------
//  HIR Location Mapping
// -------------------------

/// Canonical references into the HIR graph for source mapping.
///
/// This enum allows us to use a single side-table key for any kind of HIR construct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum HirLocation {
    Block(BlockId),
    Function(FunctionId),
    Struct(StructId),
    Field(FieldId),
    Local(LocalId),
    Statement(HirNodeId),
    Value(HirValueId),
    Terminator(BlockId),
    Choice(ChoiceId),
}

impl Display for HirLocation {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        match self {
            HirLocation::Block(id) => write!(f, "block({id})"),
            HirLocation::Function(id) => write!(f, "function({id})"),
            HirLocation::Struct(id) => write!(f, "struct({id})"),
            HirLocation::Field(id) => write!(f, "field({id})"),
            HirLocation::Local(id) => write!(f, "local({id})"),
            HirLocation::Statement(id) => write!(f, "statement({id})"),
            HirLocation::Value(id) => write!(f, "value({id})"),
            HirLocation::Terminator(block) => write!(f, "terminator({block})"),
            HirLocation::Choice(id) => write!(f, "choice({})", id.0),
        }
    }
}

impl From<BlockId> for HirLocation {
    fn from(value: BlockId) -> Self {
        HirLocation::Block(value)
    }
}

impl From<FunctionId> for HirLocation {
    fn from(value: FunctionId) -> Self {
        HirLocation::Function(value)
    }
}

impl From<StructId> for HirLocation {
    fn from(value: StructId) -> Self {
        HirLocation::Struct(value)
    }
}

impl From<FieldId> for HirLocation {
    fn from(value: FieldId) -> Self {
        HirLocation::Field(value)
    }
}

impl From<LocalId> for HirLocation {
    fn from(value: LocalId) -> Self {
        HirLocation::Local(value)
    }
}

impl From<HirNodeId> for HirLocation {
    fn from(value: HirNodeId) -> Self {
        HirLocation::Statement(value)
    }
}

impl From<ChoiceId> for HirLocation {
    fn from(value: ChoiceId) -> Self {
        HirLocation::Choice(value)
    }
}

impl From<HirValueId> for HirLocation {
    fn from(value: HirValueId) -> Self {
        HirLocation::Value(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CallOperandCallee {
    Callable(CallTarget),
    Map(HirMapOp),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CallOperandDispatch {
    Statement(HirNodeId),
    Terminator(BlockId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CallOperandSuccessor {
    Jump,
    Then,
    Else,
    InvokeSuccess,
    InvokeFailure,
    MatchArm(u32),
    Break,
    Continue,
    Terminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct CallOperandEdge {
    pub(crate) source: BlockId,
    pub(crate) successor: CallOperandSuccessor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallOperandStageKind {
    Whole,
    ProjectedPin,
    SharedPin,
    Value,
    FreshMutableValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CallOperandStage {
    pub(crate) key: CallOperandKey,
    pub(crate) statement: HirNodeId,
    pub(crate) kind: CallOperandStageKind,
    pub(crate) presentation: HirValueId,
}

#[derive(Debug, Clone)]
pub(crate) struct CallOperandSite {
    pub(crate) owner: FunctionId,
    pub(crate) callee: CallOperandCallee,
    pub(crate) arity: u32,
    pub(crate) dispatch: Option<CallOperandDispatch>,
    authored_slots: Option<Box<[u32]>>,
    stages: Vec<CallOperandStage>,
}

impl CallOperandSite {
    pub(crate) fn authored_slots(&self) -> Option<&[u32]> {
        self.authored_slots.as_deref()
    }

    pub(crate) fn stages(&self) -> impl Iterator<Item = &CallOperandStage> + '_ {
        self.stages.iter()
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct CallOperandSchedule {
    next_site: u32,
    rows: Option<Box<CallOperandRows>>,
}

type CallOperandExit = (CallOperandSuccessor, Box<[CallOperandSiteId]>);

#[derive(Debug, Clone, Default)]
struct CallOperandRows {
    sites: BTreeMap<CallOperandSiteId, CallOperandSite>,
    dispatches: FxHashMap<CallOperandDispatch, CallOperandSiteId>,
    stages: FxHashMap<HirNodeId, (CallOperandSiteId, usize)>,
    exits: FxHashMap<BlockId, Vec<CallOperandExit>>,
    implicit_failure_exits: FxHashMap<HirNodeId, Box<[CallOperandSiteId]>>,
}

impl CallOperandSchedule {
    pub(crate) fn site(&self, id: CallOperandSiteId) -> Option<&CallOperandSite> {
        self.rows.as_ref()?.sites.get(&id)
    }

    pub(crate) fn at_dispatch(&self, dispatch: CallOperandDispatch) -> Option<CallOperandSiteId> {
        self.rows.as_ref()?.dispatches.get(&dispatch).copied()
    }

    pub(crate) fn at_stage(&self, statement: HirNodeId) -> Option<&CallOperandStage> {
        let rows = self.rows.as_ref()?;
        let &(site, index) = rows.stages.get(&statement)?;
        Some(&rows.sites[&site].stages[index])
    }

    pub(crate) fn stage_for_slot(&self, key: CallOperandKey) -> Option<&CallOperandStage> {
        self.site(key.site)?.stages().find(|stage| stage.key == key)
    }

    pub(crate) fn exits(&self, edge: CallOperandEdge) -> &[CallOperandSiteId] {
        self.rows
            .as_ref()
            .and_then(|rows| rows.exits.get(&edge.source))
            .and_then(|edges| {
                edges
                    .iter()
                    .find(|(successor, _)| *successor == edge.successor)
            })
            .map_or(&[], |(_, sites)| sites)
    }

    /// The ordinal identifies the real edge occurrence, not the destination block.
    pub(crate) fn successor_exits(&self, source: BlockId, index: usize) -> &[CallOperandSiteId] {
        self.rows
            .as_ref()
            .and_then(|rows| rows.exits.get(&source))
            .and_then(|edges| {
                edges.iter().find(|(successor, _)| match successor {
                    CallOperandSuccessor::MatchArm(arm) => *arm as usize == index,
                    CallOperandSuccessor::Else | CallOperandSuccessor::InvokeFailure => index == 1,
                    CallOperandSuccessor::Jump
                    | CallOperandSuccessor::Then
                    | CallOperandSuccessor::InvokeSuccess
                    | CallOperandSuccessor::Break
                    | CallOperandSuccessor::Continue => index == 0,
                    CallOperandSuccessor::Terminal => false,
                })
            })
            .map_or(&[], |(_, sites)| sites)
    }

    pub(crate) fn sites(&self) -> impl Iterator<Item = (CallOperandSiteId, &CallOperandSite)> + '_ {
        self.rows
            .iter()
            .flat_map(|rows| rows.sites.iter().map(|(&id, site)| (id, site)))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_none()
    }

    pub(super) fn exit_rows(
        &self,
    ) -> impl Iterator<Item = (CallOperandEdge, &[CallOperandSiteId])> {
        self.rows
            .iter()
            .flat_map(|rows| rows.exits.iter())
            .flat_map(|(&source, edges)| {
                edges.iter().map(move |(successor, sites)| {
                    (
                        CallOperandEdge {
                            source,
                            successor: *successor,
                        },
                        sites.as_ref(),
                    )
                })
            })
    }

    pub(super) fn implicit_failure_exit_rows(
        &self,
    ) -> impl Iterator<Item = (HirNodeId, &[CallOperandSiteId])> {
        self.rows
            .iter()
            .flat_map(|rows| rows.implicit_failure_exits.iter())
            .map(|(&statement, sites)| (statement, sites.as_ref()))
    }

    pub(crate) fn implicit_failure_exits(&self, statement: HirNodeId) -> &[CallOperandSiteId] {
        self.rows
            .as_ref()
            .and_then(|rows| rows.implicit_failure_exits.get(&statement))
            .map_or(&[], Box::as_ref)
    }

    pub(crate) fn insert_site(
        &mut self,
        owner: FunctionId,
        callee: CallOperandCallee,
        arity: u32,
        authored_slots: Option<Box<[u32]>>,
    ) -> Result<CallOperandSiteId, InfrastructureFailure> {
        if let Some(slots) = &authored_slots {
            let mut seen = FxHashSet::default();
            if slots.len() != arity as usize
                || slots
                    .iter()
                    .any(|&slot| slot >= arity || !seen.insert(slot))
                || slots.iter().copied().eq(0..arity)
            {
                return Err(call_operand_error("invalid authored operand permutation"));
            }
        }
        let id = CallOperandSiteId(self.next_site);
        self.next_site = self
            .next_site
            .checked_add(1)
            .ok_or_else(|| call_operand_error("ran out of site coordinates"))?;
        self.rows.get_or_insert_with(Box::default).sites.insert(
            id,
            CallOperandSite {
                owner,
                callee,
                arity,
                dispatch: None,
                authored_slots,
                stages: Vec::new(),
            },
        );
        Ok(id)
    }

    pub(crate) fn insert_stage(
        &mut self,
        stage: CallOperandStage,
    ) -> Result<(), InfrastructureFailure> {
        let rows = self
            .rows
            .as_mut()
            .ok_or_else(|| call_operand_error("unknown stage site"))?;
        let site = rows
            .sites
            .get_mut(&stage.key.site)
            .ok_or_else(|| call_operand_error("unknown stage site"))?;
        if stage.key.abi_slot >= site.arity
            || site.stages().any(|other| other.key == stage.key)
            || rows.stages.contains_key(&stage.statement)
        {
            return Err(call_operand_error("invalid or duplicate stage coordinate"));
        }
        rows.stages
            .insert(stage.statement, (stage.key.site, site.stages.len()));
        site.stages.push(stage);
        Ok(())
    }

    pub(crate) fn set_dispatch(
        &mut self,
        site: CallOperandSiteId,
        at: CallOperandDispatch,
    ) -> Result<(), InfrastructureFailure> {
        let rows = self
            .rows
            .as_mut()
            .ok_or_else(|| call_operand_error("unknown dispatch site"))?;
        let site_row = rows
            .sites
            .get_mut(&site)
            .ok_or_else(|| call_operand_error("unknown dispatch site"))?;
        if site_row.dispatch.is_some() || rows.dispatches.contains_key(&at) {
            return Err(call_operand_error("duplicate dispatch coordinate"));
        }
        site_row.dispatch = Some(at);
        rows.dispatches.insert(at, site);
        Ok(())
    }

    pub(crate) fn set_exits(
        &mut self,
        edge: CallOperandEdge,
        sites: &[CallOperandSiteId],
    ) -> Result<(), InfrastructureFailure> {
        self.check_exits(sites)?;
        if let Some(rows) = self.rows.as_mut() {
            if sites.is_empty() {
                if let Some(edges) = rows.exits.get_mut(&edge.source) {
                    edges.retain(|(successor, _)| *successor != edge.successor);
                    if edges.is_empty() {
                        rows.exits.remove(&edge.source);
                    }
                }
            } else {
                let edges = rows.exits.entry(edge.source).or_default();
                if let Some((_, previous)) = edges
                    .iter_mut()
                    .find(|(successor, _)| *successor == edge.successor)
                {
                    *previous = sites.into();
                } else {
                    edges.push((edge.successor, sites.into()));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn note_implicit_failure_exits(
        &mut self,
        at: HirNodeId,
        sites: &[CallOperandSiteId],
    ) -> Result<(), InfrastructureFailure> {
        self.check_exits(sites)?;
        if let Some(rows) = self.rows.as_mut() {
            if sites.is_empty() {
                rows.implicit_failure_exits.remove(&at);
            } else {
                rows.implicit_failure_exits.insert(at, sites.into());
            }
        }
        Ok(())
    }

    fn check_exits(&self, sites: &[CallOperandSiteId]) -> Result<(), InfrastructureFailure> {
        if sites
            .iter()
            .enumerate()
            .any(|(i, &site)| self.site(site).is_none() || sites[..i].contains(&site))
        {
            return Err(call_operand_error("invalid or duplicate exit site"));
        }
        Ok(())
    }

    pub(crate) fn split_producer(
        &mut self,
        statement: HirNodeId,
        prefix: BlockId,
        success: BlockId,
    ) {
        let Some(rows) = self.rows.as_mut() else {
            return;
        };
        let old_term = CallOperandDispatch::Terminator(prefix);
        let moved_term = CallOperandDispatch::Terminator(success);
        if let Some(site) = rows.dispatches.remove(&old_term) {
            rows.sites.get_mut(&site).unwrap().dispatch = Some(moved_term);
            rows.dispatches.insert(moved_term, site);
        }
        if let Some(site) = rows
            .dispatches
            .remove(&CallOperandDispatch::Statement(statement))
        {
            rows.sites.get_mut(&site).unwrap().dispatch = Some(old_term);
            rows.dispatches.insert(old_term, site);
        }
        if let Some(edges) = rows.exits.remove(&prefix) {
            rows.exits.insert(success, edges);
        }
        if let Some(sites) = rows.implicit_failure_exits.remove(&statement) {
            rows.exits
                .insert(prefix, vec![(CallOperandSuccessor::InvokeFailure, sites)]);
        }
    }

    pub(crate) fn finish_implicit_failure_installation(&mut self) {
        if let Some(rows) = self.rows.as_mut() {
            rows.implicit_failure_exits.clear();
        }
    }

    fn retain_live(
        &mut self,
        live_statements: &FxHashSet<HirNodeId>,
        removed_blocks: &FxHashSet<BlockId>,
    ) {
        let Some(rows) = self.rows.as_mut() else {
            return;
        };
        rows.dispatches.retain(|dispatch, _| match dispatch {
            CallOperandDispatch::Statement(statement) => live_statements.contains(statement),
            CallOperandDispatch::Terminator(block) => !removed_blocks.contains(block),
        });
        rows.stages
            .retain(|statement, _| live_statements.contains(statement));
        for site in rows.sites.values_mut() {
            site.stages
                .retain(|stage| live_statements.contains(&stage.statement));
            for (index, stage) in site.stages.iter().enumerate() {
                rows.stages.get_mut(&stage.statement).unwrap().1 = index;
            }
            site.dispatch = site
                .dispatch
                .filter(|dispatch| rows.dispatches.contains_key(dispatch));
        }
        rows.exits
            .retain(|block, _| !removed_blocks.contains(block));
        rows.implicit_failure_exits
            .retain(|statement, _| live_statements.contains(statement));
        self.prune_sites();
    }

    fn remap_block_ids(&mut self, remap: &FxHashMap<BlockId, BlockId>) {
        let Some(rows) = self.rows.as_mut() else {
            return;
        };
        for site in rows.sites.values_mut() {
            if let Some(CallOperandDispatch::Terminator(block)) = site.dispatch {
                rows.dispatches
                    .remove(&CallOperandDispatch::Terminator(block));
                site.dispatch = remap
                    .get(&block)
                    .copied()
                    .map(CallOperandDispatch::Terminator);
            }
        }
        for (&id, site) in &rows.sites {
            if let Some(dispatch @ CallOperandDispatch::Terminator(_)) = site.dispatch {
                rows.dispatches.insert(dispatch, id);
            }
        }
        rows.exits = std::mem::take(&mut rows.exits)
            .into_iter()
            .filter_map(|(block, edges)| Some((*remap.get(&block)?, edges)))
            .collect();
        self.prune_sites();
    }

    fn prune_sites(&mut self) {
        let rows = self.rows.as_mut().unwrap();
        rows.sites.retain(|_, site| {
            !site.stages.is_empty() || (site.authored_slots.is_some() && site.dispatch.is_some())
        });
        rows.dispatches.retain(|_, id| rows.sites.contains_key(id));
        rows.exits.retain(|_, edges| {
            edges.retain_mut(|(_, sites)| retain_exit_sites(sites, &rows.sites));
            !edges.is_empty()
        });
        rows.implicit_failure_exits
            .retain(|_, sites| retain_exit_sites(sites, &rows.sites));
        if rows.sites.is_empty() {
            self.rows = None;
        }
    }
}

pub(super) fn call_operand_error(message: &str) -> InfrastructureFailure {
    InfrastructureFailure::hir_transformation(format!("Call operand schedule: {message}"))
}

fn retain_exit_sites(
    exits: &mut Box<[CallOperandSiteId]>,
    live: &BTreeMap<CallOperandSiteId, CallOperandSite>,
) -> bool {
    if exits.iter().any(|site| !live.contains_key(site)) {
        *exits = exits
            .iter()
            .copied()
            .filter(|site| live.contains_key(site))
            .collect();
    }
    !exits.is_empty()
}

// -------------------------
//  HIR Side Table
// -------------------------

/// A capture's source projection remains protected even when its HIR value is a scalar.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GuardCapture {
    pub(crate) variant_index: usize,
    pub(crate) field_index: usize,
}

/// A pattern hit protects the selection only while its guard runs. The arm body,
/// next dispatch and enclosing error handlers are outside this set on every exit.
#[derive(Debug, Clone)]
pub(crate) struct GuardSelection {
    pub(crate) scrutinee: HirValueId,
    pub(crate) captures: Box<[GuardCapture]>,
}

/// Side-table for reversible AST <-> HIR source mapping plus human-readable names for HIR IDs.
///
/// Source mapping stores exact `SourceSpan` values directly. HIR IDs are process-local semantic
/// keys; no line/column or path-derived location representation is retained here.
#[derive(Debug, Clone, Default)]
pub(crate) struct HirSideTable {
    /// Maps an AST span to one or more HIR locations that were lowered from it.
    ast_to_hir: FxHashMap<SourceSpan, Vec<HirLocation>>,

    /// Maps a HIR location back to the primary AST span it was lowered from.
    hir_to_ast: FxHashMap<HirLocation, SourceSpan>,

    /// Maps a HIR location to the exact source span used for diagnostics.
    hir_to_source: FxHashMap<HirLocation, SourceSpan>,

    /// Exact spans for authored block terminators. Generated terminators have no entry.
    terminator_spans: FxHashMap<BlockId, SourceSpan>,

    /// Compiler-generated collection operations, separate from authored method calls.
    generated_collection_calls: FxHashSet<HirNodeId>,

    // -------------------------------------------------------------------------
    //  Name side-tables. Store canonical path identity.
    //  Rendering and diagnostics derive leaf names from these.
    // -------------------------------------------------------------------------
    local_names: FxHashMap<LocalId, PathId>,
    local_origins: FxHashMap<LocalId, HirLocalOrigin>,
    guarded_text_iterations: FxHashSet<LocalId>,
    /// Authored place text for call-operand captures, such as `holder.items`. Kept apart from
    /// `local_names`, which also feeds backend identifiers.
    operand_capture_displays: FxHashMap<LocalId, PathId>,
    call_operands: CallOperandSchedule,
    guard_selections: Vec<GuardSelection>,
    /// Nested guards protect all enclosing selections, innermost first.
    guards_by_block: FxHashMap<BlockId, Vec<usize>>,
    function_names: FxHashMap<FunctionId, PathId>,
    struct_names: FxHashMap<StructId, PathId>,
    generic_struct_instances: FxHashMap<StructId, GenericInstantiationKey>,
    field_names: FxHashMap<FieldId, PathId>,
    choice_names: FxHashMap<ChoiceId, PathId>,
    generic_choice_instances: FxHashMap<ChoiceId, GenericInstantiationKey>,
}

impl HirSideTable {
    pub(crate) fn guard_selections_for_block(
        &self,
        block: BlockId,
    ) -> impl Iterator<Item = &GuardSelection> {
        self.guards_by_block
            .get(&block)
            .into_iter()
            .flatten()
            .map(|&index| &self.guard_selections[index])
    }

    /// The producer's success block continues the same expression. The failure
    /// destination keeps only the protections enclosing its own handler.
    pub(super) fn split_guard_block(&mut self, prefix: BlockId, success: BlockId) {
        if let Some(selections) = self.guards_by_block.get(&prefix) {
            self.guards_by_block.insert(success, selections.clone());
        }
    }

    pub(super) fn record_guard_selection(
        &mut self,
        entry: BlockId,
        scrutinee: HirValueId,
        captures: Vec<GuardCapture>,
        continuations: &[HirBlock],
    ) {
        let index = self.guard_selections.len();
        self.guard_selections.push(GuardSelection {
            scrutinee,
            captures: captures.into(),
        });
        for id in std::iter::once(entry).chain(continuations.iter().map(|block| block.id)) {
            self.guards_by_block.entry(id).or_default().push(index);
        }
    }

    pub(crate) fn call_operands(&self) -> &CallOperandSchedule {
        &self.call_operands
    }

    pub(crate) fn call_operands_mut(&mut self) -> &mut CallOperandSchedule {
        &mut self.call_operands
    }

    // -------------------------
    //  Table Management
    // -------------------------

    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.ast_to_hir.clear();
        self.hir_to_ast.clear();
        self.hir_to_source.clear();
        self.local_names.clear();
        self.terminator_spans.clear();
        self.local_origins.clear();
        self.guarded_text_iterations.clear();
        self.generated_collection_calls.clear();
        self.operand_capture_displays.clear();
        self.call_operands.rows = None;
        self.guard_selections.clear();
        self.guards_by_block.clear();
        self.function_names.clear();
        self.struct_names.clear();
        self.generic_struct_instances.clear();
        self.field_names.clear();
        self.choice_names.clear();
        self.generic_choice_instances.clear();
    }

    /// Rewrites block locations after unused scaffolding blocks are removed.
    ///
    /// Locations for removed blocks are dropped. Surviving ids keep their source spans.
    pub(crate) fn remap_block_ids(&mut self, remap: &FxHashMap<BlockId, BlockId>) {
        self.call_operands.remap_block_ids(remap);
        self.guards_by_block = std::mem::take(&mut self.guards_by_block)
            .into_iter()
            .filter_map(|(id, guards)| remap.get(&id).map(|&new_id| (new_id, guards)))
            .collect();
        let remap_location = |location: HirLocation| match location {
            HirLocation::Block(id) => remap.get(&id).copied().map(HirLocation::Block),
            HirLocation::Terminator(id) => remap.get(&id).copied().map(HirLocation::Terminator),
            other => Some(other),
        };
        self.ast_to_hir = std::mem::take(&mut self.ast_to_hir)
            .into_iter()
            .filter_map(|(span, locations)| {
                let locations = locations
                    .into_iter()
                    .filter_map(remap_location)
                    .collect::<Vec<_>>();
                (!locations.is_empty()).then_some((span, locations))
            })
            .collect();
        self.hir_to_ast = std::mem::take(&mut self.hir_to_ast)
            .into_iter()
            .filter_map(|(location, span)| {
                remap_location(location).map(|location| (location, span))
            })
            .collect();
        self.hir_to_source = std::mem::take(&mut self.hir_to_source)
            .into_iter()
            .filter_map(|(location, span)| {
                remap_location(location).map(|location| (location, span))
            })
            .collect();
        self.terminator_spans = std::mem::take(&mut self.terminator_spans)
            .into_iter()
            .filter_map(|(id, span)| remap.get(&id).copied().map(|id| (id, span)))
            .collect();
    }
    /// Drops local and statement source metadata after unreachable HIR blocks are removed.
    pub(crate) fn retain_live_locals_and_statements(
        &mut self,
        live_locals: &FxHashSet<LocalId>,
        live_statements: &FxHashSet<HirNodeId>,
        removed_blocks: &FxHashSet<BlockId>,
    ) {
        self.call_operands
            .retain_live(live_statements, removed_blocks);
        self.guards_by_block
            .retain(|id, _| !removed_blocks.contains(id));
        let is_live = |location: &HirLocation| match location {
            HirLocation::Local(id) => live_locals.contains(id),
            HirLocation::Statement(id) => live_statements.contains(id),
            _ => true,
        };
        self.local_names.retain(|id, _| live_locals.contains(id));
        self.local_origins.retain(|id, _| live_locals.contains(id));
        self.guarded_text_iterations
            .retain(|id| live_locals.contains(id));
        self.generated_collection_calls
            .retain(|id| live_statements.contains(id));
        self.operand_capture_displays
            .retain(|id, _| live_locals.contains(id));
        self.ast_to_hir = std::mem::take(&mut self.ast_to_hir)
            .into_iter()
            .filter_map(|(span, mut locations)| {
                locations.retain(&is_live);
                (!locations.is_empty()).then_some((span, locations))
            })
            .collect();
        self.hir_to_ast.retain(|location, _| is_live(location));
        self.hir_to_source.retain(|location, _| is_live(location));
    }

    /// Remap every path identity retained by HIR side metadata after a module-local path merge.
    pub(crate) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        if remap.is_identity() {
            return;
        }

        for path in self.local_names.values_mut() {
            *path = remap.get(*path);
        }
        for path in self.operand_capture_displays.values_mut() {
            *path = remap.get(*path);
        }
        for path in self.function_names.values_mut() {
            *path = remap.get(*path);
        }
        for path in self.struct_names.values_mut() {
            *path = remap.get(*path);
        }
        for path in self.field_names.values_mut() {
            *path = remap.get(*path);
        }
        for path in self.choice_names.values_mut() {
            *path = remap.get(*path);
        }
        for key in self.generic_struct_instances.values_mut() {
            key.remap_path_ids(remap);
        }
        for key in self.generic_choice_instances.values_mut() {
            key.remap_path_ids(remap);
        }
    }

    /// Remaps string IDs retained by side-table metadata.
    ///
    /// Generic identity keys own both string-backed and path-backed components; only the string
    /// components change during a string-table merge.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        for key in self.generic_struct_instances.values_mut() {
            remap_generic_instantiation_key(key, remap);
        }

        for key in self.generic_choice_instances.values_mut() {
            remap_generic_instantiation_key(key, remap);
        }
    }

    // -------------------------
    //  Structural Mappings
    // -------------------------

    /// Registers a reversible mapping between an AST span and a HIR location.
    #[inline]
    pub(crate) fn map_ast_to_hir(
        &mut self,
        ast_span: Option<SourceSpan>,
        hir_location: HirLocation,
    ) {
        let Some(ast_span) = ast_span else {
            return;
        };

        let entry = self.ast_to_hir.entry(ast_span).or_default();
        if !entry.contains(&hir_location) {
            entry.push(hir_location);
        }

        self.hir_to_ast.insert(hir_location, ast_span);
    }

    /// Registers an exact source span for a HIR location when one exists.
    #[inline]
    pub(crate) fn map_hir_source_span(
        &mut self,
        hir_location: HirLocation,
        hir_source: Option<SourceSpan>,
    ) {
        if let Some(span) = hir_source {
            self.hir_to_source.insert(hir_location, span);
        }
    }

    /// Helper to map a statement's AST and HIR spans.
    pub(crate) fn map_statement(&mut self, ast_span: Option<SourceSpan>, statement: &HirStatement) {
        let hir_location = HirLocation::Statement(statement.id);

        self.map_ast_to_hir(ast_span, hir_location);
        self.map_hir_source_span(hir_location, statement.span);
    }

    /// Helper to map a value's AST span.
    ///
    /// WHY: a value's source span is its `HirExpression.span`; mirroring it here would add a
    /// second owner that every expression writer had to keep in step.
    pub(crate) fn map_value(&mut self, ast_span: Option<SourceSpan>, value_id: HirValueId) {
        self.map_ast_to_hir(ast_span, HirLocation::Value(value_id));
    }

    /// Helper to map a function's AST and HIR spans.
    pub(crate) fn map_function(&mut self, ast_span: Option<SourceSpan>, function: &HirFunction) {
        let hir_location = HirLocation::Function(function.id);

        self.map_ast_to_hir(ast_span, hir_location);
        self.map_hir_source_span(hir_location, ast_span);
    }

    /// Helper to map a block's AST and HIR spans.
    pub(crate) fn map_block(&mut self, ast_span: Option<SourceSpan>, block: &HirBlock) {
        let hir_location = HirLocation::Block(block.id);

        self.map_ast_to_hir(ast_span, hir_location);
        self.map_hir_source_span(hir_location, ast_span);
    }

    /// Helper to map a block terminator's AST and HIR spans.
    pub(crate) fn map_terminator(&mut self, ast_span: Option<SourceSpan>, block_id: BlockId) {
        let hir_location = HirLocation::Terminator(block_id);

        self.map_ast_to_hir(ast_span, hir_location);
        self.map_hir_source_span(hir_location, ast_span);
    }

    /// Stores the exact authored span for a block terminator.
    pub(crate) fn map_terminator_span(&mut self, block_id: BlockId, span: SourceSpan) {
        self.terminator_spans.insert(block_id, span);
    }

    /// Moves one block-terminator location to a rewritten block.
    ///
    /// WHAT: rekeys the exact span, AST->HIR and HIR->source entries from `from` to `to`, each
    ///       independently because generated terminators carry the mapping entries without an
    ///       exact authored span.
    /// WHY: a private-lane split moves the old terminator into its success continuation.
    ///      The location must move with it, and the generated replacement must stay span-free.
    pub(crate) fn move_terminator_location(&mut self, from: BlockId, to: BlockId) {
        if let Some(span) = self.terminator_spans.remove(&from) {
            self.terminator_spans.insert(to, span);
        }

        let from_location = HirLocation::Terminator(from);
        let to_location = HirLocation::Terminator(to);
        if let Some(ast_span) = self.hir_to_ast.remove(&from_location) {
            let locations = self.ast_to_hir.entry(ast_span).or_default();
            locations.retain(|location| *location != from_location);
            if !locations.contains(&to_location) {
                locations.push(to_location);
            }
            self.hir_to_ast.insert(to_location, ast_span);
        }
        if let Some(source_span) = self.hir_to_source.remove(&from_location) {
            self.hir_to_source.insert(to_location, source_span);
        }
    }

    /// Registers the exact source span for a local variable if provided.
    pub(crate) fn map_local_source(&mut self, local: &HirLocal) {
        self.map_hir_source_span(HirLocation::Local(local.id), local.span);
    }

    // -------------------------
    //  Name & Origin Bindings
    // -------------------------

    /// Binds a human-readable name to a local variable.
    #[inline]
    pub(crate) fn bind_local_name(&mut self, local_id: LocalId, name: PathId) {
        self.local_names.insert(local_id, name);
    }

    /// Binds metadata about the origin of a local variable.
    pub(crate) fn bind_local_origin(
        &mut self,
        local_id: LocalId,
        kind: HirLocalOriginKind,
        call_span: Option<SourceSpan>,
        argument_index: Option<usize>,
    ) {
        self.local_origins.insert(
            local_id,
            HirLocalOrigin {
                kind,
                call_span,
                argument_index,
            },
        );
    }

    /// Records the authored place text that diagnostics show for an operand capture.
    pub(crate) fn bind_operand_capture_display(&mut self, local_id: LocalId, display: PathId) {
        self.operand_capture_displays.insert(local_id, display);
    }

    /// Binds a human-readable name to a function.
    #[inline]
    pub(crate) fn bind_function_name(&mut self, function_id: FunctionId, name: PathId) {
        self.function_names.insert(function_id, name);
    }

    /// Binds a human-readable name to a struct.
    #[inline]
    pub(crate) fn bind_struct_name(&mut self, struct_id: StructId, name: PathId) {
        self.struct_names.insert(struct_id, name);
    }

    /// Binds a generic instantiation key to a struct ID.
    #[inline]
    pub(crate) fn bind_generic_struct_instance(
        &mut self,
        struct_id: StructId,
        key: GenericInstantiationKey,
    ) {
        self.generic_struct_instances.insert(struct_id, key);
    }

    /// Binds a human-readable name to a field.
    #[inline]
    pub(crate) fn bind_field_name(&mut self, field_id: FieldId, name: PathId) {
        self.field_names.insert(field_id, name);
    }

    /// Binds a human-readable name to a choice.
    #[inline]
    pub(crate) fn bind_choice_name(&mut self, choice_id: ChoiceId, name: PathId) {
        self.choice_names.insert(choice_id, name);
    }

    /// Binds a generic instantiation key to a choice ID.
    #[inline]
    pub(crate) fn bind_generic_choice_instance(
        &mut self,
        choice_id: ChoiceId,
        key: GenericInstantiationKey,
    ) {
        self.generic_choice_instances.insert(choice_id, key);
    }

    // -------------------------
    //  Metadata Lookups
    // -------------------------

    /// Returns the original AST source span for the given value, if available.
    #[inline]
    pub(crate) fn value_ast_span(&self, value_id: HirValueId) -> Option<SourceSpan> {
        self.ast_span_for_hir(HirLocation::Value(value_id))
    }

    /// Returns all HIR locations associated with the given AST span.
    #[cfg(test)]
    pub(crate) fn hir_locations_for_ast(&self, ast_span: SourceSpan) -> &[HirLocation] {
        self.ast_to_hir
            .get(&ast_span)
            .map(Vec::as_slice)
            .unwrap_or(&EMPTY_HIR_LOCATIONS)
    }

    /// Returns the original AST source span for the given HIR location.
    #[inline]
    pub(crate) fn ast_span_for_hir(&self, hir_location: HirLocation) -> Option<SourceSpan> {
        self.hir_to_ast.get(&hir_location).copied()
    }

    /// Returns the diagnostic source span for the given HIR location.
    #[inline]
    pub(crate) fn hir_source_span_for_hir(&self, hir_location: HirLocation) -> Option<SourceSpan> {
        self.hir_to_source.get(&hir_location).copied()
    }

    /// Returns the exact authored span for a block terminator, if one was recorded.
    #[inline]
    pub(crate) fn terminator_span(&self, block_id: BlockId) -> Option<&SourceSpan> {
        self.terminator_spans.get(&block_id)
    }

    /// The nearest authored span a generated block owns.
    ///
    /// WHAT: the exact terminator span, then the AST span mapped onto the block.
    /// WHY: loop lowering creates guard and commit blocks with no authored statement or
    ///      terminator span. Falling back to the block's mapped AST location attributes their
    ///      generated work to the loop header without inventing a source position.
    pub(crate) fn block_span(&self, block_id: BlockId) -> Option<SourceSpan> {
        self.terminator_span(block_id)
            .copied()
            .or_else(|| self.ast_span_for_hir(HirLocation::Block(block_id)))
    }

    /// Returns the interned path for a local variable.
    #[inline]
    pub(crate) fn local_name_path(&self, local_id: LocalId) -> Option<PathId> {
        self.local_names.get(&local_id).copied()
    }

    /// Returns the diagnostic name path of a local: the authored place text for a call-operand
    /// capture, its declared name otherwise.
    #[inline]
    pub(crate) fn local_display_path(&self, local_id: LocalId) -> Option<PathId> {
        self.operand_capture_displays
            .get(&local_id)
            .or_else(|| self.local_names.get(&local_id))
            .copied()
    }

    /// Returns origin metadata for a local variable.
    #[inline]
    pub(crate) fn local_origin(&self, local_id: LocalId) -> Option<HirLocalOrigin> {
        self.local_origins.get(&local_id).copied()
    }

    /// Returns the origin kind for a local variable.
    #[inline]
    pub(crate) fn local_origin_kind(&self, local_id: LocalId) -> Option<HirLocalOriginKind> {
        self.local_origin(local_id).map(|origin| origin.kind)
    }

    /// Mark the immutable source captured by a loop whose CFG guards every scalar index.
    pub(crate) fn record_guarded_text_iteration(&mut self, source: LocalId) {
        self.guarded_text_iterations.insert(source);
    }

    pub(crate) fn is_guarded_text_iteration(&self, source: LocalId) -> bool {
        self.guarded_text_iterations.contains(&source)
    }

    pub(super) fn record_generated_collection_call(&mut self, statement: HirNodeId) {
        self.generated_collection_calls.insert(statement);
    }

    pub(super) fn is_generated_collection_call(&self, statement: HirNodeId) -> bool {
        self.generated_collection_calls.contains(&statement)
    }

    /// Returns the interned path for a function.
    #[inline]
    pub(crate) fn function_name_path(&self, function_id: FunctionId) -> Option<PathId> {
        self.function_names.get(&function_id).copied()
    }

    #[inline]
    pub(crate) fn struct_name_path(&self, struct_id: StructId) -> Option<PathId> {
        self.struct_names.get(&struct_id).copied()
    }
    #[inline]
    pub(crate) fn field_name_path(&self, field_id: FieldId) -> Option<PathId> {
        self.field_names.get(&field_id).copied()
    }

    #[inline]
    #[cfg(any(test, feature = "show_hir"))]
    pub(crate) fn choice_name_path(&self, choice_id: ChoiceId) -> Option<PathId> {
        self.choice_names.get(&choice_id).copied()
    }

    /// Returns the interned path for a field.
    /// Resolves a choice name to its leaf component.
    #[inline]
    #[cfg(any(test, feature = "show_hir"))]
    pub(crate) fn resolve_choice_name<'a>(
        &self,
        choice_id: ChoiceId,
        path_fork: &PathInternerFork,
        string_table: &'a StringTable,
    ) -> Option<&'a str> {
        self.choice_name_path(choice_id)
            .and_then(|path| path_fork.component(path))
            .map(|component| string_table.resolve(component))
    }

    /// Returns a human-readable display name for a choice, including generic arguments if applicable.
    #[cfg(any(test, feature = "show_hir"))]
    pub(crate) fn display_choice_name(
        &self,
        choice_id: ChoiceId,
        path_fork: &PathInternerFork,
        string_table: &StringTable,
    ) -> Option<String> {
        if let Some(key) = self.generic_choice_instances.get(&choice_id) {
            return Some(display_generic_instantiation_key_with_fork(
                key,
                path_fork,
                string_table,
            ));
        }

        self.resolve_choice_name(choice_id, path_fork, string_table)
            .map(str::to_owned)
    }

    /// Resolves a local variable name to its leaf component.
    #[inline]
    #[cfg(any(test, feature = "show_hir"))]
    pub(crate) fn resolve_local_name<'a>(
        &self,
        local_id: LocalId,
        path_fork: &PathInternerFork,
        string_table: &'a StringTable,
    ) -> Option<&'a str> {
        self.local_name_path(local_id)
            .and_then(|path| path_fork.component(path))
            .map(|component| string_table.resolve(component))
    }

    /// Resolves a function name to its leaf component.
    #[inline]
    #[cfg(any(test, feature = "show_hir"))]
    pub(crate) fn resolve_function_name<'a>(
        &self,
        function_id: FunctionId,
        path_fork: &PathInternerFork,
        string_table: &'a StringTable,
    ) -> Option<&'a str> {
        self.function_name_path(function_id)
            .and_then(|path| path_fork.component(path))
            .map(|component| string_table.resolve(component))
    }

    /// Resolves a struct name to its leaf component.
    #[inline]
    #[cfg(any(test, feature = "show_hir"))]
    pub(crate) fn resolve_struct_name<'a>(
        &self,
        struct_id: StructId,
        path_fork: &PathInternerFork,
        string_table: &'a StringTable,
    ) -> Option<&'a str> {
        self.struct_name_path(struct_id)
            .and_then(|path| path_fork.component(path))
            .map(|component| string_table.resolve(component))
    }

    /// Returns a human-readable display name for a struct, including generic arguments if applicable.
    #[cfg(any(test, feature = "show_hir"))]
    pub(crate) fn display_struct_name(
        &self,
        struct_id: StructId,
        path_fork: &PathInternerFork,
        string_table: &StringTable,
    ) -> Option<String> {
        if let Some(key) = self.generic_struct_instances.get(&struct_id) {
            return Some(display_generic_instantiation_key_with_fork(
                key,
                path_fork,
                string_table,
            ));
        }

        self.resolve_struct_name(struct_id, path_fork, string_table)
            .map(str::to_owned)
    }

    /// Resolves a field name to its leaf component.
    #[inline]
    #[cfg(any(test, feature = "show_hir"))]
    pub(crate) fn resolve_field_name<'a>(
        &self,
        field_id: FieldId,
        path_fork: &PathInternerFork,
        string_table: &'a StringTable,
    ) -> Option<&'a str> {
        self.field_name_path(field_id)
            .and_then(|path| path_fork.component(path))
            .map(|component| string_table.resolve(component))
    }
}

/// Recursively visits string-backed generic identity payloads.
///
/// Path identities themselves are stable `PathId`s and therefore do not participate in string
/// table remapping.
fn remap_generic_instantiation_key(key: &mut GenericInstantiationKey, remap: &StringIdRemap) {
    for argument in &mut key.arguments {
        remap_type_identity_key(argument, remap);
    }
}

/// Recursively visits string-backed generic identity payloads.
fn remap_type_identity_key(key: &mut TypeIdentityKey, remap: &StringIdRemap) {
    match key {
        TypeIdentityKey::Nominal(_) => {}
        TypeIdentityKey::Collection { element: inner, .. } | TypeIdentityKey::Option(inner) => {
            remap_type_identity_key(inner, remap)
        }
        TypeIdentityKey::Map { key, value } => {
            remap_type_identity_key(key, remap);
            remap_type_identity_key(value, remap);
        }

        TypeIdentityKey::GenericInstance(instance) => {
            remap_generic_instantiation_key(instance, remap);
        }

        TypeIdentityKey::Builtin(_) | TypeIdentityKey::External(_) => {}
    }
}
