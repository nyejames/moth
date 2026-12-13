//! TIR-native slot contribution routing.
//!
//! WHAT: partitions fill-template content into the slot buckets declared by a
//!       wrapper template's schema. Explicit `$in` helpers are routed
//!       by target key; remaining loose content is coalesced into chunks and
//!       assigned to positional slots first, then the default slot.
//!
//! WHY: this is the TIR-native routing phase. Separating routing from schema
//!      discovery and placeholder expansion keeps each file focused on one
//!      step of the composition pipeline.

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

use rustc_hash::{FxHashMap, FxHashSet};

use super::helpers::{
    children_of_node, extra_loose_content_without_default_slot_error,
    internal_infrastructure_failure, loose_content_without_default_slot_error,
    root_node_id_for_template, unknown_slot_target_error,
};
use crate::compiler_frontend::ast::templates::tir::slot_layout::TirSlotSchema;

/// Typed result for slot-contribution routing.
type ContributionResult<T> = Result<T, TemplateError>;

/// Partitioned TIR node IDs bucketed by slot target.
///
/// WHAT: holds the routed TIR content for each slot key.
/// WHY: TIR-native slot composition needs to partition fill content by target
///      slot before expanding placeholders or building runtime plans.
#[derive(Debug, Default)]
pub(crate) struct TirSlotContributions {
    pub(crate) default_nodes: Vec<TemplateIrNodeId>,
    pub(crate) named_nodes: FxHashMap<StringId, Vec<TemplateIrNodeId>>,
    pub(crate) positional_nodes: FxHashMap<usize, Vec<TemplateIrNodeId>>,
    /// Targets that received an explicit routing decision, even when the routed
    /// content was empty.
    ///
    /// WHAT: records slot presence independently of the contribution node list.
    /// WHY: an explicitly empty contribution (`[$in title:]`) still suppresses the
    ///      occurrence default, but an empty node list alone cannot distinguish that
    ///      from an unrouted slot.
    pub(crate) routed_targets: FxHashSet<SlotKey>,
}

impl TirSlotContributions {
    /// Appends routed nodes to the default-slot bucket.
    pub(crate) fn extend_default_nodes(&mut self, nodes: Vec<TemplateIrNodeId>) {
        self.routed_targets.insert(SlotKey::Default);
        self.default_nodes.extend(nodes);
    }

    /// Appends routed nodes to one named-slot bucket.
    pub(crate) fn extend_named_nodes(&mut self, name: StringId, nodes: Vec<TemplateIrNodeId>) {
        self.routed_targets.insert(SlotKey::Named(name));
        self.named_nodes.entry(name).or_default().extend(nodes);
    }

    /// Appends routed nodes to one positional-slot bucket.
    pub(crate) fn extend_positional_nodes(&mut self, index: usize, nodes: Vec<TemplateIrNodeId>) {
        self.routed_targets.insert(SlotKey::Positional(index));
        self.positional_nodes
            .entry(index)
            .or_default()
            .extend(nodes);
    }

    /// Appends routed nodes to the bucket selected by an explicit insert target.
    ///
    /// WHAT: dispatches one contribution list to the default, named or positional
    ///       bucket for `target`.
    /// WHY: explicit inserts occur both in fill content and inside helper bodies,
    ///      so one routing step keeps every insert path on the same bucket rules.
    fn extend_nodes_for_target(&mut self, target: &SlotKey, nodes: Vec<TemplateIrNodeId>) {
        match target {
            SlotKey::Default => self.extend_default_nodes(nodes),
            SlotKey::Named(name) => self.extend_named_nodes(*name, nodes),
            SlotKey::Positional(index) => self.extend_positional_nodes(*index, nodes),
        }
    }

    /// Returns whether routing decided this slot key, even when the decision was empty.
    ///
    /// WHAT: reports presence independently of rendered content.
    /// WHY: occurrence defaults fall back only when the slot was never routed. Callers
    ///      must not infer presence from a nonempty node list, because an explicit empty
    ///      contribution is still a routed contribution.
    pub(crate) fn slot_has_routed_presence(&self, key: &SlotKey) -> bool {
        self.routed_targets.contains(key) || !self.nodes_for_slot(key).is_empty()
    }

