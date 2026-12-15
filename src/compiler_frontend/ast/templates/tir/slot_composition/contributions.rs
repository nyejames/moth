//! Routes fill payloads in authored order so runtime evaluation does not follow
//! placeholder order. Presence is separate because even an empty insert
//! suppresses defaults. Structural replay builds its per-key buckets on demand.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::tir::node::{
    InsertRouteSource, RetainedControlFlowRenderUnit, RetainedNumericIntakeRole, TemplateIrNode,
    TemplateIrNodeKind,
};
use crate::compiler_frontend::ast::templates::tir::{
    RoutedSlotArgument, TemplateIrId, TemplateIrNodeId, TemplateIrStore,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    InvalidTemplateSlotReason, InvalidTemplateStructureReason, OrderedConstructionRestriction,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

use rustc_hash::FxHashMap;

use super::helpers::{
    children_of_node, extra_loose_content_without_default_slot_error,
    internal_infrastructure_failure, loose_content_without_default_slot_error,
    unknown_slot_target_error,
};
use crate::compiler_frontend::ast::templates::tir::slot_layout::TirSlotSchema;

/// Typed result for slot-contribution routing.
type ContributionResult<T> = Result<T, TemplateError>;

/// Routed payloads in authored order. A present key may have no payload.
#[derive(Debug, Default)]
pub(crate) struct TirSlotContributions {
    authored_nodes: Vec<RoutedPayload>,
    presence: FxHashMap<SlotKey, SlotPresence>,
    pub(super) leaves_open_occurrences: bool,
}

#[derive(Debug)]
struct RoutedPayload {
    /// None while loose content is waiting for a positional or default target.
    target: Option<SlotKey>,
    argument: Option<super::super::RoutedSlotArgument>,
    node: TemplateIrNodeId,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SlotPresence {
    #[default]
    Empty,
    Content,
}

impl TirSlotContributions {
    /// Append one explicit fill, including empty presence.
    pub(crate) fn extend_nodes(
        &mut self,
        target: &SlotKey,
        nodes: impl IntoIterator<Item = TemplateIrNodeId>,
    ) {
        let start = self.authored_nodes.len();
        for node in nodes {
            self.push_authored_node(target, node, None);
        }
        self.record_presence(target, self.authored_nodes.len() != start);
    }

    fn record_presence(&mut self, target: &SlotKey, has_content: bool) {
        if has_content {
            self.presence.insert(*target, SlotPresence::Content);
        } else {
            self.presence.entry(*target).or_default();
        }
    }

    fn push_authored_node(
        &mut self,
        target: &SlotKey,
        node: TemplateIrNodeId,
        argument: Option<super::super::RoutedSlotArgument>,
    ) {
        self.authored_nodes.push(RoutedPayload {
            target: Some(*target),
            argument,
            node,
        });
    }

    fn route_loose_chunk(&mut self, argument: super::super::RoutedSlotArgument, nodes: Vec<usize>) {
        self.presence.insert(argument.key, SlotPresence::Content);
        for authored in nodes {
            self.authored_nodes[authored].target = Some(argument.key);
            self.authored_nodes[authored].argument = Some(argument);
        }
    }

    pub(crate) fn slot_has_routed_presence(&self, key: &SlotKey) -> bool {
        self.presence.contains_key(key)
    }

    pub(crate) fn slot_is_routed_empty(&self, key: &SlotKey) -> bool {
        self.presence.get(key) == Some(&SlotPresence::Empty)
    }

    pub(crate) fn authored_nodes(&self) -> impl Iterator<Item = (&SlotKey, TemplateIrNodeId)> {
        // Routing drops layout-only payloads before it publishes the contributions.
        self.authored_nodes.iter().map(|payload| {
            (
                payload
                    .target
                    .as_ref()
                    .expect("a routed payload has a target"),
                payload.node,
            )
        })
    }

    /// Resolve composition only after each authored group has received its key.
    pub(super) fn type_arguments(
        &mut self,
        store: &mut TemplateIrStore,
        expressions: &AstExpressionBuilder,
        environment: &mut TypeEnvironment,
        scope: &ScopeContext,
        strings: &StringTable,
    ) -> ContributionResult<()> {
        let mut typing = RoutedPayloadTyping {
            store,
            expressions,
            environment,
            scope,
            strings,
            leaves_open_occurrences: false,
        };
        for payload in &mut self.authored_nodes {
            let receiving = payload
                .argument
                .expect("the authored route carries its selected contract");
            typing.leaves_open_occurrences = false;
            payload.node = typing.type_node(payload.node, receiving, false)?;
            self.leaves_open_occurrences |= receiving.consumes_value()
                && receiving.output().is_ordered()
                && typing.leaves_open_occurrences;
        }
        Ok(())
    }

    /// Build per-key buckets only for structural expansion. Runtime sites use the
    /// already-materialized source plan; guards read presence without an index.
    pub(crate) fn replay_buckets(&self) -> TirSlotReplay<'_> {
        let mut replay = TirSlotReplay {
            routes: self,
            default_nodes: Vec::new(),
            named_nodes: FxHashMap::default(),
            positional_nodes: FxHashMap::default(),
        };
        for (target, presence) in &self.presence {
            if let (SlotKey::Named(name), SlotPresence::Empty) = (target, presence) {
                replay.named_nodes.entry(*name).or_default();
            }
        }
        for (target, node) in self.authored_nodes() {
            match target {
                SlotKey::Default => replay.default_nodes.push(node),
                SlotKey::Named(name) => replay.named_nodes.entry(*name).or_default().push(node),
                SlotKey::Positional(index) => replay
                    .positional_nodes
                    .entry(*index)
                    .or_default()
                    .push(node),
            }
        }
        replay
    }

    /// Keep guard-only presence, but return its payload in authored order for const
    /// validation rather than evaluating it or splicing it into the composed tree.
    pub(crate) fn discard_presence_only_payloads(
        &mut self,
        schema: &TirSlotSchema,
    ) -> Vec<TemplateIrNodeId> {
        for (key, presence) in &mut self.presence {
            if !schema.has_value_consumer(key) {
                *presence = SlotPresence::Empty;
            }
        }
        let mut discarded = Vec::new();
        // The completed route contains only payloads with assigned targets.
        self.authored_nodes.retain(|payload| {
            if schema.has_value_consumer(
                payload
                    .target
                    .as_ref()
                    .expect("a routed payload has a target"),
            ) {
                true
            } else {
                discarded.push(payload.node);
                false
            }
        });
        discarded
    }
}

struct RoutedPayloadTyping<'a> {
    store: &'a mut TemplateIrStore,
    expressions: &'a AstExpressionBuilder,
    environment: &'a mut TypeEnvironment,
    scope: &'a ScopeContext,
    strings: &'a StringTable,
    leaves_open_occurrences: bool,
}

