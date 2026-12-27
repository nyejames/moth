//! TIR-native formatter view.
//!
//! WHAT: feeds existing formatter algorithms from `TirView` and effective
//! `TemplateIrNodeKind` snapshots. Formatted output is mapped directly back to
//! append-only TIR nodes after view extraction finishes.
//!
//! WHY: removes the formatter-dependent representation ping-pong for compile-time
//! template folding while preserving formatter behavior. Existing formatter
//! algorithms (`$md`, `$raw`, etc.) stay unchanged; this module is only
//! the adapter that presents TIR data as `FormatterInput` and rebuilds TIR from
//! `FormatterOutput`.
//!
//! ## Production authority
//!
//! Linear templates and control-flow body roots format directly from TIR through
//! this adapter. Node-root formatting avoids scratch `TemplateIr` entries, and
//! no intermediate content-to-TIR conversion remains in the render-unit path.

use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::module_ast::scope_context::FileValueResolutionServices;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::formatter_contract::{
    FormatterAnchorId, FormatterInput, FormatterInputPiece, FormatterOpaqueKind,
    FormatterOpaquePiece, FormatterOutputPiece, FormatterTextPiece, output_to_input,
};
use crate::compiler_frontend::ast::templates::styles::whitespace::{
    TemplateBodyRunPosition, TemplateWhitespacePassProfile, apply_whitespace_passes_to_input,
    apply_whitespace_passes_to_input_preserving_spans,
};
use crate::compiler_frontend::ast::templates::template::{
    BodyWhitespacePolicy, Formatter, RunFormatter, Style, TemplateSegmentOrigin,
};
use crate::compiler_frontend::ast::templates::tir::ids::{TemplateIrId, TemplateIrNodeId};
use crate::compiler_frontend::ast::templates::tir::node::{TemplateIrNode, TemplateIrNodeKind};
use crate::compiler_frontend::ast::templates::tir::overlays::TemplateViewContext;
use crate::compiler_frontend::ast::templates::tir::refs::TemplateTirChildReference;
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::ast::templates::tir::view::{
    TemplateTirPhase, TirView, TirViewIdentity, structural_transition_context,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::paths::generated_link::{
    bind_generated_family, generated_link_target,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::value_mode::ValueMode;
use std::collections::HashMap;

// -------------------------
//  Public result type
// -------------------------

/// Result of applying a style formatter to a TIR subtree.
///
/// WHAT: carries the new root node ID for the formatted tree and any formatter
/// warnings.
/// WHY: callers either publish a derived template version or install the root at
/// an explicit parser/control-flow mutation boundary before forwarding warnings.
pub(crate) struct TirFormatterResult {
    pub root: TemplateIrNodeId,
    pub warnings: DiagnosticBag,
}

/// Mutable formatter state for one module-local TIR store.
///
/// WHAT: keeps append-only formatter writeback on the shared store while
///       constructing short-lived immutable `TirView`s for overlay-aware reads.
/// WHY: `TirView` deliberately exposes an immutable store reference. Formatter
///      output still needs to append nodes and update nested roots, so the
///      mutation owner must be explicit at this adapter boundary.
struct FormatterStore<'store> {
    store: &'store mut TemplateIrStore,
    expressions: &'store mut AstExpressionBuilder,
    const_values: &'store mut ConstValueStore,
    /// Owning published template ID, or `None` for a node-root formatter that
    /// has no published template (control-flow body roots). When `None`,
    /// `effective_node` reads the store directly and `structural_child_view`
    /// creates child views without a parent view transition.
    root: Option<TemplateIrId>,
    root_node_id: TemplateIrNodeId,
    head_node_count: usize,
    might_have_slots: bool,
    phase: TemplateTirPhase,
    context: TemplateViewContext,
    /// Binds links found in text to the declaring module. `None` in a scope without a module.
    link_services: Option<&'store FileValueResolutionServices>,
}

impl FormatterStore<'_> {
    fn reborrow(
        &mut self,
    ) -> (
        &mut TemplateIrStore,
        &mut AstExpressionBuilder,
        &mut ConstValueStore,
    ) {
        (self.store, self.expressions, self.const_values)
    }

    fn view(&self) -> Result<TirView<'_>, InfrastructureFailure> {
        let Some(root) = self.root else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "TIR formatter view: no owning template for a node-root formatter.",
            );
        };
        TirView::new(&*self.store, root, self.phase, self.context)
    }

    fn effective_node(
        &self,
        node_id: TemplateIrNodeId,
    ) -> Result<&TemplateIrNode, InfrastructureFailure> {
        self.store.get_node(node_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR formatter view: node {} does not exist in the store",
                    node_id
                ),
            )
        })
    }

    fn structural_child_view(
        &self,
        reference: TemplateTirChildReference,
    ) -> Result<TirView<'_>, InfrastructureFailure> {
        // For a published-template formatter, use the view's structural_child
        // transition to carry the current expression overlay. For a node-root
        // formatter (no owning template), create the child view directly with
        // the node-root's context, which is default for body roots.
        match self.root {
            Some(_) => self.view()?.structural_child(reference),
            None => {
                let context =
                    structural_transition_context(self.context, reference.phase, reference.context);
                TirView::new(&*self.store, reference.root, reference.phase, context)
            }
        }
    }
}

// -------------------------
//  Public entry point
// -------------------------

