//! Owned HIR-handoff materialization tests.
//!
//! WHAT: checks that finalized TIR becomes owned runtime handoff data.
//! WHY: the AST/HIR boundary must consume one shared module store without
//! exposing TIR identity or store-internal traversal.

use crate::compiler_frontend::ast::ast_nodes::{AstNode, NodeKind};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_rewrite::{
    promote_replacement, replacement_input,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, CompletedOperation, ExprId, ExpressionOperationView,
};
use crate::compiler_frontend::ast::templates::template::TemplateConstValueKind;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, Template, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotSiteId;
use crate::compiler_frontend::ast::templates::tir::TemplateIrBuilder;
use crate::compiler_frontend::ast::templates::tir::ids::{
    ExpressionSiteId, SlotOccurrenceId, TemplateIrId, TemplateIrNodeId, TemplateSlotPlanId,
};
use crate::compiler_frontend::ast::templates::tir::node::{
    TemplateIr, TemplateIrNode, TemplateIrNodeKind, TemplateLoopHeaderExpressionSites,
    TirSlotPlaceholder,
};
use crate::compiler_frontend::ast::templates::tir::overlays::{
    TemplateViewContext, TirExpressionOverlay, TirSlotResolution, TirSlotResolutionOverlay,
    TirSlotResolutionOverlayId,
};
use crate::compiler_frontend::ast::templates::tir::preparation::TemplatePreparationFacts;
use crate::compiler_frontend::ast::templates::tir::refs::{
    TemplateTirChildReference, TemplateTirReference,
};
use crate::compiler_frontend::ast::templates::tir::store::{MalformedTirStore, TemplateIrStore};
use crate::compiler_frontend::ast::templates::tir::summary::{
    TemplateIrSummary, summarize_existing_root,
};
use crate::compiler_frontend::ast::templates::tir::view::{TemplateTirPhase, TirView};
use crate::compiler_frontend::ast::templates::tir::{
    PreparedRuntimeHandoff, RuntimeTemplateReason, TemplatePreparation, TemplatePreparationMode,
    TemplatePreparationOutcome, owned_runtime_handoff_for_prepared_view, prepare_tir_view,
};
use crate::compiler_frontend::ast::templates::tir::{TemplateSlotPlan, TemplateSlotSitePlan};
use crate::compiler_frontend::ast::templates::{
    OwnedRuntimeTemplateBody, OwnedRuntimeTemplateHandoff, OwnedRuntimeTemplateNode,
};
use crate::compiler_frontend::compiler_errors::{InfrastructureFailure, InfrastructureFailureKind};
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::folded_value::{OwnedFoldedString, OwnedFoldedStringPiece};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId,
};
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::value_mode::ValueMode;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

fn prepared_runtime(view: &TirView<'_>) -> TemplatePreparation {
    TemplatePreparation {
        identity: view.identity(),
        facts: TemplatePreparationFacts {
            is_const_evaluable_shape: false,
            has_retained_numeric_intakes: false,
            needs_const_validation: false,
            has_unfilled_slot_occurrences: false,
            has_open_slots: false,
            has_escaped_insert_helpers: false,
            final_value_kind: TemplateConstValueKind::NonConst,
        },
        outcome: TemplatePreparationOutcome::Runtime(RuntimeTemplateReason::RuntimeExpression),
    }
}

fn runtime_handoff_for_view(
    view: TirView<'_>,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    string_table: &StringTable,
) -> Result<PreparedRuntimeHandoff, InfrastructureFailure> {
    let prepared = prepared_runtime(&view);
    owned_runtime_handoff_for_prepared_view(
        &prepared,
        view,
        expressions,
        const_values,
        string_table,
        None,
    )
}

fn template_handoff_for_view(
    view: TirView<'_>,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    string_table: &StringTable,
) -> Result<OwnedRuntimeTemplateHandoff, InfrastructureFailure> {
    match runtime_handoff_for_view(view, expressions, const_values, string_table)? {
        PreparedRuntimeHandoff::RuntimeTemplate(handoff) => Ok(handoff),
        PreparedRuntimeHandoff::RuntimeSlotApplication(_) => {
            panic!("test view must use the general runtime-template handoff")
        }
    }
}

/// Pushes a literal text node into the store and returns its ID.
fn text_node_id(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    text: &str,
) -> TemplateIrNodeId {
    let text_id = string_table.intern(text);
    store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Text {
            text: text_id,
            byte_len: text.len(),
            origin: TemplateSegmentOrigin::Body,
        },
        None,
    ))
}

/// Finishes a simple text-function template from its root node.
fn finish_text_template(store: &mut TemplateIrStore, root: TemplateIrNodeId) -> TemplateIrId {
    store.push_template(TemplateIr::new(
        root,
        Style::default(),
        TemplateType::StringFunction,
        summarize_existing_root(store, root).expect("text template root is acyclic"),
        None,
    ))
}

/// Builds and finishes a one-node text template, returning its root ID.
fn text_template(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    text: &str,
) -> TemplateIrId {
    let text_node = text_node_id(store, string_table, text);
    finish_text_template(store, text_node)
}

/// Builds a bool-typed reference expression for selector/header overrides.
fn bool_reference_expression(
    expressions: &mut AstExpressionBuilder,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
    name: &str,
) -> ExprId {
    let path = path_fork
        .try_intern_portable_path(name, string_table)
        .expect("test path fits");
    expressions
        .reference_with_type_id(
            path,
            builtin_type_ids::BOOL,
            None,
            ValueMode::ImmutableReference,
        )
        .expect("bool reference expression should construct")
        .id()
}

/// Builds a structural string constant from the given pieces, mirroring the
/// production structural-string constant path.
fn structural_string_expression(
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    pieces: Vec<ConstStringPiece>,
    value_mode: ValueMode,
) -> ExprId {
    let value = const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Pieces(pieces)),
            None,
        )
        .expect("structural string constant should resolve");
    expressions
        .constant(value, builtin_type_ids::STRING, None, value_mode)
        .expect("structural string constant expression should construct")
        .id()
}

/// Reads a bool literal's value through the typed store; other shapes yield `None`.
fn bool_literal_value(
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    id: ExprId,
) -> Option<bool> {
    let ExpressionOperationView::Constant(value) = expressions.view(id).ok()?.operation() else {
        return None;
    };
    match const_values.payload(value)? {
        ConstValuePayload::Bool(value) => Some(*value),
        _ => None,
    }
}

