//! Wrapper-context application and virtual wrapper insertion for TIR folds.

use crate::compiler_frontend::ast::const_values::store::{ConstStringPiece, ConstStringValue};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template_folding::FoldStep;
use crate::compiler_frontend::ast::templates::template_folding::{
    TemplateEmission, TemplateFoldResult, TirFoldContext,
};
use crate::compiler_frontend::ast::templates::tir::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::ids::{TemplateIrNodeId, TemplateWrapperSetId};
use crate::compiler_frontend::ast::templates::tir::node::TemplateIr;
use crate::compiler_frontend::ast::templates::tir::overlays::{
    TirWrapperApplicationMode, TirWrapperContext,
};
use crate::compiler_frontend::ast::templates::tir::refs::TemplateWrapperReference;
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrStore, WrapperSlotRouting, collect_tir_slot_schema_with_context,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::instrumentation::{AstCounter, add_ast_counter};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;

use super::estimate::{
    FoldEstimateMode, bounded_output_estimate, estimate_tir_node_output_bytes,
    record_tir_fold_output_estimate_miss, record_tir_fold_output_intern,
};
use super::reducer::{
    FoldInsertion, FoldOutputState, FoldTraversalInput, FoldedConstTemplatePiece,
    fold_tir_node_into_buffer, fold_tir_template_with_view, project_group,
    reject_slot_insert_template,
};

/// Applies the wrapper-context overlay for a child-template occurrence, if any.
///
/// WHAT: resolves the effective `TirWrapperContext` for `occurrence_id` and folds
///       any inherited wrapper templates around the already-folded child emission.
///       `$fresh` suppression is honored by treating a suppressed context as empty,
///       and structural no-output passes through so skipped branches and zero-iteration
///       loops do not receive wrappers.
/// WHY: wrapper-context overlays replace the structural mutation of
///      `conditional_child_wrapper_set`. Applying them at the child occurrence
///      boundary lets the same structural child template be shared under different
///      wrapper contexts without store mutation.
pub(super) fn apply_wrapper_context_overlay_to_child_emission(
    result: TemplateFoldResult,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
    context: Option<&TirWrapperContext>,
) -> FoldStep<TemplateFoldResult> {
    if result.refusal.is_some() {
        return Ok(result);
    }
    let Some(context) = context else {
        return Ok(result);
    };

    // `$fresh` suppresses parent-applied wrappers at this occurrence. The
    // inherited wrapper set is omitted from the overlay when suppressed, but
    // honor the flag explicitly in case it coexists with a wrapper set ref.
    if context.skip_parent_child_wrappers {
        return Ok(result);
    }

    let Some(wrapper_set_ref) = context.inherited_wrapper_set else {
        return Ok(result);
    };

    fold_conditional_child_wrappers_around_emission(
        Some(wrapper_set_ref),
        result,
        context.application_mode,
        false,
        fold_context,
        fold_input,
    )
}

