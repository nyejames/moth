//! Focused coverage for reducer output accounting, ceilings and iteration charges.
//!
//! These tests build fold output states directly so they can observe the shared meter without
//! constructing a complete TIR template.

use super::*;
use crate::compiler_frontend::ast::const_values::store::{
    ConstAttemptCounters, ConstExecutionMeter, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::templates::template_folding::{
    TemplateOutputMeter, TemplateWorkBudget,
};
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[test]
fn template_iterations_consume_the_shared_work_meter() {
    let meter = Rc::new(RefCell::new(ConstExecutionMeter::default()));
    {
        let mut meter = meter.borrow_mut();
        meter.steps = 9;
        meter.limits.max_attempt_steps = 10;
        meter.limits.max_total_steps = 10;
    }
    let context = TirFoldContext {
        string_table: &mut StringTable::new(),
        expression_builder: &mut AstExpressionBuilder::new().expect("builder"),
        const_values: &mut ConstValueStore::default(),
        template_const_loop_iteration_limit: 10,
        template_output_limits: None,
        binding_charge: None,
        template_work: Some(TemplateWorkBudget {
            meter: Rc::clone(&meter),
            attempt: Rc::new(ConstAttemptCounters {
                steps: Cell::new(9),
                ..ConstAttemptCounters::default()
            }),
            span: None,
        }),
        bindings: vec![],
        source_scope: None,
        external_package_registry: None,
        required_call_rewriter: None,
        open_slot_loops: 0,
        eager_ordered_types: None,
    };
    charge_template_iteration(&context).expect("the final step is accepted");
    match charge_template_iteration(&context) {
        Err(TemplateError::Budget(exhaustion)) => {
            assert_eq!(exhaustion.category, ConstBudgetCategory::Work);
            assert_eq!(exhaustion.setting, Some("const_work_limit"));
            assert_eq!(exhaustion.limit, 10);
        }
        other => panic!("expected a typed work refusal, got {other:?}"),
    }
}

/// Output ceilings for a reducer test; one ceiling cap names both byte fields and both
/// piece fields so a row states only the limits it exercises.
fn limits(max_bytes: usize, max_structural_pieces: usize) -> TemplateOutputLimits {
    TemplateOutputLimits {
        max_bytes,
        byte_limit: max_bytes,
        max_structural_pieces,
        piece_limit: max_structural_pieces,
        span: None,
        meter: Rc::new(TemplateOutputMeter::default()),
    }
}

fn output_state_from(limits: TemplateOutputLimits) -> FoldOutputState {
    FoldOutputState::from_parts(
        String::new(),
        SyntheticInterfaceProvenance::empty(),
        Some(limits),
        false,
    )
}

fn projected_output_state_from(limits: TemplateOutputLimits) -> FoldOutputState {
    FoldOutputState::from_parts(
        String::new(),
        SyntheticInterfaceProvenance::empty(),
        Some(limits),
        true,
    )
}

fn output_state(max_bytes: usize, max_structural_pieces: usize) -> FoldOutputState {
    output_state_from(limits(max_bytes, max_structural_pieces))
}

fn projected_output_state(max_bytes: usize, max_structural_pieces: usize) -> FoldOutputState {
    projected_output_state_from(limits(max_bytes, max_structural_pieces))
}

fn retained_bytes(state: &FoldOutputState) -> usize {
    state
        .limits
        .as_ref()
        .expect("bounded test output state")
        .meter
        .retained_bytes
        .get()
}

fn retained_pieces(state: &FoldOutputState) -> usize {
    state
        .limits
        .as_ref()
        .expect("bounded test output state")
        .meter
        .retained_pieces
        .get()
}

#[test]
fn bounded_provenance_checks_heap_bytes_before_retaining_facts() {
    let provenance = SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "project",
        "displayName",
    ));
    let bytes = provenance.cloned_allocation_bytes();

    let mut output = output_state(bytes, 0);
    output.record_selected_provenance(&provenance).unwrap();
    output.record_selected_provenance(&provenance).unwrap();
    assert_eq!(output.provenance, provenance);
    assert_eq!(retained_bytes(&output), bytes);

    // A positioned projection must fit both allocations before changing the semantic result.
    let mut projection = projected_output_state(2 * bytes - 1, 1);
    assert!(matches!(
        projection.record_selected_provenance(&provenance),
        Err(TemplateError::Budget(_))
    ));
    assert!(projection.provenance.is_empty());
    assert!(projection.projection_pieces.as_ref().unwrap().is_empty());
}

