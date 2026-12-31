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
use crate::compiler_frontend::ast::templates::tir::refs::TemplateTirChildReference;
use crate::compiler_frontend::ast::templates::tir::slot_layout::TirSlotSchema;
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrId, TemplateIrNode, TemplateIrNodeId, TemplateIrStore, TirView,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidTemplateSlotReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, naming_violation,
};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

use super::contributions::TirSlotContributions;

pub(in crate::compiler_frontend::ast::templates) struct WrapperApplicationInputs<'a> {
    pub(in crate::compiler_frontend::ast::templates) string_table: &'a StringTable,
    pub(in crate::compiler_frontend::ast::templates) expressions: &'a mut AstExpressionBuilder,
    pub(in crate::compiler_frontend::ast::templates) const_values: &'a ConstValueStore,
    pub(in crate::compiler_frontend::ast::templates) external_package_registry:
        Option<&'a ExternalPackageRegistry>,
    pub(in crate::compiler_frontend::ast::templates) allow_runtime_plans: bool,
}

type SlotCompositionResult<T> = Result<T, TemplateError>;

/// One `in` contribution stored under an insert-only carrier template.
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

/// Builds the diagnostic for an `in` helper that targets a slot the
/// wrapper does not declare.
///
/// WHAT: builds the shared unknown-slot-target diagnostic using the
///       `InvalidTemplateSlotReason` variants.
/// WHY: TIR-native slot routing must preserve the established user-facing
///      diagnostic semantics at its own error boundary.
pub(in crate::compiler_frontend::ast::templates) fn unknown_slot_target_error(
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

/// Reports loose content which no slot of the immediate parent can receive.
///
/// WHAT: `span` is the refused content, or the application when a loop aggregate is refused. A slot
///       without a value contract whose name is spelled like a type is labelled at its declaration,
///       in this module or in the donor which declared it.
/// WHY: `[from String]` declares a slot named `String`, while a typed default slot is
///      `[from, String]`. The refusal is correct either way, but only the declaration shows why.
pub(super) fn unroutable_loose_content_error(
    schema: &TirSlotSchema,
    span: Option<SourceSpan>,
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> DiagnosticDraft {
    let reason = if schema.positional_slots.is_empty() {
        InvalidTemplateSlotReason::LooseContentWithoutDefaultSlot
    } else {
        InvalidTemplateSlotReason::ExtraLooseContentWithoutDefaultSlot
    };
    let type_named = schema
        .ordered_receivers(string_table)
        .into_iter()
        .filter(|(_, receiving)| receiving.consumes_value() && receiving.value().is_none())
        .find_map(|(key, receiving)| {
            let name = key.name()?;
            let spelling = string_table.resolve(name);
            // A script without letter case satisfies both conventions, so it hints at nothing.
            let is_type_spelling = naming_violation(spelling, IdentifierNamingKind::TypeLike)
                .is_none()
                && naming_violation(spelling, IdentifierNamingKind::ValueLike).is_some();
            is_type_spelling.then_some((name, receiving))
        });
    let Some((name, receiving)) = type_named else {
        return templates::invalid_template_slot(reason, None, None, span);
    };

    let draft = templates::invalid_template_slot(reason, Some(name), None, span);
    store
        .site_owners()
        .resolve(receiving.site())
        .apply(draft, LabelDraftMessage::PreviousDeclaration)
}

/// Returns the direct children of a node, or a single-element slice for
/// non-sequence roots.
pub(crate) fn children_of_node<'a>(
    store: &'a TemplateIrStore,
    node_id: &'a TemplateIrNodeId,
) -> SlotCompositionResult<&'a [TemplateIrNodeId]> {
    let Some(node) = store.get_node(*node_id) else {
        return Err(internal_infrastructure_failure(
            "TIR slot routing: node ID was not present in the store.",
        ));
    };

    match &node.kind {
        TemplateIrNodeKind::Sequence { children } => Ok(children),
        _ => Ok(std::slice::from_ref(node_id)),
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

    let mut sequence = TemplateIrNode::new(
        TemplateIrNodeKind::Sequence {
            children: resolved_children,
        },
        original_root_node.span,
    );
    sequence.escape_html = original_root_node.escape_html;
    Ok(store.push_node(sequence))
}

/// Composes one wrapper from its immediate, typed arguments.
pub(super) fn compose_wrapper_application(
    store: &mut TemplateIrStore,
    inputs: &WrapperApplicationInputs<'_>,
    receiver: TemplateTirChildReference,
    schema: &TirSlotSchema,
    mut routed: TirSlotContributions,
    loop_head: Option<(TemplateIrNodeId, super::super::ConstructionOutput)>,
) -> SlotCompositionResult<TemplateTirChildReference> {
    let wrapper = receiver.root;
    let forwarded = routed.resolve_declarations(schema, inputs.const_values, store)?;
    // A guard-only payload has no occurrence that can render it; drop it before deciding
    // whether this application needs a runtime plan. The dropped nodes are kept beside the
    // composed application so const preparation still validates them.
    let presence_only_payloads = routed.discard_presence_only_payloads(schema);
    // A plan seals all occurrences. Expand structurally while a routed
    // source can still expose a slot to the next application.
    let needs_runtime = inputs.allow_runtime_plans
        && !routed.leaves_open_occurrences
        && tir_contributions_need_runtime(
            &routed,
            routed.check_required_calls,
            store,
            inputs.expressions,
            inputs.const_values,
            inputs.external_package_registry,
        )?;
    let mut head_source_count = 0;
    let composed_template_id = if needs_runtime {
        materialize_tir_native_runtime_slot_plan(
            store,
            wrapper,
            schema,
            &routed,
            inputs.string_table,
        )?
    } else {
        // A consumed argument still owns its fixed bound when an absent guard
        // erases its last read. Keep its source available to preparation and
        // proof even in a const body with no pending calls.
        let hidden_argument = schema.has_guarded_consumers()
            && routed.authored_nodes().any(|(key, _)| {
                !schema.replays_slot(*key, |guard| routed.slot_has_routed_presence(&guard))
            });
        // Open runtime sources can carry effects even without a required call.
        let open_runtime = inputs.allow_runtime_plans && routed.leaves_open_occurrences;
        let mut retain_sources = hidden_argument || open_runtime;

        // Attach capture identity before expansion: a repeated occurrence must
        // replay the same source even if a later application selects its guard.
        // Keep one authored order across both slot kinds. A shared const loop
        // captures all arguments on entry, even if it never emits output.
        let loop_entry = loop_head.is_some() && !inputs.allow_runtime_plans;
        let mut ordered_sources = Vec::new();
        routed.detach_captured_sources(store)?;
        for (key, node) in routed.authored_nodes() {
            let Some(receiving) = schema.receiving_type(key) else {
                continue;
            };
            let source = store.node_mut(node)?;
            match source.kind {
                TemplateIrNodeKind::Slot { .. } | TemplateIrNodeKind::AggregateOutput => continue,
                TemplateIrNodeKind::Text { .. } | TemplateIrNodeKind::Provenance(_)
                    if receiving.output.is_text() && !loop_entry =>
                {
                    continue;
                }
                _ => {}
            }
            // Guard-only payloads are already gone. Both collecting and typed
            // text can fail at entry even without a call or a surviving read.
            retain_sources |= receiving.output.is_text();
            source.ordered_slot_capture = Some((node, receiving.output));
            ordered_sources.push(node);
        }
        if !retain_sources && routed.check_required_calls && !ordered_sources.is_empty() {
            let child = receiver.composed(wrapper);
            let view = TirView::new(store, child.root, child.phase, child.context)?;
            retain_sources = sources_have_required_call(
                &view,
                inputs.expressions,
                routed.authored_nodes().map(|(_, node)| node),
            )?;
        }
        let replay = routed.replay_buckets(schema);
        let (expanded_root, capture_remaps) =
            super::schema::expand_tir_slot_placeholders_into(store, wrapper, &replay)?;

        let composed_template_id = store.push_applied_template(wrapper, expanded_root)?;
        if let Some(forwarded) = forwarded {
            store.set_slot_declarations(composed_template_id, forwarded);
        }
        store.remap_ordered_slot_fold_sources(composed_template_id, &capture_remaps);
        head_source_count = ordered_sources.len();
        store.record_ordered_slot_fold_sources(
            composed_template_id,
            ordered_sources,
            retain_sources,
        );

        composed_template_id
    };

    if let Some((marker, output)) = loop_head {
        store.record_loop_head(composed_template_id, marker, output, head_source_count);
    }
    if !presence_only_payloads.is_empty() {
        store.record_presence_only_payloads(composed_template_id, &presence_only_payloads);
    }

    Ok(receiver.composed(composed_template_id))
}
