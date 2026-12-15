//! Shared helpers for TIR-native slot composition.
//!
//! Owns wrapper-application orchestration and the slot-routing diagnostics used
//! by routing and expansion.

use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{SlotKey, TemplateType};
use crate::compiler_frontend::ast::templates::template_slots::{
    materialize_tir_native_runtime_slot_plan, tir_contributions_need_runtime,
};
use crate::compiler_frontend::ast::templates::tir::expression_sites::sources_have_required_call;
use crate::compiler_frontend::ast::templates::tir::node::TemplateIrNodeKind;
use crate::compiler_frontend::ast::templates::tir::refs::{
    TemplateTirChildReference, TemplateWrapperReference,
};
use crate::compiler_frontend::ast::templates::tir::slot_layout::TirSlotSchema;
use crate::compiler_frontend::ast::templates::tir::{
    DerivedTemplateMetadata, TemplateIrId, TemplateIrNode, TemplateIrNodeId, TemplateIrStore,
    TirView,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidTemplateSlotReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

use rustc_hash::FxHashMap;

use super::contributions::TirSlotContributions;

pub(in crate::compiler_frontend::ast::templates) struct WrapperApplicationInputs<'a> {
    pub(in crate::compiler_frontend::ast::templates) string_table: &'a StringTable,
    pub(in crate::compiler_frontend::ast::templates) expressions: &'a AstExpressionBuilder,
    pub(in crate::compiler_frontend::ast::templates) const_values: &'a ConstValueStore,
    pub(in crate::compiler_frontend::ast::templates) external_package_registry:
        Option<&'a ExternalPackageRegistry>,
    pub(in crate::compiler_frontend::ast::templates) allow_runtime_plans: bool,
}

type SlotCompositionResult<T> = Result<T, TemplateError>;

/// One `$in` contribution stored under an insert-only carrier template.
///
/// WHAT: keeps the helper root together with the authored insertion span and constant name.
/// WHY: flattening an insert-only carrier must preserve the authored site so later diagnostics
///      can point at the insert the author wrote rather than the helper definition.
pub(crate) struct StoredInsertContribution {
    pub(crate) template: TemplateIrId,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) authored_name: Option<StringId>,
}

type StoredInsertContributionTemplates = Option<Vec<StoredInsertContribution>>;

/// Builds a template infrastructure failure without rendering it into the source-diagnostic lane.
pub(super) fn internal_infrastructure_failure(message: &str) -> TemplateError {
    InfrastructureFailure::internal(CompilerStage::AstConstruction, message).into()
}

/// Builds the diagnostic for an `$in` helper that targets a slot the
/// wrapper does not declare.
///
/// WHAT: builds the shared unknown-slot-target diagnostic using the
///       `InvalidTemplateSlotReason` variants.
/// WHY: TIR-native slot routing must preserve the established user-facing
///      diagnostic semantics at its own error boundary.
pub(super) fn unknown_slot_target_error(
    target: &SlotKey,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    match target {
        SlotKey::Default => templates::invalid_template_slot(
            InvalidTemplateSlotReason::InsertCannotTargetDefaultSlot,
            None,
            None,
            span,
        ),
        SlotKey::Named(name) => templates::invalid_template_slot(
            InvalidTemplateSlotReason::InsertTargetsUnknownNamedSlot,
            Some(*name),
            None,
            span,
        ),
        SlotKey::Positional(_) => templates::invalid_template_slot(
            InvalidTemplateSlotReason::InsertTargetsUnknownPositionalSlot,
            None,
            None,
            span,
        ),
    }
}

/// Builds the diagnostic for loose content when the wrapper has no default or
/// positional slots.
pub(super) fn loose_content_without_default_slot_error(
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    templates::invalid_template_slot(
        InvalidTemplateSlotReason::LooseContentWithoutDefaultSlot,
        None,
        None,
        span,
    )
}

pub(super) fn extra_loose_content_without_default_slot_error(
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    templates::invalid_template_slot(
        InvalidTemplateSlotReason::ExtraLooseContentWithoutDefaultSlot,
        None,
        None,
        span,
    )
}

/// Returns the direct children of a node, or a single-element list for
/// non-sequence roots.
pub(crate) fn children_of_node(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
) -> SlotCompositionResult<Vec<TemplateIrNodeId>> {
    let Some(node) = store.get_node(node_id) else {
        return Err(internal_infrastructure_failure(
            "TIR slot routing: node ID was not present in the store.",
        ));
    };

    match &node.kind {
        TemplateIrNodeKind::Sequence { children } => Ok(children.to_owned()),
        _ => Ok(vec![node_id]),
    }
}