/// Rejects a projection that would carry an unresolved guard across a skipped wrapper.
///
/// WHAT: finds the first unresolved `$supplied` guard piece and returns the template-structure
///       diagnostic at that guard's authored span.
/// WHY: a skipped wrapper is one that applies only when the folded content emits output. An
///      unresolved guard emits nothing at compile time but can emit after the rebuilt template
///      is applied, so promoting it would rebuild content without the wrapper that the original
///      template would have applied. The public piece vocabulary cannot express that condition,
///      so refusing the projection keeps the compiled interface truthful.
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
            | FoldedConstTemplatePiece::Group { body, .. } => {
                reject_guard_across_skipped_wrapper(body)?;
            }
            FoldedConstTemplatePiece::SlotLoop { source, body, .. } => {
                reject_guard_across_skipped_wrapper(source)?;
                reject_guard_across_skipped_wrapper(body)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Rejects a child occurrence whose wrappers are skipped for no output while its projection
/// still carries an unresolved guard.
///
/// WHAT: applies [`reject_guard_across_skipped_wrapper`] only when structural no-output skips a
///       non-empty `IfChildEmits` wrapper set that this fold cannot publish.
/// WHY: a template's own conditional wrapper set is republished as its public
///      `conditional_child_wrappers`, so those wrappers keep applying after rebuild. Inherited
///      occurrence overlays and nested child wrapper sets exist only inside this fold, so a
///      guard they would have wrapped cannot be projected truthfully.
fn reject_guard_across_skipped_child_wrappers(
    emission: &TemplateEmission,
    application_mode: TirWrapperApplicationMode,
    wrapper_references: &[TemplateWrapperReference],
    projection_pieces: Option<&[FoldedConstTemplatePiece]>,
    wrappers_are_projected: bool,
) -> Result<(), TemplateError> {
    if wrappers_are_projected
        || !matches!(application_mode, TirWrapperApplicationMode::IfChildEmits)
        || wrapper_references.is_empty()
        || emission.emitted_output()
    {
        return Ok(());
    }
    let Some(pieces) = projection_pieces else {
        return Ok(());
    };
    reject_guard_across_skipped_wrapper(pieces)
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
            // unresolved `$supplied` guard contributes no output but must stay in a public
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

/// Applies conditional child wrappers to an already-folded emission using
/// a virtual wrapper fold that does not push synthetic nodes into the store.
///
/// WHAT: folds each inherited wrapper template around the already-folded child
///       `ConstStringValue`, injecting the child output at the slot that the fill
///       content would route to (or appending it after slot-less wrapper
///       content). Structural no-output passes through so skipped branches or
///       zero-iteration loops do not receive output-conditioned wrappers.
///
/// WHY: the folded child remains an owned output value while wrapper structure
///      is read from the immutable TIR store. Slot injection therefore needs no
///      temporary TIR nodes or second wrapper representation.
pub(super) fn fold_conditional_child_wrappers_around_emission(
    wrappers: Option<TemplateWrapperSetId>,
    result: TemplateFoldResult,
    application_mode: TirWrapperApplicationMode,
    wrappers_are_projected: bool,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<TemplateFoldResult> {
    let Some(wrappers) = wrappers else {
        return Ok(result);
    };
    let wrapper_references = fold_input
        .view
        .store()
        .get_wrapper_set(wrappers)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("Missing conditional wrapper set {wrappers}."),
            )
        })?
        .wrappers
        .as_slice();
    let TemplateFoldResult {
        emission,
        provenance,
        projection_pieces,
        ..
    } = result;
    reject_guard_across_skipped_child_wrappers(
        &emission,
        application_mode,
        wrapper_references,
        projection_pieces.as_deref(),
        wrappers_are_projected,
    )?;
    let output = match emission {
        TemplateEmission::NoOutput => {
            if matches!(application_mode, TirWrapperApplicationMode::IfChildEmits)
                || wrapper_references.is_empty()
            {
                return Ok(TemplateFoldResult::with_projection(
                    TemplateEmission::NoOutput,
                    provenance,
                    projection_pieces,
                ));
            }

            ConstStringValue::Text(fold_context.string_table.intern(""))
        }
        TemplateEmission::Output(output) => output,
        TemplateEmission::Collection {
            collection_type,
            element_type,
            ..
        } => {
            // An unresolved inline receiver can disappear on application. The
            // completed decorators belong to the group, not its eventual rows.
            if let Some(body) = projection_pieces {
                let output = ConstructionOutput::Ordered {
                    collection_type,
                    element_type,
                };
                return Ok(TemplateFoldResult::with_projection(
                    emission,
                    provenance,
                    Some(project_group(
                        fold_context.template_output_limits.as_ref(),
                        output,
                        Some(wrappers),
                        None,
                        body,
                    )?),
                ));
            }
            let mut result = TemplateFoldResult::with_projection(emission, provenance, None);
            add_ast_counter(
                AstCounter::TemplateWrapperApplications,
                wrapper_references.len(),
            );
            for reference in wrapper_references {
                let TemplateEmission::Collection {
                    ref items,
                    emitted_output: true,
                    ..
                } = result.emission
                else {
                    break;
                };
                let routing = prepared_wrapper_slot_routing(
                    fold_context,
                    fold_input.view.store(),
                    reference,
                )?;
                let key = routing.loose_fill_target_key.as_ref().ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "An ordered child decorator lost its implicit insertion point.",
                    )
                })?;
                let view = fold_input.view.wrapper(*reference)?;
                let mut wrapped = fold_tir_template_with_view(
                    fold_context,
                    &fold_input.with_view(&view),
                    Some(FoldInsertion::OrderedSlot { key, items }),
                )?;
                wrapped.provenance.merge(&result.provenance);
                result = wrapped;
                if result.refusal.is_some() {
                    break;
                }
            }
            return Ok(result);
        }
    };

    if wrapper_references.is_empty() {
        return Ok(TemplateFoldResult::with_projection(
            TemplateEmission::Output(output),
            provenance,
            projection_pieces,
        ));
    }

    add_ast_counter(
        AstCounter::TemplateWrapperApplications,
        wrapper_references.len(),
    );

    // Iterate wrappers forward (innermost-first), folding each around the current
    // child output. The output of one wrapper becomes the input to the next, so
    // forward consumption of the innermost-to-outermost store order yields the
    // outermost wrapper as the final layer, matching the structural wrap path.
    let mut current_output = output;
    let mut current_provenance = provenance;
    let mut current_projection = projection_pieces;
    for wrapper_reference in wrapper_references.iter() {
        let wrapper_result = fold_tir_wrapper_around_child_output(
            wrapper_reference,
            current_output,
            current_provenance,
            current_projection.as_deref(),
            fold_context,
            fold_input,
        )?;
        let TemplateFoldResult {
            emission,
            provenance,
            projection_pieces,
            refusal,
        } = wrapper_result;
        if let Some(reason) = refusal {
            return Ok(TemplateFoldResult::with_projection(
                emission,
                provenance,
                projection_pieces,
            )
            .with_refusal(Some(reason)));
        }
        current_output = match emission {
            TemplateEmission::Output(output) => output,
            TemplateEmission::NoOutput => {
                return Ok(TemplateFoldResult::with_projection(
                    emission,
                    provenance,
                    projection_pieces,
                ));
            }
            TemplateEmission::Collection { .. } => {
                return Err(
                    crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                        crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                        "ordered collection fold cannot apply text wrappers",
                    )
                    .into(),
                );
            }
        };
        current_provenance = provenance;
        current_projection = projection_pieces;
    }

    Ok(TemplateFoldResult::with_projection(
        TemplateEmission::Output(current_output),
        current_provenance,
        current_projection,
    ))
}
/// Folds a single wrapper template around an already-folded child `ConstStringValue`
/// without pushing synthetic nodes into the store.
///
/// WHAT: folds the wrapper template's root, injecting the child output at the
///       slot that the fill content would route to. For slot-less wrappers the
///       child output is appended after the wrapper content. The wrapper's own
///       `conditional_child_wrapper_set` is not applied, matching the structural
///       composed/prepended template which always carried `None`.
///
/// WHY: slot-bearing wrappers inject at their loose-fill target, while slot-less
///      wrappers append the child after their own content.
fn fold_tir_wrapper_around_child_output(
    wrapper_reference: &TemplateWrapperReference,
    child_output: ConstStringValue,
    child_provenance: SyntheticInterfaceProvenance,
    child_projection: Option<&[FoldedConstTemplatePiece]>,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<TemplateFoldResult> {
    let wrapper_store = fold_input.view.store();
    let wrapper_template = wrapper_store
        .get_template(wrapper_reference.root)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR wrapper fold: wrapper template {} not found in the module store.",
                    wrapper_reference.root
                ),
            )
        })?;

    let parent_view = fold_input.view;
    let wrapper_view = parent_view.wrapper(*wrapper_reference)?;
    let wrapper_fold_input = fold_input.with_view(&wrapper_view);

    fold_tir_wrapper_with_input(
        wrapper_reference,
        wrapper_template,
        &child_output,
        child_provenance,
        child_projection,
        fold_context,
        &wrapper_fold_input,
    )
}

