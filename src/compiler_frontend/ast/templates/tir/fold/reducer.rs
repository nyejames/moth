//! TIR-native compile-time template folding.
//!
//! WHAT: folds a `TemplateIr` tree directly into an interned string emission
//!
//! WHY: folding works directly on the authoritative TIR representation, keeping
//! the fold stage decoupled from intermediate content surfaces.
//!
//! The reducer owns exact-view entry points, node dispatch and output assembly.
//! Branch/loop semantics and aggregate wrapper insertion live in sibling modules.

use crate::compiler_frontend::ast::const_eval::{
    BindingFold, ConstBudgetCategory, ConstBudgetExhaustion, ConstBudgetUnit, ConstantFoldError,
    ConstantFoldOutcome, ConstantFoldRefusalReason, FoldRequirement, FoldServices, SubstituteWalk,
    constant_fold, project_completed_field,
};
use crate::compiler_frontend::ast::const_values::const_execution::{
    EagerOrderedPublication, TirOrderedValue, publish_eager_ordered, publish_eager_ordered_string,
    reserve_ordered_members, standalone_template_budget,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstTemplateValue, ConstTextCursor, ConstValueMetadata,
    StagedRoots, StagedTemplateValue, StagedValueBudget,
};
use crate::compiler_frontend::ast::const_values::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, CoercionOperation, ExprId, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::styles::escape_html::{
    html_expansion, push_escaped_html_text,
};
use crate::compiler_frontend::ast::templates::template::{SlotKey, TemplateType};
use crate::compiler_frontend::ast::templates::template_control_flow::TemplateBindingValue;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    LocalBindingTest, TestOperand, binding_projection, constant_leaf,
};
use crate::compiler_frontend::ast::templates::template_folding::{
    FoldInterrupt, FoldStep, FoldedOrderedMembers, OrderedTemplateItems, TemplateEmission,
    TemplateFoldResult, TemplateOutputLimits, TemplateWorkBudget, TirFoldContext,
    resolve_fold_bindings_in_expression,
};
use crate::compiler_frontend::ast::templates::tir::construction_output::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::ids::{
    ExpressionSiteId, TemplateIrId, TemplateIrNodeId,
};
use crate::compiler_frontend::ast::templates::tir::node::{TemplateIrNode, TemplateIrNodeKind};
use crate::compiler_frontend::ast::templates::tir::overlays::TirSlotResolutionKind;
use crate::compiler_frontend::ast::templates::tir::preparation::{
    TemplatePreparation, TemplatePreparationOutcome,
};
use crate::compiler_frontend::ast::templates::tir::refs::TemplateTirReference;
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::ast::templates::tir::view::{TemplateTirPhase, TirView};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::{
    InvalidTemplateStructureReason, SlotLoopOperation,
};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::folded_template::{BindingRead, LocalLeaves, SlotValue};
use crate::compiler_frontend::folded_value::resolve_const_value;
use crate::compiler_frontend::instrumentation::{
    AstCounter, add_ast_counter, increment_ast_counter,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::type_coercion::string::{
    fold_expression_to_string, fold_lane_to_string, lane_string_member,
};
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;
use std::num::NonZeroI64;
use std::rc::Rc;

use super::control_flow::{fold_tir_conditional_with_insertion, fold_tir_loop};
use super::estimate::{
    bounded_output_estimate, record_tir_fold_output_estimate_miss, record_tir_fold_output_intern,
    reserve_tir_fold_output_buffer,
};
use super::wrappers::append_template_result_to_buffer;
/// Rejects `in` helper templates at the exact fold boundary where
/// they would otherwise render as ordinary string content.
///
/// WHAT: every effective template source enters one of the fold-owned template
/// entry points before its root is walked, including slot-resolution sources
/// and child-template references.
/// WHY: checking the selected template entry avoids scratch materialization,
/// stale-source reads and repeated whole-descendant prepasses. Raw
/// consumed `InsertContribution` nodes that aren't reachable from the effective
/// fold path remain correctly ignored.
pub(super) fn reject_slot_insert_template(kind: &TemplateType) -> Result<(), TemplateError> {
    if matches!(kind, TemplateType::SlotInsert(_)) {
        return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
            "Invalid template content reached string folding: unresolved slot insertions cannot be rendered directly.",
        )
        .into());
    }

    Ok(())
}

/// Borrowed exact-view input shared by recursive fold walkers.
///
/// WHAT: couples overlay reads with the exact view for the store currently
///       being traversed.
/// WHY: recursive node, control-flow, and wrapper folds must preserve the
///      complete view identity without expanding `TirFoldContext`.
#[derive(Clone, Copy)]
pub(super) struct FoldTraversalInput<'view, 'store> {
    pub(super) view: &'view TirView<'store>,
    pub(super) projection: Projection,
    pub(super) projection_allowed_slot_insert_root: Option<TemplateIrId>,
    /// Set while a stored insert publishes its authored operands. The flag says whether
    /// `[in key, value]` supplies the one operand as a whole argument.
    pub(super) insert_operands: Option<bool>,
    pub(super) slot_replay: Option<&'view SlotFoldReplay<'view>>,
    pub(super) receiver_span: Option<SourceSpan>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Projection {
    None,
    Text,
    Local,
}

pub(super) struct SlotFoldReplay<'a> {
    parent: Option<&'a Self>,
    members: FxHashMap<TemplateIrNodeId, TemplateFoldResult>,
    pub(super) aggregate: Option<(TemplateIrNodeId, &'a TemplateFoldResult)>,
}

impl<'a> SlotFoldReplay<'a> {
    pub(super) fn new(parent: Option<&'a Self>) -> Self {
        Self {
            parent,
            members: FxHashMap::default(),
            aggregate: None,
        }
    }

    fn members(&self, node: TemplateIrNodeId) -> Option<&TemplateFoldResult> {
        if let Some((marker, result)) = self.aggregate
            && marker == node
        {
            return Some(result);
        }
        self.members
            .get(&node)
            .or_else(|| self.parent.and_then(|replay| replay.members(node)))
    }
}

impl<'view, 'store> FoldTraversalInput<'view, 'store> {
    pub(super) fn projects_pattern(&self) -> bool {
        self.projection != Projection::None
    }

    /// Enters another view. Its construction is a value of its own, so a stored insert's
    /// operand request, which covers only the insert's own body, ends here.
    pub(super) fn with_view<'next>(
        &self,
        view: &'next TirView<'store>,
    ) -> FoldTraversalInput<'next, 'store>
    where
        'view: 'next,
    {
        FoldTraversalInput {
            view,
            projection: self.projection,
            projection_allowed_slot_insert_root: self.projection_allowed_slot_insert_root,
            insert_operands: None,
            slot_replay: self.slot_replay,
            receiver_span: None,
        }
    }

    /// Resolves one expression site through the active exact view.
    ///
    /// WHAT: delegates expression lookup to the shared module-local view.
    /// WHY: structural transitions retain the complete expression authority
    ///       carried by the current view while changing other dimensions.
    pub(super) fn effective_expression_for_site(
        &self,
        expressions: &AstExpressionBuilder,
        site_id: ExpressionSiteId,
    ) -> Result<Option<ExprId>, TemplateError> {
        Ok(self
            .view
            .effective_expression_for_site(expressions, site_id)?
            .map(|view| view.id()))
    }
}
/// Selected pieces for same-store pattern reconstruction or portable text
/// projection. Slots remain composition markers rather than rendered text.
pub(crate) struct FoldedConstTemplatePattern {
    pub(crate) pieces: Vec<FoldedConstTemplatePiece>,
    pub(crate) emission: TemplateEmission,
    pub(crate) provenance: SyntheticInterfaceProvenance,
}

/// One pre-coalesced piece in a const-template projection.
///
/// `Members`, `Group` and `Member` belong only to local
/// reconstruction. They have no portable text encoding.
/// Text coalescing stops at resources and site roots. Public projection keeps
/// slots, supplied guards and `InsertChild` boundaries: the receiving application
/// still decides presence. The guard's span identifies the authored site if
/// projection must refuse it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FoldedConstTemplatePiece {
    /// A selected ordered run, including a selected empty splice. Replay shares
    /// the charged membership until local TIR takes ownership of the run.
    Members(Rc<FoldedOrderedMembers>),
    /// Keep a boundary whose capacity or escaping still applies after replay.
    Group {
        output: ConstructionOutput,
        escape_html: bool,
        span: Option<SourceSpan>,
        body: Vec<FoldedConstTemplatePiece>,
    },
    /// A grouped child remains one member even when it contains open slots.
    Member {
        output: ConstructionOutput,
        inline: bool,
        body: Vec<FoldedConstTemplatePiece>,
        span: Option<SourceSpan>,
    },
    Text(String),
    Provenance(SyntheticInterfaceProvenance),
    Anchor(ConstStringPiece),
    Slot {
        source: TemplateIrNodeId,
        selected_default: bool,
    },
    /// A direct character insert child. It stays one contribution until the
    /// receiving occurrence routes it.
    InsertChild {
        body: Vec<FoldedConstTemplatePiece>,
    },
    /// What an authored branch or loop of a stored insert selected.
    InsertControl {
        body: Vec<FoldedConstTemplatePiece>,
    },
    /// The one completed expression a stored insert supplies.
    InsertValue {
        whole: bool,
        value: SlotValue<LocalLeaves>,
    },
    SuppliedGuard {
        key: SlotKey,
        body: Vec<FoldedConstTemplatePiece>,
        span: Option<SourceSpan>,
    },
    SlotLoop {
        key: SlotKey,
        output: ConstructionOutput,
        source: Vec<FoldedConstTemplatePiece>,
        item_path: Option<PathId>,
        index_path: Option<PathId>,
        value_lane: bool,
        step: NonZeroI64,
        body: Vec<FoldedConstTemplatePiece>,
        span: Option<SourceSpan>,
    },
    BindingTest {
        read: BindingRead<LocalLeaves>,
        test: LocalBindingTest,
        body: Vec<FoldedConstTemplatePiece>,
        span: Option<SourceSpan>,
    },
    /// A loop head whose application still decides whether any iteration emits output.
    LoopHead {
        output: ConstructionOutput,
        aggregate: Vec<FoldedConstTemplatePiece>,
        wrapper: Vec<FoldedConstTemplatePiece>,
        span: Option<SourceSpan>,
    },
    /// The completed aggregate inside the nearest enclosing [`Self::LoopHead`] wrapper.
    LoopAggregate,
    LoopItem {
        role: Option<OrderedContributionRole>,
        read: BindingRead<LocalLeaves>,
    },
    LoopIndex {
        role: Option<OrderedContributionRole>,
        level: u32,
        coerced: Option<TypeId>,
    },
}

/// What a retained projection emits once an application completes it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ProjectedOutput {
    /// Dependencies only.
    Absent,
    /// The application's arguments decide.
    Open,
    /// Output under every application, including an empty value.
    Settled,
}

impl ProjectedOutput {
    pub(super) fn of(pieces: &[FoldedConstTemplatePiece]) -> Self {
        use FoldedConstTemplatePiece as Piece;
        let mut output = Self::Absent;
        for piece in pieces {
            output = output.max(match piece {
                Piece::Provenance(_) => Self::Absent,
                Piece::Slot { .. }
                | Piece::SuppliedGuard { .. }
                | Piece::SlotLoop { .. }
                | Piece::BindingTest { .. }
                | Piece::LoopHead { .. }
                | Piece::LoopItem { .. } => Self::Open,
                Piece::InsertChild { body }
                | Piece::InsertControl { body }
                | Piece::Group { body, .. }
                | Piece::Member {
                    inline: true, body, ..
                } => Self::of(body),
                // A wrapper only renders for a loop which emitted its aggregate.
                Piece::LoopAggregate
                | Piece::Member { inline: false, .. }
                | Piece::Members(_)
                | Piece::Text(_)
                | Piece::Anchor(_)
                | Piece::InsertValue { .. }
                | Piece::LoopIndex { .. } => Self::Settled,
            });
            if output == Self::Settled {
                break;
            }
        }
        output
    }
}

fn charge_projection_pieces(
    limits: Option<&TemplateOutputLimits>,
    count: usize,
) -> Result<(), TemplateError> {
    if let Some(limits) = limits
        && limits.meter.charge_pieces(count) > limits.max_structural_pieces
    {
        return Err(template_output_limit_error(
            limits.span,
            ConstBudgetUnit::Pieces,
            limits.piece_limit,
            None,
        ));
    }
    Ok(())
}

/// The body already paid for its pieces. The new enclosing boundary pays once.
pub(super) fn project_group(
    limits: Option<&TemplateOutputLimits>,
    output: ConstructionOutput,
    span: Option<SourceSpan>,
    body: Vec<FoldedConstTemplatePiece>,
) -> Result<Vec<FoldedConstTemplatePiece>, TemplateError> {
    charge_projection_pieces(limits, 1)?;
    Ok(vec![FoldedConstTemplatePiece::Group {
        output,
        escape_html: false,
        span,
        body,
    }])
}

/// Charge one executed template loop iteration to the shared const-execution meter.
pub(super) fn charge_template_iteration(
    fold_context: &TirFoldContext<'_>,
) -> Result<(), TemplateError> {
    let Some(work) = &fold_context.template_work else {
        return Ok(());
    };
    work.meter
        .borrow_mut()
        .charge_step(&work.attempt.steps, work.span)
        .map_err(TemplateError::Budget)
}

fn template_budget_error(
    span: Option<SourceSpan>,
    category: ConstBudgetCategory,
    unit: ConstBudgetUnit,
    limit: u64,
    setting: Option<&'static str>,
) -> TemplateError {
    TemplateError::Budget(ConstBudgetExhaustion {
        category,
        unit,
        limit,
        setting,
        span,
        span_owner: None,
        call_chain: Vec::new(),
    })
}

fn template_output_limit_error(
    span: Option<SourceSpan>,
    unit: ConstBudgetUnit,
    limit: usize,
    setting: Option<&'static str>,
) -> TemplateError {
    template_budget_error(
        span,
        ConstBudgetCategory::Memory,
        unit,
        limit as u64,
        setting,
    )
}

/// Mutable output state shared by recursive TIR fold walkers.
///
/// WHAT: keeps rendered text, structural emission pieces, output presence and semantic provenance
/// together while a fold descends through nodes, branches and wrapper subtrees.
/// WHY: these values describe one fold result and must travel through the same recursive call
/// chains without expanding each helper's parameter list. The text buffer remains the fast path
/// until the first structural anchor requires a [`ConstStringValue::Pieces`] result.
pub(super) struct FoldOutputState {
    pub(super) output_buffer: String,
    pub(super) emitted_output: bool,
    pub(super) provenance: SyntheticInterfaceProvenance,
    pub(super) projection_pieces: Option<Vec<FoldedConstTemplatePiece>>,
    /// Set when a nested fold refused to produce text; every later node then stops folding.
    pub(super) refusal: Option<ConstantFoldRefusalReason>,
    structural_pieces: Option<Vec<ConstStringPiece>>,
    /// Ceilings supplied by a bounded consumer; ordinary folds leave them open.
    limits: Option<TemplateOutputLimits>,
    work: Option<TemplateWorkBudget>,
    ordered: Option<OrderedFoldState>,
}