/// Builds a view context that overrides the given expression sites.
fn expression_overlay_context(
    store: &mut TemplateIrStore,
    overrides: Vec<(ExpressionSiteId, ExprId)>,
) -> TemplateViewContext {
    let expression_overlay_id = store
        .allocate_expression_overlay(TirExpressionOverlay { overrides })
        .expect("test overlay allocation");
    TemplateViewContext {
        expression_overlay: Some(expression_overlay_id),
        slot_resolution: None,
    }
}

/// Builds a view context that resolves the given slot occurrences.
fn slot_resolution_context(
    store: &mut TemplateIrStore,
    resolutions: Vec<(SlotOccurrenceId, TirSlotResolution)>,
) -> TemplateViewContext {
    let slot_resolution_overlay_id = store
        .allocate_slot_resolution_overlay(TirSlotResolutionOverlay { resolutions })
        .expect("test overlay allocation");
    TemplateViewContext {
        expression_overlay: None,
        slot_resolution: Some(slot_resolution_overlay_id),
    }
}

/// Pushes a child-template reference node and returns its node ID.
fn child_template_node_id(
    store: &mut TemplateIrStore,
    reference: TemplateTirChildReference,
) -> TemplateIrNodeId {
    store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate { reference },
        None,
    ))
}

/// Builds a finalized module-local child reference for a template root.
fn child_reference(
    template_id: TemplateIrId,
    context: TemplateViewContext,
) -> TemplateTirChildReference {
    TemplateTirChildReference::new(template_id, TemplateTirPhase::Finalized, context)
}

fn view_for(
    store: &TemplateIrStore,
    root: TemplateIrId,
    context: TemplateViewContext,
) -> TirView<'_> {
    TirView::with_minimum_phase(
        store,
        root,
        TemplateTirPhase::Finalized,
        TemplateTirPhase::Finalized,
        context,
    )
    .expect("finalized test view should construct")
}

/// Materializes the parent template through the fold-context entry point,
/// returning the full `Result` so success tests can unwrap and error tests
/// can assert on the `InfrastructureFailure`.
fn materialize_parent_handoff_result(
    store: Rc<RefCell<TemplateIrStore>>,
    parent_template_id: TemplateIrId,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    string_table: &mut StringTable,
    view_context: TemplateViewContext,
) -> Result<OwnedRuntimeTemplateBody, InfrastructureFailure> {
    let store_ref = store.borrow();
    let view = view_for(&store_ref, parent_template_id, view_context);
    template_handoff_for_view(view, expressions, const_values, string_table)
        .map(|handoff| handoff.body)
}

/// Convenience wrapper for success-path tests that expect materialization to
/// succeed.
fn materialize_parent_handoff(
    store: Rc<RefCell<TemplateIrStore>>,
    parent_template_id: TemplateIrId,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    string_table: &mut StringTable,
    context: TemplateViewContext,
) -> OwnedRuntimeTemplateBody {
    materialize_parent_handoff_result(
        store,
        parent_template_id,
        expressions,
        const_values,
        string_table,
        context,
    )
    .expect("handoff materialization should succeed")
}

/// Asserts an owned handoff node carries exactly the expected plain text.
///
/// WHAT: reads the owned string payload directly rather than resolving a handle.
/// WHY: the handoff owns its text, so no string table is needed here; a piece list
///      containing a resource or site root returns `None` and fails this assertion.
fn assert_owned_text_node(node: &OwnedRuntimeTemplateNode, expected: &str) {
    match node {
        OwnedRuntimeTemplateNode::Text { text, .. } => {
            assert_eq!(text.clone().into_text().as_deref(), Some(expected));
        }
        OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => {
            let OwnedRuntimeTemplateBody::Render(child) = &template.body else {
                panic!("expected rendered child handoff, got {:?}", template.body);
            };
            assert_owned_text_node(child, expected);
        }
        _ => panic!("expected owned text or child node, got {:?}", node),
    }
}

// ---------------------------------------------------------------------------
//  Text and slot handoff
// ---------------------------------------------------------------------------

#[test]
fn owned_handoff_materializes_text_from_the_shared_store() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let mut strings = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let template_id = text_template(&mut store.borrow_mut(), &mut strings, "hello");
    let handoff = {
        let store_ref = store.borrow();
        let view = view_for(&store_ref, template_id, TemplateViewContext::default());
        template_handoff_for_view(view, &expressions, &const_values, &strings)
            .expect("text handoff should succeed")
    };

    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Text { text, .. }) =
        handoff.body
    else {
        panic!("text template should materialize as an owned text node");
    };
    assert_eq!(text.clone().into_text().as_deref(), Some("hello"));
}

#[test]
fn owned_handoff_text_uses_interned_text_without_a_narrowed_byte_len() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let mut strings = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let source = "hello owned handoff text";
    let template_id = {
        let mut store_ref = store.borrow_mut();
        text_template(&mut store_ref, &mut strings, source)
    };
    let handoff = {
        let store_ref = store.borrow();
        let view = view_for(&store_ref, template_id, TemplateViewContext::default());
        template_handoff_for_view(view, &expressions, &const_values, &strings)
            .expect("text handoff should succeed")
    };

    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Text { text, .. }) =
        handoff.body
    else {
        panic!("text template should materialize as an owned text node");
    };
    assert_eq!(text.clone().into_text().as_deref(), Some(source));
    assert_eq!(
        text.clone().into_text().map(|value| value.len()),
        Some(source.len())
    );
}

