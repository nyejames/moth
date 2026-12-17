//! Exact-view preparation result tests.
//!
//! WHAT: protects the compact preparation result and its exact-view identity.
//! WHY: finalization must not reconstruct a second disposition beside the
//!      preparation owner.

use super::super::attach_conditional_wrapper_set;
use super::super::ids::{TemplateIrId, TemplateIrNodeId, TemplateSlotPlanId, TemplateWrapperSetId};
use super::super::overlays::{
    TirWrapperApplicationMode, TirWrapperContext, TirWrapperContextOverlay,
};
use super::super::preparation::{
    RuntimeTemplateReason, TemplatePreparation, TemplatePreparationMode,
    TemplatePreparationOutcome, prepare_tir_view,
};
use super::super::slot_plan::{
    TemplateSlotContributionSourcePlan, TemplateSlotPlan, TemplateSlotSitePlan,
    push_runtime_slot_contribution_source,
};
use super::super::store::{MalformedTirStore, TemplateIrStore, TemplateWrapperSet};
use super::super::summary::TemplateIrSummary;
use super::super::{ContributionShape, TemplateTirPhase, TemplateViewContext, TirView};
use super::builder::TemplateIrBuilder;
use crate::compiler_frontend::ast::ast_nodes::LoopBindings;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression::CollectionExpressionType;
use crate::compiler_frontend::ast::expressions::expression_store::{AstExpressionBuilder, ExprId};
use crate::compiler_frontend::ast::expressions::expression_types::ConstRecordState;
use crate::compiler_frontend::ast::statements::match_patterns::MatchPattern;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, Template, TemplateConstValueKind, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotContributionSourceId;
use crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotSiteId;
use crate::compiler_frontend::ast::templates::tir::node::{
    TemplateIr, TemplateIrNode, TemplateIrNodeKind,
};
use crate::compiler_frontend::ast::templates::tir::refs::{
    TemplateTirChildReference, TemplateTirReference, TemplateWrapperReference,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateStructureCode, InvalidTemplateStructureView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

fn assert_structure_reason(draft: DiagnosticDraft, expected: InvalidTemplateStructureCode) {
    let diagnostic = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let facts = diagnostic
        .first()
        .expect("invalid structure error should compact to one record")
        .family_view::<InvalidTemplateStructureView>()
        .expect("invalid structure error should retain typed facts");
    assert_eq!(facts.reason, expected);
}

fn runtime_expression(
    expressions: &mut AstExpressionBuilder,
    string_table: &mut StringTable,
) -> ExprId {
    let mut path_fork = PathInternerFork::empty();
    let scope = path_fork
        .try_intern_portable_path("main.moth", string_table)
        .expect("test path fits");
    let name = string_table.intern("runtime_text");
    let name = path_fork
        .try_intern_child(scope, name)
        .expect("test path fits");
    expressions
        .function_call_with_typed_arguments(name, Vec::new(), vec![builtin_type_ids::STRING], None)
        .expect("runtime fixture call fits expression store")
        .id()
}

fn prepare_root(
    kind: TemplateType,
    build_root: impl FnOnce(
        &mut TemplateIrBuilder<'_>,
        &mut StringTable,
        &mut AstExpressionBuilder,
        &mut ConstValueStore,
    ) -> TemplateIrNodeId,
    mode: TemplatePreparationMode,
) -> Result<(TemplatePreparation, super::super::view::TirViewIdentity), TemplateError> {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let _path_fork = PathInternerFork::empty();
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let root = build_root(
            &mut builder,
            &mut string_table,
            &mut expressions,
            &mut const_values,
        );
        builder.finish_template(
            root,
            Style::default(),
            kind,
            TemplateIrSummary::default(),
            None,
        )
    };
    let view = TirView::new(
        &store,
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )?;
    let identity = view.identity();
    let prepared = prepare_tir_view(&view, &expressions, &const_values, mode, None)?;
    Ok((prepared, identity))
}

#[test]
fn preparation_modes_return_one_identity_bound_foldable_result() {
    let (value, identity) = prepare_root(
        TemplateType::String,
        |builder, table, _, _| {
            let text = table.intern("value");
            let text_node = builder.push_text_node(text, 5, TemplateSegmentOrigin::Body, None);
            builder.push_sequence_node(vec![text_node], None)
        },
        TemplatePreparationMode::Value,
    )
    .expect("Value preparation should succeed");
    let (const_required, const_identity) = prepare_root(
        TemplateType::String,
        |builder, table, _, _| {
            let text = table.intern("value");
            let text_node = builder.push_text_node(text, 5, TemplateSegmentOrigin::Body, None);
            builder.push_sequence_node(vec![text_node], None)
        },
        TemplatePreparationMode::ConstRequired,
    )
    .expect("ConstRequired preparation should succeed");

    match (value.outcome, const_required.outcome) {
        (TemplatePreparationOutcome::Foldable, TemplatePreparationOutcome::Foldable) => {
            assert_eq!(value.identity, identity);
            assert_eq!(const_required.identity, const_identity);
            assert_eq!(value.identity, const_required.identity);
            assert!(value.facts.is_const_evaluable_shape);
            assert_eq!(
                value.facts.final_value_kind,
                TemplateConstValueKind::RenderableString
            );
        }
        (value, const_required) => panic!(
            "simple text must be exclusively foldable in both modes: {value:?} / {const_required:?}"
        ),
    }
}

#[test]
fn preparation_preserves_structural_wrapper_shape_for_value_callers() {
    let (prepared, _) = prepare_root(
        TemplateType::String,
        |builder, _, _, _| {
            let slot = builder.push_slot_node(SlotKey::Default, None);
            builder.push_sequence_node(vec![slot], None)
        },
        TemplatePreparationMode::Value,
    )
    .expect("unfilled wrapper preparation should succeed");

    assert!(matches!(
        prepared,
        TemplatePreparation {
            outcome: TemplatePreparationOutcome::Foldable,
            facts,
            ..
        } if facts.final_value_kind == TemplateConstValueKind::WrapperTemplate
    ));
}

