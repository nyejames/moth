//! Routes fill payloads in authored order so runtime evaluation does not follow
//! placeholder order. Presence is separate because even an empty insert
//! suppresses defaults. Structural replay builds its per-key buckets on demand.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::const_execution::{
    EagerOrderedPublication, standalone_template_budget,
};
use crate::compiler_frontend::ast::const_values::store::StagedValueBudget;
use crate::compiler_frontend::ast::const_values::{ConstValueId, ConstValueStore};
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::generic_functions::construction_facts::GenericConstructionContext;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Template, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::tir::node::{
    RetainedNumericIntakeRole, TemplateIrNode, TemplateIrNodeKind,
};
use crate::compiler_frontend::ast::templates::tir::render_unit::build_aggregate_wrapper_candidate_root_from_tir_nodes;
use crate::compiler_frontend::ast::templates::tir::summary::summarize_existing_root;
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, RoutedSlotArgument, TemplateIrId, TemplateIrNodeId, TemplateIrStore,
    TemplateTirReference, TirSlotDeclaration,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidTemplateSlotReason, InvalidTemplateStructureReason,
    OrderedConstructionRestriction,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::folded_template::InsertCheck;
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::value_mode::ValueMode;
use std::rc::Rc;

use rustc_hash::FxHashMap;

use super::helpers::{
    children_of_node, internal_infrastructure_failure, unknown_slot_target_error,
    unroutable_loose_content_error,
};
use crate::compiler_frontend::ast::templates::tir::slot_layout::{
    IntakeRoot, IntakeRootEntry, TirSlotSchema, collect_intake_schema,
};

/// Typed result for slot-contribution routing.
type ContributionResult<T> = Result<T, TemplateError>;

/// The supplies one application has given to its value slots.
struct ValueSupplies<'a> {
    store: &'a TemplateIrStore,
    schema: &'a TirSlotSchema,
    sites: FxHashMap<SlotKey, Option<SourceSpan>>,
}

impl ValueSupplies<'_> {
    /// Records one supply, or reports the second beside the first.
    fn record(
        &mut self,
        argument: RoutedSlotArgument,
        span: Option<SourceSpan>,
    ) -> ContributionResult<()> {
        if !argument.is_value() {
            return Ok(());
        }
        let Some(first) = self.sites.insert(argument.key, span) else {
            return Ok(());
        };
        let draft = argument.value_error(
            InvalidTemplateSlotReason::DuplicateValue,
            span,
            self.store.site_owners(),
        );
        Err(draft
            .with_label(first, Some(LabelDraftMessage::EarlierSlotValue))
            .into())
    }

    /// Reports the first value, in key order, which has neither a supply nor a default.
    fn require_all(
        &self,
        application: Option<SourceSpan>,
        strings: &StringTable,
    ) -> ContributionResult<()> {
        for key in self.schema.ordered_slot_keys(strings) {
            if let Some(argument) = self.schema.routed_argument(key)
                && argument.is_required()
                && !self.sites.contains_key(&key)
            {
                return Err(argument
                    .value_error(
                        InvalidTemplateSlotReason::MissingValue,
                        application,
                        self.store.site_owners(),
                    )
                    .into());
            }
        }
        Ok(())
    }
}

/// Routes one direct root insert to its destination and types its payload.
///
/// WHAT: the same single-target routing an insert gets when applied to a wrapper, against the
///       builder's destination schema. `supplied` persists across one module's root inserts, so a
///       second supply to a single-value destination reports both sites.
/// Returns the typed payload, its authored starting site before typing wraps it, and a carrying
/// lane when the root must publish a collection as one value rather than flattening it.
#[allow(
    clippy::too_many_arguments,
    reason = "routing keeps the store, destination schema and typing resources apart"
)]
pub(in crate::compiler_frontend::ast::templates::tir) fn route_root_insert(
    store: &mut TemplateIrStore,
    insert: TemplateIrId,
    schema: &TirSlotSchema,
    supplied: &mut FxHashMap<SlotKey, Option<SourceSpan>>,
    expressions: &mut AstExpressionBuilder,
    environment: &mut TypeEnvironment,
    constants: &ConstValueStore,
    scope: &ScopeContext,
    strings: &StringTable,
) -> ContributionResult<(
    Vec<TemplateIrNodeId>,
    Option<SourceSpan>,
    Option<ConstructionOutput>,
)> {
    let mut contributions = TirSlotContributions {
        application_span: store.get_template(insert).and_then(|insert| insert.span),
        ..Default::default()
    };
    let mut values = ValueSupplies {
        store,
        schema,
        sites: std::mem::take(supplied),
    };
    let collected = collect_insert_contribution_content(
        store,
        insert,
        None,
        schema,
        &mut contributions,
        &mut values,
        strings,
    );
    *supplied = values.sites;
    collected?;
    let value_span = contributions
        .authored_nodes()
        .next()
        .and_then(|(_, node)| first_authored_span(store, node));
    let carrying_lane = if let [payload] = contributions.authored_nodes.as_mut_slice()
        && let Some(argument) = payload.argument
        && let Some(captured) = argument.capture_whole_collection(environment)
    {
        payload.argument = Some(captured);
        Some(captured.output())
    } else {
        None
    };
    // No loop body is pending at a root, so typing never returns a replacement.
    contributions.type_arguments(
        store,
        expressions,
        environment,
        constants,
        scope,
        strings,
        None,
    )?;
    let nodes = contributions
        .authored_nodes()
        .map(|(_, node)| node)
        .collect();
    Ok((nodes, value_span, carrying_lane))
}