/// Formats a TIR template body tree using its style formatter.
///
/// WHAT: walks the root node of a template already stored in `store`,
///       identifies contiguous body-eligible runs, and runs the shared
///       whitespace/formatter pipeline on each run. Opaque anchors (child
///       templates, dynamic expressions and supported slot anchors) are preserved;
///       head-origin content and other structural nodes break runs.
/// WHY: this keeps formatter behavior on the authoritative TIR representation.
#[allow(
    clippy::too_many_arguments,
    reason = "formatter view keeps store, expressions, phase, context, and style as separate inputs"
)]
pub(crate) fn format_tir_template(
    store: &mut TemplateIrStore,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    root: TemplateIrId,
    phase: TemplateTirPhase,
    context: TemplateViewContext,
    style: &Style,
    link_services: Option<&FileValueResolutionServices>,
    string_table: &mut StringTable,
) -> Result<TirFormatterResult, TemplateError> {
    let (root_node_id, head_node_count, might_have_slots) = {
        let template = store.get_template(root).ok_or_else(|| {
            TemplateError::from(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("TIR formatter view lost referenced template {}.", root),
            ))
        })?;
        (
            template.root,
            template.summary.head_node_count as usize,
            template.summary.has_slots(),
        )
    };

    let mut formatter_store = FormatterStore {
        store,
        expressions,
        const_values,
        root: Some(root),
        root_node_id,
        head_node_count,
        might_have_slots,
        phase,
        context,
        link_services,
    };

    format_tir_formatter_store(&mut formatter_store, style, string_table)
}

/// Formats a TIR body node root without pushing a scratch `TemplateIr`.
///
/// WHAT: runs the same formatter pipeline as `format_tir_template` directly on
///       a node root, with zero head-prefix nodes. The body root is not a
///       published template, so no durable `TemplateIr` entry is created.
/// WHY: control-flow body roots are parser-emitted TIR nodes, not top-level
///      templates. Formatting the node root directly avoids scratch templates
///      that would remain in the durable store without a referencing identity.
#[allow(
    clippy::too_many_arguments,
    reason = "the optional owner and body root stay separate from the store and formatter inputs"
)]
pub(crate) fn format_tir_body_node_root(
    store: &mut TemplateIrStore,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    owning_template: Option<TemplateIrId>,
    body_root: TemplateIrNodeId,
    phase: TemplateTirPhase,
    context: TemplateViewContext,
    style: &Style,
    link_services: Option<&FileValueResolutionServices>,
    string_table: &mut StringTable,
) -> Result<TirFormatterResult, TemplateError> {
    let mut formatter_store = FormatterStore {
        store,
        expressions,
        const_values,
        root: owning_template,
        root_node_id: body_root,
        head_node_count: 0,
        might_have_slots: true,
        phase,
        context,
        link_services,
    };

    format_tir_formatter_store(&mut formatter_store, style, string_table)
}

fn format_tir_formatter_store(
    formatter_store: &mut FormatterStore<'_>,
    style: &Style,
    string_table: &mut StringTable,
) -> Result<TirFormatterResult, TemplateError> {
    let result = match &style.formatter {
        Some(Formatter::EscapeHtml) => escape_body(
            formatter_store,
            style.ordered_directive_site.map(|(_, span)| span),
        )?,
        Some(Formatter::Runs(formatter)) => {
            format_runs(formatter_store, style, Some(formatter), string_table)?
        }
        None if style.body_whitespace_policy == BodyWhitespacePolicy::StyleDirectiveControlled => {
            return Ok(TirFormatterResult {
                root: formatter_store.root_node_id,
                warnings: DiagnosticBag::new(),
            });
        }
        None => format_runs(formatter_store, style, None, string_table)?,
    };

    // A child renders with its own style, even inside a deferred escape.
    let mut formatted_templates = HashMap::new();
    format_child_templates_in_subtree(
        formatter_store,
        result.root,
        &mut formatted_templates,
        string_table,
    )?;
    Ok(result)
}

/// Keep the head available to ordinary receiver routing. The nested sequence
/// survives lifting an insert's children and composing a conditional head.
fn escape_body(
    store: &mut FormatterStore<'_>,
    directive: Option<SourceSpan>,
) -> Result<TirFormatterResult, TemplateError> {
    let root = store.effective_node(store.root_node_id)?;
    let span = root.span;
    let (mut prefix, body) = match &root.kind {
        TemplateIrNodeKind::Sequence { children } => {
            let (head, body) = children.split_at(store.head_node_count);
            let mut prefix = Vec::with_capacity(head.len() + 1);
            prefix.extend_from_slice(head);
            (prefix, body.to_vec())
        }
        _ => (Vec::new(), vec![store.root_node_id]),
    };
    prefix.push(
        store
            .store
            .push_node(TemplateIrNode::escaped_body(body, directive.or(span))),
    );
    let root = store.store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence { children: prefix },
        span,
    ));
    Ok(TirFormatterResult {
        root,
        warnings: DiagnosticBag::new(),
    })
}

