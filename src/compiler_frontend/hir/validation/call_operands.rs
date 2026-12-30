//! Authored call operand occurrences and their structural scope lifetimes.

use super::HirValidator;
use super::channels::map_builtin_op;
use crate::compiler_frontend::builtins::CollectionBuiltinOp;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::expressions::{
    HirExpressionKind, HirMapOp, HirVariantCarrier, OPTION_SOME_VARIANT_INDEX, ValueKind,
};
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandCallee, CallOperandDispatch, CallOperandEdge, CallOperandSchedule, CallOperandSite,
    CallOperandStage, CallOperandStageKind, CallOperandSuccessor, HirLocalOriginKind, HirLocation,
    call_operand_error,
};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirNodeId, HirValueId, LocalId};
use crate::compiler_frontend::hir::statements::{
    CallOperandSiteId, HirStatement, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::hir::utils::{is_terminal, try_for_each_call_operand_successor};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;

impl HirValidator<'_> {
    pub(super) fn validate_call_operands(&self) -> Result<(), InfrastructureFailure> {
        let schedule = self.module.side_table.call_operands();
        if schedule.is_empty() {
            return Ok(());
        }

        let owners: FxHashSet<_> = schedule.sites().map(|(_, site)| site.owner).collect();
        let mut statement_anchors = FxHashMap::default();
        for block in &self.module.blocks {
            for statement in &block.statements {
                if schedule.at_stage(statement.id).is_some()
                    || schedule
                        .at_dispatch(CallOperandDispatch::Statement(statement.id))
                        .is_some()
                    || !schedule.implicit_failure_exits(statement.id).is_empty()
                {
                    statement_anchors.insert(statement.id, statement);
                }
            }
        }

        let mut stable_locals = FxHashMap::default();
        let mut stage_order = FxHashMap::default();
        let mut stage_counts = FxHashMap::default();
        for (id, site) in schedule.sites() {
            if !self.function_ids.contains(&site.owner) {
                return Err(call_operand_error("site has no function owner"));
            }
            let collection = self.validate_operand_callee(site)?;
            let mut previous_rank = None;
            let authored_rank: FxHashMap<_, _> = site
                .authored_slots()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(rank, &slot)| (slot, rank))
                .collect();
            let mut stage_count = 0;
            for stage in site.stages() {
                let slot = stage.key.abi_slot;
                let rank = authored_rank.get(&slot).copied().unwrap_or(slot as usize);
                if stage.key.site != id
                    || slot >= site.arity
                    || previous_rank.is_some_and(|last| last >= rank)
                {
                    return Err(call_operand_error(
                        "stages are not in distinct authored slots",
                    ));
                }
                if let Some(op) = collection {
                    let exclusive = slot == 0 && op.requires_mutable_receiver();
                    let compatible = if exclusive {
                        matches!(
                            stage.kind,
                            CallOperandStageKind::Whole | CallOperandStageKind::ProjectedPin
                        )
                    } else {
                        matches!(
                            stage.kind,
                            CallOperandStageKind::SharedPin | CallOperandStageKind::Value
                        )
                    };
                    if !compatible {
                        return Err(call_operand_error(
                            "collection stage access disagrees with the builtin operand",
                        ));
                    }
                }
                previous_rank = Some(rank);
                stage_order.insert(stage.statement, stage_count);
                stage_count += 1;
                let statement = statement_anchors
                    .get(&stage.statement)
                    .ok_or_else(|| call_operand_error("stage references a missing statement"))?;
                self.require_operand_owner(
                    self.statement_block_by_id[&stage.statement],
                    site.owner,
                )?;
                if let Some(local) = self.validate_operand_stage(statement, stage)?
                    && stable_locals.insert(local, statement.id).is_some()
                {
                    return Err(call_operand_error(
                        "a staged presentation has two definitions",
                    ));
                }
            }
            stage_counts.insert(id, stage_count);
            if stage_count == 0 && (site.authored_slots().is_none() || site.dispatch.is_none()) {
                return Err(call_operand_error(
                    "site has neither staged operands nor a dispatched permutation",
                ));
            }
            if let Some(dispatch) = site.dispatch {
                match dispatch {
                    CallOperandDispatch::Statement(id) => {
                        let statement = statement_anchors.get(&id).ok_or_else(|| {
                            call_operand_error("dispatch references a missing statement")
                        })?;
                        self.require_operand_owner(self.statement_block_by_id[&id], site.owner)?;
                        match &statement.kind {
                            HirStatementKind::Call { target, args, .. } => {
                                self.validate_operand_dispatch(
                                    site,
                                    Callee::Callable(target),
                                    None,
                                    self.value_ids(*args)?,
                                )?;
                            }
                            HirStatementKind::MapOp {
                                op, receiver, args, ..
                            } => {
                                self.validate_operand_dispatch(
                                    site,
                                    Callee::Map(*op),
                                    Some(*receiver),
                                    self.value_ids(*args)?,
                                )?;
                            }
                            _ => {
                                return Err(call_operand_error(
                                    "statement dispatch does not name a call",
                                ));
                            }
                        }
                    }
                    CallOperandDispatch::Terminator(block) => {
                        let block = self.block_by_id(block)?;
                        self.require_operand_owner(block.id, site.owner)?;
                        match &block.terminator {
                            HirTerminator::Invoke {
                                operation: HirFallibleOperation::Call { target, args },
                                ..
                            }
                            | HirTerminator::NeverCall { target, args } => {
                                self.validate_operand_dispatch(
                                    site,
                                    Callee::Callable(target),
                                    None,
                                    self.value_ids(*args)?,
                                )?;
                            }
                            HirTerminator::Invoke {
                                operation: HirFallibleOperation::MapOp { op, receiver, args },
                                ..
                            } => {
                                self.validate_operand_dispatch(
                                    site,
                                    Callee::Map(*op),
                                    Some(*receiver),
                                    self.value_ids(*args)?,
                                )?;
                            }
                            _ => {
                                return Err(call_operand_error(
                                    "terminator dispatch does not name a call",
                                ));
                            }
                        }
                    }
                }
            }
        }

        for (edge, sites) in schedule.exit_rows() {
            let block = self.block_by_id(edge.source)?;
            let mut exists =
                edge.successor == CallOperandSuccessor::Terminal && is_terminal(&block.terminator);
            try_for_each_call_operand_successor(&block.terminator, |successor, _| {
                exists |= successor == edge.successor;
                Ok::<_, InfrastructureFailure>(())
            })?;
            if !exists {
                return Err(call_operand_error(
                    "exit references a missing successor occurrence",
                ));
            }
            self.validate_operand_exit_owners(schedule, block.id, sites)?;
        }
        for (id, sites) in schedule.implicit_failure_exit_rows() {
            let statement = statement_anchors.get(&id).ok_or_else(|| {
                call_operand_error("implicit failure exit references a missing statement")
            })?;
            if !statement.kind.has_implicit_failure() {
                return Err(call_operand_error(
                    "implicit failure exit names a non-failing statement",
                ));
            }
            self.validate_operand_exit_owners(schedule, self.statement_block_by_id[&id], sites)?;
        }
        if !stable_locals.is_empty() {
            for block in &self.module.blocks {
                if owners.contains(&self.block_owner_by_id[&block.id]) {
                    validate_stable_local_writes(block, &stable_locals)?;
                }
            }
        }
        // Permutations without stages have no persistent operand state.
        if stage_order.is_empty() {
            return Ok(());
        }
        self.validate_operand_scopes(schedule, &owners, &stage_order, &stage_counts)
    }

    fn require_operand_owner(
        &self,
        block: BlockId,
        owner: FunctionId,
    ) -> Result<(), InfrastructureFailure> {
        if self.block_owner_by_id.get(&block) != Some(&owner) {
            return Err(call_operand_error(
                "occurrence and site have different function owners",
            ));
        }
        Ok(())
    }

    fn validate_operand_exit_owners(
        &self,
        schedule: &CallOperandSchedule,
        source: BlockId,
        sites: &[CallOperandSiteId],
    ) -> Result<(), InfrastructureFailure> {
        for &site in sites {
            let row = schedule
                .site(site)
                .ok_or_else(|| call_operand_error("unknown exit site"))?;
            self.require_operand_owner(source, row.owner)?;
            if row.stages().next().is_none() {
                return Err(call_operand_error(
                    "exit names a permutation with no acquired operands",
                ));
            }
        }
        Ok(())
    }

    fn validate_operand_callee(
        &self,
        site: &CallOperandSite,
    ) -> Result<Option<CollectionBuiltinOp>, InfrastructureFailure> {
        let collection = match &site.callee {
            CallOperandCallee::Callable(CallTarget::External(id)) => {
                CollectionBuiltinOp::from_external_function_id(*id)
            }
            _ => None,
        };
        let arity = match &site.callee {
            CallOperandCallee::Map(op) => {
                if site
                    .authored_slots()
                    .is_some_and(|slots| slots.first() != Some(&0))
                {
                    return Err(call_operand_error(
                        "map receiver is not the first authored operand",
                    ));
                }
                Some(map_builtin_op(*op).rule((), (), (), ()).arguments.len() + 1)
            }
            CallOperandCallee::Callable(CallTarget::External(id)) => {
                if let Some(op) = collection {
                    if site
                        .authored_slots()
                        .is_some_and(|slots| slots.first() != Some(&0))
                    {
                        return Err(call_operand_error(
                            "collection receiver is not the first authored operand",
                        ));
                    }
                    Some(op.rule((), ()).arguments.len() + 1)
                } else {
                    Some(
                        self.external_packages
                            .get_function_by_id(*id)
                            .ok_or_else(|| call_operand_error("unknown external callee"))?
                            .parameters
                            .len(),
                    )
                }
            }
            CallOperandCallee::Callable(target) => {
                if let Some(id) = self.local_call_target(target) {
                    Some(
                        self.module
                            .functions
                            .iter()
                            .find(|function| function.id == id)
                            .ok_or_else(|| call_operand_error("unknown local callee"))?
                            .params
                            .len(),
                    )
                } else {
                    // Nonlocal result contracts do not publish parameter arity. The actual
                    // call, when retained, supplies the full ABI argument vector below.
                    None
                }
            }
        };
        if arity.is_some_and(|arity| arity != site.arity as usize) {
            return Err(call_operand_error(
                "callee arity disagrees with scheduled arity",
            ));
        }
        Ok(collection)
    }

    fn validate_operand_dispatch(
        &self,
        site: &CallOperandSite,
        callee: Callee<'_>,
        receiver: Option<HirValueId>,
        arguments: &[HirValueId],
    ) -> Result<(), InfrastructureFailure> {
        let same_callee = match (&site.callee, callee) {
            (CallOperandCallee::Callable(expected), Callee::Callable(actual)) => expected == actual,
            (CallOperandCallee::Map(expected), Callee::Map(actual)) => *expected == actual,
            _ => false,
        };
        if !same_callee || site.arity as usize != arguments.len() + usize::from(receiver.is_some())
        {
            return Err(call_operand_error(
                "dispatch callee or ABI arity disagrees with site",
            ));
        }
        for stage in site.stages() {
            let actual = match (receiver, stage.key.abi_slot) {
                (Some(receiver), 0) => Some(receiver),
                (Some(_), slot) => arguments.get(slot as usize - 1).copied(),
                (None, slot) => arguments.get(slot as usize).copied(),
            };
            if actual != Some(stage.presentation) {
                return Err(call_operand_error(
                    "staged presentation is not the ABI operand at its slot",
                ));
            }
        }
        Ok(())
    }

    fn validate_operand_stage(
        &self,
        statement: &HirStatement,
        stage: &CallOperandStage,
    ) -> Result<Option<LocalId>, InfrastructureFailure> {
        let anchor = Some(HirLocation::Statement(statement.id));
        let presentation = self.expression_row(stage.presentation)?;
        let mismatch = || call_operand_error("stage anchor and presentation do not match its kind");
        if stage.kind == CallOperandStageKind::Whole {
            let HirExpressionKind::Load(place) = presentation.kind else {
                return Err(mismatch());
            };
            // A reservation for a generated fresh holder may have no authored place to label.
            if !matches!(statement.kind, HirStatementKind::ReserveCallOperand { key, operand }
                if key == stage.key && operand == stage.presentation)
                || (statement.span.is_none()
                    && self.module.side_table.local_origin_kind(place.root)
                        != Some(HirLocalOriginKind::CompilerFreshMutableArg))
                || presentation.value_kind != ValueKind::Place
                || !place.projections.is_empty()
            {
                return Err(mismatch());
            }
            return Ok(None);
        }

        let HirStatementKind::Write {
            target: HirWriteTarget::DefineLocal(local),
            value,
        } = statement.kind
        else {
            return Err(mismatch());
        };
        // A shared place may have been wrapped in an implicit `some` at the ABI.
        self.validate_expression(stage.presentation, anchor)?;
        let reload = if stage.kind == CallOperandStageKind::SharedPin
            && let HirExpressionKind::VariantConstruct {
                carrier: HirVariantCarrier::Option,
                variant_index: OPTION_SOME_VARIANT_INDEX,
                fields,
            } = presentation.kind
        {
            let [field] = self.variant_fields(fields)? else {
                return Err(mismatch());
            };
            if presentation.value_kind != ValueKind::RValue {
                return Err(mismatch());
            }
            self.expression_row(field.value)?
        } else {
            presentation
        };
        let input = self.expression_row(value)?;
        if !matches!(reload.kind, HirExpressionKind::Load(place)
            if place.root == local && place.projections.is_empty())
            || reload.ty != input.ty
        {
            return Err(mismatch());
        }
        let local_block = self.block_by_id(self.local_block_by_id[&local])?;
        let declaration = local_block
            .locals
            .iter()
            .find(|decl| decl.id == local)
            .ok_or_else(mismatch)?;
        let compatible = match stage.kind {
            CallOperandStageKind::Whole => unreachable!("whole operand handled above"),
            CallOperandStageKind::ProjectedPin => {
                declaration.mutable
                    && reload.value_kind == ValueKind::Place
                    && input.value_kind == ValueKind::Place
                    && matches!(input.kind, HirExpressionKind::Load(place) if !place.projections.is_empty())
            }
            CallOperandStageKind::SharedPin => {
                !declaration.mutable
                    && reload.value_kind == ValueKind::RValue
                    && matches!(input.kind, HirExpressionKind::Load(_))
            }
            CallOperandStageKind::Value => reload.value_kind == ValueKind::RValue,
            CallOperandStageKind::FreshMutableValue => {
                declaration.mutable
                    && reload.value_kind == ValueKind::RValue
                    && self.module.side_table.local_origin_kind(local)
                        == Some(HirLocalOriginKind::CompilerFreshMutableArg)
            }
        };
        if !compatible {
            return Err(mismatch());
        }
        Ok(Some(local))
    }

    fn validate_operand_scopes(
        &self,
        schedule: &CallOperandSchedule,
        owners: &FxHashSet<FunctionId>,
        stage_order: &FxHashMap<HirNodeId, usize>,
        stage_counts: &FxHashMap<CallOperandSiteId, usize>,
    ) -> Result<(), InfrastructureFailure> {
        let mut catches = FxHashMap::default();
        for record in &self.module.catch_protected_calls {
            if owners.contains(&record.owner)
                && catches
                    .insert(record.statement, record.handler.block)
                    .is_some()
            {
                return Err(call_operand_error(
                    "statement has competing pending catch edges",
                ));
            }
        }
        let mut scopes = ScopeFlow::default();
        let mut started_without_dispatch = FxHashSet::default();
        let mut abandoned = FxHashSet::default();
        for function in &self.module.functions {
            if owners.contains(&function.id) {
                scopes.merge(function.entry, &[])?;
            }
        }
        while let Some(id) = scopes.pending.pop_front() {
            scopes.queued.remove(&id);
            let block = self.block_by_id(id)?;
            let mut active = scopes.incoming[&id].clone();
            for statement in &block.statements {
                if let Some(stage) = schedule.at_stage(statement.id) {
                    acquire(&mut active, stage.key.site, stage_order[&statement.id])?;
                    if schedule.site(stage.key.site).unwrap().dispatch.is_none() {
                        started_without_dispatch.insert(stage.key.site);
                    }
                }
                if let Some(site) =
                    schedule.at_dispatch(CallOperandDispatch::Statement(statement.id))
                {
                    consume(&mut active, site, stage_counts[&site])?;
                }
                let failure_exits = schedule.implicit_failure_exits(statement.id);
                if let Some(&handler) = catches.get(&statement.id) {
                    // A catch root inherits the state at its actual producer, not the state
                    // on function entry or after the producer's success continuation.
                    scopes.merge(
                        handler,
                        after_exits(&active, failure_exits, &mut abandoned)?,
                    )?;
                } else if !failure_exits.is_empty() {
                    require_closed(after_exits(&active, failure_exits, &mut abandoned)?)?;
                }
            }
            if let Some(site) = schedule.at_dispatch(CallOperandDispatch::Terminator(id)) {
                consume(&mut active, site, stage_counts[&site])?;
            }
            let exits = |successor| {
                schedule.exits(CallOperandEdge {
                    source: id,
                    successor,
                })
            };
            if is_terminal(&block.terminator) {
                require_closed(after_exits(
                    &active,
                    exits(CallOperandSuccessor::Terminal),
                    &mut abandoned,
                )?)?;
            }
            try_for_each_call_operand_successor(&block.terminator, |successor, target| {
                scopes.merge(
                    target,
                    after_exits(&active, exits(successor), &mut abandoned)?,
                )
            })?;
        }
        if !started_without_dispatch.is_subset(&abandoned) {
            return Err(call_operand_error(
                "a site without dispatch has no abandonment path",
            ));
        }
        Ok(())
    }
}