/// Returns one wrapper edge's slot routing, preparing it at most once per fold.
///
/// WHAT: reuses the fold context's entry for this exact wrapper reference, or collects
///       the schema from the immutable store and records its routing for later children.
/// WHY: wrapper slot schema depends only on the store and the reference's exact context.
///      Every direct child inheriting the same `$before`/`$after` composite therefore
///      asks the same structural question. Keying by the exact reference makes per-child
///      reuse a hash lookup instead of a scan over every prepared edge, without outliving
///      the fold or retaining entries for templates without inherited wrappers.
fn prepared_wrapper_slot_routing(
    fold_context: &mut TirFoldContext<'_>,
    wrapper_store: &TemplateIrStore,
    wrapper_reference: &TemplateWrapperReference,
) -> Result<WrapperSlotRouting, InfrastructureFailure> {
    if let Some(routing) = fold_context
        .prepared_wrapper_slot_routing
        .get(wrapper_reference)
    {
        return Ok(routing.clone());
    }

    let routing = collect_tir_slot_schema_with_context(
        wrapper_store,
        wrapper_reference.root,
        wrapper_reference.context,
    )?
    .wrapper_slot_routing();
    fold_context
        .prepared_wrapper_slot_routing
        .insert(*wrapper_reference, routing.clone());
    Ok(routing)
}