fn format_runs(
    formatter_store: &mut FormatterStore<'_>,
    style: &Style,
    formatter: Option<&RunFormatter>,
    string_table: &mut StringTable,
) -> Result<TirFormatterResult, TemplateError> {
    let root_node_id = formatter_store.root_node_id;

    let implicit_default_whitespace_pass = (style.body_whitespace_policy
        == BodyWhitespacePolicy::DefaultTemplateBehavior
        && formatter.is_none())
    .then_some(TemplateWhitespacePassProfile::default_template_body());

    let pre_format_passes = formatter
        .map(|f| f.pre_format_whitespace_passes.as_slice())
        .unwrap_or_else(|| {
            if let Some(pass) = &implicit_default_whitespace_pass {
                std::slice::from_ref(pass)
            } else {
                &[]
            }
        });

    let post_format_passes = formatter
        .map(|f| f.post_format_whitespace_passes.as_slice())
        .unwrap_or(&[]);

    format_tir_node(
        formatter_store,
        root_node_id,
        pre_format_passes,
        post_format_passes,
        formatter,
        string_table,
    )
}

/// Cheap structural facts extracted from a TIR node for child-template
/// formatting traversal.
///
/// WHAT: carries only the IDs and references needed to continue recursion or
///       format a referenced child template, without cloning the entire
///       `TemplateIrNode`.
/// WHY: recursive formatting may append to the store. Extracting the IDs and
///      scalar facts first keeps the read borrow short.
enum FormatterChildFact {
    ChildTemplate {
        reference: TemplateTirChildReference,
    },
    Sequence(Vec<TemplateIrNodeId>),
    Conditional {
        body: TemplateIrNodeId,
    },
    Loop {
        body: TemplateIrNodeId,
        aggregate_wrapper: Option<TemplateIrNodeId>,
    },
    InsertContribution,
    Other,
}

/// Extracts the cheap structural facts needed for child-template formatting
/// traversal from a node kind, without cloning the entire node.
fn extract_formatter_child_fact(kind: &TemplateIrNodeKind) -> FormatterChildFact {
    match kind {
        TemplateIrNodeKind::ChildTemplate { reference } => FormatterChildFact::ChildTemplate {
            reference: *reference,
        },
        TemplateIrNodeKind::Sequence { children } => FormatterChildFact::Sequence(children.clone()),
        // A guard is not a conditional, but this traversal only needs its nested body.
        TemplateIrNodeKind::Conditional { body, .. }
        | TemplateIrNodeKind::SuppliedGuard { body, .. } => {
            FormatterChildFact::Conditional { body: *body }
        }
        TemplateIrNodeKind::Loop {
            body,
            aggregate_wrapper,
            ..
        } => FormatterChildFact::Loop {
            body: *body,
            aggregate_wrapper: *aggregate_wrapper,
        },
        TemplateIrNodeKind::InsertContribution { .. } => FormatterChildFact::InsertContribution,
        _ => FormatterChildFact::Other,
    }
}

/// Recursively formats child templates reachable from a TIR subtree.
///
/// WHAT: walks the formatted tree under `node_id` and calls `format_tir_template`
///       on every `ChildTemplate` reference that has not already been formatted.
/// WHY: parent formatters treat children as opaque anchors, so the parent's own
///      formatting pass does not format nested children. This pass ensures each
///      child template is formatted independently before folding. The root-only
///      version map deduplicates shared mutations, not semantic view traversal.
fn format_child_templates_in_subtree(
    formatter_store: &mut FormatterStore<'_>,
    node_ref: TemplateIrNodeId,
    formatted_templates: &mut HashMap<TemplateIrId, TemplateIrId>,
    string_table: &mut StringTable,
) -> Result<(), TemplateError> {
    let fact = {
        let node = formatter_store
            .effective_node(node_ref)
            .map_err(TemplateError::from)?;
        extract_formatter_child_fact(&node.kind)
    };

    match fact {
        FormatterChildFact::ChildTemplate { reference } => {
            let child_identity = formatter_store
                .structural_child_view(reference)
                .map(|view| view.identity())
                .map_err(TemplateError::from)?;
            let formatted_id = if let Some(formatted_id) =
                formatted_templates.get(&child_identity.root).copied()
            {
                formatted_id
            } else {
                // Reserve the identity before descending so shared references
                // within this subtree are not formatted more than once.
                formatted_templates.insert(child_identity.root, child_identity.root);
                let formatted_id = format_referenced_child_template(
                    formatter_store,
                    child_identity,
                    string_table,
                )?
                .unwrap_or(child_identity.root);
                formatted_templates.insert(child_identity.root, formatted_id);
                formatted_id
            };
            if formatted_id != child_identity.root {
                formatter_store
                    .store
                    .replace_child_template_reference(node_ref, formatted_id)
                    .map_err(TemplateError::from)?;
            }
        }

        FormatterChildFact::Sequence(children) => {
            for child_id in children {
                let child_ref = child_id;
                format_child_templates_in_subtree(
                    formatter_store,
                    child_ref,
                    formatted_templates,
                    string_table,
                )?;
            }
        }

        FormatterChildFact::Conditional { body } => {
            format_child_templates_in_subtree(
                formatter_store,
                body,
                formatted_templates,
                string_table,
            )?;
        }

        FormatterChildFact::Loop {
            body,
            aggregate_wrapper,
        } => {
            let body_ref = body;
            format_child_templates_in_subtree(
                formatter_store,
                body_ref,
                formatted_templates,
                string_table,
            )?;

            if let Some(aggregate_id) = aggregate_wrapper {
                let aggregate_ref = aggregate_id;
                format_child_templates_in_subtree(
                    formatter_store,
                    aggregate_ref,
                    formatted_templates,
                    string_table,
                )?;
            }
        }

        FormatterChildFact::InsertContribution => {
            // Parser composition formats insert helpers before installing their
            // contribution nodes, so this traversal must not format them again.
        }

        _ => {}
    }

    Ok(())
}