#[test]
fn owned_handoff_keeps_escaped_structural_string_pieces_deferred() {
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let mut strings = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("site"),
        String::new(),
        ModuleRootRole::Normal,
    );
    let resource_path =
        PortableResourcePath::from_relative_logical_path(Path::new("assets/logo.svg"))
            .expect("test resource path should be portable");
    let resource_origin = StableResourceOriginId::module_owned(module_origin, resource_path);
    let mut resources = ModuleResourceTable::new();
    let resource_id = resources.intern_origin(resource_origin.clone(), None);
    let before = strings.intern("<before>");
    let after = strings.intern("&after");
    let structural_expression = structural_string_expression(
        &mut expressions,
        &mut const_values,
        vec![
            ConstStringPiece::Text(before),
            ConstStringPiece::Resource(resource_id, 1),
            ConstStringPiece::SiteRoot(0),
            ConstStringPiece::Text(after),
        ],
        ValueMode::ImmutableOwned,
    );
    let site_id = store.borrow_mut().next_expression_site_id();
    let dynamic_node = store.borrow_mut().push_node(TemplateIrNode::new(
        TemplateIrNodeKind::DynamicExpression {
            expression: structural_expression,
            origin: TemplateSegmentOrigin::Body,
            site_id,
        },
        None,
    ));
    let mut body = TemplateIrNode::new(
        TemplateIrNodeKind::Sequence {
            children: vec![dynamic_node],
        },
        None,
    );
    body.escape_html = true;
    let body_id = store.borrow_mut().push_node(body);
    let template_id = finish_text_template(&mut store.borrow_mut(), body_id);

    let handoff = {
        let store_ref = store.borrow();
        let view = view_for(&store_ref, template_id, TemplateViewContext::default());
        let prepared = prepared_runtime(&view);
        match owned_runtime_handoff_for_prepared_view(
            &prepared,
            view,
            &expressions,
            &const_values,
            &strings,
            Some(&resources),
        )
        .expect("structural string should materialize through the owned handoff")
        {
            PreparedRuntimeHandoff::RuntimeTemplate(handoff) => handoff,
            PreparedRuntimeHandoff::RuntimeSlotApplication(_) => {
                panic!("structural string template must use the general runtime-template handoff")
            }
        }
    };
    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Sequence {
        children,
        escape_html: false,
        ..
    }) = handoff.body
    else {
        panic!("a completed body should need no runtime escape operation");
    };
    let [OwnedRuntimeTemplateNode::Text { text }] = children.as_slice() else {
        panic!("the escaped body must keep its structural string node");
    };
    assert_eq!(
        *text,
        OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Text("&lt;before&gt;".to_owned()),
            OwnedFoldedStringPiece::Resource(resource_origin, 2),
            OwnedFoldedStringPiece::SiteRoot(1),
            OwnedFoldedStringPiece::Text("&amp;after".to_owned()),
        ])
    );
}

#[test]
fn owned_handoff_resolves_slot_overlay_to_a_child_template() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let mut strings = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let (parent_id, view_context) = {
        let mut store_ref = store.borrow_mut();
        let source_id = text_template(&mut store_ref, &mut strings, "filled");
        let occurrence_id = store_ref.next_slot_occurrence_id();
        let slot = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Slot {
                placeholder: TirSlotPlaceholder::new(SlotKey::Default, occurrence_id, None),
            },
            None,
        ));
        let summary = summarize_existing_root(&store_ref, slot).expect("slot root is acyclic");
        let parent_id = store_ref.push_template(TemplateIr::new(
            slot,
            Style::default(),
            TemplateType::StringFunction,
            summary,
            None,
        ));
        let slot_overlay_id = store_ref
            .allocate_slot_resolution_overlay(TirSlotResolutionOverlay {
                resolutions: vec![(
                    occurrence_id,
                    TirSlotResolution::resolved(SlotKey::Default, vec![source_id]),
                )],
            })
            .expect("test overlay allocation");
        let context = TemplateViewContext {
            expression_overlay: None,
            slot_resolution: Some(slot_overlay_id),
        };
        (parent_id, context)
    };
    let handoff = {
        let store_ref = store.borrow();
        let view = view_for(&store_ref, parent_id, view_context);
        template_handoff_for_view(view, &expressions, &const_values, &strings)
            .expect("slot handoff should succeed")
    };

    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::ChildTemplate {
        template, ..
    }) = handoff.body
    else {
        panic!("resolved slot should materialize as a child-template handoff");
    };
    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Text { text, .. }) =
        template.body
    else {
        panic!("slot source should materialize as text");
    };
    assert_eq!(text.clone().into_text().as_deref(), Some("filled"));
}

#[test]
fn owned_handoff_missing_slot_resolution_renders_slot_placeholder() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let (parent_id, _occurrence_id, view_context) = {
        let mut store_ref = store.borrow_mut();
        let occurrence_id = store_ref.next_slot_occurrence_id();
        let slot = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Slot {
                placeholder: TirSlotPlaceholder::new(SlotKey::Default, occurrence_id, None),
            },
            None,
        ));
        let parent_id = finish_text_template(&mut store_ref, slot);
        let context = slot_resolution_context(
            &mut store_ref,
            vec![(occurrence_id, TirSlotResolution::missing(SlotKey::Default))],
        );
        (parent_id, occurrence_id, context)
    };
    let handoff = {
        let store_ref = store.borrow();
        let view = view_for(&store_ref, parent_id, view_context);
        template_handoff_for_view(view, &expressions, &const_values, &StringTable::new())
            .expect("handoff materialization should succeed")
    };

    assert!(
        matches!(
            &handoff.body,
            OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Slot { .. })
        ),
        "missing slot resolution should materialize as a structural no-output slot placeholder, got {:?}",
        handoff.body
    );
}

#[test]
fn owned_handoff_renders_unrouted_occurrence_default() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut strings = StringTable::new();
    let fallback = const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(strings.intern("fallback"))),
            None,
        )
        .expect("test default inserts");
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let parent_id = {
        let mut store_ref = store.borrow_mut();
        let occurrence_id = store_ref.next_slot_occurrence_id();
        let slot = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Slot {
                placeholder: TirSlotPlaceholder::new(
                    SlotKey::Default,
                    occurrence_id,
                    Some(fallback),
                ),
            },
            None,
        ));
        finish_text_template(&mut store_ref, slot)
    };
    let handoff = {
        let store_ref = store.borrow();
        let view = view_for(&store_ref, parent_id, TemplateViewContext::default());
        template_handoff_for_view(view, &expressions, &const_values, &strings)
            .expect("handoff materialization should succeed")
    };

    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Text { text }) = handoff.body
    else {
        panic!("an unrouted occurrence default should materialize as authored constant text");
    };
    assert_eq!(text.into_text().as_deref(), Some("fallback"));
}

#[test]
fn owned_handoff_missing_resolution_suppresses_occurrence_default() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut strings = StringTable::new();
    let fallback = const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(strings.intern("fallback"))),
            None,
        )
        .expect("test default inserts");
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let (parent_id, view_context) = {
        let mut store_ref = store.borrow_mut();
        let occurrence_id = store_ref.next_slot_occurrence_id();
        let slot = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Slot {
                placeholder: TirSlotPlaceholder::new(
                    SlotKey::Default,
                    occurrence_id,
                    Some(fallback),
                ),
            },
            None,
        ));
        let parent_id = finish_text_template(&mut store_ref, slot);
        let context = slot_resolution_context(
            &mut store_ref,
            vec![(occurrence_id, TirSlotResolution::missing(SlotKey::Default))],
        );
        (parent_id, context)
    };
    let handoff = {
        let store_ref = store.borrow();
        let view = view_for(&store_ref, parent_id, view_context);
        template_handoff_for_view(view, &expressions, &const_values, &strings)
            .expect("handoff materialization should succeed")
    };

    assert!(
        matches!(
            &handoff.body,
            OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Slot { .. })
        ),
        "routed presence with no content must suppress the fallback, got {:?}",
        handoff.body
    );
}

