//! Output-conditioned aggregate wrapper folding and child-result appending for TIR folds.

use crate::compiler_frontend::ast::const_values::store::{ConstStringPiece, ConstStringValue};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template_folding::FoldStep;
use crate::compiler_frontend::ast::templates::template_folding::{
    TemplateEmission, TemplateFoldResult, TirFoldContext,
};
use crate::compiler_frontend::ast::templates::tir::ids::TemplateIrNodeId;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::symbols::string_interning::StringTable;

use super::estimate::{
    FoldEstimateMode, bounded_output_estimate, estimate_tir_node_output_bytes,
    record_tir_fold_output_estimate_miss, record_tir_fold_output_intern,
};
use super::reducer::{
    FoldInsertion, FoldOutputState, FoldTraversalInput, FoldedConstTemplatePiece,
    fold_tir_node_into_buffer,
};

/// Rejects a projection that would carry an unresolved guard across a skipped wrapper.
///
/// WHAT: finds the first unresolved `if from` guard piece and returns the template-structure
///       diagnostic at that guard's authored span.
/// WHY: a skipped wrapper is one that applies only when the folded content emits output. An
///      unresolved guard emits nothing at compile time but can emit after the rebuilt template
///      is applied, so promoting it would rebuild content without the wrapper that the original
///      template would have applied. The language refuses a stored loop head whose iterations
///      hold nothing but guards.
pub(super) fn reject_guard_across_skipped_wrapper(
    pieces: &[FoldedConstTemplatePiece],
) -> Result<(), TemplateError> {
    for piece in pieces {
        match piece {
            FoldedConstTemplatePiece::SuppliedGuard { span, .. } => {
                return Err(templates::invalid_template_structure(
                    InvalidTemplateStructureReason::SuppliedGuardAcrossSkippedWrapper,
                    *span,
                )
                .into());
            }
            // Inline groups inherit structural absence. A materialised member,
            // even an empty one, already supplies output at this boundary.
            FoldedConstTemplatePiece::Member {
                inline: true, body, ..
            }
            | FoldedConstTemplatePiece::InsertChild { body, .. }
            | FoldedConstTemplatePiece::BindingTest { body, .. }
            | FoldedConstTemplatePiece::Group { body, .. } => {
                reject_guard_across_skipped_wrapper(body)?;
            }
            FoldedConstTemplatePiece::SlotLoop { source, body, .. } => {
                reject_guard_across_skipped_wrapper(source)?;
                reject_guard_across_skipped_wrapper(body)?;
            }
            // Output from the iterations reaches this boundary only through the head's wrapper.
            FoldedConstTemplatePiece::LoopHead { wrapper, .. } => {
                reject_guard_across_skipped_wrapper(wrapper)?;
            }
            FoldedConstTemplatePiece::Members(_)
            | FoldedConstTemplatePiece::Member { inline: false, .. }
            | FoldedConstTemplatePiece::Text(_)
            | FoldedConstTemplatePiece::Provenance(_)
            | FoldedConstTemplatePiece::Resource(_)
            | FoldedConstTemplatePiece::SiteRoot
            | FoldedConstTemplatePiece::GeneratedLink(_)
            | FoldedConstTemplatePiece::Slot { .. }
            | FoldedConstTemplatePiece::InsertControl { .. }
            | FoldedConstTemplatePiece::InsertValue { .. }
            | FoldedConstTemplatePiece::LoopAggregate
            | FoldedConstTemplatePiece::LoopItem { .. }
            | FoldedConstTemplatePiece::LoopIndex { .. } => {}
        }
    }
    Ok(())
}

