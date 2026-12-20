//! Validated-HIR to normalized BorrowProblem extraction.
//!
//! WHAT: owns the one function-local traversal that linearises HIR evaluation into normalized
//! points, places, origins, accesses, calls and control-flow events.
//! WHY: Boracle consumes one explicit problem and must not rediscover HIR meaning in its solver.
//!
//! This builder is deliberately not called by the alpha checker. Its inputs are validated HIR
//! plus existing call summaries and external access metadata; it does not parse source, mutate
//! HIR, or decide borrow legality, last use, lifetime topology or backend ownership.

use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalPackageRegistry};
use crate::compiler_frontend::hir::blocks::{HirBlock, HirLocal};
use crate::compiler_frontend::hir::expression_store::HirProjection;
use crate::compiler_frontend::hir::expressions::{
    HirExpressionKind, HirMapOp, HirVariantCarrier, ValueKind,
};
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandDispatch, CallOperandStage, CallOperandStageKind, HirLocalOriginKind,
};
use crate::compiler_frontend::hir::ids::{BlockId as HirBlockId, FunctionId, HirValueId, LocalId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::patterns::{HirMatchArm, HirPattern};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{
    CallOperandSiteId, HirLocalDestination, HirStatement, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::hir::utils::{
    collect_reachable_blocks, for_each_terminator_target, terminator_targets,
};
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use rustc_hash::FxHashMap;
use std::collections::{BTreeMap, BTreeSet};

use super::bindings::Binding;
use super::control_flow::{CfgBlock, CfgEdge, ProgramPoint};
use super::events::{
    AccessKind, AggregateField, BindingDestination, Call, CallArgument, CallEffect, CallResult,
    Event, EventKind, EventSource, JumpArgument, KillReason, Loan, TerminatorEventKind, Use,
    UseKind,
};
use super::ids::{BindingId, BlockId, CallId, EventId, LoanId, PlaceId, PointId, ValueOriginId};
use super::origins::{CallResultProvenance, CallResultUnknownReason, OriginKind, ValueOrigin};
use super::places::{Place, ProjectionElem};
use super::{BorrowProblem, BorrowProblemParts};

#[path = "call_effects.rs"]
mod call_effects;

#[derive(Debug)]
pub(crate) enum ProblemExtractionError {
    Infrastructure(InfrastructureFailure),
    UnsupportedCallOperandScope { site: CallOperandSiteId },
}

impl From<InfrastructureFailure> for ProblemExtractionError {
    fn from(failure: InfrastructureFailure) -> Self {
        Self::Infrastructure(failure)
    }
}

/// Build one normalized problem for one validated HIR function.
pub(crate) fn from_hir(
    module: &HirModule,
    function: &HirFunction,
    local_summaries: Option<&FxHashMap<FunctionId, PublicCallSummary>>,
    external_registry: Option<&ExternalPackageRegistry>,
    type_environment: Option<&TypeEnvironment>,
) -> Result<BorrowProblem, ProblemExtractionError> {
    let builder = FunctionProblemBuilder::new(
        module,
        function,
        local_summaries,
        external_registry,
        type_environment,
    )?;
    builder.build()
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PlaceKey {
    root: BindingId,
    projections: Vec<ProjectionElem>,
}

#[derive(Debug, Clone, Copy)]
struct ValueRef {
    place: Option<PlaceId>,
}

struct PendingCall {
    id: CallId,
    arguments: Vec<Option<CallArgument>>,
    accesses: Vec<AccessKind>,
    provenance: CallResultProvenance,
}

struct MapCallOperands<'a> {
    op: HirMapOp,
    receiver: HirValueId,
    args: &'a [HirValueId],
}

struct FunctionProblemBuilder<'a> {
    module: &'a HirModule,
    function: &'a HirFunction,
    local_summaries: Option<&'a FxHashMap<FunctionId, PublicCallSummary>>,
    external_registry: Option<&'a ExternalPackageRegistry>,
    type_environment: Option<&'a TypeEnvironment>,
    block_by_id: BTreeMap<u32, &'a HirBlock>,
    reachable_blocks: Vec<HirBlockId>,
    problem_block_by_hir: BTreeMap<u32, BlockId>,
    binding_by_local: BTreeMap<u32, BindingId>,
    synthetic_binding_by_value: BTreeMap<u32, BindingId>,
    lowering_call_operand: bool,
    bindings: Vec<Binding>,
    place_by_key: BTreeMap<PlaceKey, PlaceId>,
    places: Vec<Place>,
    origins: Vec<ValueOrigin>,
    unknown_origin: Option<ValueOriginId>,
    calls: Vec<Call>,
    pending_calls: BTreeMap<CallOperandSiteId, PendingCall>,
    uses: Vec<Use>,
    loans: Vec<Loan>,
    events: Vec<Event>,
    points: Vec<ProgramPoint>,
    blocks: Vec<CfgBlock>,
    edges: Vec<CfgEdge>,
    exits: Vec<BlockId>,
    current_problem_block: Option<BlockId>,
    next_problem_block_id: u32,
    /// Explicit stack of expression frames, reused by every expression walk.
    expression_frames: Vec<LowerFrame>,
    /// Shared stack of aggregate fields. Each aggregate frame owns the tail from its `field_base`.
    aggregate_fields: Vec<AggregateField>,
}

#[derive(Clone, Copy)]
enum ExpressionPlan {
    Load(HirPlace),
    Copy(HirPlace),
    Literal,
    CollectionCapacityErasure(HirValueId),
    VariantPayloadGet {
        source: HirValueId,
        variant_index: usize,
        field_index: usize,
    },
    Aggregate,
    Other,
}

/// One pending expression on the explicit lowering stack.
///
/// WHAT: records what an expression needs in order to resume after one child has been lowered.
/// WHY: nested HIR can be deeper than the native stack, so this state lives on the heap.
#[derive(Clone, Copy)]
struct LowerFrame {
    expression_id: HirValueId,
    /// Source for this expression's own events, and the fallback for its children.
    source: EventSource,
    state: FrameState,
    /// Next child index for operations and aggregates, or next projection index for places.
    cursor: u32,
    /// Set while the child requested by the last step is still owed to this frame.
    awaiting: bool,
}

#[derive(Clone, Copy)]
enum FrameState {
    /// Operation children, then a fresh write, projection or forwarded value.
    Children,
    /// A load or copy walking its projections, holding the place reached so far.
    Place(PlaceId),
    /// An aggregate, with its destination and the start of its fields on the shared stack.
    Aggregate {
        target: BindingDestination,
        field_base: u32,
    },
}

/// What a frame does on one step: request another child, or hand its value to the parent.
enum Advance {
    Child {
        expression_id: HirValueId,
        source: EventSource,
    },
    Finished(ValueRef),
}

/// One HIR place projection after resolution. Fixed indices resolve at once.
enum PlaceProjectionStep {
    Resolved(ProjectionElem),
    NeedsIndex(HirValueId),
}

impl<'a> FunctionProblemBuilder<'a> {
    fn new(
        module: &'a HirModule,
        function: &'a HirFunction,
        local_summaries: Option<&'a FxHashMap<FunctionId, PublicCallSummary>>,
        external_registry: Option<&'a ExternalPackageRegistry>,
        type_environment: Option<&'a TypeEnvironment>,
    ) -> Result<Self, InfrastructureFailure> {
        let mut block_by_id = BTreeMap::new();
        for block in &module.blocks {
            if block_by_id.insert(block.id.0, block).is_some() {
                return Err(internal_failure(format!(
                    "Boracle problem extraction found duplicate HIR block {:?}",
                    block.id
                )));
            }
        }
        if !block_by_id.contains_key(&function.entry.0) {
            return Err(internal_failure(format!(
                "Boracle problem extraction cannot find function entry block {:?}",
                function.entry
            )));
        }

        let reachable_blocks = collect_reachable_blocks(function.entry, |block_id, visit| {
            let block = block_by_id.get(&block_id.0).ok_or_else(|| {
                internal_failure(format!(
                    "Boracle problem extraction reached missing HIR block {:?}",
                    block_id
                ))
            })?;
            for_each_terminator_target(&block.terminator, visit);
            Ok::<_, InfrastructureFailure>(())
        })?;

        let mut builder = Self {
            module,
            function,
            local_summaries,
            external_registry,
            type_environment,
            block_by_id,
            reachable_blocks,
            problem_block_by_hir: BTreeMap::new(),
            binding_by_local: BTreeMap::new(),
            synthetic_binding_by_value: BTreeMap::new(),
            lowering_call_operand: false,
            bindings: Vec::new(),
            place_by_key: BTreeMap::new(),
            places: Vec::new(),
            origins: Vec::new(),
            unknown_origin: None,
            calls: Vec::new(),
            pending_calls: BTreeMap::new(),
            uses: Vec::new(),
            loans: Vec::new(),
            events: Vec::new(),
            points: Vec::new(),
            blocks: Vec::new(),
            edges: Vec::new(),
            exits: Vec::new(),
            current_problem_block: None,
            next_problem_block_id: 0,
            expression_frames: Vec::new(),
            aggregate_fields: Vec::new(),
        };
        builder.assign_problem_block_ids()?;
        builder.collect_bindings()?;
        builder.collect_capture_subjects()?;
        Ok(builder)
    }

    fn build(mut self) -> Result<BorrowProblem, ProblemExtractionError> {
        for hir_block_id in self.reachable_blocks.clone() {
            self.build_block(hir_block_id)?;
        }

        self.blocks.sort_by_key(|block| block.id);

        let entry = self.problem_block(self.function.entry)?;
        let mut problem_exits = self.exits.clone();
        problem_exits.sort_by_key(|block| block.raw());
        problem_exits.dedup();

        let problem = BorrowProblem::new(BorrowProblemParts {
            bindings: self.bindings,
            points: self.points,
            blocks: self.blocks,
            edges: self.edges,
            entry,
            exits: problem_exits,
            places: self.places,
            origins: self.origins,
            loans: self.loans,
            uses: self.uses,
            calls: self.calls,
            events: self.events,
        })?;

        Ok(problem)
    }

    fn assign_problem_block_ids(&mut self) -> Result<(), InfrastructureFailure> {
        for (index, hir_block) in self.reachable_blocks.iter().enumerate() {
            let id = dense_id(index, "normalized CFG block")?;
            self.problem_block_by_hir.insert(hir_block.0, id);
        }
        self.next_problem_block_id =
            dense_u32(self.reachable_blocks.len(), "normalized CFG block")?;
        Ok(())
    }

    fn collect_bindings(&mut self) -> Result<(), InfrastructureFailure> {
        let mut locals = BTreeMap::<u32, HirLocal>::new();
        for block_id in self.reachable_blocks.clone() {
            let block = self.hir_block(block_id)?.clone();
            for local in block.locals {
                let local_id = local.id;
                if locals.insert(local_id.0, local).is_some() {
                    return Err(internal_failure(format!(
                        "Boracle problem extraction found duplicate HIR local {:?}",
                        local_id
                    )));
                }
            }
        }

        for parameter in &self.function.params {
            if !locals.contains_key(&parameter.0) {
                return Err(internal_failure(format!(
                    "Boracle problem extraction cannot map parameter local {:?}",
                    parameter
                )));
            }
        }

        for (index, (local_id, local)) in locals.into_iter().enumerate() {
            let binding_id = BindingId::new(dense_u32(index, "normalized binding")?);
            self.binding_by_local.insert(local_id, binding_id);
            self.bindings.push(Binding::new(
                binding_id,
                Some(local.id),
                Some(local.region),
                local.mutable,
                matches!(
                    self.module.side_table.local_origin_kind(local.id),
                    Some(
                        HirLocalOriginKind::CompilerTemp
                            | HirLocalOriginKind::CompilerFreshMutableArg
                            | HirLocalOriginKind::CompilerFixedConstruction { .. }
                    )
                ),
                EventSource {
                    hir_node: None,
                    span: local.span,
                },
            ));
        }
        Ok(())
    }

    fn collect_capture_subjects(&mut self) -> Result<(), InfrastructureFailure> {
        for binding_index in 0..self.bindings.len() {
            let Some(local) = self.bindings[binding_index].hir_local else {
                continue;
            };
            let Some(subject) = self.module.side_table.pattern_capture_subject(local) else {
                continue;
            };
            let mut place = self.local_place(subject.root, &EventSource::none())?;
            let module = self.module;
            for projection in module.expressions.projections(subject.projections) {
                let projection = match self.resolve_place_projection(projection) {
                    PlaceProjectionStep::Resolved(projection) => projection,
                    PlaceProjectionStep::NeedsIndex(_) => ProjectionElem::DynamicIndex,
                };
                place = self.project_place(place, projection)?;
            }
            self.bindings[binding_index].pattern_capture_subject = Some(place);
        }
        Ok(())
    }

    fn build_block(&mut self, hir_block_id: HirBlockId) -> Result<(), ProblemExtractionError> {
        let block = self.hir_block(hir_block_id)?.clone();
        let problem_block_id = self.problem_block(hir_block_id)?;
        self.current_problem_block = Some(problem_block_id);
        let block_source = self.block_source(hir_block_id);
        let entry = self.new_point(problem_block_id, block_source);
        let mut event_ids = Vec::new();

        if hir_block_id == self.function.entry {
            self.emit_parameter_origins(&mut event_ids)?;
        }

        let selection_loans =
            self.begin_guard_selections(hir_block_id, &block_source, &mut event_ids)?;
        for statement in &block.statements {
            self.lower_statement(statement, &block, &mut event_ids)?;
        }

        let mut successors = terminator_targets(&block.terminator);
        successors.sort_by_key(|successor| successor.0);
        successors.dedup();
        // A terminator's operands are evaluated while the block's bindings are still live, so the
        // return value is read before scope retirement and the terminator event stays last.
        let terminator_source = match &block.terminator {
            HirTerminator::Invoke { id, span, .. } => EventSource {
                hir_node: Some(*id),
                span: *span,
            },
            _ => self.terminator_source(hir_block_id),
        };
        let mut selection_loans = selection_loans;
        let kind = self.lower_terminator_kind(
            &block.terminator,
            hir_block_id,
            &terminator_source,
            &mut event_ids,
        )?;
        if let Some((&site, _)) = self.pending_calls.first_key_value() {
            return Err(ProblemExtractionError::UnsupportedCallOperandScope { site });
        }
        // A jump's argument reads and destination writes are one atomic sequence. Keep
        // its selections live through the transfer and finish them on the outgoing edge.
        if !matches!(&block.terminator, HirTerminator::Jump { .. }) {
            self.finish_guard_selections(selection_loans.take(), &block_source, &mut event_ids)?;
        }
        if successors.is_empty() {
            self.emit_scope_exit_events(&block, &mut event_ids, &block_source);
        }
        self.emit_event(
            &mut event_ids,
            terminator_source,
            EventKind::Terminator { kind },
        );

        let exit = self.new_point(problem_block_id, block_source);
        self.blocks
            .push(CfgBlock::new(problem_block_id, entry, exit, event_ids));

        if successors.is_empty() {
            self.exits.push(problem_block_id);
        }
        if let HirTerminator::Invoke {
            success, failure, ..
        } = &block.terminator
        {
            let mut targets = Vec::with_capacity(2);
            for (successor, succeeded) in [(*success, true), (*failure, false)] {
                let original_to = self.problem_block(successor)?;
                let bindings = self.scope_exit_bindings(&block, successor)?;
                let edge_block = self.new_invoke_edge_block(
                    &block.terminator,
                    hir_block_id,
                    succeeded,
                    bindings,
                    original_to,
                    terminator_source,
                )?;
                self.edges.push(CfgEdge::new(problem_block_id, edge_block));
                self.edges.push(CfgEdge::new(edge_block, original_to));
                targets.push(edge_block);
            }
            let terminator = self
                .blocks
                .iter()
                .find(|candidate| candidate.id == problem_block_id)
                .and_then(|candidate| candidate.events.last())
                .copied()
                .ok_or_else(|| internal_failure("Invoke block has no normalized terminator"))?;
            self.events[terminator.index()].kind = EventKind::Terminator {
                kind: TerminatorEventKind::Branch {
                    targets: targets.into_boxed_slice(),
                },
            };
            return Ok(());
        }
        let mut target_blocks = BTreeMap::new();
        for successor in successors {
            let from = problem_block_id;
            let original_to = self.problem_block(successor)?;
            let bindings = self.scope_exit_bindings(&block, successor)?;
            let to = if bindings.is_empty() && selection_loans.is_none() {
                original_to
            } else {
                let edge_block = self.new_edge_block(
                    bindings,
                    original_to,
                    block_source,
                    selection_loans.take(),
                )?;
                self.edges.push(CfgEdge::new(edge_block, original_to));
                edge_block
            };
            target_blocks.insert(original_to, to);
            if !self
                .edges
                .iter()
                .any(|edge| edge.from == from && edge.to == to)
            {
                self.edges.push(CfgEdge::new(from, to));
            }
        }
        if !target_blocks.is_empty() {
            self.remap_terminator_targets(problem_block_id, &target_blocks)?;
        }

        Ok(())
    }

    /// Each guard block has an independent validity interval, including its terminator operands.
    fn begin_guard_selections(
        &mut self,
        block: HirBlockId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<Option<(PlaceId, Vec<LoanId>)>, InfrastructureFailure> {
        let selections: Vec<_> = self
            .module
            .side_table
            .guard_selections_for_block(block)
            .cloned()
            .collect();
        let mut places = Vec::new();
        let module = self.module;
        for selection in selections {
            let HirExpressionKind::Load(subject) =
                &module.expressions.expression(selection.scrutinee).kind
            else {
                continue;
            };
            if !selection.protects_tag && selection.captures.is_empty() {
                continue;
            }
            let mut place = self.local_place(subject.root, source)?;
            places.push(self.project_place(place, ProjectionElem::Selection)?);
            for projection in module.expressions.projections(subject.projections) {
                let projection = match self.resolve_place_projection(projection) {
                    PlaceProjectionStep::Resolved(projection) => projection,
                    PlaceProjectionStep::NeedsIndex(_) => ProjectionElem::DynamicIndex,
                };
                place = self.project_place(place, projection)?;
                places.push(self.project_place(place, ProjectionElem::Selection)?);
            }
            if selection.protects_tag {
                places.push(self.project_place(place, ProjectionElem::Discriminant)?);
            }
            for capture in &selection.captures {
                let projection = match self.resolve_place_projection(&capture.projection) {
                    PlaceProjectionStep::Resolved(projection) => projection,
                    PlaceProjectionStep::NeedsIndex(_) => ProjectionElem::DynamicIndex,
                };
                places.push(self.project_place(place, projection)?);
            }
        }
        if places.is_empty() {
            return Ok(None);
        }

        // A separate holder observes the validity obligation, not the protected source.
        let binding = BindingId::new(dense_u32(self.bindings.len(), "selection holder")?);
        self.bindings
            .push(Binding::new(binding, None, None, false, false, *source));
        let holder = self.intern_place(binding, Vec::new())?;
        let origin = self.new_fresh_origin();
        self.emit_event(
            event_ids,
            *source,
            EventKind::Fresh {
                destination: BindingDestination::Define(holder),
                origin,
            },
        );

        let mut ids = Vec::with_capacity(places.len());
        for place in places {
            let id = LoanId::new(dense_u32(self.loans.len(), "selection loan")?);
            let event = self.emit_event(event_ids, *source, EventKind::LoanIssue { loan: id });
            self.loans.push(Loan {
                id,
                kind: AccessKind::Shared,
                issued_at: self.events[event.index()].point,
                place,
                origins: Box::new([]),
                holders: vec![holder].into_boxed_slice(),
                uses: Box::new([]),
                kills: Box::new([]),
            });
            ids.push(id);
        }
        Ok(Some((holder, ids)))
    }

    fn finish_guard_selections(
        &mut self,
        selections: Option<(PlaceId, Vec<LoanId>)>,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let Some((holder, loans)) = selections else {
            return Ok(());
        };
        let use_id = self.next_use_id()?;
        self.emit_access(holder, UseKind::SelectionObservation, source, event_ids)?;
        for loan in loans {
            self.loans[loan.index()].uses = vec![use_id].into_boxed_slice();
            let event = self.emit_event(
                event_ids,
                *source,
                EventKind::LoanKill {
                    loan,
                    reason: KillReason::FinalUse,
                },
            );
            self.loans[loan.index()].kills =
                vec![self.events[event.index()].point].into_boxed_slice();
        }
        Ok(())
    }

    fn emit_parameter_origins(
        &mut self,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        for (index, local) in self.function.params.iter().copied().enumerate() {
            let binding = self.binding_for_local(local)?;
            let source = self
                .bindings
                .get(binding.index())
                .map(|binding| binding.source)
                .unwrap_or_else(EventSource::none);
            let place = self.local_place(local, &source)?;
            let origin = self.new_origin(OriginKind::Parameter {
                index: u32::try_from(index).map_err(|_| {
                    internal_failure("Boracle parameter origin index exceeds u32::MAX")
                })?,
            });
            self.emit_event(
                event_ids,
                source,
                EventKind::Fresh {
                    destination: BindingDestination::Define(place),
                    origin,
                },
            );
        }
        Ok(())
    }

    fn lower_statement(
        &mut self,
        statement: &HirStatement,
        block: &HirBlock,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), ProblemExtractionError> {
        let source = EventSource {
            hir_node: Some(statement.id),
            span: statement.span,
        };
        let dispatch = CallOperandDispatch::Statement(statement.id);
        let schedule = self.module.side_table.call_operands();
        if let Some(&site) = schedule
            .implicit_failure_exits(statement.id)
            .iter()
            .find(|&site| self.pending_calls.contains_key(site))
        {
            return Err(ProblemExtractionError::UnsupportedCallOperandScope { site });
        }
        let stage = schedule.at_stage(statement.id).copied();
        if let Some(stage) = stage
            && let HirStatementKind::Write { value, .. } = &statement.kind
        {
            // A flat argument row can hold one target, not independently borrowed children.
            let packed = match stage.kind {
                CallOperandStageKind::SharedPin => !matches!(
                    self.expression_plan(stage.presentation),
                    ExpressionPlan::Load(_)
                ),
                CallOperandStageKind::Value | CallOperandStageKind::FreshMutableValue => {
                    self.aggregate_operand_borrows_children(*value)
                }
                CallOperandStageKind::Whole | CallOperandStageKind::ProjectedPin => false,
            };
            if packed {
                return Err(ProblemExtractionError::UnsupportedCallOperandScope {
                    site: stage.key.site,
                });
            }
        }
        match &statement.kind {
            HirStatementKind::Write { target, value } => {
                let destination = match target {
                    HirWriteTarget::DefineLocal(local) => {
                        BindingDestination::Define(self.local_place(*local, &source)?)
                    }
                    HirWriteTarget::AssignPlace(place) => {
                        BindingDestination::Update(self.lower_place(place, &source, event_ids)?)
                    }
                };
                if stage.is_some_and(|stage| stage.kind == CallOperandStageKind::ProjectedPin) {
                    let ExpressionPlan::Load(place) = self.expression_plan(*value) else {
                        return Err(
                            internal_failure("projected operand pin must load a place").into()
                        );
                    };
                    let place = self.lower_place(&place, &source, event_ids)?;
                    self.emit_alias_write(destination, place, &source, event_ids)?;
                } else {
                    self.lower_assignment(destination, *value, &source, event_ids)?;
                }
            }
            HirStatementKind::Call {
                target,
                args,
                results,
            } => {
                let args = self.module.expressions.values(*args);
                self.lower_call(dispatch, target, args, results, &source, event_ids)?;
            }
            HirStatementKind::Expr(expression)
            | HirStatementKind::PushRuntimeFragment {
                value: expression, ..
            } => {
                self.lower_expression(*expression, &source, event_ids)?;
            }
            HirStatementKind::MapOp {
                op,
                receiver,
                args,
                result,
            } => {
                self.lower_map_call(
                    dispatch,
                    MapCallOperands {
                        op: *op,
                        receiver: *receiver,
                        args: self.module.expressions.values(*args),
                    },
                    *result,
                    &source,
                    event_ids,
                )?;
            }
            HirStatementKind::FormatFloat {
                source: value,
                result,
                ..
            }
            | HirStatementKind::ValidateFloat {
                source: value,
                result,
                ..
            }
            | HirStatementKind::FastStoreConversion {
                source: value,
                result,
                ..
            } => {
                let target = Some(binding_destination(
                    *result,
                    self.local_place(result.local(), &source)?,
                ));
                self.lower_fresh_value(target, *value, &source, event_ids)?;
            }
            HirStatementKind::NumericOp {
                operands, result, ..
            } => {
                self.lower_numeric_operands(operands, &source, event_ids)?;
                let target =
                    binding_destination(*result, self.local_place(result.local(), &source)?);
                self.emit_fresh_write(target, &source, event_ids)?;
            }
            HirStatementKind::LoopStepFailure { result, .. } => {
                let target =
                    binding_destination(*result, self.local_place(result.local(), &source)?);
                self.emit_fresh_write(target, &source, event_ids)?;
            }
            HirStatementKind::RangeCandidate {
                current,
                step,
                end,
                candidate_result,
                in_range_result,
                ..
            } => {
                self.lower_expression(*current, &source, event_ids)?;
                self.lower_expression(*step, &source, event_ids)?;
                self.lower_expression(*end, &source, event_ids)?;

                let candidate_target = binding_destination(
                    *candidate_result,
                    self.local_place(candidate_result.local(), &source)?,
                );
                self.emit_fresh_write(candidate_target, &source, event_ids)?;
                let in_range_target = binding_destination(
                    *in_range_result,
                    self.local_place(in_range_result.local(), &source)?,
                );
                self.emit_fresh_write(in_range_target, &source, event_ids)?;
            }
            HirStatementKind::ReserveCallOperand { .. } => {}
        }
        if let Some(stage) = stage {
            self.lower_staged_call_argument(stage, block, &source, event_ids)?;
        }
        Ok(())
    }

    fn aggregate_operand_borrows_children(&self, root: HirValueId) -> bool {
        if !matches!(self.expression_plan(root), ExpressionPlan::Aggregate) {
            return false;
        }
        let mut values = vec![root];
        while let Some(value) = values.pop() {
            match self.expression_plan(value) {
                ExpressionPlan::Aggregate => {
                    values.extend((0..).map_while(|index| self.expression_child(value, index)));
                }
                ExpressionPlan::CollectionCapacityErasure(source) => values.push(source),
                ExpressionPlan::Load(_) | ExpressionPlan::VariantPayloadGet { .. } => return true,
                ExpressionPlan::Copy(_) | ExpressionPlan::Literal | ExpressionPlan::Other => {}
            }
        }
        false
    }

    fn lower_load_assignment(
        &mut self,
        target: BindingDestination,
        place: &HirPlace,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let source_place = self.lower_place(place, source, event_ids)?;
        self.emit_read(source_place, source, event_ids)?;
        let is_exact_root_self_update = matches!(
            target,
            BindingDestination::Update(destination) if destination == source_place
        ) && self
            .places
            .get(source_place.index())
            .is_some_and(|place| place.projections.is_empty());

        if is_exact_root_self_update {
            // Re-reading the same root preserves its current binding generation and capabilities.
            self.emit_access_with_definition(source_place, UseKind::Write, source, event_ids, false)
        } else {
            self.emit_alias_write(target, source_place, source, event_ids)
        }
    }

    fn lower_assignment(
        &mut self,
        target: BindingDestination,
        expression_id: HirValueId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        match self.expression_plan(expression_id) {
            ExpressionPlan::Load(place)
                if self.module.expressions.expression(expression_id).value_kind
                    == ValueKind::Place =>
            {
                self.lower_load_assignment(target, &place, source, event_ids)?;
            }
            ExpressionPlan::Load(place)
                if self.module.expressions.expression(expression_id).value_kind
                    == ValueKind::RValue =>
            {
                let source_place = self.lower_place(&place, source, event_ids)?;
                self.emit_read(source_place, source, event_ids)?;
                self.emit_rebind_write(
                    target,
                    super::events::RebindValue::AliasFromPlace(source_place),
                    source,
                    event_ids,
                )?;
            }
            ExpressionPlan::Load(_) => self.emit_fresh_write(target, source, event_ids)?,
            ExpressionPlan::Copy(place) => {
                let source_place = self.lower_place(&place, source, event_ids)?;
                self.emit_read(source_place, source, event_ids)?;
                let origin = self.new_copy_origin();
                self.emit_binding_write(target, source, event_ids)?;
                self.emit_event(
                    event_ids,
                    *source,
                    EventKind::Copy {
                        source: source_place,
                        destination: target,
                        origin,
                    },
                );
            }
            ExpressionPlan::CollectionCapacityErasure(value) => {
                let source_place = self
                    .lower_expression(value, source, event_ids)?
                    .place
                    .ok_or_else(|| {
                        internal_failure("Folded collection view has no source place")
                    })?;
                self.emit_rebind_write(
                    target,
                    super::events::RebindValue::AliasFromPlace(source_place),
                    source,
                    event_ids,
                )?;
            }
            ExpressionPlan::VariantPayloadGet {
                source: value,
                variant_index,
                field_index,
            } => {
                let value_ref = self.lower_expression(value, source, event_ids)?;
                self.emit_projection_write(
                    target,
                    value_ref,
                    ProjectionElem::Payload {
                        variant: variant_index as u32,
                        field: field_index as u32,
                    },
                    source,
                    event_ids,
                )?;
            }
            ExpressionPlan::Aggregate => {
                self.lower_aggregate_into(target, expression_id, source, event_ids)?;
            }
            ExpressionPlan::Literal | ExpressionPlan::Other => {
                self.lower_fresh_value(Some(target), expression_id, source, event_ids)?;
            }
        }
        Ok(())
    }

    fn lower_fresh_value(
        &mut self,
        target: Option<BindingDestination>,
        expression_id: HirValueId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let Some(target) = target else {
            let _ = self.lower_expression(expression_id, source, event_ids)?;
            return Ok(());
        };
        if matches!(
            self.expression_plan(expression_id),
            ExpressionPlan::Aggregate
        ) {
            return self.lower_aggregate_into(target, expression_id, source, event_ids);
        }
        match self.expression_plan(expression_id) {
            ExpressionPlan::Load(_) | ExpressionPlan::Copy(_) => {
                let _ = self.lower_expression(expression_id, source, event_ids)?;
            }
            _ => {
                self.lower_expression_children(expression_id, source, event_ids)?;
            }
        }
        let origin = self.new_fresh_origin();
        self.emit_binding_write(target, source, event_ids)?;
        self.emit_event(
            event_ids,
            *source,
            EventKind::Fresh {
                destination: target,
                origin,
            },
        );
        Ok(())
    }

    /// Lowers an aggregate into an existing binding destination.
    ///
    /// Pushes one aggregate frame with the caller's destination and source, then runs it. The
    /// fields are collected by the same frame logic as nested aggregates, so only one copy exists.
    fn lower_aggregate_into(
        &mut self,
        target: BindingDestination,
        expression_id: HirValueId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let root_depth = self.expression_frames.len();
        self.push_aggregate_frame(expression_id, *source, target)?;
        self.run_expression_frames(root_depth, None, event_ids)?;
        Ok(())
    }

    /// Lowers every direct child of an expression in order, discarding the child values.
    fn lower_expression_children(
        &mut self,
        expression_id: HirValueId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let mut index = 0;
        while let Some(child_id) = self.expression_child(expression_id, index) {
            self.lower_expression(child_id, source, event_ids)?;
            index += 1;
        }
        Ok(())
    }

    fn expression_plan(&self, expression_id: HirValueId) -> ExpressionPlan {
        match &self.module.expressions.expression(expression_id).kind {
            HirExpressionKind::Load(place) => ExpressionPlan::Load(*place),
            HirExpressionKind::Copy(place) => ExpressionPlan::Copy(*place),
            HirExpressionKind::Cast {
                source,
                policy: BuiltinCastPolicyId::FoldedCollectionCapacityErasure,
            } => ExpressionPlan::CollectionCapacityErasure(*source),
            HirExpressionKind::VariantPayloadGet {
                source,
                variant_index,
                field_index,
                ..
            } => ExpressionPlan::VariantPayloadGet {
                source: *source,
                variant_index: *variant_index,
                field_index: *field_index,
            },
            HirExpressionKind::StructConstruct { .. }
            | HirExpressionKind::Collection(_)
            | HirExpressionKind::Range { .. }
            | HirExpressionKind::VariantConstruct { .. }
            | HirExpressionKind::MapLiteral(_) => ExpressionPlan::Aggregate,
            HirExpressionKind::Number(_)
            | HirExpressionKind::FixedScalar(_)
            | HirExpressionKind::Bool(_)
            | HirExpressionKind::Char(_)
            | HirExpressionKind::StringLiteral(_)
            | HirExpressionKind::StructuralString { .. } => ExpressionPlan::Literal,
            _ => ExpressionPlan::Other,
        }
    }

    /// Returns the `index`th direct child of an expression, in the order it is lowered.
    ///
    /// Returns `None` past the last child, which is how the walk knows it has finished.
    fn expression_child(&self, expression_id: HirValueId, index: usize) -> Option<HirValueId> {
        let expressions = &self.module.expressions;
        match &expressions.expression(expression_id).kind {
            HirExpressionKind::BinOp { left, right, .. } => [*left, *right].get(index).copied(),
            HirExpressionKind::UnaryOp { operand, .. }
            | HirExpressionKind::Cast {
                source: operand, ..
            } => (index == 0).then_some(*operand),
            HirExpressionKind::StructConstruct { fields, .. } => expressions
                .struct_fields(*fields)
                .get(index)
                .map(|(_, value)| *value),
            HirExpressionKind::Collection(elements) => {
                expressions.values(*elements).get(index).copied()
            }
            HirExpressionKind::Range { start, end } => [*start, *end].get(index).copied(),
            HirExpressionKind::VariantPayloadGet { source, .. } => (index == 0).then_some(*source),
            HirExpressionKind::VariantConstruct { fields, .. } => expressions
                .variant_fields(*fields)
                .get(index)
                .map(|field| field.value),
            HirExpressionKind::MapLiteral(entries) => expressions
                .map_entries(*entries)
                .get(index / 2)
                .map(|entry| {
                    if index.is_multiple_of(2) {
                        entry.key
                    } else {
                        entry.value
                    }
                }),
            HirExpressionKind::Load(_)
            | HirExpressionKind::Copy(_)
            | HirExpressionKind::Number(_)
            | HirExpressionKind::FixedScalar(_)
            | HirExpressionKind::Bool(_)
            | HirExpressionKind::Char(_)
            | HirExpressionKind::StringLiteral(_)
            | HirExpressionKind::StructuralString { .. } => None,
        }
    }

    /// Returns the projection that places the `index`th child inside its aggregate.
    fn aggregate_child_projection(
        &self,
        expression_id: HirValueId,
        index: usize,
    ) -> Option<ProjectionElem> {
        let expressions = &self.module.expressions;
        match &expressions.expression(expression_id).kind {
            HirExpressionKind::StructConstruct { fields, .. } => expressions
                .struct_fields(*fields)
                .get(index)
                .map(|(field, _)| ProjectionElem::Field(field.0)),
            HirExpressionKind::Collection(elements) => (index
                < expressions.values(*elements).len())
            .then_some(ProjectionElem::FixedIndex(index as u32)),
            HirExpressionKind::Range { .. } => {
                [ProjectionElem::FixedIndex(0), ProjectionElem::FixedIndex(1)]
                    .get(index)
                    .copied()
            }
            HirExpressionKind::VariantConstruct {
                carrier,
                fields,
                variant_index,
            } => {
                if index >= expressions.variant_fields(*fields).len() {
                    return None;
                }
                let common = match carrier {
                    HirVariantCarrier::Choice { choice_id } => {
                        &self.module.choices[choice_id.0 as usize].common_fields[..]
                    }
                    HirVariantCarrier::Option => &[],
                };
                Some(if let Some(field) = common.get(index) {
                    ProjectionElem::Field(field.id.0)
                } else {
                    ProjectionElem::Payload {
                        variant: *variant_index as u32,
                        field: (index - common.len()) as u32,
                    }
                })
            }
            HirExpressionKind::MapLiteral(entries) => (index
                < 2 * expressions.map_entries(*entries).len())
            .then_some(ProjectionElem::MapEntry),
            _ => None,
        }
    }

    /// Lowers one expression as a value.
    ///
    /// WHAT: walks the expression on the explicit `expression_frames` stack.
    /// WHY: a runtime-leaf chain can be far deeper than the thread stack, so each nesting level
    /// costs one heap frame rather than one native frame.
    fn lower_expression(
        &mut self,
        expression_id: HirValueId,
        fallback_source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<ValueRef, InfrastructureFailure> {
        let root_depth = self.expression_frames.len();
        match self.enter_expression(expression_id, fallback_source, event_ids)? {
            Some(value) => Ok(value),
            None => self.run_expression_frames(root_depth, None, event_ids),
        }
    }

    /// Starts one expression. Leaves complete at once, and anything with children pushes a frame.
    ///
    /// Returns the value when the expression completes without a frame.
    fn enter_expression(
        &mut self,
        expression_id: HirValueId,
        fallback_source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<Option<ValueRef>, InfrastructureFailure> {
        let source = self.value_source(expression_id, fallback_source);
        match self.expression_plan(expression_id) {
            ExpressionPlan::Load(place) | ExpressionPlan::Copy(place) => {
                let place_id = self.local_place(place.root, &source)?;
                self.push_expression_frame(expression_id, source, FrameState::Place(place_id));
                Ok(None)
            }
            ExpressionPlan::Literal => self
                .lower_literal(expression_id, &source, event_ids)
                .map(Some),
            ExpressionPlan::Aggregate => {
                let destination = self.synthetic_place(expression_id.0)?;
                self.push_aggregate_frame(
                    expression_id,
                    source,
                    BindingDestination::Define(destination),
                )?;
                Ok(None)
            }
            ExpressionPlan::VariantPayloadGet { .. }
            | ExpressionPlan::CollectionCapacityErasure(_)
            | ExpressionPlan::Other => {
                self.push_expression_frame(expression_id, source, FrameState::Children);
                Ok(None)
            }
        }
    }

    /// Pushes a frame for an expression whose children still need lowering.
    fn push_expression_frame(
        &mut self,
        expression_id: HirValueId,
        source: EventSource,
        state: FrameState,
    ) {
        self.expression_frames.push(LowerFrame {
            expression_id,
            source,
            state,
            cursor: 0,
            awaiting: false,
        });
    }

    /// Pushes an aggregate frame whose fields start at the current end of the field stack.
    fn push_aggregate_frame(
        &mut self,
        expression_id: HirValueId,
        source: EventSource,
        target: BindingDestination,
    ) -> Result<(), InfrastructureFailure> {
        let field_base = dense_u32(self.aggregate_fields.len(), "aggregate field stack")?;
        self.push_expression_frame(
            expression_id,
            source,
            FrameState::Aggregate { target, field_base },
        );
        Ok(())
    }

    /// Runs frames until the frame at `root_depth` completes, then returns its value.
    ///
    /// Each step advances the top frame by one child or completes it. A finished child is
    /// always consumed by its parent on the next step, so one `completed` slot carries every
    /// value. Children produce their events and places before the parent completes.
    fn run_expression_frames(
        &mut self,
        root_depth: usize,
        mut completed: Option<ValueRef>,
        event_ids: &mut Vec<EventId>,
    ) -> Result<ValueRef, InfrastructureFailure> {
        loop {
            if self.expression_frames.len() == root_depth {
                return completed.ok_or_else(|| {
                    internal_failure(
                        "Boracle problem extraction finished an expression without a value",
                    )
                });
            }
            let Some(mut frame) = self.expression_frames.pop() else {
                return Err(internal_failure(
                    "Boracle problem extraction lost an expression frame",
                ));
            };
            match self.advance_expression(&mut frame, completed.take(), event_ids)? {
                Advance::Child {
                    expression_id,
                    source,
                } => {
                    self.expression_frames.push(frame);
                    completed = self.enter_expression(expression_id, &source, event_ids)?;
                }
                Advance::Finished(value) => completed = Some(value),
            }
        }
    }

    /// Advances one frame by one step, consuming the child value it was waiting for first.
    fn advance_expression(
        &mut self,
        frame: &mut LowerFrame,
        awaited: Option<ValueRef>,
        event_ids: &mut Vec<EventId>,
    ) -> Result<Advance, InfrastructureFailure> {
        match frame.state {
            FrameState::Children => self.advance_children(frame, awaited, event_ids),
            FrameState::Place(place_id) => self.advance_place(frame, place_id, event_ids),
            FrameState::Aggregate { target, field_base } => {
                self.advance_aggregate(frame, target, field_base, awaited, event_ids)
            }
        }
    }

    /// Requests the next child of an operation, or completes it once every child is lowered.
    ///
    /// A variant payload projects its source and a collection view forwards its source value.
    /// Other operations complete by writing one fresh value.
    ///
    /// A child's value arrives as `awaited` on the next step, so this step needs no `awaiting`
    /// marker. Places and aggregates need one, to remember which projection or field the child
    /// feeds.
    fn advance_children(
        &mut self,
        frame: &mut LowerFrame,
        awaited: Option<ValueRef>,
        event_ids: &mut Vec<EventId>,
    ) -> Result<Advance, InfrastructureFailure> {
        let expression_id = frame.expression_id;
        let source = frame.source;
        if let Some(child_id) = self.expression_child(expression_id, frame.cursor as usize) {
            frame.cursor += 1;
            return Ok(Advance::Child {
                expression_id: child_id,
                source,
            });
        }
        let value = match self.expression_plan(expression_id) {
            ExpressionPlan::VariantPayloadGet {
                variant_index,
                field_index,
                ..
            } => {
                let source_ref = awaited.ok_or_else(|| {
                    internal_failure("Boracle problem extraction lost a variant payload source")
                })?;
                self.expression_projection(
                    expression_id,
                    source_ref,
                    ProjectionElem::Payload {
                        variant: variant_index as u32,
                        field: field_index as u32,
                    },
                    &source,
                    event_ids,
                )?
            }
            ExpressionPlan::CollectionCapacityErasure(_) => awaited.ok_or_else(|| {
                internal_failure("Borrow extraction lost a folded collection view's source")
            })?,
            _ => self.finish_fresh_destination(expression_id, &source, event_ids)?,
        };
        Ok(Advance::Finished(value))
    }

    /// Walks a load or copy place, lowering each dynamic index in projection order.
    ///
    /// The root is interned when the frame is entered, and each projection is interned as it
    /// is reached, which matches `lower_place`.
    fn advance_place(
        &mut self,
        frame: &mut LowerFrame,
        mut place_id: PlaceId,
        event_ids: &mut Vec<EventId>,
    ) -> Result<Advance, InfrastructureFailure> {
        let expression_id = frame.expression_id;
        let source = frame.source;
        let (hir_place, is_copy) = match self.expression_plan(expression_id) {
            ExpressionPlan::Load(place) => (place, false),
            ExpressionPlan::Copy(place) => (place, true),
            _ => {
                return Err(internal_failure(format!(
                    "Boracle problem extraction expected a place expression at {expression_id:?}"
                )));
            }
        };
        if std::mem::take(&mut frame.awaiting) {
            place_id = self.project_place(place_id, ProjectionElem::DynamicIndex)?;
        }
        let module = self.module;
        let projections = module.expressions.projections(hir_place.projections);
        while let Some(projection) = projections.get(frame.cursor as usize) {
            frame.cursor += 1;
            match self.resolve_place_projection(projection) {
                PlaceProjectionStep::Resolved(step) => {
                    place_id = self.project_place(place_id, step)?;
                }
                PlaceProjectionStep::NeedsIndex(index_id) => {
                    frame.awaiting = true;
                    frame.state = FrameState::Place(place_id);
                    return Ok(Advance::Child {
                        expression_id: index_id,
                        source,
                    });
                }
            }
        }
        let value = if is_copy {
            self.finish_copy(expression_id, place_id, &source, event_ids)?
        } else {
            self.finish_load(expression_id, place_id, &source, event_ids)?
        };
        Ok(Advance::Finished(value))
    }

    /// Collects the field written by the child just lowered, then requests the next child.
    ///
    /// Once every child is lowered, the collected fields are written to the destination.
    fn advance_aggregate(
        &mut self,
        frame: &mut LowerFrame,
        target: BindingDestination,
        field_base: u32,
        awaited: Option<ValueRef>,
        event_ids: &mut Vec<EventId>,
    ) -> Result<Advance, InfrastructureFailure> {
        let expression_id = frame.expression_id;
        if std::mem::take(&mut frame.awaiting) {
            let child = awaited.ok_or_else(|| {
                internal_failure("Boracle problem extraction lost an aggregate field value")
            })?;
            if let Some(place) = child.place {
                let index = (frame.cursor as usize).saturating_sub(1);
                let projection = self
                    .aggregate_child_projection(expression_id, index)
                    .ok_or_else(|| {
                        internal_failure("Boracle problem extraction lost an aggregate projection")
                    })?;
                self.aggregate_fields.push(AggregateField {
                    projection,
                    source: place,
                });
            }
        }
        if let Some(child_id) = self.expression_child(expression_id, frame.cursor as usize) {
            frame.cursor += 1;
            frame.awaiting = true;
            return Ok(Advance::Child {
                expression_id: child_id,
                source: frame.source,
            });
        }
        let fields: Box<[AggregateField]> =
            self.aggregate_fields.drain(field_base as usize..).collect();
        let source = frame.source;
        self.finish_aggregate(target, fields, &source, event_ids)?;
        Ok(Advance::Finished(ValueRef {
            place: Some(target.place()),
        }))
    }

    /// Lowers a literal. A constant literal needs no problem value.
    fn lower_literal(
        &mut self,
        expression_id: HirValueId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<ValueRef, InfrastructureFailure> {
        if self.module.expressions.expression(expression_id).value_kind == ValueKind::Const {
            return Ok(ValueRef { place: None });
        }
        self.finish_fresh_destination(expression_id, source, event_ids)
    }

    /// Writes a fresh synthetic value for an expression that produces one.
    fn finish_fresh_destination(
        &mut self,
        expression_id: HirValueId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<ValueRef, InfrastructureFailure> {
        let destination = self.synthetic_place(expression_id.0)?;
        let origin = self.new_fresh_origin();
        self.emit_write(destination, source, event_ids)?;
        self.emit_event(
            event_ids,
            *source,
            EventKind::Fresh {
                destination: BindingDestination::Define(destination),
                origin,
            },
        );
        Ok(ValueRef {
            place: Some(destination),
        })
    }

    /// Completes a place read, either as a place alias or as a fresh value.
    fn finish_load(
        &mut self,
        expression_id: HirValueId,
        place: PlaceId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<ValueRef, InfrastructureFailure> {
        let value_kind = self.module.expressions.expression(expression_id).value_kind;
        if value_kind != ValueKind::Const {
            self.emit_read(place, source, event_ids)?;
        }
        match value_kind {
            ValueKind::Place => Ok(ValueRef { place: Some(place) }),
            ValueKind::RValue => {
                let destination = self.synthetic_place(expression_id.0)?;
                self.emit_rebind_write(
                    BindingDestination::Define(destination),
                    super::events::RebindValue::AliasFromPlace(place),
                    source,
                    event_ids,
                )?;
                Ok(ValueRef {
                    place: Some(destination),
                })
            }
            ValueKind::Const => self.finish_fresh_destination(expression_id, source, event_ids),
        }
    }

    /// Completes a copy by reading the source, then writing the copy to a synthetic destination.
    fn finish_copy(
        &mut self,
        expression_id: HirValueId,
        source_place: PlaceId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<ValueRef, InfrastructureFailure> {
        self.emit_read(source_place, source, event_ids)?;
        let destination = self.synthetic_place(expression_id.0)?;
        let origin = self.new_copy_origin();
        self.emit_write(destination, source, event_ids)?;
        self.emit_event(
            event_ids,
            *source,
            EventKind::Copy {
                source: source_place,
                destination: BindingDestination::Define(destination),
                origin,
            },
        );
        Ok(ValueRef {
            place: Some(destination),
        })
    }

    /// Writes an aggregate's fields into its destination, then records the aggregate event.
    fn finish_aggregate(
        &mut self,
        target: BindingDestination,
        fields: Box<[AggregateField]>,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        for field in fields.iter() {
            self.project_place(target.place(), field.projection)?;
        }
        let origin = self.new_fresh_origin();
        self.emit_binding_write(target, source, event_ids)?;
        self.emit_event(
            event_ids,
            *source,
            EventKind::Aggregate {
                destination: target,
                origin,
                fields,
            },
        );
        Ok(())
    }

    fn expression_projection(
        &mut self,
        expression_id: HirValueId,
        source_ref: ValueRef,
        projection: ProjectionElem,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<ValueRef, InfrastructureFailure> {
        let Some(source_place) = source_ref.place else {
            return Ok(ValueRef { place: None });
        };
        let projected_source = self.project_place(source_place, projection)?;
        let destination = self.synthetic_place(expression_id.0)?;
        let origin = self.new_projection_origin(projection);
        self.emit_read(projected_source, source, event_ids)?;
        self.emit_binding_write(BindingDestination::Define(destination), source, event_ids)?;
        self.emit_event(
            event_ids,
            *source,
            EventKind::Projection {
                source: source_place,
                destination: BindingDestination::Define(destination),
                origin,
            },
        );
        Ok(ValueRef {
            place: Some(destination),
        })
    }

    fn emit_projection_write(
        &mut self,
        target: BindingDestination,
        source_ref: ValueRef,
        projection: ProjectionElem,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let Some(source_place) = source_ref.place else {
            return self.emit_fresh_write(target, source, event_ids);
        };
        let projected_source = self.project_place(source_place, projection)?;
        let origin = self.new_projection_origin(projection);
        self.emit_read(projected_source, source, event_ids)?;
        self.emit_binding_write(target, source, event_ids)?;
        self.emit_event(
            event_ids,
            *source,
            EventKind::Projection {
                source: source_place,
                destination: target,
                origin,
            },
        );
        Ok(())
    }

    fn lower_numeric_operands(
        &mut self,
        operands: &crate::compiler_frontend::hir::numeric::HirNumericOperands,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        match operands {
            crate::compiler_frontend::hir::numeric::HirNumericOperands::Unary { operand } => {
                self.lower_expression(*operand, source, event_ids)?;
            }
            crate::compiler_frontend::hir::numeric::HirNumericOperands::Binary { left, right } => {
                self.lower_expression(*left, source, event_ids)?;
                self.lower_expression(*right, source, event_ids)?;
            }
        }
        Ok(())
    }

    fn lower_call(
        &mut self,
        dispatch: CallOperandDispatch,
        target: &CallTarget,
        args: &[HirValueId],
        results: &[HirLocalDestination],
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let call = match self.take_staged_call(dispatch) {
            Some(call) => call,
            None => self.prepare_callable(target, args, results, true)?,
        };
        let call =
            self.lower_ordered_call_arguments(call, dispatch, args, &[], source, event_ids)?;
        self.emit_call_effect(call, results, Box::new([]), source, event_ids)
    }

    fn lower_map_call(
        &mut self,
        dispatch: CallOperandDispatch,
        operands: MapCallOperands<'_>,
        result: Option<HirLocalDestination>,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let MapCallOperands { op, receiver, args } = operands;
        let mut expression_ids = Vec::with_capacity(args.len() + 1);
        expression_ids.push(receiver);
        expression_ids.extend_from_slice(args);
        let call = match self.take_staged_call(dispatch) {
            Some(call) => call,
            None => self.prepare_map_call(op, args.len(), true)?,
        };
        let call = self.lower_ordered_call_arguments(
            call,
            dispatch,
            &expression_ids,
            &[],
            source,
            event_ids,
        )?;
        self.emit_call_effect(call, result.as_slice(), Box::new([]), source, event_ids)
    }

    fn prepare_callable(
        &mut self,
        target: &CallTarget,
        args: &[HirValueId],
        results: &[HirLocalDestination],
        succeeded: bool,
    ) -> Result<PendingCall, InfrastructureFailure> {
        let (accesses, provenance, opaque_stores) =
            self.call_effect(target, args, results, succeeded)?;
        self.reserve_call(format!("{target:?}"), accesses, provenance, opaque_stores)
    }

    fn prepare_map_call(
        &mut self,
        op: HirMapOp,
        argument_count: usize,
        succeeded: bool,
    ) -> Result<PendingCall, InfrastructureFailure> {
        let (accesses, provenance) = map_call_effect(op, argument_count);
        self.reserve_call(
            format!("map::{op:?}"),
            accesses,
            if succeeded {
                provenance
            } else {
                CallResultProvenance::Fresh
            },
            succeeded && op.requires_mutable_receiver(),
        )
    }

    fn reserve_call(
        &mut self,
        label: String,
        accesses: Vec<AccessKind>,
        provenance: CallResultProvenance,
        opaque_stores: bool,
    ) -> Result<PendingCall, InfrastructureFailure> {
        let id = self.next_call_id()?;
        self.calls.push(Call {
            id,
            label,
            opaque_stores,
        });
        Ok(PendingCall {
            id,
            arguments: vec![None; accesses.len()],
            accesses,
            provenance,
        })
    }

    fn take_staged_call(&mut self, dispatch: CallOperandDispatch) -> Option<PendingCall> {
        let site = self
            .module
            .side_table
            .call_operands()
            .at_dispatch(dispatch)?;
        self.pending_calls.remove(&site)
    }

    fn lower_staged_call_argument(
        &mut self,
        stage: CallOperandStage,
        block: &HirBlock,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), ProblemExtractionError> {
        let schedule = self.module.side_table.call_operands();
        let site = stage.key.site;
        let mut call = if let Some(call) = self.pending_calls.remove(&site) {
            call
        } else {
            let row = schedule
                .site(site)
                .ok_or_else(|| internal_failure("call operand stage is missing its site"))?;
            let unsupported = ProblemExtractionError::UnsupportedCallOperandScope { site };
            match row.dispatch {
                Some(CallOperandDispatch::Statement(id)) => {
                    let operation = block
                        .statements
                        .iter()
                        .find(|statement| statement.id == id)
                        .ok_or(unsupported)?;
                    match &operation.kind {
                        HirStatementKind::Call {
                            target,
                            args,
                            results,
                        } => {
                            let args = self.module.expressions.values(*args);
                            self.prepare_callable(target, args, results, true)?
                        }
                        HirStatementKind::MapOp { op, args, .. } => {
                            let argument_count = self.module.expressions.values(*args).len();
                            self.prepare_map_call(*op, argument_count, true)?
                        }
                        _ => return Err(internal_failure("expected a staged call dispatch").into()),
                    }
                }
                Some(CallOperandDispatch::Terminator(id)) if id == block.id => {
                    // Normalised invokes execute in separate outcome blocks.
                    let HirTerminator::NeverCall { target, args } = &block.terminator else {
                        return Err(unsupported);
                    };
                    let args = self.module.expressions.values(*args);
                    self.prepare_callable(target, args, &[], true)?
                }
                _ => return Err(unsupported),
            }
        };
        let place = match self.expression_plan(stage.presentation) {
            ExpressionPlan::Load(place) if place.projections.is_empty() => {
                self.local_place(place.root, source)?
            }
            _ => self.lower_call_operand(stage.presentation, source, event_ids)?,
        };
        self.issue_call_argument(
            &mut call,
            stage.key.abi_slot as usize,
            place,
            stage.kind == CallOperandStageKind::Whole,
            *source,
            event_ids,
        )?;
        self.pending_calls.insert(site, call);
        Ok(())
    }

    fn lower_ordered_call_arguments(
        &mut self,
        mut call: PendingCall,
        dispatch: CallOperandDispatch,
        args: &[HirValueId],
        killed_bindings: &[BindingId],
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<PendingCall, InfrastructureFailure> {
        let schedule = self.module.side_table.call_operands();
        let permutation = schedule
            .at_dispatch(dispatch)
            .and_then(|site| schedule.site(site))
            .and_then(|site| site.authored_slots());
        if call.arguments.len() != args.len() {
            return Err(internal_failure(
                "Boracle problem extraction produced mismatched call arity",
            ));
        }
        for ordinal in 0..args.len() {
            let slot = permutation.map_or(ordinal, |slots| slots[ordinal] as usize);
            if call.arguments[slot].is_some() {
                continue;
            }
            let operand = args[slot];
            let argument_source = self.value_source(operand, source);
            let reserve_then_activate = call.accesses[slot] == AccessKind::Exclusive
                && matches!(self.expression_plan(operand), ExpressionPlan::Load(place)
                    if place.projections.is_empty())
                && self.module.expressions.expression(operand).value_kind == ValueKind::Place;
            let mut place = self.lower_call_operand(operand, &argument_source, event_ids)?;
            if killed_bindings.contains(&self.places[place.index()].root) {
                // Preserve operands rooted in reused edge destinations before retiring either outcome.
                let binding =
                    BindingId::new(dense_u32(self.bindings.len(), "captured call operand")?);
                self.bindings.push(Binding::new(
                    binding,
                    None,
                    None,
                    false,
                    true,
                    argument_source,
                ));
                let captured = self.intern_place(binding, Vec::new())?;
                self.emit_rebind_write(
                    BindingDestination::Define(captured),
                    super::events::RebindValue::AliasFromPlace(place),
                    &argument_source,
                    event_ids,
                )?;
                place = captured;
            }
            self.issue_call_argument(
                &mut call,
                slot,
                place,
                reserve_then_activate,
                argument_source,
                event_ids,
            )?;
        }
        Ok(call)
    }

    fn lower_call_operand(
        &mut self,
        operand: HirValueId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<PlaceId, InfrastructureFailure> {
        let previous = std::mem::replace(&mut self.lowering_call_operand, true);
        let lowered = self.lower_call_operand_value(operand, source, event_ids);
        self.lowering_call_operand = previous;
        lowered
    }

    fn lower_call_operand_value(
        &mut self,
        operand: HirValueId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<PlaceId, InfrastructureFailure> {
        let value = match self.expression_plan(operand) {
            ExpressionPlan::Load(place) => {
                match self.module.expressions.expression(operand).value_kind {
                    ValueKind::Place => return self.lower_place(&place, source, event_ids),
                    ValueKind::RValue => {
                        let place = self.lower_place(&place, source, event_ids)?;
                        self.emit_read(place, source, event_ids)?;
                        return Ok(place);
                    }
                    ValueKind::Const => self.lower_expression(operand, source, event_ids)?,
                }
            }
            _ => self.lower_expression(operand, source, event_ids)?,
        };
        self.materialize_value_place(value, operand, source, event_ids)
    }

    fn issue_call_argument(
        &mut self,
        call: &mut PendingCall,
        slot: usize,
        place: PlaceId,
        reserve_then_activate: bool,
        source: EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let index = dense_u32(slot, "Boracle call argument")?;
        let point = self.new_point(self.current_problem_block()?, source);
        let use_id = self.next_use_id()?;
        let access = call.accesses[slot];
        self.uses.push(Use {
            id: use_id,
            point,
            place,
            kind: if access == AccessKind::Exclusive {
                UseKind::Write
            } else {
                UseKind::Read
            },
            definition: false,
        });
        let argument = CallArgument {
            place,
            access,
            reserve_then_activate: reserve_then_activate && access == AccessKind::Exclusive,
            use_id,
        };
        let event = self.next_event_id()?;
        self.events.push(Event::new(
            event,
            point,
            EventKind::CallArgument {
                call: call.id,
                index,
                argument: argument.clone(),
            },
            source,
        ));
        event_ids.push(event);
        call.arguments[slot] = Some(argument);
        Ok(())
    }

    fn emit_call_effect(
        &mut self,
        call: PendingCall,
        result_locals: &[HirLocalDestination],
        killed_bindings: Box<[BindingId]>,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let PendingCall {
            id: call_id,
            arguments,
            provenance,
            ..
        } = call;
        let call_arguments = arguments
            .into_iter()
            .collect::<Option<Box<[_]>>>()
            .ok_or_else(|| internal_failure("Boracle call has an unfilled ABI argument slot"))?;
        if !killed_bindings.is_empty() {
            self.emit_event(
                event_ids,
                *source,
                EventKind::ScopeExit {
                    bindings: killed_bindings,
                },
            );
        }
        let mut results = Vec::with_capacity(result_locals.len());
        // A union return summary cannot prove separate slots independent.
        let origin = if result_locals.is_empty() {
            None
        } else {
            Some(self.new_origin(OriginKind::CallResult {
                call: call_id,
                provenance,
            }))
        };
        for destination in result_locals {
            let place = self.local_place(destination.local(), source)?;
            let destination = binding_destination(*destination, place);
            let origin = origin.expect("non-empty result list has one conservative origin");
            results.push(CallResult {
                destination,
                origin,
            });
        }
        let event_id = self.next_event_id()?;
        let point = self.new_point(self.current_problem_block()?, *source);
        self.events.push(Event::new(
            event_id,
            point,
            EventKind::CallEffect(CallEffect {
                call: call_id,
                arguments: call_arguments,
                results: results.into_boxed_slice(),
            }),
            *source,
        ));
        event_ids.push(event_id);
        for destination in result_locals {
            let result = self.local_place(destination.local(), source)?;
            let destination = binding_destination(*destination, result);
            let point = self.new_point(self.current_problem_block()?, *source);
            let use_id = self.next_use_id()?;
            self.uses.push(Use {
                id: use_id,
                point,
                place: result,
                kind: UseKind::BindingWrite(destination),
                definition: true,
            });
            let event_id = self.next_event_id()?;
            self.events.push(Event::new(
                event_id,
                point,
                EventKind::Access { use_id },
                *source,
            ));
            event_ids.push(event_id);
        }
        Ok(())
    }

    /// Lower a terminator's operand accesses and return its event kind.
    ///
    /// operand accesses and the terminator itself.
    fn lower_terminator_kind(
        &mut self,
        terminator: &HirTerminator,
        block_id: HirBlockId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<TerminatorEventKind, InfrastructureFailure> {
        let kind = match terminator {
            HirTerminator::Jump { target, args } => {
                let mut destinations = BTreeSet::new();
                let mut captured_arguments = Vec::with_capacity(args.len());
                for argument in args {
                    if !destinations.insert(argument.destination.0) {
                        return Err(internal_failure(format!(
                            "Boracle problem extraction found duplicate jump destination {:?} into block {:?}",
                            argument.destination, target
                        )));
                    }
                    let source_place = self.local_place(argument.source, source)?;
                    let destination_place = self.local_place(argument.destination, source)?;
                    self.emit_read(source_place, source, event_ids)?;
                    captured_arguments.push((source_place, destination_place));
                }
                let mut jump_arguments = Vec::with_capacity(captured_arguments.len());
                for (source_place, destination_place) in captured_arguments {
                    self.emit_binding_write(
                        BindingDestination::Define(destination_place),
                        source,
                        event_ids,
                    )?;
                    jump_arguments.push(JumpArgument {
                        source: source_place,
                        destination: BindingDestination::Define(destination_place),
                    });
                }
                TerminatorEventKind::Jump {
                    target: self.problem_block(*target)?,
                    arguments: jump_arguments.into_boxed_slice(),
                }
            }
            HirTerminator::If {
                condition,
                then_block,
                else_block,
            } => {
                self.lower_expression(*condition, source, event_ids)?;
                TerminatorEventKind::Branch {
                    targets: self.sorted_problem_targets([*then_block, *else_block].into_iter())?,
                }
            }
            HirTerminator::Invoke {
                success, failure, ..
            } => TerminatorEventKind::Branch {
                targets: self.sorted_problem_targets([*success, *failure].into_iter())?,
            },
            HirTerminator::Match { scrutinee, arms } => {
                let discriminant = arms.iter().any(|arm| {
                    matches!(
                        arm.pattern,
                        HirPattern::ChoiceVariant { .. }
                            | HirPattern::OptionNone
                            | HirPattern::OptionPresent
                            | HirPattern::OptionValue { .. }
                            | HirPattern::OptionRelational { .. }
                    )
                });
                let only_wildcards = arms
                    .iter()
                    .all(|arm| matches!(arm.pattern, HirPattern::Wildcard));
                let module = self.module;
                match &module.expressions.expression(*scrutinee).kind {
                    HirExpressionKind::Load(place) if discriminant => {
                        let place = self.lower_place(place, source, event_ids)?;
                        let tag = self.project_place(place, ProjectionElem::Discriminant)?;
                        self.emit_read(tag, source, event_ids)?;
                        if arms.iter().any(|arm| {
                            matches!(
                                arm.pattern,
                                HirPattern::OptionValue { .. }
                                    | HirPattern::OptionRelational { .. }
                            )
                        }) {
                            let payload = self.project_place(
                                place,
                                ProjectionElem::Payload {
                                    variant: crate::compiler_frontend::hir::expressions::OPTION_SOME_VARIANT_INDEX as u32,
                                    field: 0,
                                },
                            )?;
                            self.emit_read(payload, source, event_ids)?;
                        }
                    }
                    HirExpressionKind::Load(place) if only_wildcards => {
                        self.lower_place(place, source, event_ids)?;
                    }
                    _ => {
                        self.lower_expression(*scrutinee, source, event_ids)?;
                    }
                }
                for arm in arms {
                    self.lower_match_arm(arm, source, event_ids)?;
                }
                TerminatorEventKind::Branch {
                    targets: self.sorted_problem_targets(arms.iter().map(|arm| arm.body))?,
                }
            }
            HirTerminator::Break { target } => TerminatorEventKind::Break {
                target: self.problem_block(*target)?,
            },
            HirTerminator::Continue { target } => TerminatorEventKind::Continue {
                target: self.problem_block(*target)?,
            },
            HirTerminator::Return(values) => {
                let module = self.module;
                for value in module.expressions.values(*values) {
                    self.lower_expression(*value, source, event_ids)?;
                }
                TerminatorEventKind::Return
            }
            HirTerminator::ReturnError(value) => {
                self.lower_expression(*value, source, event_ids)?;
                TerminatorEventKind::ReturnError
            }
            HirTerminator::RuntimeFailure { .. } => TerminatorEventKind::RuntimeFailure,
            HirTerminator::AssertFailure { message, .. } => {
                self.lower_expression(*message, source, event_ids)?;
                TerminatorEventKind::AssertFailure
            }
            HirTerminator::NeverCall { target, args } => {
                // Argument evaluation and call effects precede the terminal divergence event,
                // exactly like an ordinary call. The call has no result row or continuation; the
                // terminator event records only that this block cannot return.
                let argument_ids = self.module.expressions.values(*args);
                self.lower_call(
                    CallOperandDispatch::Terminator(block_id),
                    target,
                    argument_ids,
                    &[],
                    source,
                    event_ids,
                )?;
                TerminatorEventKind::NeverCall
            }
            HirTerminator::Uninitialized => {
                return Err(internal_failure(format!(
                    "Boracle problem extraction reached uninitialized HIR terminator in block {:?}",
                    block_id
                )));
            }
        };
        Ok(kind)
    }

    fn lower_match_arm(
        &mut self,
        arm: &HirMatchArm,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        match &arm.pattern {
            HirPattern::Literal(value)
            | HirPattern::OptionValue { value }
            | HirPattern::OptionRelational { value, .. }
            | HirPattern::Relational { value, .. } => {
                self.lower_expression(*value, source, event_ids)?;
            }
            HirPattern::OptionNone
            | HirPattern::OptionPresent
            | HirPattern::Wildcard
            | HirPattern::ChoiceVariant { .. } => {}
        }
        Ok(())
    }

    fn emit_scope_exit_events(
        &mut self,
        block: &HirBlock,
        event_ids: &mut Vec<EventId>,
        source: &EventSource,
    ) {
        let mut bindings = self.visible_bindings(block.region);
        bindings.sort_by_key(|binding| binding.raw());
        bindings.dedup();
        if !bindings.is_empty() {
            self.emit_event(
                event_ids,
                *source,
                EventKind::ScopeExit {
                    bindings: bindings.into_boxed_slice(),
                },
            );
        }
    }

    fn scope_exit_bindings(
        &self,
        block: &HirBlock,
        successor: HirBlockId,
    ) -> Result<Box<[BindingId]>, InfrastructureFailure> {
        let next = self.hir_block(successor)?;
        let next_visible = self
            .visible_bindings(next.region)
            .into_iter()
            .collect::<BTreeSet<_>>();
        let mut bindings = self
            .visible_bindings(block.region)
            .into_iter()
            .filter(|binding| !next_visible.contains(binding))
            .collect::<Vec<_>>();
        bindings.sort_by_key(|binding| binding.raw());
        bindings.dedup();
        Ok(bindings.into_boxed_slice())
    }

    fn visible_bindings(
        &self,
        region: crate::compiler_frontend::hir::ids::RegionId,
    ) -> Vec<BindingId> {
        self.bindings
            .iter()
            .filter_map(|binding| {
                binding
                    .region
                    .filter(|binding_region| self.region_contains(*binding_region, region))
                    .map(|_| binding.id)
            })
            .collect()
    }

    /// Edge blocks execute one operation outcome and retire stale destinations on loop re-entry.
    fn new_invoke_edge_block(
        &mut self,
        terminator: &HirTerminator,
        hir_block_id: HirBlockId,
        succeeded: bool,
        exited_bindings: Box<[BindingId]>,
        target: BlockId,
        source: EventSource,
    ) -> Result<BlockId, InfrastructureFailure> {
        let HirTerminator::Invoke {
            operation,
            success_results,
            error_result,
            ..
        } = terminator
        else {
            return Err(internal_failure(
                "normalized Invoke edge requires an Invoke terminator",
            ));
        };
        let id = BlockId::new(self.next_problem_block_id);
        self.next_problem_block_id =
            self.next_problem_block_id.checked_add(1).ok_or_else(|| {
                internal_failure("normalized CFG block table is larger than u32::MAX")
            })?;
        self.current_problem_block = Some(id);
        let entry = self.new_point(id, source);
        let mut events = Vec::new();
        // Invoke operands and effects execute in both normalized outcome blocks.
        let selections = self.begin_guard_selections(hir_block_id, &source, &mut events)?;
        let killed_bindings = success_results
            .iter()
            .copied()
            .chain([*error_result])
            .map(|local| self.binding_for_local(local))
            .collect::<Result<Vec<_>, _>>()?
            .into_boxed_slice();
        let destinations = if succeeded {
            success_results
                .iter()
                .copied()
                .map(HirLocalDestination::Define)
                .collect::<Vec<_>>()
        } else {
            vec![HirLocalDestination::Define(*error_result)]
        };
        let dispatch = CallOperandDispatch::Terminator(hir_block_id);
        match operation {
            HirFallibleOperation::Call { target, args } => {
                let args = self.module.expressions.values(*args);
                let call = self.prepare_callable(target, args, &destinations, succeeded)?;
                let call = self.lower_ordered_call_arguments(
                    call,
                    dispatch,
                    args,
                    &killed_bindings,
                    &source,
                    &mut events,
                )?;
                self.emit_call_effect(call, &destinations, killed_bindings, &source, &mut events)?;
            }
            HirFallibleOperation::MapOp { op, receiver, args } => {
                let args = self.module.expressions.values(*args);
                let mut expression_ids = Vec::with_capacity(args.len() + 1);
                expression_ids.push(*receiver);
                expression_ids.extend_from_slice(args);
                let call = self.prepare_map_call(*op, args.len(), succeeded)?;
                let call = self.lower_ordered_call_arguments(
                    call,
                    dispatch,
                    &expression_ids,
                    &killed_bindings,
                    &source,
                    &mut events,
                )?;
                self.emit_call_effect(call, &destinations, killed_bindings, &source, &mut events)?;
            }
            _ => {
                match operation {
                    HirFallibleOperation::CastOp { source: value, .. }
                    | HirFallibleOperation::FormatFloat { source: value }
                    | HirFallibleOperation::ValidateFloat { source: value } => {
                        self.lower_expression(*value, &source, &mut events)?;
                    }
                    HirFallibleOperation::NumericOp { operands, .. } => {
                        self.lower_numeric_operands(operands, &source, &mut events)?;
                    }
                    HirFallibleOperation::LoopStepFailure { .. } => {}
                    HirFallibleOperation::Call { .. } | HirFallibleOperation::MapOp { .. } => {
                        crate::compiler_bug!(
                            CompilerStage::BorrowChecking,
                            "Call and MapOp fallible operations are handled in the dedicated arms above this catch-all"
                        )
                    }
                }
                self.emit_event(
                    &mut events,
                    source,
                    EventKind::ScopeExit {
                        bindings: killed_bindings,
                    },
                );
                for destination in destinations {
                    let place = self.local_place(destination.local(), &source)?;
                    self.emit_fresh_write(
                        binding_destination(destination, place),
                        &source,
                        &mut events,
                    )?;
                }
            }
        }
        self.finish_guard_selections(selections, &source, &mut events)?;
        if !exited_bindings.is_empty() {
            self.emit_event(
                &mut events,
                source,
                EventKind::ScopeExit {
                    bindings: exited_bindings,
                },
            );
        }
        self.emit_event(
            &mut events,
            source,
            EventKind::Terminator {
                kind: TerminatorEventKind::Jump {
                    target,
                    arguments: Box::new([]),
                },
            },
        );
        let exit = self.new_point(id, source);
        self.blocks.push(CfgBlock::new(id, entry, exit, events));
        Ok(id)
    }

    fn new_edge_block(
        &mut self,
        bindings: Box<[BindingId]>,
        target: BlockId,
        source: EventSource,
        selections: Option<(PlaceId, Vec<LoanId>)>,
    ) -> Result<BlockId, InfrastructureFailure> {
        let id = BlockId::new(self.next_problem_block_id);
        self.next_problem_block_id =
            self.next_problem_block_id.checked_add(1).ok_or_else(|| {
                internal_failure("normalized CFG block table is larger than u32::MAX")
            })?;
        self.current_problem_block = Some(id);
        let entry = self.new_point(id, source);
        let mut events = Vec::new();
        self.finish_guard_selections(selections, &source, &mut events)?;
        if !bindings.is_empty() {
            self.emit_event(&mut events, source, EventKind::ScopeExit { bindings });
        }
        self.emit_event(
            &mut events,
            source,
            EventKind::Terminator {
                kind: TerminatorEventKind::Jump {
                    target,
                    arguments: Box::new([]),
                },
            },
        );
        let exit = self.new_point(id, source);
        self.blocks.push(CfgBlock::new(id, entry, exit, events));
        Ok(id)
    }

    fn remap_terminator_targets(
        &mut self,
        block: BlockId,
        target_blocks: &BTreeMap<BlockId, BlockId>,
    ) -> Result<(), InfrastructureFailure> {
        let event_id = self
            .blocks
            .iter()
            .find(|candidate| candidate.id == block)
            .and_then(|candidate| candidate.events.last().copied())
            .ok_or_else(|| {
                internal_failure(format!("normalized CFG block {block:?} has no terminator"))
            })?;
        let event = self.events.get_mut(event_id.index()).ok_or_else(|| {
            internal_failure(format!("unknown normalized terminator event {event_id:?}"))
        })?;
        let EventKind::Terminator { kind } = &mut event.kind else {
            return Err(internal_failure(format!(
                "normalized CFG block {block:?} does not end in a terminator event"
            )));
        };
        let remap = |target: &mut BlockId| {
            if let Some(replacement) = target_blocks.get(target) {
                *target = *replacement;
            }
        };
        match kind {
            TerminatorEventKind::Jump { target, .. }
            | TerminatorEventKind::Break { target }
            | TerminatorEventKind::Continue { target } => remap(target),
            TerminatorEventKind::Branch { targets } => {
                for target in targets.iter_mut() {
                    remap(target);
                }
                // Edge blocks have fresh IDs; replacing an early target can reorder the set.
                targets.sort_unstable();
            }
            TerminatorEventKind::Return
            | TerminatorEventKind::ReturnError
            | TerminatorEventKind::RuntimeFailure
            | TerminatorEventKind::AssertFailure
            | TerminatorEventKind::NeverCall => {}
        }
        Ok(())
    }

    fn lower_place(
        &mut self,
        place: &HirPlace,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<PlaceId, InfrastructureFailure> {
        let module = self.module;
        let mut place_id = self.local_place(place.root, source)?;
        for projection in module.expressions.projections(place.projections) {
            let projection = match self.resolve_place_projection(projection) {
                PlaceProjectionStep::Resolved(projection) => projection,
                PlaceProjectionStep::NeedsIndex(index_id) => {
                    self.lower_expression(index_id, source, event_ids)?;
                    ProjectionElem::DynamicIndex
                }
            };
            place_id = self.project_place(place_id, projection)?;
        }
        Ok(place_id)
    }

    /// Resolves one HIR place projection without lowering its index expression.
    ///
    /// Callers lower a dynamic index at the point where its projection occurs, so the
    /// evaluation order matches the source order of the place.
    fn resolve_place_projection(&self, projection: &HirProjection) -> PlaceProjectionStep {
        match projection {
            HirProjection::Field(field) => {
                PlaceProjectionStep::Resolved(ProjectionElem::Field(field.0))
            }
            HirProjection::Payload { variant, field, .. } => {
                PlaceProjectionStep::Resolved(ProjectionElem::Payload {
                    variant: *variant as u32,
                    field: *field as u32,
                })
            }
            HirProjection::OptionInner => PlaceProjectionStep::Resolved(ProjectionElem::Payload {
                variant: crate::compiler_frontend::hir::expressions::OPTION_SOME_VARIANT_INDEX
                    as u32,
                field: 0,
            }),
            HirProjection::Index(index_id) => {
                let fixed_index = match &self.module.expressions.expression(*index_id).kind {
                    HirExpressionKind::FixedScalar(value) => value.as_i64(),
                    _ => None,
                };
                match fixed_index {
                    // Fixed projections need a 32-bit table id, so only values that
                    // fit `u32` stay fixed. Negatives and oversized values use the
                    // dynamic path.
                    Some(value) => PlaceProjectionStep::Resolved(
                        u32::try_from(value)
                            .map(ProjectionElem::FixedIndex)
                            .unwrap_or(ProjectionElem::DynamicIndex),
                    ),
                    None => PlaceProjectionStep::NeedsIndex(*index_id),
                }
            }
        }
    }

    fn local_place(
        &mut self,
        local: LocalId,
        _source: &EventSource,
    ) -> Result<PlaceId, InfrastructureFailure> {
        let binding = self.binding_for_local(local)?;
        self.intern_place(binding, Vec::new())
    }

    fn project_place(
        &mut self,
        base: PlaceId,
        projection: ProjectionElem,
    ) -> Result<PlaceId, InfrastructureFailure> {
        let base_place = self
            .places
            .get(base.index())
            .ok_or_else(|| internal_failure(format!("unknown normalized base place {base:?}")))?;
        let mut projections = base_place.projections.to_vec();
        projections.push(projection);
        self.intern_place(base_place.root, projections)
    }

    fn synthetic_place(&mut self, value_id: u32) -> Result<PlaceId, InfrastructureFailure> {
        let binding = if !self.lowering_call_operand
            && let Some(&binding) = self.synthetic_binding_by_value.get(&value_id)
        {
            binding
        } else {
            let binding = BindingId::new(dense_u32(
                self.bindings.len(),
                "synthetic normalized binding",
            )?);
            self.bindings.push(Binding::new(
                binding,
                None,
                None,
                false,
                false,
                EventSource::none(),
            ));
            // A call can reuse one HIR value ID at distinct evaluation occurrences.
            if !self.lowering_call_operand {
                self.synthetic_binding_by_value.insert(value_id, binding);
            }
            binding
        };
        self.intern_place(binding, Vec::new())
    }

    fn intern_place(
        &mut self,
        root: BindingId,
        projections: Vec<ProjectionElem>,
    ) -> Result<PlaceId, InfrastructureFailure> {
        let key = PlaceKey {
            root,
            projections: projections.clone(),
        };
        if let Some(place) = self.place_by_key.get(&key) {
            return Ok(*place);
        }
        let id = PlaceId::new(dense_u32(self.places.len(), "normalized place")?);
        self.places.push(Place::new(id, root, projections));
        self.place_by_key.insert(key, id);
        Ok(id)
    }

    fn materialize_value_place(
        &mut self,
        value: ValueRef,
        expression_id: HirValueId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<PlaceId, InfrastructureFailure> {
        if let Some(place) = value.place {
            return Ok(place);
        }
        let place = self.synthetic_place(expression_id.0)?;
        let origin = self.new_fresh_origin();
        self.emit_write(place, source, event_ids)?;
        self.emit_event(
            event_ids,
            *source,
            EventKind::Fresh {
                destination: BindingDestination::Define(place),
                origin,
            },
        );
        Ok(place)
    }

    fn emit_alias_write(
        &mut self,
        destination: BindingDestination,
        source_place: PlaceId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let destination_place = destination.place();
        self.emit_binding_write(destination, source, event_ids)?;
        let destination_binding = self
            .places
            .get(destination_place.index())
            .ok_or_else(|| {
                internal_failure(format!("unknown alias destination {destination_place:?}"))
            })?
            .root;
        let destination_access = self.alias_access_kind(destination_binding);
        let event = if destination_access == AccessKind::Exclusive {
            EventKind::ExclusiveAliasFromPlace {
                source: source_place,
                destination,
            }
        } else {
            EventKind::AliasFromPlace {
                source: source_place,
                destination,
            }
        };
        self.emit_event(event_ids, *source, event);
        Ok(())
    }

    fn alias_access_kind(&self, destination_binding: BindingId) -> AccessKind {
        let Some(binding) = self.bindings.get(destination_binding.index()) else {
            return AccessKind::Shared;
        };
        match binding
            .hir_local
            .and_then(|local| self.module.side_table.local_origin_kind(local))
        {
            Some(HirLocalOriginKind::CompilerFreshMutableArg) => AccessKind::Exclusive,
            Some(
                HirLocalOriginKind::CompilerTemp
                | HirLocalOriginKind::CompilerAggregateOperandPin
                | HirLocalOriginKind::CompilerFixedConstruction { .. },
            ) => AccessKind::Shared,
            Some(HirLocalOriginKind::User) | None => {
                if binding.mutable {
                    AccessKind::Exclusive
                } else {
                    AccessKind::Shared
                }
            }
        }
    }

    fn emit_fresh_write(
        &mut self,
        destination: BindingDestination,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let origin = self.new_fresh_origin();
        self.emit_binding_write(destination, source, event_ids)?;
        let event = EventKind::Fresh {
            destination,
            origin,
        };
        self.emit_event(event_ids, *source, event);
        Ok(())
    }

    fn emit_rebind_write(
        &mut self,
        destination: BindingDestination,
        value: super::events::RebindValue,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        self.emit_binding_write(destination, source, event_ids)?;
        self.emit_event(event_ids, *source, EventKind::Rebind { destination, value });
        Ok(())
    }

    fn emit_write(
        &mut self,
        place: PlaceId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        self.emit_access(place, UseKind::Write, source, event_ids)
    }

    fn emit_binding_write(
        &mut self,
        destination: BindingDestination,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        self.emit_access(
            destination.place(),
            UseKind::BindingWrite(destination),
            source,
            event_ids,
        )
    }

    fn emit_read(
        &mut self,
        place: PlaceId,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        self.emit_access(place, UseKind::Read, source, event_ids)
    }

    fn emit_access(
        &mut self,
        place: PlaceId,
        kind: UseKind,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
    ) -> Result<(), InfrastructureFailure> {
        let definition = kind.is_write()
            && self
                .places
                .get(place.index())
                .is_some_and(|place| place.projections.is_empty());
        self.emit_access_with_definition(place, kind, source, event_ids, definition)
    }

    fn emit_access_with_definition(
        &mut self,
        place: PlaceId,
        kind: UseKind,
        source: &EventSource,
        event_ids: &mut Vec<EventId>,
        definition: bool,
    ) -> Result<(), InfrastructureFailure> {
        let point = self.new_point(self.current_problem_block()?, *source);
        let use_id = self.next_use_id()?;
        self.uses.push(Use {
            id: use_id,
            point,
            place,
            kind,
            definition,
        });
        let event_id = self.next_event_id()?;
        self.events.push(Event::new(
            event_id,
            point,
            EventKind::Access { use_id },
            *source,
        ));
        event_ids.push(event_id);
        Ok(())
    }

    fn emit_event(
        &mut self,
        event_ids: &mut Vec<EventId>,
        source: EventSource,
        kind: EventKind,
    ) -> EventId {
        let point = self.new_point(
            self.current_problem_block
                .expect("Boracle event emission requires an active CFG block"),
            source,
        );
        let event_id = EventId::new(self.events.len() as u32);
        self.events.push(Event::new(event_id, point, kind, source));
        event_ids.push(event_id);
        event_id
    }

    fn local_parameter_accesses(
        &self,
        function: &HirFunction,
        argument_count: usize,
    ) -> Result<Vec<AccessKind>, InfrastructureFailure> {
        if function.params.len() != argument_count {
            return Err(internal_failure(format!(
                "Boracle local call {:?} has {} arguments but its HIR function has {} parameters",
                function.id,
                argument_count,
                function.params.len()
            )));
        }

        let mut accesses = Vec::with_capacity(function.params.len());
        for parameter in &function.params {
            let local = self
                .module
                .blocks
                .iter()
                .flat_map(|block| block.locals.iter())
                .find(|local| local.id == *parameter)
                .ok_or_else(|| {
                    internal_failure(format!(
                        "Boracle local call {:?} cannot resolve parameter local {:?}",
                        function.id, parameter
                    ))
                })?;
            accesses.push(if local.mutable {
                AccessKind::Exclusive
            } else {
                AccessKind::Shared
            });
        }
        Ok(accesses)
    }

    fn new_fresh_origin(&mut self) -> ValueOriginId {
        self.new_origin(OriginKind::Fresh)
    }

    fn new_copy_origin(&mut self) -> ValueOriginId {
        let unknown = self.ensure_unknown_origin();
        self.new_origin(OriginKind::Copy(vec![unknown].into_boxed_slice()))
    }

    fn new_projection_origin(&mut self, projection: ProjectionElem) -> ValueOriginId {
        let unknown = self.ensure_unknown_origin();
        self.new_origin(OriginKind::Projection {
            source: unknown,
            projection,
        })
    }

    fn ensure_unknown_origin(&mut self) -> ValueOriginId {
        if let Some(origin) = self.unknown_origin {
            return origin;
        }
        let origin = ValueOriginId::new(self.origins.len() as u32);
        self.origins.push(ValueOrigin::unknown(origin));
        self.unknown_origin = Some(origin);
        origin
    }

    fn new_origin(&mut self, kind: OriginKind) -> ValueOriginId {
        let id = ValueOriginId::new(self.origins.len() as u32);
        self.origins.push(ValueOrigin::new(id, kind));
        id
    }

    fn new_point(&mut self, block: BlockId, source: EventSource) -> PointId {
        let id = PointId::new(self.points.len() as u32);
        self.points.push(ProgramPoint::with_source(
            id,
            block,
            self.next_block_ordinal(block),
            source,
        ));
        id
    }

    fn next_block_ordinal(&self, block: BlockId) -> u32 {
        self.points
            .iter()
            .filter(|point| point.block == block)
            .count() as u32
    }

    fn next_use_id(&self) -> Result<super::ids::UseId, InfrastructureFailure> {
        Ok(super::ids::UseId::new(dense_u32(
            self.uses.len(),
            "normalized use",
        )?))
    }

    fn next_event_id(&self) -> Result<EventId, InfrastructureFailure> {
        Ok(EventId::new(dense_u32(
            self.events.len(),
            "normalized event",
        )?))
    }

    fn next_call_id(&self) -> Result<CallId, InfrastructureFailure> {
        Ok(CallId::new(dense_u32(self.calls.len(), "normalized call")?))
    }

    fn current_problem_block(&self) -> Result<BlockId, InfrastructureFailure> {
        self.current_problem_block
            .ok_or_else(|| internal_failure("Boracle problem extraction has no current CFG block"))
    }

    fn problem_block(&self, block: HirBlockId) -> Result<BlockId, InfrastructureFailure> {
        self.problem_block_by_hir
            .get(&block.0)
            .copied()
            .ok_or_else(|| {
                internal_failure(format!("unknown normalized target for HIR block {block:?}"))
            })
    }

    fn hir_block(&self, block: HirBlockId) -> Result<&HirBlock, InfrastructureFailure> {
        self.block_by_id
            .get(&block.0)
            .copied()
            .ok_or_else(|| internal_failure(format!("unknown HIR block {block:?}")))
    }

    fn binding_for_local(&self, local: LocalId) -> Result<BindingId, InfrastructureFailure> {
        self.binding_by_local
            .get(&local.0)
            .copied()
            .ok_or_else(|| internal_failure(format!("unknown HIR local {local:?}")))
    }

    fn block_source(&self, block: HirBlockId) -> EventSource {
        EventSource {
            hir_node: None,
            span: self
                .module
                .side_table
                .hir_source_span_for_hir(
                    crate::compiler_frontend::hir::hir_side_table::HirLocation::Block(block),
                )
                .or_else(|| {
                    self.module.side_table.ast_span_for_hir(
                        crate::compiler_frontend::hir::hir_side_table::HirLocation::Block(block),
                    )
                }),
        }
    }

    fn terminator_source(&self, block: HirBlockId) -> EventSource {
        EventSource {
            hir_node: None,
            span: self.module.side_table.terminator_span(block).copied(),
        }
    }

    fn value_source(&self, expression_id: HirValueId, fallback: &EventSource) -> EventSource {
        let expression = self.module.expressions.expression(expression_id);
        EventSource {
            hir_node: None,
            span: expression.span.or(fallback.span),
        }
    }

    fn region_contains(
        &self,
        ancestor: crate::compiler_frontend::hir::ids::RegionId,
        candidate: crate::compiler_frontend::hir::ids::RegionId,
    ) -> bool {
        let mut current = Some(candidate);
        let mut seen = BTreeSet::new();
        while let Some(region) = current {
            if !seen.insert(region.0) {
                return false;
            }
            if region == ancestor {
                return true;
            }
            current = self
                .module
                .regions
                .iter()
                .find(|entry| entry.id() == region)
                .and_then(|entry| entry.parent());
        }
        false
    }

    fn sorted_problem_targets(
        &self,
        targets: impl Iterator<Item = HirBlockId>,
    ) -> Result<Box<[BlockId]>, InfrastructureFailure> {
        let mut targets = targets
            .map(|target| self.problem_block(target))
            .collect::<Result<Vec<_>, _>>()?;
        targets.sort_by_key(|target| target.raw());
        targets.dedup();
        Ok(targets.into_boxed_slice())
    }
}

fn map_call_effect(op: HirMapOp, argument_count: usize) -> (Vec<AccessKind>, CallResultProvenance) {
    let receiver_access = if op.requires_mutable_receiver() {
        AccessKind::Exclusive
    } else {
        AccessKind::Shared
    };
    let mut accesses = Vec::with_capacity(argument_count + 1);
    accesses.push(receiver_access);
    accesses.extend(std::iter::repeat_n(AccessKind::Shared, argument_count));
    let provenance = match op {
        HirMapOp::Get => CallResultProvenance::AliasParams(vec![0].into_boxed_slice()),
        HirMapOp::Remove => CallResultProvenance::Unknown(CallResultUnknownReason::OpaqueExternal),
        HirMapOp::Contains | HirMapOp::Set | HirMapOp::Clear | HirMapOp::Length => {
            CallResultProvenance::Fresh
        }
    };
    (accesses, provenance)
}

fn binding_destination(destination: HirLocalDestination, place: PlaceId) -> BindingDestination {
    match destination {
        HirLocalDestination::Define(_) => BindingDestination::Define(place),
        HirLocalDestination::Update(_) => BindingDestination::Update(place),
    }
}

fn dense_id(index: usize, owner: &str) -> Result<BlockId, InfrastructureFailure> {
    Ok(BlockId::new(dense_u32(index, owner)?))
}

fn dense_u32(index: usize, owner: &str) -> Result<u32, InfrastructureFailure> {
    u32::try_from(index)
        .map_err(|_| internal_failure(format!("{owner} table is larger than u32::MAX rows")))
}

fn internal_failure(message: impl Into<Box<str>>) -> InfrastructureFailure {
    InfrastructureFailure::internal(CompilerStage::BorrowChecking, message)
}
