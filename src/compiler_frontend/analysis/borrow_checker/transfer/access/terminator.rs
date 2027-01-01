//! Terminator-level borrow transfer rules.
//!
//! WHAT: applies borrow effects for branch, match, and return terminators.
//! WHY: terminators join control-flow analysis with expression access checks, so their
//! transfer entrypoint is kept separate from ordinary statement handling.

use super::super::super::types::{SiteValueFacts, TerminatorBorrowFact};
use super::super::facts::roots_to_local_ids;
use super::*;
use crate::compiler_frontend::analysis::borrow_checker::state::DependencySet;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::AllocId;
use crate::compiler_frontend::analysis::borrow_checker::state::layout::FunctionLayout;
use crate::compiler_frontend::hir::terminators::HirTerminator;

pub(crate) fn transfer_terminator(
    context: &BorrowTransferContext<'_>,
    layout: &FunctionLayout,
    state: &mut BorrowState,
    block_id: BlockId,
    terminator: &HirTerminator,
    stats: &mut BlockTransferStats,
    value_fact_buffer: &mut ValueFactBuffer,
) -> Result<(), BorrowCheckError> {
    let mut tracker = StatementAccessTracker::new(layout.local_count());
    // Forward the side-table authored terminator span; generated terminators stay spanless.
    let location = context.diagnostics.terminator_error_span(block_id);
    let conflicts_before = stats.conflicts_checked;
    let terminator_order = layout.terminator_order_or_unknown(block_id);
    let mut input = crate::compiler_frontend::analysis::borrow_checker::transfer::access::CallTransferContext::new(
        context,
        OperationView::from_layout(layout),
        state,
        block_id,
        terminator_order,
        location,
        stats,
        Some(ValidationSink {
            layout,
            tracker: &mut tracker,
            value_facts: value_fact_buffer,
        }),
    );
    transfer_terminator_operation(&mut input, context, terminator)?;

    stats.terminator_fact = Some((
        block_id,
        TerminatorBorrowFact {
            shared_roots: roots_to_local_ids(layout, &tracker.shared_roots),
            mutable_roots: roots_to_local_ids(layout, &tracker.mutable_roots),
            conflicts_checked: stats.conflicts_checked - conflicts_before,
            // The block transfer adds these once the terminator's aggregates are checked.
            values: SiteValueFacts::default(),
        },
    ));

    Ok(())
}

pub(in super::super) fn transfer_terminator_operation(
    input: &mut crate::compiler_frontend::analysis::borrow_checker::transfer::access::CallTransferContext<'_, '_, '_, '_, '_, '_>,
    context: &BorrowTransferContext<'_>,
    terminator: &HirTerminator,
) -> Result<(), BorrowCheckError> {
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call::{
        transfer_invoke, transfer_never_call,
    };
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::statement::read_statement_operands;

    match terminator {
        HirTerminator::Jump { args, .. } => input.read_jump_arguments(args)?,
        HirTerminator::RuntimeFailure { .. }
        | HirTerminator::Break { .. }
        | HirTerminator::Continue { .. } => {}
        HirTerminator::If { condition, .. } => read_statement_operands(input, [*condition])?,
        HirTerminator::Invoke { .. } => transfer_invoke(input, terminator)?,
        HirTerminator::Match { scrutinee, arms } => input.read_match(*scrutinee, arms)?,
        HirTerminator::Return(values) => {
            let values = context.expressions.values(*values);
            read_statement_operands(input, values.iter().copied())?;
            check_returned_captures(input, values)?;
        }
        HirTerminator::ReturnError(value) => {
            read_statement_operands(input, [*value])?;
            check_returned_captures(input, &[*value])?;
        }
        HirTerminator::AssertFailure { message: value, .. } => {
            read_statement_operands(input, [*value])?;
        }
        HirTerminator::Uninitialized => {
            return Err(context
                .diagnostics
                .internal_error("Uninitialized terminator reached borrow validation"));
        }
        HirTerminator::NeverCall { target, args } => {
            transfer_never_call(input, target, context.expressions.values(*args))?;
        }
    }
    Ok(())
}

/// Reject a callback result that this function hands to its caller while the result may still be
/// part of something a closure captured here.
///
/// WHY: the captured value ends with this function. A receiver can't rule the capture out,
///      because it never sees the closure's body.
fn check_returned_captures(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    returned: &[HirValueId],
) -> Result<(), BorrowCheckError> {
    if input.validation.is_none() || !input.state.may_lend_captures() {
        return Ok(());
    }
    let values = LayerValueContext {
        context: input.context,
        view: input.view,
        block_id: input.block_id,
        materialise_contents: false,
        materialise_replacement: false,
    };
    for &value in returned {
        if !layer::is_heap_value(input.context, value)? {
            continue;
        }
        let mut loans = DependencySet::new();
        let captured = layer::stored_values(&values, input.state, value, false)?;
        input
            .state
            .extend_possible_dependencies(&captured, &mut loans);
        if let Some(capture) = input.state.returned_capture(&loans) {
            let span = input
                .context
                .diagnostics
                .value_error_span(value, input.location);
            return Err(returned_capture_error(input, capture, span));
        }
    }
    let stored = input.state.caller_visible_loans();
    match input.state.returned_capture(&stored) {
        Some(capture) => Err(returned_capture_error(input, capture, input.location)),
        None => Ok(()),
    }
}

fn returned_capture_error(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    capture: AllocId,
    span: Option<SourceSpan>,
) -> BorrowCheckError {
    let diagnostics = &input.context.diagnostics;
    let mutable = input.view.local_mutable;
    let owner = (0..input.view.local_count()).find(|&local| {
        if diagnostics.local_origin_kind(input.view.local_ids[local])
            != Some(HirLocalOriginKind::User)
        {
            return false;
        }
        let mut place = input.state.resolve_place_path(local, mutable, []);
        input.state.load_place_content(&mut place, mutable, false);
        place
            .content
            .is_some_and(|content| content.ids.contains(&capture))
    });
    // A value declared in a finished block has no live binding left.
    let owner = owner
        .or_else(|| input.state.alloc_origin_local(capture))
        .map(|local| input.view.local_ids[local]);
    let declared = owner.and_then(|local| diagnostics.local_source_span(local));
    diagnostics.captured_value_escapes(
        owner.map_or(DiagnosticPlace::Unknown, |local| {
            diagnostics.local_place(local)
        }),
        declared.filter(|_| span.is_some()),
        span.or(declared),
    )
}