#[test]
fn owned_handoff_preserves_child_boundary() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let mut strings = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let parent_id = {
        let mut store_ref = store.borrow_mut();
        let child_id = text_template(&mut store_ref, &mut strings, "child");
        let child_node = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::ChildTemplate {
                reference: TemplateTirChildReference::new(
                    child_id,
                    TemplateTirPhase::Parsed,
                    TemplateViewContext::default(),
                ),
            },
            None,
        ));
        let summary =
            summarize_existing_root(&store_ref, child_node).expect("child root is acyclic");
        store_ref.push_template(TemplateIr::new(
            child_node,
            Style::default(),
            TemplateType::StringFunction,
            summary,
            None,
        ))
    };
    let handoff = {
        let store_ref = store.borrow();
        let view = view_for(&store_ref, parent_id, TemplateViewContext::default());
        template_handoff_for_view(view, &expressions, &const_values, &strings)
            .expect("child handoff should succeed")
    };

    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::ChildTemplate {
        template, ..
    }) = handoff.body
    else {
        panic!("child boundary should remain an owned child handoff");
    };
    let OwnedRuntimeTemplateBody::Render(child_node) = &template.body else {
        panic!(
            "child boundary should render an owned node, got {:?}",
            template.body
        );
    };
    assert_owned_text_node(child_node, "child");
}

// ---------------------------------------------------------------------------
//  Expression-overlay and child handoff
// ---------------------------------------------------------------------------

#[test]
fn parent_root_expression_overlay_applies_inside_child() {
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (parent_id, _child_site_id, context) = {
        let mut store_ref = store.borrow_mut();
        let child_context = TemplateViewContext::default();
        let child_site_id = store_ref.next_expression_site_id();
        let child_expression =
            bool_reference_expression(&mut expressions, &mut path_fork, &mut strings, "original");
        let child_root = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::DynamicExpression {
                expression: child_expression,
                origin: TemplateSegmentOrigin::Body,
                site_id: child_site_id,
            },
            None,
        ));
        let child_template_id = finish_text_template(&mut store_ref, child_root);
        let child_node = child_template_node_id(
            &mut store_ref,
            child_reference(child_template_id, child_context),
        );
        let parent_id = finish_text_template(&mut store_ref, child_node);
        let override_expression = expressions
            .bool(&mut const_values, true, None, ValueMode::ImmutableOwned)
            .expect("child overlay literal should construct")
            .id();
        let context =
            expression_overlay_context(&mut store_ref, vec![(child_site_id, override_expression)]);
        (parent_id, child_site_id, context)
    };

    let body = materialize_parent_handoff(
        store,
        parent_id,
        &expressions,
        &const_values,
        &mut strings,
        context,
    );
    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::ChildTemplate {
        template, ..
    }) = body
    else {
        panic!("expected child template");
    };
    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::DynamicExpression {
        expression,
        ..
    }) = &template.body
    else {
        panic!("expected child dynamic expression, got {:?}", template.body);
    };

    assert!(
        bool_literal_value(&expressions, &const_values, *expression) == Some(true),
        "parent root override should win over the child's empty overlay"
    );
}