impl RoutedPayloadTyping<'_> {
    fn node(&self, id: TemplateIrNodeId) -> ContributionResult<&TemplateIrNode> {
        self.store
            .get_node(id)
            .ok_or_else(|| internal_infrastructure_failure("A routed contribution was absent."))
    }

    /// Structural controls and guards replay their bodies into the selected key.
    /// An independent nested value instead keeps its established result type.
    fn type_node(
        &mut self,
        id: TemplateIrNodeId,
        argument: RoutedSlotArgument,
        is_guard_body: bool,
    ) -> ContributionResult<TemplateIrNodeId> {
        let has_open_occurrences = match &self.node(id)?.kind {
            TemplateIrNodeKind::SuppliedGuard { .. } => true,
            TemplateIrNodeKind::Slot { placeholder } => !placeholder.closed,
            TemplateIrNodeKind::ChildTemplate { reference, .. } => self
                .store
                .get_template(reference.root)
                .is_some_and(|child| {
                    child.runtime_slot_plan.is_none() && child.summary.has_open_slots_or_guards()
                }),
            _ => false,
        };
        self.leaves_open_occurrences |= has_open_occurrences;
        let node = self.node(id)?;
        let contributed = match &node.kind {
            TemplateIrNodeKind::Sequence { children } => {
                let mut replacement = None;
                for index in 0..children.len() {
                    let TemplateIrNodeKind::Sequence { children } = &self.node(id)?.kind else {
                        unreachable!("the routed sequence remains a sequence");
                    };
                    let child = children[index];
                    let typed = self.type_node(child, argument, false)?;
                    if typed != child && replacement.is_none() {
                        let TemplateIrNodeKind::Sequence { children } = &self.node(id)?.kind else {
                            unreachable!("the routed sequence remains a sequence");
                        };
                        replacement = Some(children.clone());
                    }
                    if let Some(children) = &mut replacement {
                        children[index] = typed;
                    }
                }
                return if let Some(children) = replacement {
                    self.replace_kind(id, TemplateIrNodeKind::Sequence { children })
                } else {
                    Ok(id)
                };
            }
            TemplateIrNodeKind::Loop {
                body,
                aggregate_wrapper,
                ..
            } => {
                let (body, aggregate_wrapper) = (*body, *aggregate_wrapper);
                let typed = self.type_node(body, argument, false)?;
                let aggregate = self.routed_loop_aggregate(aggregate_wrapper, argument)?;
                if typed == body && aggregate == aggregate_wrapper {
                    return Ok(id);
                }
                let mut node = self.node(id)?.clone();
                let TemplateIrNodeKind::Loop {
                    body,
                    aggregate_wrapper,
                    ..
                } = &mut node.kind
                else {
                    unreachable!("the routed loop remains a loop");
                };
                *body = typed;
                *aggregate_wrapper = aggregate;
                return Ok(self.store.push_node(node));
            }
            TemplateIrNodeKind::Conditional { body, .. }
            | TemplateIrNodeKind::SuppliedGuard { body, .. } => {
                let body = *body;
                let guard = matches!(node.kind, TemplateIrNodeKind::SuppliedGuard { .. });
                let typed = self.type_node(body, argument, guard)?;
                if body == typed {
                    return Ok(id);
                }
                let mut node = self.node(id)?.clone();
                match &mut node.kind {
                    TemplateIrNodeKind::Conditional { body, .. }
                    | TemplateIrNodeKind::SuppliedGuard { body, .. } => *body = typed,
                    _ => unreachable!("the routed control remains a control"),
                }
                return Ok(self.store.push_node(node));
            }
            TemplateIrNodeKind::ChildTemplate {
                reference,
                occurrence_id,
            } if node.inherits_slot_contract => {
                let (reference, occurrence_id) = (*reference, *occurrence_id);
                let template = self.store.get_template(reference.root).ok_or_else(|| {
                    internal_infrastructure_failure("A routed control body was absent.")
                })?;
                if argument.output().is_ordered()
                    && let Some(restriction) = template.style.ordered_output_restriction()
                {
                    if is_guard_body {
                        // The formatted guard authors a text operand. Diagnose its
                        // receiving contract before the general style restriction.
                        argument.contribution_role(
                            self.environment.builtins().string,
                            self.environment,
                            self.scope,
                            template.span,
                        )?;
                    }
                    return Err(templates::invalid_template_structure(
                        InvalidTemplateStructureReason::OrderedConstruction { restriction },
                        template.span,
                    )
                    .into());
                }
                let body = template.root;
                let old_output = template.output;
                // A routed structural body uses scratch of the selected element
                // type; only the replaying receiver keeps the destination bound.
                let scratch = argument.output().unbounded(self.environment);
                let typed = self.type_node(body, argument, false)?;
                if typed == body && old_output == scratch {
                    return Ok(id);
                }
                let derived = self.store.push_structurally_derived_template(
                    reference.root,
                    typed,
                    super::super::store::DerivedTemplateMetadata::preserve_source(),
                )?;
                if old_output != scratch {
                    let template = self.store.template_mut(derived)?;
                    template.output = scratch;
                    template.capacity_bound = None;
                }
                return self.replace_kind(
                    id,
                    TemplateIrNodeKind::ChildTemplate {
                        reference: reference.with_root(derived),
                        occurrence_id,
                    },
                );
            }
            TemplateIrNodeKind::Text { text, origin, .. } if argument.output().is_ordered() => {
                let text = self.strings.resolve(*text);
                if *origin == TemplateSegmentOrigin::Body
                    && super::super::construction_output::is_layout_text(text)
                {
                    return self.replace_kind(
                        id,
                        TemplateIrNodeKind::Sequence {
                            children: Vec::new(),
                        },
                    );
                }
                argument.contribution_role(
                    self.environment.builtins().string,
                    self.environment,
                    self.scope,
                    node.span,
                )?;
                return Err(templates::invalid_template_structure(
                    InvalidTemplateStructureReason::OrderedConstruction {
                        restriction: OrderedConstructionRestriction::RawText,
                    },
                    node.span,
                )
                .into());
            }
            TemplateIrNodeKind::Text { .. } => self.environment.builtins().string,
            TemplateIrNodeKind::DynamicExpression { expression, .. } => {
                self.expressions.view(*expression)?.value_type_id()?
            }
            TemplateIrNodeKind::ChildTemplate { reference, .. } => self
                .store
                .get_template(reference.root)
                .ok_or_else(|| internal_infrastructure_failure("A routed child was absent."))?
                .output
                .result_type(),
            TemplateIrNodeKind::RetainedNumericIntake(RetainedNumericIntakeRole::Expression {
                ..
            }) => {
                // Retained numeric positions belong to the executing body's
                // intake records. They cannot already be stored constant values.
                let TemplateIrNodeKind::RetainedNumericIntake(
                    RetainedNumericIntakeRole::Expression {
                        routed_argument, ..
                    },
                ) = &mut self.store.node_mut(id)?.kind
                else {
                    unreachable!("the routed intake kind was just checked");
                };
                *routed_argument = Some(argument);
                return Ok(id);
            }
            TemplateIrNodeKind::RetainedNumericIntake(role) => {
                let body = role.control_body().expect("this position owns a control");
                let former_render_unit = match role {
                    RetainedNumericIntakeRole::ConditionalLoopCondition { render_unit, .. }
                    | RetainedNumericIntakeRole::LoopRange { render_unit, .. }
                    | RetainedNumericIntakeRole::LoopCollection { render_unit, .. }
                    | RetainedNumericIntakeRole::ConditionalSelector { render_unit, .. } => {
                        *render_unit
                    }
                    _ => unreachable!("this position owns a control"),
                };
                let typed = self.type_node(body, argument, false)?;
                if let Some(RetainedControlFlowRenderUnit::Loop { aggregate_wrapper }) =
                    former_render_unit
                    && self
                        .routed_loop_aggregate(Some(aggregate_wrapper), argument)?
                        .is_none()
                {
                    self.store.record_retained_control_flow_render_unit(
                        id,
                        typed,
                        RetainedControlFlowRenderUnit::Ordered,
                    )?;
                    return Ok(id);
                }
                if body != typed {
                    let TemplateIrNodeKind::RetainedNumericIntake(role) =
                        &mut self.store.node_mut(id)?.kind
                    else {
                        unreachable!("the routed intake kind was just checked");
                    };
                    match role {
                        RetainedNumericIntakeRole::ConditionalLoopCondition { body, .. }
                        | RetainedNumericIntakeRole::LoopRange { body, .. }
                        | RetainedNumericIntakeRole::LoopCollection { body, .. }
                        | RetainedNumericIntakeRole::ConditionalSelector { body, .. } => {
                            *body = typed
                        }
                        RetainedNumericIntakeRole::Expression { .. } => {
                            unreachable!("this position owns a control")
                        }
                    }
                }
                return Ok(id);
            }
            TemplateIrNodeKind::InsertContribution { .. } => {
                return Err(templates::invalid_template_structure(
                    InvalidTemplateStructureReason::RuntimeControlFlowUnresolvedInsert,
                    node.span,
                )
                .into());
            }
            _ => return Ok(id),
        };
        let (span, original_role) = (node.span, node.ordered_role);
        let role = match self.store.take_routed_child_role(id, argument) {
            Some(intake) => intake?,
            None => argument.contribution_role(contributed, self.environment, self.scope, span)?,
        };
        if role == original_role {
            return Ok(id);
        }
        let mut typed = self.node(id)?.clone();
        typed.ordered_role = role;
        Ok(self.store.push_node(typed))
    }

    /// Ordered loops replay their iteration body directly. Text preparation
    /// represents a plain loop's identity wrapper as one aggregate marker.
    fn routed_loop_aggregate(
        &self,
        aggregate: Option<TemplateIrNodeId>,
        argument: RoutedSlotArgument,
    ) -> ContributionResult<Option<TemplateIrNodeId>> {
        let Some(wrapper) = aggregate.filter(|_| argument.output().is_ordered()) else {
            return Ok(aggregate);
        };
        let wrapper = self.node(wrapper)?;
        if let TemplateIrNodeKind::Sequence { children } = &wrapper.kind
            && let [marker] = children.as_slice()
            && matches!(
                self.node(*marker)?.kind,
                TemplateIrNodeKind::AggregateOutput
            )
        {
            return Ok(None);
        }
        // An actual text wrapper is not the identity marker and cannot be
        // carried into the ordered loop lane (typed control heads are separate).
        Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::OrderedConstruction {
                restriction: OrderedConstructionRestriction::Wrapper,
            },
            wrapper.span,
        )
        .into())
    }

    fn replace_kind(
        &mut self,
        id: TemplateIrNodeId,
        kind: TemplateIrNodeKind,
    ) -> ContributionResult<TemplateIrNodeId> {
        let node = TemplateIrNode {
            kind,
            ..*self.node(id)?
        };
        Ok(self.store.push_node(node))
    }
}