#[test]
fn preparation_keeps_wrapper_identity_for_inherited_named_wrapper_slots() {
    let (prepared, _) = prepare_root(
        TemplateType::String,
        |builder, table, _, _| {
            let row_style = table.intern("row_style");
            let named_slot = builder.push_slot_node(SlotKey::Named(row_style), None);
            let wrapper_root = builder.push_sequence_node(vec![named_slot], None);
            let named_wrapper = builder.finish_template(
                wrapper_root,
                Style::default(),
                TemplateType::String,
                TemplateIrSummary::default(),
                None,
            );
            let inherited_set =
                builder
                    .store
                    .push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
                        named_wrapper,
                        TemplateTirPhase::Composed,
                        TemplateViewContext::default(),
                    )]);

            let fixed_text = table.intern("fixed");
            let fixed_text_len = table.resolve(fixed_text).len();
            let fixed_text_node = builder.push_text_node(
                fixed_text,
                fixed_text_len,
                TemplateSegmentOrigin::Body,
                None,
            );
            let fixed_template = builder.finish_template(
                fixed_text_node,
                Style::default(),
                TemplateType::String,
                TemplateIrSummary::default(),
                None,
            );

            let fixed_occurrence = builder.store.next_child_template_occurrence_id();
            let fixed_child = builder.store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::ChildTemplate {
                    reference: TemplateTirChildReference::new(
                        fixed_template,
                        TemplateTirPhase::Composed,
                        TemplateViewContext::default(),
                    ),
                    occurrence_id: fixed_occurrence,
                },
                None,
            ));
            let overlay = builder
                .store
                .allocate_wrapper_context_overlay(TirWrapperContextOverlay {
                    contexts: vec![(
                        fixed_occurrence,
                        TirWrapperContext {
                            inherited_wrapper_set: Some(inherited_set),
                            skip_parent_child_wrappers: false,
                            application_mode: TirWrapperApplicationMode::Always,
                        },
                    )],
                })
                .expect("wrapper-context overlay allocation");
            let nested_context = TemplateViewContext {
                wrapper_context: Some(overlay),
                ..TemplateViewContext::default()
            };
            let nested_root = builder.push_sequence_node(vec![fixed_child], None);
            let nested_template = builder.finish_template(
                nested_root,
                Style::default(),
                TemplateType::String,
                TemplateIrSummary::default(),
                None,
            );

            builder.push_child_template_node_with_reference(
                TemplateTirChildReference::new(
                    nested_template,
                    TemplateTirPhase::Composed,
                    nested_context,
                ),
                None,
            )
        },
        TemplatePreparationMode::Value,
    )
    .expect("context-only wrapper slot preparation should succeed");

    assert_eq!(
        prepared.facts.final_value_kind,
        TemplateConstValueKind::WrapperTemplate,
        "the enclosing value must keep wrapper-template identity"
    );
    assert!(
        matches!(prepared.outcome, TemplatePreparationOutcome::Foldable),
        "the wrapper pattern is compile-time known even though its name is unresolved"
    );
}

#[test]
fn preparation_returns_runtime_with_exact_identity_for_runtime_expression() {
    let (prepared, identity) = prepare_root(
        TemplateType::String,
        |builder, table, expressions, _| {
            let expression = builder.push_dynamic_expression_node(
                runtime_expression(expressions, table),
                TemplateSegmentOrigin::Body,
                None,
            );
            builder.push_sequence_node(vec![expression], None)
        },
        TemplatePreparationMode::Value,
    )
    .expect("runtime preparation should succeed");

    match prepared {
        TemplatePreparation {
            identity: prepared_identity,
            outcome: TemplatePreparationOutcome::Runtime(reason),
            ..
        } => {
            assert_eq!(prepared_identity, identity);
            assert_eq!(reason, RuntimeTemplateReason::RuntimeExpression);
        }
        other => panic!("runtime expression must be exclusively runtime: {other:?}"),
    }
}

#[test]
fn preparation_uses_structural_const_facts_for_static_string_function() {
    let (prepared, _) = prepare_root(
        TemplateType::StringFunction,
        |builder, table, _, _| {
            let text = table.intern("static function body");
            let text_node = builder.push_text_node(
                text,
                "static function body".len(),
                TemplateSegmentOrigin::Body,
                None,
            );
            builder.push_sequence_node(vec![text_node], None)
        },
        TemplatePreparationMode::Value,
    )
    .expect("StringFunction preparation should succeed");

    assert!(matches!(
        prepared.outcome,
        TemplatePreparationOutcome::Foldable
    ));
}

#[test]
fn preparation_classifies_slot_insert_helpers() {
    let (slot_insert, _) = prepare_root(
        TemplateType::SlotInsert(SlotKey::Default),
        |builder, table, _, _| {
            let text = table.intern("slot");
            let text_node = builder.push_text_node(text, 4, TemplateSegmentOrigin::Body, None);
            builder.push_sequence_node(vec![text_node], None)
        },
        TemplatePreparationMode::Value,
    )
    .expect("slot insert preparation should succeed");
    assert!(matches!(
        slot_insert.outcome,
        TemplatePreparationOutcome::SlotInsertHelper
    ));
}

/// An escaped root `$in` helper keeps helper identity even when its own content
/// is runtime-dependent.
///
/// WHAT: the root is a `SlotInsert` with one runtime function-call body.
/// WHY: finalization uses this classification to reject the helper instead of
///      handing a neutral runtime template to HIR.
#[test]
fn preparation_classifies_runtime_dependent_root_slot_insert_as_helper() {
    let (slot_insert, _) = prepare_root(
        TemplateType::SlotInsert(SlotKey::Default),
        |builder, table, expressions, _| {
            let expression = runtime_expression(expressions, table);
            let dynamic_node =
                builder.push_dynamic_expression_node(expression, TemplateSegmentOrigin::Body, None);
            builder.push_sequence_node(vec![dynamic_node], None)
        },
        TemplatePreparationMode::Value,
    )
    .expect("runtime-dependent slot insert preparation should succeed");

    assert!(
        !slot_insert.facts.is_const_evaluable_shape,
        "the fixture must stay runtime-dependent to exercise the classification boundary"
    );
    assert_eq!(
        slot_insert.facts.final_value_kind,
        TemplateConstValueKind::NonConst,
        "a runtime-dependent helper must stay non-constant for const gates"
    );
    assert!(
        matches!(
            slot_insert.outcome,
            TemplatePreparationOutcome::SlotInsertHelper
        ),
        "an escaped root insert must stay a helper, not runtime content: {:?}",
        slot_insert.outcome
    );
}