/// The span of the first authored leaf below a routed payload. An empty body has none.
fn first_authored_span(store: &TemplateIrStore, root: TemplateIrNodeId) -> Option<SourceSpan> {
    let mut node = store.get_node(root)?;
    while let TemplateIrNodeKind::Sequence { children } = &node.kind
        && let Some(&first) = children.first()
    {
        node = store.get_node(first)?;
    }
    match node.kind {
        TemplateIrNodeKind::Text { byte_len: 0, .. } => None,
        _ => node.span,
    }
}

/// Routed payloads in authored order. A present key may have no payload.
#[derive(Debug, Default)]
pub(crate) struct TirSlotContributions {
    authored_nodes: Vec<RoutedPayload>,
    checks: Vec<SupplyChecks>,
    presence: FxHashMap<SlotKey, SlotPresence>,
    /// Each supply's open declarations, not the pieces that happen to render.
    /// Explicit inserts target only names; loose arguments target only positions or default.
    declarations: FxHashMap<SlotKey, Vec<Rc<TirSlotSchema>>>,
    /// First routed body supply and formatter site, excluding head arguments.
    escaped_body: Option<(usize, Option<SourceSpan>)>,
    pub(super) leaves_open_occurrences: bool,
    pub(super) check_required_calls: bool,
    /// Locates a supply which has no source of its own, such as a loop aggregate.
    pub(super) application_span: Option<SourceSpan>,
}

/// A supply can have no payload. Keep its position before layout removal
/// and joining, independent of the surviving nodes or destination bucket.
#[derive(Debug)]
struct SupplyChecks {
    start: usize,
    end: usize,
    argument: RoutedSlotArgument,
    value: ConstValueId,
    application: Option<SourceSpan>,
}