struct OrderedFoldState {
    items: OrderedTemplateItems,
    collection_type: TypeId,
    element_type: TypeId,
}

impl FoldOutputState {
    /// Starts one fold level under the fold's output ceilings.
    ///
    /// WHAT: reserves `estimated_bytes` (already capped at the consumer's remaining allowance),
    ///       takes the ceilings from `fold_context` and enables the projection buffer when this
    ///       traversal projects pieces.
    /// WHY: every level of a bounded fold is subject to the same consumer ceilings, so
    ///      construction and ceiling assignment cannot be separate steps a new level can forget.
    pub(super) fn bounded(
        estimated_bytes: usize,
        fold_context: &TirFoldContext<'_>,
        fold_input: &FoldTraversalInput<'_, '_>,
    ) -> Self {
        Self::bounded_with_provenance(
            estimated_bytes,
            SyntheticInterfaceProvenance::empty(),
            fold_context,
            fold_input,
        )
    }

    /// [`Self::bounded`] for a level that begins with an inherited provenance.
    pub(super) fn bounded_with_provenance(
        estimated_bytes: usize,
        provenance: SyntheticInterfaceProvenance,
        fold_context: &TirFoldContext<'_>,
        fold_input: &FoldTraversalInput<'_, '_>,
    ) -> Self {
        let mut state = Self::from_parts(
            reserve_tir_fold_output_buffer(estimated_bytes),
            provenance,
            fold_context.template_output_limits.clone(),
            fold_input.projects_pattern(),
        );
        state.work = fold_context.template_work.clone();
        state
    }

    /// The single field-by-field constructor behind [`Self::bounded`].
    fn from_parts(
        output_buffer: String,
        provenance: SyntheticInterfaceProvenance,
        limits: Option<TemplateOutputLimits>,
        projection: bool,
    ) -> Self {
        Self {
            output_buffer,
            emitted_output: false,
            provenance,
            projection_pieces: projection.then(Vec::new),
            refusal: None,
            structural_pieces: None,
            limits,
            work: None,
            ordered: None,
        }
    }

    pub(super) fn for_output(
        output: ConstructionOutput,
        estimated_bytes: usize,
        context: &mut TirFoldContext<'_>,
        input: &FoldTraversalInput<'_, '_>,
    ) -> Self {
        let mut state = Self::bounded(
            if output.is_ordered() {
                0
            } else {
                estimated_bytes
            },
            context,
            input,
        );
        if input.insert_operands.is_none()
            && let ConstructionOutput::Ordered {
                collection_type,
                element_type,
            } = output
        {
            state.enable_ordered_lane(
                collection_type,
                element_type,
                context.ordered_site().is_some(),
            );
        }
        state
    }

    /// Returns the construction output shape this fold state accumulates.
    pub(super) fn construction_output(&self) -> ConstructionOutput {
        match &self.ordered {
            Some(ordered) => ConstructionOutput::Ordered {
                collection_type: ordered.collection_type,
                element_type: ordered.element_type,
            },
            None => ConstructionOutput::Text,
        }
    }

    fn replay_ordered_items(&mut self, items: &OrderedTemplateItems) -> Result<(), TemplateError> {
        match items {
            OrderedTemplateItems::Folded(items) => self.append_ordered_items(&items.values)?,
            OrderedTemplateItems::Live(items) => self
                .live_ordered_members(items.len())?
                .extend_from_slice(items),
        }
        Ok(())
    }

    fn enable_ordered_lane(&mut self, collection_type: TypeId, element_type: TypeId, live: bool) {
        self.ordered = Some(OrderedFoldState {
            items: if live {
                OrderedTemplateItems::Live(Vec::new())
            } else {
                OrderedTemplateItems::Folded(FoldedOrderedMembers {
                    work: self.work.clone(),
                    ..FoldedOrderedMembers::default()
                })
            },
            collection_type,
            element_type,
        });
    }

    pub(super) fn is_ordered(&self) -> bool {
        self.ordered.is_some()
    }

    pub(super) fn append_ordered_items(
        &mut self,
        items: &[ConstValueId],
    ) -> Result<(), TemplateError> {
        self.reserve_ordered_items(items.len())?
            .values
            .extend_from_slice(items);
        Ok(())
    }

    fn reserve_ordered_items(
        &mut self,
        count: usize,
    ) -> Result<&mut FoldedOrderedMembers, TemplateError> {
        let bytes = count.saturating_mul(std::mem::size_of::<ConstValueId>());
        self.charge_ordered_members(count, bytes)?;
        self.emitted_output = true;
        // During local projection the runs *are* the output. A slot, guard
        // or positioned provenance ends a run, as does sharing it for replay.
        if let Some(pieces) = &mut self.projection_pieces
            && !matches!(pieces.last(), Some(FoldedConstTemplatePiece::Members(run)) if Rc::strong_count(run) == 1)
        {
            pieces.push(FoldedConstTemplatePiece::Members(Rc::new(
                FoldedOrderedMembers {
                    work: self.work.clone(),
                    ..Default::default()
                },
            )));
        }
        let destination = self.folded_ordered_members()?;
        reserve_ordered_members(destination, count)?;
        Ok(destination)
    }

    fn folded_ordered_members(&mut self) -> Result<&mut FoldedOrderedMembers, TemplateError> {
        if let Some(pieces) = &mut self.projection_pieces {
            let Some(FoldedConstTemplatePiece::Members(run)) = pieces.last_mut() else {
                return Err(ordered_lane_mismatch());
            };
            return Rc::get_mut(run).ok_or_else(ordered_lane_mismatch);
        }
        match self.ordered.as_mut().map(|state| &mut state.items) {
            Some(OrderedTemplateItems::Folded(destination)) => Ok(destination),
            _ => Err(ordered_lane_mismatch()),
        }
    }

    fn charge_ordered_members(&mut self, count: usize, bytes: usize) -> Result<(), TemplateError> {
        self.charge_text(bytes)?;
        charge_projection_pieces(self.limits.as_ref(), count)?;
        if let Some(work) = &self.work {
            work.meter
                .borrow_mut()
                .charge_steps(&work.attempt.steps, work.span, count)
                .map_err(TemplateError::Budget)?;
        }
        Ok(())
    }

    fn live_ordered_members(
        &mut self,
        count: usize,
    ) -> Result<&mut Vec<TirOrderedValue>, TemplateError> {
        self.charge_ordered_members(
            count,
            count.saturating_mul(std::mem::size_of::<TirOrderedValue>()),
        )?;
        let Some(OrderedTemplateItems::Live(destination)) =
            self.ordered.as_mut().map(|state| &mut state.items)
        else {
            return Err(ordered_lane_mismatch());
        };
        self.emitted_output = true;
        Ok(destination)
    }

    fn append_ordered_value(&mut self, value: TirOrderedValue) -> Result<(), TemplateError> {
        self.live_ordered_members(1)?.push(value);
        Ok(())
    }

    pub(super) fn append_ordered_batch(
        &mut self,
        items: OrderedTemplateItems,
    ) -> Result<(), TemplateError> {
        match items {
            OrderedTemplateItems::Folded(items) => self.append_ordered_items(&items.values),
            OrderedTemplateItems::Live(mut items) => {
                self.live_ordered_members(items.len())?.append(&mut items);
                Ok(())
            }
        }
    }

    fn uses_live_members(&self) -> bool {
        self.ordered
            .as_ref()
            .is_some_and(|state| matches!(state.items, OrderedTemplateItems::Live(_)))
    }

