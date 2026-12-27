//! Guaranteed-output classification tests for the runtime slot-application walker.
//!
//! WHAT: pins guaranteed output for structural text pieces, resolved slot
//!       sites and wrapper bodies under conditional control flow.
//! WHY: these classifications control slot-wrapper output tracking, so both
//!       fallback-bearing sites and lazy no-output paths need focused coverage.

use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::{AstExpressionBuilder, ExprId};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::template_slots::{
    RuntimeSlotContributionSourceId, RuntimeSlotSiteId,
};
use crate::compiler_frontend::ast::templates::{
    OwnedRuntimeSlotApplicationHandoff, OwnedRuntimeSlotContributionSource, OwnedRuntimeSlotSite,
    OwnedRuntimeTemplateBody, OwnedRuntimeTemplateHandoff, OwnedRuntimeTemplateNode,
};
use crate::compiler_frontend::folded_value::{OwnedFoldedString, OwnedFoldedStringPiece};
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId,
};
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::ast_fixture_support::runtime_slot_application_handoff_expr;
use crate::compiler_frontend::value_mode::ValueMode;
use std::path::Path;

fn fixture_resource_origin(relative_path: &str) -> StableResourceOriginId {
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("hir-slot-guarantee-tests"),
        String::new(),
        ModuleRootRole::Normal,
    );

    let resource_path = PortableResourcePath::from_relative_logical_path(Path::new(relative_path))
        .expect("fixture resource path should be portable");

    StableResourceOriginId::module_owned(module_origin, resource_path)
}

fn piece_bearing_text_node(pieces: Vec<OwnedFoldedStringPiece>) -> OwnedRuntimeTemplateNode {
    OwnedRuntimeTemplateNode::Text {
        text: OwnedFoldedString::Pieces(pieces),
    }
}

fn plain_text_node(text: &str) -> OwnedRuntimeTemplateNode {
    OwnedRuntimeTemplateNode::Text {
        text: OwnedFoldedString::Text(text.to_owned()),
    }
}

fn expression_fixture() -> (AstExpressionBuilder, ConstValueStore, ExprId) {
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let anchor = expressions
        .bool(&mut const_values, false, None, ValueMode::default())
        .unwrap()
        .id();
    (expressions, const_values, anchor)
}

fn slot_application_with_false_conditional_source(
    wrapper: OwnedRuntimeTemplateNode,
    anchor: ExprId,
) -> OwnedRuntimeSlotApplicationHandoff {
    OwnedRuntimeSlotApplicationHandoff {
        wrapper,
        contribution_sources: vec![OwnedRuntimeSlotContributionSource {
            source: RuntimeSlotContributionSourceId(0),
            render_root: OwnedRuntimeTemplateNode::Conditional {
                selector: Box::new(TemplateBranchSelector::Bool(anchor)),
                body: Box::new(plain_text_node("contribution")),
                span: None,
            },
        }],
        slot_sites: Vec::new(),
        inherits_slot_plan: false,
    }
}

#[test]
fn repeated_slot_sites_load_the_same_materialized_folded_row() {
    use crate::compiler_frontend::external_packages::{CallTarget, ExternalFunctionId};
    use crate::compiler_frontend::hir::expressions::HirExpressionKind;
    use crate::compiler_frontend::hir::statements::HirStatementKind;
    use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;

    let fixture = PreparedHirFixture::new(concat!(
        "row #[I32] = [1]\n",
        "wrap #[[I32]] = [:[from 1][from 1][from 2]]\n",
        "replay {n I32 -> [[I32]]: return [wrap, [row], [n]:]}\n",
    ));
    let hir = &fixture.hir;
    let mut appended = hir
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter_map(|statement| {
            let HirStatementKind::Call {
                target: CallTarget::External(ExternalFunctionId::CollectionPushGrowable),
                args,
                ..
            } = statement.kind
            else {
                return None;
            };
            Some(
                &hir.expressions
                    .expression(hir.expressions.values(args)[1])
                    .kind,
            )
        });

    let Some(HirExpressionKind::Load(first)) = appended.next() else {
        panic!("first replay must load a materialized row, not evaluate a row constructor");
    };
    let Some(HirExpressionKind::Load(second)) = appended.next() else {
        panic!("second replay must load the first replay's row");
    };
    assert_eq!(
        first, second,
        "replayed members must preserve reference identity"
    );
}

