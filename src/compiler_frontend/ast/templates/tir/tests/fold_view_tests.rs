//! TIR view-fold tests.
//
// WHAT: protects module-local view folding, fold determinism and overlay-aware
// folding at the owning TIR boundary.
// WHY: these tests cover the semantic fold invariants of the exact-view reducer.

use crate::compiler_frontend::ast::ast_nodes::{
    Declaration, DeclarationValue, LoopBindings, RangeEndKind, RangeLoopSpec,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression::CollectionExpressionType;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView,
};
use crate::compiler_frontend::ast::statements::match_patterns::MatchPattern;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, Template, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateFoldBinding, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::template_folding::{
    TemplateEmission, TemplateFoldResult, TirFoldContext,
};
use crate::compiler_frontend::ast::templates::tir::TemplateIrBuilder;
use crate::compiler_frontend::ast::templates::tir::fold::fold_prepared_template;
use crate::compiler_frontend::ast::templates::tir::ids::{
    ExpressionSiteId, SlotOccurrenceId, TemplateIrId, TemplateIrNodeId, TemplateSlotPlanId,
};
use crate::compiler_frontend::ast::templates::tir::node::{
    TemplateIr, TemplateIrNode, TemplateIrNodeKind,
};
use crate::compiler_frontend::ast::templates::tir::overlays::{
    TemplateViewContext, TirExpressionOverlay, TirExpressionOverlayId, TirSlotResolution,
    TirSlotResolutionOverlay,
};
use crate::compiler_frontend::ast::templates::tir::preparation::TemplatePreparationFacts;
use crate::compiler_frontend::ast::templates::tir::refs::{
    TemplateTirChildReference, TemplateTirReference,
};
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::ast::templates::tir::summary::TemplateIrSummary;
use crate::compiler_frontend::ast::templates::tir::view::{TemplateTirPhase, TirView};
use crate::compiler_frontend::ast::templates::tir::{
    TemplatePreparation, TemplatePreparationMode, TemplatePreparationOutcome, prepare_tir_view,
};
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateStructureCode, InvalidTemplateStructureView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::module_compilation::DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
};
use crate::compiler_frontend::tests::ast_fixture_support::make_test_variable;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use std::cell::RefCell;
use std::rc::Rc;

struct TextFixture {
    store: TemplateIrStore,
    template_id: TemplateIrId,
    context: TemplateViewContext,
}

fn build_text_fixture(string_table: &mut StringTable, text: &str) -> TextFixture {
    let mut store = TemplateIrStore::new();
    let text_id = string_table.intern(text);
    let mut builder = TemplateIrBuilder::new(&mut store);
    let text_node = builder.push_text_node(text_id, text.len(), TemplateSegmentOrigin::Body, None);
    let root = builder.push_sequence_node(vec![text_node], None);
    let template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    let context = TemplateViewContext::default();

    TextFixture {
        store,
        template_id,
        context,
    }
}

fn fold_context<'a>(
    string_table: &'a mut StringTable,
    expression_builder: &'a mut AstExpressionBuilder,
    const_values: &'a mut ConstValueStore,
) -> TirFoldContext<'a> {
    TirFoldContext {
        string_table,
        expression_builder,
        const_values,
        template_const_loop_iteration_limit: DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
        template_output_limits: None,
        binding_charge: None,
        template_work: None,
        source_scope: None,
        external_package_registry: None,
        bindings: vec![],
        required_call_rewriter: None,
        open_slot_loops: 0,
        eager_ordered_types: None,
    }
}

/// One exact `I32` literal for fold-view fixtures.
fn i32_expression(
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    value: i64,
) -> ExprId {
    expressions
        .fixed_scalar(
            const_values,
            FixedScalarValue::signed(FixedScalar::I32, value).expect("test literal fits I32"),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("i32 test literal should construct")
        .id()
}

/// Whether this expression is one exact `I32` literal with the expected value.
fn is_i32_literal(
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    expression: ExprId,
    expected: i64,
) -> bool {
    let ExpressionOperationView::Constant(value) = expressions
        .view(expression)
        .expect("expression should exist")
        .operation()
    else {
        return false;
    };
    matches!(
        const_values.payload(value),
        Some(ConstValuePayload::FixedScalar(value))
            if value.scalar() == FixedScalar::I32 && value.as_i64() == Some(expected)
    )
}

fn fold_prepared_view(
    view: &TirView<'_>,
    context: &mut TirFoldContext<'_>,
) -> Result<TemplateEmission, TemplateError> {
    let prepared = prepare_tir_view(
        view,
        context.expression_builder,
        context.const_values,
        TemplatePreparationMode::Value,
        None,
    )?;
    assert!(matches!(
        prepared.outcome,
        TemplatePreparationOutcome::Foldable
    ));
    // This convenience helper exposes only text; the reducer provenance invariant has its own test.
    let TemplateFoldResult { emission, .. } =
        fold_prepared_template(&prepared, view.clone(), context)?;
    Ok(emission)
}

fn build_conditional_template(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    selector: TemplateBranchSelector,
    body_text: &str,
) -> (TemplateIrId, ExpressionSiteId, StringId) {
    let mut builder = TemplateIrBuilder::new(store);
    let body_text_id = string_table.intern(body_text);
    let body_text_node = builder.push_text_node(
        body_text_id,
        body_text.len(),
        TemplateSegmentOrigin::Body,
        None,
    );
    let body = builder.push_sequence_node(vec![body_text_node], None);
    let root = builder.push_conditional_node(selector, body, None);
    let selector_site_id = match &builder
        .store
        .get_node(root)
        .expect("conditional node should exist")
        .kind
    {
        TemplateIrNodeKind::Conditional {
            selector_site_id, ..
        } => *selector_site_id,
        other => panic!("expected conditional node, got {other:?}"),
    };
    let template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    (template_id, selector_site_id, body_text_id)
}

#[test]
fn fold_view_matches_direct_template_fold_for_simple_text() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let fixture = build_text_fixture(&mut string_table, "hello");
    let view = TirView::new(
        &fixture.store,
        fixture.template_id,
        TemplateTirPhase::Composed,
        fixture.context,
    )
    .expect("view should construct");

    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut context = fold_context(&mut string_table, &mut expressions, &mut const_values);
    let emission = fold_prepared_view(&view, &mut context).expect("view fold should succeed");

    assert_eq!(
        emission,
        TemplateEmission::Output(ConstStringValue::Text(string_table.intern("hello")))
    );
}

#[test]
fn fold_view_is_deterministic_with_and_without_active_bindings() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let fixture = build_text_fixture(&mut string_table, "cached");
    let view = TirView::new(
        &fixture.store,
        fixture.template_id,
        TemplateTirPhase::Composed,
        fixture.context,
    )
    .expect("view should construct");

    // Folding the same view twice in one context must produce the same result.
    {
        let mut empty_context =
            fold_context(&mut string_table, &mut expressions, &mut const_values);
        let first = fold_prepared_view(&view, &mut empty_context)
            .expect("empty-binding fold should succeed");
        let second =
            fold_prepared_view(&view, &mut empty_context).expect("repeat fold should succeed");
        assert_eq!(first, second, "repeated folds must agree");
    };

    // An active binding stack does not change a view that reads no bindings.
    let path = path_fork
        .try_intern_portable_path("value", &mut string_table)
        .expect("test path fits");
    let active_value = i32_expression(&mut expressions, &mut const_values, 1);
    let mut active_context = TirFoldContext {
        string_table: &mut string_table,
        expression_builder: &mut expressions,
        const_values: &mut const_values,
        template_const_loop_iteration_limit: DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
        template_output_limits: None,
        binding_charge: None,
        template_work: None,
        source_scope: None,
        external_package_registry: None,
        bindings: vec![TemplateFoldBinding {
            path,
            value: active_value.into(),
        }],
        required_call_rewriter: None,
        open_slot_loops: 0,
        eager_ordered_types: None,
    };
    fold_prepared_view(&view, &mut active_context)
        .expect("active-binding fold should still succeed");
}