#[test]
fn prepared_handoff_preserves_structural_and_nested_value_contexts_after_tir_release() {
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let weak_store = Rc::downgrade(&store);
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = path_fork
        .try_intern_portable_path("main.moth", &mut strings)
        .expect("fixture scope fits");

    let completed_expression = {
        let mut store_ref = store.borrow_mut();
        let [stale_text, parent_text, nested_text] =
            ["stale-structural", "effective-parent", "effective-nested"].map(|text| {
                let text = strings.intern(text);
                expressions
                    .string_slice(&mut const_values, text, None, ValueMode::ImmutableOwned)
                    .expect("fixture string fits")
                    .id()
            });
        let false_selector = expressions
            .bool(&mut const_values, false, None, ValueMode::ImmutableOwned)
            .expect("structural selector fits")
            .id();
        let true_selector = expressions
            .bool(&mut const_values, true, None, ValueMode::ImmutableOwned)
            .expect("nested selector fits")
            .id();
        let parent_selector = bool_reference_expression(
            &mut expressions,
            &mut path_fork,
            &mut strings,
            "parent_ready",
        );
        let text_site = store_ref.next_expression_site_id();
        let selector_site = store_ref.next_expression_site_id();
        let slot_occurrence = store_ref.next_slot_occurrence_id();
        let child_id = text_template(&mut store_ref, &mut strings, "child");
        let dynamic_text = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::DynamicExpression {
                expression: stale_text,
                origin: TemplateSegmentOrigin::Body,
                site_id: text_site,
            },
            None,
        ));
        let selected_body = text_node_id(&mut store_ref, &mut strings, "selected-body");
        let conditional = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Conditional {
                selector: Box::new(TemplateBranchSelector::Bool(false_selector)),
                selector_site_id: selector_site,
                body: selected_body,
            },
            None,
        ));
        let slot = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Slot {
                placeholder: TirSlotPlaceholder::new(SlotKey::Default, slot_occurrence, None),
            },
            None,
        ));
        let child = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::ChildTemplate {
                reference: child_reference(child_id, TemplateViewContext::default()),
            },
            None,
        ));
        // Both accepted contexts remain runtime values even though their visible constant
        // text and selector differ, so both use the real runtime handoff contract.
        let runtime_expression = bool_reference_expression(
            &mut expressions,
            &mut path_fork,
            &mut strings,
            "content_ready",
        );
        let runtime_site = store_ref.next_expression_site_id();
        let runtime = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::DynamicExpression {
                expression: runtime_expression,
                origin: TemplateSegmentOrigin::Body,
                site_id: runtime_site,
            },
            None,
        ));
        let shared_root = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: vec![dynamic_text, conditional, slot, child, runtime],
            },
            None,
        ));
        let shared_template = finish_text_template(&mut store_ref, shared_root);

        // The same structural root has two complete value contexts. Losing any nested
        // dimension changes text, the branch, the slot source or the structural child.
        let mut contexts = Vec::new();
        for (text, selector, slot_text) in [
            (parent_text, parent_selector, "parent-slot"),
            (nested_text, true_selector, "nested-slot"),
        ] {
            let mut context = expression_overlay_context(
                &mut store_ref,
                vec![(text_site, text), (selector_site, selector)],
            );
            let source = text_template(&mut store_ref, &mut strings, slot_text);
            context.slot_resolution = slot_resolution_context(
                &mut store_ref,
                vec![(
                    slot_occurrence,
                    TirSlotResolution::resolved(SlotKey::Default, vec![source]),
                )],
            )
            .slot_resolution;
            contexts.push(context);
        }
        let parent_context = contexts[0];
        let nested_context = contexts[1];
        let nested_template = Template {
            tir_reference: TemplateTirReference {
                root: shared_template,
                phase: TemplateTirPhase::Finalized,
                context: nested_context,
            },
            span: None,
            body_only_directive_span: None,
        };
        let nested_expression = expressions
            .template(nested_template, ValueMode::ImmutableOwned)
            .expect("nested template expression fits")
            .id();
        let structural_child = child_template_node_id(
            &mut store_ref,
            child_reference(
                shared_template,
                TemplateViewContext {
                    expression_overlay: nested_context.expression_overlay,
                    ..parent_context
                },
            ),
        );
        let nested_site = store_ref.next_expression_site_id();
        let nested_value = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::DynamicExpression {
                expression: nested_expression,
                origin: TemplateSegmentOrigin::Body,
                site_id: nested_site,
            },
            None,
        ));
        let root = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: vec![structural_child, nested_value],
            },
            None,
        ));
        let root_id = finish_text_template(&mut store_ref, root);
        let root_template = Template {
            tir_reference: TemplateTirReference {
                root: root_id,
                phase: TemplateTirPhase::Finalized,
                context: parent_context,
            },
            span: None,
            body_only_directive_span: None,
        };
        let root_expression = expressions
            .template(root_template, ValueMode::ImmutableOwned)
            .expect("root template expression fits")
            .id();
        let view = view_for(&store_ref, root_id, parent_context);
        let prepared = prepare_tir_view(
            &view,
            &expressions,
            &const_values,
            TemplatePreparationMode::Value,
            None,
        )
        .expect("both structural and nested contexts prepare");
        assert_eq!(prepared.identity, view.identity());
        assert!(matches!(
            prepared.outcome,
            TemplatePreparationOutcome::Runtime(_)
        ));

        let changed_view = view_for(&store_ref, root_id, nested_context);
        let error = owned_runtime_handoff_for_prepared_view(
            &prepared,
            changed_view,
            &expressions,
            &const_values,
            &strings,
            None,
        )
        .expect_err("accepted preparation cannot authorise a changed context");
        assert_eq!(error.kind, InfrastructureFailureKind::Internal);
        assert!(error.message.contains("identity does not match"));

        let handoff = match owned_runtime_handoff_for_prepared_view(
            &prepared,
            view,
            &expressions,
            &const_values,
            &strings,
            None,
        )
        .expect("handoff consumes the same accepted view without rebuilding its overlay")
        {
            PreparedRuntimeHandoff::RuntimeTemplate(handoff) => handoff,
            PreparedRuntimeHandoff::RuntimeSlotApplication(_) => {
                panic!("accepted structural view must use the general runtime-template handoff")
            }
        };
        let root_input = replacement_input(
            expressions
                .view(root_expression)
                .expect("root occurrence exists"),
            CompletedOperation::RuntimeTemplate(handoff),
        );
        promote_replacement(&mut expressions, root_input)
            .expect("root neutral payload commits")
            .id()
    };

    // End every TIR reader before freezing. A sole Rc release proves that no hidden
    // preparation or handoff owner retains the module's construction graph.
    let released_store = Rc::try_unwrap(store)
        .expect("last TIR reader has ended")
        .into_inner();
    assert!(weak_store.upgrade().is_none());
    drop(released_store);
    let mut roots = vec![AstNode {
        kind: NodeKind::ExpressionStatement(completed_expression),
        span: None,
        scope,
    }];
    let frozen = expressions
        .freeze(&mut roots)
        .expect("only neutral completed expressions survive");
    let NodeKind::ExpressionStatement(root) = roots[0].kind else {
        panic!("completed root remains an expression statement");
    };
    let ExpressionOperationView::RuntimeTemplate(handoff) = frozen
        .view(root)
        .expect("root is paired with frozen owner")
        .operation()
    else {
        panic!("completed root must contain a neutral runtime payload");
    };
    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Sequence { children, .. }) =
        &handoff.body
    else {
        panic!("root keeps its structural and nested value positions");
    };
    let OwnedRuntimeTemplateNode::ChildTemplate { template, .. } = &children[0] else {
        panic!("first position remains a structural child");
    };
    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Sequence {
        children: structural,
        ..
    }) = &template.body
    else {
        panic!("structural child keeps its accepted body");
    };
    let OwnedRuntimeTemplateNode::DynamicExpression { expression, .. } = &structural[0] else {
        panic!("parent text is an expression leaf");
    };
    let ExpressionOperationView::Constant(value) = frozen.view(*expression).unwrap().operation()
    else {
        panic!("parent text remains a constant expression");
    };
    assert_eq!(
        strings.resolve(const_values.string_value(value).unwrap()),
        "effective-parent"
    );
    let OwnedRuntimeTemplateNode::Conditional { selector, body, .. } = &structural[1] else {
        panic!("parent branch remains lazy");
    };
    let ExpressionOperationView::Reference(path) = frozen
        .view(selector.condition_expression())
        .unwrap()
        .operation()
    else {
        panic!("parent branch must use the overlaid runtime selector");
    };
    assert_eq!(
        path_fork.render_native(path, &strings, &mut Vec::new()),
        PathBuf::from("parent_ready"),
    );
    assert_owned_text_node(body, "selected-body");
    assert_owned_text_node(&structural[2], "parent-slot");
    assert_owned_text_node(&structural[3], "child");

    let OwnedRuntimeTemplateNode::ChildTemplate {
        template: nested, ..
    } = &children[1]
    else {
        panic!("a direct interpolation must own its independent render body after TIR release");
    };
    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Sequence {
        children: nested,
        ..
    }) = &nested.body
    else {
        panic!("nested value keeps its own accepted body");
    };
    let OwnedRuntimeTemplateNode::DynamicExpression { expression, .. } = &nested[0] else {
        panic!("nested text is an expression leaf");
    };
    let ExpressionOperationView::Constant(value) = frozen.view(*expression).unwrap().operation()
    else {
        panic!("nested text remains a constant expression");
    };
    assert_eq!(
        strings.resolve(const_values.string_value(value).unwrap()),
        "effective-nested"
    );
    let OwnedRuntimeTemplateNode::Conditional { selector, body, .. } = &nested[1] else {
        panic!("nested branch keeps its own selector");
    };
    let ExpressionOperationView::Constant(value) = frozen
        .view(selector.condition_expression())
        .unwrap()
        .operation()
    else {
        panic!("nested branch must not inherit the parent runtime selector");
    };
    assert!(matches!(
        const_values.payload(value),
        Some(ConstValuePayload::Bool(true))
    ));
    assert_owned_text_node(body, "selected-body");
    assert_owned_text_node(&nested[2], "nested-slot");
    assert_owned_text_node(&nested[3], "child");
    let OwnedRuntimeTemplateNode::DynamicExpression { expression, .. } = &nested[4] else {
        panic!("nested runtime leaf survives alongside its own constant facts");
    };
    let ExpressionOperationView::Reference(path) = frozen
        .view(*expression)
        .expect("nested runtime leaf belongs to frozen owner")
        .operation()
    else {
        panic!("nested runtime dependence remains a reference");
    };
    assert_eq!(
        path_fork.render_native(path, &strings, &mut Vec::new()),
        PathBuf::from("content_ready"),
    );
}