#[test]
fn retained_text_guarantees_output_regardless_of_characters_or_anchors() {
    let (expressions, _, anchor) = expression_fixture();
    for node in [
        plain_text_node("hello"),
        plain_text_node(""),
        plain_text_node(" \n\t"),
        piece_bearing_text_node(vec![
            OwnedFoldedStringPiece::Text(" ".to_owned()),
            OwnedFoldedStringPiece::Text(String::new()),
        ]),
        piece_bearing_text_node(vec![
            OwnedFoldedStringPiece::Text("a".to_owned()),
            OwnedFoldedStringPiece::Text(" ".to_owned()),
        ]),
        piece_bearing_text_node(vec![OwnedFoldedStringPiece::Resource(
            fixture_resource_origin("assets/logo.svg"),
            0,
        )]),
        piece_bearing_text_node(vec![
            OwnedFoldedStringPiece::SiteRoot(0),
            OwnedFoldedStringPiece::Text("   ".to_owned()),
        ]),
    ] {
        assert!(
            super::owned_runtime_template_node_guarantees_output(
                &node,
                expressions.view(anchor).unwrap(),
                None,
            ),
            "retained text should select its wrapper: {node:?}"
        );
    }
}

#[test]
fn false_conditional_body_does_not_guarantee_output() {
    let (expressions, _, anchor) = expression_fixture();
    let body = plain_text_node("visible");
    let node = OwnedRuntimeTemplateNode::Conditional {
        selector: Box::new(TemplateBranchSelector::Bool(anchor)),
        body: Box::new(body.clone()),
        span: None,
    };

    assert!(super::owned_runtime_template_node_guarantees_output(
        &body,
        expressions.view(anchor).unwrap(),
        None,
    ));
    assert!(!super::owned_runtime_template_node_guarantees_output(
        &node,
        expressions.view(anchor).unwrap(),
        None,
    ));
}

#[test]
fn false_conditional_loop_body_does_not_guarantee_output() {
    let (expressions, _, anchor) = expression_fixture();
    let body = plain_text_node("visible");
    let node = OwnedRuntimeTemplateNode::Loop {
        slot_source: None,
        header: TemplateLoopHeader::Conditional { condition: anchor },
        body: Box::new(body.clone()),
        aggregate_wrapper: None,
        span: None,
    };

    assert!(super::owned_runtime_template_node_guarantees_output(
        &body,
        expressions.view(anchor).unwrap(),
        None,
    ));
    assert!(!super::owned_runtime_template_node_guarantees_output(
        &node,
        expressions.view(anchor).unwrap(),
        None,
    ));
}

#[test]
fn unresolved_default_slot_site_guarantees_its_fallback_output() {
    let (expressions, _, anchor) = expression_fixture();
    let site = RuntimeSlotSiteId(0);
    let wrapper = OwnedRuntimeTemplateNode::Sequence {
        escape_html: false,
        children: vec![OwnedRuntimeTemplateNode::RuntimeSlotSite { site, span: None }],
        span: None,
    };
    let slot_sites = vec![OwnedRuntimeSlotSite {
        site,
        render_root: plain_text_node(""),
        span: None,
    }];

    assert!(
        super::owned_runtime_template_node_guarantees_output(
            &wrapper,
            expressions.view(anchor).unwrap(),
            Some(slot_sites.as_slice())
        ),
        "an unresolved slot occurrence that carries a constant fallback guarantees that output"
    );
}