#[test]
fn preparation_mode_controls_const_required_conditional_validation() {
    let build_conditional = |builder: &mut TemplateIrBuilder<'_>,
                             table: &mut StringTable,
                             expressions: &mut AstExpressionBuilder,
                             _constants: &mut ConstValueStore| {
        let body_text = table.intern("body");
        let body = builder.push_text_node(body_text, 4, TemplateSegmentOrigin::Body, None);
        builder.push_conditional_node(
            TemplateBranchSelector::Bool(runtime_expression(expressions, table)),
            body,
            None,
        )
    };

    let (value, _) = prepare_root(
        TemplateType::StringFunction,
        build_conditional,
        TemplatePreparationMode::Value,
    )
    .expect("Value mode should preserve lazy conditional runtime semantics");
    assert!(matches!(
        value.outcome,
        TemplatePreparationOutcome::Runtime(_)
    ));

    let const_required = prepare_root(
        TemplateType::StringFunction,
        build_conditional,
        TemplatePreparationMode::ConstRequired,
    )
    .expect_err("ConstRequired mode should retain the conditional diagnostic");
    let TemplateError::Diagnostic(diagnostic) = const_required else {
        panic!("ConstRequired conditional rejection should remain a source diagnostic");
    };
    assert_structure_reason(
        diagnostic,
        InvalidTemplateStructureCode::TemplateIfConditionNotConst,
    );
}

#[test]
fn preparation_const_required_recurses_through_coerced_loop_condition() {
    let result = prepare_root(
        TemplateType::StringFunction,
        |builder, table, expressions, constants| {
            let condition = expressions
                .bool(constants, true, None, ValueMode::ImmutableOwned)
                .expect("literal fits expression store")
                .id();
            let coerced_once = expressions
                .coerced(expressions.own(condition), builtin_type_ids::BOOL)
                .expect("coercion fits expression store")
                .id();
            let coerced_twice = expressions
                .coerced(expressions.own(coerced_once), builtin_type_ids::BOOL)
                .expect("coercion fits expression store")
                .id();
            let body_text = table.intern("body");
            let body = builder.push_text_node(body_text, 4, TemplateSegmentOrigin::Body, None);
            builder.push_loop_node(
                TemplateLoopHeader::Conditional {
                    condition: coerced_twice,
                },
                body,
                None,
                None,
            )
        },
        TemplatePreparationMode::ConstRequired,
    );

    let TemplateError::Diagnostic(diagnostic) =
        result.expect_err("ConstRequired mode must inspect the effective coerced condition")
    else {
        panic!("const-true loop rejection should remain a source diagnostic");
    };
    assert_structure_reason(
        diagnostic,
        InvalidTemplateStructureCode::TemplateConditionalLoopConstTrue,
    );
}

#[test]
fn preparation_continues_after_runtime_dependence_to_malformed_authority() {
    let result = prepare_root(
        TemplateType::StringFunction,
        |builder, table, expressions, _| {
            let runtime = builder.push_dynamic_expression_node(
                runtime_expression(expressions, table),
                TemplateSegmentOrigin::Body,
                None,
            );
            builder.push_sequence_node(vec![runtime, TemplateIrNodeId::new(999)], None)
        },
        TemplatePreparationMode::Value,
    );

    let error = result.expect_err("malformed authority must not be hidden by runtime dependence");
    let TemplateError::Infrastructure(error) = error else {
        panic!("missing TIR authority should remain an infrastructure error");
    };
    assert!(error.primary.message.contains("TIR preparation: node"));
}

