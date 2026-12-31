//! Central TIR storage.
//!
//! `TemplateIrStore` owns every TIR template, node, overlay and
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
use crate::compiler_frontend::ast::ast_nodes::{Declaration, DeclarationValue, LoopBindings};
use crate::compiler_frontend::ast::const_values::ConstValueId;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::ExpressionOperationView;
use crate::compiler_frontend::ast::expressions::expression_store::{AstExpressionBuilder, ExprId};
use crate::compiler_frontend::ast::statements::match_patterns::MatchPattern;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, SlotParameter, StoredTemplateKind, Style, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader, constant_leaf,
};
use crate::compiler_frontend::ast::templates::tir::FORWARD_SLOT_STEP;
use crate::compiler_frontend::ast::templates::tir::ids::{
    ExpressionSiteId, NumericTemplateIntakeSiteId, SlotOccurrenceId, TemplateIrId,
    TemplateIrNodeId, TemplateSlotPlanId,
};
use crate::compiler_frontend::ast::templates::tir::node::{
    TemplateIr, TemplateIrNode, TemplateIrNodeKind, TemplateLoopHeaderExpressionSites,
    TirSlotLoopSource, TirSlotPlaceholder,
};
use crate::compiler_frontend::ast::templates::tir::numeric_intake::{
    NumericTemplateIntakeIndex, NumericTemplateIntakeRecord, RetainedCollectionHeaderRecord,
    RetainedRangeHeaderRecord, RetainedSelectorRecord,
};
use crate::compiler_frontend::ast::templates::tir::overlays::{
    TirExpressionOverlay, TirSlotResolutionOverlay,
};
use crate::compiler_frontend::ast::templates::tir::refs::{
    TemplateTirChildReference, TemplateTirReference,
};
use crate::compiler_frontend::ast::templates::tir::summary::{
    TemplateIrSummary, summarize_existing_root, summarize_runtime_slot_representation,
};
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, TemplateTirPhase, TemplateViewContext,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::semantic_identity::ConstSiteOrigin;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;
use std::rc::Rc;
use std::sync::Arc;

pub(crate) use control_flow::ControlFlowBodyKind;
#[cfg(test)]
pub(crate) use store_support::MalformedTirStore;

use slot_plans::SlotPlanSlot;

// -------------------------
//  Side-table types
// -------------------------

/// The application owns the prefix. Inherited wrapper arguments follow it
/// for replay but do not acquire the application's scheduling obligations.
#[derive(Clone, Debug)]
struct SlotFoldSources {
    nodes: Rc<[TemplateIrNodeId]>,
    retained_count: usize,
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

/// Compact reference for Copy receiving contracts. Only the semantic origin crosses modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct DefaultAuthor(std::num::NonZeroU32);

#[derive(Debug, Default)]
struct DefaultAuthors {
    by_origin: FxHashMap<Arc<ConstSiteOrigin>, DefaultAuthor>,
    origins: Vec<Arc<ConstSiteOrigin>>,
}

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
    default_authors: DefaultAuthors,
    next_expression_site: u32,
    next_numeric_template_intake: u32,
    next_wrapper: u32,
    /// Value types declared by each wrapper's slots so far, in authored order.
    declared_slot_types: FxHashMap<(u32, SlotKey), TypeId>,