/// Formats a single child/insert template and publishes a derived template version.
///
/// WHAT: looks up the referenced template, formats it with its own style, and
///       returns a new template ID for the formatted root.
/// WHY: both `ChildTemplate` and `InsertContribution` nodes reference nested
///      templates that need independent formatting before folding. A derived
///      template version keeps the published source record immutable.
fn format_referenced_child_template(
    formatter_store: &mut FormatterStore<'_>,
    identity: TirViewIdentity,
    string_table: &mut StringTable,
) -> Result<Option<TemplateIrId>, TemplateError> {
    let template_ref = identity.root;
    let phase = identity.phase;
    let context = identity.context;
    let style = {
        let template = formatter_store
            .store
            .get_template(template_ref)
            .ok_or_else(|| {
                TemplateError::from(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "TIR formatter view lost referenced child template {}.",
                        template_ref
                    ),
                ))
            })?;
        template.style.clone()
    };

    // A child template whose reference phase has already reached Formatted
    // carries a formatted root and must not be re-formatted. Re-formatting
    // would double-escape output such as markdown paragraphs.
    let already_formatted =
        style.formatter.is_some() && phase.is_at_least(TemplateTirPhase::Formatted);

    if already_formatted {
        return Ok(None);
    }

    let link_services = formatter_store.link_services;
    let (store, expressions, const_values) = formatter_store.reborrow();
    let result = format_tir_template(
        store,
        expressions,
        const_values,
        template_ref,
        phase,
        context,
        &style,
        link_services,
        string_table,
    )?;
    let formatted_template_id = formatter_store
        .store
        .push_structurally_derived_template(template_ref, result.root)
        .map_err(TemplateError::from)?;

    Ok(Some(formatted_template_id))
}

// -------------------------
//  Recursive node formatting
// -------------------------

/// Cheap structural facts extracted from a TIR node for formatter dispatch.
///
/// WHAT: carries only the children IDs and source span needed to format a
///       single node, without cloning the entire `TemplateIrNode`.
/// WHY: formatting may append to the store after the node facts are extracted,
///      so this boundary keeps reads and writes in separate steps.
enum FormatterNodeFact {
    Sequence {
        children: Vec<TemplateIrNodeId>,
        span: Option<SourceSpan>,
    },
    BodyEligible {
        span: Option<SourceSpan>,
    },
    Passthrough,
}

/// Extracts the cheap structural facts needed for formatter dispatch from a
/// node, without cloning the entire node.
fn extract_formatter_node_fact(
    node: &TemplateIrNode,
    accepts_slot_anchors: bool,
) -> FormatterNodeFact {
    match &node.kind {
        TemplateIrNodeKind::Sequence { children } => FormatterNodeFact::Sequence {
            children: children.clone(),
            span: node.span,
        },
        _ if is_body_eligible_kind(&node.kind, accepts_slot_anchors) => {
            FormatterNodeFact::BodyEligible { span: node.span }
        }
        _ => FormatterNodeFact::Passthrough,
    }
}

/// Formats a single TIR node and returns the formatted root for that subtree.
///
/// WHAT: sequences are scanned for body runs; single body-eligible nodes are
/// wrapped in a synthetic run; all other node kinds pass through unchanged.
/// WHY: formatter bodies are flat runs of text and opaque anchors. Recursing
/// into child templates would violate opacity, and control-flow nodes are not
/// expected in a simple formatter body.
fn format_tir_node(
    formatter_store: &mut FormatterStore<'_>,
    node_ref: TemplateIrNodeId,
    pre_format_passes: &[TemplateWhitespacePassProfile],
    post_format_passes: &[TemplateWhitespacePassProfile],
    formatter: Option<&RunFormatter>,
    string_table: &mut StringTable,
) -> Result<TirFormatterResult, TemplateError> {
    let fact = {
        let node = formatter_store
            .effective_node(node_ref)
            .map_err(TemplateError::from)?;
        extract_formatter_node_fact(node, false)
    };

    match fact {
        FormatterNodeFact::Sequence { children, span } => {
            // The root template carries the authoritative head-prefix count
            // for its own root sequence. A sequence that is not the template
            // root (for example a nested body run) has no head prefix, so its
            // head count is zero. The root-template lookup is required internal
            // authority: a missing root is a compiler bug, not a silent skip.
            let head_node_count = if node_ref == formatter_store.root_node_id {
                formatter_store.head_node_count
            } else {
                0
            };

            format_tir_sequence(
                formatter_store,
                node_ref,
                &children,
                span,
                head_node_count,
                pre_format_passes,
                post_format_passes,
                formatter,
                string_table,
            )
        }

        FormatterNodeFact::BodyEligible { span } => {
            // A single body-eligible node is treated as a run of one. It is not
            // wrapped in a sequence unless the formatter expands it.
            let (replacement_nodes, warnings, content_changed) = process_formatter_run(
                formatter_store,
                std::slice::from_ref(&node_ref),
                TemplateBodyRunPosition::Only,
                pre_format_passes,
                post_format_passes,
                formatter,
                string_table,
            )?;

            let root = if replacement_nodes.len() == 1 && !content_changed {
                replacement_nodes[0]
            } else {
                formatter_store.store.push_node(TemplateIrNode::new(
                    TemplateIrNodeKind::Sequence {
                        children: replacement_nodes,
                    },
                    span,
                ))
            };

            Ok(TirFormatterResult { root, warnings })
        }

        // Structural nodes that are not body-eligible pass through unchanged.
        FormatterNodeFact::Passthrough => Ok(TirFormatterResult {
            root: node_ref,
            warnings: DiagnosticBag::new(),
        }),
    }
}