#[test]
fn nested_fold_checks_the_parent_provenance_copy_before_merging() {
    let provenance = SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "project",
        "displayName",
    ));
    let bytes = provenance.cloned_allocation_bytes();
    let shared = limits(2 * bytes - 1, 0);
    let mut child = output_state_from(shared.clone());
    child
        .record_selected_provenance(&provenance)
        .expect("the child can retain its selected dependency");

    let mut parent = output_state_from(shared);
    assert!(matches!(
        parent.merge_provenance(&child.provenance),
        Err(TemplateError::Budget(_))
    ));
    assert_eq!(child.provenance, provenance);
    assert!(parent.provenance.is_empty());
}

#[test]
fn bounded_output_rejects_growth_before_appending_past_the_limit() {
    let mut state = output_state(4, 1);
    state
        .append_text("abc")
        .expect("text inside the limit is accepted");
    assert_eq!(state.output_buffer, "abc");
    assert!(
        matches!(
            state.append_text("de"),
            Err(TemplateError::Budget(ConstBudgetExhaustion {
                category: ConstBudgetCategory::Memory,
                limit: 4,
                ..
            }))
        ),
        "crossing the byte ceiling must fail with a typed memory refusal"
    );
    assert_eq!(state.output_buffer, "abc");
}

#[test]
fn structural_piece_refusal_names_pieces() {
    let mut state = output_state(6, 0);

    let exhaustion = match state.charge_piece() {
        Err(TemplateError::Budget(exhaustion)) => exhaustion,
        other => panic!("expected a typed piece refusal, got {other:?}"),
    };
    assert_eq!(exhaustion.category, ConstBudgetCategory::Memory);
    assert_eq!(exhaustion.unit, ConstBudgetUnit::Pieces);
    assert_eq!(exhaustion.limit, 0);
    assert_eq!(exhaustion.setting, None);
}

#[test]
fn bounded_output_charges_projection_text_and_structural_pieces() {
    let mut state = projected_output_state(6, 1);
    state
        .append_text("abc")
        .expect("the output and projection copies fit the ceiling");
    assert!(
        state.append_text("d").is_err(),
        "the projection copy must consume the same byte ceiling"
    );
}

#[test]
fn escape_charges_expansion_before_writing_and_keeps_deferred_occurrences_distinct() {
    let mut strings = StringTable::new();
    let limits = limits(4, 2);
    let mut body = output_state_from(limits.clone());
    body.append_text("&").unwrap();
    let mut result = output_state_from(limits);
    assert!(matches!(
        result.append_escaped_body(body, None, &mut strings),
        Err(TemplateError::Budget(_))
    ));
    assert!(result.output_buffer.is_empty());

    let mut body = output_state(32, 2);
    let target = strings.intern("/blog::post");
    body.append_structural_piece(&ConstStringPiece::GeneratedLink(target, 1), &mut strings)
        .unwrap();
    body.append_text("<").unwrap();
    body.append_structural_piece(&ConstStringPiece::SiteRoot(0), &mut strings)
        .unwrap();
    let mut result = output_state(32, 3);
    result
        .append_structural_piece(&ConstStringPiece::GeneratedLink(target, 0), &mut strings)
        .unwrap();
    result
        .append_escaped_body(body, None, &mut strings)
        .unwrap();
    assert_eq!(
        result.into_const_string_value(&mut strings),
        ConstStringValue::Pieces(vec![
            ConstStringPiece::GeneratedLink(target, 0),
            ConstStringPiece::GeneratedLink(target, 2),
            ConstStringPiece::Text(strings.intern("&lt;")),
            ConstStringPiece::SiteRoot(1),
        ])
    );
}

