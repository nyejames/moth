//! Statement-level borrow transfer rules.
//!
//! WHAT: applies borrow effects for HIR statements and records statement/value facts.
//! WHY: keeping statement transfer separate from traversal helpers makes the block transfer
//! entrypoint easier to inspect without changing the borrow-analysis model.

use super::super::call_semantics::CallReturns;
use super::super::facts::{ValueFactBuffer, roots_to_local_ids};
use super::call::{
    CallResultTransfer, record_executed_retention, transfer_call_arguments_and_result,
    transfer_immediate_call, transfer_plain_operation,
};
use super::collection::{CallStorage, map_call_arguments};
use super::layer::LayerValueContext;
use super::operand_index::StatementAccessTracker;
use super::operands::{
    acquire_whole_call_operand, record_cell_permission, transfer_staged_definition,
    writes_entry_storage,
};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::state::layout::FunctionLayout;
use crate::compiler_frontend::analysis::borrow_checker::state::roots::RootSet;
use crate::compiler_frontend::analysis::borrow_checker::state::{BorrowState, Coverage};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::{
    AggregateTransferContext, AssignTransferContext, CallTransferContext, check_assignment,
    first_definition_index, plan_assignment, publish_assignment, record_assignment_value_reads,
    record_shared_reads_in_expression, record_shared_reads_in_place_indices,
    require_initialized_update_target, transfer_aggregate_expression_ownership,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::{
    BlockTransferStats, BorrowTransferContext, OperationView, ValidationSink,
};
use crate::compiler_frontend::analysis::borrow_checker::types::StatementBorrowFact;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_side_table::CallOperandDispatch;
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId};
use crate::compiler_frontend::hir::numeric::HirNumericOperands;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::public_call_summary::typed::lane::OrderedFreshRecipe;

