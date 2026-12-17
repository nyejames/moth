//! Central TIR storage.
//!
//! `TemplateIrStore` owns every TIR template, node, wrapper set, overlay and
//! slot-plan entry in contiguous private vectors. Consumers obtain cheap `Copy`
//! IDs and use checked lookup or named mutation APIs.
//!
//! The store is AST-local. It is not shared with HIR, backends or the public
//! API. Each module AST construction may create its own store; the store is
//! dropped when the AST stage finishes template processing for that module.
//!
//! Low-level `push_template` and `push_node` append records. They do not prove
//! that every stored ID is reachable or that the reachable graph is well
//! formed. Preparation remains the exhaustive authority validator.
//!
//! Concept-specific mutation lives in sibling modules:
//! `control_flow`, `slot_plans` and `overlays`.

mod control_flow;
mod overlays;
mod slot_plans;

#[cfg(test)]
#[path = "tests/store_support.rs"]
mod store_support;

use crate::compiler_frontend::arena::capacity::FrontendArenaCapacityEstimate;
use crate::compiler_frontend::ast::const_values::ConstValueId;
use crate::compiler_frontend::ast::expressions::expression_store::ExprId;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::{
    SlotPlaceholder, StoredTemplateKind, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::TemplateLoopHeader;
use crate::compiler_frontend::ast::templates::tir::ids::{
    ChildTemplateOccurrenceId, ExpressionSiteId, NumericTemplateIntakeSiteId, SlotOccurrenceId,
    TemplateIrId, TemplateIrNodeId, TemplateSlotPlanId, TemplateWrapperSetId,
};
use crate::compiler_frontend::ast::templates::tir::node::{
    TemplateIr, TemplateIrNode, TemplateIrNodeKind, TemplateLoopHeaderExpressionSites,
    TirSlotPlaceholder,
};
use crate::compiler_frontend::ast::templates::tir::numeric_intake::{
    NumericTemplateIntakeIndex, NumericTemplateIntakeRecord, RetainedCollectionHeaderRecord,
    RetainedRangeHeaderRecord, RetainedSelectorRecord,
};
use crate::compiler_frontend::ast::templates::tir::overlays::{
    TirExpressionOverlay, TirSlotResolutionOverlay, TirWrapperContextOverlay,
};
use crate::compiler_frontend::ast::templates::tir::refs::TemplateWrapperReference;
use crate::compiler_frontend::ast::templates::tir::refs::{
    TemplateTirChildReference, TemplateTirReference,
};
use crate::compiler_frontend::ast::templates::tir::summary::{
    TemplateIrSummary, summarize_existing_root, summarize_runtime_slot_representation,
};
use crate::compiler_frontend::ast::templates::tir::wrapper_sets::wrapper_sets_are_equivalent;
use crate::compiler_frontend::ast::templates::tir::{ConstructionOutput, RoutedSlotArgument};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringId;
use rustc_hash::FxHashMap;
use std::rc::Rc;

pub(crate) use control_flow::ControlFlowBodyKind;
#[cfg(test)]
pub(crate) use store_support::MalformedTirStore;

use slot_plans::SlotPlanSlot;

// -------------------------
//  Side-table types
// -------------------------

/// A reusable set of child-wrapper template refs.
///
/// Wrapper sets store effective wrapper references (root, phase and
/// value-carried context). A wrapper's effective identity is not only its
/// structural root.
#[derive(Clone, Debug)]
pub(crate) struct TemplateWrapperSet {
    /// Effective wrapper refs, innermost to outermost as stored on the AST
    /// `Template`.
    pub(crate) wrappers: Vec<TemplateWrapperReference>,
}

/// The application owns the prefix. Inherited wrapper arguments follow it
/// for replay but do not acquire the application's scheduling obligations.
#[derive(Clone, Debug)]
struct SlotFoldSources {
    nodes: Rc<[TemplateIrNodeId]>,
    retained_count: usize,
}

#[derive(Debug)]
struct RoutedChildRole {
    argument: RoutedSlotArgument,
    result: Result<Option<OrderedContributionRole>, TemplateError>,
}

#[derive(Debug, Default)]
struct ProvisionalWrapperUses {
    sets: Vec<TemplateWrapperSetId>,
    derived_roots: Vec<TemplateIrId>,
}

/// Half-open range of one template's entries in `presence_only_payload_nodes`.
#[derive(Clone, Copy, Debug)]
struct PresenceOnlyPayloadRange {
    start: usize,
    end: usize,
}

#[derive(Debug, Default)]
struct InlineTemplateOccurrence {
    skipped_fold: bool,
    root: Option<TemplateIrId>,
}

// -------------------------
//  Template IR Store
// -------------------------

/// Central owned storage for all TIR data within one module's template subsystem.
///
/// Invariants that checked APIs maintain:
/// - every issued ID indexes an entry in its collection
/// - `get_slot_plan` returns only committed plans
/// - derived publication copies complete source identity
///
/// Append APIs do not prove that the reachable graph is complete. Preparation
/// is the exhaustive validator for reachable authority.
#[derive(Debug)]
pub(crate) struct TemplateIrStore {
    next_slot_occurrence: u32,
    next_child_template_occurrence: u32,
    next_expression_site: u32,
    next_numeric_template_intake: u32,

    templates: Vec<TemplateIr>,
    completed_slot_schemas: FxHashMap<
        (TemplateIrId, super::overlays::TemplateViewContext),
        Rc<super::slot_layout::TirSlotSchema>,
    >,
    nodes: Vec<TemplateIrNode>,
    wrapper_sets: Vec<TemplateWrapperSet>,
    // Only sets containing a provisional edge lent through a StoreOne boundary
    // need adjustment when that edge's authored construction settles.
    provisional_wrapper_uses: FxHashMap<TemplateIrId, ProvisionalWrapperUses>,
    provisional_wrapper_origins: FxHashMap<TemplateIrId, TemplateIrId>,
    slot_plans: Vec<SlotPlanSlot>,
    expression_overlays: Vec<TirExpressionOverlay>,
    slot_resolution_overlays: Vec<TirSlotResolutionOverlay>,
    wrapper_context_overlays: Vec<TirWrapperContextOverlay>,
    pub(super) numeric_template_intakes: Vec<NumericTemplateIntakeRecord>,
    pub(super) numeric_intake_index: NumericTemplateIntakeIndex,
    /// Retained range loop headers whose operands complete at the owning body root.
    ///
    /// WHY: a range header keeps parse-time data (loop bindings, end kind, already built
    ///      operands) that must not sit inside TIR, because the position stays payload-free until
    ///      the root selects every operand's type and installs the finished `RangeLoopSpec`.
    pub(super) retained_range_headers: Vec<RetainedRangeHeaderRecord>,
    /// Parsed capture patterns of retained conditional selectors.
    ///
    /// WHY: the pattern is authored AST data the conditional node needs at completion; store
    ///      scratch keeps the TIR position payload-free until then.
    pub(super) retained_selector_patterns: Vec<RetainedSelectorRecord>,
    /// Concrete bindings of retained collection loop headers, keyed by their position node.
    ///
    /// WHY: the bindings are final at parse time but only the completed iterable makes the `Loop`
    ///      node buildable, so the row waits beside the position instead of inside it.
    pub(super) retained_collection_headers: Vec<RetainedCollectionHeaderRecord>,
    /// Rebuilt TIR roots for imported const-template constants, keyed by their stable value.
    ///
    /// WHY: every reference to one constant must share one TIR root, so the rebuild runs once per
    ///      `ConstValueId` per module build instead of once per reference.
    rebuilt_const_template_roots: FxHashMap<ConstValueId, TemplateIrId>,
    /// Only structural values need an entry, keyed by their exact prepared view.
    stored_template_kinds: FxHashMap<TemplateTirReference, StoredTemplateKind>,
    /// Facts tied to the authored use. A binding read or function result has
    /// its own expression identity and does not inherit an inline boundary.
    inline_template_occurrences: FxHashMap<ExprId, InlineTemplateOccurrence>,
    /// Authored name of an `$in` contribution that came from a named constant.
    ///
    /// WHAT: maps one `InsertContribution` node to the source-visible name the author wrote.
    /// WHY: a contribution references the reusable `$in` helper template, so the authored
    ///      name is not recoverable from the node or its helper. Diagnostics that reject an
    ///      escaped insert name the authored constant instead of the helper definition.
    insert_contribution_names: FxHashMap<TemplateIrNodeId, StringId>,
    /// Authored `$in` token spans for slot insert helper templates.
    ///
    /// WHAT: maps one slot insert helper template to its authored directive site.
    /// WHY: only slot insert helpers need the site, so a sparse side table keeps the
    ///      optional span out of every `TemplateIr` row.
    slot_insert_directive_spans: FxHashMap<TemplateIrId, SourceSpan>,
    /// Routed payloads a composed wrapper application dropped because only `$supplied`
    /// guards consume their keys.
    ///
    /// WHAT: maps one template to its range of discarded payload nodes in
    ///       `presence_only_payload_nodes`. Every derived version of a template shares
    ///       its source's range.
    /// WHY: preparation needs retained numeric positions and, when required,
    ///      const eligibility. Capacity proof still checks independent fixed
    ///      receivers. Neither reader evaluates these payloads or contributes
    ///      them to runtime plans or HIR.
    presence_only_payloads: FxHashMap<TemplateIrId, PresenceOnlyPayloadRange>,
    presence_only_payload_nodes: Vec<TemplateIrNodeId>,
    // Ordered contributions retain authored source order even when the composed
    // tree repeats or reorders their occurrences.
    ordered_slot_fold_sources: FxHashMap<TemplateIrId, SlotFoldSources>,
    // Only shared loop receivers need a separate aggregate contract. The
    // authored source prefix executes on first entry; inherited sources replay
    // later, when the aggregate exists.
    loop_heads: FxHashMap<TemplateIrId, LoopHeadContract>,
    // Only decorated children that need to lend edges before their head
    // application routes keep an intake result here.
    routed_child_roles: FxHashMap<TemplateIrNodeId, RoutedChildRole>,
}

#[derive(Clone, Copy, Debug)]
struct LoopHeadContract {
    marker: TemplateIrNodeId,
    aggregate: ConstructionOutput,
    source_count: usize,
}

pub(super) struct LoopHead<'a> {
    pub(super) prefix: &'a [TemplateIrNodeId],
    pub(super) receiver: TemplateIrNodeId,
    pub(super) marker: TemplateIrNodeId,
    pub(super) reference: super::refs::TemplateTirChildReference,
    pub(super) aggregate: ConstructionOutput,
    pub(super) sources: &'a [TemplateIrNodeId],
}