#[test]
fn originated_slots_charge_pieces_but_received_slots_do_not() {
    let source = TemplateIrNodeId::new(0);

    let mut origin = projected_output_state(16, 1);
    origin
        .append_slot(source, false)
        .expect("the first slot fits the piece ceiling");
    assert_eq!(retained_pieces(&origin), 1);
    assert!(
        origin.append_slot(source, false).is_err(),
        "an originated slot must pay the piece ceiling"
    );

    let mut receiver = projected_output_state(16, 1);
    receiver
        .append_pieces(Some(&[FoldedConstTemplatePiece::Slot {
            source,
            selected_default: false,
        }]))
        .expect("a received slot is already charged by its producer");
    assert_eq!(retained_pieces(&receiver), 0);
    assert_eq!(
        receiver
            .projection_pieces
            .expect("projection enabled")
            .len(),
        1
    );
}

#[test]
fn child_projection_joins_text_but_keeps_slot_boundaries() {
    use FoldedConstTemplatePiece::{Slot, Text};
    let mut state = projected_output_state(32, 4);
    let slot = Slot {
        source: TemplateIrNodeId::new(0),
        selected_default: false,
    };
    state.append_text("left").unwrap();
    state
        .append_owned_pieces(Some(vec![
            Text("!".into()),
            slot.clone(),
            Text("right".into()),
        ]))
        .unwrap();
    assert_eq!(
        state.projection_pieces.unwrap(),
        [Text("left!".into()), slot, Text("right".into())]
    );
}

#[test]
fn projected_groups_pay_once_before_transfer_and_again_on_replay() {
    let mut state = projected_output_state(32, 1);
    let group = |limits: &TemplateOutputLimits| {
        project_group(
            Some(limits),
            ConstructionOutput::Ordered {
                collection_type: builtin_type_ids::STRING,
                element_type: builtin_type_ids::CHAR,
            },
            None,
            vec![],
        )
    };
    let limits = state.limits.clone().unwrap();
    let body = group(&limits).unwrap();
    state.append_owned_pieces(Some(body)).unwrap();
    assert_eq!(retained_pieces(&state), 1);
    assert!(matches!(group(&limits), Err(TemplateError::Budget(_))));
    let stored = state.projection_pieces.unwrap();
    let mut replay = projected_output_state(32, 0);
    assert!(matches!(
        replay.replay_pieces(&stored),
        Err(TemplateError::Budget(_))
    ));
}

#[test]
fn captured_text_pays_for_each_replay_but_not_child_transfer() {
    let mut strings = StringTable::new();
    let text = strings.intern("ab");
    let value = ConstStringValue::Text(text);
    let mut output = output_state(4, 1);
    output.append_emission_value(&value, &mut strings);
    output.replay_emission_value(&value, &mut strings).unwrap();
    let anchored = ConstStringValue::Pieces(vec![
        ConstStringPiece::Text(text),
        ConstStringPiece::SiteRoot(0),
    ]);
    output
        .replay_emission_value(&anchored, &mut strings)
        .unwrap();
    assert_eq!((retained_bytes(&output), retained_pieces(&output)), (4, 1));
    assert!(matches!(
        output.replay_emission_value(&value, &mut strings),
        Err(TemplateError::Budget(_))
    ));
    assert_eq!(
        output.into_const_string_value(&mut strings),
        ConstStringValue::Pieces(vec![
            ConstStringPiece::Text(strings.intern("ababab")),
            ConstStringPiece::SiteRoot(0),
        ])
    );
}