pub(crate) struct TirSlotReplay<'a> {
    pub(super) routes: &'a TirSlotContributions,
    default_nodes: Vec<TemplateIrNodeId>,
    pub(crate) named_nodes: FxHashMap<StringId, Vec<TemplateIrNodeId>>,
    pub(crate) positional_nodes: FxHashMap<usize, Vec<TemplateIrNodeId>>,
}

impl TirSlotReplay<'_> {
    pub(crate) fn nodes_for_slot(&self, key: &SlotKey) -> &[TemplateIrNodeId] {
        match key {
            SlotKey::Default => &self.default_nodes,
            SlotKey::Named(name) => self.named_nodes.get(name).map_or(&[], Vec::as_slice),
            SlotKey::Positional(index) => {
                self.positional_nodes.get(index).map_or(&[], Vec::as_slice)
            }
        }
    }
}

/// Routes already-collected fill nodes against a wrapper schema.
///
/// WHAT: buckets explicit `InsertContribution` nodes by their target slot key,
///       groups the remaining nodes into loose contribution chunks, and routes
///       those chunks to positional slots first, then the default slot.
///       Body formatting whitespace around explicit inserts is not routed.
/// WHY: receiver application has already collected the fill nodes,
///      so routing consumes that list directly.
pub(crate) fn route_tir_fill_nodes_against_schema(
    store: &TemplateIrStore,
    schema: &TirSlotSchema,
    fill_children: &[TemplateIrNodeId],
    fill_span: Option<SourceSpan>,
    string_table: &StringTable,
) -> ContributionResult<TirSlotContributions> {
    increment_ast_counter(AstCounter::TirContributionRoutingCalls);

    let mut contributions = TirSlotContributions::default();
    let mut loose_nodes = Vec::new();
    let mut has_explicit_inserts = false;
    // The loose run after the most recent explicit insert, when no later insert
    // has replaced it. Routing removes insert boundaries from the loose stream,
    // so this marker keeps the boundary available until the run is classified.
    let mut loose_run_start_after_insert: Option<usize> = None;

    // Walk authored fill content exactly once. Explicit `$in` helpers
    // (either as `InsertContribution` nodes or as `ChildTemplate` references to
    // a `SlotInsert` helper) are bucketed by target key; everything else becomes
    // loose content that flows into positional or default slots.
    for &child_id in fill_children {
        let Some(child_node) = store.get_node(child_id) else {
            return Err(internal_infrastructure_failure(
                "TIR slot routing: fill template child node ID was not present in the store.",
            ));
        };

        // Resolve an explicit slot-insert helper to its target key and body
        // template. Both `InsertContribution` nodes and `ChildTemplate`
        // references to a `SlotInsert` helper represent the same authored
        // named `$in` construct at different TIR construction stages.
        let insert_info = match &child_node.kind {
            TemplateIrNodeKind::InsertContribution { template } => Some(*template),
            TemplateIrNodeKind::ChildTemplate { reference, .. } => {
                let template = store.get_template(reference.root).ok_or_else(|| {
                    internal_infrastructure_failure(
                        "TIR slot routing: child template ID was not present in the store.",
                    )
                })?;

                if matches!(template.kind, TemplateType::SlotInsert(_)) {
                    Some(reference.root)
                } else {
                    None
                }
            }

            _ => None,
        };

        if let Some(insert_template_id) = insert_info {
            has_explicit_inserts = true;
            // An explicit insert ends any pending formatting-whitespace run.
            // Leaving the run pending would merge it with the content after the
            // insert, so `[$in note:] Go` would render both the formatting space
            // and the authored space.
            discard_trailing_body_whitespace(
                &mut loose_nodes,
                &contributions.authored_nodes,
                store,
                string_table,
            )?;

            collect_insert_contribution_content(
                store,
                insert_template_id,
                child_node.span,
                child_node.span,
                schema,
                &mut contributions,
            )?;

            // The loose run that follows this insert starts at the current end
            // of the loose stream.
            loose_run_start_after_insert = Some(loose_nodes.len());
        } else {
            loose_nodes.push(contributions.authored_nodes.len());
            contributions.authored_nodes.push(RoutedPayload {
                target: None,
                argument: None,
                node: child_id,
            });
        }
    }

    // The run after the final explicit insert has no later insert to end it.
    // When that run is only body formatting whitespace, it would otherwise merge
    // backward into the meaningful text before the insert and render an extra
    // space. Classify it here while the insert boundary is still known.
    if let Some(run_start) = loose_run_start_after_insert
        && tir_nodes_are_body_whitespace_only_text(
            &loose_nodes[run_start..],
            &contributions.authored_nodes,
            store,
            string_table,
        )?
    {
        loose_nodes.truncate(run_start);
    }

    // Typed positional routing separates adjacent interpolations so each argument
    // reaches its own contract. Pure text receivers keep an interpolated text run together.
    let loose_chunks = collect_loose_tir_contributions(
        loose_nodes,
        &contributions.authored_nodes,
        store,
        string_table,
        !schema.positional_slots.is_empty() && !schema.is_portable_text(),
    )?;
    for chunk in loose_chunks {
        // Formatting whitespace around explicit inserts is not an authored loose
        // contribution. Routing it would consume a positional slot or mark the
        // default slot routed, suppressing an occurrence default the author never
        // addressed. Actual loose content, including explicit whitespace strings,
        // is unaffected.
        if has_explicit_inserts
            && tir_nodes_are_body_whitespace_only_text(
                &chunk.nodes,
                &contributions.authored_nodes,
                store,
                string_table,
            )?
        {
            continue;
        }

        if let Some(argument) =
            super::head_receiver::LooseSlotCursor::argument_at(schema, chunk.position)
        {
            contributions.route_loose_chunk(argument, chunk.nodes);
            continue;
        }

        // Formatting whitespace carries no value when the wrapper has nowhere to
        // render loose content. Discard it while preserving diagnostics for every
        // meaningful loose contribution.
        if tir_nodes_are_body_whitespace_only_text(
            &chunk.nodes,
            &contributions.authored_nodes,
            store,
            string_table,
        )? {
            continue;
        }

        if schema.positional_slots.is_empty() {
            return Err(loose_content_without_default_slot_error(fill_span).into());
        }

        return Err(extra_loose_content_without_default_slot_error(fill_span).into());
    }
    contributions
        .authored_nodes
        .retain(|payload| payload.target.is_some());

    Ok(contributions)
}