#[test]
fn runtime_child_reference_uses_structural_handoff() {
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (parent_id, context) = {
        let mut store_ref = store.borrow_mut();
        let empty_context = TemplateViewContext::default();
        let child_site_id = store_ref.next_expression_site_id();
        let child_expression =
            bool_reference_expression(&mut expressions, &mut path_fork, &mut strings, "runtime");
        let child_root = store_ref.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::DynamicExpression {
                expression: child_expression,
                origin: TemplateSegmentOrigin::Body,
                site_id: child_site_id,
            },
            None,
        ));
        let child_template_id = finish_text_template(&mut store_ref, child_root);
        let child_node = child_template_node_id(
            &mut store_ref,
            child_reference(child_template_id, empty_context),
        );
        let parent_id = finish_text_template(&mut store_ref, child_node);
        (parent_id, empty_context)
    };

    let body = materialize_parent_handoff_result(
        store,
        parent_id,
        &expressions,
        &const_values,
        &mut strings,
        context,
    )
    .expect("runtime reference should use structural handoff");

    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::ChildTemplate {
        template, ..
    }) = body
    else {
        panic!("expected child template handoff, got {body:?}");
    };
    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::DynamicExpression {
        expression,
        ..
    }) = &template.body
    else {
        panic!(
            "runtime-reference child should remain an owned dynamic expression, got {:?}",
            template.body
        );
    };
    let ExpressionOperationView::Reference(path) = expressions
        .view(*expression)
        .expect("runtime reference expression should exist")
        .operation()
    else {
        panic!("expected an owned reference expression, got {expression:?}");
    };
    let mut scratch = Vec::new();
    assert_eq!(
        path_fork.render_native(path, &strings, &mut scratch),
        PathBuf::from("runtime"),
        "runtime reference value should survive structural handoff"
    );
}

#[test]
fn missing_child_node_authority_propagates_as_infrastructure_failure_through_hir_handoff() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let mut strings = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let (parent_id, context) = {
        let mut store_ref = store.borrow_mut();
        let empty_context = TemplateViewContext::default();
        let missing_child_root = TemplateIrNodeId::new(999);
        let child_template_id = store_ref.push_template(TemplateIr::new(
            missing_child_root,
            Style::default(),
            TemplateType::StringFunction,
            TemplateIrSummary::empty(),
            None,
        ));
        let child_node = child_template_node_id(
            &mut store_ref,
            child_reference(child_template_id, empty_context),
        );
        let parent_id = store_ref.push_template(TemplateIr::new(
            child_node,
            Style::default(),
            TemplateType::StringFunction,
            TemplateIrSummary::empty(),
            None,
        ));
        (parent_id, empty_context)
    };

    let error = materialize_parent_handoff_result(
        store,
        parent_id,
        &expressions,
        &const_values,
        &mut strings,
        context,
    )
    .expect_err("malformed child authority must reach the HIR handoff caller");

    assert_eq!(error.kind, InfrastructureFailureKind::Internal);
    assert!(
        error.message.contains("TirView::effective_node")
            && error.message.contains("TemplateIrNodeId(999)"),
        "expected child node authority context, got: {}",
        error.message
    );
}

// ---------------------------------------------------------------------------
//  Conditional selector handoff
// ---------------------------------------------------------------------------

#[test]
fn conditional_handoff_materializes_the_effective_selector_overlay() {
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let mut strings = StringTable::new();
    let (template_id, selector_site_id) = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let body = builder.push_text_node(
            strings.intern("conditional body"),
            "conditional body".len(),
            TemplateSegmentOrigin::Body,
            None,
        );
        let conditional = builder.push_conditional_node(
            TemplateBranchSelector::Bool(
                expressions
                    .bool(&mut const_values, true, None, ValueMode::ImmutableOwned)
                    .expect("conditional selector literal should construct")
                    .id(),
            ),
            body,
            None,
        );
        let selector_site_id = match &builder
            .store
            .get_node(conditional)
            .expect("conditional node should exist")
            .kind
        {
            TemplateIrNodeKind::Conditional {
                selector_site_id, ..
            } => *selector_site_id,
            other => panic!("expected conditional TIR node, got {other:?}"),
        };
        let template_id = builder.finish_template(
            conditional,
            Style::default(),
            TemplateType::StringFunction,
            TemplateIrSummary::empty(),
            None,
        );
        (template_id, selector_site_id)
    };
    let active = template_handoff_for_view(
        view_for(&store, template_id, TemplateViewContext::default()),
        &expressions,
        &const_values,
        &strings,
    )
    .expect("the authored true selector keeps its body");
    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Conditional { body, .. }) =
        active.body
    else {
        panic!("expected the original conditional");
    };
    assert_owned_text_node(body.as_ref(), "conditional body");

    let override_expression = expressions
        .bool(&mut const_values, false, None, ValueMode::ImmutableOwned)
        .expect("selector overlay literal should construct")
        .id();
    let context =
        expression_overlay_context(&mut store, vec![(selector_site_id, override_expression)]);

    let body = materialize_parent_handoff_result(
        Rc::new(RefCell::new(store)),
        template_id,
        &expressions,
        &const_values,
        &mut strings,
        context,
    )
    .expect("conditional selector overlay should materialize");

    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Conditional {
        selector,
        body,
        ..
    }) = body
    else {
        panic!("expected one conditional runtime node, got {body:?}");
    };
    assert!(matches!(
        selector.as_ref(),
        TemplateBranchSelector::Bool(expression)
            if bool_literal_value(&expressions, &const_values, *expression) == Some(false)
    ));
    assert!(matches!(
        body.as_ref(),
        OwnedRuntimeTemplateNode::Sequence {
            children,
            escape_html: false,
            ..
        } if children.is_empty()
    ));
}