#[test]
fn prepared_view_rejects_identity_mismatch() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut fixture = build_text_fixture(&mut string_table, "identity");
    let alternate_id = {
        let text_id = string_table.intern("alternate");
        let mut builder = TemplateIrBuilder::new(&mut fixture.store);
        let node = builder.push_text_node(text_id, 9, TemplateSegmentOrigin::Body, None);
        let root = builder.push_sequence_node(vec![node], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    let original_view = TirView::new(
        &fixture.store,
        fixture.template_id,
        TemplateTirPhase::Composed,
        fixture.context,
    )
    .expect("original view should construct");
    let alternate_view = TirView::new(
        &fixture.store,
        alternate_id,
        TemplateTirPhase::Composed,
        fixture.context,
    )
    .expect("alternate view should construct");
    let preparation = prepare_tir_view(
        &original_view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    )
    .expect("preparation should succeed");
    assert!(matches!(
        preparation.outcome,
        TemplatePreparationOutcome::Foldable
    ));

    let mut context = fold_context(&mut string_table, &mut expressions, &mut const_values);
    let error = fold_prepared_template(&preparation, alternate_view, &mut context)
        .expect_err("prepared identity mismatch should fail");
    assert!(format!("{error:?}").contains("root"));
}

#[test]
fn foldable_preparation_accepts_simple_text() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let fixture = build_text_fixture(&mut string_table, "safe");
    let view = TirView::new(
        &fixture.store,
        fixture.template_id,
        TemplateTirPhase::Composed,
        fixture.context,
    )
    .expect("view should construct");
    let preparation = prepare_tir_view(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    )
    .expect("simple text should have a valid preparation");
    assert!(
        matches!(preparation.outcome, TemplatePreparationOutcome::Foldable),
        "text-only view should produce a foldable result"
    );
}