/// Expands a SlotInsert helper referenced by an `InsertContribution` node into
/// the node IDs that should fill the helper's target slot.
///
/// WHAT: walks the helper's root children. Nested `InsertContribution` nodes are
///       recursively routed to their own target slots; other nodes become
///       contributions to the helper's target slot.
/// WHY: the `InsertContribution` node itself is just a routing marker. The
///      composed tree must contain the helper's body content, not the marker.
fn collect_insert_contribution_content(
    store: &TemplateIrStore,
    insert_template_id: TemplateIrId,
    insert_site: Option<SourceSpan>,
    application_site: Option<SourceSpan>,
    schema: &TirSlotSchema,
    contributions: &mut TirSlotContributions,
) -> ContributionResult<()> {
    let insert_template = |id| {
        store.get_template(id).ok_or_else(|| {
            internal_infrastructure_failure(
                "TIR slot routing: insert helper was not present in the store.",
            )
        })
    };
    let insert = insert_template(insert_template_id)?;
    let TemplateType::SlotInsert(target) = &insert.kind else {
        return Err(internal_infrastructure_failure(
            "TIR slot routing: insert helper is not a SlotInsert template.",
        ));
    };
    let Some(argument) = schema.routed_argument(*target) else {
        let primary = insert_site.or(insert.span);
        let diagnostic = unknown_slot_target_error(target, primary);
        return Err(
            match application_site.filter(|site| Some(*site) != primary) {
                Some(site) => diagnostic.with_label(
                    Some(site),
                    Some(LabelDraftMessage::TemplateInsertApplication),
                ),
                None => diagnostic,
            }
            .into(),
        );
    };
    let ordered = argument.output().is_ordered();
    let insert = if ordered {
        match insert.insert_route_source {
            InsertRouteSource::ImportedText => {
                return Err(templates::invalid_template_slot(
                    InvalidTemplateSlotReason::ImportedInsertNonTextOperand,
                    None,
                    None,
                    insert_site,
                )
                .into());
            }
            InsertRouteSource::LocalProjection { authored } => insert_template(authored)?,
            InsertRouteSource::Authored => insert,
        }
    } else {
        insert
    };
    if ordered
        && let Some((restriction, directive_span)) = insert.style.ordered_directive_restriction()
    {
        let diagnostic = templates::invalid_template_structure(
            InvalidTemplateStructureReason::OrderedConstruction { restriction },
            directive_span.or(insert.span),
        );
        return Err(match application_site {
            Some(site) => diagnostic.with_label(
                Some(site),
                Some(LabelDraftMessage::TemplateInsertApplication),
            ),
            None => diagnostic,
        }
        .into());
    }
    let insert_children = children_of_node(store, insert.root)?;
    let mut has_content = false;

    for child_id in insert_children {
        let Some(child_node) = store.get_node(child_id) else {
            return Err(internal_infrastructure_failure(
                "TIR slot routing: insert contribution child node ID was not present in the store.",
            ));
        };

        match &child_node.kind {
            // A stored text insert may carry the empty text sentinel from its
            // colon. For an ordered key this is presence, not a String member.
            TemplateIrNodeKind::Text { byte_len: 0, .. } if ordered => {}

            TemplateIrNodeKind::InsertContribution { template } => {
                collect_insert_contribution_content(
                    store,
                    *template,
                    child_node.span,
                    application_site,
                    schema,
                    contributions,
                )?;
            }

            // All other nodes are the helper's body content and fill the helper's
            // own target slot.
            _ => {
                contributions.push_authored_node(target, child_id, Some(argument));
                has_content = true;
            }
        }
    }
    contributions.record_presence(target, has_content);

    Ok(())
}