/// Cheap eligibility facts for a child node during sequence formatting.
///
/// WHAT: carries only the two boolean facts needed for run-membership decisions.
struct ChildRunEligibility {
    is_child_template: bool,
    is_body_eligible: bool,
}

/// Formats a sequence node by scanning its children for contiguous body runs.
///
/// WHAT: children that are body-eligible form formatter runs; everything else
/// terminates the current run. Each run is processed independently, and the
/// resulting nodes are spliced back in order.
/// WHY: formatter runs operate on TIR node IDs while keeping structural nodes
/// outside the formatter-visible surface.
#[allow(
    clippy::too_many_arguments,
    reason = "sequence formatting keeps mutable formatter storage, original root and children, source span and head-prefix count, pre/post whitespace profiles, optional formatter and mutable string table separate"
)]
fn format_tir_sequence(
    formatter_store: &mut FormatterStore<'_>,
    original_node_ref: TemplateIrNodeId,
    children: &[TemplateIrNodeId],
    span: Option<SourceSpan>,
    head_node_count: usize,
    pre_format_passes: &[TemplateWhitespacePassProfile],
    post_format_passes: &[TemplateWhitespacePassProfile],
    formatter: Option<&RunFormatter>,
    string_table: &mut StringTable,
) -> Result<TirFormatterResult, TemplateError> {
    let mut new_children: Vec<TemplateIrNodeId> = Vec::with_capacity(children.len());
    let mut current_run: Vec<TemplateIrNodeId> = Vec::new();
    let mut all_warnings = DiagnosticBag::new();
    let mut content_changed = false;
    let mut is_first_run = true;
    let inline_slots = classify_inline_slot_anchors(
        formatter_store,
        children,
        head_node_count,
        formatter,
        string_table,
    )?;

    for (child_index, &child_id) in children.iter().enumerate() {
        let child_ref = child_id;
        let child_eligibility = {
            let child = formatter_store
                .effective_node(child_ref)
                .map_err(TemplateError::from)?;
            ChildRunEligibility {
                is_child_template: matches!(child.kind, TemplateIrNodeKind::ChildTemplate { .. }),
                is_body_eligible: is_body_eligible_kind(
                    &child.kind,
                    inline_slots.get(child_index).copied().unwrap_or(false),
                ),
            }
        };

        let is_head_child_template =
            child_index < head_node_count && child_eligibility.is_child_template;
        let is_eligible = child_eligibility.is_body_eligible && !is_head_child_template;

        if is_eligible {
            current_run.push(child_id);
            continue;
        }

        if !current_run.is_empty() {
            let run_position = run_position_for_run(is_first_run, false);
            let (replacement, warnings, run_changed) = process_formatter_run(
                formatter_store,
                &current_run,
                run_position,
                pre_format_passes,
                post_format_passes,
                formatter,
                string_table,
            )?;

            new_children.extend(replacement);
            append_diagnostics(&mut all_warnings, warnings);
            content_changed |= run_changed;
            current_run.clear();
            is_first_run = false;
        }

        new_children.push(child_id);
    }

    if !current_run.is_empty() {
        let run_position = run_position_for_run(is_first_run, true);
        let (replacement, warnings, run_changed) = process_formatter_run(
            formatter_store,
            &current_run,
            run_position,
            pre_format_passes,
            post_format_passes,
            formatter,
            string_table,
        )?;

        new_children.extend(replacement);
        append_diagnostics(&mut all_warnings, warnings);
        content_changed |= run_changed;
    }

    let root = if !content_changed && new_children.len() == children.len() {
        // Fast path: nothing changed, so the original node is still valid.
        original_node_ref
    } else {
        formatter_store.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: new_children,
            },
            span,
        ))
    };

    Ok(TirFormatterResult {
        root,
        warnings: all_warnings,
    })
}