#[test]
fn preparation_reenters_nested_template_payload_authority() {
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let context = TemplateViewContext::default();
    let nested_id = store.push_template(TemplateIr::new(
        TemplateIrNodeId::new(999),
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    ));
    let nested_template = Template {
        tir_reference: TemplateTirReference {
            root: nested_id,
            phase: TemplateTirPhase::Composed,
            context,
        },
        span: None,
        body_only_directive_span: None,
    };
    let outer_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let dynamic = builder.push_dynamic_expression_node(
            expressions
                .template(nested_template, ValueMode::ImmutableOwned)
                .expect("test template expression should construct")
                .id(),
            TemplateSegmentOrigin::Body,
            None,
        );
        let root = builder.push_sequence_node(vec![dynamic], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    let view = TirView::new(&store, outer_id, TemplateTirPhase::Composed, context)
        .expect("outer view should construct");

    let const_values = ConstValueStore::default();
    let error = prepare_tir_view(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    )
    .expect_err("nested template authority must be traversed");
    let TemplateError::Infrastructure(error) = error else {
        panic!("nested authority failure must remain infrastructure");
    };
    assert!(error.primary.message.contains("TIR preparation: node"));
}

#[test]
fn preparation_classifies_nested_value_cycle_as_runtime() {
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let context = TemplateViewContext::default();
    let nested_id = TemplateIrId::new(store.template_count());
    let nested_value = || Template {
        tir_reference: TemplateTirReference {
            root: nested_id,
            phase: TemplateTirPhase::Composed,
            context,
        },
        span: None,
        body_only_directive_span: None,
    };
    {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let dynamic = builder.push_dynamic_expression_node(
            expressions
                .template(nested_value(), ValueMode::ImmutableOwned)
                .expect("test template expression should construct")
                .id(),
            TemplateSegmentOrigin::Body,
            None,
        );
        let root = builder.push_sequence_node(vec![dynamic], None);
        assert_eq!(
            builder.finish_template(
                root,
                Style::default(),
                TemplateType::String,
                TemplateIrSummary::default(),
                None,
            ),
            nested_id
        );
    }
    let mut outer_builder = TemplateIrBuilder::new(&mut store);
    let outer_dynamic = outer_builder.push_dynamic_expression_node(
        expressions
            .template(nested_value(), ValueMode::ImmutableOwned)
            .expect("test template expression should construct")
            .id(),
        TemplateSegmentOrigin::Body,
        None,
    );
    let outer_root = outer_builder.push_sequence_node(vec![outer_dynamic], None);
    let outer_id = outer_builder.finish_template(
        outer_root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    let view = TirView::new(&store, outer_id, TemplateTirPhase::Composed, context)
        .expect("outer nested-cycle view should construct");

    let const_values = ConstValueStore::default();
    let error = match prepare_tir_view(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    ) {
        Err(error) => error,
        Ok(prepared) => {
            panic!("nested value cycles must be InfrastructureFailure, got {prepared:?}")
        }
    };
    let TemplateError::Infrastructure(error) = error else {
        panic!("nested value cycles must stay on the infrastructure lane, got {error:?}");
    };
    assert_eq!(error.primary.kind, InfrastructureFailureKind::Internal);
}

/// Exact-view child cycles are internal authority failures, not runtime values.
#[test]
fn preparation_rejects_exact_child_cycle_as_internal_error() {
    let mut store = TemplateIrStore::new();
    let template_id = TemplateIrId::new(store.template_count());
    let child = TemplateTirChildReference::new(
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    );
    let mut builder = TemplateIrBuilder::new(&mut store);
    let child_node = builder.push_child_template_node_with_reference(child, None);
    let root = builder.push_sequence_node(vec![child_node], None);
    let actual_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );
    assert_eq!(actual_id, template_id);
    let view = TirView::new(
        &store,
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("cyclic view should construct");

    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let error = match prepare_tir_view(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    ) {
        Err(error) => error,
        Ok(prepared) => {
            panic!("exact-view child cycles must be InfrastructureFailure, got {prepared:?}")
        }
    };
    let TemplateError::Infrastructure(error) = error else {
        panic!("exact-view child cycles must stay on the infrastructure lane, got {error:?}");
    };
    assert_eq!(error.primary.kind, InfrastructureFailureKind::Internal);
}

#[test]
fn preparation_validates_runtime_slot_plan_authority() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let text = string_table.intern("slot plan");
        let node = builder.push_text_node(text, 9, TemplateSegmentOrigin::Body, None);
        builder.finish_template(
            node,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    MalformedTirStore::new(&mut store)
        .set_runtime_slot_plan(template_id, Some(TemplateSlotPlanId::new(999)));
    let view = TirView::new(
        &store,
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("view should construct before slot-plan preparation");

    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let error = prepare_tir_view(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    )
    .expect_err("missing runtime slot plan must remain authority failure");
    let TemplateError::Infrastructure(error) = error else {
        panic!("missing slot plan must remain infrastructure");
    };
    assert!(error.primary.message.contains("TIR preparation: slot plan"));
}

#[test]
fn preparation_classifies_runtime_slot_plan_and_site_as_runtime() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let render_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_text_node(
            string_table.intern("runtime site"),
            "runtime site".len(),
            TemplateSegmentOrigin::Body,
            None,
        )
    };
    let plan_id = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: vec![site_plan(RuntimeSlotSiteId(0), render_root)],
    });
    let runtime_site = store.push_node(TemplateIrNode::new(
        crate::compiler_frontend::ast::templates::tir::node::TemplateIrNodeKind::RuntimeSlotSite {
            plan: plan_id,
            site: RuntimeSlotSiteId(0),
        },
        None,
    ));
    let root = store.push_node(TemplateIrNode::new(
        crate::compiler_frontend::ast::templates::tir::node::TemplateIrNodeKind::Sequence {
            children: vec![runtime_site],
        },
        None,
    ));
    let template_id = store.push_template(TemplateIr::new(
        root,
        Style::default(),
        TemplateType::StringFunction,
        TemplateIrSummary::default(),
        None,
    ));
    store
        .attach_runtime_slot_plan(template_id, plan_id)
        .expect("runtime slot plan should attach to the template");

    let view = TirView::new(
        &store,
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("runtime-plan view should construct");
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let preparation = prepare_tir_view(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    )
    .expect("runtime-plan view should prepare");

    assert!(matches!(
        preparation.outcome,
        TemplatePreparationOutcome::Runtime(RuntimeTemplateReason::RuntimeSlotPlan)
            | TemplatePreparationOutcome::Runtime(RuntimeTemplateReason::RuntimeSlotSite)
    ));
}

#[test]
fn preparation_rejects_runtime_slot_site_from_a_different_plan() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let render_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_text_node(
            string_table.intern("site"),
            4,
            TemplateSegmentOrigin::Body,
            None,
        )
    };
    let owner_plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: vec![site_plan(RuntimeSlotSiteId(0), render_root)],
    });
    let other_plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: vec![site_plan(RuntimeSlotSiteId(0), render_root)],
    });
    let runtime_site = store.push_node(TemplateIrNode::new(
        crate::compiler_frontend::ast::templates::tir::node::TemplateIrNodeKind::RuntimeSlotSite {
            plan: other_plan,
            site: RuntimeSlotSiteId(0),
        },
        None,
    ));
    let template_id = store.push_template(TemplateIr::new(
        runtime_site,
        Style::default(),
        TemplateType::StringFunction,
        TemplateIrSummary::default(),
        None,
    ));
    store
        .attach_runtime_slot_plan(template_id, owner_plan)
        .expect("owner plan should attach");

    assert_preparation_authority_error(
        prepare_slot_plan_view(&store, template_id),
        "differs from the active plan",
    );
}

#[test]
fn preparation_rejects_out_of_range_runtime_slot_site() {
    let mut store = TemplateIrStore::new();
    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: Vec::new(),
    });
    let runtime_site = store.push_node(TemplateIrNode::new(
        crate::compiler_frontend::ast::templates::tir::node::TemplateIrNodeKind::RuntimeSlotSite {
            plan,
            site: RuntimeSlotSiteId(0),
        },
        None,
    ));
    let template_id = store.push_template(TemplateIr::new(
        runtime_site,
        Style::default(),
        TemplateType::StringFunction,
        TemplateIrSummary::default(),
        None,
    ));
    store
        .attach_runtime_slot_plan(template_id, plan)
        .expect("runtime slot plan should attach");

    assert_preparation_authority_error(prepare_slot_plan_view(&store, template_id), "outside plan");
}

#[test]
fn preparation_rejects_mismatched_runtime_slot_site_identity() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let render_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_text_node(
            string_table.intern("site"),
            4,
            TemplateSegmentOrigin::Body,
            None,
        )
    };
    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: vec![site_plan(RuntimeSlotSiteId(0), render_root)],
    });
    MalformedTirStore::new(&mut store)
        .replace_slot_sites(plan, vec![site_plan(RuntimeSlotSiteId(7), render_root)]);
    let runtime_site = store.push_node(TemplateIrNode::new(
        crate::compiler_frontend::ast::templates::tir::node::TemplateIrNodeKind::RuntimeSlotSite {
            plan,
            site: RuntimeSlotSiteId(7),
        },
        None,
    ));
    let template_id = store.push_template(TemplateIr::new(
        runtime_site,
        Style::default(),
        TemplateType::StringFunction,
        TemplateIrSummary::default(),
        None,
    ));
    store
        .attach_runtime_slot_plan(template_id, plan)
        .expect("runtime slot plan should attach");

    assert_preparation_authority_error(
        prepare_slot_plan_view(&store, template_id),
        "does not match its index",
    );
}

