//! Fast-path regression for runtime slot plan materialization.
//!
//! WHAT: bounds marker retention for an ordinary named-slot application.
//! WHY: extra plan markers are dead retained nodes.

use super::materialize_tir_native_runtime_slot_plan;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrBuilder, TemplateIrNodeId, TemplateIrNodeKind, TemplateIrStore, TemplateIrSummary,
    TirSlotContributions, collect_tir_slot_layout,
};
use crate::compiler_frontend::symbols::string_interning::StringTable;

#[test]
fn named_application_keeps_only_site_markers() {
    let mut string_table = StringTable::new();
    let title = string_table.intern("title");
    let mut store = TemplateIrStore::new();

    let mut builder = TemplateIrBuilder::new(&mut store);
    let slot = builder.push_slot_node(SlotKey::Named(title), None);
    let root = builder.push_sequence_node(vec![slot], None);
    let wrapper = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary {
            slot_count: 1,
            ..TemplateIrSummary::empty()
        },
        None,
    );
    let contribution = builder.push_text_node(
        string_table.intern("hello"),
        "hello".len(),
        TemplateSegmentOrigin::Body,
        None,
    );

    let layout = collect_tir_slot_layout(&store, wrapper)
        .expect("the ordinary wrapper layout should collect");

    let mut contributions = TirSlotContributions::default();
    contributions.extend_nodes(&SlotKey::Named(title), [contribution]);

    materialize_tir_native_runtime_slot_plan(
        &mut store,
        wrapper,
        &layout.schema,
        &contributions,
        &string_table,
    )
    .expect("an ordinary runtime named-slot application should materialize");

    // Site planning needs at most one marker. A second marker would be an
    // unreachable plan-level node.
    let marker_count = (0..store.node_count())
        .filter_map(|index| store.get_node(TemplateIrNodeId::new(index)))
        .filter(|node| {
            matches!(
                &node.kind,
                TemplateIrNodeKind::RuntimeSlotContributionSource { .. }
            )
        })
        .count();
    assert!(
        marker_count <= 1,
        "an ordinary named-slot application must not retain extra markers"
    );
}