    pub(super) fn append_ordered_string(
        &mut self,
        value: ConstStringValue,
        fold_context: &mut TirFoldContext<'_>,
    ) -> Result<(), TemplateError> {
        let Some(ordered) = self.ordered.as_ref() else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR fold: string emission reached an ordered fold without ordered state.",
            )
            .into());
        };
        let element_type = ordered.element_type;
        if element_type != builtin_type_ids::STRING {
            return Err(ordered_lane_mismatch());
        }
        // The executor owns live row accounting. The eager lane reserves its
        // member edge before publishing so a refusal leaves no orphan row.
        if self.uses_live_members() {
            let destination = self.live_ordered_members(1)?;
            let (executor, inputs) = fold_context
                .ordered_site()
                .ok_or_else(ordered_lane_mismatch)?;
            destination.push(executor.seal_ordered_string(value, inputs)?);
        } else {
            let destination = self.reserve_ordered_items(1)?;
            let work = destination
                .work
                .as_ref()
                .ok_or_else(ordered_lane_mismatch)?;
            let id = publish_eager_ordered_string(
                fold_context.const_values,
                fold_context.string_table,
                value,
                work,
            )?;
            destination.values.push(id);
        }
        Ok(())
    }

    /// Charge bytes this fold level materialises against the consumer's byte ceiling.
    ///
    /// The rule is once per retained copy, owned by the state that first materialises it:
    ///
    /// - Text this state appends pays for its output run and, when projection is enabled, for the
    ///   projection's own copy ([`Self::append_text`], [`Self::append_structural_piece`]).
    /// - An already-folded child emission or child projection this state concatenates pays nothing.
    ///   The producing state charged it, so one fixed output keeps one charge no matter how many
    ///   template levels enclose it ([`Self::append_emission_value`], [`Self::append_pieces`],
    ///   `append_const_value_projection_pieces`).
    /// - A slot marker this state originates pays one piece, exactly like the structural anchors
    ///   its emission owns; a received slot marker does not ([`Self::append_slot`]).
    ///
    /// The charge lands in the meter shared by every level of one bounded fold, so loop
    /// iterations and nested folds draw from the same consumer allowance instead of each starting
    /// a fresh count.
    ///
    /// WHY: `ExecutionBudget` charges one completed value's own allocation
    /// (`budget::charge_new_value_text`), never once per enclosing template root, so re-charging
    /// at each enclosing fold state would make identical output reach the const memory limit
    /// sooner the deeper its templates nest. Projection copies stay charged because they are
    /// separate owned allocations until the value crosses the public projection boundary.
    fn charge_text(&mut self, bytes: usize) -> Result<(), TemplateError> {
        let Some(limits) = &self.limits else {
            return Ok(());
        };
        let retained_bytes = limits.meter.charge_bytes(bytes);
        if retained_bytes > limits.max_bytes {
            return Err(template_output_limit_error(
                limits.span,
                ConstBudgetUnit::Mib,
                limits.byte_limit,
                Some("const_memory_limit_mb"),
            ));
        }
        Ok(())
    }

    /// Charge one piece this fold level retains, following [`Self::charge_text`]'s rule.
    fn charge_piece(&mut self) -> Result<(), TemplateError> {
        charge_projection_pieces(self.limits.as_ref(), 1)
    }

    /// Append text to the pre-coalesced projection and the current output run.
    ///
    /// WHAT: extends the trailing text run when possible and keeps text in the output buffer until
    /// a structural anchor forces piece materialization. Both destinations own their bytes, so each
    /// pays under [`Self::charge_text`].
    /// WHY: text may coalesce only within one run. `Resource`, `SiteRoot` and `Slot` callers add a
    /// boundary to the projection before later text reaches this method.
    pub(super) fn append_text(&mut self, text: &str) -> Result<(), TemplateError> {
        // Charge both copies before either is written, so no buffer is written when the charge
        // is refused. The attempted charge stays on the counters, matching the budget owner's
        // contract.
        self.charge_text(text.len())?;
        if self.projection_pieces.is_some() {
            self.charge_text(text.len())?;
        }
        self.output_buffer.push_str(text);

        let Some(pieces) = &mut self.projection_pieces else {
            return Ok(());
        };

        if let Some(FoldedConstTemplatePiece::Text(previous)) = pieces.last_mut() {
            previous.push_str(text);
        } else {
            pieces.push(FoldedConstTemplatePiece::Text(text.to_owned()));
        }
        Ok(())
    }

    /// Append one module-local structural string piece to fold output and projection output.
    ///
    /// WHAT: flushes the current text run before retaining a resource or site-root anchor, then
    /// records the same boundary in the optional const-template projection.
    /// WHY: the fold result must preserve authored order and cannot render an unresolved anchor as
    /// text. The module-local `ResourceId` remains valid only until public projection or handoff.
    pub(super) fn append_structural_piece(
        &mut self,
        piece: &ConstStringPiece,
        string_table: &mut StringTable,
    ) -> Result<(), TemplateError> {
        self.charge_piece()?;
        self.start_structural_output(string_table);
        self.flush_structural_text(string_table);

        if let Some(structural_pieces) = &mut self.structural_pieces {
            structural_pieces.push(piece.clone());
        }

        if self.projection_pieces.is_some() {
            let projected = match piece {
                ConstStringPiece::Text(text) => {
                    FoldedConstTemplatePiece::Text(string_table.resolve(*text).to_owned())
                }
                anchor => FoldedConstTemplatePiece::Anchor(anchor.clone()),
            };
            if let FoldedConstTemplatePiece::Text(text) = &projected {
                self.charge_text(text.len())?;
            }
            if let Some(projection_pieces) = &mut self.projection_pieces {
                projection_pieces.push(projected);
            }
        }
        Ok(())
    }

    /// Append an already folded value without duplicating its projection markers.
    ///
    /// WHAT: contributes only the emission value to the output state. Callers append a child
    /// result's separate projection list when projection mode is active.
    /// WHY: child projections include slots that cannot be represented by [`ConstStringValue`], so
    /// combining both representations here would duplicate text or reorder slot boundaries. The
    /// producing fold state already charged these bytes and pieces under [`Self::charge_text`], so
    /// concatenating them here is not charged again.
    pub(super) fn append_emission_value(
        &mut self,
        value: &ConstStringValue,
        string_table: &mut StringTable,
    ) {
        match value {
            ConstStringValue::Text(text) => {
                self.output_buffer.push_str(string_table.resolve(*text));
            }
            ConstStringValue::Pieces(pieces) => {
                for piece in pieces {
                    match piece {
                        ConstStringPiece::Text(text) => {
                            self.output_buffer.push_str(string_table.resolve(*text));
                        }
                        ConstStringPiece::Resource(..)
                        | ConstStringPiece::SiteRoot(_)
                        | ConstStringPiece::GeneratedLink(..) => {
                            self.start_structural_output(string_table);
                            self.flush_structural_text(string_table);
                            if let Some(structural_pieces) = &mut self.structural_pieces {
                                structural_pieces.push(piece.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    /// The body already paid for its text and anchors. Transfer that charge and
    /// account for the extra bytes before writing the longer encoded text.
    fn append_escaped_text(&mut self, text: &str) -> Result<(), TemplateError> {
        if self.limits.is_some() {
            self.charge_text(html_expansion(text).0)?;
        }
        push_escaped_html_text(&mut self.output_buffer, text);
        Ok(())
    }

    /// Keep the unencoded pattern for the next application, independently of the
    /// selected companion value. In particular, never encode a shared supply.
    fn append_escaped_body(
        &mut self,
        body: Self,
        span: Option<SourceSpan>,
        strings: &mut StringTable,
    ) -> Result<(), TemplateError> {
        self.merge_provenance(&body.provenance)?;
        if body.refusal.is_some() {
            self.refusal = body.refusal;
            return Ok(());
        }
        if let Some(pieces) = body.projection_pieces {
            self.charge_piece()?;
            self.projection_pieces
                .as_mut()
                .ok_or_else(Self::missing_projection)?
                .push(FoldedConstTemplatePiece::Group {
                    output: ConstructionOutput::Text,
                    escape_html: true,
                    span,
                    body: pieces,
                });
        }
        self.emitted_output |= body.emitted_output;
        for mut piece in body.structural_pieces.into_iter().flatten() {
            match &mut piece {
                ConstStringPiece::Text(text) => self.append_escaped_text(strings.resolve(*text))?,
                ConstStringPiece::Resource(_, depth)
                | ConstStringPiece::SiteRoot(depth)
                | ConstStringPiece::GeneratedLink(_, depth) => {
                    *depth += 1;
                    self.start_structural_output(strings);
                    self.flush_structural_text(strings);
                    if let Some(pieces) = &mut self.structural_pieces {
                        pieces.push(piece);
                    }
                }
            }
        }
        self.append_escaped_text(&body.output_buffer)
    }

    /// Merge an already selected dependency set without adding a projection position.
    ///
    /// A child has paid for its own backing. Its parent must check the new union while the
    /// parent's old set and the child's set are still live.
    pub(super) fn merge_provenance(
        &mut self,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<(), TemplateError> {
        if provenance.is_subset_of(&self.provenance) {
            return Ok(());
        }
        if self.limits.is_some() {
            self.charge_text(self.provenance.union_allocation_bytes(provenance))?;
        }
        self.provenance.merge(provenance);
        Ok(())
    }

    /// Retains the dependencies of a selected read at its current projection position.
    ///
    /// The aggregate supports declaration eligibility. The positioned copy remains inside
    /// any unresolved guard when template reconstruction later selects its body.
    pub(super) fn record_selected_provenance(
        &mut self,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<(), TemplateError> {
        if provenance.is_empty() {
            return Ok(());
        }
        if self.projection_pieces.is_some() {
            self.charge_piece()?;
            if self.limits.is_some() {
                self.charge_text(provenance.cloned_allocation_bytes())?;
            }
        }
        self.merge_provenance(provenance)?;
        if let Some(pieces) = &mut self.projection_pieces {
            pieces.push(FoldedConstTemplatePiece::Provenance(provenance.clone()));
        }
        Ok(())
    }

    /// Move an already charged projection. Only the join can merge two text runs.
    pub(super) fn append_owned_pieces(
        &mut self,
        child: Option<Vec<FoldedConstTemplatePiece>>,
    ) -> Result<(), TemplateError> {
        let Some(pieces) = &mut self.projection_pieces else {
            return Ok(());
        };
        let child = child.ok_or_else(Self::missing_projection)?;
        if pieces.is_empty() {
            *pieces = child;
        } else {
            let mut incoming = child.into_iter();
            if let Some(FoldedConstTemplatePiece::Text(previous)) = pieces.last_mut()
                && let [FoldedConstTemplatePiece::Text(first), ..] = incoming.as_slice()
            {
                previous.push_str(first);
                incoming.next();
            }
            pieces.extend(incoming);
        }
        Ok(())
    }

    fn missing_projection() -> InfrastructureFailure {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR const-template projection lost structured pieces while appending folded output.",
        )
    }

    /// A borrowed projection remains available to subsequent insertions.
    pub(super) fn append_pieces(
        &mut self,
        pieces_to_append: Option<&[FoldedConstTemplatePiece]>,
    ) -> Result<(), TemplateError> {
        if self.projection_pieces.is_none() {
            return Ok(());
        }
        let pieces_to_append = pieces_to_append.ok_or_else(Self::missing_projection)?;

        for piece in pieces_to_append {
            if let FoldedConstTemplatePiece::Text(text) = piece {
                self.append_projection_text(text);
            } else if let Some(pieces) = &mut self.projection_pieces {
                pieces.push(piece.clone());
            }
        }
        Ok(())
    }

    /// Replay borrows a capture that remains live for later occurrences.
    /// Unlike a child transfer, each expansion owns another structural copy.
    fn replay_pieces(&mut self, pieces: &[FoldedConstTemplatePiece]) -> Result<(), TemplateError> {
        self.charge_replay(pieces)?;
        self.append_pieces(Some(pieces))
    }

    /// Renders a captured lane in a text position, as a typed slot read there does.
    fn replay_rendered_lane(
        &mut self,
        items: &OrderedTemplateItems,
        result: &TemplateFoldResult,
        fold_context: &mut TirFoldContext<'_>,
    ) -> FoldStep<()> {
        let text = match items {
            OrderedTemplateItems::Folded(items) => rendered_lane(
                &items.values,
                fold_context.const_values,
                fold_context.string_table,
            )?,
            OrderedTemplateItems::Live(items) => {
                let members: Vec<_> = items.iter().map(|item| item.shape()).collect();
                rendered_lane(
                    &members,
                    fold_context.const_values,
                    fold_context.string_table,
                )?
            }
        };
        self.append_emission_value(&text, fold_context.string_table);
        self.emitted_output |= result.emission.emitted_output();
        for piece in result.projection_pieces.iter().flatten() {
            if let FoldedConstTemplatePiece::Members(run) = piece {
                let text = rendered_lane(
                    &run.values,
                    fold_context.const_values,
                    fold_context.string_table,
                )?;
                append_const_value_projection_pieces(&text, self, fold_context.string_table);
            } else {
                self.replay_pieces(std::slice::from_ref(piece))?;
            }
        }
        Ok(())
    }

    fn charge_replay(&mut self, pieces: &[FoldedConstTemplatePiece]) -> Result<(), TemplateError> {
        use FoldedConstTemplatePiece as Piece;
        charge_projection_pieces(self.limits.as_ref(), pieces.len())?;
        for piece in pieces {
            match piece {
                Piece::Member { body, .. }
                | Piece::InsertChild { body, .. }
                | Piece::InsertControl { body }
                | Piece::Group { body, .. }
                | Piece::SuppliedGuard { body, .. }
                | Piece::BindingTest { body, .. } => self.charge_replay(body)?,
                Piece::SlotLoop {
                    source: first,
                    body: second,
                    ..
                }
                | Piece::LoopHead {
                    aggregate: first,
                    wrapper: second,
                    ..
                } => {
                    self.charge_replay(first)?;
                    self.charge_replay(second)?;
                }
                Piece::LoopItem { .. } | Piece::LoopIndex { .. } => {}
                Piece::Text(text) => self.charge_text(text.len())?,
                Piece::Provenance(facts) => self.charge_text(facts.cloned_allocation_bytes())?,
                Piece::Members(run) => self.charge_ordered_members(
                    run.values.len(),
                    std::mem::size_of_val(run.values.as_slice()),
                )?,
                _ => {}
            }
        }
        Ok(())
    }

    /// Consumed arguments run even without a visible replay occurrence.
    /// Keep only unconditional reads here; guarded reads stay inside the guard.
    pub(super) fn record_capture_reads(
        &mut self,
        pieces: &[FoldedConstTemplatePiece],
    ) -> Result<(), TemplateError> {
        for piece in pieces {
            match piece {
                FoldedConstTemplatePiece::Provenance(facts) => {
                    self.record_selected_provenance(facts)?
                }
                FoldedConstTemplatePiece::Member { body, .. }
                | FoldedConstTemplatePiece::InsertChild { body, .. }
                | FoldedConstTemplatePiece::InsertControl { body }
                | FoldedConstTemplatePiece::Group { body, .. }
                | FoldedConstTemplatePiece::LoopHead {
                    aggregate: body, ..
                } => self.record_capture_reads(body)?,
                FoldedConstTemplatePiece::SlotLoop { source, body, .. } => {
                    self.record_capture_reads(source)?;
                    self.record_capture_reads(body)?
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn append_projection_text(&mut self, text: &str) {
        let Some(pieces) = &mut self.projection_pieces else {
            return;
        };

        if let Some(FoldedConstTemplatePiece::Text(previous)) = pieces.last_mut() {
            previous.push_str(text);
        } else {
            pieces.push(FoldedConstTemplatePiece::Text(text.to_owned()));
        }
    }

    /// Append one slot marker this fold level originates.
    ///
    /// The marker is a retained projection entry, so it pays the piece charge exactly as
    /// [`Self::append_structural_piece`] does for its own anchors. A slot received from a child
    /// projection is appended by [`Self::append_pieces`], which does not charge again.
    pub(super) fn append_slot(
        &mut self,
        source: TemplateIrNodeId,
        selected_default: bool,
    ) -> Result<(), TemplateError> {
        self.charge_piece()?;
        if let Some(pieces) = &mut self.projection_pieces {
            pieces.push(FoldedConstTemplatePiece::Slot {
                source,
                selected_default,
            });
        }
        Ok(())
    }

    /// Append one unresolved `if from` guard this fold level originates.
    ///
    /// WHAT: retains the guard key and its already-folded body pieces without contributing
    ///       output.
    /// WHY: the application that imports or later applies this wrapper decides presence, so
    ///      the projection must keep the body's composition structure. The body was folded
    ///      and charged by its own fold level, so only this guard piece pays here.
    pub(super) fn append_supplied_guard(
        &mut self,
        key: SlotKey,
        body: Vec<FoldedConstTemplatePiece>,
        span: Option<SourceSpan>,
    ) -> Result<(), TemplateError> {
        self.charge_piece()?;
        if let Some(pieces) = &mut self.projection_pieces {
            pieces.push(FoldedConstTemplatePiece::SuppliedGuard { key, body, span });
        }
        Ok(())
    }

    /// Append one lexical loop-item or loop-index read marker.
    pub(super) fn append_loop_read(
        &mut self,
        read: FoldedConstTemplatePiece,
    ) -> Result<(), TemplateError> {
        self.charge_piece()?;
        if let Some(pieces) = &mut self.projection_pieces {
            pieces.push(read);
        }
        self.emitted_output = true;
        Ok(())
    }

    /// Append what one authored control of a stored insert selected, as its own boundary.
    fn append_insert_control(
        &mut self,
        body: TemplateFoldResult,
        string_table: &mut StringTable,
    ) -> Result<(), TemplateError> {
        self.merge_provenance(&body.provenance)?;
        if let Some(reason) = body.refusal {
            self.refusal = Some(reason);
            return Ok(());
        }
        if let TemplateEmission::Output(value) = &body.emission {
            self.append_emission_value(value, string_table);
        }
        self.charge_piece()?;
        if let Some(pieces) = &mut self.projection_pieces {
            pieces.push(FoldedConstTemplatePiece::InsertControl {
                body: body
                    .projection_pieces
                    .ok_or_else(Self::missing_projection)?,
            });
        }
        self.emitted_output = true;
        Ok(())
    }

    /// Append one typed operand a stored insert supplies.
    fn append_insert_value(
        &mut self,
        whole: bool,
        value: SlotValue<LocalLeaves>,
    ) -> Result<(), TemplateError> {
        self.charge_piece()?;
        if let Some(pieces) = &mut self.projection_pieces {
            pieces.push(FoldedConstTemplatePiece::InsertValue { whole, value });
        }
        self.emitted_output = true;
        Ok(())
    }

    /// Append one selection on a lexical binding with its already-folded body projection.
    pub(super) fn append_binding_test(
        &mut self,
        read: BindingRead<LocalLeaves>,
        test: LocalBindingTest,
        body: Vec<FoldedConstTemplatePiece>,
        span: Option<SourceSpan>,
    ) -> Result<(), TemplateError> {
        self.charge_piece()?;
        if let Some(pieces) = &mut self.projection_pieces {
            pieces.push(FoldedConstTemplatePiece::BindingTest {
                read,
                test,
                body,
                span,
            });
        }
        self.emitted_output = true;
        Ok(())
    }

    /// Append one loop head with its already-folded aggregate and wrapper projections.
    ///
    /// The wrapper's own fold level charged and rendered it with the aggregate's current
    /// emission, so only this piece pays here.
    pub(super) fn append_loop_head(
        &mut self,
        output: ConstructionOutput,
        aggregate: Vec<FoldedConstTemplatePiece>,
        wrapper: TemplateFoldResult,
        span: Option<SourceSpan>,
        string_table: &mut StringTable,
    ) -> Result<(), TemplateError> {
        self.merge_provenance(&wrapper.provenance)?;
        if let Some(reason) = wrapper.refusal {
            self.refusal = Some(reason);
            return Ok(());
        }
        self.charge_piece()?;
        if let Some(pieces) = &mut self.projection_pieces {
            pieces.push(FoldedConstTemplatePiece::LoopHead {
                output,
                aggregate,
                wrapper: wrapper
                    .projection_pieces
                    .ok_or_else(Self::missing_projection)?,
                span,
            });
        }
        if let TemplateEmission::Output(value) = &wrapper.emission {
            self.append_emission_value(value, string_table);
        }
        self.emitted_output |= wrapper.emission.emitted_output();
        Ok(())
    }

    /// Append one structural slot-loop piece with its already-folded body projection.
    #[allow(
        clippy::too_many_arguments,
        reason = "the key, output, source, optional bindings, body and span are distinct loop facts"
    )]
    pub(super) fn append_slot_loop(
        &mut self,
        key: SlotKey,
        output: ConstructionOutput,
        source: Vec<FoldedConstTemplatePiece>,
        item_path: Option<PathId>,
        index_path: Option<PathId>,
        value_lane: bool,
        step: NonZeroI64,
        body: Vec<FoldedConstTemplatePiece>,
        span: Option<SourceSpan>,
    ) -> Result<(), TemplateError> {
        self.charge_piece()?;
        if let Some(pieces) = &mut self.projection_pieces {
            pieces.push(FoldedConstTemplatePiece::SlotLoop {
                key,
                output,
                source,
                item_path,
                index_path,
                value_lane,
                step,
                body,
                span,
            });
        }
        self.emitted_output = true;
        Ok(())
    }

    fn start_structural_output(&mut self, string_table: &mut StringTable) {
        if self.structural_pieces.is_none() {
            let mut pieces = Vec::new();
            if !self.output_buffer.is_empty() {
                pieces.push(ConstStringPiece::Text(
                    string_table.intern(&self.output_buffer),
                ));
                self.output_buffer.clear();
            }
            self.structural_pieces = Some(pieces);
        }
    }

    fn flush_structural_text(&mut self, string_table: &mut StringTable) {
        let Some(structural_pieces) = &mut self.structural_pieces else {
            return;
        };
        if !self.output_buffer.is_empty() {
            structural_pieces.push(ConstStringPiece::Text(
                string_table.intern(&self.output_buffer),
            ));
            self.output_buffer.clear();
        }
    }

    pub(super) fn into_const_string_value(
        mut self,
        string_table: &mut StringTable,
    ) -> ConstStringValue {
        if self.structural_pieces.is_none() {
            return ConstStringValue::Text(string_table.intern(&self.output_buffer));
        }

        self.flush_structural_text(string_table);
        let structural_pieces = self
            .structural_pieces
            .take()
            .expect("structural pieces initialized before flushing");
        ConstStringValue::Pieces(structural_pieces)
    }
}

/// Optional virtual output inserted while one shared reducer walks a TIR tree.
///
/// Normal folding has no insertion. Aggregate-wrapper folding borrows the completed loop
/// output at each marker.
#[derive(Clone, Copy)]
pub(super) enum FoldInsertion<'a> {
    None,
    Aggregate {
        output: &'a ConstStringValue,
        projection: Option<&'a [FoldedConstTemplatePiece]>,
    },
}

// -------------------------
//  Public entry point
// -------------------------

/// Folds one prepared, exact TIR view into its owned emission and provenance.
///
/// WHAT: consumes the completed preparation proof and enters the reducer without
///      reclassifying or re-walking the template for authority.
/// WHY: preparation is the sole semantic classifier. The identity check must
///      happen before reduction so a stale proof can never authorize output.
pub(super) fn with_standalone_ordered_budget<T>(
    fold_context: &mut TirFoldContext<'_>,
    span: Option<SourceSpan>,
    needed: bool,
    run: impl FnOnce(&mut TirFoldContext<'_>) -> T,
) -> T {
    if !needed || fold_context.template_output_limits.is_some() {
        return run(fold_context);
    }
    let (limits, work) = standalone_template_budget(fold_context.const_values, span);
    fold_context.template_output_limits = Some(limits);
    let previous_work = fold_context.template_work.replace(work);
    let result = run(fold_context);
    fold_context.template_output_limits = None;
    fold_context.template_work = previous_work;
    result
}

fn root_needs_standalone_ordered_budget(store: &TemplateIrStore, root: TemplateIrId) -> bool {
    let Some(template) = store.get_template(root) else {
        return false;
    };
    template.output.constructs_collection() || !store.ordered_slot_fold_sources(root).is_empty()
}

pub(crate) fn fold_prepared_template(
    prepared: &TemplatePreparation,
    view: TirView<'_>,
    fold_context: &mut TirFoldContext<'_>,
) -> Result<TemplateFoldResult, TemplateError> {
    let root_id = view.root_ref();
    let needed = root_needs_standalone_ordered_budget(view.store(), root_id);
    let span = view.store().get_template(root_id).and_then(|t| t.span);
    if needed && fold_context.template_output_limits.is_none() {
        let result = with_standalone_ordered_budget(fold_context, span, true, |fold_context| {
            finish_eager_fold(fold_prepared_emission(prepared, view, fold_context))
        });
        return match result {
            Err(TemplateError::Budget(exhaustion)) => Ok(TemplateFoldResult::with_projection(
                TemplateEmission::NoOutput,
                SyntheticInterfaceProvenance::empty(),
                None,
            )
            .with_refusal(Some(
                ConstantFoldRefusalReason::EvaluationOutputBoundExceeded(
                    exhaustion.into_diagnostic(),
                ),
            ))),
            result => result,
        };
    }
    finish_eager_fold(fold_prepared_emission(prepared, view, fold_context))
}

pub(crate) enum TemplateFoldOutcome {
    Completed(TemplateFoldResult),
    Transferred,
}

pub(crate) fn fold_prepared_live_template(
    prepared: &TemplatePreparation,
    view: TirView<'_>,
    fold_context: &mut TirFoldContext<'_>,
) -> Result<TemplateFoldOutcome, TemplateError> {
    match fold_prepared_emission(prepared, view, fold_context) {
        Ok(value) => Ok(TemplateFoldOutcome::Completed(value)),
        Err(FoldInterrupt::Transferred) => Ok(TemplateFoldOutcome::Transferred),
        Err(FoldInterrupt::Error(error)) => Err(error),
    }
}

fn finish_eager_fold(
    result: FoldStep<TemplateFoldResult>,
) -> Result<TemplateFoldResult, TemplateError> {
    match result {
        Ok(value) => Ok(value),
        Err(FoldInterrupt::Error(error)) => Err(error),
        Err(FoldInterrupt::Transferred) => crate::compiler_bug!(
            CompilerStage::ConstantEvaluation,
            "Only the live template executor can transfer to a const handler"
        ),
    }
}

fn fold_prepared_emission(
    prepared: &TemplatePreparation,
    view: TirView<'_>,
    fold_context: &mut TirFoldContext<'_>,
) -> FoldStep<TemplateFoldResult> {
    if prepared.identity != view.identity()
        || !matches!(prepared.outcome, TemplatePreparationOutcome::Foldable)
    {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR fold preparation root/phase/context identity does not match the supplied view.",
        )
        .into());
    }

    if !view.phase().is_at_least(TemplateTirPhase::Composed) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "fold_prepared_template: root {} at phase {} has not reached Composed",
                view.root_ref(),
                view.phase()
            ),
        )
        .into());
    }

    fold_exact_view(
        &FoldTraversalInput {
            view: &view,
            projection: Projection::None,
            projection_allowed_slot_insert_root: None,
            insert_operands: None,
            slot_replay: None,
            receiver_span: None,
        },
        fold_context,
    )
}

/// Folds a prepared const-template value while preserving unresolved slot positions.
///
/// This is a projection mode of the canonical reducer, not a second template interpreter. All
/// expression, control-flow, formatting, child-view and wrapper behavior stays in the ordinary
/// fold path while unresolved slots are retained as structured pieces.
pub(crate) fn fold_prepared_const_template_pattern(
    prepared: TemplatePreparation,
    view: TirView<'_>,
    fold_context: &mut TirFoldContext<'_>,
) -> Result<FoldedConstTemplatePattern, TemplateError> {
    if prepared.identity != view.identity() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR const-template projection preparation identity does not match the supplied view.",
        )
        .into());
    }

    match prepared.outcome {
        TemplatePreparationOutcome::Foldable | TemplatePreparationOutcome::SlotInsertHelper => {}
        TemplatePreparationOutcome::Runtime(_) => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR const-template projection received a runtime preparation.",
            )
            .into());
        }
    }

    if !view.phase().is_at_least(TemplateTirPhase::Composed) {
        return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
            "fold_prepared_const_template_pattern: root {} at phase {} has not reached Composed",
            view.root_ref(),
            view.phase()
        ))
        .into());
    }

    // Select once for the declaration. Descendant views can have different
    // output types and slot overlays, but contribute to this same pattern.
    let output = view.root_template()?.output;
    let local = view
        .store()
        .completed_slot_schema(view.root_ref(), view.context())
        .map_or_else(
            || output.constructs_collection(),
            |schema| schema.needs_local_pattern(output),
        );
    let mut result = finish_eager_fold(fold_exact_view(
        &FoldTraversalInput {
            view: &view,
            projection: if local {
                Projection::Local
            } else {
                Projection::Text
            },
            projection_allowed_slot_insert_root: Some(view.root_ref()),
            insert_operands: None,
            slot_replay: None,
            receiver_span: None,
        },
        fold_context,
    ))?;
    if let Some(diagnostic) = result.take_required_diagnostic() {
        return Err(diagnostic.into());
    }
    let pieces = result.projection_pieces.ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR const-template projection completed without structured output pieces.",
        )
    })?;

    Ok(FoldedConstTemplatePattern {
        pieces,
        emission: result.emission,
        provenance: result.provenance,
    })
}