impl TemplateIrStore {
    pub(crate) fn new() -> Self {
        Self {
            next_slot_occurrence: 0,
            next_child_template_occurrence: 0,
            next_expression_site: 0,
            next_numeric_template_intake: 0,
            templates: Vec::new(),
            completed_slot_schemas: FxHashMap::default(),
            nodes: Vec::new(),
            wrapper_sets: Vec::new(),
            provisional_wrapper_uses: FxHashMap::default(),
            provisional_wrapper_origins: FxHashMap::default(),
            slot_plans: Vec::new(),
            expression_overlays: Vec::new(),
            slot_resolution_overlays: Vec::new(),
            wrapper_context_overlays: Vec::new(),
            numeric_template_intakes: Vec::new(),
            numeric_intake_index: NumericTemplateIntakeIndex::default(),
            retained_range_headers: Vec::new(),
            retained_selector_patterns: Vec::new(),
            retained_collection_headers: Vec::new(),
            rebuilt_const_template_roots: FxHashMap::default(),
            stored_template_kinds: FxHashMap::default(),
            inline_template_occurrences: FxHashMap::default(),
            insert_contribution_names: FxHashMap::default(),
            slot_insert_directive_spans: FxHashMap::default(),
            presence_only_payloads: FxHashMap::default(),
            presence_only_payload_nodes: Vec::new(),
            ordered_slot_fold_sources: FxHashMap::default(),
            loop_heads: FxHashMap::default(),
            routed_child_roles: FxHashMap::default(),
        }
    }