/// Ask the formatter which slot occurrences belong to an inline construct. Other
/// structural nodes remain barriers, preserving the existing independent runs.
fn classify_inline_slot_anchors(
    formatter_store: &FormatterStore<'_>,
    children: &[TemplateIrNodeId],
    head_node_count: usize,
    formatter: Option<&RunFormatter>,
    string_table: &StringTable,
) -> Result<Vec<bool>, TemplateError> {
    let Some(formatter) = formatter.filter(|formatter| {
        formatter_store.might_have_slots && formatter.formatter.accepts_slot_anchors()
    }) else {
        return Ok(Vec::new());
    };

    let mut has_slot = false;
    let mut has_backtick = false;
    for &child_id in children.iter().skip(head_node_count) {
        let node = formatter_store
            .effective_node(child_id)
            .map_err(TemplateError::from)?;
        match &node.kind {
            TemplateIrNodeKind::Slot { .. } => has_slot = true,
            TemplateIrNodeKind::Text {
                text,
                origin: TemplateSegmentOrigin::Body,
                ..
            } => has_backtick |= string_table.resolve(*text).contains('`'),
            _ => {}
        }
        if has_slot && has_backtick {
            break;
        }
    }
    if !has_slot || !has_backtick {
        return Ok(Vec::new());
    }

    let mut inline_slots = vec![false; children.len()];
    let mut pieces = Vec::new();
    let mut classify = |pieces: Vec<FormatterInputPiece>| -> Result<(), TemplateError> {
        if !pieces.is_empty() {
            for anchor in formatter
                .formatter
                .inline_slot_anchors(FormatterInput { pieces }, string_table)?
            {
                // Classification IDs are absolute child positions, even after
                // a head prefix or an intervening structural boundary.
                let Some(slot) = inline_slots.get_mut(anchor.0) else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "formatter returned a slot outside its input sequence",
                    )
                    .into());
                };
                *slot = true;
            }
        }
        Ok(())
    };
    for (index, &child_id) in children.iter().enumerate().skip(head_node_count) {
        let node = formatter_store
            .effective_node(child_id)
            .map_err(TemplateError::from)?;
        if !is_body_eligible_kind(&node.kind, true) {
            classify(std::mem::take(&mut pieces))?;
            continue;
        }
        let kind = match &node.kind {
            TemplateIrNodeKind::Text { text, .. } => {
                pieces.push(FormatterInputPiece::Text(FormatterTextPiece {
                    text: *text,
                    span: node.span,
                }));
                continue;
            }
            TemplateIrNodeKind::Slot { .. } => FormatterOpaqueKind::SlotBoundary,
            _ => opaque_kind_for_kind(formatter_store, &node.kind).map_err(TemplateError::from)?,
        };
        pieces.push(FormatterInputPiece::Opaque(FormatterOpaquePiece {
            id: FormatterAnchorId(index),
            kind,
        }));
    }
    classify(pieces)?;
    Ok(inline_slots)
}

// -------------------------
//  Run membership
// -------------------------

/// Returns true when a node kind can participate in a contiguous formatter run.
///
/// Body text, body expressions and opaque child templates are formatter-visible.
/// A formatter may also preserve a slot as an opaque anchor; other structural
/// nodes and head-origin content still break runs.
fn is_body_eligible_kind(kind: &TemplateIrNodeKind, accepts_slot_anchors: bool) -> bool {
    match kind {
        TemplateIrNodeKind::Text { origin, .. } => *origin == TemplateSegmentOrigin::Body,

        TemplateIrNodeKind::DynamicExpression { origin, .. } => {
            *origin == TemplateSegmentOrigin::Body
        }

        TemplateIrNodeKind::ChildTemplate { .. } => true,

        TemplateIrNodeKind::Slot { .. } => accepts_slot_anchors,

        _ => false,
    }
}

/// A head-only text splice is an opaque expression anchor, even before its
/// arguments complete. Parent Markdown code spans can cross those anchors
/// but never a child template body.
fn child_template_is_head_expression_insert_in_tir(
    formatter_store: &FormatterStore<'_>,
    reference: &TemplateTirChildReference,
) -> Result<bool, InfrastructureFailure> {
    let child_view = formatter_store.structural_child_view(*reference)?;
    let child_template = child_view.root_template()?;
    let root_node_ref = child_template.root;
    let root_node = child_view.effective_node(root_node_ref)?;

    let candidate_ids = match &root_node.kind {
        TemplateIrNodeKind::Sequence { children } => children.as_slice(),
        _ => std::slice::from_ref(&root_node_ref),
    };

    if candidate_ids.is_empty() {
        return Ok(false);
    }

    let mut saw_head_text = false;
    for node_id in candidate_ids {
        let node = child_view.effective_node(*node_id)?;

        match &node.kind {
            TemplateIrNodeKind::Text { origin, .. } if *origin == TemplateSegmentOrigin::Head => {
                saw_head_text = true;
            }
            TemplateIrNodeKind::DynamicExpression { .. }
            | TemplateIrNodeKind::RetainedNumericIntake(_)
                if node.is_head_text_operand =>
            {
                saw_head_text = true;
            }
            TemplateIrNodeKind::Provenance(_) => {}
            _ => return Ok(false),
        }
    }

    Ok(saw_head_text)
}

/// Classifies a body-eligible node kind into the opaque anchor kind used by the
/// formatter pipeline.
///
/// WHAT: child-template nodes become `ChildTemplate` anchors unless they are
/// head-expression inserts, which become `DynamicExpression` anchors; body
/// dynamic expressions and permitted slots become `DynamicExpression` anchors.
/// WHY: the `$md` inline-code pass distinguishes these two kinds without
/// inspecting its content, and head-expression inserts must pair like direct
/// dynamic-expression anchors. Accepting the kind directly avoids a repeated
/// `effective_node` read when the caller already holds the node borrow.
fn opaque_kind_for_kind(
    formatter_store: &FormatterStore<'_>,
    kind: &TemplateIrNodeKind,
) -> Result<FormatterOpaqueKind, InfrastructureFailure> {
    match kind {
        TemplateIrNodeKind::ChildTemplate { reference } => {
            if child_template_is_head_expression_insert_in_tir(formatter_store, reference)? {
                Ok(FormatterOpaqueKind::DynamicExpression)
            } else {
                Ok(FormatterOpaqueKind::ChildTemplate)
            }
        }
        TemplateIrNodeKind::DynamicExpression { .. } | TemplateIrNodeKind::Slot { .. } => {
            Ok(FormatterOpaqueKind::DynamicExpression)
        }

        _ => crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "TIR formatter view attempted to anchor unsupported node kind: {kind:?}",
        ),
    }
}