/// Folds one resolved wrapper template around an already-folded child.
///
/// WHAT: applies the wrapper's effective slot routing while carrying the child's
///       owned structural string value and projection through the shared reducer.
/// WHY: wrapper output must preserve resource and site-root boundaries instead of
///      flattening the child value back to ordinary text.
fn fold_tir_wrapper_with_input(
    wrapper_reference: &TemplateWrapperReference,
    wrapper_template: &TemplateIr,
    child_output: &ConstStringValue,
    child_provenance: SyntheticInterfaceProvenance,
    child_projection: Option<&[FoldedConstTemplatePiece]>,
    fold_context: &mut TirFoldContext<'_>,
    wrapper_fold_input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<TemplateFoldResult> {
    let wrapper_store = wrapper_fold_input.view.store();
    reject_slot_insert_template(&wrapper_template.kind)?;

    if wrapper_template.runtime_slot_plan.is_some() {
        return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
            "TIR wrapper fold: a runtime slot plan reached the fold reducer without a foldable preparation proof.",
        )
        .into());
    }

    let child_output_len = const_string_value_text_len(child_output, fold_context.string_table);
    let estimated_bytes = bounded_output_estimate(
        wrapper_template.summary.estimated_output_bytes + child_output_len,
        fold_context.template_output_limits.as_ref(),
    );
    let mut output_state = FoldOutputState::bounded_with_provenance(
        estimated_bytes,
        child_provenance,
        fold_context,
        wrapper_fold_input,
    );

    let routing = prepared_wrapper_slot_routing(fold_context, wrapper_store, wrapper_reference)?;

    if !routing.has_any_slots {
        // Slot-less wrappers keep their content before the inherited child.
        fold_tir_node_into_buffer(
            wrapper_template.root,
            &mut output_state,
            fold_context,
            wrapper_fold_input,
            FoldInsertion::None,
        )?;
        if output_state.refusal.is_some() {
            return Ok(super::reducer::build_emission_from_buffer(
                output_state,
                estimated_bytes,
                fold_context,
            ));
        }

        if wrapper_fold_input.projection_enabled {
            output_state.append_pieces(child_projection)?;
        }
        output_state.append_emission_value(child_output, fold_context.string_table);
        output_state.emitted_output = true;
    } else {
        // Slot-bearing wrappers inject at the loose-fill target first. Named-
        // only wrappers have no target, so their resolved slots are folded and
        // the child is appended after the wrapper content.
        let fill_target_key = routing.loose_fill_target_key.as_ref();
        let insertion = fill_target_key.map_or(FoldInsertion::None, |key| FoldInsertion::Slot {
            key,
            output: child_output,
            projection: child_projection,
        });
        fold_tir_node_into_buffer(
            wrapper_template.root,
            &mut output_state,
            fold_context,
            wrapper_fold_input,
            insertion,
        )?;
        if output_state.refusal.is_some() {
            return Ok(super::reducer::build_emission_from_buffer(
                output_state,
                estimated_bytes,
                fold_context,
            ));
        }

        if fill_target_key.is_none() {
            if wrapper_fold_input.projection_enabled {
                output_state.append_pieces(child_projection)?;
            }
            output_state.append_emission_value(child_output, fold_context.string_table);
            output_state.emitted_output = true;
        }
    }

    let actual_len = output_state.output_buffer.len();
    record_tir_fold_output_estimate_miss(actual_len, estimated_bytes);
    let provenance = std::mem::replace(
        &mut output_state.provenance,
        SyntheticInterfaceProvenance::empty(),
    );
    let projection_pieces = output_state.projection_pieces.take();
    let output = output_state.into_const_string_value(fold_context.string_table);
    record_tir_fold_output_intern(actual_len);

    Ok(TemplateFoldResult::with_projection(
        TemplateEmission::Output(output),
        provenance,
        projection_pieces,
    ))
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
                ConstStringPiece::Resource(_) | ConstStringPiece::SiteRoot => 0,
            })
            .sum(),
    }
}
