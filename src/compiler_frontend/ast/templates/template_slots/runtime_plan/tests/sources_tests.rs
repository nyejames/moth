//! Runtime contribution source planning tests.
//!
//! WHAT: pins routed-presence handling when a slot target has no authored nodes.
//! WHY: an explicitly empty contribution must keep suppressing the occurrence
//!      default on the runtime path, which is source-driven.

use super::super::types::RuntimeSlotContributionSourceDraft;
use super::build_tir_native_contribution_sources;
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, TemplateIrNodeKind, TemplateIrStore, TirCopyState, TirSlotContributions,
    TirSlotSchema,
};
use crate::compiler_frontend::symbols::string_interning::StringTable;

#[test]
fn routed_empty_named_target_still_plans_one_presence_source() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("title");
    let mut store = TemplateIrStore::new();
    let mut copy_state = TirCopyState::new();
    let mut schema = TirSlotSchema::default();
    schema.record_key(&SlotKey::Named(name), ConstructionOutput::Text, None, true);

    // `[$in title:]` records routing presence without producing a node.
    let mut contributions = TirSlotContributions::default();
    contributions.extend_nodes(&SlotKey::Named(name), []);

    let sources: Vec<RuntimeSlotContributionSourceDraft> = build_tir_native_contribution_sources(
        &schema,
        &contributions,
        &string_table,
        &mut store,
        &mut copy_state,
    )
    .expect("presence source planning should succeed");

    assert_eq!(sources.len(), 1, "routing presence must produce a source");
    assert_eq!(sources[0].source.target, SlotKey::Named(name));
    assert!(
        !sources[0].control_flow,
        "an empty presence source cannot be a control-flow root"
    );

    let render_root = store
        .get_node(sources[0].source.render_root)
        .expect("presence render root exists");
    let TemplateIrNodeKind::Sequence { children } = &render_root.kind else {
        panic!("presence source must use a neutral empty sequence render root");
    };
    assert!(children.is_empty());
}