    /// Creates a store pre-sized from a module-level capacity estimate.
    ///
    /// The estimate is policy-only and does not affect correctness.
    pub(crate) fn with_capacity_estimate(estimate: FrontendArenaCapacityEstimate) -> Self {
        let template_capacity = estimate.templates;
        let node_capacity = estimate.template_atoms;
        let side_capacity = template_capacity;

        Self {
            next_slot_occurrence: 0,
            next_child_template_occurrence: 0,
            next_expression_site: 0,
            next_numeric_template_intake: 0,
            templates: Vec::with_capacity(template_capacity),
            completed_slot_schemas: FxHashMap::default(),
            nodes: Vec::with_capacity(node_capacity),
            wrapper_sets: Vec::with_capacity(side_capacity),
            provisional_wrapper_uses: FxHashMap::default(),
            provisional_wrapper_origins: FxHashMap::default(),
            slot_plans: Vec::with_capacity(side_capacity),
            expression_overlays: Vec::with_capacity(side_capacity),
            slot_resolution_overlays: Vec::with_capacity(side_capacity),
            wrapper_context_overlays: Vec::with_capacity(side_capacity),
            numeric_template_intakes: Vec::new(),
            numeric_intake_index: NumericTemplateIntakeIndex::default(),
            retained_range_headers: Vec::new(),
            retained_selector_patterns: Vec::new(),
            retained_collection_headers: Vec::new(),
            rebuilt_const_template_roots: FxHashMap::default(),
            stored_template_kinds: FxHashMap::default(),
            inline_template_occurrences: FxHashMap::default(),
            insert_contribution_names: FxHashMap::default(),
            slot_insert_directive_spans: FxHashMap::default(),
            presence_only_payloads: FxHashMap::default(),
            presence_only_payload_nodes: Vec::new(),
            ordered_slot_fold_sources: FxHashMap::default(),
            loop_heads: FxHashMap::default(),
            routed_child_roles: FxHashMap::default(),
        }
    }

    pub(crate) fn record_skipped_inline_fold(&mut self, expression: ExprId) {
        self.inline_template_occurrences
            .entry(expression)
            .or_default()
            .skipped_fold = true;
    }

    pub(crate) fn is_skipped_inline_fold(&self, expression: ExprId) -> bool {
        self.inline_template_occurrences
            .get(&expression)
            .is_some_and(|facts| facts.skipped_fold)
    }

    pub(crate) fn record_inline_template_root(&mut self, expression: ExprId, root: TemplateIrId) {
        self.inline_template_occurrences
            .entry(expression)
            .or_default()
            .root = Some(root);
    }

    pub(super) fn renders_inline(&self, node: &TemplateIrNode, expression: ExprId) -> bool {
        node.ordered_role != Some(OrderedContributionRole::StoreOne)
            || (!node.ordinary_head_item
                && self
                    .inline_template_root(expression)
                    .is_some_and(|template| template.is_receiver_application))
    }

    pub(super) fn inline_template_root(&self, expression: ExprId) -> Option<&TemplateIr> {
        let root = self.inline_template_occurrences.get(&expression)?.root?;
        self.get_template(root)
    }

    pub(crate) fn completed_slot_schema(
        &self,
        root: TemplateIrId,
        context: super::overlays::TemplateViewContext,
    ) -> Option<&Rc<super::slot_layout::TirSlotSchema>> {
        self.completed_slot_schemas.get(&(root, context))
    }

    pub(crate) fn remember_completed_slot_schema(
        &mut self,
        reference: TemplateTirReference,
        schema: Rc<super::slot_layout::TirSlotSchema>,
    ) {
        self.completed_slot_schemas
            .insert((reference.root, reference.context), schema);
    }

    /// Returns the TIR root already rebuilt for one imported const-template constant.
    pub(crate) fn rebuilt_const_template_root(&self, value: ConstValueId) -> Option<TemplateIrId> {
        self.rebuilt_const_template_roots.get(&value).copied()
    }

    /// Records the structural verdict for the exact prepared value view.
    pub(crate) fn remember_stored_template_kind(
        &mut self,
        reference: TemplateTirReference,
        kind: StoredTemplateKind,
    ) {
        self.stored_template_kinds.insert(reference, kind);
    }

    pub(crate) fn stored_template_kind(
        &self,
        reference: TemplateTirReference,
    ) -> Option<StoredTemplateKind> {
        self.stored_template_kinds.get(&reference).copied()
    }

    /// Records the TIR root rebuilt for one imported const-template constant.
    pub(crate) fn remember_rebuilt_const_template_root(
        &mut self,
        value: ConstValueId,
        root: TemplateIrId,
    ) {
        self.rebuilt_const_template_roots.insert(value, root);
    }

    pub(crate) fn next_slot_occurrence_id(&mut self) -> SlotOccurrenceId {
        let id = SlotOccurrenceId::new(self.next_slot_occurrence as usize);
        self.next_slot_occurrence = self
            .next_slot_occurrence
            .checked_add(1)
            .expect("slot occurrence counter overflow; this is a compiler bug");
        id
    }