#[test]
fn fold_view_slot_overlay_resolves_filled_and_missing_to_empty() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let fill_text = string_table.intern("filled");
    let mut builder = TemplateIrBuilder::new(&mut store);
    let fill_node = builder.push_text_node(fill_text, 6, TemplateSegmentOrigin::Body, None);
    let fill_root = builder.push_sequence_node(vec![fill_node], None);
    let fill_template_id = builder.finish_template(
        fill_root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    let slot_node = builder.push_slot_node(SlotKey::Default, None);
    let wrapper_root = builder.push_sequence_node(vec![slot_node], None);
    let wrapper_template_id = builder.finish_template(
        wrapper_root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    // A resolved slot overlay folds the fill template into the wrapper output.
    let resolved_overlay_id = store
        .allocate_slot_resolution_overlay(TirSlotResolutionOverlay {
            resolutions: vec![(
                SlotOccurrenceId::new(0),
                TirSlotResolution::resolved(SlotKey::Default, vec![fill_template_id]),
            )],
        })
        .expect("test overlay allocation");
    let resolved_context = TemplateViewContext {
        expression_overlay: None,
        slot_resolution: Some(resolved_overlay_id),
    };
    let resolved_view = TirView::new(
        &store,
        wrapper_template_id,
        TemplateTirPhase::Finalized,
        resolved_context,
    )
    .expect("resolved view should construct");
    let mut context = fold_context(&mut string_table, &mut expressions, &mut const_values);
    let resolved_emission = fold_prepared_view(&resolved_view, &mut context)
        .expect("resolved slot overlay fold should succeed");
    assert_eq!(
        resolved_emission,
        TemplateEmission::Output(ConstStringValue::Text(fill_text)),
        "resolved slot overlay must fold the fill template into output"
    );

    // An unresolved slot overlay folds to structural no-output.
    let missing_overlay_id = store
        .allocate_slot_resolution_overlay(TirSlotResolutionOverlay::default())
        .expect("test overlay allocation");
    let missing_context = TemplateViewContext {
        expression_overlay: None,
        slot_resolution: Some(missing_overlay_id),
    };
    let missing_view = TirView::new(
        &store,
        wrapper_template_id,
        TemplateTirPhase::Finalized,
        missing_context,
    )
    .expect("missing view should construct");
    let missing_emission = fold_prepared_view(&missing_view, &mut context)
        .expect("unresolved slot should fold to no output");
    assert_eq!(
        missing_emission,
        TemplateEmission::NoOutput,
        "unresolved slot overlay must fold to structural no-output"
    );
}

#[test]
fn projected_custom_loop_subject_selects_matching_payload_once_per_item() {
    use crate::compiler_frontend::ast::const_values::store::ConstValueField;
    use crate::compiler_frontend::ast::statements::match_patterns::{
        CaptureSelector, CustomCapture,
    };
    use crate::compiler_frontend::datatypes::definitions::{
        CustomTypeDefinition, CustomVariantDefinition, FieldDefinition,
    };
    use crate::compiler_frontend::datatypes::ids::NominalTypeId;

    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let owner = paths
        .try_intern_portable_path("Event", &mut strings)
        .expect("event type");
    let envelope = paths
        .try_intern_portable_path("Envelope", &mut strings)
        .expect("envelope type");
    let event_field = paths
        .try_intern_portable_path("Envelope/event", &mut strings)
        .expect("event field");
    let payload_field = paths
        .try_intern_portable_path("Event/Message/text", &mut strings)
        .expect("payload field");
    let name_field = paths
        .try_intern_portable_path("Envelope/name", &mut strings)
        .expect("name field");
    let label = paths
        .try_intern_portable_path("Label", &mut strings)
        .expect("label");
    let label_field = paths
        .try_intern_portable_path("Label/text", &mut strings)
        .expect("label field");
    let item_path = paths
        .try_intern_portable_path("item", &mut strings)
        .expect("item");
    let capture_path = paths
        .try_intern_portable_path("text", &mut strings)
        .expect("capture");
    let event_name = strings.intern("event");
    let name = strings.intern("name");
    let message_name = strings.intern("Message");
    let ignored_name = strings.intern("Ignored");
    let mut types = TypeEnvironment::new();
    let (_, event_type) = types.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: owner,
        fields: Box::new([]),
        generic_parameters: None,
        variants: vec![
            CustomVariantDefinition {
                name: message_name,
                tag: 0,
                payload: vec![FieldDefinition {
                    name: payload_field,
                    type_id: builtin_type_ids::STRING,
                    span: None,
                }]
                .into_boxed_slice(),
                span: None,
            },
            CustomVariantDefinition {
                name: ignored_name,
                tag: 1,
                payload: Box::new([]),
                span: None,
            },
        ]
        .into_boxed_slice(),
    });
    let (_, envelope_type) = types.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: envelope,
        generic_parameters: None,
        variants: Box::new([]),
        fields: vec![
            FieldDefinition {
                name: event_field,
                type_id: event_type,
                span: None,
            },
            FieldDefinition {
                name: name_field,
                type_id: builtin_type_ids::STRING,
                span: None,
            },
        ]
        .into_boxed_slice(),
    });
    let (_, label_type) = types.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: label,
        generic_parameters: None,
        variants: Box::new([]),
        fields: vec![FieldDefinition {
            name: label_field,
            type_id: builtin_type_ids::STRING,
            span: None,
        }]
        .into_boxed_slice(),
    });
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut constants = ConstValueStore::default();
    let selected_text = strings.intern("selected");
    let payload = constants
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(selected_text)),
            None,
        )
        .expect("payload");
    let selected = constants
        .insert_resolved(
            event_type,
            ConstValuePayload::Choice {
                nominal_path: owner,
                tag: 0,
                fields: vec![ConstValueField {
                    name: payload_field,
                    value: payload,
                }],
            },
            None,
        )
        .expect("selected event");
    let skipped = constants
        .insert_resolved(
            event_type,
            ConstValuePayload::Choice {
                nominal_path: owner,
                tag: 1,
                fields: vec![],
            },
            None,
        )
        .expect("skipped event");
    let skipped_text = strings.intern("skip");
    let skipped_name = constants
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(skipped_text)),
            None,
        )
        .expect("skipped name");
    let mut items = Vec::new();
    for (event, name_value) in [(skipped, skipped_name), (selected, payload)] {
        let record = constants
            .insert_resolved(
                envelope_type,
                ConstValuePayload::Record(vec![
                    ConstValueField {
                        name: event_field,
                        value: event,
                    },
                    ConstValueField {
                        name: name_field,
                        value: name_value,
                    },
                ]),
                None,
            )
            .expect("envelope");
        items.push(
            expressions
                .constant(record, envelope_type, None, ValueMode::ImmutableOwned)
                .expect("item"),
        );
    }
    let binding = make_test_variable(item_path, items[0].id(), &expressions);
    let iterable = expressions
        .collection_with_type_id(
            items,
            CollectionExpressionType {
                element_type_id: envelope_type,
                fixed_capacity: None,
                collection_type_id: None,
            },
            &mut types,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("collection")
        .id();
    let item = expressions
        .reference_with_type_id(item_path, envelope_type, None, ValueMode::ImmutableOwned)
        .expect("reference");
    let subject = expressions
        .field_access(
            item,
            event_name,
            0,
            event_type,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("projection")
        .id();
    let capture = expressions
        .reference_with_type_id(
            capture_path,
            builtin_type_ids::STRING,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("capture")
        .id();
    use crate::compiler_frontend::ast::expressions::expression_store::ConstructorField;
    let item_for_name = expressions
        .reference_with_type_id(item_path, envelope_type, None, ValueMode::ImmutableOwned)
        .expect("name source");
    let projected_name = expressions
        .field_access(
            item_for_name,
            name,
            1,
            builtin_type_ids::STRING,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("name projection");
    let label_subject = expressions
        .struct_instance(
            vec![ConstructorField {
                name: label_field,
                slot: 0,
                authored_ordinal: std::num::NonZeroU32::new(1),
                value: projected_name,
            }],
            label_type,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("label constructor")
        .id();
    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);
    let body = builder.push_dynamic_expression_node(capture, TemplateSegmentOrigin::Body, None);
    let label_conditional = builder.push_conditional_node(
        TemplateBranchSelector::Pattern {
            scrutinee: label_subject,
            pattern: Box::new(MatchPattern::Custom {
                nominal_path: label,
                tag: None,
                captures: vec![CustomCapture {
                    selector: CaptureSelector::Common(0),
                    mutable: false,
                    type_id: builtin_type_ids::STRING,
                    binding_path: capture_path,
                    span: None,
                    binding_span: None,
                }],
                span: None,
            }),
        },
        body,
        None,
    );
    let conditional = builder.push_conditional_node(
        TemplateBranchSelector::Pattern {
            scrutinee: subject,
            pattern: Box::new(MatchPattern::Custom {
                nominal_path: owner,
                tag: Some(0),
                captures: vec![CustomCapture {
                    selector: CaptureSelector::Payload(0),
                    mutable: false,
                    type_id: builtin_type_ids::STRING,
                    binding_path: capture_path,
                    span: None,
                    binding_span: None,
                }],
                span: None,
            }),
        },
        body,
        None,
    );
    let loop_body = builder.push_sequence_node(vec![label_conditional, conditional], None);
    let root = builder.push_loop_node(
        TemplateLoopHeader::Collection {
            bindings: Box::new(LoopBindings {
                item: Some(binding),
                index: None,
            }),
            iterable,
            step: None,
        },
        loop_body,
        None,
        None,
    );
    let template = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    let view = TirView::new(
        &store,
        template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("view");
    let prepared = prepare_tir_view(
        &view,
        &expressions,
        &constants,
        TemplatePreparationMode::Value,
        None,
    )
    .expect("preparation");
    assert!(matches!(
        prepared.outcome,
        TemplatePreparationOutcome::Foldable
    ));
    let mut context = fold_context(&mut strings, &mut expressions, &mut constants);
    context.eager_ordered_types = Some(&types);
    let result = fold_prepared_template(&prepared, view, &mut context).expect("fold");
    let expected = context.string_table.intern("skipselectedselected");
    assert_eq!(
        result.emission,
        TemplateEmission::Output(ConstStringValue::Text(expected))
    );
    assert!(result.refusal.is_none());
}

#[test]
fn custom_selector_preserves_refusal_from_unchanged_constructor_operand() {
    use crate::compiler_frontend::ast::const_values::store::ConstStringPiece;
    use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
    use crate::compiler_frontend::ast::expressions::expression_rpn::{
        ResolvedOperation, ResolvedOperationKind,
    };
    use crate::compiler_frontend::ast::expressions::expression_store::ConstructorField;

    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let field = paths
        .try_intern_portable_path("field", &mut strings)
        .expect("field");
    let owner = paths
        .try_intern_portable_path("Record", &mut strings)
        .expect("owner");
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut constants = ConstValueStore::default();
    let value = constants
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Pieces(vec![ConstStringPiece::SiteRoot])),
            None,
        )
        .expect("structural string");
    let left = expressions
        .constant(
            value,
            builtin_type_ids::STRING,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("left");
    let plain = strings.intern("plain");
    let right = expressions
        .string_slice(&mut constants, plain, None, ValueMode::ImmutableOwned)
        .expect("right");
    let comparison = expressions
        .resolved_operation(
            left,
            Some(right),
            ResolvedOperation {
                operator: Operator::Equality,
                span: None,
                result_type: builtin_type_ids::BOOL,
                left_type: builtin_type_ids::STRING,
                right_type: Some(builtin_type_ids::STRING),
                kind: ResolvedOperationKind::NonNumeric,
                failure: None,
            },
            ValueMode::ImmutableOwned,
        )
        .expect("comparison");
    let subject = expressions
        .struct_instance(
            vec![ConstructorField {
                name: field,
                slot: 0,
                authored_ordinal: std::num::NonZeroU32::new(1),
                value: comparison,
            }],
            builtin_type_ids::BOOL,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("subject")
        .id();
    let mut store = TemplateIrStore::new();
    let (template, _, _) = build_conditional_template(
        &mut store,
        &mut strings,
        TemplateBranchSelector::Pattern {
            scrutinee: subject,
            pattern: Box::new(MatchPattern::Custom {
                nominal_path: owner,
                tag: None,
                captures: vec![],
                span: None,
            }),
        },
        "selected",
    );
    let view = TirView::new(
        &store,
        template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("view");
    let prepared = prepare_tir_view(
        &view,
        &expressions,
        &constants,
        TemplatePreparationMode::Value,
        None,
    )
    .expect("preparation");
    assert!(matches!(
        prepared.outcome,
        TemplatePreparationOutcome::Foldable
    ));
    let mut context = fold_context(&mut strings, &mut expressions, &mut constants);
    let result = fold_prepared_template(&prepared, view, &mut context)
        .expect("typed refusal, not infrastructure failure");
    assert!(
        result.refusal.is_some(),
        "unchanged structural-text comparison must retain its refusal"
    );
}

#[test]
fn custom_selector_preserves_refusal_from_loop_binding_substitution() {
    use crate::compiler_frontend::ast::const_values::store::ConstStringPiece;
    use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
    use crate::compiler_frontend::ast::expressions::expression_rpn::{
        ResolvedOperation, ResolvedOperationKind,
    };
    use crate::compiler_frontend::ast::expressions::expression_store::ConstructorField;

    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let item_path = paths
        .try_intern_portable_path("item", &mut strings)
        .expect("item path");
    let field = paths
        .try_intern_portable_path("field", &mut strings)
        .expect("field path");
    let owner = paths
        .try_intern_portable_path("Record", &mut strings)
        .expect("owner path");
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut constants = ConstValueStore::default();
    let structural = constants
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Pieces(vec![ConstStringPiece::SiteRoot])),
            None,
        )
        .expect("structural string");
    let item = expressions
        .constant(
            structural,
            builtin_type_ids::STRING,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("item")
        .id();
    let binding = make_test_variable(item_path, item, &expressions);
    let mut types = TypeEnvironment::new();
    let iterable = expressions
        .collection_with_type_id(
            vec![expressions.own(item)],
            CollectionExpressionType {
                element_type_id: builtin_type_ids::STRING,
                fixed_capacity: None,
                collection_type_id: None,
            },
            &mut types,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("iterable")
        .id();
    let left = expressions
        .reference_with_type_id(
            item_path,
            builtin_type_ids::STRING,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("reference");
    let plain = strings.intern("plain");
    let right = expressions
        .string_slice(&mut constants, plain, None, ValueMode::ImmutableOwned)
        .expect("text");
    let comparison = expressions
        .resolved_operation(
            left,
            Some(right),
            ResolvedOperation {
                operator: Operator::Equality,
                span: None,
                result_type: builtin_type_ids::BOOL,
                left_type: builtin_type_ids::STRING,
                right_type: Some(builtin_type_ids::STRING),
                kind: ResolvedOperationKind::NonNumeric,
                failure: None,
            },
            ValueMode::ImmutableOwned,
        )
        .expect("comparison");
    let subject = expressions
        .struct_instance(
            vec![ConstructorField {
                name: field,
                slot: 0,
                authored_ordinal: std::num::NonZeroU32::new(1),
                value: comparison,
            }],
            builtin_type_ids::BOOL,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("subject")
        .id();
    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);
    let text = strings.intern("selected");
    let body = builder.push_text_node(text, 8, TemplateSegmentOrigin::Body, None);
    let conditional = builder.push_conditional_node(
        TemplateBranchSelector::Pattern {
            scrutinee: subject,
            pattern: Box::new(MatchPattern::Custom {
                nominal_path: owner,
                tag: None,
                captures: vec![],
                span: None,
            }),
        },
        body,
        None,
    );
    let root = builder.push_loop_node(
        TemplateLoopHeader::Collection {
            bindings: Box::new(LoopBindings {
                item: Some(binding),
                index: None,
            }),
            iterable,
            step: None,
        },
        conditional,
        None,
        None,
    );
    let template = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    let view = TirView::new(
        &store,
        template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("view");
    let prepared = prepare_tir_view(
        &view,
        &expressions,
        &constants,
        TemplatePreparationMode::Value,
        None,
    )
    .expect("preparation");
    assert!(matches!(
        prepared.outcome,
        TemplatePreparationOutcome::Foldable
    ));
    let mut context = fold_context(&mut strings, &mut expressions, &mut constants);
    let result = fold_prepared_template(&prepared, view, &mut context)
        .expect("typed refusal is not an infrastructure error");
    assert!(
        result.refusal.is_some(),
        "structural text comparison must retain its refusal"
    );
}

#[test]
fn fold_view_conditional_selectors_use_overlay_or_structural_expression() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let bool_selector = expressions
        .bool(&mut const_values, false, None, ValueMode::ImmutableOwned)
        .expect("false selector should construct")
        .id();

    let (bool_template, bool_site, bool_body_text) = build_conditional_template(
        &mut store,
        &mut string_table,
        TemplateBranchSelector::Bool(bool_selector),
        "bool-body",
    );

    let mut type_environment = TypeEnvironment::new();
    let option_none = expressions
        .option_none_with_type_id(
            &mut const_values,
            builtin_type_ids::STRING,
            &mut type_environment,
            None,
        )
        .expect("option none should construct")
        .id();
    let mut path_fork = PathInternerFork::empty();
    let capture_path = path_fork
        .try_intern_portable_path("main.moth/#capture", &mut string_table)
        .expect("test capture path fits");
    let option_pattern = MatchPattern::OptionPresentCapture {
        binding_path: capture_path,
        inner_type_id: builtin_type_ids::STRING,
        mutable: false,
        span: None,
        binding_span: None,
    };
    let option_none_type = expressions
        .view(option_none)
        .expect("option none view should exist")
        .value_type_id()
        .expect("option none should be single-valued");
    let option_some_value = i32_expression(&mut expressions, &mut const_values, 7);
    let option_some = expressions
        .coerced(expressions.own(option_some_value), option_none_type)
        .expect("option coercion should construct")
        .id();
    let (option_template, option_site, option_body_text) = build_conditional_template(
        &mut store,
        &mut string_table,
        TemplateBranchSelector::Pattern {
            scrutinee: option_none,
            pattern: Box::new(option_pattern),
        },
        "option-body",
    );

    let bool_override = expressions
        .bool(&mut const_values, true, None, ValueMode::ImmutableOwned)
        .expect("bool overlay literal should construct")
        .id();
    let bool_overlay_id = store
        .allocate_expression_overlay(TirExpressionOverlay {
            overrides: vec![(bool_site, bool_override)],
        })
        .expect("bool overlay allocation");
    let option_overlay_id = store
        .allocate_expression_overlay(TirExpressionOverlay {
            overrides: vec![(option_site, option_some)],
        })
        .expect("option overlay allocation");

    let bool_structural_view = TirView::new(
        &store,
        bool_template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("bool structural view should construct");
    let bool_overlay_view = TirView::new(
        &store,
        bool_template,
        TemplateTirPhase::Composed,
        TemplateViewContext {
            expression_overlay: Some(bool_overlay_id),
            slot_resolution: None,
        },
    )
    .expect("bool overlay view should construct");
    let option_structural_view = TirView::new(
        &store,
        option_template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("option structural view should construct");
    let option_overlay_view = TirView::new(
        &store,
        option_template,
        TemplateTirPhase::Composed,
        TemplateViewContext {
            expression_overlay: Some(option_overlay_id),
            slot_resolution: None,
        },
    )
    .expect("option overlay view should construct");

    let mut fold_context = fold_context(&mut string_table, &mut expressions, &mut const_values);
    assert_eq!(
        fold_prepared_view(&bool_structural_view, &mut fold_context)
            .expect("structural bool selector should fold"),
        TemplateEmission::NoOutput,
    );
    assert_eq!(
        fold_prepared_view(&bool_overlay_view, &mut fold_context)
            .expect("overlay bool selector should fold"),
        TemplateEmission::Output(ConstStringValue::Text(bool_body_text)),
    );
    assert_eq!(
        fold_prepared_view(&option_structural_view, &mut fold_context)
            .expect("structural option selector should fold"),
        TemplateEmission::NoOutput,
    );
    assert_eq!(
        fold_prepared_view(&option_overlay_view, &mut fold_context)
            .expect("overlay option selector should fold"),
        TemplateEmission::Output(ConstStringValue::Text(option_body_text)),
    );
}

#[test]
fn fold_view_restores_option_and_loop_bindings_after_const_loop_limit_error() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();

    let option_capture_path = path_fork
        .try_intern_portable_path("main.moth/#option_value", &mut string_table)
        .expect("option capture path fits");
    let outer_iteration_path = path_fork
        .try_intern_portable_path("main.moth/#outer_iteration", &mut string_table)
        .expect("outer loop binding path fits");
    let unrelated_outer_path = path_fork
        .try_intern_portable_path("main.moth/#unrelated_outer", &mut string_table)
        .expect("outer fold binding path fits");

    let mut type_environment = TypeEnvironment::new();
    let option_none = expressions
        .option_none_with_type_id(
            &mut const_values,
            builtin_type_ids::fixed_scalar(FixedScalar::I32),
            &mut type_environment,
            None,
        )
        .expect("option none should construct")
        .id();
    let option_none_type = expressions
        .view(option_none)
        .expect("option none view should exist")
        .value_type_id()
        .expect("option none should be single-valued");
    let option_scrutinee_value = i32_expression(&mut expressions, &mut const_values, 7);
    let option_scrutinee = expressions
        .coerced(expressions.own(option_scrutinee_value), option_none_type)
        .expect("option coercion should construct")
        .id();

    let option_pattern = MatchPattern::OptionPresentCapture {
        binding_path: option_capture_path,
        inner_type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
        mutable: false,
        span: None,
        binding_span: None,
    };

    let mut builder = TemplateIrBuilder::new(&mut store);
    let inner_text = string_table.intern("iteration");
    let inner_text_node = builder.push_text_node(
        inner_text,
        "iteration".len(),
        TemplateSegmentOrigin::Body,
        None,
    );
    let inner_body = builder.push_sequence_node(vec![inner_text_node], None);
    let outer_value = i32_expression(&mut expressions, &mut const_values, 0);
    let outer_item = make_test_variable(outer_iteration_path, outer_value, &expressions);
    let mut range_header = |item: Option<Declaration>, end: i64| TemplateLoopHeader::Range {
        bindings: Box::new(LoopBindings { item, index: None }),
        range: Box::new(RangeLoopSpec {
            start: i32_expression(&mut expressions, &mut const_values, 0),
            end: i32_expression(&mut expressions, &mut const_values, end),
            end_kind: RangeEndKind::Exclusive,
            step: None,
            domain: NumericScalar::Fixed(FixedScalar::I32),
            fast_math: false,
        }),
    };
    let inner_loop = builder.push_loop_node(range_header(None, 2), inner_body, None, None);
    let outer_body = builder.push_sequence_node(vec![inner_loop], None);
    let outer_loop =
        builder.push_loop_node(range_header(Some(outer_item), 1), outer_body, None, None);
    let conditional_body = builder.push_sequence_node(vec![outer_loop], None);
    let conditional = builder.push_conditional_node(
        TemplateBranchSelector::Pattern {
            scrutinee: option_scrutinee,
            pattern: Box::new(option_pattern),
        },
        conditional_body,
        None,
    );
    let root = builder.push_sequence_node(vec![conditional], None);
    let template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let view = TirView::new(
        &store,
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("nested const-control-flow view should construct");
    let prepared = prepare_tir_view(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    )
    .expect("nested const-control-flow view should prepare");
    assert!(matches!(
        prepared.outcome,
        TemplatePreparationOutcome::Foldable
    ));

    let unrelated_value = i32_expression(&mut expressions, &mut const_values, 9);
    let mut context = fold_context(&mut string_table, &mut expressions, &mut const_values);
    context.template_const_loop_iteration_limit = 1;
    context.bindings.push(TemplateFoldBinding {
        path: unrelated_outer_path,
        value: unrelated_value.into(),
    });

    let error = fold_prepared_template(&prepared, view, &mut context)
        .expect_err("the two-iteration inner range should exceed the limit of one");
    let TemplateError::Diagnostic(diagnostic) = error else {
        panic!("const-loop expansion limit should remain a source diagnostic");
    };
    let diagnostic = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let facts = diagnostic
        .first()
        .expect("const-loop expansion error should compact to one record")
        .family_view::<InvalidTemplateStructureView>()
        .expect("const-loop expansion error should retain typed structure facts");
    assert_eq!(
        facts.reason,
        InvalidTemplateStructureCode::TemplateConstLoopExpansionLimitExceeded
    );
    assert_eq!(facts.limit, Some(1));

    let remaining_binding_paths = context
        .bindings
        .iter()
        .map(|binding| binding.path)
        .collect::<Vec<_>>();
    assert_eq!(
        remaining_binding_paths,
        vec![unrelated_outer_path],
        "the failed fold must remove the option capture and active outer loop item"
    );
    assert!(is_i32_literal(
        context.expression_builder,
        context.const_values,
        context.bindings[0].value.folded().expect("folded binding"),
        9,
    ));
}

// -------------------------
//  Const collection loop folding
// -------------------------

/// Builds one const collection-loop template over the exact `I32` source `items`.
///
/// WHAT: the body renders `index:item;` for every visited iteration, so the folded output exposes
///       both the actual source index and the element.
/// WHY: a numeric collection header with an item binding cannot reach the fold through source yet
///      (retained pending-item headers install from the AST side), so the fold contract is driven
///      through the same `Loop` node the parser produces.
fn build_const_collection_loop_template(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    path_fork: &mut PathInternerFork,
    items: &[i64],
    step: Option<(FixedScalar, i64)>,
) -> TemplateIrId {
    let mut type_environment = TypeEnvironment::new();
    let item_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let collection_items = items
        .iter()
        .map(|value| {
            expressions
                .fixed_scalar(
                    const_values,
                    FixedScalarValue::signed(FixedScalar::I32, *value)
                        .expect("test literal fits I32"),
                    None,
                    ValueMode::ImmutableOwned,
                )
                .expect("i32 test literal should construct")
        })
        .collect::<Vec<_>>();
    let iterable = expressions
        .collection_with_type_id(
            collection_items,
            CollectionExpressionType {
                element_type_id: item_type,
                fixed_capacity: None,
                collection_type_id: None,
            },
            &mut type_environment,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("const collection literal should construct")
        .id();
    let item_path = path_fork
        .try_intern_portable_path("main.moth/#item", string_table)
        .expect("test path fits");
    let index_path = path_fork
        .try_intern_portable_path("main.moth/#index", string_table)
        .expect("test path fits");
    let binding = |path| Declaration {
        id: path,
        type_id: item_type,
        type_syntax: None,
        value_mode: ValueMode::ImmutableReference,
        value: DeclarationValue::Absent,
        binding_span: None,
        config_contract: None,
    };
    let step = step.map(|(scalar, value)| {
        expressions
            .fixed_scalar(
                const_values,
                FixedScalarValue::signed(scalar, value).expect("step literal fits its scalar"),
                None,
                ValueMode::ImmutableOwned,
            )
            .expect("step literal should construct")
            .id()
    });
    let binding_reference = |expressions: &mut AstExpressionBuilder, path| {
        expressions
            .reference_with_type_id(path, item_type, None, ValueMode::ImmutableReference)
            .expect("binding reference should construct")
            .id()
    };
    let index_reference = binding_reference(expressions, index_path);
    let item_reference = binding_reference(expressions, item_path);

    let mut builder = TemplateIrBuilder::new(store);
    let colon = string_table.intern(":");
    let semicolon = string_table.intern(";");
    let index_node =
        builder.push_dynamic_expression_node(index_reference, TemplateSegmentOrigin::Body, None);
    let colon_node = builder.push_text_node(colon, 1, TemplateSegmentOrigin::Body, None);
    let item_node =
        builder.push_dynamic_expression_node(item_reference, TemplateSegmentOrigin::Body, None);
    let semicolon_node = builder.push_text_node(semicolon, 1, TemplateSegmentOrigin::Body, None);
    let body = builder.push_sequence_node(
        vec![index_node, colon_node, item_node, semicolon_node],
        None,
    );
    let loop_node = builder.push_loop_node(
        TemplateLoopHeader::Collection {
            bindings: Box::new(LoopBindings {
                item: Some(binding(item_path)),
                index: Some(binding(index_path)),
            }),
            iterable,
            step,
        },
        body,
        None,
        None,
    );
    let root = builder.push_sequence_node(vec![loop_node], None);
    builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    )
}

/// Folds one const collection-loop template and returns its rendered text.
fn fold_const_collection_loop(
    items: &[i64],
    step: Option<(FixedScalar, i64)>,
    limit: usize,
) -> Result<Option<String>, TemplateError> {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let template_id = build_const_collection_loop_template(
        &mut store,
        &mut string_table,
        &mut expressions,
        &mut const_values,
        &mut path_fork,
        items,
        step,
    );
    let view = TirView::new(
        &store,
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("const collection-loop view should construct");
    let mut context = fold_context(&mut string_table, &mut expressions, &mut const_values);
    context.template_const_loop_iteration_limit = limit;
    let emission = fold_prepared_view(&view, &mut context)?;
    Ok(match emission {
        TemplateEmission::Output(ConstStringValue::Text(output)) => {
            Some(string_table.resolve(output).to_owned())
        }
        TemplateEmission::Output(ConstStringValue::Pieces(_)) => {
            panic!("scalar collection output should fold to text")
        }
        TemplateEmission::NoOutput => None,
        TemplateEmission::Collection { .. } => {
            panic!("ordered collection emission reached a text collection-loop helper")
        }
    })
}

fn collection_loop_structure_reason(error: TemplateError) -> InvalidTemplateStructureView {
    let TemplateError::Diagnostic(diagnostic) = error else {
        panic!("const collection-loop failures must remain source diagnostics");
    };
    let diagnostic = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    diagnostic
        .first()
        .expect("const collection-loop diagnostic compacts to one record")
        .family_view::<InvalidTemplateStructureView>()
        .expect("const collection-loop diagnostic retains typed structure facts")
}

#[test]
fn fold_view_collection_loop_follows_signed_steps() {
    // The second binding is the actual source index, so a stride reports the skipped positions
    // and a negative step starts at the last element. `I64::MIN` overshoots without ever
    // materialising an invalid index.
    for (step, expected) in [
        (None, "0:10;1:20;2:30;3:40;4:50;"),
        (Some((FixedScalar::I32, 2)), "0:10;2:30;4:50;"),
        (Some((FixedScalar::I32, -2)), "4:50;2:30;0:10;"),
        (Some((FixedScalar::I32, 7)), "0:10;"),
        (Some((FixedScalar::I32, -7)), "4:50;"),
        (Some((FixedScalar::I64, i64::MIN)), "4:50;"),
    ] {
        assert_eq!(
            fold_const_collection_loop(
                &[10, 20, 30, 40, 50],
                step,
                DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
            )
            .expect("the const collection loop should fold")
            .as_deref(),
            Some(expected),
            "collection loop with {step:?}"
        );
    }
}

#[test]
fn fold_view_empty_collection_loop_visits_nothing() {
    // A negative step seeds `length - 1`, which has no valid start for an empty source, and the
    // positive default starts at index zero.
    for step in [
        None,
        Some((FixedScalar::I32, -1)),
        Some((FixedScalar::I32, 1)),
    ] {
        assert_eq!(
            fold_const_collection_loop(&[], step, DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS)
                .expect("an empty const collection loop should fold to no output"),
            None,
            "empty collection loop with {step:?}"
        );
    }
}

#[test]
fn fold_view_collection_zero_step_fails_on_empty_source() {
    // A const-known zero step fails before the empty-source check, exactly like a range loop,
    // and shares its step-level reason.
    let error = fold_const_collection_loop(&[], Some((FixedScalar::I32, 0)), 10)
        .expect_err("a const-known zero step must fail on an empty source");
    let facts = collection_loop_structure_reason(error);
    assert_eq!(
        facts.reason,
        InvalidTemplateStructureCode::TemplateLoopStepIsZero
    );
}

#[test]
fn fold_view_collection_limit_counts_visited_iterations() {
    let items = (0..100).collect::<Vec<i64>>();
    // A stride over one hundred source indices visits two positions, so a limit of three
    // succeeds; the limit applies to visited iterations, not source positions.
    assert_eq!(
        fold_const_collection_loop(&items, Some((FixedScalar::I32, 50)), 3)
            .expect("two visited iterations must fit a limit of three")
            .as_deref(),
        Some("0:0;50:50;")
    );

    // The same source with the default step exceeds that limit on its fourth visit.
    let error = fold_const_collection_loop(&items, None, 3)
        .expect_err("one hundred visited iterations must exceed a limit of three");
    let facts = collection_loop_structure_reason(error);
    assert_eq!(
        facts.reason,
        InvalidTemplateStructureCode::TemplateConstLoopExpansionLimitExceeded
    );
    assert_eq!(facts.limit, Some(3));
}

// -------------------------
//  Additional surviving fold-view invariants
// -------------------------

/// Builds a template whose root is a single child-template reference.
fn finish_single_child_template(
    store: &mut TemplateIrStore,
    child_reference: TemplateTirChildReference,
) -> TemplateIrId {
    let child_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference: child_reference,
        },
        None,
    ));
    let root = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence {
            children: vec![child_node],
        },
        None,
    ));
    store.push_template(TemplateIr::new(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    ))
}

/// Builds a finalized text template and returns its id plus the text intern id.
fn text_template(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    text: &str,
) -> TemplateIrId {
    let text_id = string_table.intern(text);
    let mut builder = TemplateIrBuilder::new(store);
    let node = builder.push_text_node(text_id, text.len(), TemplateSegmentOrigin::Body, None);
    let root = builder.push_sequence_node(vec![node], None);
    builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    )
}

#[test]
fn fold_prepared_template_rejects_parsed_phase() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let template_id = text_template(&mut store, &mut string_table, "parsed");
    let context = TemplateViewContext::default();
    let view = TirView::new(&store, template_id, TemplateTirPhase::Parsed, context)
        .expect("view should construct");
    let mut context = fold_context(&mut string_table, &mut expressions, &mut const_values);

    let prepared = TemplatePreparation {
        identity: view.identity(),
        facts: TemplatePreparationFacts {
            is_const_evaluable_shape: true,
            has_retained_numeric_intakes: false,
            needs_const_validation: false,
            has_unfilled_slot_occurrences: false,
            has_open_slots: false,
            has_escaped_insert_helpers: false,
            final_value_kind:
                crate::compiler_frontend::ast::templates::template::TemplateConstValueKind::RenderableString,
        },
        outcome: TemplatePreparationOutcome::Foldable,
    };
    let error = fold_prepared_template(&prepared, view, &mut context)
        .expect_err("a Parsed view must not fold");

    assert!(
        format!("{error:?}").contains("Composed"),
        "error must name the required Composed phase: {error:?}"
    );
}

#[test]
fn prepared_fold_rejects_missing_body_in_false_conditional() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let bool_selector = expressions
        .bool(&mut const_values, false, None, ValueMode::ImmutableOwned)
        .expect("false selector should construct")
        .id();
    let mut store = TemplateIrStore::new();
    let missing_body = TemplateIrNodeId::new(999);
    let selector_site_id = store.next_expression_site_id();
    let root = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Conditional {
            selector: Box::new(TemplateBranchSelector::Bool(bool_selector)),
            selector_site_id,
            body: missing_body,
        },
        None,
    ));
    let template_id = store.push_template(TemplateIr::new(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    ));
    let context = TemplateViewContext::default();
    let view = TirView::new(&store, template_id, TemplateTirPhase::Composed, context)
        .expect("view should construct");
    let mut context = fold_context(&mut string_table, &mut expressions, &mut const_values);

    let error = fold_prepared_view(&view, &mut context)
        .expect_err("a missing body must be rejected even when the selector is false");

    assert!(
        format!("{error:?}").contains("node"),
        "error must report the missing node: {error:?}"
    );
}