#[test]
fn projected_replay_charges_nested_occurrences_before_copying() {
    let mut output = projected_output_state(16, 3);
    let pieces = [FoldedConstTemplatePiece::SuppliedGuard {
        key: SlotKey::Default,
        body: vec![FoldedConstTemplatePiece::Slot {
            source: TemplateIrNodeId::new(0),
            selected_default: false,
        }],
        span: None,
    }];
    output.replay_pieces(&pieces).unwrap();
    assert!(matches!(
        output.replay_pieces(&pieces),
        Err(TemplateError::Budget(_))
    ));
    assert_eq!(output.projection_pieces.as_deref(), Some(pieces.as_slice()));
}

#[test]
fn loop_iterations_share_one_output_ceiling() {
    let shared = limits(5, 8);

    let mut first = output_state_from(shared.clone());
    first
        .append_text("abc")
        .expect("the first iteration fits the ceiling");

    let mut second = output_state_from(shared);
    assert!(
        second.append_text("def").is_err(),
        "a fresh iteration state must still draw from the fold's used allowance"
    );
}

#[test]
fn nested_folds_charge_each_retained_copy_once() {
    // All three levels share one fold meter, as they do inside a bounded fold.
    let shared = limits(6, 8);

    // One leaf writes "abc" with projection enabled, so it retains two copies of three bytes:
    // the output run and the projection text. Its ceiling is exact, which also proves the leaf
    // charge is six and not three.
    let mut leaf = projected_output_state_from(shared.clone());
    leaf.append_text("abc").expect("the leaf's two copies fit");
    assert_eq!(retained_bytes(&leaf), 6);

    let leaf_projection = leaf.projection_pieces.take();
    let mut string_table = StringTable::new();
    let leaf_emission = leaf.into_const_string_value(&mut string_table);

    // A wrapper or aggregate parent only concatenates the emission and projection it receives.
    // The producing state charged them, so depth cannot multiply the effective charge: a
    // three-level chain stays at the leaf's six bytes instead of growing to eighteen.
    let mut parent = projected_output_state_from(shared.clone());
    parent
        .append_pieces(leaf_projection.as_deref())
        .expect("the child projection is already charged");
    parent.append_emission_value(&leaf_emission, &mut string_table);
    assert_eq!(retained_bytes(&parent), 6);
    assert_eq!(retained_pieces(&parent), 0);
    assert_eq!(parent.output_buffer, "abc");

    let parent_projection = parent.projection_pieces.take();
    let parent_emission = parent.into_const_string_value(&mut string_table);
    let mut grandparent = projected_output_state_from(shared);
    grandparent
        .append_pieces(parent_projection.as_deref())
        .expect("the grandchild projection is already charged");
    grandparent.append_emission_value(&parent_emission, &mut string_table);
    assert_eq!(retained_bytes(&grandparent), 6);
    assert_eq!(grandparent.output_buffer, "abc");
}

#[test]
fn splicing_an_existing_collection_charges_element_slots_before_extending() {
    let mut constants = ConstValueStore::default();
    let element_type = crate::compiler_frontend::datatypes::ids::builtin_type_ids::fixed_scalar(
        moth_lexical::numeric::fixed_scalar::FixedScalar::I32,
    );
    let mut items = Vec::new();
    for value in [1, 2, 3] {
        let scalar = moth_lexical::numeric::fixed_scalar::FixedScalarValue::signed(
            moth_lexical::numeric::fixed_scalar::FixedScalar::I32,
            value,
        )
        .expect("test literal fits I32");
        items.push(
            constants
                .insert_resolved(element_type, ConstValuePayload::FixedScalar(scalar), None)
                .expect("const element"),
        );
    }
    let mut state = output_state(32, 2);
    state.enable_ordered_lane(element_type, element_type, false);
    assert!(
        state.append_ordered_items(&items).is_err(),
        "three spliced elements must exceed a two-piece ceiling"
    );
    assert!(
        state
            .ordered
            .as_ref()
            .is_some_and(|ordered| matches!(&ordered.items, OrderedTemplateItems::Folded(items) if items.values.is_empty())),
        "a refused splice must not extend the ordered items"
    );
}
