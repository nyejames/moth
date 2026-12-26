//! TIR render-unit construction helpers.
//!
//! WHAT: owns TIR aggregate-wrapper candidate root construction, conditional
//! body candidate root construction and body-root formatting.
//!
//! WHY: localizes the link between AST aggregate placeholders and TIR-native
//! loop aggregate wrappers. Candidate roots are returned as `TemplateIrNodeId`
//! directly, avoiding scratch `TemplateIr` entries in the durable store.
//! Aggregate-wrapper construction consumes parser TIR and module-local child
//! references directly, keeping parser-emitted TIR as the only structural
//! authority during render-unit preparation.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::Style;
use crate::compiler_frontend::compiler_messages::CompilerStage;

use crate::compiler_frontend::ast::templates::tir::construction_output::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::formatter_view::{
    TirFormatterResult, format_tir_body_node_root, format_tir_template,
};
use crate::compiler_frontend::ast::templates::tir::ids::{TemplateIrId, TemplateIrNodeId};
use crate::compiler_frontend::ast::templates::tir::node::{TemplateIrNode, TemplateIrNodeKind};
use crate::compiler_frontend::ast::templates::tir::overlays::TemplateViewContext;
use crate::compiler_frontend::ast::templates::tir::slot_composition::{
    HeadReceiver, WrapperApplicationInputs, apply_head_receiver,
};
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::ast::templates::tir::view::TemplateTirPhase;

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::symbols::string_interning::StringTable;
// ------------------------------
//  Aggregate-wrapper candidates
// ------------------------------

/// Builds a loop aggregate-wrapper candidate root for receiver application.
///
/// WHAT: reuses the owning template's already-materialized head-prefix TIR
///       nodes and appends a compiler-internal `AggregateOutput` node as the
///       body fill. Returns the root sequence node ID directly.
/// WHY: loop aggregate wrapping consumes the exact nodes that the parser
///      already emitted. Composing from the root node avoids a scratch
///      `TemplateIr` that would remain in the durable store without a
///      referencing identity.
pub(in crate::compiler_frontend::ast::templates) fn build_aggregate_wrapper_candidate_root_from_tir_nodes(
    head_prefix_nodes: &[TemplateIrNodeId],
    store: &mut TemplateIrStore,
) -> Result<TemplateIrNodeId, TemplateError> {
    let mut children = Vec::with_capacity(head_prefix_nodes.len() + 1);
    let root_span = head_prefix_node_span(store, head_prefix_nodes).map_err(TemplateError::from)?;

    children.extend_from_slice(head_prefix_nodes);

    children.push(store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::AggregateOutput,
        None,
    )));

    Ok(store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence { children },
        root_span,
    )))
}

/// Builds a conditional body-root candidate for receiver application.
///
/// WHAT: reuses the owning template's parser-emitted head-prefix TIR nodes
///       and appends the already-materialized body-only children as the body
///       fill. Returns the root sequence node ID directly.
/// WHY: a conditional body carries the shared head prefix plus its own
///      body content. Composing from the root node avoids a scratch
///      `TemplateIr` that would remain in the durable store without a
///      referencing identity.
pub(in crate::compiler_frontend::ast::templates) fn build_conditional_body_candidate_root_from_tir_nodes(
    head_prefix_nodes: &[TemplateIrNodeId],
    body_root: TemplateIrNodeId,
    store: &mut TemplateIrStore,
) -> Result<TemplateIrNodeId, TemplateError> {
    let body_children = store.sequence_children(body_root)?;
    let root_span = conditional_body_candidate_span(store, head_prefix_nodes, body_children)
        .map_err(TemplateError::from)?;

    // Reuse each parser-emitted head-prefix node directly. Parser template
    // values are structural nodes before render-unit preparation begins.
    let mut children = Vec::with_capacity(head_prefix_nodes.len() + body_children.len());
    children.extend_from_slice(head_prefix_nodes);
    children.extend_from_slice(body_children);

    Ok(store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence { children },
        root_span,
    )))
}