#[test]
fn prepared_fold_emits_each_occurrence_of_a_repeated_composed_child_view() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let child_template_id = text_template(&mut store, &mut string_table, "child");
    let child_reference = TemplateTirChildReference::new(
        child_template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    );

    let parent_template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let first_child = builder.push_child_template_node_with_reference(child_reference, None);
        let second_child = builder.push_child_template_node_with_reference(child_reference, None);
        let root = builder.push_sequence_node(vec![first_child, second_child], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };

    let view = TirView::new(
        &store,
        parent_template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("parent view should construct");
    let expected_output = string_table.intern("childchild");
    let mut context = fold_context(&mut string_table, &mut expressions, &mut const_values);

    let emission = fold_prepared_view(&view, &mut context)
        .expect("repeated composed child views should fold successfully");

    assert_eq!(
        emission,
        TemplateEmission::Output(ConstStringValue::Text(expected_output))
    );
}

#[test]
fn prepared_fold_preserves_root_expression_overlay_through_nested_children() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let empty_context = TemplateViewContext::default();

    let structural_text = string_table.intern("structural-leaf");
    let structural_expression = expressions
        .string_slice(
            &mut const_values,
            structural_text,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("structural leaf literal should construct")
        .id();
    let leaf_template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let leaf_expression = builder.push_dynamic_expression_node(
            structural_expression,
            TemplateSegmentOrigin::Body,
            None,
        );
        let leaf_root = builder.push_sequence_node(vec![leaf_expression], None);
        builder.finish_template(
            leaf_root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    let middle_template_id = finish_single_child_template(
        &mut store,
        TemplateTirChildReference::new(leaf_template_id, TemplateTirPhase::Composed, empty_context),
    );
    let root_template_id = finish_single_child_template(
        &mut store,
        TemplateTirChildReference::new(
            middle_template_id,
            TemplateTirPhase::Composed,
            empty_context,
        ),
    );

    // Recover the leaf dynamic-expression site id from the leaf template root.
    let leaf_site_id = {
        let leaf_root = store
            .get_template(leaf_template_id)
            .expect("leaf template should exist")
            .root;
        let leaf_node = store.get_node(leaf_root).expect("leaf root should exist");
        let TemplateIrNodeKind::Sequence { children } = &leaf_node.kind else {
            panic!("leaf root should be a sequence");
        };
        let expression_node = store
            .get_node(children[0])
            .expect("leaf expression node should exist");
        let TemplateIrNodeKind::DynamicExpression { site_id, .. } = expression_node.kind else {
            panic!("leaf child should be a dynamic expression");
        };
        site_id
    };

    let first_text = string_table.intern("first-root-overlay");
    let second_text = string_table.intern("second-root-overlay");
    let first_override = expressions
        .string_slice(
            &mut const_values,
            first_text,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("first root overlay literal should construct")
        .id();
    let second_override = expressions
        .string_slice(
            &mut const_values,
            second_text,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("second root overlay literal should construct")
        .id();
    let first_context = {
        let overlay_id = store
            .allocate_expression_overlay(TirExpressionOverlay {
                overrides: vec![(leaf_site_id, first_override)],
            })
            .expect("test overlay allocation");
        TemplateViewContext {
            expression_overlay: Some(overlay_id),
            slot_resolution: None,
        }
    };
    let second_context = {
        let overlay_id = store
            .allocate_expression_overlay(TirExpressionOverlay {
                overrides: vec![(leaf_site_id, second_override)],
            })
            .expect("test overlay allocation");
        TemplateViewContext {
            expression_overlay: Some(overlay_id),
            slot_resolution: None,
        }
    };

    let first_view = TirView::new(
        &store,
        root_template_id,
        TemplateTirPhase::Composed,
        first_context,
    )
    .expect("first view should construct");
    let second_view = TirView::new(
        &store,
        root_template_id,
        TemplateTirPhase::Composed,
        second_context,
    )
    .expect("second view should construct");

    let first = {
        let mut context = fold_context(&mut string_table, &mut expressions, &mut const_values);
        fold_prepared_view(&first_view, &mut context)
    }
    .expect("first overlay fold should succeed");
    let second = {
        let mut context = fold_context(&mut string_table, &mut expressions, &mut const_values);
        fold_prepared_view(&second_view, &mut context)
    }
    .expect("second overlay fold should succeed");

    assert_eq!(
        first,
        TemplateEmission::Output(ConstStringValue::Text(first_text))
    );
    assert_eq!(
        second,
        TemplateEmission::Output(ConstStringValue::Text(second_text))
    );
}

#[test]
fn repeated_prepared_fold_reuses_effective_expression_provenance() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let text = string_table.intern("effective");
    let member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "render",
        "effective",
    );
    let dynamic_value = expressions
        .string_slice(&mut const_values, text, None, ValueMode::ImmutableOwned)
        .expect("dynamic string literal should construct")
        .id();
    let (template_id, site_id) = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let dynamic =
            builder.push_dynamic_expression_node(dynamic_value, TemplateSegmentOrigin::Body, None);
        let root = builder.push_sequence_node(vec![dynamic], None);
        let template_id = builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        );
        let TemplateIrNodeKind::DynamicExpression { site_id, .. } = &store
            .get_node(dynamic)
            .expect("dynamic node should exist")
            .kind
        else {
            panic!("expected dynamic expression node")
        };
        (template_id, *site_id)
    };
    let overlay_text_value = expressions
        .string_slice(&mut const_values, text, None, ValueMode::ImmutableOwned)
        .expect("overlay string literal should construct")
        .id();
    let overlay_value = expressions
        .with_synthetic_interface_provenance(
            expressions.own(overlay_text_value),
            SyntheticInterfaceProvenance::single(member.clone()),
        )
        .expect("provenance should attach to the overlay expression")
        .id();
    let overlay_id = store
        .allocate_expression_overlay(TirExpressionOverlay {
            overrides: vec![(site_id, overlay_value)],
        })
        .expect("test overlay allocation");
    let view = TirView::new(
        &store,
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext {
            expression_overlay: Some(overlay_id),
            ..TemplateViewContext::default()
        },
    )
    .expect("effective view should construct");
    let prepared = prepare_tir_view(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    )
    .expect("view should prepare");
    assert!(matches!(
        prepared.outcome,
        TemplatePreparationOutcome::Foldable
    ));
    let mut context = fold_context(&mut string_table, &mut expressions, &mut const_values);
    let first = fold_prepared_template(&prepared, view.clone(), &mut context)
        .expect("first exact fold should succeed");
    let second = fold_prepared_template(&prepared, view, &mut context)
        .expect("repeated exact fold should succeed");

    assert_eq!(
        first.emission, second.emission,
        "repeated folds must match emission"
    );
    assert_eq!(
        first.provenance, second.provenance,
        "repeated folds must retain exact provenance"
    );
    assert_eq!(
        first.projection_pieces, second.projection_pieces,
        "repeated folds must retain projection pieces"
    );
    assert!(
        first.refusal.is_none() && second.refusal.is_none(),
        "a foldable value should not retain a refusal"
    );
    assert_eq!(
        first.provenance.members(),
        &[member],
        "the fold result must retain effective dynamic-expression provenance"
    );
}