/// Folds one exact Composed-or-later view through the shared reducer.
///
/// WHAT: validates the view's structural and overlay authority, then reduces
///       the exact view directly.
/// WHY: the root and repeated structural child/source folds share one reducer
///      owner without preparing or classifying recursively. Parsed structural
///      children intentionally bypass this helper because their reduction
///      semantics are different.
fn fold_exact_view(
    fold_input: &FoldTraversalInput<'_, '_>,
    fold_context: &mut TirFoldContext<'_>,
) -> FoldStep<TemplateFoldResult> {
    let view = fold_input.view;
    // Attribute one prepared view fold per store-backed view, across
    // finalization, doc-fragment, and HIR-handoff callers.
    increment_ast_counter(AstCounter::TirViewFoldsAttempted);

    let has_expression_overlay = view.context().expression_overlay.is_some();
    let has_slot_overlay = view.context().slot_resolution.is_some();

    // Attribute the overlay shape so callers can rank which overlay combinations
    // drive the view-native fold path.
    match (has_expression_overlay, has_slot_overlay) {
        (false, false) => increment_ast_counter(AstCounter::TirViewFoldOverlayEmpty),
        (true, false) => increment_ast_counter(AstCounter::TirViewFoldOverlayExpressionOnly),
        (false, true) => increment_ast_counter(AstCounter::TirViewFoldOverlaySlotOnly),
        (true, true) => increment_ast_counter(AstCounter::TirViewFoldOverlayExpressionAndSlot),
    }

    fold_tir_template_with_view(fold_context, fold_input, None)
}

/// Folds a TIR template through one required exact `TirView`.
///
/// WHAT: the fold walker reads structural nodes from `store` but consults `view`
///       for effective expressions (dynamic-expression sites, branch selectors,
///       loop headers) and slot resolutions.
/// WHY: view-native overlay reads let folding apply expression and slot
///      overrides without mutating or cloning the store.
pub(super) fn fold_tir_template_with_view(
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
    render_insertion: Option<FoldInsertion<'_>>,
) -> FoldStep<TemplateFoldResult> {
    let store = fold_input.view.store();
    let template_id = fold_input.view.root_ref();
    // A child view can construct collections inside a text parent, which opened no budget.
    let needed = root_needs_standalone_ordered_budget(store, template_id);
    let span = store
        .get_template(template_id)
        .and_then(|template| template.span);
    with_standalone_ordered_budget(fold_context, span, needed, |fold_context| {
        fold_budgeted_view(fold_context, fold_input, render_insertion)
    })
}

fn fold_budgeted_view(
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
    render_insertion: Option<FoldInsertion<'_>>,
) -> FoldStep<TemplateFoldResult> {
    let view = fold_input.view;
    let store = view.store();
    let template_id = view.root_ref();
    add_ast_counter(AstCounter::TirFoldTemplatesFolded, 1);

    let template = store
        .get_template(template_id)
        .ok_or_else(|| missing_template_diagnostic(template_id))?;
    if fold_input.projection_allowed_slot_insert_root != Some(template_id) {
        reject_slot_insert_template(&template.kind)?;
    }

    if template.runtime_slot_plan.is_some() {
        return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
            "TIR fold: a runtime slot plan reached the fold reducer without a foldable preparation proof.",
        )
        .into());
    }

    let estimated_bytes = bounded_output_estimate(
        template.summary.estimated_output_bytes,
        fold_context.template_output_limits.as_ref(),
    );
    let ordered_output = template.output;
    // A stored insert publishes its authored operands, unless a formatter must see its text.
    if fold_input.projection_allowed_slot_insert_root == Some(template_id)
        && matches!(template.kind, TemplateType::SlotInsert(_))
        && fold_input.projects_pattern()
        && !template.supplies_formatted_text()
    {
        let whole = template.insert_route_source.whole_operand();
        let operand_input = FoldTraversalInput {
            insert_operands: Some(whole),
            ..*fold_input
        };
        let mut output_state = FoldOutputState::for_output(
            ordered_output,
            estimated_bytes,
            fold_context,
            &operand_input,
        );
        fold_template_root_into_buffer(
            template_id,
            template.root,
            &mut output_state,
            fold_context,
            &operand_input,
            FoldInsertion::None,
        )?;
        return Ok(build_emission_from_buffer(
            output_state,
            estimated_bytes,
            fold_context,
        ));
    }
    let mut output_state =
        FoldOutputState::for_output(ordered_output, estimated_bytes, fold_context, fold_input);
    fold_template_root_into_buffer(
        template_id,
        template.root,
        &mut output_state,
        fold_context,
        fold_input,
        render_insertion.unwrap_or(FoldInsertion::None),
    )?;

    let mut result = build_emission_from_buffer(output_state, estimated_bytes, fold_context);
    if result.refusal.is_some() {
        return Ok(result);
    }

    let capacity_span = fold_input.receiver_span.or(template.span);
    if let ConstructionOutput::FixedText(collection_type) = ordered_output
        && render_insertion.is_none()
        && result.refusal.is_none()
    {
        result.emission = fold_fixed_char_membership(
            result.emission,
            collection_type,
            capacity_span,
            fold_context,
            fold_input,
        )?;
    }

    if result.refusal.is_none() {
        prove_folded_capacity(
            &result.emission,
            ordered_output,
            capacity_span,
            fold_context,
        )?;
    }
    Ok(result)
}

/// Checks one completed construction against the fixed capacity of its output.
pub(super) fn prove_folded_capacity(
    emission: &TemplateEmission,
    output: ConstructionOutput,
    span: Option<SourceSpan>,
    context: &TirFoldContext<'_>,
) -> Result<(), TemplateError> {
    let Some(capacity) = context
        .eager_ordered_types
        .and_then(|types| types.collection_fixed_capacity(output.result_type()))
    else {
        return Ok(());
    };
    match emission {
        TemplateEmission::Collection {
            items: OrderedTemplateItems::Folded(items),
            ..
        } => {
            crate::compiler_frontend::ast::fixed_capacity::CapacityBound::Known(items.values.len())
                .prove(capacity, span)?;
        }
        TemplateEmission::Output(text) => {
            super::super::capacity_proof::prove_rendered_text(
                text,
                context.string_table,
                capacity,
                span,
            )?;
        }
        _ => {}
    }
    Ok(())
}

fn fold_template_root_into_buffer(
    template: TemplateIrId,
    root: TemplateIrNodeId,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
    input: &FoldTraversalInput<'_, '_>,
    insertion: FoldInsertion<'_>,
) -> FoldStep<()> {
    let sources = input.view.store().ordered_slot_fold_sources(template);
    if sources.is_empty() {
        return fold_tir_node_into_buffer(root, output, context, input, insertion);
    }

    // Fold authored sources before entering their receiving occurrences. Each
    // application execution owns a fresh capture, including applications in loops.
    let mut replay = SlotFoldReplay::new(input.slot_replay);
    capture_slot_sources(sources, &mut replay, output, context, input)?;
    if output.refusal.is_some() {
        return Ok(());
    }
    let input = FoldTraversalInput {
        slot_replay: Some(&replay),
        ..*input
    };
    fold_tir_node_into_buffer(root, output, context, &input, insertion)
}