#[test]
fn preparation_reports_missing_wrapper_root_without_a_separate_slot_layout_walk() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let missing_root = TemplateIrNodeId::new(999);
    let wrapper_template = store.push_template(TemplateIr::new(
        missing_root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    ));
    let wrapper_set = store.push_wrapper_set(TemplateWrapperSet {
        wrappers: vec![TemplateWrapperReference::new(
            wrapper_template,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        )],
    });
    let outer_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let root = builder.push_text_node(
            string_table.intern("outer"),
            "outer".len(),
            TemplateSegmentOrigin::Body,
            None,
        );
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    store
        .set_conditional_child_wrapper_set(outer_template, wrapper_set)
        .expect("wrapper set should attach to the outer template");

    let error = prepare_slot_plan_view(&store, outer_template)
        .expect_err("preparation should reject the missing wrapper root");
    let TemplateError::Infrastructure(error) = error else {
        panic!("missing wrapper root should remain an infrastructure error");
    };
    assert!(
        error.primary.message.contains("TIR preparation: node"),
        "preparation should own missing wrapper-root validation, got: {}",
        error.primary.message
    );
}

#[test]
fn runtime_contribution_constness_propagates_option_capture_bindings() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut type_environment = TypeEnvironment::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let string_type_id = type_environment.builtins().string;
    let capture_name = string_table.intern("value");
    let capture_path = path_fork
        .try_intern_portable_path("main.moth/#value", &mut string_table)
        .expect("test path fits");
    let scrutinee = expressions
        .option_none_with_type_id(
            &mut const_values,
            string_type_id,
            &mut type_environment,
            None,
        )
        .expect("test option none should construct")
        .id();
    let capture_expression = expressions
        .reference_with_type_id(
            capture_path,
            string_type_id,
            None,
            ValueMode::ImmutableOwned,
            ConstRecordState::RuntimeValue,
        )
        .expect("test capture reference should construct")
        .id();
    let root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let body_expression = builder.push_dynamic_expression_node(
            capture_expression,
            TemplateSegmentOrigin::Body,
            None,
        );
        let body = builder.push_sequence_node(vec![body_expression], None);
        let selector = TemplateBranchSelector::OptionPresentCapture {
            scrutinee,
            pattern: Box::new(MatchPattern::OptionPresentCapture {
                name: capture_name,
                binding_path: capture_path,
                inner_type_id: string_type_id,
                span: None,
                binding_span: None,
            }),
        };
        builder.push_conditional_node(selector, body, None)
    };

    assert!(
        crate::compiler_frontend::ast::templates::tir::tir_node_is_const_evaluable_value(
            &store,
            &expressions,
            &const_values,
            root,
            false,
            None,
        )
        .expect("constness query should preserve store authority"),
        "a const option capture must make its binding available to the conditional body"
    );
}

#[test]
fn preparation_validates_wrapper_set_authority() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let text = string_table.intern("wrapper set");
        let node = builder.push_text_node(text, 11, TemplateSegmentOrigin::Body, None);
        builder.finish_template(
            node,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    MalformedTirStore::new(&mut store)
        .set_conditional_child_wrapper_set(template_id, Some(TemplateWrapperSetId::new(999)));
    let view = TirView::new(
        &store,
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("view should construct before wrapper-set preparation");

    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let error = prepare_tir_view(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    )
    .expect_err("missing wrapper set must remain authority failure");
    let TemplateError::Infrastructure(error) = error else {
        panic!("missing wrapper set must remain infrastructure");
    };
    assert!(
        error
            .primary
            .message
            .contains("TIR preparation: wrapper set")
    );
}

fn prepare_slot_plan_view(
    store: &TemplateIrStore,
    template_id: TemplateIrId,
) -> Result<TemplatePreparation, TemplateError> {
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let view = TirView::new(
        store,
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )?;
    prepare_tir_view(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    )
}

fn assert_preparation_authority_error(
    result: Result<TemplatePreparation, TemplateError>,
    marker: &str,
) {
    let error = result.expect_err("malformed contribution marker must be an authority error");
    let TemplateError::Infrastructure(error) = error else {
        panic!("contribution-source authority must stay infrastructure, got {error:?}");
    };
    assert!(
        error.primary.message.contains(marker),
        "expected {marker:?} in {}",
        error.primary.message
    );
}

fn empty_source_plan(
    source: RuntimeSlotContributionSourceId,
    render_root: TemplateIrNodeId,
) -> TemplateSlotContributionSourcePlan {
    TemplateSlotContributionSourcePlan {
        output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
        source,
        target: SlotKey::Default,
        render_root,
        span: None,
    }
}

fn site_plan(site: RuntimeSlotSiteId, render_root: TemplateIrNodeId) -> TemplateSlotSitePlan {
    TemplateSlotSitePlan {
        output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
        site,
        key: SlotKey::Default,
        render_root,
        span: None,
    }
}

#[test]
fn preparation_rejects_contribution_marker_with_wrong_plan() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let text = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_text_node(
            string_table.intern("x"),
            1,
            TemplateSegmentOrigin::Body,
            None,
        )
    };
    let owner_plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![empty_source_plan(RuntimeSlotContributionSourceId(0), text)],
        slot_sites: vec![],
    });
    let other_plan = TemplateSlotPlanId::new(owner_plan.index() + 1);
    let marker = push_runtime_slot_contribution_source(
        &mut store,
        other_plan,
        RuntimeSlotContributionSourceId(0),
        ContributionShape::Other,
        false,
        None,
    );
    MalformedTirStore::new(&mut store)
        .replace_slot_sites(owner_plan, vec![site_plan(RuntimeSlotSiteId(0), marker)]);
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.finish_template(
            text,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    MalformedTirStore::new(&mut store).set_runtime_slot_plan(template_id, Some(owner_plan));

    assert_preparation_authority_error(
        prepare_slot_plan_view(&store, template_id),
        "differs from the active plan",
    );
}

#[test]
fn preparation_rejects_contribution_marker_outside_owning_plan() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let marker = {
        let plan = store.push_slot_plan(TemplateSlotPlan {
            contribution_sources: vec![],
            slot_sites: vec![],
        });
        push_runtime_slot_contribution_source(
            &mut store,
            plan,
            RuntimeSlotContributionSourceId(0),
            ContributionShape::Other,
            false,
            None,
        )
    };
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let text = string_table.intern("plain");
        let text_node = builder.push_text_node(text, 5, TemplateSegmentOrigin::Body, None);
        let root = builder.push_sequence_node(vec![text_node, marker], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };

    assert_preparation_authority_error(
        prepare_slot_plan_view(&store, template_id),
        "outside its owning plan",
    );
}