pub(crate) fn stored_insert_contribution_templates(
    store: &TemplateIrStore,
    template_id: TemplateIrId,
) -> Result<StoredInsertContributionTemplates, InfrastructureFailure> {
    let template = store.get_template(template_id).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR slot composition: stored insert carrier referenced a missing template.",
        )
    })?;
    // Only an ordinary reference carrier is transparent. A fill owns its key.
    if matches!(template.kind, TemplateType::SlotInsert(_)) {
        return Ok(None);
    }
    let root = store.get_node(template.root).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR slot composition: stored insert carrier referenced a missing root node.",
        )
    })?;

    let TemplateIrNodeKind::Sequence { children } = &root.kind else {
        return Ok(None);
    };
    if children.is_empty() {
        return Ok(None);
    }

    let mut contributions = Vec::with_capacity(children.len());
    for child_id in children {
        let child = store.get_node(*child_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR slot composition: stored insert carrier referenced a missing child node.",
            )
        })?;
        let TemplateIrNodeKind::InsertContribution { template } = child.kind else {
            return Ok(None);
        };
        contributions.push(StoredInsertContribution {
            template,
            span: child.span,
            authored_name: store.insert_contribution_name(*child_id),
        });
    }

    Ok(Some(contributions))
}

/// Builds a composed wrapper template entry from an expanded root.
///
/// WHAT: creates a new `TemplateIr` entry that reuses the wrapper's style, kind
///       and location, then recomputes the summary from the expanded root.
/// WHY: the expansion is non-destructive, so the original wrapper template is
///      preserved and a new entry represents the filled result.
pub(super) fn build_composed_wrapper_template(
    store: &mut TemplateIrStore,
    wrapper_template_id: TemplateIrId,
    expanded_root: TemplateIrNodeId,
) -> SlotCompositionResult<TemplateIrId> {
    Ok(store.push_structurally_derived_template(
        wrapper_template_id,
        expanded_root,
        DerivedTemplateMetadata::preserve_source(),
    )?)
}

/// Rebuilds the root sequence with resolved children.
///
/// WHAT: pushes a new `Sequence` node that mirrors the original root's location
///       but contains the resolved child node IDs.
/// WHY: composition must produce a new TIR tree without mutating the original
///      root node.
pub(super) fn rebuild_root_sequence(
    store: &mut TemplateIrStore,
    original_root_node_id: TemplateIrNodeId,
    resolved_children: Vec<TemplateIrNodeId>,
) -> SlotCompositionResult<TemplateIrNodeId> {
    let original_root_node = store.get_node(original_root_node_id).ok_or_else(|| {
        internal_infrastructure_failure("Head receiver application referenced an absent sequence.")
    })?;

    Ok(store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence {
            children: resolved_children,
        },
        original_root_node.span,
    )))
}

fn mark_fold_sources(
    store: &mut TemplateIrStore,
    schema: &TirSlotSchema,
    routed: &TirSlotContributions,
    loop_entry: bool,
) -> SlotCompositionResult<Vec<TemplateIrNodeId>> {
    let mut sources = Vec::new();
    for (key, node) in routed.authored_nodes() {
        let Some(receiving) = schema.receiving_type(key) else {
            continue;
        };
        // A shared const loop stages all arguments on entry. Otherwise
        // only executable character sources need capture alongside ordered ones.
        if receiving.output.is_text() && !loop_entry && !routed.capture_character_sources {
            continue;
        }
        let authored = store.node_mut(node)?;
        match authored.kind {
            TemplateIrNodeKind::Slot { .. } | TemplateIrNodeKind::AggregateOutput => continue,
            TemplateIrNodeKind::Text { .. } | TemplateIrNodeKind::Provenance(_)
                if routed.capture_character_sources && receiving.output.is_text() =>
            {
                continue;
            }
            _ => {}
        }
        authored
            .ordered_slot_capture
            .get_or_insert((node, receiving.output));
        sources.push(node);
    }
    Ok(sources)
}