enum Callee<'a> {
    Callable(&'a CallTarget),
    Map(HirMapOp),
}

fn validate_stable_local_writes(
    block: &crate::compiler_frontend::hir::blocks::HirBlock,
    stable: &FxHashMap<LocalId, HirNodeId>,
) -> Result<(), InfrastructureFailure> {
    let check = |local, at| {
        if stable
            .get(&local)
            .is_some_and(|&definition| Some(definition) != at)
        {
            return Err(call_operand_error(
                "staged presentation local has another definition or write",
            ));
        }
        Ok(())
    };
    for statement in &block.statements {
        match &statement.kind {
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(local),
                ..
            } => {
                check(*local, Some(statement.id))?;
            }
            HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(place),
                ..
            } if place.projections.is_empty() => {
                check(place.root, None)?;
            }
            HirStatementKind::Call { results, .. } => {
                for result in results {
                    check(result.local(), None)?;
                }
            }
            HirStatementKind::MapOp {
                result: Some(result),
                ..
            }
            | HirStatementKind::NumericOp { result, .. }
            | HirStatementKind::FastStoreConversion { result, .. }
            | HirStatementKind::LoopStepFailure { result, .. }
            | HirStatementKind::FormatFloat { result, .. }
            | HirStatementKind::ValidateFloat { result, .. } => check(result.local(), None)?,
            HirStatementKind::RangeCandidate {
                candidate_result,
                in_range_result,
                ..
            } => {
                check(candidate_result.local(), None)?;
                check(in_range_result.local(), None)?;
            }
            _ => {}
        }
    }
    match &block.terminator {
        HirTerminator::Jump { args, .. } => {
            for argument in args {
                check(argument.destination, None)?;
            }
        }
        HirTerminator::Invoke {
            success_results,
            error_result,
            ..
        } => {
            for &local in success_results {
                check(local, None)?;
            }
            check(*error_result, None)?;
        }
        _ => {}
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Progress {
    site: CallOperandSiteId,
    // Joins can disagree on how much of an inner evaluation ran before abandonment.
    // Only an exact count can advance to another start or reach dispatch.
    min: usize,
    max: usize,
}

type Active = Vec<Progress>;

#[derive(Default)]
struct ScopeFlow {
    incoming: FxHashMap<BlockId, Active>,
    pending: VecDeque<BlockId>,
    queued: FxHashSet<BlockId>,
}

impl ScopeFlow {
    fn merge(&mut self, target: BlockId, active: &[Progress]) -> Result<(), InfrastructureFailure> {
        use std::collections::hash_map::Entry;
        let changed = match self.incoming.entry(target) {
            Entry::Vacant(entry) => {
                entry.insert(active.to_vec());
                true
            }
            Entry::Occupied(mut entry) => {
                let existing = entry.get_mut();
                if !existing
                    .iter()
                    .map(|scope| scope.site)
                    .eq(active.iter().map(|scope| scope.site))
                {
                    return Err(call_operand_error(
                        "incoming edges disagree on open call operand scopes",
                    ));
                }
                let mut changed = false;
                for (left, right) in existing.iter_mut().zip(active) {
                    let min = left.min.min(right.min);
                    let max = left.max.max(right.max);
                    changed |= (min, max) != (left.min, left.max);
                    left.min = min;
                    left.max = max;
                }
                changed
            }
        };
        if changed && self.queued.insert(target) {
            self.pending.push_back(target);
        }
        Ok(())
    }
}

fn acquire(
    active: &mut Active,
    site: CallOperandSiteId,
    order: usize,
) -> Result<(), InfrastructureFailure> {
    if order == 0 {
        if active.iter().any(|scope| scope.site == site) {
            return Err(call_operand_error(
                "operand stage re-enters an already active site",
            ));
        }
        active.push(Progress {
            site,
            min: 1,
            max: 1,
        });
    } else if let Some(last) = active.last_mut()
        && last.site == site
        && last.min == order
        && last.max == order
    {
        last.min += 1;
        last.max += 1;
    } else {
        return Err(call_operand_error(
            "operand stage is repeated or missing an earlier stage",
        ));
    }
    Ok(())
}

fn consume(
    active: &mut Active,
    site: CallOperandSiteId,
    stage_count: usize,
) -> Result<(), InfrastructureFailure> {
    if stage_count == 0 {
        return Ok(());
    }
    if !active
        .last()
        .is_some_and(|last| last.site == site && last.min == stage_count && last.max == stage_count)
    {
        return Err(call_operand_error(
            "dispatch lacks exactly one active acquisition of each stage",
        ));
    }
    active.pop();
    Ok(())
}

fn after_exits<'a>(
    mut active: &'a [Progress],
    exits: &[CallOperandSiteId],
    abandoned: &mut FxHashSet<CallOperandSiteId>,
) -> Result<&'a [Progress], InfrastructureFailure> {
    for &site in exits {
        if let Some((last, rest)) = active.split_last()
            && last.site == site
        {
            abandoned.insert(site);
            active = rest;
        } else if active.iter().any(|scope| scope.site == site) {
            return Err(call_operand_error(
                "edge exits are not an innermost-first scope suffix",
            ));
        }
    }
    Ok(active)
}

fn require_closed(active: &[Progress]) -> Result<(), InfrastructureFailure> {
    if !active.is_empty() {
        return Err(call_operand_error(
            "terminal path leaves operand scopes open",
        ));
    }
    Ok(())
}