    templates: Vec<TemplateIr>,
    /// Only roots whose rendered nodes no longer describe their authored layout.
    slot_declarations: FxHashMap<TemplateIrId, Rc<[super::TirSlotDeclaration]>>,
    /// Rebuilt colon inserts borrow their ordered checks and donor sites from
    /// the committed pattern. Selection cannot reconstruct those from nodes.
    insert_contracts: FxHashMap<TemplateIrId, ConstValueId>,
    completed_slot_schemas: FxHashMap<
        (TemplateIrId, super::overlays::TemplateViewContext),
        Rc<super::slot_layout::TirSlotSchema>,
    >,
    nodes: Vec<TemplateIrNode>,
    slot_plans: Vec<SlotPlanSlot>,
    expression_overlays: Vec<TirExpressionOverlay>,
    slot_resolution_overlays: Vec<TirSlotResolutionOverlay>,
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
    /// Donors of the imported template sites rebuilt roots carry. Scope contexts on this store
    /// share the handle so a diagnostic can label a site while the store is borrowed.
    site_owners: Rc<super::slot_layout::TemplateSiteOwners>,
    /// Only structural values need an entry, keyed by their exact prepared view.
    stored_template_kinds: FxHashMap<TemplateTirReference, StoredTemplateKind>,
    /// Facts tied to the authored use. A binding read or function result has
    /// its own expression identity and does not inherit an inline boundary.
    inline_template_occurrences: FxHashMap<ExprId, InlineTemplateOccurrence>,
    /// Authored name of an `in` contribution that came from a named constant.
    ///
    /// WHAT: maps one `InsertContribution` node to the source-visible name the author wrote.
    /// WHY: a contribution references the reusable `in` helper template, so the authored
    ///      name is not recoverable from the node or its helper. Diagnostics that reject an
    ///      escaped insert name the authored constant instead of the helper definition.
    insert_contribution_names: FxHashMap<TemplateIrNodeId, StringId>,
    /// Authored `in` token spans for slot insert helper templates.
    ///
    /// WHAT: maps each insert helper to its `in` keyword site.
    /// WHY: only slot insert helpers need the site, so a sparse side table keeps the
    ///      optional span out of every `TemplateIr` row.
    slot_insert_directive_spans: FxHashMap<TemplateIrId, SourceSpan>,
    /// Routed payloads a composed wrapper application dropped because only `if from`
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
            default_authors: DefaultAuthors::default(),
            next_expression_site: 0,
            next_numeric_template_intake: 0,
            next_wrapper: 0,
            declared_slot_types: FxHashMap::default(),
            templates: Vec::new(),
            slot_declarations: FxHashMap::default(),
            insert_contracts: FxHashMap::default(),
            completed_slot_schemas: FxHashMap::default(),
            nodes: Vec::new(),
            slot_plans: Vec::new(),
            expression_overlays: Vec::new(),
            slot_resolution_overlays: Vec::new(),
            numeric_template_intakes: Vec::new(),
            numeric_intake_index: NumericTemplateIntakeIndex::default(),
            retained_range_headers: Vec::new(),
            retained_selector_patterns: Vec::new(),
            retained_collection_headers: Vec::new(),
            rebuilt_const_template_roots: FxHashMap::default(),
            site_owners: Rc::default(),
            stored_template_kinds: FxHashMap::default(),
            inline_template_occurrences: FxHashMap::default(),
            insert_contribution_names: FxHashMap::default(),
            slot_insert_directive_spans: FxHashMap::default(),
            presence_only_payloads: FxHashMap::default(),
            presence_only_payload_nodes: Vec::new(),
            ordered_slot_fold_sources: FxHashMap::default(),
            loop_heads: FxHashMap::default(),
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
            default_authors: DefaultAuthors::default(),
            next_expression_site: 0,
            next_numeric_template_intake: 0,
            next_wrapper: 0,
            declared_slot_types: FxHashMap::default(),
            templates: Vec::with_capacity(template_capacity),
            slot_declarations: FxHashMap::default(),
            insert_contracts: FxHashMap::default(),
            completed_slot_schemas: FxHashMap::default(),
            nodes: Vec::with_capacity(node_capacity),
            slot_plans: Vec::with_capacity(side_capacity),
            expression_overlays: Vec::with_capacity(side_capacity),
            slot_resolution_overlays: Vec::with_capacity(side_capacity),
            numeric_template_intakes: Vec::new(),
            numeric_intake_index: NumericTemplateIntakeIndex::default(),
            retained_range_headers: Vec::new(),
            retained_selector_patterns: Vec::new(),
            retained_collection_headers: Vec::new(),
            rebuilt_const_template_roots: FxHashMap::default(),
            site_owners: Rc::default(),
            stored_template_kinds: FxHashMap::default(),
            inline_template_occurrences: FxHashMap::default(),
            insert_contribution_names: FxHashMap::default(),
            slot_insert_directive_spans: FxHashMap::default(),
            presence_only_payloads: FxHashMap::default(),
            presence_only_payload_nodes: Vec::new(),
            ordered_slot_fold_sources: FxHashMap::default(),
            loop_heads: FxHashMap::default(),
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
    pub(crate) fn site_owners(&self) -> &Rc<super::slot_layout::TemplateSiteOwners> {
        &self.site_owners
    }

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