pub(super) fn capture_slot_sources(
    sources: &[TemplateIrNodeId],
    replay: &mut SlotFoldReplay<'_>,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
    input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<()> {
    // A captured source is its receiver's value, not an operand of an enclosing insert.
    let input = &FoldTraversalInput {
        insert_operands: None,
        ..*input
    };
    for &node in sources {
        let source = input.view.effective_node(node)?;
        let Some((identity, receiving)) = source.ordered_slot_capture else {
            return Err(ordered_lane_mismatch().into());
        };
        if replay.members(identity).is_some() {
            continue;
        }
        let mut captured = FoldOutputState::for_output(receiving, 0, context, input);
        let source_input = FoldTraversalInput {
            slot_replay: Some(replay),
            ..*input
        };
        fold_tir_node_into_buffer(
            node,
            &mut captured,
            context,
            &source_input,
            FoldInsertion::None,
        )?;
        if captured.refusal.is_some() {
            output.refusal = captured.refusal;
            break;
        }
        output.merge_provenance(&captured.provenance)?;
        if !captured.provenance.is_empty()
            && let Some(pieces) = &captured.projection_pieces
        {
            output.record_capture_reads(pieces)?;
        }
        replay
            .members
            .insert(identity, build_emission_from_buffer(captured, 0, context));
    }

    Ok(())
}

fn fold_fixed_char_membership(
    emission: TemplateEmission,
    collection_type: TypeId,
    span: Option<SourceSpan>,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<TemplateEmission> {
    let element_type = builtin_type_ids::CHAR;
    let live = fold_context.ordered_site().is_some();
    let mut output = FoldOutputState::bounded(0, fold_context, fold_input);
    output.enable_ordered_lane(collection_type, element_type, live);

    if let TemplateEmission::Output(text) = emission {
        output.emitted_output = true;
        let mut cursor = ConstTextCursor::default();
        while let Some(scalar) = cursor.next(&text, fold_context.string_table).map_err(|_| {
            if let Some(capacity) = fold_context.eager_ordered_types
                .and_then(|types| types.collection_fixed_capacity(collection_type))
            {
                return TemplateError::from(crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::invalid_collection_type(
                    crate::compiler_frontend::compiler_messages::InvalidCollectionTypeReason::UnprovenFixedCapacity { capacity },
                    span,
                ));
            }
            TemplateError::from(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Unresolved text reached a proven fixed character construction.",
            ))
        })? {
            let value = fold_context.const_values.insert_resolved(
                element_type,
                ConstValuePayload::Char(scalar.character),
                span,
            )?;
            if live {
                output.append_ordered_value(TirOrderedValue::folded_scalar(value))?;
            } else {
                output.append_ordered_items(&[value])?;
            }
        }
    }
    Ok(build_emission_from_buffer(output, 0, fold_context).emission)
}

// -------------------------
//  Node folding
// -------------------------

/// Renders the members of an ordered slot lane as one string value.
fn rendered_lane(
    members: &[ConstValueId],
    const_values: &ConstValueStore,
    string_table: &mut StringTable,
) -> Result<ConstStringValue, TemplateError> {
    if let Some(member) = lane_string_member(members, const_values)
        && let Some(ConstValuePayload::String(value)) = const_values.payload(member)
    {
        return Ok(value.clone());
    }
    let text = fold_lane_to_string(members, const_values, string_table)?
        .ok_or_else(ordered_lane_mismatch)?;
    Ok(ConstStringValue::Text(string_table.intern(&text)))
}

/// Appends one resolved constant `String` to a projection piece list without
/// touching the emission buffer.
///
/// WHAT: converts text runs and structural anchors without flattening a resource or
///       site-root piece into a literal.
/// WHY: a closed occurrence's fallback is already part of the emission; its public
///       projection must carry the same structural identity instead of a marker. The value was
///       charged when the executor inserted it, so the projection copy is not charged twice.
fn append_const_value_projection_pieces(
    value: &ConstStringValue,
    output_state: &mut FoldOutputState,
    string_table: &StringTable,
) {
    match value {
        ConstStringValue::Text(text) => {
            output_state.append_projection_text(string_table.resolve(*text));
        }
        ConstStringValue::Pieces(structural_pieces) => {
            for piece in structural_pieces {
                match piece {
                    ConstStringPiece::Text(text) => {
                        output_state.append_projection_text(string_table.resolve(*text));
                    }
                    anchor => {
                        if let Some(pieces) = &mut output_state.projection_pieces {
                            pieces.push(FoldedConstTemplatePiece::Anchor(anchor.clone()));
                        }
                    }
                }
            }
        }
    }
}

/// Folds an independent TIR subtree into its own emission.
///
/// WHAT: owns fresh output and projection state for child roots and loop iterations before
///       packaging their output and provenance.
pub(super) fn fold_tir_node(
    node_id: TemplateIrNodeId,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
    insertion: FoldInsertion<'_>,
) -> FoldStep<TemplateFoldResult> {
    let mut output_state = FoldOutputState::bounded(0, fold_context, fold_input);

    fold_tir_node_into_buffer(
        node_id,
        &mut output_state,
        fold_context,
        fold_input,
        insertion,
    )?;

    Ok(build_emission_from_buffer(output_state, 0, fold_context))
}

/// Folds a single TIR node, appending any output to the caller's buffer.
///
/// WHAT: dispatches on node kind and appends output directly to the shared fold state.
pub(super) fn fold_tir_node_into_buffer(
    node_id: TemplateIrNodeId,
    output_state: &mut FoldOutputState,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
    insertion: FoldInsertion<'_>,
) -> FoldStep<()> {
    if output_state.refusal.is_some() {
        return Ok(());
    }
    let store = fold_input.view.store();
    let node = store
        .get_node(node_id)
        .ok_or_else(|| missing_node_diagnostic(node_id))?;
    if let Some(replay) = fold_input.slot_replay
        && let Some(identity) = match node.kind {
            TemplateIrNodeKind::AggregateOutput => Some(node_id),
            _ => node.ordered_slot_capture.map(|(identity, _)| identity),
        }
        && let Some(result) = replay.members(identity)
    {
        if !output_state.is_ordered()
            && let TemplateEmission::Collection { items, .. } = &result.emission
        {
            return output_state.replay_rendered_lane(items, result, fold_context);
        }
        // A guard has no declaration-time emission but still occupies a
        // position in every replay of the captured pattern.
        if let Some(pieces) = &result.projection_pieces {
            output_state.replay_pieces(pieces)?;
        }
        match &result.emission {
            TemplateEmission::Collection {
                items,
                emitted_output: true,
                ..
            } => {
                if result.projection_pieces.is_none() {
                    output_state.replay_ordered_items(items)?;
                }
                output_state.emitted_output = true;
            }
            TemplateEmission::Output(text) => {
                output_state.append_emission_value(text, fold_context.string_table);
                output_state.emitted_output = true;
            }
            _ => {}
        }
        return Ok(());
    }
    add_ast_counter(AstCounter::TirFoldNodesVisited, 1);

    match &node.kind {
        TemplateIrNodeKind::Sequence { children } if node.escape_html => {
            let mut body = FoldOutputState::bounded(0, fold_context, fold_input);
            fold_tir_sequence(children, &mut body, fold_context, fold_input, insertion)?;
            Ok(output_state.append_escaped_body(body, node.span, fold_context.string_table)?)
        }
        TemplateIrNodeKind::Sequence { children } => fold_tir_sequence(
            children,
            output_state,
            fold_context,
            fold_input,
            insertion,
        ),

        TemplateIrNodeKind::Text { text, .. } => {
            if output_state.ordered.is_some() {
                return Err(templates::invalid_template_structure(
                    InvalidTemplateStructureReason::OrderedConstruction {
                        restriction: crate::compiler_frontend::compiler_messages::OrderedConstructionRestriction::RawText,
                    },
                    node.span,
                )
                .into());
            }
            let text = fold_context.string_table.resolve(*text);
            output_state.append_text(text)?;
            output_state.emitted_output = true;
            Ok(())
        }

        TemplateIrNodeKind::Provenance(provenance) => {
            Ok(output_state.record_selected_provenance(provenance)?)
        }

        TemplateIrNodeKind::DynamicExpression { expression, site_id, .. } => {
            let effective_expression = fold_input
                .effective_expression_for_site(&*fold_context.expression_builder, *site_id)?;
            let expression_to_fold = effective_expression.unwrap_or(*expression);
            fold_tir_dynamic_expression(
                expression_to_fold,
                node,
                output_state,
                fold_context,
                fold_input,
            )
        }

        TemplateIrNodeKind::ChildTemplate {
            reference,
            ..
        } => {
            let child = store.get_template(reference.root)
                .ok_or_else(|| missing_template_diagnostic(reference.root))?;
            let fixed_text_render = node.ordered_role.is_none()
                && !output_state.is_ordered()
                && matches!(child.output, ConstructionOutput::FixedText(_));
            let receiver_span = fold_input.view.receiver_span(node, fold_input.receiver_span)?;
            let child_view = fold_input.view.structural_child(*reference)?;
            let mut child_input = FoldTraversalInput {
                receiver_span,
                ..fold_input.with_view(&child_view)
            };
            // A stored insert's receiver routes a control body's members one by one, while any
            // other child is one completed value of its own.
            let publishes_operands = fold_input.insert_operands.is_some();
            let ordered_role = node.ordered_role.filter(|_| !publishes_operands);
            if publishes_operands {
                // A control body is still the insert's own. A receiver applied there builds a
                // value of its own.
                if node.inherits_slot_contract
                    && !child.is_receiver_application
                    && child.style.ordered_output_restriction().is_none()
                {
                    child_input.insert_operands = fold_input.insert_operands;
                    return fold_template_root_into_buffer(
                        reference.root, child.root, output_state, fold_context, &child_input, insertion,
                    );
                }
                if child.output.is_ordered() {
                    // Its own slots belong to a later application, so it isn't a value yet.
                    if child.summary.has_open_slots_or_guards() {
                        let emission = fold_child_view(fold_context, &child_input)?;
                        output_state.merge_provenance(&emission.provenance)?;
                        return Ok(append_ordered_child(
                            emission, OrderedContributionRole::StoreOne, output_state, fold_context,
                            node.span, child.is_receiver_application,
                        )?);
                    }
                    child_input.projection = Projection::None;
                    let emission = fold_child_view(fold_context, &child_input)?;
                    return Ok(publish_insert_child(
                        emission, child.is_receiver_application, output_state, fold_context, node.span,
                    )?);
                }
            }
            let child_input = &child_input;
            // A routed fixed receiver has its own capacity even when the
            // destination is wider. Do not flatten it into the caller's buffer.
            let has_fixed_capacity = fold_context.eager_ordered_types.is_some_and(|types|
                types.collection_fixed_capacity(child.output.result_type()).is_some());
            let fixed_receiver = node.is_head_receiver_application && has_fixed_capacity;
            if ordered_role.is_none()
                && !fixed_receiver
                && (output_state.is_ordered()
                    || (fixed_text_render && node.is_head_receiver_application))
            {
                return fold_template_root_into_buffer(
                    reference.root, child.root, output_state, fold_context, child_input, insertion,
                );
            }

            let mut emission = if fixed_text_render {
                fold_tir_template_with_view(fold_context, child_input, Some(insertion))?
            } else if matches!(insertion, FoldInsertion::None) {
                fold_child_view(fold_context, child_input)?
            } else {
                fold_child_template_with_insertion(insertion, fold_context, child_input)?
            };
            // A later application completes an open child and still owes its bound. A stored
            // member carries that bound in its own piece.
            let keeps_bound = fold_input.projection == Projection::Local
                    && fixed_receiver
                    && ordered_role.is_none()
                || fold_input.projects_pattern()
                    && has_fixed_capacity
                    && child.summary.has_open_slots_or_guards()
                    && ordered_role != Some(OrderedContributionRole::StoreOne);
            if keeps_bound
                && let Some(body) = emission.projection_pieces.take()
            {
                emission.projection_pieces = Some(project_group(
                    output_state.limits.as_ref(), child.output, receiver_span.or(child.span), body,
                )?);
            }
            output_state.merge_provenance(&emission.provenance)?;

            if child.is_receiver_application
                && ordered_role == Some(OrderedContributionRole::StoreOne)
                && !emission.emission.emitted_output()
                && emission.projection_pieces.is_none()
            {
                output_state.refusal = emission.refusal;
                return Ok(());
            }
            if let Some(role) = ordered_role {
                return Ok(append_ordered_child(emission, role, output_state, fold_context, node.span, child.is_receiver_application)?);
            }
            // A text insert still has an unknown receiving wrapper. Its selected
            // child must not coalesce with an adjacent child or literal text.
            if (publishes_operands
                || (fold_input.projection_allowed_slot_insert_root == Some(fold_input.view.root_ref())
                    && matches!(fold_input.view.root_template()?.kind, TemplateType::SlotInsert(_))))
                && let Some(body) = &mut emission.projection_pieces
                && emission.refusal.is_none()
                && (emission.emission.emitted_output() || !body.is_empty())
            {
                output_state.charge_piece()?;
                let pieces = output_state.projection_pieces.as_mut().ok_or_else(FoldOutputState::missing_projection)?;
                pieces.push(FoldedConstTemplatePiece::InsertChild {
                    body: std::mem::take(body),
                });
            }
            Ok(append_template_result_to_buffer(emission, output_state, fold_context)?)
        }

        TemplateIrNodeKind::SuppliedGuard { key, body } => {
            // Unresolved presence is false, so the guard contributes no output. A public
            // projection must still retain the authored body: an exported or stored wrapper
            // is applied again in the consumer, and that application owns the presence
            // decision. Folding the body here keeps the projection on the canonical reducer
            // instead of a second body walker.
            if !fold_input.projects_pattern() {
                return Ok(());
            }
            let mut body_state = FoldOutputState::for_output(
                output_state.construction_output(), 0, fold_context, fold_input,
            );
            fold_tir_node_into_buffer(*body, &mut body_state, fold_context, fold_input, FoldInsertion::None)?;
            let folded_body = build_emission_from_buffer(body_state, 0, fold_context);
            // The retained body ships with the projection, so its provenance must reach the
            // export-boundary checks like any other projected content.
            output_state.merge_provenance(&folded_body.provenance)?;
            if let Some(reason) = folded_body.refusal {
                output_state.refusal = Some(reason);
                return Ok(());
            }
            Ok(output_state.append_supplied_guard(
                *key,
                folded_body.projection_pieces.unwrap_or_default(),
                node.span,
            )?)
        }

        TemplateIrNodeKind::Slot { placeholder } => {
            let occurrence_closed = placeholder.closed;
            let resolution = if occurrence_closed {
                None
            } else {
                fold_input
                    .view
                    .effective_slot_resolution(placeholder.occurrence_id)?
            };

            if let Some(resolution) = &resolution
                && let TirSlotResolutionKind::Resolved { sources } = &resolution.kind
            {
                for source in sources {
                    let emission = fold_resolved_slot_source(
                        *source,
                        fold_context,
                        fold_input,
                    )?;
                    output_state.merge_provenance(&emission.provenance)?;
                    append_template_result_to_buffer(emission, output_state, fold_context)?;
                }
                return Ok(());
            }

            // Keep the occurrence, not a speculative replay of its default.
            if !occurrence_closed && resolution.is_none() && fold_input.projection == Projection::Local
            {
                if let Some(default) = placeholder.default {
                    let (_, _, provenance) = resolve_const_value(&*fold_context.const_values, default)?;
                    output_state.merge_provenance(&provenance)?;
                }
                output_state.append_slot(node_id, false)?;
                output_state.emitted_output = true;
                return Ok(());
            }

            // Presence is routing-owned: any resolution entry, including an explicitly
            // empty routed contribution, suppresses this occurrence's fallback. Only an
            // occurrence with no routing presence falls back to its own completed value.
            if resolution.is_none()
                && let Some(default) = placeholder.default
            {
                let (resolved, value, provenance) =
                    resolve_const_value(&*fold_context.const_values, default)?;
                if occurrence_closed {
                    output_state.record_selected_provenance(&provenance)?;
                } else {
                    // An open default's provenance belongs to the projected slot occurrence.
                    output_state.merge_provenance(&provenance)?;
                }
                let rendered_collection;
                let value = match value {
                    ConstValuePayload::String(value) => value,
                    ConstValuePayload::Collection(items) if output_state.is_ordered() => {
                        if !output_state.uses_live_members() {
                            output_state.append_ordered_items(items)?;
                            return Ok(());
                        }
                        // Live members need their own storage, so the executor reads the default.
                        let type_id = fold_context
                            .const_values
                            .metadata(resolved)
                            .ok_or_else(ordered_lane_mismatch)?
                            .type_id;
                        let expression = fold_context
                            .expression_builder
                            .constant(resolved, type_id, None, ValueMode::ImmutableOwned)?
                            .id();
                        return contribute_live_ordered_value(
                            expression,
                            OrderedContributionRole::SpliceElements,
                            output_state,
                            fold_context,
                            None,
                        );
                    }
                    // An ordered lane default renders as text. It keeps the same occurrence
                    // marker as a `String` default.
                    ConstValuePayload::Collection(items) => {
                        rendered_collection = rendered_lane(items, fold_context.const_values, fold_context.string_table)?;
                        &rendered_collection
                    }
                    _ => return Err(ordered_lane_mismatch().into()),
                };
                output_state.append_emission_value(value, fold_context.string_table);

                // A closed occurrence is already fixed for this application. Its public
                // projection must carry the fallback's structural pieces directly instead
                // of a marker an importing receiver could fill.
                if occurrence_closed
                    && fold_input.projects_pattern()
                {
                    if output_state.projection_pieces.is_none() {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "TIR fold: closed slot projection lost its piece buffer.",
                        )
                        .into());
                    }
                    append_const_value_projection_pieces(value, output_state, fold_context.string_table);
                }

                output_state.emitted_output = true;
            }

            if fold_input.projects_pattern() && !occurrence_closed {
                // An open occurrence keeps a marker so the enclosing application can
                // still route content into it. The application that composed a closed
                // occurrence already materialized its fallback above.
                output_state.append_slot(
                    node_id,
                    resolution.is_none() && placeholder.default.is_some(),
                )?;
                output_state.emitted_output = true;
            }
            Ok(())
        }

        TemplateIrNodeKind::InsertContribution { .. } => Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
            "Insert contribution reached TIR folding without being consumed by slot composition.",
        )
        .into()),

        TemplateIrNodeKind::Conditional {
            selector,
            selector_site_id,
            body,
        } => fold_insert_control(output_state, fold_context, fold_input, |target, context| {
            fold_tir_conditional_with_insertion(
                selector,
                *selector_site_id,
                *body,
                node.span,
                target,
                context,
                fold_input,
                insertion,
            )
        }),

        TemplateIrNodeKind::Loop {
            header,
            header_sites,
            body,
            aggregate_wrapper,
            slot_source,
        } => fold_insert_control(output_state, fold_context, fold_input, |target, context| {
            fold_tir_loop(
                header,
                *header_sites,
                *body,
                *aggregate_wrapper,
                slot_source.as_deref(),
                target,
                context,
                fold_input,
                node.span,
                insertion,
            )
        }),

        TemplateIrNodeKind::AggregateOutput => match insertion {
            FoldInsertion::Aggregate { output, projection } => {
                output_state.append_emission_value(output, fold_context.string_table);
                output_state.append_pieces(projection)?;
                output_state.emitted_output = true;
                Ok(())
            }
            FoldInsertion::None => Err(
                InfrastructureFailure::internal(CompilerStage::AstConstruction,
                    "TIR fold: AggregateOutput marker reached a fold site outside a loop aggregate wrapper.",
                )
                .into(),
            ),
        },

        TemplateIrNodeKind::RuntimeSlotSite { .. }
        | TemplateIrNodeKind::RuntimeSlotContributionSource { .. } => Err(
            InfrastructureFailure::internal(CompilerStage::AstConstruction,
                "TIR fold: runtime slot nodes cannot enter the constant-fold reducer.",
            )
            .into(),
        ),

        // A retained position is unfinished compiler scratch: body-root numeric completion
        // installs its value before any template is folded.
        TemplateIrNodeKind::RetainedNumericIntake(_) => Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
            "TIR fold: a retained numeric intake position cannot enter the constant-fold reducer.",
        )
        .into()),
    }
}

