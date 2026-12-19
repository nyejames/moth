//! Parser-facing TIR construction owner.
//!
//! Intake keeps the authored children and their receiving evidence together.
//! Completion assigns the output and installs retained operand roles.
//! `finish` consumes this draft and publishes a `TemplateTirReference`.
//! Unresolved receivers stay with intake and never become a TIR output.

use std::cell::RefCell;
use std::rc::Rc;

use super::slot_layout::{IntakeRoot, IntakeRootEntry};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::LoopBindings;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::{AstExpressionBuilder, ExprId};
use crate::compiler_frontend::ast::expressions::parse_expression_input::OrderedLiteralContext;
use crate::compiler_frontend::ast::numeric_construction::NumericPolicy;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredArmPattern, DeferredNumericExpression, DeferredRangeHeader, NumericBindingId,
    NumericConstructionDomainId, NumericFamily, StatementExpression,
};
use crate::compiler_frontend::ast::numeric_known_shape::KnownShapeId;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::{
    SlotDeclaration, SlotKey, Style, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::tir::HeadReceiver;
use crate::compiler_frontend::ast::templates::tir::construction_output::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::ids::{TemplateIrId, TemplateIrNodeId};
use crate::compiler_frontend::ast::templates::tir::node::{
    RetainedNumericIntakeRole, TemplateBranchSelectorKind, TemplateIr, TemplateIrNode,
    TemplateIrNodeKind, TemplateLoopHeaderExpressionSites, TirSlotLoopSource, TirSlotPlaceholder,
};
use crate::compiler_frontend::ast::templates::tir::numeric_intake::{
    NumericTemplateIntakePosition, RangeOperandSlot,
};
use crate::compiler_frontend::ast::templates::tir::overlays::TemplateViewContext;
use crate::compiler_frontend::ast::templates::tir::refs::{
    TemplateTirChildReference, TemplateTirReference, TemplateWrapperReference,
};
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::ast::templates::tir::summary::summarize_existing_root;
use crate::compiler_frontend::ast::templates::tir::view::TemplateTirPhase;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::{SourceSpan, SourceSpanCover};
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;

#[derive(Clone, Copy, Debug)]
pub(crate) enum ContributionEvidence {
    Ready(TypeId),
    Retained {
        element_shape: KnownShapeId,
        exact_type: Option<TypeId>,
        weak: Option<NumericFamily>,
        needs_replay: bool,
    },
    Empty,
}

impl ContributionEvidence {
    pub(crate) fn known_result_type(self) -> Option<TypeId> {
        match self {
            Self::Ready(type_id) => Some(type_id),
            Self::Retained { exact_type, .. } => exact_type,
            Self::Empty => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ConstructionContribution {
    pub(crate) node: TemplateIrNodeId,
    pub(crate) position: super::ContributionPosition,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) evidence: ContributionEvidence,
}

/// Parser-local owner for in-progress TIR emission.
#[derive(Debug)]
pub(crate) struct TemplateConstructionContext {
    store: Rc<RefCell<TemplateIrStore>>,
    children: Vec<TemplateIrNodeId>,
    head_node_count: u32,
    pub(in crate::compiler_frontend::ast::templates) head_receiver: Option<HeadReceiver>,

    pub(in crate::compiler_frontend::ast::templates) pending_declarations:
        Option<super::super::template_head_parser::PendingDeclarations>,
    /// An enclosing head's earlier edges apply only if this operand exposes
    /// a receiver. Propagate this obligation through surviving body slots.
    pub(in crate::compiler_frontend::ast::templates) head_declarations:
        Option<super::super::template_head_parser::HeadDeclarations>,
    pub(in crate::compiler_frontend::ast::templates) has_head_insert: bool,
    /// Intake evidence for an unresolved head operand. Only the completed
    /// schema decides which slots survive a nested application.
    pub(in crate::compiler_frontend::ast::templates) declares_receiver: bool,
    /// Only a conditional operand inside another head needs the interface
    /// before its declaration queue can run. Keep node identities, not a
    /// second schema or a copy of the receiver's consumed placeholders.
    intake_slots: Vec<IntakeRootEntry<Option<ConstructionOutput>>>,
    pub(in crate::compiler_frontend::ast::templates) is_slot_insert_head: bool,
    pub(in crate::compiler_frontend::ast::templates) single_expression_child: bool,
    control_flow_node_id: Option<TemplateIrNodeId>,
    span: Option<SourceSpan>,
    /// Every retained position resumes with the enclosing control's policy.
    policy: NumericPolicy,
    /// Unresolved output is local to construction, never a completed TIR contract.
    output: Option<ConstructionOutput>,
    /// A nested application may forward a slot or consume it. Do not commit
    /// this member type until projection has settled the enclosing role.
    pub(in crate::compiler_frontend::ast::templates) pending_member: Option<ConstructionOutput>,
    pub(in crate::compiler_frontend::ast::templates) enclosing_output: Option<ConstructionOutput>,
    pub(in crate::compiler_frontend::ast::templates) inherited_slot_output:
        Option<ConstructionOutput>,
    pub(in crate::compiler_frontend::ast::templates) inherited_slot_intake:
        Option<super::SlotIntakeCursor>,
    pub(in crate::compiler_frontend::ast::templates) carrier_insert: Option<(
        super::StructuralInsertOperand,
        Option<super::SlotIntakeCursor>,
    )>,
    pub(in crate::compiler_frontend::ast::templates) contributions: Vec<ConstructionContribution>,
    pub(in crate::compiler_frontend::ast::templates) inferred_element:
        Option<(TypeId, Option<SourceSpan>)>,
    pub(in crate::compiler_frontend::ast::templates) weak_numeric_family: Option<NumericFamily>,
    // Decorators belong to the sequence that authored the interpolations, even
    // when its evidence is merged into an enclosing construction.
    pub(in crate::compiler_frontend::ast::templates) decorate_interpolations: bool,
    pub(in crate::compiler_frontend::ast::templates) pending_control_bodies:
        Vec<(TemplateIrNodeId, bool)>,
    pub(in crate::compiler_frontend::ast::templates) inferred_structural_children:
        Vec<InferredStructuralChild>,
    pub(in crate::compiler_frontend::ast::templates) first_spread_witness: Option<SourceSpan>,
    spread_hint: Option<ConstructionOutput>,
    pub(in crate::compiler_frontend::ast::templates) classified_head:
        Option<super::construction_output::TemplateHeadForm>,
    pub(in crate::compiler_frontend::ast::templates) ordered_spread_receiver:
        Option<OrderedLiteralContext>,
    pub(in crate::compiler_frontend::ast::templates) text_body_interpolation: bool,
    pub(in crate::compiler_frontend::ast::templates) retain_body_operand: bool,
    pub(in crate::compiler_frontend::ast::templates) retain_text_slot_operands: bool,
    pub(in crate::compiler_frontend::ast::templates) raw_body_text: bool,
    pub(in crate::compiler_frontend::ast::templates) unrouted_head_scalar:
        Option<(TypeId, Option<SourceSpan>)>,
}

#[derive(Debug)]
pub(in crate::compiler_frontend::ast::templates) struct InferredStructuralChild {
    pub(in crate::compiler_frontend::ast::templates) root: TemplateIrNodeId,
    pub(in crate::compiler_frontend::ast::templates) child: TemplateConstructionContext,
    pub(in crate::compiler_frontend::ast::templates) authored_empty: bool,
    pub(in crate::compiler_frontend::ast::templates) is_guard: bool,
    pub(in crate::compiler_frontend::ast::templates) boundary_style: Option<Style>,
}

impl TemplateConstructionContext {
    pub(crate) fn new(store: Rc<RefCell<TemplateIrStore>>, span: Option<SourceSpan>) -> Self {
        Self {
            store,
            children: Vec::new(),
            is_slot_insert_head: false,
            head_node_count: 0,
            head_receiver: None,
            pending_declarations: None,
            head_declarations: None,
            has_head_insert: false,
            declares_receiver: false,
            intake_slots: Vec::new(),
            single_expression_child: false,
            control_flow_node_id: None,
            span,
            policy: NumericPolicy::default(),
            output: None,
            pending_member: None,
            enclosing_output: None,
            inherited_slot_output: None,
            inherited_slot_intake: None,
            carrier_insert: None,
            contributions: Vec::new(),
            inferred_element: None,
            weak_numeric_family: None,
            decorate_interpolations: false,
            pending_control_bodies: Vec::new(),
            inferred_structural_children: Vec::new(),
            first_spread_witness: None,
            spread_hint: None,
            classified_head: None,
            ordered_spread_receiver: None,
            text_body_interpolation: false,
            retain_body_operand: false,
            retain_text_slot_operands: false,
            raw_body_text: false,
            unrouted_head_scalar: None,
        }
    }

    /// A preceding open receiver routes subsequent head operands into its loose text slots.
    pub(in crate::compiler_frontend::ast::templates) fn head_routes_to_text_slot(&self) -> bool {
        self.head_receiver.is_some()
    }

    pub(crate) fn with_numeric_policy(mut self, policy: NumericPolicy) -> Self {
        self.policy = policy;
        self
    }

    pub(crate) fn set_output(&mut self, output: ConstructionOutput) {
        if self.output.is_none()
            && output.is_ordered()
            && !self.raw_body_text
            && !self.children.is_empty()
        {
            let store = self.store.borrow();
            self.children.retain(|child| {
                !matches!(
                    store.get_node(*child).map(|node| &node.kind),
                    Some(TemplateIrNodeKind::Text {
                        origin: TemplateSegmentOrigin::Body,
                        ..
                    })
                )
            });
        }
        self.output = Some(output);
    }

    /// A structural body is not a nested value. Keep its sequence in parser
    /// intake until the common receiving contract has been resolved.
    pub(in crate::compiler_frontend::ast::templates) fn take_control_body(
        &mut self,
    ) -> TemplateIrNodeId {
        let root = self.store.borrow_mut().push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: std::mem::take(&mut self.children),
            },
            self.span,
        ));
        if self.output.is_none() || self.is_ordered() && self.decorate_interpolations {
            self.pending_control_bodies
                .push((root, self.decorate_interpolations));
        }
        root
    }

    pub(in crate::compiler_frontend::ast::templates) fn append_inferred_structural_child(
        &mut self,
        guard: Option<SlotKey>,
        child: Self,
        authored_empty: bool,
        boundary_style: Option<Style>,
    ) {
        let root = self.store.borrow_mut().push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: Vec::new(),
            },
            child.span,
        ));
        if let Some(key) = guard {
            self.push_supplied_guard(key, root, child.span);
        } else {
            self.children.push(root);
            self.record_loose_argument();
        }
        self.inferred_structural_children
            .push(InferredStructuralChild {
                root,
                child,
                authored_empty,
                is_guard: guard.is_some(),
                boundary_style,
            });
    }

    pub(in crate::compiler_frontend::ast::templates) fn install_inferred_structural_child(
        mut self,
        root: TemplateIrNodeId,
        output: ConstructionOutput,
    ) -> Result<(), InfrastructureFailure> {
        let children = match self.control_flow_node_id {
            Some(control) if output.is_text() => vec![control],
            _ => std::mem::take(&mut self.children),
        };
        self.store.borrow_mut().node_mut(root)?.kind = TemplateIrNodeKind::Sequence { children };
        Ok(())
    }

    /// Keep a shared control as one child for positional routing or decoration.
    pub(in crate::compiler_frontend::ast::templates) fn retain_inferred_control_boundary(
        &self,
        root: TemplateIrNodeId,
        output: ConstructionOutput,
        style: Style,
    ) -> Result<(), InfrastructureFailure> {
        let mut store = self.store.borrow_mut();
        let node = store.node_mut(root)?;
        let TemplateIrNodeKind::Sequence { children } = &mut node.kind else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Inferred control lost its authored body.",
            ));
        };
        let span = node.span;
        let body = TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: std::mem::take(children),
            },
            span,
        );
        let body = store.push_node(body);
        let mut wrapper = Self::interpolation_child(&mut store, body, output, span, style)?;
        wrapper.inherits_slot_contract = true;
        *store.node_mut(root)? = wrapper;
        Ok(())
    }

    /// Keep the guard's existing root ID and move in the formatter's new child list.
    pub(in crate::compiler_frontend::ast::templates) fn install_formatted_inferred_body(
        &self,
        root: TemplateIrNodeId,
        formatted: TemplateIrNodeId,
    ) -> Result<(), InfrastructureFailure> {
        if root != formatted {
            let mut store = self.store.borrow_mut();
            let TemplateIrNodeKind::Sequence { children } = &mut store.node_mut(formatted)?.kind
            else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "A formatted inferred body did not retain its sequence root.",
                ));
            };
            let children = std::mem::take(children);
            store.node_mut(root)?.kind = TemplateIrNodeKind::Sequence { children };
        }
        Ok(())
    }

    pub(in crate::compiler_frontend::ast::templates) fn finish_inferred_bodies(
        &mut self,
        output: ConstructionOutput,
    ) -> Result<(), InfrastructureFailure> {
        let mut store = self.store.borrow_mut();
        if self.decorate_interpolations {
            Self::wrap_body_interpolations(&mut store, &mut self.children, output)?;
        }
        for (root, decorate) in std::mem::take(&mut self.pending_control_bodies) {
            let TemplateIrNodeKind::Sequence { children } = &mut store.node_mut(root)?.kind else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "inferred control body has no sequence",
                ));
            };
            let mut children = std::mem::take(children);
            if output.is_ordered() && !self.raw_body_text {
                children.retain(|child| {
                    !matches!(
                        store.get_node(*child).map(|node| &node.kind),
                        Some(TemplateIrNodeKind::Text {
                            origin: TemplateSegmentOrigin::Body,
                            ..
                        })
                    )
                });
            }
            if decorate {
                Self::wrap_body_interpolations(&mut store, &mut children, output)?;
            }
            store.node_mut(root)?.kind = TemplateIrNodeKind::Sequence { children };
        }
        Ok(())
    }

    pub(crate) fn output(&self) -> Option<ConstructionOutput> {
        self.output
    }

    pub(crate) fn is_ordered(&self) -> bool {
        self.output.is_some_and(ConstructionOutput::is_ordered)
    }

    pub(in crate::compiler_frontend::ast::templates) fn receiver_site(
        &self,
    ) -> Option<SourceSpanCover> {
        self.head_receiver.as_ref().map(|receiver| receiver.span)
    }

    pub(in crate::compiler_frontend::ast::templates) fn pending_receiver(
        &self,
    ) -> Option<(usize, KnownShapeId)> {
        self.head_receiver.as_ref()?.pending_boundary()
    }

    /// Even a typed outer result must keep a numeric head's arguments structural
    /// until the declared slots have their concrete receiving types.
    pub(in crate::compiler_frontend::ast::templates) fn retains_contributions(&self) -> bool {
        self.output.is_none()
            || self.pending_receiver().is_some()
            || self.pending_payload_shape().is_some()
    }

    pub(crate) fn slot_intake(&self) -> Option<&super::SlotIntakeCursor> {
        self.head_receiver
            .as_ref()
            .map(|receiver| &receiver.intake)
            .or(self.inherited_slot_intake.as_ref())
    }

    fn insert_intake(&self) -> Option<&super::SlotIntakeCursor> {
        match &self.carrier_insert {
            Some((_, cursor)) => cursor.as_ref(),
            None => self.slot_intake(),
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn keeps_insert_slots(
        &self,
        key: SlotKey,
    ) -> bool {
        self.insert_intake()
            .is_some_and(|cursor| cursor.consumes_named(key))
    }

    pub(in crate::compiler_frontend::ast::templates) fn pending_payload_shape(
        &self,
    ) -> Option<KnownShapeId> {
        // A fresh body child borrows the argument just as an insert does.
        // Forwarding slots and receiving a type are independent obligations.
        if self.head_receiver.is_some() {
            return None;
        }
        self.inherited_slot_intake
            .as_ref()?
            .pending_argument(super::SlotContributionPart::Separate)
    }

    pub(in crate::compiler_frontend::ast::templates) fn slot_argument(
        &self,
        part: super::SlotContributionPart,
    ) -> Option<super::RoutedSlotArgument> {
        self.slot_intake()?.argument(part)
    }

    // Only the immediate receiver can discard a payload. In particular, the
    // owning loop borrows the aggregate contract but keeps its own body slots.
    fn keeps_slots(&self, part: super::SlotContributionPart) -> bool {
        self.head_receiver
            .as_ref()
            .is_none_or(|receiver| receiver.intake.keeps_loose_slots(part))
    }

    pub(crate) fn child_declarations(
        &self,
    ) -> Option<super::super::template_head_parser::HeadDeclarations> {
        if self.pending_member.is_some() {
            // A descendant can expose slots, but cannot settle this draft.
            let mut prefix = super::super::template_head_parser::HeadDeclarations::for_head(self)?;
            prefix.carries_slots = false;
            return Some(prefix);
        }
        self.head_declarations
            .as_ref()
            .map(|prefix| prefix.through_body(self))
    }

    pub(crate) fn interpolation_expected_type(
        &self,
        environment: &TypeEnvironment,
    ) -> ExpectedType {
        self.slot_argument(super::SlotContributionPart::Separate)
            .map(super::RoutedSlotArgument::output)
            .or(self.output)
            .map_or(ExpectedType::Infer, |output| {
                output.interpolation_expected_type(environment)
            })
    }

    pub(crate) fn output_is_committed(&self) -> bool {
        self.output.is_some()
    }
    pub(crate) fn span(&self) -> Option<SourceSpan> {
        self.span
    }

    /// A separately typed contribution establishes the immediate element type, not a deeper shape.
    pub(in crate::compiler_frontend::ast::templates) fn add_element_evidence(
        &mut self,
        element: TypeId,
        span: Option<SourceSpan>,
    ) -> Result<(), TemplateError> {
        use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
        use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
        use crate::compiler_frontend::compiler_messages::{
            InvalidTemplateStructureReason, OrderedConstructionRestriction,
        };
        if let Some((prior, prior_span)) = self.inferred_element {
            if prior != element {
                return Err(templates::invalid_template_structure(
                    InvalidTemplateStructureReason::OrderedConstruction {
                        restriction: OrderedConstructionRestriction::ConflictingEvidence,
                    },
                    span,
                )
                .with_label(prior_span, Some(LabelDraftMessage::EarlierTemplateHeadItem))
                .into());
            }
        } else {
            self.inferred_element = Some((element, span));
        }
        Ok(())
    }

    pub(in crate::compiler_frontend::ast::templates) fn record_contribution(
        &mut self,
        node: TemplateIrNodeId,
        position: super::ContributionPosition,
        span: Option<SourceSpan>,
        evidence: ContributionEvidence,
    ) {
        self.contributions.push(ConstructionContribution {
            node,
            position,
            span,
            evidence,
        });
    }

    /// Spreads provide a literal parse hint, not the published construction receiver.
    pub(in crate::compiler_frontend::ast::templates) fn note_spread(
        &mut self,
        span: SourceSpan,
        type_id: Option<TypeId>,
        environment: &mut TypeEnvironment,
    ) {
        self.first_spread_witness.get_or_insert(span);
        if self.spread_hint.is_none()
            && let Some(element_type) =
                type_id.and_then(|type_id| environment.collection_element_type(type_id))
        {
            self.spread_hint = Some(ConstructionOutput::from_inferred_element(
                element_type,
                environment,
            ));
        }
    }

    pub(crate) fn output_hint(&self) -> Option<ConstructionOutput> {
        self.output.or(self.spread_hint)
    }

    pub(crate) fn store(&self) -> std::cell::Ref<'_, TemplateIrStore> {
        self.store.borrow()
    }

    pub(crate) fn store_handle(&self) -> Rc<RefCell<TemplateIrStore>> {
        Rc::clone(&self.store)
    }

    /// Read a draft in authored order without consuming any body-root intake.
    pub(in crate::compiler_frontend::ast::templates) fn visit_authored_operand_fragments(
        &self,
        scope: &ScopeContext,
        expressions: &AstExpressionBuilder,
        retained_positions: &mut Vec<TemplateIrNodeId>,
        visit: &mut dyn FnMut(&[ExpressionRpnItem]) -> Result<(), InfrastructureFailure>,
    ) -> Result<(), InfrastructureFailure> {
        use super::expression_overlays::visit_loop_header_expression_sites;
        use super::expression_sites::{TemplatePayload, walk_tir_view_failure_payloads};
        use super::view::TirView;
        use crate::compiler_frontend::ast::numeric_construction::NumericConstructionState;
        use rustc_hash::FxHashMap;

        struct Walk<'a> {
            store: &'a TemplateIrStore,
            expressions: &'a AstExpressionBuilder,
            numeric: &'a NumericConstructionState,
            controls: FxHashMap<TemplateIrNodeId, &'a [TemplateIrNodeId]>,
            contributions: std::iter::Peekable<std::slice::Iter<'a, ConstructionContribution>>,
            retained_positions: &'a mut Vec<TemplateIrNodeId>,
            visit: &'a mut dyn FnMut(&[ExpressionRpnItem]) -> Result<(), InfrastructureFailure>,
        }
        impl Walk<'_> {
            fn expression(&mut self, expression: ExprId) -> Result<(), InfrastructureFailure> {
                use crate::compiler_frontend::ast::expressions::expression_store::ExpressionOperationView;
                if let ExpressionOperationView::Template(template) =
                    self.expressions.view(expression)?.operation()
                {
                    let reference = template.tir_reference;
                    let view = TirView::new(
                        self.store,
                        reference.root,
                        reference.phase,
                        reference.context,
                    )?;
                    self.template_view(&view)
                } else {
                    (self.visit)(&[ExpressionRpnItem::Operand(expression)])
                }
            }
            fn template_view(&mut self, view: &TirView<'_>) -> Result<(), InfrastructureFailure> {
                walk_tir_view_failure_payloads(view, self.expressions, &mut |payload| match payload
                {
                    TemplatePayload::Expression(expression) => self.expression(expression.id()),
                    TemplatePayload::Retained(node) => {
                        self.retained_positions.push(node);
                        self.store
                            .visit_retained_operand_fragments(node, self.numeric, self.visit)
                    }
                    TemplatePayload::LoopFailure(_) => Ok(()),
                })
            }
            fn nodes(&mut self, ids: &[TemplateIrNodeId]) -> Result<(), InfrastructureFailure> {
                for &id in ids {
                    self.node(id)?;
                }
                Ok(())
            }

            fn node(&mut self, id: TemplateIrNodeId) -> Result<(), InfrastructureFailure> {
                if let Some(entry) = self.contributions.next_if(|entry| entry.node == id) {
                    if matches!(entry.evidence, ContributionEvidence::Empty) {
                        return Ok(());
                    }
                    return self.payload(entry.node);
                }
                self.payload(id)
            }

            fn payload(&mut self, id: TemplateIrNodeId) -> Result<(), InfrastructureFailure> {
                if let Some(children) = self.controls.get(&id).copied() {
                    return self.nodes(children);
                }
                match &self
                    .store
                    .get_node(id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "typed catch references an absent template operand",
                        )
                    })?
                    .kind
                {
                    TemplateIrNodeKind::Sequence { children } => self.nodes(children),
                    TemplateIrNodeKind::DynamicExpression { expression, .. } => {
                        self.expression(*expression)
                    }
                    TemplateIrNodeKind::SuppliedGuard { body, .. } => self.node(*body),
                    TemplateIrNodeKind::Conditional { selector, body, .. } => {
                        (self.visit)(&[ExpressionRpnItem::Operand(
                            selector.condition_expression(),
                        )])?;
                        self.node(*body)
                    }
                    TemplateIrNodeKind::Loop {
                        header,
                        header_sites,
                        body,
                        aggregate_wrapper,
                        slot_source,
                    } => {
                        visit_loop_header_expression_sites(
                            header,
                            header_sites,
                            |_, expression| (self.visit)(&[ExpressionRpnItem::Operand(expression)]),
                        )?;
                        if let Some(slot_source) = slot_source {
                            self.node(slot_source.source)?;
                        }
                        self.node(*body)?;
                        self.nodes(aggregate_wrapper.as_slice())
                    }
                    kind @ TemplateIrNodeKind::RetainedNumericIntake(_) => {
                        self.retained_positions.push(id);
                        self.store.visit_retained_operand_fragments(
                            id,
                            self.numeric,
                            self.visit,
                        )?;
                        if let Some((body, aggregate)) = kind.control_roots() {
                            self.node(body)?;
                            self.nodes(aggregate.as_slice())?;
                        }
                        Ok(())
                    }
                    TemplateIrNodeKind::ChildTemplate { reference, .. } => {
                        let view = TirView::new(
                            self.store,
                            reference.root,
                            reference.phase,
                            reference.context,
                        )?;
                        self.template_view(&view)
                    }
                    _ => Ok(()),
                }
            }
        }
        let mut walk = Walk {
            store: &self.store(),
            expressions,
            numeric: &scope.numeric_state(),
            controls: self
                .inferred_structural_children
                .iter()
                .map(|entry| (entry.root, entry.child.root_children()))
                .collect(),
            contributions: self.contributions.iter().peekable(),
            retained_positions,
            visit,
        };
        walk.nodes(self.root_children())?;
        if walk.contributions.peek().is_some() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "typed catch did not reach every authored template contribution",
            ));
        }
        Ok(())
    }

    pub(crate) fn root_children(&self) -> &[TemplateIrNodeId] {
        &self.children
    }

    /// Parser-recorded control-flow owner, if this template recorded one.
    pub(crate) fn control_flow_node_id(&self) -> Option<TemplateIrNodeId> {
        self.control_flow_node_id
    }

    // -------------------------
    //  Recording — text
    // -------------------------

    pub(crate) fn record_text(
        &mut self,
        text: StringId,
        byte_len: usize,
        span: Option<SourceSpan>,
    ) {
        self.record_text_segment(text, byte_len, TemplateSegmentOrigin::Body, span);
    }

    pub(crate) fn record_head_text(
        &mut self,
        text: StringId,
        byte_len: usize,
        span: Option<SourceSpan>,
    ) {
        self.record_text_segment(text, byte_len, TemplateSegmentOrigin::Head, span);
        self.record_loose_argument();
    }

    fn record_text_segment(
        &mut self,
        text: StringId,
        byte_len: usize,
        origin: TemplateSegmentOrigin,
        span: Option<SourceSpan>,
    ) {
        let node_id = {
            let mut store = self.store.borrow_mut();
            store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::Text {
                    text,
                    byte_len,
                    origin,
                },
                span,
            ))
        };

        self.children.push(node_id);
        self.note_head_origin(origin);
    }

    // -------------------------
    //  Recording — expressions
    // -------------------------

    fn reserve_operand(
        &mut self,
        origin: TemplateSegmentOrigin,
        span: Option<SourceSpan>,
        spread: bool,
    ) -> TemplateIrNodeId {
        let mut node = TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: Vec::new(),
            },
            span,
        );
        node.authored_spread = spread;
        node.ordinary_head_item =
            origin == TemplateSegmentOrigin::Head && self.slot_intake().is_none();
        let node = self.store.borrow_mut().push_node(node);
        self.children.push(node);
        self.note_head_origin(origin);
        self.record_loose_argument();
        node
    }

    pub(in crate::compiler_frontend::ast::templates) fn retain_operand(
        &mut self,
        source: super::super::template_head_parser::core_directives::RetainedTemplateOperand,
        position: super::ContributionPosition,
        span: SourceSpan,
    ) {
        let origin = if position == super::ContributionPosition::Body {
            TemplateSegmentOrigin::Body
        } else {
            TemplateSegmentOrigin::Head
        };
        let node = self.reserve_operand(
            origin,
            Some(span),
            position == super::ContributionPosition::Spread,
        );
        self.pending_declarations
            .get_or_insert_default()
            .retain_operand(node, position, self.first_spread_witness, source);
    }

    pub(in crate::compiler_frontend::ast::templates) fn record_unresolved_empty_child(
        &mut self,
        origin: TemplateSegmentOrigin,
        span: Option<SourceSpan>,
    ) {
        let node = self.reserve_operand(origin, span, false);
        self.record_contribution(
            node,
            match origin {
                TemplateSegmentOrigin::Head => super::ContributionPosition::Head,
                TemplateSegmentOrigin::Body => super::ContributionPosition::Body,
            },
            span,
            ContributionEvidence::Empty,
        );
    }

    pub(crate) fn record_head_dynamic_expression(
        &mut self,
        expression: ExprId,
        span: Option<SourceSpan>,
    ) -> TemplateIrNodeId {
        self.record_dynamic_expression(
            expression,
            TemplateSegmentOrigin::Head,
            self.is_ordered()
                .then_some(OrderedContributionRole::StoreOne),
            span,
            false,
        )
    }

    pub(crate) fn record_dynamic_expression(
        &mut self,
        expression: ExprId,
        origin: TemplateSegmentOrigin,
        ordered_role: Option<OrderedContributionRole>,
        span: Option<SourceSpan>,
        authored_spread: bool,
    ) -> TemplateIrNodeId {
        let node_id = {
            let mut store = self.store.borrow_mut();
            let site_id = store.next_expression_site_id();
            let mut node = TemplateIrNode::new(
                TemplateIrNodeKind::DynamicExpression {
                    expression,
                    origin,
                    site_id,
                },
                span,
            );
            node.ordered_role = ordered_role;
            node.authored_spread = authored_spread;
            node.ordinary_head_item =
                origin == TemplateSegmentOrigin::Head && self.slot_intake().is_none();
            store.push_node(node)
        };

        self.children.push(node_id);
        self.note_head_origin(origin);
        self.record_loose_argument();

        node_id
    }

    pub(crate) fn mark_head_text_operand(
        &self,
        node: TemplateIrNodeId,
    ) -> Result<(), InfrastructureFailure> {
        self.store.borrow_mut().node_mut(node)?.is_head_text_operand = true;
        Ok(())
    }

    /// Records one retained expression intake as a payload-free TIR position.
    ///
    /// WHAT: appends a `RetainedNumericIntake` node at the authored position, allocates the
    ///       expression site reserved for the completed value, and registers the retained fragment
    ///       with the store under the owning numeric body domain.
    /// WHY: plan N23 forbids selecting a pending value's type from a non-constraining formatting
    ///      consumer, so the position must not hold a typed payload; body-root completion resumes
    ///      the ordinary typed expression intake and installs the completed value here.
    pub(crate) fn record_numeric_expression_intake(
        &mut self,
        domain: NumericConstructionDomainId,
        deferred: DeferredNumericExpression,
        origin: TemplateSegmentOrigin,
        spread_span: Option<SourceSpan>,
        routed_argument: Option<super::RoutedSlotArgument>,
    ) -> Result<TemplateIrNodeId, InfrastructureFailure> {
        let insert = super::super::create_template_node::deferred_operand(&deferred.items)
            .is_some_and(|template| template.forward_slots(self));
        let node_id = {
            let mut store = self.store.borrow_mut();
            let mut node = TemplateIrNode::new(
                store.numeric_expression_kind(
                    origin,
                    self.output,
                    routed_argument,
                    self.first_spread_witness,
                    self.text_body_interpolation,
                ),
                spread_span.or(deferred.span),
            );
            node.authored_spread = spread_span.is_some();
            node.ordinary_head_item =
                origin == TemplateSegmentOrigin::Head && routed_argument.is_none();
            let node_id = store.push_node(node);
            store.register_pending_numeric_template_intake(
                domain,
                NumericTemplateIntakePosition::Expression(node_id),
                deferred,
                self.policy,
            )?;
            node_id
        };

        self.children.push(node_id);
        self.note_head_origin(origin);
        if insert {
            self.has_head_insert |= origin == TemplateSegmentOrigin::Head;
        } else {
            self.record_loose_argument();
        }
        Ok(node_id)
    }

    /// Keep an interpolation as one wrapped child, without changing its operand role.
    pub(crate) fn retain_interpolation_child(
        &mut self,
        expression: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> Result<TemplateIrNodeId, InfrastructureFailure> {
        let child = Self::push_interpolation_child(
            &mut self.store.borrow_mut(),
            expression,
            ConstructionOutput::Text,
            span,
        )?;
        let last = self
            .children
            .last_mut()
            .expect("interpolation just recorded");
        debug_assert_eq!(*last, expression);
        *last = child;
        Ok(child)
    }

    /// After inference, only the completed sequence knows which children are
    /// body interpolations. Layout and control-body moves can change indices.
    fn wrap_body_interpolations(
        store: &mut TemplateIrStore,
        children: &mut [TemplateIrNodeId],
        output: ConstructionOutput,
    ) -> Result<(), InfrastructureFailure> {
        use super::contribution_shape::{
            ContributionShape, contribution_node, interpolation_shape,
        };
        for child in children {
            let node = contribution_node(store, *child)?;
            if let ContributionShape::Child {
                skips_parent_child_wrappers: false,
            } = interpolation_shape(store, *child, node, output.is_text())
            {
                let span = node.span;
                *child = Self::push_interpolation_child(store, *child, output, span)?;
            }
        }
        Ok(())
    }

    fn push_interpolation_child(
        store: &mut TemplateIrStore,
        expression: TemplateIrNodeId,
        output: ConstructionOutput,
        span: Option<SourceSpan>,
    ) -> Result<TemplateIrNodeId, InfrastructureFailure> {
        let child = Self::interpolation_child(store, expression, output, span, Style::default())?;
        Ok(store.push_node(child))
    }

    fn interpolation_child(
        store: &mut TemplateIrStore,
        expression: TemplateIrNodeId,
        output: ConstructionOutput,
        span: Option<SourceSpan>,
        style: Style,
    ) -> Result<TemplateIrNode, InfrastructureFailure> {
        let summary = summarize_existing_root(store, expression)?;
        let mut template = TemplateIr::new(expression, style, TemplateType::String, summary, span);
        template.output = output;
        let root = store.push_template(template);
        let occurrence_id = store.next_child_template_occurrence_id();
        Ok(TemplateIrNode::new(
            TemplateIrNodeKind::ChildTemplate {
                reference: TemplateTirChildReference::new(
                    root,
                    TemplateTirPhase::Parsed,
                    TemplateViewContext::default(),
                ),
                occurrence_id,
            },
            span,
        ))
    }

    // -------------------------
    //  Recording — structure
    // -------------------------

    fn needs_intake_slots(&self) -> bool {
        self.output.is_none()
            || self
                .head_declarations
                .as_ref()
                .is_some_and(|head| !head.carries_slots)
    }

    /// Inspect only direct occurrences. Shared controls and pending template
    /// values reserve empty sequences before their declarations complete.
    pub(in crate::compiler_frontend::ast::templates) fn applies_child_edges(
        &self,
        pending: impl Fn(TemplateIrNodeId) -> bool,
    ) -> Result<bool, InfrastructureFailure> {
        let store = self.store();
        // A same-head control parses its body in a separate context; the
        // interpolation may not have its ordered role until completion.
        let decorate = self.decorate_interpolations
            || self
                .pending_control_bodies
                .iter()
                .any(|(_, decorate)| *decorate);
        for &id in &self.children[self.head_node_count as usize..] {
            if super::wrapper_sets::visit_wrapper_occurrences(
                &store,
                id,
                super::wrapper_sets::WrapperWalk::Intake,
                &mut |id, node| {
                    let shape = match &node.kind {
                        TemplateIrNodeKind::Sequence { .. } => {
                            return Ok(pending(id)
                                || self.inferred_structural_children.iter().any(|entry| {
                                    entry.root == id
                                        && entry
                                            .boundary_style
                                            .as_ref()
                                            .is_some_and(|style| !style.skip_parent_child_wrappers)
                                }));
                        }
                        TemplateIrNodeKind::Slot { placeholder } => {
                            return Ok(placeholder.child_wrapper_set.is_some());
                        }
                        TemplateIrNodeKind::ChildTemplate { .. } => {
                            super::classify_tir_contribution_node(&store, id)?
                        }
                        _ => super::contribution_shape::interpolation_shape(
                            &store, id, node, decorate,
                        ),
                    };
                    Ok(shape.is_child_template_contribution()
                        && !shape.skips_parent_child_wrappers())
                },
            )? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(in crate::compiler_frontend::ast::templates) fn expose_edge_reference(
        &mut self,
        reference: TemplateTirReference,
    ) -> Result<(), InfrastructureFailure> {
        if super::open_receiver_schema(&self.store(), reference)?
            .is_some_and(|schema| !schema.named_slots.is_empty())
        {
            self.expose_source(
                IntakeRoot::Wrapper(TemplateWrapperReference::new(
                    reference.root,
                    reference.phase,
                    reference.context,
                )),
                None,
            );
        }
        Ok(())
    }

    fn expose_slots(&mut self, node: TemplateIrNodeId, part: super::SlotContributionPart) {
        if self.keeps_slots(part) {
            self.expose_source(IntakeRoot::Node(node), self.slot_argument(part));
        }
    }

    fn expose_source(&mut self, root: IntakeRoot, argument: Option<super::RoutedSlotArgument>) {
        self.declares_receiver = true;
        if self.needs_intake_slots() {
            self.intake_slots.push(IntakeRootEntry {
                root,
                target: argument.map(|slot| slot.output()),
            });
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn inherit_slots(&mut self, child: &mut Self) {
        self.declares_receiver |= child.declares_receiver;
        self.intake_slots.append(&mut child.intake_slots);
    }

    pub(in crate::compiler_frontend::ast::templates) fn inherit_child_slots(
        &mut self,
        child: &mut Self,
        guard: Option<SlotKey>,
    ) {
        use super::SlotContributionPart::{Run, Separate};
        if !child.declares_receiver
            || !self.keeps_slots(if guard.is_some() { Run } else { Separate })
        {
            return;
        }
        if let Some(key) = guard
            && !child.intake_slots.is_empty()
        {
            self.intake_slots.push(IntakeRootEntry {
                root: IntakeRoot::EnterGuard(key),
                target: None,
            });
            self.inherit_slots(child);
            self.intake_slots.push(IntakeRootEntry {
                root: IntakeRoot::LeaveGuard,
                target: None,
            });
        } else {
            self.inherit_slots(child);
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn project_slots(&mut self) {
        if let Some(receiver) = &mut self.head_receiver
            && !self.intake_slots.is_empty()
        {
            receiver.project_slots(&mut self.intake_slots);
            self.declares_receiver = !self.intake_slots.is_empty();
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn record_insert_key(&mut self, key: SlotKey) {
        if let Some(receiver) = &mut self.head_receiver {
            receiver.record_fill(key, self.intake_slots.len());
        }
    }

    /// A shared control inherits its eventual receiver. An independently
    /// typed child instead keeps its own output across the parent boundary.
    pub(in crate::compiler_frontend::ast::templates) fn bind_slot_output(
        &mut self,
        output: ConstructionOutput,
    ) {
        for entry in &mut self.intake_slots {
            entry.target.get_or_insert(output);
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn pending_schema(
        &self,
    ) -> Result<Option<super::TirSlotSchema<Option<ConstructionOutput>>>, InfrastructureFailure>
    {
        if self.intake_slots.is_empty() || self.is_slot_insert_head || self.carrier_insert.is_some()
        {
            return Ok(None);
        }
        let schema = super::slot_layout::collect_intake_schema(
            &self.store(),
            self.intake_slots.iter().copied(),
        )?;
        Ok(schema.has_any_slots().then_some(schema))
    }

    pub(in crate::compiler_frontend::ast::templates) fn intake_schema(
        &self,
        output: ConstructionOutput,
    ) -> Result<Option<super::TirSlotSchema>, InfrastructureFailure> {
        if self.intake_slots.is_empty() {
            return Ok(None);
        }
        let schema = super::slot_layout::collect_intake_schema(
            &self.store(),
            self.intake_slots.iter().map(|entry| IntakeRootEntry {
                root: entry.root,
                target: entry.target.unwrap_or(output),
            }),
        )?;
        Ok(schema.has_any_slots().then_some(schema))
    }

    pub(in crate::compiler_frontend::ast::templates) fn waits_for_head(&self) -> bool {
        self.head_declarations
            .as_ref()
            .is_some_and(|head| !(head.carries_slots && self.declares_receiver))
            && self
                .pending_declarations
                .as_ref()
                .is_some_and(|queue| queue.has_pending())
    }

    pub(in crate::compiler_frontend::ast::templates) fn retain_child(
        &mut self,
        mut child: Box<super::super::template_body_parser::PendingChild>,
        span: Option<SourceSpan>,
        inherits_slot_contract: bool,
        origin: TemplateSegmentOrigin,
    ) -> TemplateIrNodeId {
        // Reserve the occurrence before taking any later argument. Its stored
        // role and span remain on this node when the child becomes available.
        let mut placeholder = TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: Vec::new(),
            },
            span,
        );
        placeholder.inherits_slot_contract = inherits_slot_contract;
        placeholder.ordinary_head_item = child.is_head_member() && self.slot_intake().is_none();
        let node = self.store.borrow_mut().push_node(placeholder);
        if origin == TemplateSegmentOrigin::Body || child.is_insert() {
            child.finish.forward_slots(self);
        }
        if let TemplateType::Supplied(key) = child.kind() {
            self.push_supplied_guard(*key, node, span);
        } else {
            self.children.push(node);
            self.note_head_origin(origin);
            if child.is_insert() {
                self.has_head_insert |= origin == TemplateSegmentOrigin::Head;
            } else {
                self.record_loose_argument();
            }
        }
        self.pending_declarations
            .get_or_insert_default()
            .retain_child(node, child);
        node
    }

    pub(crate) fn record_child_template(
        &mut self,
        child_reference: &TemplateTirReference,
        origin: TemplateSegmentOrigin,
        span: Option<SourceSpan>,
        inherits_slot_contract: bool,
    ) -> Result<TemplateIrNodeId, TemplateError> {
        let node_id = {
            let mut store = self.store.borrow_mut();
            let kind = store.child_template_kind(child_reference);
            let mut node = TemplateIrNode::new(kind, span);
            node.inherits_slot_contract = inherits_slot_contract;
            store.push_node(node)
        };

        if origin == TemplateSegmentOrigin::Body
            && (!self.declares_receiver || self.needs_intake_slots())
            && self
                .store()
                .completed_slot_schema(child_reference.root, child_reference.context)
                .is_some_and(|schema| schema.has_any_slots())
        {
            self.expose_slots(node_id, super::SlotContributionPart::Separate);
        }
        self.children.push(node_id);
        self.note_head_origin(origin);
        self.record_loose_argument();
        Ok(node_id)
    }

    pub(crate) fn set_ordered_role(
        &mut self,
        node: TemplateIrNodeId,
        role: OrderedContributionRole,
    ) -> Result<(), InfrastructureFailure> {
        self.store.borrow_mut().set_ordered_role(node, role)
    }

    pub(crate) fn record_slot(
        &mut self,
        slot: &SlotDeclaration,
        child_wrappers: &[TemplateWrapperReference],
        skip_parent_child_wrappers: bool,
        span: Option<SourceSpan>,
    ) -> TemplateIrNodeId {
        let node_id = {
            let mut store = self.store.borrow_mut();
            let child_wrapper_set = (!child_wrappers.is_empty())
                .then(|| store.push_or_reuse_wrapper_set(child_wrappers));
            let placeholder = TirSlotPlaceholder::with_wrapper_sets(
                slot.key,
                store.next_slot_occurrence_id(),
                slot.default,
                None,
                child_wrapper_set,
                skip_parent_child_wrappers,
            );
            store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::Slot { placeholder },
                span,
            ))
        };

        self.expose_slots(node_id, super::SlotContributionPart::Separate);
        self.children.push(node_id);
        self.record_loose_argument();
        node_id
    }

    /// Records one `$supplied` guard authored as a direct child of this body.
    ///
    /// WHAT: pairs the receiving slot key with a `ChildTemplate` edge to the guard's own
    ///       template, and records that node at the current root position.
    /// WHY: the key is a routing fact that only the parent body's schema owns, while the
    ///      guard's own template owns its style and authored body. The guard template must not
    ///      keep the parser-only `Supplied` kind, so rewrite it to an ordinary kind here; the
    ///      key then exists only in the guard node.
    pub(crate) fn record_supplied_guard(
        &mut self,
        key: SlotKey,
        child_reference: &TemplateTirReference,
        span: Option<SourceSpan>,
    ) -> Result<(), InfrastructureFailure> {
        let (body, formatter_evidence) = {
            let mut store = self.store.borrow_mut();
            store.set_template_kind(child_reference.root, TemplateType::StringFunction)?;
            let kind = store.child_template_kind(child_reference);
            let mut child = TemplateIrNode::new(kind, span);
            child.inherits_slot_contract = true;
            let formatter_evidence = self.output.is_none()
                && store
                    .get_template(child_reference.root)
                    .is_some_and(|template| template.style.ordered_output_restriction().is_some());
            (store.push_node(child), formatter_evidence)
        };
        let guard = self.push_supplied_guard(key, body, span);
        if formatter_evidence {
            // This evidence belongs to the authored body, not to the presence key.
            self.record_contribution(
                guard,
                super::ContributionPosition::Body,
                span,
                ContributionEvidence::Ready(
                    crate::compiler_frontend::datatypes::ids::builtin_type_ids::STRING,
                ),
            );
        }
        Ok(())
    }

    fn push_supplied_guard(
        &mut self,
        key: SlotKey,
        body: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> TemplateIrNodeId {
        let guard = self.store.borrow_mut().push_node(TemplateIrNode::new(
            TemplateIrNodeKind::SuppliedGuard { key, body },
            span,
        ));
        self.expose_slots(guard, super::SlotContributionPart::Run);
        self.children.push(guard);
        if let Some(receiver) = &mut self.head_receiver {
            receiver.record_argument(super::SlotContributionPart::Run, self.intake_slots.len());
        }
        guard
    }

    /// Records one insert-contribution marker at the current root position.
    ///
    /// `origin` is the parser phase that produced the marker: a head-position
    /// helper counts toward the authored head boundary, while body-position
    /// helper flattening does not.
    pub(crate) fn record_insert_contribution(
        &mut self,
        contribution_template_id: TemplateIrId,
        authored_name: Option<StringId>,
        origin: TemplateSegmentOrigin,
        span: Option<SourceSpan>,
    ) -> Result<(), InfrastructureFailure> {
        let node_id = {
            let mut store = self.store.borrow_mut();
            store.push_insert_contribution(contribution_template_id, authored_name, span)
        };
        if self.head_declarations.is_some() || self.pending_receiver().is_some() {
            let (key, source, argument) = {
                let store = self.store();
                let child = store
                    .get_template(contribution_template_id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "Missing insert contribution at slot intake.",
                        )
                    })?;
                let TemplateType::SlotInsert(key) = child.kind else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "An insert contribution did not identify its target.",
                    ));
                };
                let argument = self.insert_intake().and_then(|cursor| cursor.named(key));
                let source = if self.keeps_insert_slots(key)
                    && let Some(id) = child.insert_route_source.for_receiver(
                        contribution_template_id,
                        argument.is_none_or(|argument| argument.output().is_ordered()),
                    ) {
                    let open = match store.completed_slot_schema(id, TemplateViewContext::default())
                    {
                        Some(schema) => schema.has_any_slots(),
                        None => super::slot_layout::collect_tir_slot_schema_with_context(
                            &store,
                            id,
                            TemplateViewContext::default(),
                        )?
                        .has_any_slots(),
                    };
                    open.then_some(id)
                } else {
                    None
                };
                (key, source, argument)
            };
            if let Some(id) = source {
                self.expose_source(IntakeRoot::Insert(id), argument);
            }
            self.record_insert_key(key);
        }
        self.children.push(node_id);
        self.note_head_origin(origin);
        Ok(())
    }

    /// Flatten an insert-only carrier into the immediate receiver's stream.
    pub(in crate::compiler_frontend::ast::templates) fn record_insert_carrier(
        &mut self,
        template: TemplateIrId,
        origin: TemplateSegmentOrigin,
    ) -> Result<bool, InfrastructureFailure> {
        let contributions = super::stored_insert_contribution_templates(&self.store(), template)?;
        let Some(contributions) = contributions else {
            return Ok(false);
        };
        for contribution in contributions {
            self.record_insert_contribution(
                contribution.template,
                contribution.authored_name,
                origin,
                contribution.span,
            )?;
        }
        Ok(true)
    }

    // -------------------------
    //  Recording — control flow
    // -------------------------

    pub(crate) fn record_conditional(
        &mut self,
        selector: TemplateBranchSelector,
        body: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> TemplateIrNodeId {
        let node_id = {
            let mut store = self.store.borrow_mut();
            let selector_site_id = store.next_expression_site_id();
            store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::Conditional {
                    selector: Box::new(selector),
                    selector_site_id,
                    body,
                },
                span,
            ))
        };

        self.record_control_flow_node(node_id);

        node_id
    }

    pub(crate) fn record_loop(
        &mut self,
        header: TemplateLoopHeader,
        body: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> TemplateIrNodeId {
        let node_id = {
            let mut store = self.store.borrow_mut();
            let header_sites = store.allocate_loop_header_expression_sites(&header);
            store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::Loop {
                    header,
                    header_sites,
                    body,
                    aggregate_wrapper: None,
                    slot_source: None,
                },
                span,
            ))
        };

        self.record_control_flow_node(node_id);

        node_id
    }

    /// Records a slot-driven loop whose source is a TIR child construction.
    ///
    /// WHAT: stores the slot key, resolved ordered output and source child on the TIR
    ///       `Loop` node while the shared header carries only the ordinary bindings.
    /// WHY: keeping the source TIR-local lets later schema, composition, folding and handoff
    ///      owners traverse one child template rather than reintroducing slot logic into loops.
    #[allow(
        clippy::too_many_arguments,
        reason = "the header bindings, source identity, resolved output, body and span are distinct authored facts"
    )]
    pub(crate) fn record_slot_loop(
        &mut self,
        bindings: Box<LoopBindings>,
        key: SlotKey,
        source: TemplateIrNodeId,
        collection_type: TypeId,
        element_type: TypeId,
        body: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> TemplateIrNodeId {
        let node_id = {
            let mut store = self.store.borrow_mut();
            let header = TemplateLoopHeader::SlotCollection { bindings };
            let header_sites = store.allocate_loop_header_expression_sites(&header);
            store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::Loop {
                    header,
                    header_sites,
                    body,
                    aggregate_wrapper: None,
                    slot_source: Some(TirSlotLoopSource {
                        key,
                        source,
                        collection_type,
                        element_type,
                    }),
                },
                span,
            ))
        };

        self.record_control_flow_node(node_id);

        node_id
    }

    fn record_control_flow_node(&mut self, node_id: TemplateIrNodeId) {
        self.children.push(node_id);
        if self.control_flow_node_id.is_none() {
            self.control_flow_node_id = Some(node_id);
        }
    }

    /// Records one retained loop condition as a payload-free TIR position.
    ///
    /// WHAT: appends a `RetainedNumericIntake` node where the `loop` node belongs, allocates the
    ///       loop's condition expression site (the same site an ordinary conditional loop
    ///       allocates), and registers the retained fragment under the enclosing body's domain.
    /// WHY: the suffix parser has already parsed the loop body, but the condition still
    ///      references a numeric origin with no selected type, so the loop node cannot be built
    ///      yet. Carrying the body node and the header site on the position lets body-root
    ///      completion install the whole `Loop` node in place, in authored document order.
    pub(crate) fn record_retained_loop_condition(
        &mut self,
        domain: NumericConstructionDomainId,
        deferred: DeferredNumericExpression,
        body: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> Result<TemplateIrNodeId, InfrastructureFailure> {
        let node_id = {
            let mut store = self.store.borrow_mut();
            let header_sites = TemplateLoopHeaderExpressionSites::Conditional {
                condition: store.next_expression_site_id(),
            };
            let node_id = store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::RetainedNumericIntake(
                    RetainedNumericIntakeRole::ConditionalLoopCondition {
                        header_sites,
                        body,
                        render_unit: None,
                    },
                ),
                span,
            ));
            store.register_pending_numeric_template_intake(
                domain,
                NumericTemplateIntakePosition::ConditionalLoopCondition(node_id),
                deferred,
                self.policy,
            )?;
            node_id
        };

        self.record_control_flow_node(node_id);
        Ok(node_id)
    }

    /// Records one retained range loop header as a payload-free TIR position.
    ///
    /// WHAT: appends a `RetainedNumericIntake` node where the `loop` node belongs, allocates the
    ///       header's expression sites, and records how the header completes:
    ///       an unbound header registers one intake record per retained operand plus its store row
    ///       holding the authored end kind, omitted-start site and already built operands; a bound
    ///       header registers its counter row reference plus the concrete positional index.
    /// WHY: the header's exact domain is a forward result of its bounds' selected types, so the
    ///      body parses against the authored bindings while the header stays payload-free until
    ///      the owning body root completes it — through the shared range policy for an unbound
    ///      header, or through the counter's own recipe for a bound one.
    pub(crate) fn record_retained_loop_range(
        &mut self,
        domain: NumericConstructionDomainId,
        header: DeferredRangeHeader,
        body: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> Result<TemplateIrNodeId, InfrastructureFailure> {
        match header {
            DeferredRangeHeader::Ready { bindings, range } => {
                // The header is already concrete: the loop was retained for its body only, and a
                // template body's own pending positions complete at this same body root, so the
                // loop node needs no retained position of its own.
                Ok(self.record_loop(TemplateLoopHeader::Range { bindings, range }, body, span))
            }

            DeferredRangeHeader::Unbound(spec) => {
                let node_id = {
                    let mut store = self.store.borrow_mut();

                    let has_step = spec.step.is_some();
                    let header_sites = TemplateLoopHeaderExpressionSites::Range {
                        start: store.next_expression_site_id(),
                        end: store.next_expression_site_id(),
                        step: has_step.then(|| store.next_expression_site_id()),
                    };

                    let node_id = store.push_node(TemplateIrNode::new(
                        TemplateIrNodeKind::RetainedNumericIntake(
                            RetainedNumericIntakeRole::LoopRange {
                                header_sites,
                                body,
                                render_unit: None,
                            },
                        ),
                        span,
                    ));

                    let mut built_start = None;
                    let mut built_end = None;
                    let mut built_step = None;

                    for (slot, operand) in [
                        (RangeOperandSlot::Start, spec.start),
                        (RangeOperandSlot::End, Some(spec.end)),
                        (RangeOperandSlot::Step, spec.step),
                    ] {
                        let Some(operand) = operand else {
                            continue;
                        };

                        match operand {
                            StatementExpression::Built(expression) => match slot {
                                RangeOperandSlot::Start => built_start = Some(expression),
                                RangeOperandSlot::End => built_end = Some(expression),
                                RangeOperandSlot::Step => built_step = Some(expression),
                            },

                            StatementExpression::Retained(deferred) => {
                                let position = match slot {
                                    RangeOperandSlot::Start => {
                                        NumericTemplateIntakePosition::LoopRangeStart(node_id)
                                    }
                                    RangeOperandSlot::End => {
                                        NumericTemplateIntakePosition::LoopRangeEnd(node_id)
                                    }
                                    RangeOperandSlot::Step => {
                                        NumericTemplateIntakePosition::LoopRangeStep(node_id)
                                    }
                                };

                                store.register_pending_numeric_template_intake(
                                    domain,
                                    position,
                                    deferred,
                                    self.policy,
                                )?;
                            }
                        }
                    }

                    store.register_retained_range_header_operand_slots(
                        domain,
                        node_id,
                        Box::new(LoopBindings {
                            item: None,
                            index: None,
                        }),
                        spec.end_kind,
                        spec.span.or(span),
                        [built_start, built_end, built_step],
                    );

                    node_id
                };

                self.record_control_flow_node(node_id);
                Ok(node_id)
            }

            DeferredRangeHeader::Bound(retained) => {
                let node_id = {
                    let mut store = self.store.borrow_mut();

                    // The counter's recipe owns the operands and computes the forward domain, so
                    // this position needs no operand records. Start and end sites are always
                    // allocated; the step site is allocated with the finished spec if the recipe
                    // produced a step.
                    let header_sites = TemplateLoopHeaderExpressionSites::Range {
                        start: store.next_expression_site_id(),
                        end: store.next_expression_site_id(),
                        step: None,
                    };

                    let node_id = store.push_node(TemplateIrNode::new(
                        TemplateIrNodeKind::RetainedNumericIntake(
                            RetainedNumericIntakeRole::LoopRange {
                                header_sites,
                                body,
                                render_unit: None,
                            },
                        ),
                        span,
                    ));

                    store.register_retained_range_header_counter(
                        domain,
                        node_id,
                        retained.counter,
                        retained.index,
                    );

                    node_id
                };

                self.record_control_flow_node(node_id);
                Ok(node_id)
            }
        }
    }

    /// Records one retained collection loop header position.
    ///
    /// WHAT: keeps the parsed bindings, both authored header slots and the `by` marker span in the
    ///       store, pushes the payload-free position that holds the iterable and step expression
    ///       sites, and registers each retained slot as its own intake record.
    /// WHY: a known callee's returned collection keeps its bindings final at parse time, but a
    ///      slot that still reaches a pending numeric origin cannot be built until the owning
    ///      body root selects that origin's type. Completion installs the concrete `Loop` node
    ///      in place, so no expression is fabricated and the source keeps its authored order
    ///      before the step. The marker span keeps a completed `Bool` source's diagnostic at the
    ///      authored `by`.
    #[allow(
        clippy::too_many_arguments,
        reason = "the header slots beside the numeric domain, bindings, body and span are distinct authored facts"
    )]
    pub(crate) fn record_retained_loop_collection(
        &mut self,
        domain: NumericConstructionDomainId,
        bindings: Box<LoopBindings>,
        pending_item: Option<NumericBindingId>,
        iterable: StatementExpression,
        step: Option<StatementExpression>,
        step_marker_span: Option<SourceSpan>,
        body: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> Result<TemplateIrNodeId, InfrastructureFailure> {
        let node_id = {
            let mut store = self.store.borrow_mut();

            let header_sites = TemplateLoopHeaderExpressionSites::Collection {
                iterable: store.next_expression_site_id(),
                step: step.as_ref().map(|_| store.next_expression_site_id()),
            };

            let node_id = store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::RetainedNumericIntake(
                    RetainedNumericIntakeRole::LoopCollection {
                        header_sites,
                        body,
                        render_unit: None,
                    },
                ),
                span,
            ));

            // Slots register in authored order: the source first, then the step that is evaluated
            // after the source and its length.
            let mut built_iterable = None;
            match iterable {
                StatementExpression::Built(expression) => built_iterable = Some(expression),
                StatementExpression::Retained(deferred) => {
                    store.register_pending_numeric_template_intake(
                        domain,
                        NumericTemplateIntakePosition::LoopCollectionIterable(node_id),
                        deferred,
                        self.policy,
                    )?;
                }
            }

            let mut built_step = None;
            if let Some(step) = step {
                match step {
                    StatementExpression::Built(expression) => built_step = Some(expression),
                    StatementExpression::Retained(deferred) => {
                        store.register_pending_numeric_template_intake(
                            domain,
                            NumericTemplateIntakePosition::LoopCollectionStep(node_id),
                            deferred,
                            self.policy,
                        )?;
                    }
                }
            }

            store.register_retained_collection_header(
                node_id,
                bindings,
                pending_item,
                built_iterable,
                built_step,
                step_marker_span,
            );
            node_id
        };

        self.record_control_flow_node(node_id);
        Ok(node_id)
    }

    /// Records one retained conditional selector as a payload-free TIR position.
    ///
    /// WHAT: appends a `RetainedNumericIntake` node where the `conditional` node belongs, allocates
    ///       the branch's selector site, keeps an option-present capture pattern in store scratch,
    ///       and registers the retained fragment under the enclosing body's domain.
    /// WHY: a branch's subject type is selected at the body root, so the conditional node cannot be
    ///      built at parse time even though the branch body still parses under the selector's
    ///      binding scope.
    pub(crate) fn record_retained_conditional_selector(
        &mut self,
        domain: NumericConstructionDomainId,
        deferred: DeferredNumericExpression,
        pattern: Option<Box<DeferredArmPattern>>,
        body: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> Result<TemplateIrNodeId, InfrastructureFailure> {
        let node_id = {
            let mut store = self.store.borrow_mut();
            let selector_site_id = store.next_expression_site_id();
            let kind = if pattern.is_some() {
                TemplateBranchSelectorKind::OptionPresent
            } else {
                TemplateBranchSelectorKind::Bool
            };

            let node_id = store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::RetainedNumericIntake(
                    RetainedNumericIntakeRole::ConditionalSelector {
                        selector_site_id,
                        body,
                        kind,
                        render_unit: None,
                    },
                ),
                span,
            ));

            if let Some(pattern) = pattern {
                store.register_retained_selector_pattern(node_id, pattern);
            }

            store.register_pending_numeric_template_intake(
                domain,
                NumericTemplateIntakePosition::ConditionalSelector(node_id),
                deferred,
                self.policy,
            )?;

            node_id
        };

        self.record_control_flow_node(node_id);
        Ok(node_id)
    }

    pub(in crate::compiler_frontend::ast::templates) fn record_loose_argument(&mut self) {
        if let Some(receiver) = &mut self.head_receiver {
            receiver.record_argument(
                super::SlotContributionPart::Separate,
                self.intake_slots.len(),
            );
        }
    }

    fn note_head_origin(&mut self, origin: TemplateSegmentOrigin) {
        if origin == TemplateSegmentOrigin::Head {
            self.head_node_count += 1;
        }
    }

    // -------------------------
    //  Finalization
    // -------------------------

    /// Seals recorded children into a store template and returns the durable
    /// reference. The construction context cannot be reused after this call.
    pub(crate) fn finish(
        self,
        style: Style,
        kind: TemplateType,
        phase: TemplateTirPhase,
    ) -> Result<TemplateTirReference, InfrastructureFailure> {
        let TemplateConstructionContext {
            store,
            mut children,
            mut head_node_count,
            control_flow_node_id,
            span,
            output,
            head_receiver,
            ..
        } = self;
        let output = output.ok_or_else(|| {
            InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                "template construction emitted a root before resolving its output",
            )
        })?;

        let mut store = store.borrow_mut();

        // Render-unit preparation moves a control-flow template's shared head
        // prefix into its conditional body or loop aggregate wrapper. The
        // owner root must not retain those prefix nodes as ordinary siblings, or
        // unselected conditionals and zero-iteration loops still render the wrapper
        // shell.
        let root_children: Vec<TemplateIrNodeId> = if let Some(control_flow_node_id) =
            control_flow_node_id.filter(|_| !output.is_ordered() || head_receiver.is_some())
        {
            // The recorded control-flow child is the first control-flow node this context
            // recorded. Matching it by identity also finds a retained control-flow position,
            // whose node kind is still the payload-free placeholder instead of a `Loop`.
            let first_control_flow_index = children
                .iter()
                .position(|&child_id| child_id == control_flow_node_id);

            match first_control_flow_index {
                Some(index) if index > 0 => {
                    head_node_count = 0;
                    drop(children.drain(..index));
                    children
                }
                _ => children,
            }
        } else {
            children
        };

        // Use a single control-flow child directly as the root. Linear
        // templates and multi-child owner roots stay Sequence-shaped.
        let root = match root_children.as_slice() {
            [child_id]
                if store
                    .get_node(*child_id)
                    .is_some_and(|node| node.kind.control_roots().is_some()) =>
            {
                *child_id
            }
            _ => store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::Sequence {
                    children: root_children,
                },
                span,
            )),
        };

        let mut summary = summarize_existing_root(&store, root)?;
        summary.set_head_node_count(head_node_count);

        let mut template = TemplateIr::new(root, style, kind, summary, span);
        template.output = output;
        let template_id = store.push_template(template);

        Ok(TemplateTirReference {
            root: template_id,
            phase,
            context: TemplateViewContext::default(),
        })
    }
}