/// Composes one wrapper application from its routed fill and the receiving
/// application's named contributions.
///
/// Named content is accepted only for names the wrapper itself declares, so a
/// wrapper applied around routed content replays exactly the occurrences it owns.
/// The receiving application's named content is also resolved into its
/// direct-child wrapper overlay, because fixed direct children keep their
/// occurrence-keyed wrapper context rather than passing through slot expansion.
pub(super) fn compose_wrapper_application(
    store: &mut TemplateIrStore,
    inputs: &WrapperApplicationInputs<'_>,
    wrapper_reference: TemplateWrapperReference,
    schema: &TirSlotSchema,
    mut routed: TirSlotContributions,
    named_fill: &FxHashMap<StringId, Vec<TemplateIrNodeId>>,
    loop_head: Option<(TemplateIrNodeId, super::super::ConstructionOutput)>,
) -> SlotCompositionResult<TemplateTirChildReference> {
    // A wrapper applied around routed content replays the receiving application's named
    // contributions at the wrapper's own named slots. Only names the wrapper declares are
    // accepted so unrelated receiver names do not leak into this nested application.
    if !named_fill.is_empty() {
        for key in schema.ordered_slot_keys(inputs.string_table) {
            if let SlotKey::Named(name) = key
                && let Some(nodes) = named_fill.get(&name)
            {
                routed.extend_nodes(&SlotKey::Named(name), nodes.iter().copied());
            }
        }
    }

    // A guard-only payload has no occurrence that can render it; drop it before deciding
    // whether this application needs a runtime plan. The dropped nodes are kept beside the
    // composed application so const preparation still validates them.
    let presence_only_payloads = routed.discard_presence_only_payloads(schema);

    // An ordered contribution may declare an outer receiver's occurrences.
    // Keep those sources in the structural tree until that receiver settles them.
    // Ordered capture still evaluates each routed source once at runtime.
    let needs_runtime = inputs.allow_runtime_plans
        && !routed.leaves_open_occurrences
        && tir_contributions_need_runtime(
            &routed,
            inputs.string_table,
            store,
            inputs.expressions,
            inputs.const_values,
            inputs.external_package_registry,
        )?;
    let mut head_source_count = 0;
    let (composed_template_id, composed_context) = if needs_runtime {
        let (runtime_template_id, rebased_context) = materialize_tir_native_runtime_slot_plan(
            store,
            inputs.expressions,
            inputs.const_values,
            wrapper_reference.root,
            wrapper_reference.context,
            schema,
            &routed,
            inputs.string_table,
        )?;

        // The runtime plan replaced the receiver root with a scratch copy whose fixed direct
        // children carry fresh occurrence identities, so its returned context is already
        // rebased onto those identities and its direct-child wrapper sets carry the named
        // contributions as plan source markers.
        (runtime_template_id, rebased_context)
    } else {
        if routed.capture_character_sources {
            let child = wrapper_reference.into_composed_child_reference(wrapper_reference.root);
            let view = TirView::new(store, child.root, child.phase, child.context)?;
            routed.capture_character_sources = sources_have_required_call(
                &view,
                inputs.expressions,
                routed.authored_nodes().filter_map(|(key, node)| {
                    schema.receiving_type(key)?.output.is_text().then_some(node)
                }),
            )?;
        }

        // Only retained character children need their identity installed before
        // expansion, so decoration wraps a replay rather than a copy of the child.
        let early_sources = if routed.capture_character_sources {
            Some(mark_fold_sources(store, schema, &routed, false)?)
        } else {
            None
        };
        let replay = routed.replay_buckets();
        let (expanded_root, capture_remaps) = super::schema::expand_tir_slot_placeholders_into(
            store,
            inputs.expressions,
            inputs.const_values,
            wrapper_reference.root,
            &replay,
            inputs.string_table,
        )?;

        // Direct-child wrappers are occurrence-keyed overlay state, so the
        // receiver's named contributions must be resolved into that overlay here; expanding
        // slot placeholders cannot reach a fixed child authored before the slot. When the
        // whole receiver schema has no named target, the overlay can carry no named fill:
        // skip the preparation walk and keep the exact context.
        let composed_context = if schema.named_slots.is_empty() {
            wrapper_reference.context
        } else {
            super::schema::fill_direct_child_wrapper_names_into(
                store,
                inputs.expressions,
                inputs.const_values,
                wrapper_reference.context,
                &replay.named_nodes,
                inputs.string_table,
            )?
        };

        let composed_template_id =
            build_composed_wrapper_template(store, wrapper_reference.root, expanded_root)?;
        store.remap_ordered_slot_fold_sources(composed_template_id, &capture_remaps);
        let ordered_sources = match early_sources {
            Some(sources) => sources,
            None => mark_fold_sources(
                store,
                schema,
                &routed,
                loop_head.is_some() && !inputs.allow_runtime_plans,
            )?,
        };
        head_source_count = ordered_sources.len();
        store.record_ordered_slot_fold_sources(composed_template_id, ordered_sources);

        (composed_template_id, composed_context)
    };

    if let Some((marker, output)) = loop_head {
        store.record_loop_head(composed_template_id, marker, output, head_source_count);
    }
    if !presence_only_payloads.is_empty() {
        store.record_presence_only_payloads(composed_template_id, &presence_only_payloads);
    }

    Ok(TemplateWrapperReference::new(
        wrapper_reference.root,
        wrapper_reference.phase,
        composed_context,
    )
    .into_composed_child_reference(composed_template_id))
}