#[derive(Debug)]
struct RoutedPayload {
    ordinal: usize,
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
    #[cfg(test)]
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
            ordinal: self.authored_nodes.len(),
            target: Some(*target),
            argument,
            node,
        });
    }

    fn route_loose(&mut self, argument: RoutedSlotArgument, authored: usize) {
        let payload = &mut self.authored_nodes[authored];
        payload.target = Some(argument.key);
        payload.argument = Some(argument);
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

    /// Gives this application its own version of each source another application captured.
    ///
    /// A stored insert lends the same body nodes to every application of it, and each one
    /// evaluates that body for its own receiver.
    pub(super) fn detach_captured_sources(
        &mut self,
        store: &mut TemplateIrStore,
    ) -> ContributionResult<()> {
        for payload in &mut self.authored_nodes {
            let source = store.node_mut(payload.node)?;
            if source.ordered_slot_capture.is_some() {
                let own = TemplateIrNode {
                    ordered_slot_capture: None,
                    ..source.clone()
                };
                payload.node = store.push_node(own);
            }
        }
        Ok(())
    }

    /// Resolve composition only after each authored group has received its key.
    #[allow(
        clippy::too_many_arguments,
        reason = "typing borrows the disjoint owners of expressions, constants and TIR"
    )]
    pub(super) fn type_arguments(
        &mut self,
        store: &mut TemplateIrStore,
        expressions: &mut AstExpressionBuilder,
        environment: &mut TypeEnvironment,
        constants: &ConstValueStore,
        scope: &ScopeContext,
        strings: &StringTable,
        pending_loop_body: Option<&mut TemplateIrNodeId>,
    ) -> ContributionResult<Option<(TemplateIrNodeId, super::super::ConstructionOutput)>> {
        if let Some((start, span)) = self.escaped_body.take() {
            for payload in &mut self.authored_nodes[start..] {
                payload.node =
                    store.push_node(TemplateIrNode::escaped_body(vec![payload.node], span));
            }
        }
        self.join_text_bodies(store);
        let application_span = self.application_span;
        let mut typing = RoutedPayloadTyping {
            store,
            expressions,
            environment,
            scope,
            strings,
            application_span,
            leaves_open_occurrences: false,
            settled: None,
        };
        let mut type_payload = |typing: &mut RoutedPayloadTyping<'_>,
                                node,
                                receiving: RoutedSlotArgument,
                                is_argument: bool|
         -> ContributionResult<_> {
            typing.leaves_open_occurrences = false;
            let mut typed = typing.type_node(node, receiving, false)?;
            // A constructed named body is one supply. Its selected nodes can
            // omit a guard that still prevents sealing it as an optional value.
            if receiving.constructs_value() && self.declarations.contains_key(&receiving.key) {
                typing.leaves_open_occurrences = true;
            }
            if let Some(present) = receiving.present_body_type() {
                if typing.leaves_open_occurrences {
                    let span = typing.node(typed)?.span;
                    return Err(receiving
                        .value_error(
                            InvalidTemplateSlotReason::OptionalBodyReadsSlot,
                            span.or(application_span),
                            typing.store.site_owners(),
                        )
                        .into());
                }
                typed = typing.present_body(typed, receiving.output(), present)?;
            } else if receiving.constructs_value() && !typing.leaves_open_occurrences {
                typed = typing.bounded_body(typed, receiving.output())?;
            }
            // Even a hidden value consumes its source. Only expansion knows
            // which of the source's open slots survive into the next receiver.
            self.leaves_open_occurrences |=
                receiving.consumes_value() && typing.leaves_open_occurrences;
            if is_argument
                && typing.leaves_open_occurrences
                && receiving.consumes_value()
                && receiving.key.name().is_none()
            {
                let schema = collect_intake_schema(
                    typing.store,
                    [IntakeRootEntry {
                        root: IntakeRoot::Node(typed),
                        target: receiving.output(),
                    }],
                )?;
                if !schema.declarations.is_empty() {
                    self.declarations
                        .entry(receiving.key)
                        .or_default()
                        .push(Rc::new(schema));
                }
            }
            Ok(typed)
        };
        let mut checks = self.checks.drain(..).peekable();
        for payload in &mut self.authored_nodes {
            while let Some(supply) = checks.next_if(|s| s.start <= payload.ordinal) {
                typing.check_supply(constants, supply)?;
            }
            if typing
                .settled
                .as_ref()
                .is_some_and(|s| payload.ordinal >= s.end)
            {
                typing.settled = None;
            }
            let receiving = payload.argument.ok_or_else(|| {
                internal_infrastructure_failure("An authored payload has no receiving slot.")
            })?;
            payload.node = type_payload(&mut typing, payload.node, receiving, true)?;
        }
        for supply in checks {
            typing.check_supply(constants, supply)?;
        }
        typing.settled = None;
        // A numeric receiver may not have existed while the loop body was
        // parsed. Its final loose argument is the aggregate marker, not a
        // scalar contribution in the body. Use its selected slot exactly once.
        if let Some(body) = pending_loop_body {
            let aggregate = self.authored_nodes.last().ok_or_else(|| {
                internal_infrastructure_failure("A routed loop has no aggregate.")
            })?;
            let argument = aggregate.argument.ok_or_else(|| {
                internal_infrastructure_failure("A loop aggregate has no receiving slot.")
            })?;
            // Layout visits the body separately, before the aggregate wrapper.
            // Replaying the result must not duplicate the body's declarations.
            *body = type_payload(&mut typing, *body, argument.as_whole(false), false)?;
            return Ok(Some((aggregate.node, argument.loop_output(environment))));
        }
        Ok(None)
    }

    /// Joins the text runs of one constructed value. A value slot has a single supply, so every
    /// text payload for its key belongs to that body.
    fn join_text_bodies(&mut self, store: &mut TemplateIrStore) {
        let is_text = |payload: &RoutedPayload| {
            payload
                .argument
                .is_some_and(RoutedSlotArgument::constructs_text_value)
        };
        let mut first = 0;
        while let Some(payload) = self.authored_nodes.get(first) {
            let target = payload.target;
            let is_split = is_text(payload)
                && self.authored_nodes[first + 1..]
                    .iter()
                    .any(|later| later.target == target && is_text(later));
            if is_split {
                let span = store.get_node(payload.node).and_then(|node| node.span);
                let mut children = Vec::new();
                let mut index = 0;
                self.authored_nodes.retain(|payload| {
                    let joins = index >= first && payload.target == target && is_text(payload);
                    if joins {
                        children.push(payload.node);
                    }
                    index += 1;
                    !joins || children.len() == 1
                });
                self.authored_nodes[first].node = store.push_node(TemplateIrNode::new(
                    TemplateIrNodeKind::Sequence { children },
                    span,
                ));
            }
            first += 1;
        }
    }

    /// Substitute simultaneously in receiver order. Guarding a read suppresses
    /// its forwarding only when that guard's key is absent. Never test a guard
    /// introduced by a supply against the application that introduced it.
    /// An omitted collecting fallback is checked at this same boundary, before
    /// either structural expansion or runtime planning can erase its occurrence.
    pub(super) fn resolve_declarations(
        &self,
        schema: &TirSlotSchema,
        constants: &ConstValueStore,
        store: &TemplateIrStore,
    ) -> ContributionResult<Option<Rc<[TirSlotDeclaration]>>> {
        use TirSlotDeclaration::{EndGuard, Guard, Read};
        if self.declarations.is_empty() && !schema.has_collecting_fallback {
            return Ok(None);
        }
        // Reads can multiply a range even when selection emits no pieces.
        // Bound both work and storage independently of the rendered output.
        let (_, work) = standalone_template_budget(constants, self.application_span);
        let mut budget = EagerOrderedPublication::new(&work, self.application_span);
        let mut result = Vec::new();
        let mut skipped = 0;
        for event in &schema.declarations {
            // An absent guard suppresses substitution, not the cost of finding its end.
            budget.step()?;
            match event {
                Guard { key, .. } if skipped != 0 || !self.slot_has_routed_presence(key) => {
                    skipped += 1
                }
                EndGuard if skipped != 0 => skipped -= 1,
                Read {
                    key,
                    receiver,
                    inherited,
                    fallback,
                } if skipped == 0 => {
                    if !self.slot_has_routed_presence(key) {
                        // Replay splices members. Bounds belong to the completed
                        // construction, not to agreement between the two lanes.
                        if let Some(fallback) = fallback
                            && let ConstructionOutput::Ordered { element_type, .. } =
                                receiver.output
                            && !matches!(fallback, ConstructionOutput::Ordered { element_type: source, .. } if *source == element_type)
                        {
                            return Err(receiver
                                .argument_mismatch(
                                    key,
                                    fallback.result_type(),
                                    false,
                                    self.application_span,
                                    store.site_owners(),
                                )
                                .into());
                        }
                        continue;
                    }
                    if let Some(fills) = self.declarations.get(key) {
                        for fill in fills {
                            for event in &fill.declarations {
                                budget.step()?;
                                budget.push(
                                    &mut result,
                                    event.in_lane(receiver.output, *inherited),
                                )?;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if result.is_empty() {
            return Ok(None);
        }
        let scratch = result.capacity() * std::mem::size_of::<TirSlotDeclaration>();
        budget.charge_scratch(std::mem::size_of_val(result.as_slice()))?;
        let declarations = Rc::from(result);
        budget.release_scratch(scratch);
        budget.commit();
        Ok(Some(declarations))
    }

    /// Build per-key buckets only for structural expansion. Runtime sites use the
    /// already-materialized source plan; guards read presence without an index.
    pub(crate) fn replay_buckets<'a>(&'a self, schema: &'a TirSlotSchema) -> TirSlotReplay<'a> {
        let mut replay = TirSlotReplay {
            routes: self,
            schema,
            default_nodes: Vec::new(),
            named_nodes: FxHashMap::default(),
            positional_nodes: FxHashMap::default(),
        };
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

/// Within one supply the receiving argument and scope are fixed. Each authored
/// occurrence is checked in order, but all its selected copies (including loop
/// trips) use the same role for the same effective type and evidence.
struct SettledMembers {
    end: usize,
    roles: FxHashMap<(TypeId, bool), Option<OrderedContributionRole>>,
    held: usize,
    budget: EagerOrderedPublication,
}

struct RoutedPayloadTyping<'a> {
    store: &'a mut TemplateIrStore,
    expressions: &'a mut AstExpressionBuilder,
    environment: &'a mut TypeEnvironment,
    scope: &'a ScopeContext,
    strings: &'a StringTable,
    /// Locates a loop aggregate, which has no source of its own.
    application_span: Option<SourceSpan>,
    leaves_open_occurrences: bool,
    settled: Option<SettledMembers>,
}

impl RoutedPayloadTyping<'_> {
    fn check_supply(
        &mut self,
        constants: &ConstValueStore,
        supply: SupplyChecks,
    ) -> ContributionResult<()> {
        self.settled = None;
        let stored = super::super::insert_checks::contract(constants, supply.value);
        let (_, work) = standalone_template_budget(constants, supply.application);
        let mut settled = SettledMembers {
            end: supply.end,
            roles: FxHashMap::default(),
            held: 0,
            budget: EagerOrderedPublication::new(&work, supply.application),
        };
        for (index, check) in stored.pattern().checks.iter().enumerate() {
            settled.budget.step()?;
            // A donor's offsets are not generic role keys in the consumer.
            // Attach the authored site only when reporting a mismatch.
            self.check_operand(supply.argument, check, &mut settled)
                .map_err(|error| {
                    error.map_diagnostic(|mut draft| {
                        let site = stored.sites().map(|sites| &sites.checks[index]);
                        draft.set_primary_span(site.and_then(|s| s.span).or(supply.application));
                        if let Some(site) = site
                            && site.span.is_some()
                            && let Some(owner) = &site.owner
                        {
                            draft = draft.with_primary_frozen_identity_handle(owner.clone());
                        }
                        if let Some(application) = supply.application
                            && site
                                .is_some_and(|s| s.owner.is_some() || s.span != Some(application))
                        {
                            draft = draft.with_label(
                                Some(application),
                                Some(LabelDraftMessage::TemplateInsertApplication),
                            );
                        }
                        draft
                    })
                })?;
        }
        self.settled = Some(settled);
        Ok(())
    }

    fn check_operand(
        &self,
        argument: RoutedSlotArgument,
        check: &InsertCheck<TypeId>,
        settled: &mut SettledMembers,
    ) -> ContributionResult<()> {
        use super::super::MemberEvidence;
        let exact = argument.exact_type().is_some();
        let ordered = argument.output().is_ordered();
        let reason = match check {
            InsertCheck::Control if exact => Some(InvalidTemplateSlotReason::ControlledValue),
            InsertCheck::Stream(_) | InsertCheck::Collecting if exact => {
                Some(InvalidTemplateSlotReason::ValueBodyNotOneExpression)
            }
            InsertCheck::Raw if exact && argument.takes_one_expression() => {
                Some(InvalidTemplateSlotReason::ValueBodyNotOneExpression)
            }
            _ => None,
        };
        if let Some(reason) = reason {
            return Err(argument
                .value_error(reason, None, self.store.site_owners())
                .into());
        }
        match check {
            InsertCheck::Control | InsertCheck::Collecting => {}
            InsertCheck::Raw if ordered => {
                return self.restricted(
                    argument,
                    OrderedConstructionRestriction::RawText,
                    true,
                    None,
                );
            }
            InsertCheck::Raw => {}
            InsertCheck::Restricted {
                restriction,
                guard_body,
            } if ordered => return self.restricted(argument, *restriction, *guard_body, None),
            InsertCheck::Restricted { .. } => {}
            InsertCheck::Member { ty, read, present } => {
                let payload = if *present {
                    argument.present_payload(*ty, self.environment)
                } else {
                    None
                };
                let ty = payload.unwrap_or(*ty);
                // A present payload replays as a captured expression. A read
                // whose receiver takes the option itself stays a slot read.
                let read = *read && payload.is_none();
                let role = self.resolve_member(argument, ty, read, None)?;
                if !settled.roles.contains_key(&(ty, read)) {
                    settled
                        .budget
                        .reserve_map(&mut settled.roles, &mut settled.held)?;
                    settled.roles.insert((ty, read), role);
                }
            }
            InsertCheck::Stream(_) if !argument.consumes_value() => {}
            InsertCheck::Stream(output) => {
                // Replay appends each member directly. It cannot turn a member
                // that happens to be a collection into another splice.
                let ty = match ConstructionOutput::from_pattern_output(output) {
                    ConstructionOutput::Ordered { element_type, .. } => element_type,
                    // Text replay writes to a text buffer, never one String member.
                    _ if ordered => {
                        return self.restricted(
                            argument,
                            OrderedConstructionRestriction::RawText,
                            true,
                            None,
                        );
                    }
                    _ => self.environment.builtins().string,
                };
                let role = argument.member_role(
                    ty,
                    MemberEvidence::Read,
                    self.environment,
                    self.scope,
                    None,
                )?;
                if ordered && role != Some(OrderedContributionRole::StoreOne) {
                    return Err(argument
                        .argument_mismatch(ty, false, None, self.scope)
                        .into());
                }
            }
        }
        Ok(())
    }

    fn resolve_member(
        &self,
        argument: RoutedSlotArgument,
        ty: TypeId,
        read: bool,
        span: Option<SourceSpan>,
    ) -> ContributionResult<Option<OrderedContributionRole>> {
        use super::super::MemberEvidence;
        #[cfg(test)]
        if argument
            .key
            .name()
            .is_some_and(|name| self.strings.resolve(name) == "joint_settlement_probe")
        {
            super::super::insert_checks::TEST_MEMBERS
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let evidence = if read {
            MemberEvidence::Read
        } else {
            MemberEvidence::Value
        };
        argument.member_role(ty, evidence, self.environment, self.scope, span)
    }

    fn restricted(
        &self,
        argument: RoutedSlotArgument,
        restriction: OrderedConstructionRestriction,
        text: bool,
        span: Option<SourceSpan>,
    ) -> ContributionResult<()> {
        if text {
            argument.contribution_role(
                self.environment.builtins().string,
                self.environment,
                self.scope,
                span,
            )?;
        }
        Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::OrderedConstruction { restriction },
            span,
        )
        .into())
    }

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
            TemplateIrNodeKind::ChildTemplate { reference } => {
                let child = self
                    .store
                    .get_template(reference.root)
                    .ok_or_else(|| internal_infrastructure_failure("A routed child was absent."))?;
                child.runtime_slot_plan.is_none() && child.summary.has_open_slots_or_guards()
            }
            // The walk below types a control's body. Its slot source is a read of its own.
            kind => match kind.slot_source_root() {
                Some(source) => {
                    summarize_existing_root(self.store, source)?.has_open_slots_or_guards()
                }
                None => false,
            },
        };
        self.leaves_open_occurrences |= has_open_occurrences;
        let node = self.node(id)?;
        if node.escape_html && argument.output().is_ordered() {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::OrderedConstruction {
                    restriction: OrderedConstructionRestriction::Formatter,
                },
                node.span.or(self.application_span),
            )
            .into());
        }
        if argument.exact_type().is_some() {
            let reason = match &node.kind {
                TemplateIrNodeKind::Text { text, origin, .. }
                    if argument.takes_one_expression()
                        && *origin == TemplateSegmentOrigin::Body
                        && !super::super::is_layout_text(self.strings.resolve(*text)) =>
                {
                    Some(InvalidTemplateSlotReason::ValueBodyNotOneExpression)
                }
                TemplateIrNodeKind::Slot { placeholder } if placeholder.parameter.is_none() => {
                    Some(InvalidTemplateSlotReason::ValueBodyNotOneExpression)
                }
                // An open read has no whole form, so forwarding one keeps the body.
                TemplateIrNodeKind::DynamicExpression { .. }
                    if argument.body_needs_whole_argument(self.environment)
                        && !self
                            .scope
                            .generic_construction
                            .as_ref()
                            .is_some_and(GenericConstructionContext::replays_checked_body) =>
                {
                    Some(InvalidTemplateSlotReason::ValueNeedsWholeArgument)
                }
                TemplateIrNodeKind::AggregateOutput if !argument.accepts_aggregate() => {
                    Some(InvalidTemplateSlotReason::ControlledValue)
                }
                TemplateIrNodeKind::SuppliedGuard { .. }
                | TemplateIrNodeKind::Conditional { .. }
                | TemplateIrNodeKind::Loop { .. } => {
                    Some(InvalidTemplateSlotReason::ControlledValue)
                }
                TemplateIrNodeKind::RetainedNumericIntake(role)
                    if !matches!(role, RetainedNumericIntakeRole::Expression { .. }) =>
                {
                    Some(InvalidTemplateSlotReason::ControlledValue)
                }
                _ => None,
            };
            if let Some(reason) = reason {
                return Err(argument
                    .value_error(
                        reason,
                        node.span.or(self.application_span),
                        self.store.site_owners(),
                    )
                    .into());
            }
        }
        let contributed = match &node.kind {
            TemplateIrNodeKind::Sequence { children } => {
                let mut replacement = None;
                for index in 0..children.len() {
                    let TemplateIrNodeKind::Sequence { children } = &self.node(id)?.kind else {
                        crate::compiler_bug!(
                            CompilerStage::AstConstruction,
                            "the routed sequence remains a sequence"
                        );
                    };
                    let child = children[index];
                    let typed = self.type_node(child, argument, false)?;
                    if typed != child && replacement.is_none() {
                        let TemplateIrNodeKind::Sequence { children } = &self.node(id)?.kind else {
                            crate::compiler_bug!(
                                CompilerStage::AstConstruction,
                                "the routed sequence remains a sequence"
                            );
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
            TemplateIrNodeKind::SuppliedGuard { key, body } => {
                let (key, body) = (*key, *body);
                let typed = self.type_node(body, argument, true)?;
                return if body == typed {
                    Ok(id)
                } else {
                    self.replace_kind(id, TemplateIrNodeKind::SuppliedGuard { key, body: typed })
                };
            }
            // A receiver applied by a control body is a value of its own.
            TemplateIrNodeKind::ChildTemplate { reference }
                if node.inherits_slot_contract
                    && !self
                        .store
                        .get_template(reference.root)
                        .is_some_and(|template| template.is_receiver_application) =>
            {
                let reference = *reference;
                let template = self.store.get_template(reference.root).ok_or_else(|| {
                    internal_infrastructure_failure("A routed control body was absent.")
                })?;
                if argument.output().is_ordered()
                    && let Some(restriction) = template.style.ordered_output_restriction()
                {
                    self.restricted(argument, restriction, is_guard_body, template.span)?;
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
                let derived = self
                    .store
                    .push_structurally_derived_template(reference.root, typed)?;
                if old_output != scratch {
                    let template = self.store.template_mut(derived)?;
                    template.output = scratch;
                    template.capacity_bound = None;
                }
                return self.replace_kind(
                    id,
                    TemplateIrNodeKind::ChildTemplate {
                        reference: reference.with_root(derived),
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
                self.restricted(
                    argument,
                    OrderedConstructionRestriction::RawText,
                    true,
                    node.span,
                )?;
                return Ok(id);
            }
            TemplateIrNodeKind::Text { .. } => self.environment.builtins().string,
            TemplateIrNodeKind::Slot { placeholder } => match placeholder.parameter {
                Some(parameter) if !placeholder.closed => {
                    let contributed = parameter.type_id;
                    if node.present_payload_binding.is_some()
                        && let Some(payload) =
                            argument.present_payload(contributed, self.environment)
                    {
                        let present =
                            self.store
                                .derive_present_payload(id, payload, self.expressions)?;
                        return self.type_node(present, argument, false);
                    }
                    contributed
                }
                _ => return Ok(id),
            },
            TemplateIrNodeKind::DynamicExpression { expression, .. } => {
                let contributed = self.expressions.view(*expression)?.value_type_id()?;
                if node.present_payload_binding.is_some()
                    && let Some(payload) = argument.present_payload(contributed, self.environment)
                {
                    let present =
                        self.store
                            .derive_present_payload(id, payload, self.expressions)?;
                    return self.type_node(present, argument, false);
                }
                contributed
            }
            TemplateIrNodeKind::ChildTemplate { reference } => self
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
                    crate::compiler_bug!(
                        CompilerStage::AstConstruction,
                        "the routed intake kind was just checked"
                    );
                };
                *routed_argument = Some(Box::new(argument));
                return Ok(id);
            }
            TemplateIrNodeKind::Conditional { .. }
            | TemplateIrNodeKind::Loop { .. }
            | TemplateIrNodeKind::RetainedNumericIntake(_) => {
                let (body, aggregate) = node.kind.control_roots().unwrap_or_else(|| {
                    crate::compiler_bug!(
                        CompilerStage::AstConstruction,
                        "non-expression control at {id:?} has no body"
                    )
                });
                let typed = self.type_node(body, argument, false)?;
                let routed = self.routed_loop_aggregate(id, aggregate, argument)?;
                if body == typed && aggregate == routed {
                    return Ok(id);
                }
                let node = self.node(id)?.clone();
                return super::schema::derive_slot_control(self.store, id, node, typed, routed);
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
        let read = matches!(node.kind, TemplateIrNodeKind::Slot { .. });
        let role = match self
            .settled
            .as_ref()
            .and_then(|s| s.roles.get(&(contributed, read)))
        {
            Some(role) => *role,
            None => self.resolve_member(argument, contributed, read, span)?,
        };
        // The root publishes this complete operand even if an inline render would emit nothing.
        let keep_whole =
            !node.ordinary_head_item && argument.stores_whole_collection(self.environment);
        let id = match argument.exact_type() {
            Some(exact) if exact != contributed => {
                let origin = match &self.node(id)?.kind {
                    TemplateIrNodeKind::DynamicExpression { origin, .. } => *origin,
                    // An open read has no value to wrap until its own application.
                    _ if self.leaves_open_occurrences => {
                        return Err(argument
                            .argument_mismatch(contributed, false, span, self.scope)
                            .into());
                    }
                    // The construction becomes one completed value, not an inline render.
                    _ => TemplateSegmentOrigin::Head,
                };
                self.wrapped_in_option(id, exact, origin)?
            }
            _ if role == original_role && !keep_whole => return Ok(id),
            _ => id,
        };
        let mut typed = self.node(id)?.clone();
        typed.ordered_role = role;
        typed.ordinary_head_item |= keep_whole;
        Ok(self.store.push_node(typed))
    }

    /// Keeps the body of a fixed-capacity value as one construction. Its own bound is
    /// proved where it is supplied, whichever reads the wrapper keeps.
    fn bounded_body(
        &mut self,
        body: TemplateIrNodeId,
        output: ConstructionOutput,
    ) -> ContributionResult<TemplateIrNodeId> {
        if self
            .environment
            .collection_fixed_capacity(output.result_type())
            .is_none()
        {
            return Ok(body);
        }
        let id = super::schema::contribution_boundary(self.store, body, output)?;
        if output.is_ordered() {
            self.store
                .set_ordered_role(id, OrderedContributionRole::SpliceElements)?;
        }
        Ok(id)
    }

    /// Wraps the completed collection of an `[in key: ...]` body as one present option.
    fn present_body(
        &mut self,
        body: TemplateIrNodeId,
        output: ConstructionOutput,
        present: TypeId,
    ) -> ContributionResult<TemplateIrNodeId> {
        let child = super::schema::contribution_boundary(self.store, body, output)?;
        // The enclosing application proves this bound, so lowering can reserve it.
        if let Some(capacity) = self
            .environment
            .collection_fixed_capacity(output.result_type())
            && let TemplateIrNodeKind::ChildTemplate { reference } = self.node(child)?.kind
        {
            self.store.set_capacity_bound(reference.root, capacity)?;
        }
        let id = self.wrapped_in_option(child, present, TemplateSegmentOrigin::Head)?;
        self.store
            .set_ordered_role(id, OrderedContributionRole::StoreOne)?;
        Ok(id)
    }

    /// Rebuilds one complete contribution as a present value of an option type.
    fn wrapped_in_option(
        &mut self,
        id: TemplateIrNodeId,
        option: TypeId,
        origin: TemplateSegmentOrigin,
    ) -> ContributionResult<TemplateIrNodeId> {
        let node = self.node(id)?;
        let span = node.span;
        let value = match &node.kind {
            TemplateIrNodeKind::DynamicExpression { expression, .. } => {
                self.expressions.own(*expression)
            }
            TemplateIrNodeKind::ChildTemplate { reference } if !self.leaves_open_occurrences => {
                let output = self
                    .store
                    .get_template(reference.root)
                    .ok_or_else(|| internal_infrastructure_failure("A routed child was absent."))?
                    .output;
                let template = Template {
                    tir_reference: TemplateTirReference {
                        root: reference.root,
                        phase: reference.phase,
                        context: reference.context,
                    },
                    span,
                    body_only_directive_span: None,
                };
                self.expressions.typed_template(
                    template,
                    output.result_type(),
                    ValueMode::ImmutableOwned,
                )?
            }
            _ => {
                return Err(internal_infrastructure_failure(
                    "Only a completed value can be wrapped in an option.",
                ));
            }
        };
        let value = self.expressions.coerced(value, option)?.id();
        let site_id = self.store.next_expression_site_id();
        Ok(self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::DynamicExpression {
                expression: value,
                origin,
                site_id,
            },
            span,
        )))
    }

    /// Selects the aggregate wrapper a control needs in its receiving slot.
    ///
    /// An ordered loop streams its members and has no wrapper. A text loop replays its joined
    /// output through one, whose identity form is a single aggregate marker. A stored collection
    /// loop gains that marker here: runtime lowering would otherwise drop everything it renders.
    fn routed_loop_aggregate(
        &mut self,
        control: TemplateIrNodeId,
        aggregate: Option<TemplateIrNodeId>,
        argument: RoutedSlotArgument,
    ) -> ContributionResult<Option<TemplateIrNodeId>> {
        let is_ordered = argument.output().is_ordered();
        let Some(wrapper) = aggregate else {
            let is_loop = matches!(self.node(control)?.kind, TemplateIrNodeKind::Loop { .. });
            return if is_loop && !is_ordered {
                build_aggregate_wrapper_candidate_root_from_tir_nodes(&[], self.store).map(Some)
            } else {
                Ok(None)
            };
        };
        if !is_ordered {
            return Ok(aggregate);
        }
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
    pub(super) schema: &'a TirSlotSchema,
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
    let mut values = ValueSupplies {
        store,
        schema,
        sites: FxHashMap::default(),
    };
    let mut loose_nodes = Vec::new();
    let mut has_explicit_inserts = false;
    // The loose run after the most recent explicit insert, when no later insert
    // has replaced it. Routing removes insert boundaries from the loose stream,
    // so this marker keeps the boundary available until the run is classified.
    let mut loose_run_start_after_insert: Option<usize> = None;

    // Walk authored fill content exactly once. Explicit `in` helpers
    // (either as `InsertContribution` nodes or as `ChildTemplate` references to
    // a `SlotInsert` helper) are bucketed by target key; everything else becomes
    // loose content that flows into positional or default slots.
    // A formatter sharing the receiver's head must not turn the whole body
    // into one loose argument. Route the original children first, then carry
    // the escape onto each resulting text supply, never onto head arguments.
    let (head, body, directive) = if let Some((&last, head)) = fill_children.split_last()
        && let Some(TemplateIrNode {
            escape_html: true,
            kind: TemplateIrNodeKind::Sequence { children },
            span,
            ..
        }) = store.get_node(last)
    {
        (head, children.as_slice(), *span)
    } else {
        (fill_children, &[][..], None)
    };
    let mut body_start = None;
    for (index, &child_id) in head.iter().chain(body).enumerate() {
        if index == head.len() {
            body_start = Some(contributions.authored_nodes.len());
        }
        let Some(child_node) = store.get_node(child_id) else {
            return Err(internal_infrastructure_failure(
                "TIR slot routing: fill template child node ID was not present in the store.",
            ));
        };

        // Resolve an explicit slot-insert helper to its target key and body
        // template. Both `InsertContribution` nodes and `ChildTemplate`
        // references to a `SlotInsert` helper represent the same authored
        // named `in` construct at different TIR construction stages.
        let insert_info = match &child_node.kind {
            TemplateIrNodeKind::InsertContribution { template } => Some(*template),
            TemplateIrNodeKind::ChildTemplate { reference } => {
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
            // insert, so `[in note:] Go` would render both the formatting space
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
                schema,
                &mut contributions,
                &mut values,
                string_table,
            )?;

            // The loose run that follows this insert starts at the current end
            // of the loose stream.
            loose_run_start_after_insert = Some(loose_nodes.len());
        } else {
            loose_nodes.push(contributions.authored_nodes.len());
            contributions.authored_nodes.push(RoutedPayload {
                ordinal: contributions.authored_nodes.len(),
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
        !schema.positional_slots.is_empty() && !schema.is_portable_text()
            || schema.takes_loose_value(),
    )?;
    for mut chunk in loose_chunks {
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
            if argument.is_value() {
                // Layout around one supply is formatting, even for a character value.
                chunk.trim_layout(&contributions.authored_nodes, store, string_table)?;
                let Some(&first) = chunk.nodes.first() else {
                    continue;
                };
                let node = contributions.authored_nodes[first].node;
                values.record(argument, loose_node_or_error(store, node)?.span)?;
            }
            contributions
                .presence
                .insert(argument.key, SlotPresence::Content);
            for authored in chunk.nodes {
                let node = contributions.authored_nodes[authored].node;
                let is_text = matches!(
                    loose_node_or_error(store, node)?.kind,
                    TemplateIrNodeKind::Text { .. }
                );
                let argument = if is_text {
                    argument.for_raw_text()
                } else {
                    argument
                };
                contributions.route_loose(argument, authored);
            }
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

        chunk.trim_layout(&contributions.authored_nodes, store, string_table)?;
        let refused = chunk
            .nodes
            .first()
            .map(|&first| loose_node_or_error(store, contributions.authored_nodes[first].node))
            .transpose()?
            .and_then(|node| node.span);
        return Err(unroutable_loose_content_error(
            schema,
            refused.or(fill_span),
            store,
            string_table,
        )
        .into());
    }
    if let Some(start) = body_start {
        let retained_head = contributions.authored_nodes[..start]
            .iter()
            .filter(|payload| payload.target.is_some())
            .count();
        contributions.escaped_body = Some((retained_head, directive));
    }
    contributions
        .authored_nodes
        .retain(|payload| payload.target.is_some());
    values.require_all(fill_span, string_table)?;

    Ok(contributions)
}

/// A completed helper has one target. Its body is payload, not another
/// stream of contributions for this receiver.
fn collect_insert_contribution_content(
    store: &TemplateIrStore,
    insert_template_id: TemplateIrId,
    application_site: Option<SourceSpan>,
    schema: &TirSlotSchema,
    contributions: &mut TirSlotContributions,
    values: &mut ValueSupplies<'_>,
    strings: &StringTable,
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
        // Rebuilt helpers may be shared by several uses. Only the current
        // application identifies which receiver rejected this key.
        return Err(unknown_slot_target_error(target, application_site.or(insert.span)).into());
    };
    values.record(argument, application_site.or(insert.span))?;
    let ordered = argument.output().is_ordered();
    let Some(source) = insert
        .insert_route_source
        .for_receiver(insert_template_id, ordered)
    else {
        return Err(templates::invalid_template_slot(
            InvalidTemplateSlotReason::ImportedInsertNonTextOperand,
            None,
            None,
            application_site,
        )
        .into());
    };
    let insert = if source == insert_template_id {
        insert
    } else {
        insert_template(source)?
    };
    // A stored insert can flatten to zero nodes. Take its declaration range
    // once at the original source boundary, not once per surviving sibling.
    if argument.consumes_value() && insert.summary.has_open_slots_or_guards() {
        let facts = match store.completed_slot_schema(source, Default::default()) {
            Some(schema) => Rc::clone(schema),
            None => Rc::new(super::super::collect_tir_slot_schema(store, source)?),
        };
        if !facts.declarations.is_empty() {
            contributions.leaves_open_occurrences = true;
            contributions
                .declarations
                .entry(*target)
                .or_default()
                .push(facts);
        }
    }
    // A whole-operand insert supplies one separate contribution typed by its
    // completed value. Its operand is never the empty sentinel a body insert
    // uses to supply a key without content.
    let whole_operand = insert.insert_route_source.whole_operand();
    let argument = argument.as_whole(whole_operand);
    let start = contributions.authored_nodes.len();
    let record_checks = |contributions: &mut TirSlotContributions| {
        if let Some(value) = store.insert_contract(insert_template_id) {
            contributions.checks.push(SupplyChecks {
                start,
                end: contributions.authored_nodes.len(),
                argument,
                value,
                application: application_site,
            });
        }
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
    if argument.constructs_value() {
        // The body is one construction, so even an empty one supplies a present value.
        contributions.push_authored_node(target, insert.root, Some(argument));
        contributions.record_presence(target, true);
        record_checks(contributions);
        return Ok(());
    }
    let insert_children = children_of_node(store, &insert.root)?;
    let mut has_content = false;

    for &child_id in insert_children {
        let Some(child_node) = store.get_node(child_id) else {
            return Err(internal_infrastructure_failure(
                "TIR slot routing: insert contribution child node ID was not present in the store.",
            ));
        };

        // A stored text insert's empty colon sentinel supplies the key
        // without adding an ordered String member.
        if !whole_operand
            && ordered
            && matches!(
                child_node.kind,
                TemplateIrNodeKind::Text { byte_len: 0, .. }
            )
        {
            continue;
        }
        if argument.takes_one_expression() {
            if tir_node_is_body_whitespace_only_text(child_node, strings) {
                continue;
            }
            if has_content {
                return Err(argument
                    .value_error(
                        InvalidTemplateSlotReason::ValueBodyNotOneExpression,
                        child_node.span,
                        store.site_owners(),
                    )
                    .into());
            }
        }
        contributions.push_authored_node(target, child_id, Some(argument));
        has_content = true;
    }
    if !has_content && argument.takes_one_expression() {
        return Err(argument
            .value_error(
                InvalidTemplateSlotReason::ValueBodyNotOneExpression,
                application_site.or(insert.span),
                store.site_owners(),
            )
            .into());
    }
    record_checks(contributions);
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

impl LooseTirContribution {
    fn trim_layout(
        &mut self,
        authored: &[RoutedPayload],
        store: &TemplateIrStore,
        strings: &StringTable,
    ) -> ContributionResult<()> {
        let is_layout = |&loose: &usize| -> ContributionResult<bool> {
            let node = loose_node_or_error(store, authored[loose].node)?;
            Ok(tir_node_is_body_whitespace_only_text(node, strings))
        };
        while self.nodes.last().map(is_layout).transpose()? == Some(true) {
            self.nodes.pop();
        }
        while self.nodes.first().map(is_layout).transpose()? == Some(true) {
            self.nodes.remove(0);
        }
        Ok(())
    }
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
