//! Output reservation estimates for the TIR fold reducer.

use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template_folding::TemplateOutputLimits;
use crate::compiler_frontend::ast::templates::tir::ids::TemplateIrNodeId;
use crate::compiler_frontend::ast::templates::tir::node::TemplateIrNodeKind;
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::instrumentation::{AstCounter, add_ast_counter};
use crate::compiler_frontend::symbols::string_interning::StringTable;

const FOLD_LOOP_RESERVE_BYTE_CAP: usize = 64 * 1024;
const FOLD_RANGE_LOOP_RESERVE_ITERATION_CAP: usize = 256;

#[derive(Clone, Copy)]
pub(super) enum FoldEstimateMode {
    Structural,
    Aggregate { output_len: usize },
}

pub(super) fn reserve_tir_fold_output_buffer(estimated_bytes: usize) -> String {
    add_ast_counter(
        AstCounter::TemplateEstimatedFoldOutputBytes,
        estimated_bytes,
    );
    String::with_capacity(estimated_bytes)
}

pub(super) fn record_tir_fold_output_estimate_miss(actual_len: usize, estimated_bytes: usize) {
    if actual_len > estimated_bytes {
        add_ast_counter(
            AstCounter::TemplateFoldOutputEstimateMissBytes,
            actual_len - estimated_bytes,
        );
    }
}

/// Caps a reservation at a bounded consumer's remaining byte allowance.
///
/// WHY: const-function template folds must never allocate past the configured memory limit
///      before the output charge reports exhaustion. Ordinary folds have no limits.
pub(super) fn bounded_output_estimate(
    estimated_bytes: usize,
    limits: Option<&TemplateOutputLimits>,
) -> usize {
    match limits {
        Some(limits) => estimated_bytes.min(limits.max_bytes),
        None => estimated_bytes,
    }
}

pub(super) fn estimate_loop_aggregate_bytes(body_estimate: usize, iteration_count: usize) -> usize {
    body_estimate
        .saturating_mul(iteration_count)
        .min(FOLD_LOOP_RESERVE_BYTE_CAP)
}

pub(super) fn estimated_range_iteration_count(loop_limit: usize) -> usize {
    std::cmp::min(loop_limit, FOLD_RANGE_LOOP_RESERVE_ITERATION_CAP)
}

/// The number of source indices a strided const collection loop visits.
///
/// WHAT: `ceil(length / |step|)`, capped at the fold limit.
/// WHY: a signed step skips source indices, so the reservation must follow visited iterations
///      rather than the source length, exactly as the fold's cursor counts them.
pub(super) fn estimated_collection_iteration_count(
    source_len: usize,
    step: i128,
    loop_limit: usize,
) -> usize {
    if source_len == 0 {
        return 0;
    }
    // An I64 step's magnitude reaches `2^63`, which exceeds `usize` on 32-bit targets. Saturating
    // keeps the count exact: any magnitude of at least the source length visits one index.
    let magnitude = usize::try_from(step.unsigned_abs())
        .unwrap_or(usize::MAX)
        .max(1);
    let visited = source_len.div_ceil(magnitude);
    std::cmp::min(visited, loop_limit)
}

pub(super) fn record_tir_fold_output_intern(byte_len: usize) {
    add_ast_counter(AstCounter::TirFoldStringInternCalls, 1);
    add_ast_counter(AstCounter::TirFoldOutputBytes, byte_len);
    add_ast_counter(AstCounter::TemplateFoldStringInternCalls, 1);
    add_ast_counter(AstCounter::TemplateFoldOutputBytes, byte_len);
}

pub(super) fn estimate_tir_node_output_bytes(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
    string_table: &StringTable,
    mode: FoldEstimateMode,
) -> Result<usize, TemplateError> {
    let node = store
        .get_node(node_id)
        .ok_or_else(|| super::reducer::missing_node_diagnostic(node_id))?;

    match &node.kind {
        TemplateIrNodeKind::Text { text, .. } => Ok(string_table.resolve(*text).len()),
        TemplateIrNodeKind::Sequence { children } => children
            .iter()
            .map(|child| estimate_tir_node_output_bytes(store, *child, string_table, mode))
            .sum(),
        TemplateIrNodeKind::AggregateOutput => match mode {
            FoldEstimateMode::Structural => Ok(0),
            FoldEstimateMode::Aggregate { output_len } => Ok(output_len),
        },
        TemplateIrNodeKind::ChildTemplate { .. }
        | TemplateIrNodeKind::DynamicExpression { .. } => Ok(0),
        TemplateIrNodeKind::Slot { .. } | TemplateIrNodeKind::SuppliedGuard { .. } | TemplateIrNodeKind::Provenance(_) => Ok(0),
        TemplateIrNodeKind::Conditional { .. }
        | TemplateIrNodeKind::Loop { .. }
        | TemplateIrNodeKind::InsertContribution { .. } => match mode {
            FoldEstimateMode::Structural => Ok(0),
            FoldEstimateMode::Aggregate { .. } => Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
                "TIR fold: malformed aggregate wrapper subtree contains a node kind that cannot be estimated inside a wrapper.",
            )
            .into()),
        },
        TemplateIrNodeKind::RuntimeSlotSite { .. }
        | TemplateIrNodeKind::RuntimeSlotContributionSource { .. } => Err(
            InfrastructureFailure::internal(CompilerStage::AstConstruction,
                "TIR fold: runtime slot nodes cannot enter constant-fold output estimation.",
            )
            .into(),
        ),
        // A retained position is unfinished compiler scratch and must never be estimated: its
        // value is installed by body-root numeric completion before folding runs.
        TemplateIrNodeKind::RetainedNumericIntake(_) => Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
            "TIR fold: a retained numeric intake position cannot enter constant-fold output estimation.",
        )
        .into()),
    }
}