    pub(crate) fn next_child_template_occurrence_id(&mut self) -> ChildTemplateOccurrenceId {
        let id = ChildTemplateOccurrenceId::new(self.next_child_template_occurrence as usize);
        self.next_child_template_occurrence = self
            .next_child_template_occurrence
            .checked_add(1)
            .expect("child-template occurrence counter overflow; this is a compiler bug");
        id
    }

    /// Issues the next dense numeric template intake site ID.
    ///
    /// WHAT: the site indexes the store's intake table, which appends records in this order.
    /// WHY: body-root completion must address one retained intake without a graph search.
    pub(crate) fn next_numeric_template_intake_site_id(&mut self) -> NumericTemplateIntakeSiteId {
        let id = NumericTemplateIntakeSiteId::new(self.next_numeric_template_intake as usize);
        self.next_numeric_template_intake = self
            .next_numeric_template_intake
            .checked_add(1)
            .expect("numeric template intake site counter overflow; this is a compiler bug");
        id
    }

    pub(crate) fn next_expression_site_id(&mut self) -> ExpressionSiteId {
        let id = ExpressionSiteId::new(self.next_expression_site as usize);
        self.next_expression_site = self
            .next_expression_site
            .checked_add(1)
            .expect("expression site counter overflow; this is a compiler bug");
        id
    }

    /// Allocates expression-site IDs for every expression-bearing position in a
    /// loop header, drawing from the same document-order counter as
    /// `DynamicExpression` and branch-selector sites.
    pub(crate) fn allocate_loop_header_expression_sites(
        &mut self,
        header: &TemplateLoopHeader,
    ) -> TemplateLoopHeaderExpressionSites {
        match header {
            TemplateLoopHeader::Conditional { .. } => {
                TemplateLoopHeaderExpressionSites::Conditional {
                    condition: self.next_expression_site_id(),
                }
            }
            TemplateLoopHeader::Range { range, .. } => TemplateLoopHeaderExpressionSites::Range {
                start: self.next_expression_site_id(),
                end: self.next_expression_site_id(),
                step: range.step.as_ref().map(|_| self.next_expression_site_id()),
            },
            TemplateLoopHeader::Collection { step, .. } => {
                TemplateLoopHeaderExpressionSites::Collection {
                    iterable: self.next_expression_site_id(),
                    step: step.as_ref().map(|_| self.next_expression_site_id()),
                }
            }
        }
    }

    pub(crate) fn template_count(&self) -> usize {
        self.templates.len()
    }

    pub(crate) fn node_count(&self) -> usize {
        self.nodes.len()
    }

    fn allocated_child_template_occurrence_count(&self) -> usize {
        self.next_child_template_occurrence as usize
    }

    fn allocated_expression_site_count(&self) -> usize {
        self.next_expression_site as usize
    }

    /// Appends a newly constructed template. Does not prove reachable-graph
    /// completeness; derived versions must use a named publication path.
    pub(crate) fn push_template(&mut self, template: TemplateIr) -> TemplateIrId {
        let id = TemplateIrId::new(self.templates.len());
        self.templates.push(template);
        id
    }

    /// Versions an existing store-owned template around a new structural root.
    ///
    /// Recomputes structural summary facts from `new_root`. Style, kind,
    /// source span, wrapper set and committed runtime-plan identity stay with the
    /// source. Head-node and wrapper counts are preserved or replaced only
    /// through [`DerivedTemplateMetadata`].
    pub(crate) fn push_structurally_derived_template(
        &mut self,
        source: TemplateIrId,
        new_root: TemplateIrNodeId,
        metadata: DerivedTemplateMetadata,
    ) -> Result<TemplateIrId, InfrastructureFailure> {
        self.validate_derived_publication(source, new_root)?;
        let summary = summarize_existing_root(self, new_root)?;
        let derived = self.derived_template(source, new_root, summary, metadata)?;
        Ok(self.publish_derived_template(source, derived))
    }

    /// Versions an existing store-owned template around a new structural root
    /// whose exact summary the caller already established.
    ///
    /// WHAT: publishes the derived template from `summary` instead of walking
    ///       `new_root` again.
    /// WHY: runtime wrapper fill passes version a prepared source around rebuilt
    ///      fill paths only. The unchanged prefix and suffix edges are already
    ///      validated and summarized by that source, so re-deriving their facts
    ///      per child would make publication linear in the whole decorator.
    ///      Callers must pass the summary `summarize_existing_root` would produce:
    ///      validated source facts combined with the pass's replacements.
    pub(crate) fn push_derived_template_with_summary(
        &mut self,
        source: TemplateIrId,
        new_root: TemplateIrNodeId,
        summary: TemplateIrSummary,
        metadata: DerivedTemplateMetadata,
    ) -> Result<TemplateIrId, InfrastructureFailure> {
        self.validate_derived_publication(source, new_root)?;
        let derived = self.derived_template(source, new_root, summary, metadata)?;
        Ok(self.publish_derived_template(source, derived))
    }