/// Builds the shape runtime site planning produces when a control-flow
/// contribution receives a conditional child wrapper whose named slot
/// replays a plan-qualified contribution marker.
///
/// The returned template owns the plan; its site render root is a child template
/// carrying that conditional wrapper set.
fn plan_with_marker_conditional_wrapper(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    marker_plan: Option<TemplateSlotPlanId>,
) -> TemplateIrId {
    let source_text = {
        let mut builder = TemplateIrBuilder::new(store);
        builder.push_text_node(
            string_table.intern("source"),
            6,
            TemplateSegmentOrigin::Body,
            None,
        )
    };
    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![empty_source_plan(
            RuntimeSlotContributionSourceId(0),
            source_text,
        )],
        slot_sites: Vec::new(),
    });

    let wrapper_marker = push_runtime_slot_contribution_source(
        store,
        marker_plan.unwrap_or(plan),
        RuntimeSlotContributionSourceId(0),
        ContributionShape::Other,
        false,
        None,
    );
    let wrapper_root = {
        let mut builder = TemplateIrBuilder::new(store);
        let text = builder.push_text_node(
            string_table.intern("wrapper"),
            7,
            TemplateSegmentOrigin::Body,
            None,
        );
        builder.push_sequence_node(vec![text, wrapper_marker], None)
    };
    let wrapper_template = store.push_template(TemplateIr::new(
        wrapper_root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    ));
    let wrapper_set = store.push_wrapper_set(TemplateWrapperSet {
        wrappers: vec![TemplateWrapperReference::new(
            wrapper_template,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        )],
    });

    let source_root = push_runtime_slot_contribution_source(
        store,
        plan,
        RuntimeSlotContributionSourceId(0),
        ContributionShape::Other,
        false,
        None,
    );
    let site_render_root = attach_conditional_wrapper_set(store, source_root, wrapper_set)
        .expect("control-flow marker root should accept its conditional wrapper set");
    MalformedTirStore::new(store).replace_slot_sites(
        plan,
        vec![site_plan(RuntimeSlotSiteId(0), site_render_root)],
    );

    let runtime_site = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::RuntimeSlotSite {
            plan,
            site: RuntimeSlotSiteId(0),
        },
        None,
    ));
    let template_id = store.push_template(TemplateIr::new(
        runtime_site,
        Style::default(),
        TemplateType::StringFunction,
        TemplateIrSummary::default(),
        None,
    ));
    store
        .attach_runtime_slot_plan(template_id, plan)
        .expect("runtime slot plan should attach");
    template_id
}

#[test]
fn preparation_validates_plan_markers_inside_plan_conditional_wrapper_sets() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let template_id = plan_with_marker_conditional_wrapper(&mut store, &mut string_table, None);

    let prepared = prepare_slot_plan_view(&store, template_id).expect(
        "a conditional wrapper marker belongs to the plan that reaches it through its owning template",
    );
    assert!(
        matches!(
            prepared.outcome,
            TemplatePreparationOutcome::Runtime(
                RuntimeTemplateReason::RuntimeSlotPlan
                    | RuntimeTemplateReason::WrapperApplication
                    | RuntimeTemplateReason::RuntimeSlotSite
            )
        ),
        "plan-qualified wrapper markers must stay runtime, got {:?}",
        prepared.outcome
    );
    assert!(!prepared.facts.is_const_evaluable_shape);
}

#[test]
fn preparation_rejects_foreign_plan_markers_inside_conditional_wrapper_sets() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let foreign_plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: Vec::new(),
    });
    let template_id =
        plan_with_marker_conditional_wrapper(&mut store, &mut string_table, Some(foreign_plan));

    assert_preparation_authority_error(
        prepare_slot_plan_view(&store, template_id),
        "differs from the active plan",
    );
}

#[test]
fn preparation_rejects_plan_markers_in_wrapper_sets_outside_any_plan() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: Vec::new(),
    });
    let marker = push_runtime_slot_contribution_source(
        &mut store,
        plan,
        RuntimeSlotContributionSourceId(0),
        ContributionShape::Other,
        false,
        None,
    );
    let wrapper_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let text = builder.push_text_node(
            string_table.intern("wrapper"),
            7,
            TemplateSegmentOrigin::Body,
            None,
        );
        builder.push_sequence_node(vec![text, marker], None)
    };
    let wrapper_template = store.push_template(TemplateIr::new(
        wrapper_root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    ));
    let wrapper_set = store.push_wrapper_set(TemplateWrapperSet {
        wrappers: vec![TemplateWrapperReference::new(
            wrapper_template,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        )],
    });
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let root = builder.push_text_node(
            string_table.intern("plain"),
            5,
            TemplateSegmentOrigin::Body,
            None,
        );
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    MalformedTirStore::new(&mut store)
        .set_conditional_child_wrapper_set(template_id, Some(wrapper_set));

    assert_preparation_authority_error(
        prepare_slot_plan_view(&store, template_id),
        "outside its owning plan",
    );
}

#[test]
fn preparation_rejects_out_of_range_contribution_source() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let text = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let interned = string_table.intern("src");
        builder.push_text_node(interned, 3, TemplateSegmentOrigin::Body, None)
    };
    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![empty_source_plan(RuntimeSlotContributionSourceId(0), text)],
        slot_sites: vec![],
    });
    let marker = push_runtime_slot_contribution_source(
        &mut store,
        plan,
        RuntimeSlotContributionSourceId(1),
        ContributionShape::Other,
        false,
        None,
    );
    MalformedTirStore::new(&mut store)
        .replace_slot_sites(plan, vec![site_plan(RuntimeSlotSiteId(0), marker)]);
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.finish_template(
            text,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    MalformedTirStore::new(&mut store).set_runtime_slot_plan(template_id, Some(plan));

    assert_preparation_authority_error(prepare_slot_plan_view(&store, template_id), "outside plan");
}