/// A group of loose TIR node IDs treated as one positional contribution chunk.
///
/// WHAT: holds one authored loose contribution as an ordered group of TIR node
///       IDs.
/// WHY: loose content must be coalesced into logical chunks before it is
///      assigned to positional slots, so body-level whitespace does not consume
///      positional slot positions.
struct LooseTirContribution {
    position: usize,
    nodes: Vec<usize>,
}

/// Resolves a loose contribution node, or reports a missing node as an internal failure.
fn loose_node_or_error(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
) -> ContributionResult<&TemplateIrNode> {
    store.get_node(node_id).ok_or_else(|| {
        internal_infrastructure_failure(
            "TIR slot routing: loose contribution node ID was not present in the store.",
        )
    })
}

/// Groups loose nodes before assigning positional keys. Layout before a separate
/// contribution belongs with that contribution. In `[row, item: [item]]`, this
/// keeps the space after `:` with the body rather than the positional head item.
fn collect_loose_tir_contributions(
    loose_nodes: Vec<usize>,
    authored: &[RoutedPayload],
    store: &TemplateIrStore,
    string_table: &StringTable,
    split_body_interpolations: bool,
) -> ContributionResult<Vec<LooseTirContribution>> {
    let mut chunks = Vec::new();
    let mut pending_nodes = Vec::new();
    let mut cursor = super::head_receiver::LooseSlotCursor::default();
    let mut pending_index = None;

    for loose in loose_nodes {
        let node = loose_node_or_error(store, authored[loose].node)?;
        let starts_new_chunk = matches!(
            &node.kind,
            TemplateIrNodeKind::ChildTemplate { .. }
                | TemplateIrNodeKind::Slot { .. }
                | TemplateIrNodeKind::Text {
                    origin: TemplateSegmentOrigin::Head,
                    ..
                }
                | TemplateIrNodeKind::DynamicExpression {
                    origin: TemplateSegmentOrigin::Head,
                    ..
                }
                | TemplateIrNodeKind::RetainedNumericIntake(
                    RetainedNumericIntakeRole::Expression {
                        origin: TemplateSegmentOrigin::Head,
                        ..
                    }
                )
        ) || split_body_interpolations
            && matches!(
                &node.kind,
                TemplateIrNodeKind::DynamicExpression { .. }
                    | TemplateIrNodeKind::RetainedNumericIntake(
                        RetainedNumericIntakeRole::Expression { .. }
                    )
            );

        use super::SlotContributionPart;
        let part = if starts_new_chunk {
            SlotContributionPart::Separate
        } else if tir_node_is_body_whitespace_only_text(node, string_table) {
            SlotContributionPart::Layout
        } else {
            SlotContributionPart::Run
        };
        let index = cursor.select(part);
        if let Some(pending) = pending_index.filter(|&pending| pending != index) {
            chunks.push(LooseTirContribution {
                position: pending,
                nodes: std::mem::take(&mut pending_nodes),
            });
        }
        pending_index = Some(index);
        pending_nodes.push(loose);
    }

    if let Some(position) = pending_index {
        chunks.push(LooseTirContribution {
            position,
            nodes: pending_nodes,
        });
    }

    Ok(chunks)
}