/// Returns the source span for an aggregate-wrapper candidate root.
///
/// An empty candidate carries no provenance. A selected node that is missing is
/// an internal invariant failure.
fn head_prefix_node_span(
    store: &TemplateIrStore,
    head_prefix_nodes: &[TemplateIrNodeId],
) -> Result<Option<crate::compiler_frontend::source::SourceSpan>, InfrastructureFailure> {
    match head_prefix_nodes.first().copied() {
        None => Ok(None),
        Some(node_id) => store
            .get_node(node_id)
            .map(|node| node.span)
            .ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                    "TIR aggregate-wrapper candidate: selected head-prefix node {} was missing from the store.",
                    node_id
                ))
            }),
    }
}

/// Returns the source span for a conditional body candidate root.
///
/// The first shared head-prefix node is preferred; otherwise the first prepared
/// body child supplies the retained provenance.
fn conditional_body_candidate_span(
    store: &TemplateIrStore,
    head_prefix_nodes: &[TemplateIrNodeId],
    body_children: &[TemplateIrNodeId],
) -> Result<Option<crate::compiler_frontend::source::SourceSpan>, InfrastructureFailure> {
    let selected = head_prefix_nodes
        .first()
        .or_else(|| body_children.first())
        .copied();
    match selected {
        None => Ok(None),
        Some(node_id) => store
            .get_node(node_id)
            .map(|node| node.span)
            .ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                    "TIR conditional body candidate: selected node {} was missing from the store.",
                    node_id
                ))
            }),
    }
}

// ------------------------------
//  Formatter helpers
// ------------------------------

/// Runs the TIR formatter and forwards any warnings to the active diagnostic
/// context.
///
/// WHAT: thin wrapper around `format_tir_template` that moves formatter warnings
///       into the active scope context and returns only the formatted root.
/// WHY: warnings belong to the scope context and must be recorded exactly once.
#[allow(
    clippy::too_many_arguments,
    reason = "the scope context receives formatter warnings, so it stays a separate input"
)]
pub(in crate::compiler_frontend::ast::templates) fn run_tir_formatter_with_warnings(
    store: &mut TemplateIrStore,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    root: TemplateIrId,
    phase: TemplateTirPhase,
    context: TemplateViewContext,
    style: &Style,
    scope_context: &ScopeContext,
    string_table: &mut StringTable,
) -> Result<TemplateIrNodeId, TemplateError> {
    let TirFormatterResult { root, warnings } = format_tir_template(
        store,
        expression_builder,
        const_values,
        root,
        phase,
        context,
        style,
        scope_context.shared.file_value_resolution.as_deref(),
        string_table,
    )?;

    for warning in warnings.into_diagnostics() {
        scope_context.emit_warning(warning);
    }

    Ok(root)
}

/// Formats a structural body TIR root using the template's style formatter.
///
/// WHAT: runs the TIR-native formatter directly on the body root node without
///       pushing a scratch template. Returns the formatted root node ID.
/// WHY: structural body roots are nodes, not top-level templates, but they
///      still need the same formatter treatment as linear template bodies.
///      Formatting the node root directly avoids a scratch `TemplateIr` that
///      would remain in the durable store without a referencing identity.
pub(in crate::compiler_frontend::ast::templates) fn format_tir_body_root(
    body_root: TemplateIrNodeId,
    style: &Style,
    context: &ScopeContext,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
) -> Result<TemplateIrNodeId, TemplateError> {
    let mut store = context.template_ir_store.borrow_mut();
    let empty_context = TemplateViewContext::default();
    let result = format_tir_body_node_root(
        &mut store,
        expression_builder,
        const_values,
        None,
        body_root,
        TemplateTirPhase::Parsed,
        empty_context,
        style,
        context.shared.file_value_resolution.as_deref(),
        string_table,
    )?;

    for warning in result.warnings.into_diagnostics() {
        context.emit_warning(warning);
    }

    Ok(result.root)
}

// ------------------------------
//  Loop aggregate-wrapper preparation
// ------------------------------