// ---------------------------------------------------------------------------
//  Malformed-authority handoff failures
// ---------------------------------------------------------------------------

#[test]
fn malformed_child_view_context_propagates_view_failure() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let mut strings = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let (parent_id, valid_context) = {
        let mut store_ref = store.borrow_mut();
        let valid_context = TemplateViewContext::default();
        let child_template_id = text_template(&mut store_ref, &mut strings, "child text");
        // Use an unallocated slot overlay so the Composed child transition fails.
        let invalid_context = TemplateViewContext {
            slot_resolution: Some(TirSlotResolutionOverlayId::new(99)),
            ..TemplateViewContext::default()
        };
        let child_node = child_template_node_id(
            &mut store_ref,
            child_reference(child_template_id, invalid_context),
        );
        let parent_id = finish_text_template(&mut store_ref, child_node);
        (parent_id, valid_context)
    };

    let error = materialize_parent_handoff_result(
        store,
        parent_id,
        &expressions,
        &const_values,
        &mut strings,
        valid_context,
    )
    .expect_err("malformed child overlay should produce an InfrastructureFailure");

    assert!(
        error.message.contains("slot resolution overlay"),
        "expected error about missing slot resolution overlay, got: {}",
        error.message
    );
}

fn runtime_site_template(
    store: &mut TemplateIrStore,
    plan: TemplateSlotPlanId,
    site: RuntimeSlotSiteId,
) -> TemplateIrId {
    let runtime_site = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::RuntimeSlotSite { plan, site },
        None,
    ));
    let template_id = store.push_template(TemplateIr::new(
        runtime_site,
        Style::default(),
        TemplateType::StringFunction,
        TemplateIrSummary::empty(),
        None,
    ));
    store
        .attach_runtime_slot_plan(template_id, plan)
        .expect("runtime slot plan should attach");
    template_id
}

#[test]
fn fixed_text_slot_application_retains_its_destination_and_capacity() {
    use super::super::construction_output::ConstructionOutput;
    use crate::compiler_frontend::datatypes::environment::TypeEnvironment;

    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let mut strings = StringTable::new();
    let destination = TypeEnvironment::new().intern_collection(builtin_type_ids::CHAR, Some(12));
    let render_root = text_node_id(&mut store, &mut strings, "fixed-root");
    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: vec![TemplateSlotSitePlan {
            output: ConstructionOutput::Text,
            site: RuntimeSlotSiteId(0),
            key: SlotKey::Default,
            render_root,
            span: None,
        }],
    });
    let id = runtime_site_template(&mut store, plan, RuntimeSlotSiteId(0));
    let template = store.template_mut(id).expect("runtime receiver exists");
    template.output = ConstructionOutput::FixedText(destination);
    template.capacity_bound = Some(10);
    let view = view_for(&store, id, TemplateViewContext::default());
    let handoff = template_handoff_for_view(view, &expressions, &const_values, &strings)
        .expect("fixed receiver should surround the slot application");
    let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::FixedText {
        collection_type,
        capacity_bound,
        body,
    }) = handoff.body
    else {
        panic!("fixed text root must retain its destination layout");
    };
    assert_eq!(collection_type, destination);
    assert_eq!(capacity_bound, Some(10));
    let OwnedRuntimeTemplateNode::ChildTemplate { template, .. } = body.as_ref() else {
        panic!("fixed text layout should wrap the root slot application as its child");
    };
    let OwnedRuntimeTemplateBody::RuntimeSlotApplication(application) = &template.body else {
        panic!("fixed text child should preserve the root runtime slot application");
    };
    assert_owned_text_node(&application.slot_sites[0].render_root, "fixed-root");
}

#[test]
fn handoff_rejects_runtime_slot_site_from_a_different_plan() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let mut strings = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let render_root = text_node_id(&mut store, &mut strings, "site");
    let owner_plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: vec![TemplateSlotSitePlan {
            output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
            site: RuntimeSlotSiteId(0),
            key: SlotKey::Default,
            render_root,
            span: None,
        }],
    });
    let other_plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: vec![TemplateSlotSitePlan {
            output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
            site: RuntimeSlotSiteId(0),
            key: SlotKey::Default,
            render_root,
            span: None,
        }],
    });
    let template_id = runtime_site_template(&mut store, other_plan, RuntimeSlotSiteId(0));
    store
        .attach_runtime_slot_plan(template_id, owner_plan)
        .expect("owner plan should replace the forged plan");

    let view = view_for(&store, template_id, TemplateViewContext::default());
    let error = runtime_handoff_for_view(view, &expressions, &const_values, &strings)
        .expect_err("wrong-plan site must fail at handoff");
    assert!(
        error
            .message
            .contains("outside its owning slot application")
    );
}

#[test]
fn handoff_rejects_out_of_range_runtime_slot_site() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: Vec::new(),
    });
    let template_id = runtime_site_template(&mut store, plan, RuntimeSlotSiteId(0));

    let view = view_for(&store, template_id, TemplateViewContext::default());
    let error = runtime_handoff_for_view(view, &expressions, &const_values, &StringTable::new())
        .expect_err("out-of-range site must fail at handoff");
    assert!(error.message.contains("out-of-range runtime slot site"));
}

#[test]
fn handoff_rejects_mismatched_runtime_slot_site_identity() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let mut strings = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let render_root = text_node_id(&mut store, &mut strings, "site");
    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: vec![TemplateSlotSitePlan {
            output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
            site: RuntimeSlotSiteId(0),
            key: SlotKey::Default,
            render_root,
            span: None,
        }],
    });
    MalformedTirStore::new(&mut store).replace_slot_sites(
        plan,
        vec![TemplateSlotSitePlan {
            output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
            site: RuntimeSlotSiteId(7),
            key: SlotKey::Default,
            render_root,
            span: None,
        }],
    );
    let template_id = runtime_site_template(&mut store, plan, RuntimeSlotSiteId(0));

    let view = view_for(&store, template_id, TemplateViewContext::default());
    let error = runtime_handoff_for_view(view, &expressions, &const_values, &strings)
        .expect_err("mismatched site identity must fail");
    assert!(
        error
            .message
            .contains("slot site whose stored identity does not match")
    );
}