#[test]
fn preparation_rejects_source_identity_mismatch() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let text = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let interned = string_table.intern("src");
        builder.push_text_node(interned, 3, TemplateSegmentOrigin::Body, None)
    };
    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![empty_source_plan(RuntimeSlotContributionSourceId(0), text)],
        slot_sites: vec![],
    });
    MalformedTirStore::new(&mut store).replace_contribution_sources(
        plan,
        vec![empty_source_plan(RuntimeSlotContributionSourceId(7), text)],
    );
    let marker = push_runtime_slot_contribution_source(
        &mut store,
        plan,
        RuntimeSlotContributionSourceId(0),
        ContributionShape::Other,
        false,
        None,
    );
    MalformedTirStore::new(&mut store)
        .replace_slot_sites(plan, vec![site_plan(RuntimeSlotSiteId(0), marker)]);
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.finish_template(
            text,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    MalformedTirStore::new(&mut store).set_runtime_slot_plan(template_id, Some(plan));

    assert_preparation_authority_error(
        prepare_slot_plan_view(&store, template_id),
        "does not match its index",
    );
}

#[test]
fn preparation_rejects_plan_a_source_inside_plan_b() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let text = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let interned = string_table.intern("src");
        builder.push_text_node(interned, 3, TemplateSegmentOrigin::Body, None)
    };
    let plan_a = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![empty_source_plan(RuntimeSlotContributionSourceId(0), text)],
        slot_sites: vec![],
    });
    let plan_a_marker = push_runtime_slot_contribution_source(
        &mut store,
        plan_a,
        RuntimeSlotContributionSourceId(0),
        ContributionShape::Other,
        false,
        None,
    );
    let plan_b = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![empty_source_plan(RuntimeSlotContributionSourceId(0), text)],
        slot_sites: vec![site_plan(RuntimeSlotSiteId(0), plan_a_marker)],
    });
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.finish_template(
            text,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    MalformedTirStore::new(&mut store).set_runtime_slot_plan(template_id, Some(plan_b));

    assert_preparation_authority_error(
        prepare_slot_plan_view(&store, template_id),
        "differs from the active plan",
    );
}

#[test]
fn preparation_keeps_nested_plans_with_local_source_zero_independent() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let inner_text = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let interned = string_table.intern("inner");
        builder.push_text_node(interned, 5, TemplateSegmentOrigin::Body, None)
    };
    let inner_marker = {
        let inner_plan = store.push_slot_plan(TemplateSlotPlan {
            contribution_sources: vec![empty_source_plan(
                RuntimeSlotContributionSourceId(0),
                inner_text,
            )],
            slot_sites: vec![],
        });
        let marker = push_runtime_slot_contribution_source(
            &mut store,
            inner_plan,
            RuntimeSlotContributionSourceId(0),
            ContributionShape::Other,
            false,
            None,
        );
        MalformedTirStore::new(&mut store)
            .replace_slot_sites(inner_plan, vec![site_plan(RuntimeSlotSiteId(0), marker)]);
        let mut inner_template = TemplateIr::new(
            inner_text,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        );
        inner_template.runtime_slot_plan = Some(inner_plan);
        store.push_template(inner_template)
    };
    let outer_text = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let interned = string_table.intern("outer");
        builder.push_text_node(interned, 5, TemplateSegmentOrigin::Body, None)
    };
    let child_node = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(
                inner_marker,
                TemplateTirPhase::Composed,
                TemplateViewContext::default(),
            ),
            None,
        )
    };
    let outer_plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![empty_source_plan(
            RuntimeSlotContributionSourceId(0),
            child_node,
        )],
        slot_sites: vec![],
    });
    let outer_marker = push_runtime_slot_contribution_source(
        &mut store,
        outer_plan,
        RuntimeSlotContributionSourceId(0),
        ContributionShape::Other,
        false,
        None,
    );
    MalformedTirStore::new(&mut store).replace_slot_sites(
        outer_plan,
        vec![site_plan(RuntimeSlotSiteId(0), outer_marker)],
    );
    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.finish_template(
            outer_text,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    MalformedTirStore::new(&mut store).set_runtime_slot_plan(template_id, Some(outer_plan));

    prepare_slot_plan_view(&store, template_id).expect("nested plans may both use local source 0");
}

/// Repeated site occurrences must not make preparation rewalk the owning plan's roots.
#[cfg(feature = "benchmark_counters")]
#[test]
fn preparation_walks_runtime_slot_sites_without_retraversing_owned_roots() {
    use crate::compiler_frontend::instrumentation::{
        AstCounter, lock_counter_test, reset_ast_counters, test_read_ast_counter,
    };

    let _guard = lock_counter_test();

    for count in [4, 16] {
        let mut store = TemplateIrStore::new();
        let mut builder = TemplateIrBuilder::new(&mut store);
        let contribution_sources = (0..count)
            .map(|index| {
                empty_source_plan(
                    RuntimeSlotContributionSourceId(index),
                    builder.push_sequence_node(Vec::new(), None),
                )
            })
            .collect();
        let slot_sites = (0..count)
            .map(|index| {
                site_plan(
                    RuntimeSlotSiteId(index),
                    builder.push_sequence_node(Vec::new(), None),
                )
            })
            .collect();
        let plan_id = store.push_slot_plan(TemplateSlotPlan {
            contribution_sources,
            slot_sites,
        });
        let markers: Vec<_> = (0..count)
            .map(|index| {
                store.push_node(TemplateIrNode::new(
                    TemplateIrNodeKind::RuntimeSlotSite {
                        plan: plan_id,
                        site: RuntimeSlotSiteId(index),
                    },
                    None,
                ))
            })
            .collect();
        let template_id = {
            let mut builder = TemplateIrBuilder::new(&mut store);
            let root = builder.push_sequence_node(markers, None);
            builder.finish_template(
                root,
                Style::default(),
                TemplateType::StringFunction,
                TemplateIrSummary::default(),
                None,
            )
        };
        store
            .attach_runtime_slot_plan(template_id, plan_id)
            .expect("runtime slot plan should attach");
        let owned_nodes = store.node_count();

        reset_ast_counters();
        let prepared = prepare_slot_plan_view(&store, template_id)
            .expect("repeated runtime slot sites should prepare in their owning view");
        let visits = test_read_ast_counter(AstCounter::TirPreparationNodesVisited);
        assert_eq!(
            visits, owned_nodes,
            "preparing {count} independent sites should visit every owned node once"
        );
        assert!(matches!(
            prepared.outcome,
            TemplatePreparationOutcome::Runtime(RuntimeTemplateReason::RuntimeSlotPlan)
        ));
    }
}