    /// Versions an existing template as a runtime-slot application.
    ///
    /// Computes one summary from the completed wrapper root and the committed
    /// plan's source and site trees, then publishes the derived template with
    /// that plan attached.
    pub(crate) fn push_runtime_slot_derived_template(
        &mut self,
        source: TemplateIrId,
        new_root: TemplateIrNodeId,
        plan: TemplateSlotPlanId,
        metadata: DerivedTemplateMetadata,
    ) -> Result<TemplateIrId, InfrastructureFailure> {
        self.validate_derived_publication(source, new_root)?;
        if self.get_slot_plan(plan).is_none() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR store cannot publish runtime-slot template {source} with missing or uncommitted slot plan {plan}."
                ),
            ));
        }

        let summary = summarize_runtime_slot_representation(self, new_root, plan)?;
        let mut derived = self.derived_template(source, new_root, summary, metadata)?;
        derived.runtime_slot_plan = None;
        let template_id = self.publish_derived_template(source, derived);
        self.attach_runtime_slot_plan(template_id, plan)?;
        Ok(template_id)
    }

    fn validate_derived_publication(
        &self,
        source: TemplateIrId,
        new_root: TemplateIrNodeId,
    ) -> Result<(), InfrastructureFailure> {
        let Some(source_template) = self.get_template(source) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("TIR store cannot derive from unknown source template {source}."),
            ));
        };

        if self.get_node(new_root).is_none() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR store cannot version template {source} around missing root node {new_root}."
                ),
            ));
        }

        if let Some(plan) = source_template.runtime_slot_plan
            && self.get_slot_plan(plan).is_none()
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR store cannot preserve missing or uncommitted slot plan {plan} while deriving template {source}."
                ),
            ));
        }

        Ok(())
    }

    fn derived_template(
        &self,
        source: TemplateIrId,
        new_root: TemplateIrNodeId,
        mut summary: TemplateIrSummary,
        metadata: DerivedTemplateMetadata,
    ) -> Result<TemplateIr, InfrastructureFailure> {
        let source_template = self.get_template(source).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("TIR store cannot derive from unknown source template {source}."),
            )
        })?;
        apply_derived_metadata(&mut summary, source_template, metadata);

        Ok(TemplateIr {
            root: new_root,
            style: source_template.style.clone(),
            kind: source_template.kind.clone(),
            insert_route_source: source_template.insert_route_source,
            summary,
            span: source_template.span,
            conditional_child_wrapper_set: source_template.conditional_child_wrapper_set,
            runtime_slot_plan: source_template.runtime_slot_plan,
            output: source_template.output,
            is_receiver_application: source_template.is_receiver_application,
            capacity_bound: source_template.capacity_bound,
        })
    }

    /// Publishes one derived version and carries its source's template-level side facts.
    ///
    /// WHAT: pushes the version, then gives it the source's presence-only payload range and its
    ///       authored insert directive span.
    /// WHY: every derivation path publishes here, so a formatted, copied or composed version
    ///      cannot silently drop a const-validation obligation or the authored helper site its
    ///      source owed.
    fn publish_derived_template(
        &mut self,
        source: TemplateIrId,
        derived: TemplateIr,
    ) -> TemplateIrId {
        let template_id = self.push_template(derived);
        if let Some(range) = self.presence_only_payloads.get(&source).copied() {
            self.presence_only_payloads.insert(template_id, range);
        }
        if let Some(contract) = self.loop_heads.get(&source).copied() {
            self.loop_heads.insert(template_id, contract);
        }
        if let Some(sources) = self.ordered_slot_fold_sources.get(&source) {
            self.ordered_slot_fold_sources
                .insert(template_id, sources.clone());
        }
        if let Some(span) = self.slot_insert_directive_spans.get(&source).copied() {
            self.slot_insert_directive_spans.insert(template_id, span);
        }
        template_id
    }

    pub(in crate::compiler_frontend::ast::templates) fn mark_receiver_application(
        &mut self,
        id: TemplateIrId,
    ) -> Result<(), InfrastructureFailure> {
        self.template_mut(id)?.is_receiver_application = true;
        Ok(())
    }

    pub(crate) fn set_template_kind(
        &mut self,
        id: TemplateIrId,
        kind: TemplateType,
    ) -> Result<(), InfrastructureFailure> {
        let template = self.template_mut(id)?;
        template.kind = kind;
        Ok(())
    }

    pub(in crate::compiler_frontend::ast) fn set_capacity_bound(
        &mut self,
        id: TemplateIrId,
        bound: usize,
    ) -> Result<(), InfrastructureFailure> {
        self.template_mut(id)?.capacity_bound = Some(bound);
        Ok(())
    }

    /// Retains the authored `$in` token span for one parsed slot insert template.
    pub(crate) fn set_slot_insert_directive_span(
        &mut self,
        id: TemplateIrId,
        span: SourceSpan,
    ) -> Result<(), InfrastructureFailure> {
        if self.get_template(id).is_none() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR store cannot retain an insert directive span for unknown template {id}."
                ),
            ));
        }
        self.slot_insert_directive_spans.insert(id, span);
        Ok(())
    }

    pub(crate) fn attach_runtime_slot_plan(
        &mut self,
        id: TemplateIrId,
        plan: TemplateSlotPlanId,
    ) -> Result<(), InfrastructureFailure> {
        if self.get_slot_plan(plan).is_none() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR store cannot attach missing or uncommitted slot plan {plan} to template {id}."
                ),
            ));
        }

        let template = self.template_mut(id)?;
        template.runtime_slot_plan = Some(plan);
        Ok(())
    }

    pub(crate) fn set_conditional_child_wrapper_set(
        &mut self,
        id: TemplateIrId,
        wrapper_set: TemplateWrapperSetId,
    ) -> Result<(), InfrastructureFailure> {
        if self.get_wrapper_set(wrapper_set).is_none() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR store cannot attach missing wrapper set {wrapper_set} to template {id}."
                ),
            ));
        }

        let template = self.template_mut(id)?;
        template.conditional_child_wrapper_set = Some(wrapper_set);
        Ok(())
    }

    pub(crate) fn push_node(&mut self, node: TemplateIrNode) -> TemplateIrNodeId {
        let id = TemplateIrNodeId::new(self.nodes.len());
        self.nodes.push(node);
        id
    }

    /// Pushes an `$in` contribution node and records its authored name.
    ///
    /// WHAT: appends the contribution node, then stores the source-visible name when the
    ///       contribution came from one named constant.
    /// WHY: keeping the name beside the node lets any later copy or diagnostic find which
    ///       authored insert a node represents without re-reading AST syntax.
    pub(crate) fn push_insert_contribution(
        &mut self,
        template: TemplateIrId,
        authored_name: Option<StringId>,
        span: Option<SourceSpan>,
    ) -> TemplateIrNodeId {
        let node_id = self.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::InsertContribution { template },
            span,
        ));
        if let Some(name) = authored_name {
            self.insert_contribution_names.insert(node_id, name);
        }
        node_id
    }

    /// Returns the authored name recorded for one insert contribution node.
    pub(crate) fn insert_contribution_name(&self, node_id: TemplateIrNodeId) -> Option<StringId> {
        self.insert_contribution_names.get(&node_id).copied()
    }

    /// Records the payload nodes one composed application discarded as presence-only.
    ///
    /// The application keeps any payloads its wrapper version already owed, followed by
    /// the new ones, so one walk covers both in a deterministic order.
    pub(crate) fn record_presence_only_payloads(
        &mut self,
        template: TemplateIrId,
        payloads: &[TemplateIrNodeId],
    ) {
        let start = self.presence_only_payload_nodes.len();
        if let Some(inherited) = self.presence_only_payloads.get(&template).copied() {
            self.presence_only_payload_nodes
                .extend_from_within(inherited.start..inherited.end);
        }
        self.presence_only_payload_nodes.extend_from_slice(payloads);
        let range = PresenceOnlyPayloadRange {
            start,
            end: self.presence_only_payload_nodes.len(),
        };
        self.presence_only_payloads.insert(template, range);
    }

    pub(crate) fn presence_only_payloads(&self, template: TemplateIrId) -> &[TemplateIrNodeId] {
        self.presence_only_payloads
            .get(&template)
            .map_or(&[], |range| {
                &self.presence_only_payload_nodes[range.start..range.end]
            })
    }

    pub(super) fn record_loop_head(
        &mut self,
        receiver: TemplateIrId,
        marker: TemplateIrNodeId,
        aggregate: ConstructionOutput,
        source_count: usize,
    ) {
        self.loop_heads.insert(
            receiver,
            LoopHeadContract {
                marker,
                aggregate,
                source_count,
            },
        );
    }

    /// A composed head ends in its receiver, after the ordinary prefix.
    pub(super) fn loop_head(&self, root: TemplateIrNodeId) -> Option<LoopHead<'_>> {
        let TemplateIrNodeKind::Sequence { children } = &self.get_node(root)?.kind else {
            return None;
        };
        let (&receiver, prefix) = children.split_last()?;
        let TemplateIrNodeKind::ChildTemplate { reference, .. } = &self.get_node(receiver)?.kind
        else {
            return None;
        };
        let contract = self.loop_heads.get(&reference.root)?;
        Some(LoopHead {
            prefix,
            receiver,
            reference: *reference,
            marker: contract.marker,
            aggregate: contract.aggregate,
            sources: &self.ordered_slot_fold_sources(reference.root)[..contract.source_count],
        })
    }

    pub(crate) fn record_ordered_slot_fold_sources(
        &mut self,
        template: TemplateIrId,
        mut sources: Vec<TemplateIrNodeId>,
        retain_sources: bool,
    ) {
        if !sources.is_empty() {
            let retained_count = if retain_sources { sources.len() } else { 0 };
            // An outer application evaluates its arguments before replaying any
            // sources owned by the wrapper it applies.
            if let Some(inherited) = self.ordered_slot_fold_sources.get(&template) {
                sources.extend_from_slice(&inherited.nodes);
            }
            self.ordered_slot_fold_sources.insert(
                template,
                SlotFoldSources {
                    nodes: sources.into(),
                    retained_count,
                },
            );
        }
    }

    pub(crate) fn ordered_slot_fold_sources(&self, template: TemplateIrId) -> &[TemplateIrNodeId] {
        self.ordered_slot_fold_sources
            .get(&template)
            .map_or(&[], |sources| &sources.nodes)
    }

    /// Preparation and dependency discovery must see consumed sources even if no replay survives.
    pub(super) fn retained_slot_sources(&self, template: TemplateIrId) -> &[TemplateIrNodeId] {
        self.ordered_slot_fold_sources
            .get(&template)
            .map_or(&[], |sources| &sources.nodes[..sources.retained_count])
    }

    pub(crate) fn remap_ordered_slot_fold_sources(
        &mut self,
        template: TemplateIrId,
        remapped: &FxHashMap<TemplateIrNodeId, TemplateIrNodeId>,
    ) {
        if let Some(sources) = self.ordered_slot_fold_sources.get_mut(&template)
            && sources
                .nodes
                .iter()
                .any(|node| remapped.get(node).is_some_and(|copy| copy != node))
        {
            for node in Rc::make_mut(&mut sources.nodes) {
                if let Some(&copy) = remapped.get(node) {
                    *node = copy;
                }
            }
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn record_routed_child_role(
        &mut self,
        node: TemplateIrNodeId,
        argument: RoutedSlotArgument,
        result: Result<Option<OrderedContributionRole>, TemplateError>,
    ) {
        self.routed_child_roles
            .insert(node, RoutedChildRole { argument, result });
    }

    pub(super) fn take_routed_child_role(
        &mut self,
        node: TemplateIrNodeId,
        selected: RoutedSlotArgument,
    ) -> Option<Result<Option<OrderedContributionRole>, TemplateError>> {
        let intake = self.routed_child_roles.remove(&node)?;
        (intake.argument.key == selected.key && intake.argument.output() == selected.output())
            .then_some(intake.result)
    }

    pub(in crate::compiler_frontend::ast::templates) fn register_provisional_wrapper(
        &mut self,
        root: TemplateIrId,
    ) {
        self.provisional_wrapper_uses.entry(root).or_default();
    }

    fn provisional_wrapper_origin(&self, root: TemplateIrId) -> TemplateIrId {
        self.provisional_wrapper_origins
            .get(&root)
            .copied()
            .unwrap_or(root)
    }

    pub(super) fn is_provisional_wrapper(&self, root: TemplateIrId) -> bool {
        self.provisional_wrapper_uses
            .contains_key(&self.provisional_wrapper_origin(root))
    }

    /// A stored member inherits text edges only. Unsettled edges register
    /// their use when the filtered set enters the store.
    pub(in crate::compiler_frontend::ast::templates) fn forwarded_text_edge(
        &self,
        mut reference: TemplateWrapperReference,
    ) -> Result<Option<TemplateWrapperReference>, InfrastructureFailure> {
        if self.is_provisional_wrapper(reference.root) {
            reference.text_only_until_settled = true;
            return Ok(Some(reference));
        }
        let wrapper = self.get_template(reference.root).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "A forwarded slot wrapper was missing from the TIR store.",
            )
        })?;
        Ok(wrapper.output.is_text().then_some(reference))
    }

    pub(super) fn inherit_provisional_wrapper_origin(
        &mut self,
        source: TemplateIrId,
        derived: TemplateIrId,
    ) {
        let origin = self.provisional_wrapper_origin(source);
        if let Some(uses) = self.provisional_wrapper_uses.get_mut(&origin) {
            uses.derived_roots.push(derived);
            self.provisional_wrapper_origins.insert(derived, origin);
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn settle_provisional_wrapper(
        &mut self,
        root: TemplateIrId,
        output: ConstructionOutput,
    ) {
        let Some(uses) = self.provisional_wrapper_uses.remove(&root) else {
            return;
        };
        let origins = &self.provisional_wrapper_origins;
        for id in uses.sets {
            self.wrapper_sets[id.index()]
                .wrappers
                .retain_mut(|reference| {
                    if !reference.text_only_until_settled
                        || origins
                            .get(&reference.root)
                            .copied()
                            .unwrap_or(reference.root)
                            != root
                    {
                        return true;
                    }
                    reference.text_only_until_settled = false;
                    output.is_text()
                });
        }
        for derived in uses.derived_roots {
            self.provisional_wrapper_origins.remove(&derived);
        }
    }

    pub(crate) fn push_wrapper_set(
        &mut self,
        wrapper_set: TemplateWrapperSet,
    ) -> TemplateWrapperSetId {
        let id = TemplateWrapperSetId::new(self.wrapper_sets.len());
        for reference in &wrapper_set.wrappers {
            if reference.text_only_until_settled {
                let origin = self.provisional_wrapper_origin(reference.root);
                if let Some(uses) = self.provisional_wrapper_uses.get_mut(&origin)
                    && uses.sets.last() != Some(&id)
                {
                    uses.sets.push(id);
                }
            }
        }
        self.wrapper_sets.push(wrapper_set);
        id
    }

    pub(crate) fn push_or_reuse_wrapper_set(
        &mut self,
        wrappers: &[TemplateWrapperReference],
    ) -> TemplateWrapperSetId {
        for (index, existing) in self.wrapper_sets.iter().enumerate() {
            if wrapper_sets_are_equivalent(&existing.wrappers, wrappers) {
                increment_ast_counter(AstCounter::TirWrapperSetReuseHits);
                return TemplateWrapperSetId::new(index);
            }
        }

        increment_ast_counter(AstCounter::TirWrapperSetsCreated);
        self.push_wrapper_set(TemplateWrapperSet {
            wrappers: wrappers.to_vec(),
        })
    }

    fn push_or_reuse_optional_wrapper_set(
        &mut self,
        wrappers: &[TemplateWrapperReference],
    ) -> Option<TemplateWrapperSetId> {
        if wrappers.is_empty() {
            return None;
        }

        Some(self.push_or_reuse_wrapper_set(wrappers))
    }

    pub(crate) fn tir_slot_placeholder_from_ast(
        &mut self,
        placeholder: &SlotPlaceholder,
    ) -> TirSlotPlaceholder {
        let occurrence_id = self.next_slot_occurrence_id();
        let applied_child_wrapper_set =
            self.push_or_reuse_optional_wrapper_set(&placeholder.applied_child_wrappers);
        let child_wrapper_set =
            self.push_or_reuse_optional_wrapper_set(&placeholder.child_wrappers);

        TirSlotPlaceholder::with_wrapper_sets(
            placeholder.key,
            occurrence_id,
            placeholder.default,
            applied_child_wrapper_set,
            child_wrapper_set,
            placeholder.skip_parent_child_wrappers,
        )
    }

    pub(crate) fn get_template(&self, id: TemplateIrId) -> Option<&TemplateIr> {
        self.templates.get(id.index())
    }

    /// Returns the authored `$in` token span retained for one slot insert template.
    pub(crate) fn slot_insert_directive_span(&self, id: TemplateIrId) -> Option<SourceSpan> {
        self.slot_insert_directive_spans.get(&id).copied()
    }

    pub(super) fn template_mut(
        &mut self,
        id: TemplateIrId,
    ) -> Result<&mut TemplateIr, InfrastructureFailure> {
        self.templates.get_mut(id.index()).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("TIR store has no template {id}."),
            )
        })
    }

    pub(crate) fn get_node(&self, id: TemplateIrNodeId) -> Option<&TemplateIrNode> {
        self.nodes.get(id.index())
    }

    /// Borrow the children of a required sequence. Unlike slot routing, a leaf
    /// here cannot stand in for a sequence of one.
    pub(in crate::compiler_frontend::ast::templates) fn sequence_children(
        &self,
        node_id: TemplateIrNodeId,
    ) -> Result<&[TemplateIrNodeId], InfrastructureFailure> {
        let node = self.get_node(node_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("TIR sequence-children lookup: node {node_id} was missing from the store."),
            )
        })?;
        match &node.kind {
            TemplateIrNodeKind::Sequence { children } => Ok(children),
            _ => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("TIR sequence-children lookup: node {node_id} was not a Sequence root."),
            )),
        }
    }

    pub(crate) fn replace_child_template_reference(
        &mut self,
        node_id: TemplateIrNodeId,
        template_id: TemplateIrId,
    ) -> Result<(), InfrastructureFailure> {
        let node = self.node_mut(node_id)?;
        let TemplateIrNodeKind::ChildTemplate { reference, .. } = &mut node.kind else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR store cannot replace a non-child-template reference.",
            ));
        };
        reference.root = template_id;
        Ok(())
    }

    pub(super) fn child_template_kind(
        &mut self,
        child: &TemplateTirReference,
    ) -> TemplateIrNodeKind {
        TemplateIrNodeKind::ChildTemplate {
            reference: TemplateTirChildReference::new(child.root, child.phase, child.context),
            occurrence_id: self.next_child_template_occurrence_id(),
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn install_expression(
        &mut self,
        node: TemplateIrNodeId,
        origin: TemplateSegmentOrigin,
        expression: ExprId,
    ) -> Result<(), InfrastructureFailure> {
        let site_id = self.next_expression_site_id();
        let row = self.node_mut(node)?;
        row.kind = TemplateIrNodeKind::DynamicExpression {
            expression,
            origin,
            site_id,
        };
        Ok(())
    }

    pub(in crate::compiler_frontend::ast::templates) fn install_child(
        &mut self,
        node: TemplateIrNodeId,
        child: &TemplateTirReference,
        carrier: bool,
    ) -> Result<(), InfrastructureFailure> {
        let kind = match self.get_template(child.root).map(|root| &root.kind) {
            _ if carrier => {
                // Intake proved one whole inline insert under transparent brackets.
                let contributions = super::stored_insert_contribution_templates(self, child.root)?;
                let Some([insert]) = contributions.as_deref() else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "A transparent insert lost its sole contribution during completion.",
                    ));
                };
                self.node_mut(node)?.span = insert.span;
                if let Some(name) = insert.authored_name {
                    self.insert_contribution_names.insert(node, name);
                }
                TemplateIrNodeKind::InsertContribution {
                    template: insert.template,
                }
            }
            Some(TemplateType::SlotInsert(_)) => TemplateIrNodeKind::InsertContribution {
                template: child.root,
            },
            Some(TemplateType::Supplied(_)) => {
                self.set_template_kind(child.root, TemplateType::StringFunction)?;
                self.child_template_kind(child)
            }
            _ => self.child_template_kind(child),
        };
        self.node_mut(node)?.kind = kind;
        Ok(())
    }

    pub(in crate::compiler_frontend::ast::templates) fn install_slot_default(
        &mut self,
        node: TemplateIrNodeId,
        value: ConstValueId,
    ) -> Result<(), InfrastructureFailure> {
        let TemplateIrNodeKind::Slot { placeholder } = &mut self.node_mut(node)?.kind else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Retained fallback did not belong to a slot.",
            ));
        };
        placeholder.default = Some(value);
        Ok(())
    }

    pub(super) fn node_mut(
        &mut self,
        id: TemplateIrNodeId,
    ) -> Result<&mut TemplateIrNode, InfrastructureFailure> {
        self.nodes.get_mut(id.index()).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("TIR store has no node {id}."),
            )
        })
    }

    pub(crate) fn set_ordered_role(
        &mut self,
        node_id: TemplateIrNodeId,
        role: OrderedContributionRole,
    ) -> Result<(), InfrastructureFailure> {
        self.node_mut(node_id)?.ordered_role = Some(role);
        Ok(())
    }

    pub(crate) fn get_wrapper_set(&self, id: TemplateWrapperSetId) -> Option<&TemplateWrapperSet> {
        self.wrapper_sets.get(id.index())
    }

    /// Looks up the unique module-local slot placeholder for an occurrence ID.
    ///
    /// Public const-template projection uses this lookup to resolve the
    /// donor-local slot metadata before the TIR store is dropped.
    pub(crate) fn slot_placeholder(
        &self,
        occurrence: SlotOccurrenceId,
    ) -> Option<&TirSlotPlaceholder> {
        self.nodes.iter().find_map(|node| match &node.kind {
            TemplateIrNodeKind::Slot { placeholder } if placeholder.occurrence_id == occurrence => {
                Some(placeholder)
            }
            _ => None,
        })
    }
}

impl Default for TemplateIrStore {
    fn default() -> Self {
        Self::new()
    }
}

/// Non-structural facts that a derived publication may preserve or replace.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DerivedTemplateMetadata {
    pub(crate) head_node_count: DerivedCount,
    pub(crate) wrapper_count: DerivedCount,
}

impl DerivedTemplateMetadata {
    pub(crate) fn preserve_source() -> Self {
        Self {
            head_node_count: DerivedCount::PreserveSource,
            wrapper_count: DerivedCount::PreserveSource,
        }
    }
}

/// Whether a non-structural count should stay with the source or be replaced.
#[derive(Clone, Copy, Debug)]
pub(crate) enum DerivedCount {
    PreserveSource,
    Replace(u32),
}

fn apply_derived_metadata(
    summary: &mut TemplateIrSummary,
    source: &TemplateIr,
    metadata: DerivedTemplateMetadata,
) {
    summary.head_node_count = match metadata.head_node_count {
        DerivedCount::PreserveSource => source.summary.head_node_count,
        DerivedCount::Replace(count) => count,
    };
    summary.wrapper_count = match metadata.wrapper_count {
        DerivedCount::PreserveSource => source.summary.wrapper_count,
        DerivedCount::Replace(count) => count,
    };
}