    /// Returns the routed node IDs for a given slot key.
    ///
    /// WHAT: looks up the bucket matching `key`, returning an empty slice when
    ///       the slot received no contributions.
    /// WHY: callers (placeholder expansion, runtime plan building) need a
    ///      uniform view of every slot's content, including empty slots.
    ///
    /// An empty slice does not prove the slot was unrouted. Callers deciding
    /// whether an occurrence default falls back must ask
    /// [`Self::slot_has_routed_presence`] instead.
    pub(crate) fn nodes_for_slot(&self, key: &SlotKey) -> &[TemplateIrNodeId] {
        match key {
            SlotKey::Default => &self.default_nodes,
            SlotKey::Named(name) => self
                .named_nodes
                .get(name)
                .map(|nodes| nodes.as_slice())
                .unwrap_or(&[]),
            SlotKey::Positional(index) => self
                .positional_nodes
                .get(index)
                .map(|nodes| nodes.as_slice())
                .unwrap_or(&[]),
        }
    }

    /// Drops routed payloads for keys that only `$supplied` guards consume.
    ///
    /// WHAT: moves each routed key's node bucket out when the schema records no value
    ///       consumer for it, keeping the key's routed presence, and returns the moved
    ///       payload nodes in authored order.
    /// WHY: a guard tests structural presence, so its body must still emit and later
    ///      named-only fills must still see the slot was addressed. The payload has no
    ///      occurrence that can render it, so splicing it into the composed tree or
    ///      copying it into runtime sources would evaluate work whose output cannot
    ///      appear. The caller keeps the returned nodes for const validation only. The
    ///      named bucket keeps an empty entry because named-only fills treat an empty
    ///      list as an explicit empty contribution, while a missing name means the slot
    ///      was never addressed.
    pub(crate) fn discard_presence_only_payloads(
        &mut self,
        schema: &TirSlotSchema,
    ) -> Vec<TemplateIrNodeId> {
        let mut discarded = Vec::new();
        // Disjoint field borrows: presence is read while the payload buckets are drained.
        for key in &self.routed_targets {
            if schema.has_value_consumer(key) {
                continue;
            }
            match key {
                SlotKey::Default => discarded.append(&mut self.default_nodes),
                SlotKey::Named(name) => {
                    discarded.append(self.named_nodes.entry(*name).or_default());
                }
                SlotKey::Positional(index) => {
                    if let Some(mut nodes) = self.positional_nodes.remove(index) {
                        discarded.append(&mut nodes);
                    }
                }
            }
        }
        // Keys come from a hash set, so their visit order is arbitrary. Node indices follow
        // parse order, so sorting by index restores the authored order and keeps the first
        // reported const diagnostic deterministic.
        discarded.sort_unstable_by_key(|node| node.index());
        discarded
    }
}