#[test]
fn routed_contribution_slot_site_stays_unproven() {
    let (expressions, _, anchor) = expression_fixture();
    let site = RuntimeSlotSiteId(0);
    let wrapper = OwnedRuntimeTemplateNode::Sequence {
        escape_html: false,
        children: vec![OwnedRuntimeTemplateNode::RuntimeSlotSite { site, span: None }],
        span: None,
    };
    let slot_sites = vec![OwnedRuntimeSlotSite {
        site,
        render_root: OwnedRuntimeTemplateNode::RuntimeSlotContributionSource {
            source: RuntimeSlotContributionSourceId(0),
            span: None,
        },
        span: None,
    }];

    assert!(
        !super::owned_runtime_template_node_guarantees_output(
            &wrapper,
            expressions.view(anchor).unwrap(),
            Some(slot_sites.as_slice())
        ),
        "a routed contribution stays conditional even when its wrapper has a resolved site"
    );
}

#[test]
fn nested_slot_application_body_uses_wrapper_output_proof() {
    let (expressions, _, anchor) = expression_fixture();
    let handoff =
        slot_application_with_false_conditional_source(plain_text_node("<shell>"), anchor);
    let template = OwnedRuntimeTemplateHandoff {
        body: OwnedRuntimeTemplateBody::RuntimeSlotApplication(Box::new(handoff)),
    };
    let child = OwnedRuntimeTemplateNode::ChildTemplate {
        template: Box::new(template.clone()),
        span: None,
    };

    assert!(super::owned_runtime_template_node_guarantees_output(
        &child,
        expressions.view(anchor).unwrap(),
        None,
    ));
    assert!(super::runtime_template_handoff_guarantees_output(
        &template,
        expressions.view(anchor).unwrap(),
        None,
    ));
}

#[test]
fn nested_slot_application_expression_uses_wrapper_dynamic_output_proof() {
    let mut string_table = StringTable::new();
    let (mut expressions, mut const_values, anchor) = expression_fixture();
    let dynamic_text = expressions
        .string_slice(
            &mut const_values,
            string_table.intern("dynamic wrapper text"),
            None,
            ValueMode::default(),
        )
        .unwrap()
        .id();
    let wrapper = OwnedRuntimeTemplateNode::DynamicExpression {
        expression: dynamic_text,
        span: None,
    };
    let expression = runtime_slot_application_handoff_expr(
        &mut expressions,
        slot_application_with_false_conditional_source(wrapper, anchor),
        None,
        ValueMode::default(),
    );

    assert!(super::dynamic_expression_guarantees_output(
        expressions.view(expression).unwrap(),
        None,
    ));
}

#[test]
fn nested_slot_application_distinguishes_selected_text_from_absence() {
    let (mut expressions, _, anchor) = expression_fixture();

    for (wrapper, selected) in [
        (plain_text_node(""), true),
        (plain_text_node(" \n\t"), true),
        (OwnedRuntimeTemplateNode::Slot { span: None }, false),
        (
            OwnedRuntimeTemplateNode::Sequence {
                escape_html: false,
                children: Vec::new(),
                span: None,
            },
            false,
        ),
    ] {
        let handoff = slot_application_with_false_conditional_source(wrapper, anchor);
        let template = OwnedRuntimeTemplateHandoff {
            body: OwnedRuntimeTemplateBody::RuntimeSlotApplication(Box::new(handoff.clone())),
        };
        let child = OwnedRuntimeTemplateNode::ChildTemplate {
            template: Box::new(template.clone()),
            span: None,
        };
        let expression = runtime_slot_application_handoff_expr(
            &mut expressions,
            handoff,
            None,
            ValueMode::default(),
        );

        let view = expressions.view(anchor).unwrap();
        assert_eq!(
            super::owned_runtime_template_node_guarantees_output(&child, view, None),
            selected
        );
        assert_eq!(
            super::runtime_template_handoff_guarantees_output(&template, view, None),
            selected
        );
        assert_eq!(
            super::dynamic_expression_guarantees_output(
                expressions.view(expression).unwrap(),
                None
            ),
            selected
        );
    }
}