#[test]
fn prepared_fold_below_composed_child_ignores_unconsumed_overlay_identity() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let parent_context = TemplateViewContext::default();
    let missing_context = TemplateViewContext {
        expression_overlay: Some(TirExpressionOverlayId::new(999)),
        ..TemplateViewContext::default()
    };
    let child_text = string_table.intern("parsed child");

    let parent_template_id = {
        let child_node = store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Text {
                text: child_text,
                byte_len: "parsed child".len(),
                origin: TemplateSegmentOrigin::Body,
            },
            None,
        ));
        let child_template_id = store.push_template(TemplateIr::new(
            child_node,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        ));
        let parent_child_node = store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::ChildTemplate {
                reference: TemplateTirChildReference::new(
                    child_template_id,
                    TemplateTirPhase::Parsed,
                    missing_context,
                ),
            },
            None,
        ));
        let parent_root = store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: vec![parent_child_node],
            },
            None,
        ));
        store.push_template(TemplateIr::new(
            parent_root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        ))
    };

    let view = TirView::new(
        &store,
        parent_template_id,
        TemplateTirPhase::Composed,
        parent_context,
    )
    .expect("parent view should construct");
    let mut context = fold_context(&mut string_table, &mut expressions, &mut const_values);

    let emission = fold_prepared_view(&view, &mut context)
        .expect("a Parsed child's unconsumed overlay identity must not block folding");

    assert_eq!(
        emission,
        TemplateEmission::Output(ConstStringValue::Text(child_text))
    );
}