pub(in crate::compiler_frontend::analysis::borrow_checker) enum AssignmentSource {
    Value,
    SelfPlace,
    Place(HirPlace),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum AssignmentRoute {
    /// Follow the source wrapper at each use.
    Link,
    /// Capture the source address at acquisition; load its current contents at each use.
    Pin,
}

impl AssignmentRoute {
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn for_source(
        source: HirPlace,
    ) -> Self {
        if source.projections.is_empty() {
            Self::Link
        } else {
            Self::Pin
        }
    }
}

/// Binding acquisition is possible only for a whole target and a place-valued load.
/// The caller still has to establish that the reaching binding is a slot.
pub(in crate::compiler_frontend::analysis::borrow_checker) fn assignment_source(
    expressions: &HirExpressionStore,
    target: &HirPlace,
    value: HirValueId,
    is_definition: bool,
) -> AssignmentSource {
    if !target.projections.is_empty() {
        return AssignmentSource::Value;
    }
    match place_load(expressions, value) {
        Some(place)
            if !is_definition && place.root == target.root && place.projections.is_empty() =>
        {
            AssignmentSource::SelfPlace
        }
        Some(place) => AssignmentSource::Place(place),
        None => AssignmentSource::Value,
    }
}

pub(super) fn place_load(expressions: &HirExpressionStore, value: HirValueId) -> Option<HirPlace> {
    let expression = expressions.expression(value);
    match &expression.kind {
        HirExpressionKind::Load(place) if expression.value_kind == ValueKind::Place => Some(*place),
        _ => None,
    }
}

pub(in crate::compiler_frontend::analysis::borrow_checker) enum DirectValueRoots {
    Unspecified,
    Empty,
    Load(HirPlace),
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn direct_value_root_source(
    expressions: &HirExpressionStore,
    value: HirValueId,
) -> DirectValueRoots {
    let expression = expressions.expression(value);
    match &expression.kind {
        HirExpressionKind::Load(_) if expression.value_kind == ValueKind::Const => {
            DirectValueRoots::Empty
        }
        HirExpressionKind::Load(place) => DirectValueRoots::Load(*place),
        HirExpressionKind::Cast {
            source,
            policy: BuiltinCastPolicyId::FoldedCollectionCapacityErasure,
        } => direct_value_root_source(expressions, *source),
        _ => DirectValueRoots::Unspecified,
    }
}

pub(crate) fn transfer_statement(
    context: &BorrowTransferContext<'_>,
    layout: &FunctionLayout,
    state: &mut BorrowState,
    block_id: BlockId,
    statement: &HirStatement,
    stats: &mut BlockTransferStats,
    value_fact_buffer: &mut ValueFactBuffer,
) -> Result<(), BorrowCheckError> {
    let mut tracker = StatementAccessTracker::new(layout.local_count());
    let conflicts_before = stats.conflicts_checked;
    let order = layout.statement_order_or_unknown(statement.id);
    let location = context.diagnostics.statement_error_span(statement);
    transfer_statement_operation(
        &mut CallTransferContext::new(
            context,
            OperationView::from_layout(layout),
            state,
            block_id,
            order,
            location,
            stats,
            Some(ValidationSink {
                layout,
                tracker: &mut tracker,
                value_facts: value_fact_buffer,
            }),
        ),
        statement,
        None,
    )?;

    check_aggregate_transfers(
        context,
        layout,
        state,
        block_id,
        statement,
        order,
        value_fact_buffer,
    )?;
    let statement_fact = StatementBorrowFact {
        shared_roots: roots_to_local_ids(layout, &tracker.shared_roots),
        mutable_roots: roots_to_local_ids(layout, &tracker.mutable_roots),
        written_roots: roots_to_local_ids(layout, &tracker.written_roots),
        conflicts_checked: stats.conflicts_checked - conflicts_before,
        values: value_fact_buffer.finish_use(layout),
    };
    stats.statement_facts.push((statement.id, statement_fact));
    Ok(())
}

pub(in super::super) fn transfer_statement_operation(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    statement: &HirStatement,
    fresh: Option<&OrderedFreshRecipe>,
) -> Result<(), BorrowCheckError> {
    let expressions = input.context.expressions;
    if fresh.is_some()
        && !matches!(statement.kind,
            HirStatementKind::Write { target: HirWriteTarget::AssignPlace(place), .. }
                if !place.projections.is_empty())
    {
        return Err(input
            .context
            .diagnostics
            .internal_error("Certified fresh step is not an executed projected assignment"));
    }
    match &statement.kind {
        HirStatementKind::Write { target, value } => {
            if let Some(stage) = input
                .context
                .call_operands
                .and_then(|schedule| schedule.at_stage(statement.id))
            {
                return transfer_staged_definition(input, *stage, target, *value);
            }
            transfer_statement_write(input, target, *value, fresh)
        }
        HirStatementKind::ReserveCallOperand { key, operand } => {
            acquire_whole_call_operand(input, *key, *operand)
        }
        HirStatementKind::Call {
            target,
            args,
            results,
        } => {
            let site = input.dispatch_site(CallOperandDispatch::Statement(statement.id));
            transfer_immediate_call(input, target, expressions.values(*args), results, site)
        }
        HirStatementKind::MapOp {
            op,
            receiver,
            args,
            result,
        } => {
            let site = input.dispatch_site(CallOperandDispatch::Statement(statement.id));
            transfer_call_arguments_and_result(
                input,
                &map_call_arguments(*op, *receiver, expressions.values(*args)),
                result.iter().copied(),
                CallReturns::Fresh,
                CallResultTransfer::Immediate,
                CallStorage::for_map_op(*op),
                site,
            )
        }
        HirStatementKind::FormatFloat { source, result, .. }
        | HirStatementKind::ValidateFloat { source, result, .. }
        | HirStatementKind::FastStoreConversion { source, result, .. } => transfer_plain_operation(
            input,
            [*source],
            std::iter::once(*result),
            CallResultTransfer::Immediate,
        ),
        HirStatementKind::NumericOp {
            operands, result, ..
        } => {
            let results = std::iter::once(*result);
            let transfer = CallResultTransfer::Immediate;
            match operands {
                HirNumericOperands::Unary { operand } => {
                    transfer_plain_operation(input, [*operand], results, transfer)
                }
                HirNumericOperands::Binary { left, right } => {
                    transfer_plain_operation(input, [*left, *right], results, transfer)
                }
            }
        }
        HirStatementKind::LoopStepFailure { result, .. } => transfer_plain_operation(
            input,
            [],
            std::iter::once(*result),
            CallResultTransfer::Immediate,
        ),
        HirStatementKind::RangeCandidate {
            current,
            step,
            end,
            candidate_result,
            in_range_result,
            ..
        } => {
            read_statement_operands(input, [*current, *step, *end])?;
            transfer_plain_operation(
                input,
                [],
                [*candidate_result, *in_range_result].into_iter(),
                CallResultTransfer::Immediate,
            )
        }
        HirStatementKind::Expr(value) | HirStatementKind::PushRuntimeFragment { value, .. } => {
            read_statement_operands(input, [*value])
        }
    }
}

pub(super) fn transfer_statement_write(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    target: &HirWriteTarget,
    value: HirValueId,
    fresh: Option<&OrderedFreshRecipe>,
) -> Result<(), BorrowCheckError> {
    let (place, is_definition) = match target {
        HirWriteTarget::DefineLocal(local) => (HirPlace::local(*local), true),
        HirWriteTarget::AssignPlace(place) => (*place, false),
    };
    let local = input.view.index_of(place.root);
    let pristine_definition = if is_definition {
        first_definition_index(
            input.view,
            input.state,
            input.block_id,
            input.current_order,
            || local,
        )
    } else {
        None
    };
    let location = input.location;
    let local_count = input.view.local_count();
    if input.validation.is_some() {
        let mut reads = input.shared_read_env(location);
        record_shared_reads_in_place_indices(
            &mut reads,
            &place,
            location,
            &mut RootSet::empty(local_count),
        )?;
        record_assignment_value_reads(&mut reads, &place, is_definition, value, location)?;
    }

    let Some(local) = local else {
        return Err(input.context.diagnostics.internal_error(format!(
            "Assignment target local '{}' is not in the active function layout",
            input.context.diagnostics.local_name(place.root)
        )));
    };
    if let Some(validation) = &input.validation
        && !is_definition
    {
        require_initialized_update_target(
            validation.layout,
            input.state,
            local,
            &input.context.diagnostics,
            location,
        )?;
    }
    let mut values = LayerValueContext {
        context: input.context,
        view: input.view,
        block_id: input.block_id,
        materialise_contents: input.validation.is_none() && input.stats.sparse,
        materialise_replacement: false,
    };
    let plan = plan_assignment(
        &values,
        input.state,
        &place,
        value,
        is_definition,
        local,
        false,
    )?;
    if let Some(validation) = &mut input.validation {
        check_assignment(
            &mut AssignTransferContext {
                context: input.context,
                layout: validation.layout,
                state: input.state,
                block_id: input.block_id,
                current_order: input.current_order,
                tracker: validation.tracker,
                value_fact_buffer: validation.value_facts,
                location,
                span: location,
                stats: input.stats,
            },
            &place,
            value,
            &plan,
        )?;
    } else {
        let ty = input.context.expressions.expression(value).ty;
        if let Some(destination) = &plan.destination {
            values.materialise_replacement = record_cell_permission(input, destination, ty)?
                || (input.permissions.is_some()
                    && destination.address.may_coverage() == Coverage::Partial);
        }
        if let Some(acquisition) = &plan.acquisition
            && acquisition.exclusive
        {
            record_cell_permission(input, &acquisition.resolved, ty)?;
        }
        if !is_definition
            && plan.destination.as_ref().is_some_and(|place| {
                writes_entry_storage(input.view, input.state, plan.local, &place.address)
            })
            && !matches!(&input.context.expressions.expression(value).kind,
                HirExpressionKind::Load(source) if *source == place)
        {
            record_executed_retention(input, value)?;
        }
    }

    publish_assignment(
        &values,
        input.state,
        &mut input.stats.observations,
        input.current_order,
        value,
        plan,
        pristine_definition,
        fresh,
    )
}

pub(super) fn read_statement_operands(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    operands: impl IntoIterator<Item = HirValueId>,
) -> Result<(), BorrowCheckError> {
    if input.validation.is_none() {
        return Ok(());
    }
    let location = input.location;
    let local_count = input.view.local_count();
    let mut reads = input.shared_read_env(location);
    for operand in operands {
        record_shared_reads_in_expression(
            &mut reads,
            operand,
            location,
            &mut RootSet::empty(local_count),
        )?;
    }
    Ok(())
}

fn check_aggregate_transfers(
    context: &BorrowTransferContext<'_>,
    layout: &FunctionLayout,
    state: &BorrowState,
    block_id: BlockId,
    statement: &HirStatement,
    statement_order: i32,
    value_fact_buffer: &mut ValueFactBuffer,
) -> Result<(), BorrowCheckError> {
    let location = || context.diagnostics.statement_error_span(statement);
    let (value, span) = match &statement.kind {
        HirStatementKind::Write { value, .. } => (*value, location()),
        HirStatementKind::Expr(value)
        | HirStatementKind::PushRuntimeFragment { value, .. }
        | HirStatementKind::FormatFloat { source: value, .. }
        | HirStatementKind::ValidateFloat { source: value, .. }
        | HirStatementKind::FastStoreConversion { source: value, .. } => (
            *value,
            context.diagnostics.value_error_span(*value, location()),
        ),
        _ => return Ok(()),
    };
    transfer_aggregate_expression_ownership(
        layout,
        state,
        value,
        block_id,
        statement_order,
        span,
        &mut AggregateTransferContext {
            diagnostics: &context.diagnostics,
            expressions: context.expressions,
            value_fact_buffer,
        },
    )
}