// -------------------------
//  Run processing
// -------------------------

/// Processes one contiguous formatter run through whitespace passes and the
/// style formatter.
///
/// WHAT: builds `FormatterInput` from the run, runs pre-format whitespace
/// passes, the formatter, and post-format whitespace passes, then maps the
/// output back to TIR node IDs using a local anchor side-table.
/// WHY: this is the core adapter step that lets existing formatters consume TIR
/// data and produce TIR data.
fn process_formatter_run(
    formatter_store: &mut FormatterStore<'_>,
    run: &[TemplateIrNodeId],
    run_position: TemplateBodyRunPosition,
    pre_format_passes: &[TemplateWhitespacePassProfile],
    post_format_passes: &[TemplateWhitespacePassProfile],
    formatter: Option<&RunFormatter>,
    string_table: &mut StringTable,
) -> Result<(Vec<TemplateIrNodeId>, DiagnosticBag, bool), TemplateError> {
    if run.is_empty() {
        return Ok((Vec::new(), DiagnosticBag::new(), false));
    }

    let representative_span = representative_span_for_run(formatter_store, run)?;

    let mut input_pieces: Vec<FormatterInputPiece> = Vec::with_capacity(run.len());
    let mut anchor_side_table: Vec<TemplateIrNodeId> = Vec::with_capacity(run.len());
    // Text before the first anchor, then the text after each anchor in side-table order.
    let mut segment_spans = vec![representative_span];
    let mut segment_has_text = false;
    for &node_id in run {
        let node_ref = node_id;
        let node = formatter_store
            .effective_node(node_ref)
            .map_err(TemplateError::from)?;

        match &node.kind {
            TemplateIrNodeKind::Text { text, .. } => {
                if !segment_has_text
                    && let Some(span) = visible_text_span(node.span, string_table.resolve(*text))
                    && let Some(segment) = segment_spans.last_mut()
                {
                    *segment = Some(span);
                    segment_has_text = true;
                }
                input_pieces.push(FormatterInputPiece::Text(FormatterTextPiece {
                    text: *text,
                    span: node.span,
                }));
            }

            _ => {
                let anchor_id = FormatterAnchorId(anchor_side_table.len());
                anchor_side_table.push(node_id);
                segment_spans.push(node.span.or(representative_span));
                segment_has_text = false;

                input_pieces.push(FormatterInputPiece::Opaque(FormatterOpaquePiece {
                    id: anchor_id,
                    kind: opaque_kind_for_kind(formatter_store, &node.kind)
                        .map_err(TemplateError::from)?,
                }));
            }
        }
    }

    let input = FormatterInput {
        pieces: input_pieces,
    };

    // 1. Pre-format whitespace passes, then 2. the style formatter.
    //
    // A formatter with no pre-format pass receives its text pieces directly. The whitespace
    // adapter rebuilds pieces without spans, so routing through it would replace every exact
    // authored span with the run's representative span and misplace formatter-owned warnings.
    let mut formatter_warnings = DiagnosticBag::new();
    let mut output = match formatter {
        Some(fmt) => {
            let formatter_input = if pre_format_passes.is_empty() {
                input
            } else if fmt.formatter.requires_authored_text_spans() {
                apply_whitespace_passes_to_input_preserving_spans(
                    input,
                    pre_format_passes,
                    run_position,
                    string_table,
                )
            } else {
                let whitespace_output = apply_whitespace_passes_to_input(
                    input,
                    pre_format_passes,
                    run_position,
                    string_table,
                );
                output_to_input(whitespace_output, representative_span, string_table)
            };
            let formatter_result = {
                let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
                fmt.formatter
                    .format(formatter_input, &mut diagnostic_strings)?
            };
            formatter_warnings = formatter_result.warnings;
            formatter_result.output
        }
        None => {
            apply_whitespace_passes_to_input(input, pre_format_passes, run_position, string_table)
        }
    };

    // 3. Post-format whitespace passes.
    if !post_format_passes.is_empty() {
        let post_input = output_to_input(output, representative_span, string_table);

        output = apply_whitespace_passes_to_input(
            post_input,
            post_format_passes,
            run_position,
            string_table,
        );
    }

    // 4. Map formatter output back to TIR nodes.
    let (replacement_nodes, content_changed) = output_to_tir_nodes(
        formatter_store,
        output,
        &anchor_side_table,
        &segment_spans,
        string_table,
    )?;

    // A run is considered changed if its output node IDs differ from the input.
    let run_changed = content_changed
        || replacement_nodes.len() != run.len()
        || !replacement_nodes
            .iter()
            .zip(run.iter())
            .all(|(a, b)| a == b);

    Ok((replacement_nodes, formatter_warnings, run_changed))
}