/// Folds a sequence node by folding each child in authored order.
pub(super) fn fold_tir_sequence(
    children: &[TemplateIrNodeId],
    output_state: &mut FoldOutputState,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
    insertion: FoldInsertion<'_>,
) -> FoldStep<()> {
    for &child_id in children {
        fold_tir_node_into_buffer(child_id, output_state, fold_context, fold_input, insertion)?;
    }

    Ok(())
}

/// Folds a dynamic expression node after resolving fold bindings.
fn fold_tir_dynamic_expression(
    expression: ExprId,
    node: &TemplateIrNode,
    output_state: &mut FoldOutputState,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<()> {
    let store = fold_input.view.store();
    let expression_span = node.span;
    // A published operand takes its role from the receiver which imports it.
    let ordered_role = node
        .ordered_role
        .filter(|_| fold_input.insert_operands.is_none());
    // `expression` may be a site override, which doesn't change how the node renders.
    let inline = match &node.kind {
        TemplateIrNodeKind::DynamicExpression {
            expression: authored,
            ..
        } => store.renders_inline(node, *authored),
        _ => false,
    };
    // Only an open slot loop binds projected item and index reads.
    if fold_input.projects_pattern()
        && fold_context.open_slot_loops != 0
        && let Some(read) = projected_loop_read(expression, ordered_role, fold_context)?
    {
        output_state.append_loop_read(read)?;
        return Ok(());
    }
    if inline && store.is_skipped_inline_fold(expression) {
        return Ok(
            output_state.record_selected_provenance(expression_provenance(
                fold_context.expression_builder.view(expression)?,
            ))?,
        );
    }
    if let Some(whole) = fold_input.insert_operands
        && publish_insert_operand(whole, expression, output_state, fold_context, fold_input)?
    {
        return Ok(());
    }
    if inline
        && let Some(role) = ordered_role
        && let Some(reference) = nested_template_reference(expression, fold_context)?
        && store.stored_template_kind(reference).is_none()
    {
        reject_slot_insert_template(nested_template_kind(&reference, store)?)?;
        output_state.record_selected_provenance(expression_provenance(
            fold_context.expression_builder.view(expression)?,
        ))?;
        let result = fold_template_reference(&reference, fold_context, fold_input)?;
        output_state.merge_provenance(&result.provenance)?;
        if !result.emission.emitted_output() && result.projection_pieces.is_none() {
            output_state.refusal = result.refusal;
            return Ok(());
        }
        return Ok(append_ordered_child(
            result,
            role,
            output_state,
            fold_context,
            expression_span,
            true,
        )?);
    }
    if let Some(role) = ordered_role
        && output_state.uses_live_members()
    {
        return contribute_live_ordered_value(
            expression,
            role,
            output_state,
            fold_context,
            expression_span,
        );
    }
    // An authored inline render retains structural output selection. In
    // contrast, substituting a reference can produce a completed empty value.
    if ordered_role.is_none()
        && !output_state.is_ordered()
        && let Some(reference) = nested_template_reference(expression, fold_context)?
        && store
            .get_template(reference.root)
            .is_some_and(|template| matches!(template.output, ConstructionOutput::FixedText(_)))
    {
        reject_slot_insert_template(nested_template_kind(&reference, store)?)?;
        output_state.record_selected_provenance(expression_provenance(
            fold_context.expression_builder.view(expression)?,
        ))?;
        let child_view = fold_input.view.nested_template_value(reference)?;
        let result = fold_tir_template_with_view(
            fold_context,
            &fold_input.with_view(&child_view),
            Some(FoldInsertion::None),
        )?;
        output_state.merge_provenance(&result.provenance)?;
        return Ok(append_template_result_to_buffer(
            result,
            output_state,
            fold_context,
        )?);
    }
    let resolved_expression = resolve_fold_bindings_in_expression(expression, fold_context)?;
    // Binding substitution already folded this root speculatively, so its refusal is the one a
    // second fold would report. Reading it here keeps that work from being repeated.
    if let Some(reason) = resolved_expression.refusal {
        output_state.refusal = Some(reason);
        return Ok(());
    }
    let mut resolved = resolved_expression.expression;
    // Project selected record literals before consuming the scalar field, just
    // as a pattern selector does. Publication must still visit every field.
    if fold_context.eager_ordered_types.is_some()
        && matches!(
            fold_context.expression_builder.view(resolved)?.operation(),
            ExpressionOperationView::FieldAccess { .. }
        )
    {
        let Some(projected) =
            materialize_selected_subject(resolved, output_state, fold_context, fold_input)?
        else {
            return Ok(());
        };
        resolved = projected;
    }

    // This is the exact selected dynamic-expression payload. Binding
    // substitution has already happened, so its metadata includes any
    // resolved loop/branch binding provenance without a second AST walk.
    output_state.record_selected_provenance(expression_provenance(
        fold_context.expression_builder.view(resolved)?,
    ))?;

    if matches!(
        fold_context.expression_builder.view(resolved)?.operation(),
        ExpressionOperationView::RuntimeSlotApplication(_)
    ) {
        // Runtime slot applications are helper-owned payloads. They contribute
        // no compile-time text when a surrounding const fold selects this path.
        return Ok(());
    }

    // A template made present in an option is one member of the option's type, which ordered
    // ingestion below publishes. Its own construction is not the surrounding lane's content.
    let is_present_option = ordered_role == Some(OrderedContributionRole::StoreOne)
        && match fold_context.eager_ordered_types {
            Some(types) => types.is_option(
                fold_context
                    .expression_builder
                    .view(resolved)?
                    .value_type_id()?,
            ),
            None => false,
        };
    if !is_present_option
        && let Some(tir_reference) = nested_template_reference(resolved, fold_context)?
    {
        let template_kind = nested_template_kind(&tir_reference, store)?;

        // Slot inserts remain composition helpers and must be rejected if they reach this final
        // nested-value fold boundary.
        reject_slot_insert_template(template_kind)?;

        let nested_result = fold_template_reference(&tir_reference, fold_context, fold_input)?;
        output_state.merge_provenance(&nested_result.provenance)?;
        if let Some(role) = ordered_role {
            return Ok(append_ordered_child(
                nested_result,
                role,
                output_state,
                fold_context,
                expression_span,
                false,
            )?);
        }
        return Ok(append_template_result_to_buffer(
            nested_result,
            output_state,
            fold_context,
        )?);
    }

    if ordered_role.is_none()
        && let Some(pieces) = structural_string_pieces(
            resolved,
            fold_context.expression_builder,
            fold_context.const_values,
        )?
    {
        for piece in pieces {
            match piece {
                ConstStringPiece::Text(text) => {
                    output_state.append_text(fold_context.string_table.resolve(*text))?;
                }
                ConstStringPiece::Resource(..)
                | ConstStringPiece::SiteRoot(_)
                | ConstStringPiece::GeneratedLink(..) => {
                    output_state.append_structural_piece(piece, fold_context.string_table)?;
                }
            }
        }
        output_state.emitted_output = true;
        return Ok(());
    }
    let folded = match constant_fold(
        resolved,
        fold_context.expression_builder,
        fold_context.const_values,
        FoldServices::new(
            &mut *fold_context.string_table,
            fold_context.source_scope,
            fold_context.external_package_registry,
        ),
        FoldRequirement::Opportunistic,
    ) {
        Ok(
            ConstantFoldOutcome::Folded(expression) | ConstantFoldOutcome::NotConstant(expression),
        ) => expression,
        Ok(ConstantFoldOutcome::Refused { reason, .. }) => {
            output_state.refusal = Some(reason);
            return Ok(());
        }
        Err(
            ConstantFoldError::Diagnostic(diagnostic)
            | ConstantFoldError::NumericFailure(diagnostic),
        ) if diagnostic.code() != "MOTH-SYNTAX-0037" => resolved,
        Err(error) => return Err(error.into()),
    };
    if let Some(role) = ordered_role {
        return contribute_ordered_constant(
            folded,
            role,
            output_state,
            fold_context,
            expression_span,
            fold_input,
        );
    }

    // A stored insert keeps its optional operand unlowered until a receiver routes it. Its
    // definition check renders text, where an absent interpolation emits nothing.
    if node.present_payload_binding.is_some()
        && matches!(
            fold_context.expression_builder.view(folded)?.operation(),
            ExpressionOperationView::Constant(value)
                if matches!(
                    fold_context.const_values.payload(value),
                    Some(ConstValuePayload::OptionNone)
                )
        )
    {
        return Ok(());
    }

    match fold_expression_to_string(
        fold_context.expression_builder.view(folded)?,
        &*fold_context.const_values,
        &*fold_context.string_table,
    )? {
        Some(text) => {
            output_state.append_text(&text)?;
            output_state.emitted_output = true;
            Ok(())
        }
        None => Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::NonFoldableConstTemplate,
            expression_span,
        )
        .into()),
    }
}

fn contribute_live_ordered_value(
    expression: ExprId,
    role: OrderedContributionRole,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
    span: Option<SourceSpan>,
) -> FoldStep<()> {
    let provenance = expression_provenance(context.expression_builder.view(expression)?);
    output.record_selected_provenance(provenance)?;
    let (executor, inputs) = context.ordered_site().ok_or_else(ordered_lane_mismatch)?;
    let (value, count, provenance) = executor
        .evaluate_ordered_site(
            expression,
            role == OrderedContributionRole::SpliceElements,
            inputs,
        )?
        .ok_or(FoldInterrupt::Transferred)?;
    output.record_selected_provenance(&provenance)?;
    match role {
        OrderedContributionRole::StoreOne => Ok(output.append_ordered_value(value)?),
        OrderedContributionRole::SpliceElements => {
            // Charge from the live source's membership count before copying any edges.
            let destination = output.live_ordered_members(count)?;
            let (executor, inputs) = context.ordered_site().ok_or_else(ordered_lane_mismatch)?;
            executor.append_ordered_members(value, count, span, destination, inputs)?;
            Ok(())
        }
    }
}