/// Appends a child-template result to the caller's output buffer.
pub(super) fn append_template_result_to_buffer(
    result: TemplateFoldResult,
    output_state: &mut FoldOutputState,
    fold_context: &mut TirFoldContext<'_>,
) -> Result<(), TemplateError> {
    let TemplateFoldResult {
        emission,
        projection_pieces,
        refusal,
        ..
    } = result;
    if let Some(reason) = refusal {
        output_state.refusal = Some(reason);
        return Ok(());
    }

    match emission {
        TemplateEmission::NoOutput => {
            // A child can render nothing while still owning composition structure: an
            // unresolved `if from` guard contributes no output but must stay in a public
            // projection, or a rebuilt/imported wrapper would lose the guard and the slot
            // declaration it carries. Slots mark emitted output, so this arm preserves the
            // structural pieces that deliberately do not. The producing fold level already
            // charged them, so appending does not charge again.
            output_state.append_owned_pieces(projection_pieces)?;
            Ok(())
        }
        TemplateEmission::Output(output) => {
            if output_state.is_ordered() {
                return output_state.append_ordered_string(output, fold_context);
            }
            output_state.append_owned_pieces(projection_pieces)?;
            output_state.append_emission_value(&output, fold_context.string_table);
            output_state.emitted_output = true;
            Ok(())
        }
        TemplateEmission::Collection {
            items,
            emitted_output,
            ..
        } if output_state.is_ordered() => {
            if let Some(pieces) = projection_pieces {
                output_state.append_owned_pieces(Some(pieces))?;
                output_state.emitted_output |= emitted_output;
            } else if emitted_output {
                output_state.append_ordered_batch(items)?;
            }
            Ok(())
        }
        TemplateEmission::Collection { .. } => Err(
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                "An ordered child reached a text wrapper reducer.",
            )
            .into(),
        ),
    }
}

/// Folds a TIR aggregate wrapper subtree, replacing the `AggregateOutput` marker
/// with the already-folded aggregate string value.
///
/// WHAT: walks the TIR subtree that the converter built from the AST aggregate,
///       replacing its marker with the borrowed module-local structural value.
/// WHY: aggregate output is a normal TIR marker, so the shared reducer carries
///      its ordered pieces without a second render-plan representation.
pub(super) fn fold_tir_aggregate_wrapper(
    wrapper_node_id: TemplateIrNodeId,
    aggregate_output: &ConstStringValue,
    aggregate_projection: Option<&[FoldedConstTemplatePiece]>,
    output_state: &mut FoldOutputState,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<()> {
    let store = fold_input.view.store();
    let insertion = FoldInsertion::Aggregate {
        output: aggregate_output,
        projection: aggregate_projection,
    };
    if output_state.is_ordered() {
        return fold_tir_node_into_buffer(
            wrapper_node_id,
            output_state,
            fold_context,
            fold_input,
            insertion,
        );
    }
    let aggregate_output_len =
        const_string_value_text_len(aggregate_output, fold_context.string_table);
    let estimated_bytes = bounded_output_estimate(
        estimate_tir_node_output_bytes(
            store,
            wrapper_node_id,
            fold_context.string_table,
            FoldEstimateMode::Aggregate {
                output_len: aggregate_output_len,
            },
        )?,
        fold_context.template_output_limits.as_ref(),
    );
    let mut wrapper_state = FoldOutputState::bounded(estimated_bytes, fold_context, fold_input);

    fold_tir_node_into_buffer(
        wrapper_node_id,
        &mut wrapper_state,
        fold_context,
        fold_input,
        insertion,
    )?;
    if let Some(reason) = wrapper_state.refusal.take() {
        output_state.refusal = Some(reason);
        return Ok(());
    }

    output_state.merge_provenance(&wrapper_state.provenance)?;

    if !wrapper_state.emitted_output {
        return Ok(());
    }

    let actual_len = wrapper_state.output_buffer.len();
    record_tir_fold_output_estimate_miss(actual_len, estimated_bytes);
    let wrapper_projection = wrapper_state.projection_pieces.take();
    let wrapper_output = wrapper_state.into_const_string_value(fold_context.string_table);
    record_tir_fold_output_intern(actual_len);

    output_state.append_owned_pieces(wrapper_projection)?;
    output_state.append_emission_value(&wrapper_output, fold_context.string_table);
    output_state.emitted_output = true;

    Ok(())
}

/// Estimates rendered bytes without pretending structural anchors have text output.
///
/// WHAT: counts only interned text pieces in a folded value for capacity and instrumentation
///       estimates.
/// WHY: resources and site roots remain structural and must not be flattened into placeholder text.
fn const_string_value_text_len(value: &ConstStringValue, string_table: &StringTable) -> usize {
    match value {
        ConstStringValue::Text(text) => string_table.resolve(*text).len(),
        ConstStringValue::Pieces(pieces) => pieces
            .iter()
            .map(|piece| match piece {
                ConstStringPiece::Text(text) => string_table.resolve(*text).len(),
                ConstStringPiece::Resource(_)
                | ConstStringPiece::SiteRoot
                | ConstStringPiece::GeneratedLink(_) => 0,
            })
            .sum(),
    }
}