/// Ends a pending loose content run at an explicit insert.
///
/// WHAT: removes a trailing run of body-origin whitespace-only text nodes from
///       the pending loose content.
/// WHY: the run only separates the insert from whatever precedes it, so it is
///      formatting rather than a loose contribution. Dropping it keeps
///      formatting whitespace out of routed content without splitting meaningful
///      authored text.
fn discard_trailing_body_whitespace(
    loose_nodes: &mut Vec<usize>,
    authored: &[RoutedPayload],
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> ContributionResult<()> {
    while let Some(loose) = loose_nodes.last() {
        let node = loose_node_or_error(store, authored[*loose].node)?;

        if !tir_node_is_body_whitespace_only_text(node, string_table) {
            break;
        }

        loose_nodes.pop();
    }

    Ok(())
}

/// Reports whether a loose chunk is only body-level formatting whitespace.
///
/// WHAT: requires every node to be a `Body`-origin `Text` node whose full spelling
///       trims to nothing.
/// WHY: body whitespace separates head items and is formatting, while a `Head`-origin
///      text node came from an authored head expression such as `" "` and is real
///      contribution content even when it is blank.
fn tir_nodes_are_body_whitespace_only_text(
    nodes: &[usize],
    authored: &[RoutedPayload],
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> ContributionResult<bool> {
    if nodes.is_empty() {
        return Ok(false);
    }

    for loose in nodes {
        let node = loose_node_or_error(store, authored[*loose].node)?;

        if !tir_node_is_body_whitespace_only_text(node, string_table) {
            return Ok(false);
        }
    }

    Ok(true)
}

/// Reports whether one TIR node is body-level formatting whitespace.
fn tir_node_is_body_whitespace_only_text(
    node: &TemplateIrNode,
    string_table: &StringTable,
) -> bool {
    let TemplateIrNodeKind::Text { text, origin, .. } = &node.kind else {
        return false;
    };

    *origin == TemplateSegmentOrigin::Body
        && super::super::is_layout_text(string_table.resolve(*text))
}