/// Prepares the composed aggregate-wrapper for a template `loop`.
///
/// WHAT: derives the head-prefix TIR nodes from the owning template's
///       parser-emitted root children, builds an aggregate-wrapper
///       candidate root and applies the selected receiver to its aggregate marker.
/// WHY: loop aggregate wrapping should consume the exact parser-emitted TIR
///      nodes so one structural authority owns aggregate preparation.
pub(in crate::compiler_frontend::ast::templates) fn prepare_loop_aggregate_wrapper(
    root_children: &[TemplateIrNodeId],
    receiver: Option<&HeadReceiver>,
    body: &mut TemplateIrNodeId,
    template_ir_store: &mut TemplateIrStore,
    inputs: &mut WrapperApplicationInputs<'_>,
    environment: &mut crate::compiler_frontend::datatypes::environment::TypeEnvironment,
    scope: &crate::compiler_frontend::ast::ScopeContext,
) -> Result<TemplateIrNodeId, TemplateError> {
    // Derive the head-prefix TIR nodes from the owning template's parser-emitted
    // root children. Reusing those exact nodes preserves parser identity and
    // avoids rebuilding an equivalent head structure.
    let head_prefix_nodes =
        head_prefix_tir_nodes(template_ir_store, root_children).map_err(TemplateError::from)?;

    let aggregate_root = build_aggregate_wrapper_candidate_root_from_tir_nodes(
        head_prefix_nodes,
        template_ir_store,
    )?;
    apply_head_receiver(
        template_ir_store,
        aggregate_root,
        receiver,
        Some(body),
        inputs,
        environment,
        scope,
    )
}

/// Gives each rebuilt text slot loop its aggregate-wrapper replay marker.
///
/// WHAT: attaches the marker-only wrapper so the loop body appends at its
///       authored position. Ordered outputs stream directly and need no text
///       wrapper. Surrounding prefix and suffix children stay in place.
/// WHY: rebuilt public patterns retain each slot loop as its own structural
///      child, matching authored templates whose loop sits in a structural
///      child instead of sharing an outer head prefix.
pub(crate) fn prepare_rebuilt_slot_loop_aggregate_wrapper(
    store: &mut TemplateIrStore,
    children: &mut [TemplateIrNodeId],
    output: ConstructionOutput,
) -> Result<(), TemplateError> {
    if output.is_ordered() {
        return Ok(());
    }
    for child_id in children.iter().copied() {
        let needs_wrapper = matches!(
            store.get_node(child_id).map(|node| &node.kind),
            Some(TemplateIrNodeKind::Loop {
                slot_source: Some(_),
                aggregate_wrapper: None,
                ..
            })
        );
        if !needs_wrapper {
            continue;
        }
        let wrapper = build_aggregate_wrapper_candidate_root_from_tir_nodes(&[], store)?;
        let TemplateIrNodeKind::Loop {
            aggregate_wrapper, ..
        } = &mut store.node_mut(child_id)?.kind
        else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "Rebuilt slot loop node changed kind during aggregate-wrapper preparation"
            );
        };
        *aggregate_wrapper = Some(wrapper);
    }
    Ok(())
}

/// Reuse the shared head prefix up to the first control, including a
/// retained header that will become a conditional or loop. The control
/// body and its aggregate wrapper must not become part of that prefix.
pub(in crate::compiler_frontend::ast::templates) fn head_prefix_tir_nodes<'a>(
    store: &TemplateIrStore,
    root_children: &'a [TemplateIrNodeId],
) -> Result<&'a [TemplateIrNodeId], InfrastructureFailure> {
    for (index, &node_id) in root_children.iter().enumerate() {
        let node = store.get_node(node_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR head-prefix extraction: root child node {} was missing from the store.",
                    node_id
                ),
            )
        })?;
        if matches!(
            node.kind,
            TemplateIrNodeKind::Loop { .. } | TemplateIrNodeKind::Conditional { .. }
        ) || matches!(
            &node.kind,
            TemplateIrNodeKind::RetainedNumericIntake(role) if role.completes_into_control_flow()
        ) {
            return Ok(&root_children[..index]);
        }
    }
    Ok(root_children)
}