fn contribute_ordered_constant(
    folded: ExprId,
    role: OrderedContributionRole,
    output_state: &mut FoldOutputState,
    fold_context: &mut TirFoldContext<'_>,
    expression_span: Option<SourceSpan>,
    fold_input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<()> {
    let view = fold_context.expression_builder.view(folded)?;
    let id = match view.operation() {
        ExpressionOperationView::Constant(id) => Some(id),
        ExpressionOperationView::Reference(path) => fold_context.const_values.value_for_path(&path),
        ExpressionOperationView::Collection(_)
        | ExpressionOperationView::Struct { .. }
        | ExpressionOperationView::Choice { .. }
        | ExpressionOperationView::Coerce { .. } => {
            return ingest_ordered_aggregate(
                folded,
                role,
                output_state,
                fold_context,
                expression_span,
                fold_input,
            );
        }
        _ => None,
    };
    let id = id.ok_or_else(|| non_foldable_ordered_operand(expression_span))?;
    if role == OrderedContributionRole::StoreOne {
        return Ok(output_state.append_ordered_items(std::slice::from_ref(&id))?);
    }
    match fold_context.const_values.payload(id) {
        Some(ConstValuePayload::Collection(items)) => Ok(output_state.append_ordered_items(items)?),
        Some(payload @ ConstValuePayload::String(_)) => {
            use crate::compiler_frontend::ast::const_eval::{
                ConstStringRequirement, concrete_payload_text,
            };
            let text = concrete_payload_text(
                payload,
                expression_span,
                ConstStringRequirement::CharacterObservation,
                fold_context.string_table,
            )?
            .ok_or_else(ordered_lane_mismatch)?;
            let work = fold_context
                .template_work
                .as_ref()
                .ok_or_else(ordered_lane_mismatch)?;
            let mut budget = EagerOrderedPublication::new(work, expression_span);
            let chars = fold_context.string_table.resolve(text).chars();
            let destination = output_state.reserve_ordered_items(chars.clone().count())?;
            for scalar in chars {
                budget.step()?;
                let metadata = ConstValueMetadata::resolved(
                    builtin_type_ids::CHAR,
                    expression_span,
                    ValueMode::ImmutableOwned,
                );
                let member = fold_context.const_values.insert_budgeted_value(
                    metadata,
                    ConstValuePayload::Char(scalar),
                    &mut budget,
                )?;
                destination.values.push(member);
            }
            budget.commit();
            Ok(())
        }
        _ => Err(ordered_lane_mismatch().into()),
    }
}

fn non_foldable_ordered_operand(span: Option<SourceSpan>) -> TemplateError {
    templates::invalid_template_structure(
        InvalidTemplateStructureReason::NonFoldableConstTemplate,
        span,
    )
    .into()
}

/// Materialise the entire selected subject before projecting captures. Reuse ordered
/// aggregate ingestion so nested template leaves and the work budget have one owner.
pub(super) fn materialize_selected_subject(
    root: ExprId,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
    input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<Option<ExprId>> {
    if !matches!(
        context.expression_builder.view(root)?.operation(),
        ExpressionOperationView::Struct { .. }
            | ExpressionOperationView::Choice { .. }
            | ExpressionOperationView::FieldAccess { .. }
    ) {
        return Ok(Some(root));
    }
    let mut walk = SubstituteWalk::new(root);
    while let Some((original, rewritten)) = walk.next(
        context.expression_builder,
        context.const_values,
        context.string_table,
        BindingFold::selected_subject(context.source_scope, context.external_package_registry),
        |_| None,
    )? {
        let view = context.expression_builder.view(rewritten)?;
        let result = if let ExpressionOperationView::FieldAccess {
            base,
            common_index: Some(common_index),
            ..
        } = view.operation()
        {
            // Publish the entire base, including siblings, before selecting a field.
            // The same rule applies inside a constructor operand and at the root.
            let Some(base) = materialize_selected_aggregate(base.id(), output, context, input)?
            else {
                return Ok(None);
            };
            project_selected_field(rewritten, base, common_index as usize, output, context)?
        } else {
            rewritten
        };
        walk.settle(original, result);
    }
    let folded = walk.finish()?;
    if let Some(refusal) = folded.refusal {
        output.refusal = Some(refusal);
        return Ok(None);
    }
    materialize_selected_aggregate(folded.expression, output, context, input)
}

fn project_selected_field(
    authored: ExprId,
    base: ExprId,
    index: usize,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
) -> FoldStep<ExprId> {
    let Some((selected, provenance)) = project_completed_field(
        authored,
        base,
        index,
        context.expression_builder,
        context.const_values,
    )?
    else {
        return Ok(authored);
    };
    output.record_selected_provenance(&provenance)?;
    Ok(selected)
}

fn materialize_selected_aggregate(
    root: ExprId,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
    input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<Option<ExprId>> {
    let view = context.expression_builder.view(root)?;
    if !matches!(
        view.operation(),
        ExpressionOperationView::Struct { .. } | ExpressionOperationView::Choice { .. }
    ) {
        return Ok(Some(root));
    }
    complete_selected_value(root, output, context, input)
}

/// Evaluates one selected operand to a constant of its own type.
fn complete_selected_value(
    root: ExprId,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
    input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<Option<ExprId>> {
    let view = context.expression_builder.view(root)?;
    let type_id = view.value_type_id()?;
    let span = view.span();
    let mode = view.value_mode();
    let previous_limits = context.template_output_limits.clone();
    let previous_work = context.template_work.clone();
    if context.template_work.is_none() {
        let (limits, work) = standalone_template_budget(context.const_values, span);
        context.template_output_limits = Some(limits);
        context.template_work = Some(work);
    }
    let result = (|| {
        let mut scratch = FoldOutputState::bounded(0, context, input);
        scratch.projection_pieces = None;
        scratch.enable_ordered_lane(type_id, type_id, false);
        ingest_ordered_aggregate(
            root,
            OrderedContributionRole::StoreOne,
            &mut scratch,
            context,
            span,
            input,
        )?;
        output.record_selected_provenance(&scratch.provenance)?;
        if let Some(refusal) = scratch.refusal.take() {
            output.refusal = Some(refusal);
            return Ok(None);
        }
        let value = scratch
            .folded_ordered_members()?
            .values
            .first()
            .copied()
            .ok_or_else(ordered_lane_mismatch)?;
        let expression = context
            .expression_builder
            .constant(value, type_id, span, mode)?;
        let expression = context
            .expression_builder
            .preserve_authored_metadata(expression, context.expression_builder.own(root))?;
        Ok(Some(expression.id()))
    })();
    context.template_output_limits = previous_limits;
    context.template_work = previous_work;
    result
}

/// Resolve selected template leaves outside the store transaction so they can
/// use the same reducer, loop bindings and work meter as their containing row.
fn ingest_ordered_aggregate(
    root: ExprId,
    role: OrderedContributionRole,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
    span: Option<SourceSpan>,
    fold_input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<()> {
    let types = context
        .eager_ordered_types
        .ok_or_else(ordered_lane_mismatch)?;
    let work = context
        .template_work
        .as_ref()
        .ok_or_else(ordered_lane_mismatch)?;
    let mut budget = EagerOrderedPublication::new(work, span);
    let type_id = context.expression_builder.view(root)?.value_type_id()?;
    let templates = if type_may_hold_template(types, type_id) {
        let Some(templates) =
            fold_ordered_template_leaves(root, output, context, span, fold_input, &mut budget)?
        else {
            return Ok(());
        };
        templates
    } else {
        Vec::new()
    };
    let template_bytes = templates.capacity() * std::mem::size_of::<StagedTemplateValue>();
    let mut templates = templates.into_iter();
    let result = context.const_values.ingest_staged_view(
        context.expression_builder.view(root)?,
        types,
        context.string_table,
        &mut |_| {
            templates.next().ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "Missing selected template contribution.",
                )
                .into()
            })
        },
        &mut budget,
        role == OrderedContributionRole::SpliceElements,
        |count| {
            output.reserve_ordered_items(count)?;
            Ok(())
        },
    )?;
    drop(templates);
    budget.release_scratch(template_bytes);
    output
        .folded_ordered_members()?
        .values
        .extend_from_slice(result.roots());
    let temporary_bytes = result.temporary_bytes();
    drop(result);
    budget.release_scratch(temporary_bytes);
    budget.commit();
    Ok(())
}

/// Publishes one authored operand of a stored insert as its own typed value.
///
/// WHAT: completes the expression and appends it where it sits among the insert's layout.
///       Returns `false` without output for anything but a compile-time value, which keeps its
///       ordinary pieces.
/// WHY: the importing receiver groups, types and suppresses each operand as a local one does.
///      Folded text loses the type, and a finished ordered run loses the authored boundaries.
fn publish_insert_operand(
    whole: bool,
    expression: ExprId,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
    input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<bool> {
    let resolved = resolve_fold_bindings_in_expression(expression, context)?;
    if let Some(reason) = resolved.refusal {
        output.refusal = Some(reason);
        return Ok(true);
    }
    let view = context.expression_builder.view(resolved.expression)?;
    let type_id = view.value_type_id()?;
    let needs_completion = match view.operation() {
        ExpressionOperationView::Constant(_) => false,
        ExpressionOperationView::Reference(path) => {
            if context.const_values.value_for_path(&path).is_none() {
                return Ok(false);
            }
            true
        }
        ExpressionOperationView::Collection(_)
        | ExpressionOperationView::Struct { .. }
        | ExpressionOperationView::Choice { .. }
        | ExpressionOperationView::Coerce {
            operation: CoercionOperation::ToType(_),
            ..
        } => true,
        _ => return Ok(false),
    };
    let expression = if needs_completion {
        if context.eager_ordered_types.is_none() {
            return Ok(false);
        }
        let Some(completed) = complete_selected_value(resolved.expression, output, context, input)?
        else {
            return Ok(true);
        };
        completed
    } else {
        resolved.expression
    };
    let view = context.expression_builder.view(expression)?;
    let ExpressionOperationView::Constant(value) = view.operation() else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "A stored insert lost its completed operand.",
        )
        .into());
    };
    let (_, _, mut provenance) = resolve_const_value(&*context.const_values, value)?;
    provenance.merge(expression_provenance(view));
    output.record_selected_provenance(&provenance)?;
    output.append_insert_value(
        whole,
        SlotValue {
            type_id,
            value,
            provenance,
        },
    )?;
    Ok(true)
}

/// Completes the constant a binding test compares with, as the leaf a pattern holds.
/// `None` means completing it was refused, which `output` records.
pub(super) fn complete_test_constant(
    operand: TestOperand,
    span: Option<SourceSpan>,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
    input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<Option<SlotValue<LocalLeaves>>> {
    let operand = match operand {
        TestOperand::Expression(operand) => operand,
        TestOperand::Variant { type_id, tag } => {
            return publish_variant_constant(type_id, tag, span, context).map(Some);
        }
    };
    let expression = match context.expression_builder.view(operand)?.operation() {
        ExpressionOperationView::Choice { .. } | ExpressionOperationView::Struct { .. } => {
            let Some(completed) = complete_selected_value(operand, output, context, input)? else {
                return Ok(None);
            };
            completed
        }
        _ => operand,
    };
    let view = context.expression_builder.view(expression)?;
    let constant = match view.operation() {
        ExpressionOperationView::Constant(value) => Some(value),
        ExpressionOperationView::Reference(path) => context.const_values.value_for_path(&path),
        _ => None,
    };
    let Some(value) = constant else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "A binding test lost its compared constant.",
        )
        .into());
    };
    Ok(Some(constant_leaf(view, value, context.const_values)?))
}

/// Publishes the value of the payload-free variant a choice pattern names.
fn publish_variant_constant(
    type_id: TypeId,
    tag: usize,
    span: Option<SourceSpan>,
    context: &mut TirFoldContext<'_>,
) -> FoldStep<SlotValue<LocalLeaves>> {
    let choice = context.eager_ordered_types.and_then(|types| {
        let variant = types.variants_for(type_id)?.get(tag)?;
        Some((*types.nominal_path(type_id)?, variant.payload.is_empty()))
    });
    // A pattern naming a payload variant tests the tag alone, which no constant equals.
    if let Some((_, false)) = choice {
        return Err(TemplateError::from(templates::invalid_template_structure(
            InvalidTemplateStructureReason::SlotCaptureUnsupportedOperation {
                operation: SlotLoopOperation::Condition,
            },
            span,
        ))
        .into());
    }
    let nominal_path = choice
        .map(|(nominal_path, _)| nominal_path)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "A choice test lost the choice its pattern names.",
            )
        })?;
    let value = context.const_values.insert_value(
        ConstValueMetadata::resolved(type_id, None, ValueMode::ImmutableOwned),
        ConstValuePayload::Choice {
            nominal_path,
            tag,
            fields: Vec::new(),
        },
    )?;
    Ok(SlotValue {
        type_id,
        value,
        provenance: SyntheticInterfaceProvenance::empty(),
    })
}

/// Scalar builtins other than String cannot hold a template value.
/// Nominal and other opaque types take the general template-aware path.
fn type_may_hold_template(types: &TypeEnvironment, mut type_id: TypeId) -> bool {
    loop {
        if type_id == builtin_type_ids::STRING || types.collection_shape(type_id).is_some() {
            return true;
        }
        if let Some(element) = types.option_inner_type(type_id) {
            type_id = element;
        } else {
            return !matches!(types.get(type_id), Some(TypeDefinition::Builtin(_)));
        }
    }
}