/// Routes already-collected fill nodes against a wrapper schema.
///
/// WHAT: buckets explicit `InsertContribution` nodes by their target slot key,
///       groups the remaining nodes into loose contribution chunks, and routes
///       those chunks to positional slots first, then the default slot.
///       Body formatting whitespace around explicit inserts is not routed.
/// WHY: head-chain composition has already collected the receiver's fill nodes,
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

            // Slots in fill content are slot declarations, not contributions.
            // They would only appear inside a wrapper, so they are ignored here.
            TemplateIrNodeKind::Slot { .. } => {
                continue;
            }

            // All other node kinds are loose content that must be grouped and
            // routed to positional/default slots.
            _ => {
                loose_nodes.push(child_id);
                continue;
            }
        };

        if let Some(insert_template_id) = insert_info {
            has_explicit_inserts = true;
            // An explicit insert ends any pending formatting-whitespace run.
            // Leaving the run pending would merge it with the content after the
            // insert, so `[$in note:] Go` would render both the formatting space
            // and the authored space.
            discard_trailing_body_whitespace(&mut loose_nodes, store, string_table)?;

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
            let contribution_nodes = collect_insert_contribution_content(
                store,
                insert_template_id,
                schema,
                &mut contributions,
            )?;

            contributions.extend_nodes_for_target(target_key, contribution_nodes);

            // The loose run that follows this insert starts at the current end
            // of the loose stream.
            loose_run_start_after_insert = Some(loose_nodes.len());
        } else {
            // ChildTemplate references that are not slot-insert helpers are
            // ordinary fill content.
            loose_nodes.push(child_id);
        }
    }

    // The run after the final explicit insert has no later insert to end it.
    // When that run is only body formatting whitespace, it would otherwise merge
    // backward into the meaningful text before the insert and render an extra
    // space. Classify it here while the insert boundary is still known.
    if let Some(run_start) = loose_run_start_after_insert
        && tir_nodes_are_body_whitespace_only_text(&loose_nodes[run_start..], store, string_table)?
    {
        loose_nodes.truncate(run_start);
    }

    // Route loose content to positional slots first, then to the default slot.
    // Keep the closest positional slot receiving the next authored chunk.
    let loose_chunks = collect_loose_tir_contributions(loose_nodes, store, string_table)?;
    let mut positional_slots = schema.positional_slots.iter();

    for chunk in loose_chunks {
        // Formatting whitespace around explicit inserts is not an authored loose
        // contribution. Routing it would consume a positional slot or mark the
        // default slot routed, suppressing an occurrence default the author never
        // addressed. Actual loose content, including explicit whitespace strings,
        // is unaffected.
        if has_explicit_inserts
            && tir_nodes_are_body_whitespace_only_text(&chunk.nodes, store, string_table)?
        {
            continue;
        }

        if let Some(&slot_index) = positional_slots.next() {
            contributions.extend_positional_nodes(slot_index, chunk.nodes);
            continue;
        }

        if schema.has_default_slot {
            contributions.extend_default_nodes(chunk.nodes);
            continue;
        }

        // Formatting whitespace carries no value when the wrapper has nowhere to
        // render loose content. Discard it while preserving diagnostics for every
        // meaningful loose contribution.
        if tir_nodes_are_body_whitespace_only_text(&chunk.nodes, store, string_table)? {
            continue;
        }

        if schema.positional_slots.is_empty() {
            return Err(loose_content_without_default_slot_error(fill_span).into());
        }

        return Err(extra_loose_content_without_default_slot_error(fill_span).into());
    }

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
    schema: &TirSlotSchema,
    contributions: &mut TirSlotContributions,
) -> ContributionResult<Vec<TemplateIrNodeId>> {
    let insert_root = root_node_id_for_template(store, insert_template_id)?;
    let insert_children = children_of_node(store, insert_root)?;
    let mut target_nodes = Vec::new();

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

                let nested_nodes =
                    collect_insert_contribution_content(store, *template, schema, contributions)?;
                contributions.extend_nodes_for_target(target_key, nested_nodes);
            }

            // Slot declarations do not appear inside a SlotInsert helper body.
            TemplateIrNodeKind::Slot { .. } => {}

            // All other nodes are the helper's body content and fill the helper's
            // own target slot.
            _ => {
                target_nodes.push(child_id);
            }
        }
    }

    Ok(target_nodes)
}

/// A group of loose TIR node IDs treated as one positional contribution chunk.
///
/// WHAT: holds one authored loose contribution as an ordered group of TIR node
///       IDs.
/// WHY: loose content must be coalesced into logical chunks before it is
///      assigned to positional slots, so body-level whitespace does not consume
///      positional slot positions.
struct LooseTirContribution {
    nodes: Vec<TemplateIrNodeId>,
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
    loose_nodes: Vec<TemplateIrNodeId>,
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> ContributionResult<Vec<LooseTirContribution>> {
    let mut chunks = Vec::new();
    let mut pending_nodes = Vec::new();

    for node_id in loose_nodes {
        let node = loose_node_or_error(store, node_id)?;
        let starts_new_chunk = matches!(
            &node.kind,
            TemplateIrNodeKind::ChildTemplate { .. }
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
                || tir_nodes_are_body_whitespace_only_text(&pending_nodes, store, string_table)?
            {
                pending_nodes.push(node_id);
                chunks.push(LooseTirContribution {
                    nodes: std::mem::take(&mut pending_nodes),
                });
                continue;
            }

            chunks.push(LooseTirContribution {
                nodes: std::mem::take(&mut pending_nodes),
            });
            chunks.push(LooseTirContribution {
                nodes: vec![node_id],
            });
            continue;
        }

        pending_nodes.push(node_id);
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
    loose_nodes: &mut Vec<TemplateIrNodeId>,
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> ContributionResult<()> {
    while let Some(node_id) = loose_nodes.last() {
        let node = loose_node_or_error(store, *node_id)?;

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
    nodes: &[TemplateIrNodeId],
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> ContributionResult<bool> {
    if nodes.is_empty() {
        return Ok(false);
    }

    for node_id in nodes {
        let node = loose_node_or_error(store, *node_id)?;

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