/// One runtime `I32` call, so a collection step keeps its authored signed-integer type.
fn runtime_i32_expression(
    expressions: &mut AstExpressionBuilder,
    string_table: &mut StringTable,
) -> ExprId {
    let mut path_fork = PathInternerFork::empty();
    let scope = path_fork
        .try_intern_portable_path("main.moth", string_table)
        .expect("test path fits");
    let name = path_fork
        .try_intern_child(scope, string_table.intern("runtime_i32"))
        .expect("test path fits");
    expressions
        .function_call_with_typed_arguments(
            name,
            Vec::new(),
            vec![builtin_type_ids::fixed_scalar(FixedScalar::I32)],
            None,
        )
        .expect("runtime fixture call fits expression store")
        .id()
}

#[test]
fn preparation_const_required_reports_a_runtime_collection_step() {
    // The source and its length are const, so only the step keeps the template from folding.
    // A runtime-only step must keep the AST slice's const-required diagnostic, not a pending
    // step or a source error.
    let result = prepare_root(
        TemplateType::StringFunction,
        |builder, table, expressions, constants| {
            let item = expressions
                .fixed_scalar(
                    constants,
                    FixedScalarValue::signed(FixedScalar::I32, 1).expect("literal fits I32"),
                    None,
                    ValueMode::ImmutableOwned,
                )
                .expect("literal fits expression store");
            let mut type_environment = TypeEnvironment::new();
            let iterable = expressions
                .collection_with_type_id(
                    vec![item],
                    CollectionExpressionType {
                        element_type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                        fixed_capacity: None,
                        collection_type_id: None,
                    },
                    &mut type_environment,
                    None,
                    ValueMode::ImmutableOwned,
                )
                .expect("collection literal fits expression store")
                .id();
            let step = runtime_i32_expression(expressions, table);
            let body_text = table.intern("body");
            let body = builder.push_text_node(body_text, 4, TemplateSegmentOrigin::Body, None);
            builder.push_loop_node(
                TemplateLoopHeader::Collection {
                    bindings: Box::new(LoopBindings {
                        item: None,
                        index: None,
                    }),
                    iterable,
                    step: Some(step),
                },
                body,
                None,
                None,
            )
        },
        TemplatePreparationMode::ConstRequired,
    );

    let TemplateError::Diagnostic(diagnostic) =
        result.expect_err("a runtime-only collection step must keep the const-required diagnostic")
    else {
        panic!("a runtime collection step must remain a source diagnostic");
    };
    assert_structure_reason(
        diagnostic,
        InvalidTemplateStructureCode::TemplateLoopStepNotConst,
    );
}

#[test]
fn preparation_const_required_accepts_a_module_constant_collection_step() {
    // A collection step may name a module constant exactly like a range step. The step is
    // const-evaluable once that reference is accepted, so preparation must classify the
    // template as foldable instead of reporting the runtime-step diagnostic.
    use std::rc::Rc;
    use std::sync::Arc;

    use crate::compiler_frontend::ast::ast_nodes::{Declaration, DeclarationValue};
    use crate::compiler_frontend::ast::const_values::store::ConstValuePayload;
    use crate::compiler_frontend::ast::module_ast::environment::{
        DeclarationId, ResolvedConstantSet,
    };
    use crate::compiler_frontend::ast::templates::tir::preparation::prepare_tir_view_with_source_scope;
    use crate::compiler_frontend::ast::{ContextKind, ScopeContext, TopLevelDeclarationTable};
    use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
    use crate::compiler_frontend::tests::ast_fixture_support::reference_expr_with_type_id;

    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut path_fork = PathInternerFork::empty();

    let module_path = path_fork
        .try_intern_portable_path("preparation_tests.moth", &mut string_table)
        .expect("test path fits");
    let step_path = path_fork
        .try_intern_child(module_path, string_table.intern("step"))
        .expect("test path fits");
    let step_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let step_value = const_values
        .insert_resolved(
            step_type,
            ConstValuePayload::FixedScalar(
                FixedScalarValue::signed(FixedScalar::I32, -2).expect("literal fits I32"),
            ),
            None,
        )
        .expect("module constant value fits store");
    const_values
        .bind_module_constant(step_path, step_value)
        .expect("module constant binding fits store");

    let mut resolved_constants = ResolvedConstantSet::default();
    resolved_constants.insert(DeclarationId::from_index(0));
    let declarations = TopLevelDeclarationTable::new(
        vec![Declaration {
            id: step_path,
            type_id: step_type,
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        }],
        &path_fork,
    );
    let scope = ScopeContext::new_for_tests(
        ContextKind::Function,
        module_path,
        Rc::new(declarations),
        Arc::new(ExternalPackageRegistry::default()),
        0,
    )
    .with_resolved_module_constants(Rc::new(resolved_constants));

    let template_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let item = expressions
            .fixed_scalar(
                &mut const_values,
                FixedScalarValue::signed(FixedScalar::I32, 1).expect("literal fits I32"),
                None,
                ValueMode::ImmutableOwned,
            )
            .expect("literal fits expression store");
        let mut type_environment = TypeEnvironment::new();
        let iterable = expressions
            .collection_with_type_id(
                vec![item],
                CollectionExpressionType {
                    element_type_id: step_type,
                    fixed_capacity: None,
                    collection_type_id: None,
                },
                &mut type_environment,
                None,
                ValueMode::ImmutableOwned,
            )
            .expect("collection literal fits expression store")
            .id();
        let step = reference_expr_with_type_id(
            &mut expressions,
            step_path,
            step_type,
            None,
            ValueMode::ImmutableOwned,
        );
        let body_text = string_table.intern("body");
        let body = builder.push_text_node(body_text, 4, TemplateSegmentOrigin::Body, None);
        let root = builder.push_loop_node(
            TemplateLoopHeader::Collection {
                bindings: Box::new(LoopBindings {
                    item: None,
                    index: None,
                }),
                iterable,
                step: Some(step),
            },
            body,
            None,
            None,
        );
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::StringFunction,
            TemplateIrSummary::default(),
            None,
        )
    };

    let view = TirView::new(
        &store,
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("composed view fits store");
    let prepared = prepare_tir_view_with_source_scope(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::ConstRequired,
        &scope,
    )
    .expect("a module-constant collection step must classify as const");
    assert!(
        matches!(prepared.outcome, TemplatePreparationOutcome::Foldable),
        "a collection loop naming a module constant must stay foldable"
    );
}