/// Maps formatter output pieces back to TIR nodes.
///
/// WHAT: text output becomes a new body `Text` node with the authored span of the text
/// between the same anchors, from `segment_spans`; ordinary opaque anchors look up the local
/// side-table and reuse the original TIR node; a formatter-generated site-root
/// anchor becomes a structural expression node.
/// WHY: slot routing can accept text before a child and refuse the text after it, so one span
/// for the whole run would report the accepted text. Child-template
/// opacity and dynamic-expression payloads remain attached to their original nodes.
fn output_to_tir_nodes(
    formatter_store: &mut FormatterStore<'_>,
    output: crate::compiler_frontend::ast::templates::formatter_contract::FormatterOutput,
    anchor_side_table: &[TemplateIrNodeId],
    segment_spans: &[Option<SourceSpan>],
    string_table: &mut StringTable,
) -> Result<(Vec<TemplateIrNodeId>, bool), TemplateError> {
    let mut nodes = Vec::with_capacity(output.pieces.len());
    let mut segment_span = segment_spans[0];
    let mut content_changed = false;

    for piece in output.pieces {
        match piece {
            FormatterOutputPiece::Text(text) => {
                let text_id = string_table.intern(&text);
                let byte_len = text.len();

                nodes.push(formatter_store.store.push_node(TemplateIrNode::new(
                    TemplateIrNodeKind::Text {
                        text: text_id,
                        byte_len,
                        origin: TemplateSegmentOrigin::Body,
                    },
                    segment_span,
                )));

                content_changed = true;
            }

            FormatterOutputPiece::Opaque(anchor) => {
                if anchor.kind == FormatterOpaqueKind::SiteRoot {
                    nodes.push(push_structural_node(
                        formatter_store,
                        ConstStringPiece::SiteRoot(0),
                        segment_span,
                    )?);
                    content_changed = true;
                    continue;
                }

                let Some(node_id) = anchor_side_table.get(anchor.id.0).copied() else {
                    return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                        "TIR formatter view received invalid opaque anchor id {}; only {} anchors exist for this formatter run.",
                        anchor.id.0,
                        anchor_side_table.len()
                    ))
                    .into());
                };

                nodes.push(node_id);
                segment_span = segment_spans[anchor.id.0 + 1];
            }

            FormatterOutputPiece::GeneratedLink(link) => {
                let family = match formatter_store.link_services {
                    Some(services) => {
                        services
                            .generated_link(
                                link.from_site_root,
                                &link.family,
                                Some(link.key.clone()),
                                link.span,
                            )
                            .map_err(TemplateError::Diagnostic)?
                            .family
                    }
                    None => {
                        bind_generated_family(None, link.from_site_root, &link.family, link.span)
                            .map_err(TemplateError::Diagnostic)?
                    }
                };
                let target = string_table.get_or_intern(generated_link_target(&family, &link.key));
                nodes.push(push_structural_node(
                    formatter_store,
                    ConstStringPiece::GeneratedLink(target, 0),
                    link.span.or(segment_span),
                )?);
                content_changed = true;
            }
        }
    }

    Ok((nodes, content_changed))
}

/// Appends the expression node of one structural piece which a formatter made from text.
fn push_structural_node(
    formatter_store: &mut FormatterStore<'_>,
    piece: ConstStringPiece,
    span: Option<SourceSpan>,
) -> Result<TemplateIrNodeId, TemplateError> {
    let site_id = formatter_store.store.next_expression_site_id();
    let value = formatter_store
        .const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Pieces(vec![piece])),
            span,
        )
        .map_err(TemplateError::from)?;
    let expression = formatter_store
        .expressions
        .constant(
            value,
            builtin_type_ids::STRING,
            None,
            ValueMode::ImmutableOwned,
        )
        .map_err(TemplateError::from)?;
    Ok(formatter_store.store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::DynamicExpression {
            expression: expression.id(),
            origin: TemplateSegmentOrigin::Body,
            site_id,
        },
        None,
    )))
}

// -------------------------
//  Source spans
// -------------------------

/// Chooses a `TemplateBodyRunPosition` for a run based on whether it is the
/// first/last run in the parent sequence.
fn run_position_for_run(is_first_run: bool, is_last_run: bool) -> TemplateBodyRunPosition {
    match (is_first_run, is_last_run) {
        (true, true) => TemplateBodyRunPosition::Only,
        (true, false) => TemplateBodyRunPosition::First,
        (false, true) => TemplateBodyRunPosition::Last,
        (false, false) => TemplateBodyRunPosition::Middle,
    }
}

/// Narrows a text node's span to its visible text, or returns `None` for layout alone.
///
/// A body's text starts at the line break after the previous item, which is not where a reader
/// finds the content.
fn visible_text_span(span: Option<SourceSpan>, text: &str) -> Option<SourceSpan> {
    let span = span?;
    let visible = text.trim();
    if visible.is_empty() {
        return None;
    }
    let layout = text.len() - text.trim_start().len();
    let narrowed = u32::try_from(text.len()).ok().and_then(|length| {
        // Both parts are within `length`, so they fit as well.
        span.narrow_inline(layout as u32, visible.len() as u32, length)
    });
    Some(narrowed.unwrap_or(span))
}

/// Selects the first authored span in a formatter run for adapter diagnostics.
///
/// Formatter output itself is synthetic and receives no durable TIR span, but
/// intermediate formatter input retains the run's authored provenance.
fn representative_span_for_run(
    formatter_store: &FormatterStore<'_>,
    run: &[TemplateIrNodeId],
) -> Result<Option<SourceSpan>, TemplateError> {
    for &node_id in run {
        let node = formatter_store
            .effective_node(node_id)
            .map_err(TemplateError::from)?;
        if node.span.is_some() {
            return Ok(node.span);
        }
    }
    Ok(None)
}

// -------------------------
//  Diagnostics
// -------------------------

fn append_diagnostics(target: &mut DiagnosticBag, appended: DiagnosticBag) {
    target.append(appended);
}