    pub(in crate::compiler_frontend::ast::templates) fn next_wrapper_id(&mut self) -> u32 {
        let id = self.next_wrapper;
        self.next_wrapper = self
            .next_wrapper
            .checked_add(1)
            .expect("template wrapper counter overflow; this is a compiler bug");
        id
    }

    pub(in crate::compiler_frontend::ast::templates) fn declare_slot_type(
        &mut self,
        wrapper: u32,
        key: SlotKey,
        type_id: TypeId,
    ) {
        self.declared_slot_types
            .entry((wrapper, key))
            .or_insert(type_id);
    }

    pub(in crate::compiler_frontend::ast::templates) fn declared_slot_type(
        &self,
        wrapper: u32,
        key: SlotKey,
    ) -> Option<TypeId> {
        self.declared_slot_types.get(&(wrapper, key)).copied()
    }

    pub(crate) fn intern_default_author(&mut self, origin: Arc<ConstSiteOrigin>) -> DefaultAuthor {
        let authors = &mut self.default_authors;
        *authors.by_origin.entry(origin).or_insert_with_key(|key| {
            authors.origins.push(Arc::clone(key));
            DefaultAuthor(
                u32::try_from(authors.origins.len())
                    .ok()
                    .and_then(std::num::NonZeroU32::new)
                    .expect("one author per TIR slot"),
            )
        })
    }

    pub(crate) fn default_origin(&self, author: DefaultAuthor) -> Arc<ConstSiteOrigin> {
        Arc::clone(&self.default_authors.origins[author.0.get() as usize - 1])
    }