// -------------------------
//  Deferred fold-authority and attribution invariants
// -------------------------
//
#[test]
fn prepared_runtime_plan_validates_plan_authority_before_handoff() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let mut fixture = build_text_fixture(&mut string_table, "runtime plan");
    let missing_slot_plan_id = TemplateSlotPlanId::new(999);
    super::super::store::MalformedTirStore::new(&mut fixture.store)
        .set_runtime_slot_plan(fixture.template_id, Some(missing_slot_plan_id));

    let view = TirView::new(
        &fixture.store,
        fixture.template_id,
        TemplateTirPhase::Composed,
        fixture.context,
    )
    .expect("view should construct");
    let error = prepare_tir_view(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    )
    .expect_err("preparation must validate its required runtime slot plan");
    assert!(
        format!("{error:?}").contains("TIR preparation: slot plan"),
        "expected a stable runtime-plan authority error, got: {error:?}"
    );
}

/// Folds an outer template whose dynamic-expression payload is a nested AST
/// template whose root node is missing, so fold traversal catches the
/// malformed nested-template authority on the infrastructure lane.
fn fold_dynamic_ast_template_with_missing_root_authority() -> TemplateError {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let context = TemplateViewContext::default();

    let outer_template_id = {
        let mut tir = store.borrow_mut();
        let nested_template_id = tir.push_template(TemplateIr::new(
            TemplateIrNodeId::new(999),
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        ));

        let nested_template = Template {
            tir_reference: TemplateTirReference {
                root: nested_template_id,
                phase: TemplateTirPhase::Composed,
                context,
            },
            span: None,
            body_only_directive_span: None,
        };

        let nested_expression = expressions
            .template(nested_template, ValueMode::ImmutableOwned)
            .expect("nested template expression should construct")
            .id();
        let mut builder = TemplateIrBuilder::new(&mut tir);
        let dynamic_node = builder.push_dynamic_expression_node(
            nested_expression,
            TemplateSegmentOrigin::Body,
            None,
        );
        let outer_root = builder.push_sequence_node(vec![dynamic_node], None);
        builder.finish_template(
            outer_root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };

    let store_ref = store.borrow();
    let view = TirView::new(
        &store_ref,
        outer_template_id,
        TemplateTirPhase::Composed,
        context,
    )
    .expect("outer view should construct");
    let mut fold_context = fold_context(&mut string_table, &mut expressions, &mut const_values);

    fold_prepared_view(&view, &mut fold_context)
        .expect_err("dynamic AST templates must enter their own fold authority boundary")
}

#[test]
fn prepared_fold_dynamic_ast_template_validates_malformed_root_authority() {
    let error = fold_dynamic_ast_template_with_missing_root_authority();
    let TemplateError::Infrastructure(error) = error else {
        panic!("malformed dynamic template root should remain on the infrastructure lane");
    };
    let error = &error.primary;
    assert!(
        error.message.contains("does not exist in the module store"),
        "expected dynamic-template root authority failure, got: {}",
        error.message
    );
}

#[test]
fn prepared_fold_rejects_direct_sequence_node_cycle_as_infrastructure() {
    let mut store = TemplateIrStore::new();
    let context = TemplateViewContext::default();
    // The first pushed node gets index 0, so a Sequence root whose only child
    // is `TemplateIrNodeId::new(0)` is a malformed self-cycle.
    let root = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence {
            children: vec![TemplateIrNodeId::new(0)],
        },
        None,
    ));
    let template_id = store.push_template(TemplateIr::new(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::empty(),
        None,
    ));

    let view = TirView::new(&store, template_id, TemplateTirPhase::Composed, context)
        .expect("cyclic view should construct");
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut fold_context = fold_context(&mut string_table, &mut expressions, &mut const_values);
    let TemplateError::Infrastructure(error) =
        fold_prepared_view(&view, &mut fold_context).expect_err("direct cycle must fail")
    else {
        panic!("direct node cycle must remain on the infrastructure lane");
    };
    let error = &error.primary;
    assert!(
        error.message.contains("recursively referenced directly"),
        "expected a direct-cycle authority error, got: {}",
        error.message
    );
}