fn fold_ordered_template_leaves(
    root: ExprId,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
    span: Option<SourceSpan>,
    fold_input: &FoldTraversalInput<'_, '_>,
    budget: &mut EagerOrderedPublication,
) -> FoldStep<Option<Vec<StagedTemplateValue>>> {
    let mut pending = Vec::new();
    let mut templates = Vec::new();
    budget.push(&mut pending, root)?;
    while let Some(id) = pending.pop() {
        budget.step()?;
        let view = context.expression_builder.view(id)?;
        match view.operation() {
            ExpressionOperationView::Constant(_) => {}
            ExpressionOperationView::Reference(path)
                if context.const_values.value_for_path(&path).is_some() => {}
            ExpressionOperationView::Template(template) => {
                let reference = template.tir_reference;
                let kind = nested_template_kind(&reference, fold_input.view.store())?;
                reject_slot_insert_template(kind)?;
                // A record/collection leaf is a completed value, never a
                // structural part of an enclosing open declaration.
                let result = fold_template_reference(
                    &reference,
                    context,
                    &FoldTraversalInput {
                        projection: Projection::None,
                        insert_operands: None,
                        ..*fold_input
                    },
                )?;
                if let Some(refusal) = result.refusal {
                    output.refusal = Some(refusal);
                    return Ok(None);
                }
                output.record_selected_provenance(&result.provenance)?;
                let staged = match result.emission {
                    TemplateEmission::Collection {
                        items: OrderedTemplateItems::Folded(items),
                        collection_type,
                        ..
                    } => {
                        let mut metadata = ConstValueMetadata::resolved(
                            collection_type,
                            span,
                            ValueMode::ImmutableOwned,
                        );
                        metadata.synthetic_interface_provenance = result.provenance;
                        StagedTemplateValue::Existing(publish_eager_ordered(
                            context.const_values,
                            context.string_table,
                            metadata,
                            items,
                        )?)
                    }
                    TemplateEmission::Collection { .. } => {
                        return Err(ordered_lane_mismatch().into());
                    }
                    TemplateEmission::Output(value) => {
                        budget.retain_text_value(
                            &value,
                            context.string_table,
                            &result.provenance,
                        )?;
                        StagedTemplateValue::Template(ConstTemplateValue::Folded {
                            value,
                            provenance: result.provenance,
                        })
                    }
                    TemplateEmission::NoOutput => {
                        StagedTemplateValue::Template(ConstTemplateValue::Folded {
                            value: ConstStringValue::Text(context.string_table.intern("")),
                            provenance: result.provenance,
                        })
                    }
                };
                budget.push(&mut templates, staged)?;
            }
            ExpressionOperationView::Collection(_)
            | ExpressionOperationView::Struct { .. }
            | ExpressionOperationView::Choice { .. }
            | ExpressionOperationView::Range { .. }
            | ExpressionOperationView::Coerce {
                operation: CoercionOperation::ToType(_),
                ..
            } => {
                let base = pending.len();
                let mut status = Ok(());
                view.visit_children(|child| {
                    if status.is_ok() {
                        status = budget.push(&mut pending, child.id());
                    }
                });
                status?;
                pending[base..].reverse();
            }
            _ => return Err(non_foldable_ordered_operand(span).into()),
        }
    }
    let pending_bytes = pending.capacity() * std::mem::size_of::<ExprId>();
    drop(pending);
    budget.release_scratch(pending_bytes);
    Ok(Some(templates))
}

fn append_ordered_child(
    child: TemplateFoldResult,
    role: OrderedContributionRole,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
    span: Option<SourceSpan>,
    inline: bool,
) -> Result<(), TemplateError> {
    if let Some(reason) = child.refusal {
        output.refusal = Some(reason);
        return Ok(());
    }
    if let Some(body) = child.projection_pieces {
        if role == OrderedContributionRole::SpliceElements {
            output.append_owned_pieces(Some(body))?;
            output.emitted_output |= child.emission.emitted_output();
        } else {
            let receiving = match child.emission {
                TemplateEmission::Collection {
                    collection_type,
                    element_type,
                    ..
                } => {
                    if element_type == builtin_type_ids::CHAR {
                        ConstructionOutput::FixedText(collection_type)
                    } else {
                        ConstructionOutput::Ordered {
                            collection_type,
                            element_type,
                        }
                    }
                }
                _ => ConstructionOutput::Text,
            };
            output.charge_piece()?;
            output
                .projection_pieces
                .as_mut()
                .ok_or_else(ordered_lane_mismatch)?
                .push(FoldedConstTemplatePiece::Member {
                    output: receiving,
                    inline,
                    body,
                    span,
                });
            output.emitted_output |= !inline || child.emission.emitted_output();
        }
        return Ok(());
    }
    match (role, child.emission) {
        (OrderedContributionRole::StoreOne, TemplateEmission::Output(value)) => {
            output.append_ordered_string(value, context)
        }
        (
            OrderedContributionRole::StoreOne,
            TemplateEmission::Collection {
                items,
                collection_type,
                ..
            },
        ) => match items {
            OrderedTemplateItems::Folded(items) => {
                let destination = output.reserve_ordered_items(1)?;
                let id = publish_eager_ordered(
                    context.const_values,
                    context.string_table,
                    ConstValueMetadata::resolved(collection_type, span, ValueMode::ImmutableOwned),
                    items,
                )?;
                destination.values.push(id);
                Ok(())
            }
            OrderedTemplateItems::Live(items) => {
                let (executor, inputs) =
                    context.ordered_site().ok_or_else(ordered_lane_mismatch)?;
                let live = executor.seal_ordered_collection(
                    collection_type,
                    items,
                    child.provenance,
                    span,
                    inputs,
                )?;
                output.append_ordered_value(live)
            }
        },
        (
            OrderedContributionRole::SpliceElements,
            TemplateEmission::Collection {
                items,
                emitted_output,
                ..
            },
        ) => {
            if emitted_output {
                output.append_ordered_batch(items)?;
            }
            Ok(())
        }
        (OrderedContributionRole::StoreOne, TemplateEmission::NoOutput) => {
            let empty = context.string_table.intern("");
            output.append_ordered_string(ConstStringValue::Text(empty), context)
        }
        (OrderedContributionRole::SpliceElements, TemplateEmission::NoOutput) => Ok(()),
        (OrderedContributionRole::SpliceElements, TemplateEmission::Output(_)) => {
            Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR fold: validated splice emitted text.",
            )
            .into())
        }
    }
}

/// Publishes the completed collection a stored insert's nested child contributes.
/// A wrapper application that emitted nothing contributes no value, as in a local body.
fn publish_insert_child(
    child: TemplateFoldResult,
    is_application: bool,
    output: &mut FoldOutputState,
    context: &mut TirFoldContext<'_>,
    span: Option<SourceSpan>,
) -> Result<(), TemplateError> {
    output.merge_provenance(&child.provenance)?;
    if let Some(reason) = child.refusal {
        output.refusal = Some(reason);
        return Ok(());
    }
    if is_application && !child.emission.emitted_output() {
        return Ok(());
    }
    match child.emission {
        TemplateEmission::NoOutput => Ok(()),
        TemplateEmission::Collection {
            items: OrderedTemplateItems::Folded(items),
            collection_type,
            ..
        } => {
            let mut metadata =
                ConstValueMetadata::resolved(collection_type, span, ValueMode::ImmutableOwned);
            metadata.synthetic_interface_provenance = child.provenance.clone();
            let value =
                publish_eager_ordered(context.const_values, context.string_table, metadata, items)?;
            output.append_insert_value(
                false,
                SlotValue {
                    type_id: collection_type,
                    value,
                    provenance: child.provenance,
                },
            )
        }
        _ => Err(ordered_lane_mismatch()),
    }
}

fn ordered_lane_mismatch() -> TemplateError {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        "TIR fold: ordered membership crossed execution lanes.",
    )
    .into()
}
/// Returns structural string pieces through contextual coercion wrappers.
///
/// WHAT: exposes the module-local piece list that the reducer must append without asking the
/// scalar string-coercion helper to render unresolved anchors.
/// WHY: structural strings and scalar values share the language-level `String` type, but only the
/// TIR reducer owns ordered template output and can preserve anchor boundaries.
fn structural_string_pieces<'constants>(
    expression: ExprId,
    expressions: &mut AstExpressionBuilder,
    constants: &'constants ConstValueStore,
) -> Result<Option<&'constants [ConstStringPiece]>, TemplateError> {
    let view = expressions.view(expression)?;
    match view.operation() {
        ExpressionOperationView::Constant(id) => match constants.payload(id) {
            Some(ConstValuePayload::String(value)) => match value {
                ConstStringValue::Pieces(pieces) => Ok(Some(pieces.as_slice())),
                ConstStringValue::Text(_) => Ok(None),
            },
            Some(ConstValuePayload::Coerced(inner)) => {
                let inner = *inner;
                let metadata = constants.metadata(inner).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR fold: coerced string constant is missing const metadata.",
                    )
                })?;
                let (span, mode) = (view.span(), view.value_mode());
                let narrowed = expressions.constant(inner, metadata.type_id, span, mode)?;
                // Cost: one scratch constant per coercion layer on this niche path only.
                structural_string_pieces(narrowed.id(), expressions, constants)
            }
            _ => Ok(None),
        },
        ExpressionOperationView::Coerce { value, .. } => {
            let inner = value.id();
            structural_string_pieces(inner, expressions, constants)
        }
        _ => Ok(None),
    }
}

/// Reads a nested AST template's kind from its authoritative TIR entry.
fn nested_template_kind<'store>(
    tir_reference: &TemplateTirReference,
    store: &'store TemplateIrStore,
) -> Result<&'store TemplateType, TemplateError> {
    store
        .get_template(tir_reference.root)
        .map(|template_ir| &template_ir.kind)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TIR fold: nested template kind for {} was not found in the module store.",
                    tir_reference.root
                ),
            )
            .into()
        })
}

/// Finds a nested template reference wrapped by contextual coercion nodes.
fn nested_template_reference(
    expression: ExprId,
    fold_context: &TirFoldContext<'_>,
) -> Result<Option<TemplateTirReference>, TemplateError> {
    let view = fold_context.expression_builder.view(expression)?;
    let inner = match view.operation() {
        ExpressionOperationView::Template(template) => return Ok(Some(template.tir_reference)),
        ExpressionOperationView::Coerce { value, .. } => value.id(),
        _ => return Ok(None),
    };
    nested_template_reference(inner, fold_context)
}

pub(super) fn expression_provenance(
    expression: ExpressionView<'_>,
) -> &SyntheticInterfaceProvenance {
    static EMPTY: SyntheticInterfaceProvenance = SyntheticInterfaceProvenance::empty();
    expression
        .occurrence_facts()
        .map_or(&EMPTY, |facts| &facts.provenance)
}

/// Folds one control node. A stored insert keeps what its control selected apart, so a
/// receiver can still refuse a controlled supply.
fn fold_insert_control(
    output_state: &mut FoldOutputState,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
    fold: impl FnOnce(&mut FoldOutputState, &mut TirFoldContext<'_>) -> FoldStep<()>,
) -> FoldStep<()> {
    if fold_input.insert_operands.is_none() {
        return fold(output_state, fold_context);
    }
    let mut controlled = FoldOutputState::bounded(0, fold_context, fold_input);
    fold(&mut controlled, fold_context)?;
    let body = build_emission_from_buffer(controlled, 0, fold_context);
    Ok(output_state.append_insert_control(body, fold_context.string_table)?)
}

/// Carries the completed loop output through a child reference so nested
/// `AggregateOutput` markers can insert it without folding the loop again.
fn fold_child_template_with_insertion(
    insertion: FoldInsertion<'_>,
    fold_context: &mut TirFoldContext<'_>,
    child_fold_input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<TemplateFoldResult> {
    let child_template = child_fold_input.view.root_template()?;
    reject_slot_insert_template(&child_template.kind)?;

    if child_template.runtime_slot_plan.is_some() {
        return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
            "TIR insertion fold: a runtime child slot plan reached the fold reducer without a foldable preparation proof.",
        )
        .into());
    }

    if child_template.output.is_ordered() {
        return fold_tir_template_with_view(fold_context, child_fold_input, Some(insertion));
    }
    fold_tir_node(
        child_template.root,
        fold_context,
        child_fold_input,
        insertion,
    )
}

fn fold_template_reference(
    reference: &TemplateTirReference,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<TemplateFoldResult> {
    if !reference.phase.is_at_least(TemplateTirPhase::Composed) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "TIR fold: nested template {} at phase {} has not reached Composed.",
                reference.root, reference.phase
            ),
        )
        .into());
    }
    let view = fold_input.view.nested_template_value(*reference)?;
    fold_exact_view(&fold_input.with_view(&view), fold_context)
}

/// Parsed structural children do not yet activate the referenced overlays.
fn fold_child_view(
    fold_context: &mut TirFoldContext<'_>,
    input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<TemplateFoldResult> {
    if input.view.phase().is_at_least(TemplateTirPhase::Composed) {
        fold_exact_view(input, fold_context)
    } else {
        fold_tir_template_with_view(fold_context, input, None)
    }
}

/// A read of an open slot loop's binding, kept with its field chain and any coercion its
/// position applies.
fn projected_loop_read(
    expression: ExprId,
    ordered_role: Option<OrderedContributionRole>,
    fold_context: &TirFoldContext<'_>,
) -> Result<Option<FoldedConstTemplatePiece>, TemplateError> {
    let view = fold_context.expression_builder.view(expression)?;
    let Some(read) = binding_projection(view)? else {
        return Ok(None);
    };
    let binding = fold_context
        .bindings
        .iter()
        .rev()
        .find(|binding| binding.path == read.subject);
    Ok(match binding.map(|binding| &binding.value) {
        Some(TemplateBindingValue::LoopItem { level, .. }) => {
            Some(FoldedConstTemplatePiece::LoopItem {
                role: ordered_role,
                read: read.at(*level),
            })
        }
        // The index is a scalar, so it never has a field chain.
        Some(TemplateBindingValue::LoopIndex { level, .. }) => {
            Some(FoldedConstTemplatePiece::LoopIndex {
                role: ordered_role,
                level: *level,
                coerced: read.coerced,
            })
        }
        _ => None,
    })
}

pub(super) fn fold_slot_loop_source(
    source: TemplateIrNodeId,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<TemplateFoldResult> {
    let node = fold_input.view.effective_node(source)?;
    let TemplateIrNodeKind::ChildTemplate { reference } = &node.kind else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "TIR fold: slot-loop source was not a child template.",
        )
        .into());
    };
    let child_view = fold_input.view.structural_child(*reference)?;
    fold_child_view(fold_context, &fold_input.with_view(&child_view))
}

fn fold_resolved_slot_source(
    source: TemplateIrId,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
) -> FoldStep<TemplateFoldResult> {
    let parent_view = fold_input.view;
    let source_view = parent_view.resolved_slot_source(source)?;
    fold_child_view(fold_context, &fold_input.with_view(&source_view))
}

/// Packages one completed output state as its fold emission.
pub(super) fn build_emission_from_buffer(
    mut output_state: FoldOutputState,
    estimated_bytes: usize,
    fold_context: &mut TirFoldContext<'_>,
) -> TemplateFoldResult {
    if let Some(reason) = output_state.refusal.take() {
        return TemplateFoldResult::with_projection(
            TemplateEmission::NoOutput,
            output_state.provenance,
            output_state.projection_pieces,
        )
        .with_refusal(Some(reason));
    }
    if let Some(ordered) = output_state.ordered.take() {
        return TemplateFoldResult::with_projection(
            TemplateEmission::Collection {
                items: ordered.items,
                collection_type: ordered.collection_type,
                element_type: ordered.element_type,
                emitted_output: output_state.emitted_output,
            },
            output_state.provenance,
            output_state.projection_pieces,
        );
    }
    if !output_state.emitted_output {
        return TemplateFoldResult::with_projection(
            TemplateEmission::NoOutput,
            output_state.provenance,
            output_state.projection_pieces,
        );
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

    TemplateFoldResult::with_projection(
        TemplateEmission::Output(output),
        provenance,
        projection_pieces,
    )
}
// -------------------------
//  Internal diagnostics
// -------------------------

fn missing_template_diagnostic(template_id: TemplateIrId) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!(
            "TIR fold referenced template {} that is not present in the store.",
            template_id
        ),
    )
}

pub(super) fn missing_node_diagnostic(node_id: TemplateIrNodeId) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!(
            "TIR fold referenced node {} that is not present in the store.",
            node_id
        ),
    )
}

#[cfg(test)]
#[path = "tests/reducer_tests.rs"]
mod reducer_tests;