    pub(crate) fn next_slot_occurrence_id(&mut self) -> SlotOccurrenceId {
        let id = SlotOccurrenceId::new(self.next_slot_occurrence as usize);
        self.next_slot_occurrence = self
            .next_slot_occurrence
            .checked_add(1)
            .expect("slot occurrence counter overflow; this is a compiler bug");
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
            TemplateLoopHeader::SlotCollection { .. } => {
                TemplateLoopHeaderExpressionSites::SlotCollection
            }
        }
    }

    pub(crate) fn template_count(&self) -> usize {
        self.templates.len()
    }

    pub(crate) fn node_count(&self) -> usize {
        self.nodes.len()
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

    pub(super) fn insert_contract(&self, root: TemplateIrId) -> Option<ConstValueId> {
        self.insert_contracts.get(&root).copied()
    }

    pub(crate) fn remember_insert_contract(&mut self, root: TemplateIrId, value: ConstValueId) {
        self.insert_contracts.insert(root, value);
    }

    pub(super) fn slot_declarations(
        &self,
        id: TemplateIrId,
    ) -> Option<&[super::TirSlotDeclaration]> {
        self.slot_declarations.get(&id).map(AsRef::as_ref)
    }

    /// Declare an open root even if none of its authored occurrences rendered.
    pub(crate) fn set_slot_declarations(
        &mut self,
        id: TemplateIrId,
        declarations: impl Into<Rc<[super::TirSlotDeclaration]>>,
    ) {
        let declarations = declarations.into();
        debug_assert!(!declarations.is_empty());
        self.templates[id.index()]
            .summary
            .has_nested_slots_or_guards = true;
        self.slot_declarations.insert(id, declarations);
    }

    /// Versions an existing store-owned template around a new structural root.
    ///
    /// Recomputes structural summary facts from `new_root`. Style, kind,
    /// source span, head counts and committed runtime-plan identity stay with the source.
    pub(crate) fn push_structurally_derived_template(
        &mut self,
        source: TemplateIrId,
        new_root: TemplateIrNodeId,
    ) -> Result<TemplateIrId, InfrastructureFailure> {
        let id = self.push_applied_template(source, new_root)?;
        if let Some(declarations) = self.slot_declarations.get(&source) {
            self.set_slot_declarations(id, Rc::clone(declarations));
        }
        if let Some(value) = self.insert_contract(source) {
            self.remember_insert_contract(id, value);
        }
        Ok(id)
    }

    /// Unlike formatting or retyping, application consumes the source contract.
    /// Its caller installs only the declarations forwarded by the routed reads.
    pub(super) fn push_applied_template(
        &mut self,
        source: TemplateIrId,
        new_root: TemplateIrNodeId,
    ) -> Result<TemplateIrId, InfrastructureFailure> {
        self.validate_derived_publication(source, new_root)?;
        let summary = summarize_existing_root(self, new_root)?;
        let derived = self.derived_template(source, new_root, summary)?;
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
        let mut derived = self.derived_template(source, new_root, summary)?;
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
    ) -> Result<TemplateIr, InfrastructureFailure> {
        let source_template = self.get_template(source).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("TIR store cannot derive from unknown source template {source}."),
            )
        })?;
        summary.head_node_count = source_template.summary.head_node_count;

        Ok(TemplateIr {
            root: new_root,
            style: source_template.style.clone(),
            kind: source_template.kind.clone(),
            insert_route_source: source_template.insert_route_source,
            fixed_insert_lane: source_template.fixed_insert_lane,
            summary,
            span: source_template.span,
            declaration_site: source_template.declaration_site,
            runtime_slot_plan: source_template.runtime_slot_plan,
            output: source_template.output,
            is_receiver_application: source_template.is_receiver_application,
            capacity_bound: source_template.capacity_bound,
        })
    }

    /// Publishes one derived version and carries its source's template-level side facts.
    ///
    /// WHAT: pushes the version, then gives it the source's presence-only payload range and its
    ///       authored `in` keyword span.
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

    /// Retains the authored `in` token span for one parsed slot insert template.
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

    pub(crate) fn push_node(&mut self, node: TemplateIrNode) -> TemplateIrNodeId {
        let id = TemplateIrNodeId::new(self.nodes.len());
        self.nodes.push(node);
        id
    }

    /// Pushes an `in` contribution node and records its authored name.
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
        let TemplateIrNodeKind::ChildTemplate { reference } = &self.get_node(receiver)?.kind else {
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

    pub(crate) fn get_template(&self, id: TemplateIrId) -> Option<&TemplateIr> {
        self.templates.get(id.index())
    }

    /// Returns the authored `in` token span retained for one slot insert template.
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
        let TemplateIrNodeKind::ChildTemplate { reference } = &mut node.kind else {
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
        lane: Option<ConstructionOutput>,
    ) -> Result<(), InfrastructureFailure> {
        let TemplateIrNodeKind::Slot { placeholder } = &mut self.node_mut(node)?.kind else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Retained fallback did not belong to a slot.",
            ));
        };
        placeholder.default = Some(value);
        placeholder.collecting_fallback = lane;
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

    /// The one occurrence inside a value lane's source construction.
    fn lane_slot_node(&self, source: TemplateIrNodeId) -> Option<TemplateIrNodeId> {
        let TemplateIrNodeKind::ChildTemplate { reference } = &self.get_node(source)?.kind else {
            return None;
        };
        let root = self.get_template(reference.root)?.root;
        match &self.get_node(root)?.kind {
            TemplateIrNodeKind::Sequence { children } => children.first().copied(),
            _ => None,
        }
    }

    /// Whether a lane loop's value type is only what its lone predicate implied.
    pub(in crate::compiler_frontend::ast::templates) fn implies_predicate_type(
        &self,
        source: &TirSlotLoopSource,
    ) -> bool {
        source.value_lane
            && self
                .lane_slot_node(source.source)
                .and_then(|node| self.get_node(node))
                .is_some_and(|node| {
                    matches!(
                        &node.kind,
                        TemplateIrNodeKind::Slot { placeholder }
                            if placeholder.parameter.is_some_and(|parameter| parameter.implied_type)
                    )
                })
    }

    /// Rebuilds one lone predicate's loop for the explicit contract its wrapper declared.
    pub(in crate::compiler_frontend::ast::templates) fn narrow_predicate(
        &mut self,
        loop_id: TemplateIrNodeId,
        parameter: SlotParameter,
        expressions: &mut AstExpressionBuilder,
        const_values: &mut ConstValueStore,
    ) -> Result<(), TemplateError> {
        let broken = || {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "A lone predicate lost the shape of its lane loop.",
            )
        };
        let ConstructionOutput::Ordered {
            collection_type, ..
        } = parameter.lane
        else {
            return Err(broken().into());
        };
        let TemplateIrNodeKind::Loop {
            header: TemplateLoopHeader::SlotCollection { bindings },
            body,
            slot_source: Some(source),
            ..
        } = &self.get_node(loop_id).ok_or_else(broken)?.kind
        else {
            return Err(broken().into());
        };
        let item = bindings.item.as_ref().ok_or_else(broken)?.id;
        let (body, source_id) = (*body, source.source);
        let slot_id = self.lane_slot_node(source_id).ok_or_else(broken)?;
        let conditional_id = match &self.get_node(body).ok_or_else(broken)?.kind {
            TemplateIrNodeKind::Sequence { children } => {
                children.first().copied().ok_or_else(broken)?
            }
            _ => return Err(broken().into()),
        };
        let conditional = self.get_node(conditional_id).ok_or_else(broken)?;
        let TemplateIrNodeKind::Conditional { selector, .. } = &conditional.kind else {
            return Err(broken().into());
        };
        let span = conditional.span;
        let (read, test) = selector
            .binding_test(selector.condition_expression(), expressions, const_values)?
            .ok_or_else(broken)?;
        // A predicate's constants are the completed literals its parser built.
        let test = test.try_map(
            |capture| Ok::<_, TemplateError>(*capture),
            |&operand| {
                let view = expressions.view(operand)?;
                let ExpressionOperationView::Constant(value) = view.operation() else {
                    return Err(broken().into());
                };
                Ok(constant_leaf(view, value, const_values)?)
            },
            |_| Err(broken().into()),
        )?;
        // The predicate tests its parameter directly, never one of its fields.
        let mut subject = expressions.reference_with_type_id(
            item,
            parameter.type_id,
            span,
            ValueMode::ImmutableReference,
        )?;
        if let Some(coerced) = read.coerced {
            subject = expressions.coerced(subject, coerced)?;
        }
        let selector = TemplateBranchSelector::for_binding_test(
            test,
            subject,
            read.coerced.unwrap_or(parameter.type_id),
            span,
            expressions,
            const_values,
        )?;

        let TemplateIrNodeKind::ChildTemplate { reference } =
            &self.get_node(source_id).ok_or_else(broken)?.kind
        else {
            return Err(broken().into());
        };
        let template_id = reference.root;
        self.template_mut(template_id)?.output = parameter.lane;
        let TemplateIrNodeKind::Slot { placeholder } = &mut self.node_mut(slot_id)?.kind else {
            return Err(broken().into());
        };
        placeholder.parameter = Some(parameter);
        // The dropped `none` belonged to the implied option.
        placeholder.default = None;
        let TemplateIrNodeKind::Conditional {
            selector: installed,
            ..
        } = &mut self.node_mut(conditional_id)?.kind
        else {
            return Err(broken().into());
        };
        **installed = selector;
        let TemplateIrNodeKind::Loop {
            header: TemplateLoopHeader::SlotCollection { bindings },
            slot_source: Some(source),
            ..
        } = &mut self.node_mut(loop_id)?.kind
        else {
            return Err(broken().into());
        };
        source.collection_type = collection_type;
        source.element_type = parameter.type_id;
        bindings.item.as_mut().ok_or_else(broken)?.type_id = parameter.type_id;
        Ok(())
    }

    /// Pushes a loop which reads one value slot's lane or a `from` collection.
    pub(in crate::compiler_frontend::ast::templates) fn push_slot_loop(
        &mut self,
        bindings: Box<LoopBindings>,
        source: TirSlotLoopSource,
        body: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> TemplateIrNodeId {
        let header = TemplateLoopHeader::SlotCollection { bindings };
        let header_sites = self.allocate_loop_header_expression_sites(&header);
        self.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Loop {
                header,
                header_sites,
                body,
                aggregate_wrapper: None,
                slot_source: Some(Box::new(source)),
            },
            span,
        ))
    }

    /// The hidden item of a value lane loop, which only its selection reads.
    pub(in crate::compiler_frontend::ast::templates) fn value_lane_item(
        id: PathId,
        type_id: TypeId,
        span: Option<SourceSpan>,
    ) -> Declaration {
        Declaration {
            id,
            type_id,
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: span,
            config_contract: None,
        }
    }

    /// Pushes the loop over one value slot's lane, which runs `conditional` over its item.
    pub(in crate::compiler_frontend::ast::templates) fn push_value_lane_loop(
        &mut self,
        item: Declaration,
        source: TirSlotLoopSource,
        conditional: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> TemplateIrNodeId {
        let body = self.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: vec![conditional],
            },
            span,
        ));
        let bindings = Box::new(LoopBindings {
            item: Some(item),
            index: None,
        });
        self.push_slot_loop(bindings, source, body, span)
    }

    /// Pushes the child template which reads one key's supply as a collection.
    pub(in crate::compiler_frontend::ast::templates) fn push_slot_lane_source(
        &mut self,
        key: SlotKey,
        parameter: Option<SlotParameter>,
        default: Option<ConstValueId>,
        output: ConstructionOutput,
        slot_span: Option<SourceSpan>,
        span: Option<SourceSpan>,
    ) -> Result<TemplateIrNodeId, InfrastructureFailure> {
        let occurrence_id = self.next_slot_occurrence_id();
        let mut placeholder = TirSlotPlaceholder::new(key, occurrence_id, default);
        placeholder.parameter = parameter;
        self.push_lane_placeholder(placeholder, output, slot_span, span)
    }

    fn push_lane_placeholder(
        &mut self,
        placeholder: TirSlotPlaceholder,
        output: ConstructionOutput,
        slot_span: Option<SourceSpan>,
        span: Option<SourceSpan>,
    ) -> Result<TemplateIrNodeId, InfrastructureFailure> {
        let slot_node = self.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Slot { placeholder },
            slot_span,
        ));
        let root = self.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: vec![slot_node],
            },
            span,
        ));
        let summary = summarize_existing_root(self, root)?;
        let mut template =
            TemplateIr::new(root, Style::default(), TemplateType::String, summary, span);
        template.output = output;
        let template_id = self.push_template(template);
        Ok(self.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::ChildTemplate {
                reference: TemplateTirChildReference::new(
                    template_id,
                    TemplateTirPhase::Parsed,
                    TemplateViewContext::default(),
                ),
            },
            span,
        )))
    }

    /// Builds what `[if value is |payload|:[payload]]` builds for one direct interpolation,
    /// so the present payload contributes once and an absent value contributes nothing.
    ///
    /// The source node stays unchanged, since each receiver of a stored insert decides again.
    pub(crate) fn derive_present_payload(
        &mut self,
        node_id: TemplateIrNodeId,
        payload: TypeId,
        expressions: &mut AstExpressionBuilder,
    ) -> Result<TemplateIrNodeId, TemplateError> {
        let not_direct = || {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Only a direct interpolation can contribute its present payload.",
            )
        };
        let mut read = self.get_node(node_id).ok_or_else(not_direct)?.clone();
        let binding_path = read.present_payload_binding.take().ok_or_else(not_direct)?;
        let span = read.span;
        match &read.kind {
            TemplateIrNodeKind::DynamicExpression {
                expression, origin, ..
            } => {
                let (scrutinee, origin) = (*expression, *origin);
                self.present_selection(
                    read,
                    origin,
                    scrutinee,
                    (binding_path, payload),
                    expressions,
                )
            }
            // A read of an optional slot selects over the key's one-member lane, as a
            // value predicate does.
            TemplateIrNodeKind::Slot { placeholder } => {
                let mut placeholder = placeholder.clone();
                let item_path = placeholder.read_item.take().ok_or_else(not_direct)?;
                let key = placeholder.key;
                let parameter = placeholder.parameter.ok_or_else(not_direct)?;
                let ConstructionOutput::Ordered {
                    collection_type, ..
                } = parameter.lane
                else {
                    return Err(not_direct().into());
                };
                // A new occurrence of the same read retains the original donor contract.
                placeholder.occurrence_id = self.next_slot_occurrence_id();
                let source = self.push_lane_placeholder(placeholder, parameter.lane, span, span)?;
                let item = expressions.reference_with_type_id(
                    item_path,
                    parameter.type_id,
                    span,
                    ValueMode::ImmutableReference,
                )?;
                let conditional = self.present_selection(
                    read,
                    TemplateSegmentOrigin::Body,
                    item.id(),
                    (binding_path, payload),
                    expressions,
                )?;
                Ok(self.push_value_lane_loop(
                    Self::value_lane_item(item_path, parameter.type_id, span),
                    TirSlotLoopSource {
                        key,
                        source,
                        collection_type,
                        element_type: parameter.type_id,
                        value_lane: true,
                        step: FORWARD_SLOT_STEP,
                        step_provenance: SyntheticInterfaceProvenance::empty(),
                    },
                    conditional,
                    span,
                ))
            }
            _ => Err(not_direct().into()),
        }
    }

    /// `[if scrutinee is |binding|:[binding]]`, with `read`'s contribution role.
    fn present_selection(
        &mut self,
        mut read: TemplateIrNode,
        origin: TemplateSegmentOrigin,
        scrutinee: ExprId,
        (binding_path, payload): (PathId, TypeId),
        expressions: &mut AstExpressionBuilder,
    ) -> Result<TemplateIrNodeId, TemplateError> {
        let span = read.span;
        let value = expressions
            .reference_with_type_id(binding_path, payload, span, ValueMode::ImmutableReference)?
            .id();
        read.kind = TemplateIrNodeKind::DynamicExpression {
            expression: value,
            origin,
            site_id: self.next_expression_site_id(),
        };
        let body = self.push_node(read);
        let selector_site_id = self.next_expression_site_id();
        Ok(self.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Conditional {
                selector: Box::new(TemplateBranchSelector::Pattern {
                    scrutinee,
                    pattern: Box::new(MatchPattern::OptionPresentCapture {
                        binding_path,
                        inner_type_id: payload,
                        mutable: false,
                        span,
                        binding_span: span,
                    }),
                }),
                selector_site_id,
                body,
            },
            span,
        )))
    }

    /// Applies the present-payload rule in the body which owns a direct interpolation.
    pub(crate) fn contribute_present_payload(
        &mut self,
        node_id: TemplateIrNodeId,
        payload: TypeId,
        expressions: &mut AstExpressionBuilder,
    ) -> Result<(), TemplateError> {
        let conditional = self.derive_present_payload(node_id, payload, expressions)?;
        let conditional = self.node_mut(conditional)?.clone();
        *self.node_mut(node_id)? = conditional;
        Ok(())
    }
}

impl Default for TemplateIrStore {
    fn default() -> Self {
        Self::new()
    }
}