#[cfg(feature = "benchmark_counters")]
#[test]
fn prepared_fold_increments_phase1_attribution_counters() {
    use crate::compiler_frontend::instrumentation::{
        AstCounter, lock_counter_test, reset_ast_counters, test_read_ast_counter,
    };

    let _guard = lock_counter_test();

    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let fixture = build_text_fixture(&mut string_table, "counter probe");
    let view = TirView::new(
        &fixture.store,
        fixture.template_id,
        TemplateTirPhase::Composed,
        fixture.context,
    )
    .expect("view should construct");
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut fold_context = fold_context(&mut string_table, &mut expressions, &mut const_values);

    reset_ast_counters();
    let first = fold_prepared_view(&view, &mut fold_context).expect("first fold should succeed");
    let second = fold_prepared_view(&view, &mut fold_context).expect("second fold should succeed");
    assert_eq!(first, second, "repeated folds must agree");

    assert_eq!(
        test_read_ast_counter(AstCounter::TirViewFoldsAttempted),
        2,
        "prepared fold should be attempted twice"
    );
    assert_eq!(
        test_read_ast_counter(AstCounter::TirViewFoldOverlayEmpty),
        2,
        "every fold attributes its overlay shape"
    );
}

#[test]
fn projected_guard_retains_custom_selector_provenance_on_both_tag_edges() {
    use crate::compiler_frontend::ast::expressions::expression::ChoiceConstructInput;
    use crate::compiler_frontend::ast::expressions::expression_store::ConstructorField;
    use crate::compiler_frontend::ast::templates::tir::fold::{
        FoldedConstTemplatePiece, fold_prepared_const_template_pattern,
    };
    use crate::compiler_frontend::datatypes::definitions::{
        CustomTypeDefinition, CustomVariantDefinition,
    };
    use crate::compiler_frontend::datatypes::ids::NominalTypeId;

    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let owner = paths
        .try_intern_portable_path("Status", &mut strings)
        .expect("owner");
    let first = strings.intern("First");
    let second = strings.intern("Second");
    let mut types = TypeEnvironment::new();
    let (_, type_id) = types.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: owner,
        fields: Box::new([]),
        variants: vec![
            CustomVariantDefinition {
                name: first,
                tag: 0,
                payload: Box::new([]),
                span: None,
            },
            CustomVariantDefinition {
                name: second,
                tag: 1,
                payload: Box::new([]),
                span: None,
            },
        ]
        .into_boxed_slice(),
        generic_parameters: None,
    });
    let member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "project",
        "selector",
    );
    let provenance = SyntheticInterfaceProvenance::single(member.clone());
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let subject = expressions
        .choice_construct(ChoiceConstructInput {
            tag: 0,
            fields: Vec::<ConstructorField<_>>::new(),
            type_id,
            span: None,
            value_mode: ValueMode::ImmutableOwned,
        })
        .expect("choice");
    let subject = expressions
        .with_synthetic_interface_provenance(subject, provenance)
        .expect("provenance")
        .id();
    let mut constants = ConstValueStore::default();
    for tag in [0, 1] {
        let mut store = TemplateIrStore::new();
        let mut builder = TemplateIrBuilder::new(&mut store);
        let text = strings.intern("selected");
        let body = builder.push_text_node(text, 8, TemplateSegmentOrigin::Body, None);
        let conditional = builder.push_conditional_node(
            TemplateBranchSelector::Pattern {
                scrutinee: subject,
                pattern: Box::new(MatchPattern::Custom {
                    nominal_path: owner,
                    tag: Some(tag),
                    captures: vec![],
                    span: None,
                }),
            },
            body,
            None,
        );
        let guard = builder.push_supplied_guard_node(SlotKey::Default, conditional, None);
        let template = builder.finish_template(
            guard,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        );
        let view = TirView::new(
            &store,
            template,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        )
        .expect("view");
        let prepared = prepare_tir_view(
            &view,
            &expressions,
            &constants,
            TemplatePreparationMode::ConstRequired,
            None,
        )
        .expect("preparation");
        let mut context = fold_context(&mut strings, &mut expressions, &mut constants);
        context.eager_ordered_types = Some(&types);
        let projected =
            fold_prepared_const_template_pattern(prepared, view, &mut context).expect("projection");
        let guarded = projected
            .pieces
            .iter()
            .find_map(|piece| match piece {
                FoldedConstTemplatePiece::SuppliedGuard { body, .. } => Some(body),
                _ => None,
            })
            .expect("unresolved guard remains");
        assert!(
            guarded.iter().any(|piece| matches!(piece,
                FoldedConstTemplatePiece::Provenance(value) if value.members().contains(&member)
            )),
            "tag {tag} must retain selection provenance inside the guard"
        );
    }
}

#[test]
fn unresolved_supplied_guard_emits_nothing() {
    let mut strings = StringTable::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let text = strings.intern("hidden");
    let template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let node = builder.push_text_node(text, 6, TemplateSegmentOrigin::Body, None);
        let child = builder.finish_template(
            node,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        );
        let body = builder.push_child_template_node(child, None);
        let guard = builder.push_supplied_guard_node(SlotKey::Default, body, None);
        builder.finish_template(
            guard,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    let view = TirView::new(
        &store,
        template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .unwrap();
    let mut context = fold_context(&mut strings, &mut expressions, &mut values);
    assert_eq!(
        fold_prepared_view(&view, &mut context).unwrap(),
        TemplateEmission::NoOutput
    );
}