#[test]
fn handoff_rejects_mismatched_loop_header_shape() {
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let mut strings = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let body = text_node_id(&mut store, &mut strings, "body");
    let loop_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Loop {
            header: TemplateLoopHeader::Conditional {
                condition: expressions
                    .bool(&mut const_values, false, None, ValueMode::ImmutableOwned)
                    .expect("loop header condition literal should construct")
                    .id(),
            },
            header_sites: TemplateLoopHeaderExpressionSites::Collection {
                iterable: ExpressionSiteId::new(0),
                step: None,
            },
            body,
            aggregate_wrapper: None,
            slot_source: None,
        },
        None,
    ));
    let template_id = finish_text_template(&mut store, loop_node);
    let view = view_for(&store, template_id, TemplateViewContext::default());

    let error = runtime_handoff_for_view(view, &expressions, &const_values, &strings)
        .expect_err("loop header shape mismatch must fail closed");
    assert!(
        error
            .message
            .contains("loop header shape does not match its expression sites")
    );
}

/// Exact-view child cycles must fail before owned-handoff recursion.
#[test]
fn handoff_rejects_exact_view_child_cycle() {
    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let template_id = TemplateIrId::new(store.template_count());
    let child = TemplateTirChildReference::new(
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    );
    let child_node = child_template_node_id(&mut store, child);
    let actual_id = store.push_template(TemplateIr::new(
        child_node,
        Style::default(),
        TemplateType::StringFunction,
        TemplateIrSummary::empty(),
        None,
    ));
    assert_eq!(actual_id, template_id);

    let view = TirView::new(
        &store,
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )
    .expect("cyclic view should construct");

    let error = runtime_handoff_for_view(view, &expressions, &const_values, &StringTable::new())
        .expect_err("exact-view child cycles must fail before handoff recursion");
    assert_eq!(error.kind, InfrastructureFailureKind::Internal);
}

#[test]
fn runtime_slot_application_isolates_nested_ordered_capture_frames() {
    use crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotContributionSourceId;
    use crate::compiler_frontend::ast::templates::tir::ConstructionOutput;
    use crate::compiler_frontend::ast::templates::tir::slot_plan::TemplateSlotContributionSourcePlan;

    let expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let mut store = TemplateIrStore::new();
    let mut strings = StringTable::new();
    let output = ConstructionOutput::Text;

    // Inner template with its own ordered slot capture (mirrors `[list:[in value:[4]]]`).
    let inner_captured_id = text_node_id(&mut store, &mut strings, "4");
    store
        .node_mut(inner_captured_id)
        .expect("inner capture node should exist")
        .ordered_slot_capture = Some((inner_captured_id, output));
    let inner_loop_template = finish_text_template(&mut store, inner_captured_id);
    store.record_ordered_slot_fold_sources(inner_loop_template, vec![inner_captured_id], true);

    // Middle wrapper with a runtime slot plan whose contribution source embeds `inner_loop_template`.
    let inner_loop_child = child_template_node_id(
        &mut store,
        TemplateTirChildReference::new(
            inner_loop_template,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        ),
    );
    let inner_site_placeholder = text_node_id(&mut store, &mut strings, "unused");
    let middle_plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![TemplateSlotContributionSourcePlan {
            source: RuntimeSlotContributionSourceId(0),
            target: SlotKey::Default,
            output,
            render_root: inner_loop_child,
            span: None,
        }],
        slot_sites: vec![TemplateSlotSitePlan {
            output,
            site: RuntimeSlotSiteId(0),
            key: SlotKey::Default,
            render_root: inner_site_placeholder,
            span: None,
        }],
    });
    let middle_template = runtime_site_template(&mut store, middle_plan, RuntimeSlotSiteId(0));

    // Outer open application captures `middle_template` via its own ordered slot capture.
    let outer_captured = TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference: TemplateTirChildReference::new(
                middle_template,
                TemplateTirPhase::Composed,
                TemplateViewContext::default(),
            ),
        },
        None,
    );
    let outer_captured_id = store.push_node(outer_captured);
    store
        .node_mut(outer_captured_id)
        .expect("outer capture node should exist")
        .ordered_slot_capture = Some((outer_captured_id, output));
    let outer_template = finish_text_template(&mut store, outer_captured_id);
    store.record_ordered_slot_fold_sources(outer_template, vec![outer_captured_id], true);

    let view = view_for(&store, outer_template, TemplateViewContext::default());
    let handoff = template_handoff_for_view(view, &expressions, &const_values, &strings)
        .expect("isolated nested runtime slot application should materialize cleanly");

    let OwnedRuntimeTemplateBody::RuntimeSlotApplication(outer_app) = handoff.body else {
        panic!("outer template should materialize as a RuntimeSlotApplication");
    };
    assert_eq!(
        outer_app.contribution_sources.len(),
        1,
        "inner template capture must not leak into the outer capture frame"
    );

    let OwnedRuntimeTemplateNode::ChildTemplate {
        template: middle, ..
    } = &outer_app.contribution_sources[0].render_root
    else {
        panic!("outer capture should hold the middle ChildTemplate");
    };
    let OwnedRuntimeTemplateBody::RuntimeSlotApplication(middle_app) = &middle.body else {
        panic!("middle template should materialize as a RuntimeSlotApplication");
    };
    assert!(!middle_app.inherits_slot_plan);

    let OwnedRuntimeTemplateNode::ChildTemplate {
        template: inner_loop,
        ..
    } = &middle_app.contribution_sources[0].render_root
    else {
        panic!("middle contribution source should hold the inner loop ChildTemplate");
    };
    let OwnedRuntimeTemplateBody::RuntimeSlotApplication(loop_app) = &inner_loop.body else {
        panic!("inner loop template must own its own RuntimeSlotApplication capture frame");
    };
    assert_eq!(loop_app.contribution_sources.len(), 1);
    let OwnedRuntimeTemplateNode::RuntimeSlotContributionSource { source, .. } = &loop_app.wrapper
    else {
        panic!("inner loop wrapper should reference its local captured source");
    };
    assert!(
        loop_app
            .contribution_sources
            .iter()
            .any(|candidate| candidate.source == *source),
        "inner loop capture source ID must exist inside its own contribution_sources"
    );
}
