//! Focused invariants for compact overlay dimensions and value contexts.

use std::mem::size_of;

use super::super::ids::TemplateIrId;
use super::super::overlays::{
    TemplateViewContext, TirExpressionOverlay, TirExpressionOverlayId, TirSlotResolution,
    TirSlotResolutionKind, TirSlotResolutionOverlay, TirSlotResolutionOverlayId,
};
use super::super::refs::{TemplateTirChildReference, TemplateTirReference};
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::ast::templates::tir::ids::SlotOccurrenceId;

#[test]
fn optional_overlay_ids_are_compact_nonzero_indices() {
    assert_eq!(
        size_of::<Option<TirExpressionOverlayId>>(),
        size_of::<u32>()
    );
    assert_eq!(
        size_of::<Option<TirSlotResolutionOverlayId>>(),
        size_of::<u32>()
    );

    assert_eq!(TirExpressionOverlayId::new(0).index(), 0);
    assert_eq!(TirSlotResolutionOverlayId::new(7).index(), 7);
}

#[test]
fn view_context_and_reference_layouts_are_pinned() {
    assert_eq!(size_of::<TemplateViewContext>(), 8);
    assert_eq!(size_of::<TemplateTirReference>(), 16);
    assert_eq!(size_of::<TemplateTirChildReference>(), 16);
}

#[test]
fn empty_context_is_the_default_value() {
    assert_eq!(
        TemplateViewContext::default(),
        TemplateViewContext {
            expression_overlay: None,
            slot_resolution: None,
        }
    );
}

#[test]
fn overlay_payload_ids_index_typed_store_entries() {
    let mut store = super::super::store::TemplateIrStore::new();
    let expression = store
        .allocate_expression_overlay(TirExpressionOverlay::default())
        .expect("test overlay allocation");
    let slot = store
        .allocate_slot_resolution_overlay(TirSlotResolutionOverlay::default())
        .expect("test overlay allocation");

    assert_eq!(store.expression_overlay(expression).map(|_| ()), Some(()));
    assert_eq!(store.slot_resolution_overlay(slot).map(|_| ()), Some(()));
}

#[test]
fn slot_resolution_payload_preserves_replay_sources() {
    let source = TemplateIrId::new(3);
    let resolution = TirSlotResolution::resolved(SlotKey::Default, vec![source]);

    assert_eq!(
        resolution.kind,
        TirSlotResolutionKind::Resolved {
            sources: vec![source],
        }
    );
}

#[test]
fn slot_payloads_lookup_occurrences() {
    let slot_source = TemplateIrId::new(1);
    let slot_overlay = TirSlotResolutionOverlay {
        resolutions: vec![(
            SlotOccurrenceId::new(0),
            TirSlotResolution::resolved(SlotKey::Default, vec![slot_source]),
        )],
    };
    assert!(
        slot_overlay
            .resolution_for_occurrence(SlotOccurrenceId::new(0))
            .is_some()
    );
}
