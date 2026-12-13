//! Routes fill payloads in authored order so runtime evaluation does not follow
//! placeholder order. Presence is separate because even an empty insert
//! suppresses defaults. Structural replay builds its per-key buckets on demand.

use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::tir::node::{
    RetainedNumericIntakeRole, TemplateIrNode, TemplateIrNodeKind,
};
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrId, TemplateIrNodeId, TemplateIrStore,
};
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

use rustc_hash::FxHashMap;

use super::helpers::{
    children_of_node, extra_loose_content_without_default_slot_error,
    internal_infrastructure_failure, loose_content_without_default_slot_error,
    root_node_id_for_template, unknown_slot_target_error,
};
use crate::compiler_frontend::ast::templates::tir::slot_layout::TirSlotSchema;

/// Typed result for slot-contribution routing.
type ContributionResult<T> = Result<T, TemplateError>;

/// Routed payloads in authored order. A present key may have no payload.
#[derive(Debug, Default)]
pub(crate) struct TirSlotContributions {
    authored_nodes: Vec<RoutedPayload>,
    presence: FxHashMap<SlotKey, SlotPresence>,
}

#[derive(Debug)]
struct RoutedPayload {
    /// None while loose content is waiting for a positional or default target.
    target: Option<SlotKey>,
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
            self.push_authored_node(target, node);
        }
        self.record_presence(target, self.authored_nodes.len() != start);
    }

    fn record_presence(&mut self, target: &SlotKey, has_content: bool) {
        if has_content {
            self.presence.insert(target.clone(), SlotPresence::Content);
        } else {
            self.presence.entry(target.clone()).or_default();
        }
    }

    fn push_authored_node(&mut self, target: &SlotKey, node: TemplateIrNodeId) {
        self.authored_nodes.push(RoutedPayload {
            target: Some(target.clone()),
            node,
        });
    }

    fn route_loose_chunk(&mut self, target: &SlotKey, nodes: Vec<usize>) {
        self.presence.insert(target.clone(), SlotPresence::Content);
        for authored in nodes {
            self.authored_nodes[authored].target = Some(target.clone());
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

            let target_template = store.get_template(insert_template_id).ok_or_else(|| {
                internal_infrastructure_failure(
                    "TIR slot routing: slot-insert helper referenced a missing template.",
                )
            })?;

            let TemplateType::SlotInsert(target_key) = &target_template.kind else {
                return Err(internal_infrastructure_failure(
                    "TIR slot routing: slot-insert helper is not a SlotInsert template.",
                ));
            };

            if !schema.accepts_target(target_key) {
                return Err(
                    unknown_slot_target_error(target_key, target_template.span.to_owned()).into(),
                );
            }

            // The slot-insert helper is a routing marker: its body content fills
            // the target slot. Expand the helper's root children into the target
            // bucket so the composed tree contains the actual content, not the
            // marker node.
            collect_insert_contribution_content(
                store,
                insert_template_id,
                target_key,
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

    // Route loose content to positional slots first, then to the default slot.
    // Keep the closest positional slot receiving the next authored chunk.
    let loose_chunks = collect_loose_tir_contributions(
        loose_nodes,
        &contributions.authored_nodes,
        store,
        string_table,
    )?;
    let mut positional_slots = schema.positional_slots.iter();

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

        if let Some(&slot_index) = positional_slots.next() {
            contributions.route_loose_chunk(&SlotKey::Positional(slot_index), chunk.nodes);
            continue;
        }

        if schema.has_default_slot {
            contributions.route_loose_chunk(&SlotKey::Default, chunk.nodes);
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
    target: &SlotKey,
    schema: &TirSlotSchema,
    contributions: &mut TirSlotContributions,
) -> ContributionResult<()> {
    let insert_root = root_node_id_for_template(store, insert_template_id)?;
    let insert_children = children_of_node(store, insert_root)?;
    let mut has_content = false;

    for child_id in insert_children {
        let Some(child_node) = store.get_node(child_id) else {
            return Err(internal_infrastructure_failure(
                "TIR slot routing: insert contribution child node ID was not present in the store.",
            ));
        };

        match &child_node.kind {
            TemplateIrNodeKind::InsertContribution { template } => {
                let target_template = store.get_template(*template).ok_or_else(|| {
                    internal_infrastructure_failure(
                        "TIR slot routing: nested InsertContribution referenced a missing template.",
                    )
                })?;

                let TemplateType::SlotInsert(target_key) = &target_template.kind else {
                    return Err(internal_infrastructure_failure(
                        "TIR slot routing: nested InsertContribution referenced a template that is not a SlotInsert helper.",
                    ));
                };

                if !schema.accepts_target(target_key) {
                    return Err(unknown_slot_target_error(
                        target_key,
                        target_template.span.to_owned(),
                    )
                    .into());
                }

                collect_insert_contribution_content(
                    store,
                    *template,
                    target_key,
                    schema,
                    contributions,
                )?;
            }

            // All other nodes are the helper's body content and fill the helper's
            // own target slot.
            _ => {
                contributions.push_authored_node(target, child_id);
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

/// Groups loose TIR node IDs into logical contribution chunks.
///
/// WHAT: walks loose nodes in authored order and splits them into chunks.
///       A child template or head-origin contribution starts a new chunk,
///       including a head whose operand has not completed. Whitespace-only body text
///       before a new contribution is carried with that contribution; meaningful
///       body text stays as its own chunk.
/// WHY: whitespace handling stays local to TIR while preserving the existing
///      treatment of meaningful body text. In `[row, item: [item]]`, the
///      separator after `:` belongs to the default body contribution, not the
///      preceding positional head argument.
fn collect_loose_tir_contributions(
    loose_nodes: Vec<usize>,
    authored: &[RoutedPayload],
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> ContributionResult<Vec<LooseTirContribution>> {
    let mut chunks = Vec::new();
    let mut pending_nodes = Vec::new();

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
        );

        if starts_new_chunk {
            if pending_nodes.is_empty()
                || tir_nodes_are_body_whitespace_only_text(
                    &pending_nodes,
                    authored,
                    store,
                    string_table,
                )?
            {
                pending_nodes.push(loose);
                chunks.push(LooseTirContribution {
                    nodes: std::mem::take(&mut pending_nodes),
                });
                continue;
            }

            chunks.push(LooseTirContribution {
                nodes: std::mem::take(&mut pending_nodes),
            });
            chunks.push(LooseTirContribution { nodes: vec![loose] });
            continue;
        }

        pending_nodes.push(loose);
    }

    if !pending_nodes.is_empty() {
        chunks.push(LooseTirContribution {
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

    *origin == TemplateSegmentOrigin::Body && string_table.resolve(*text).trim().is_empty()
}
