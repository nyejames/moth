use super::*;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::reachability::{
    ReachableGeneratedLink, ReachableResourceUse, ReachableSiteRootUse,
};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId,
};
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::html_project::resource_output_plan::{
    HtmlResourceOutputPlan, ResourceUseKind,
};
use std::path::Path;

fn origin(module_path: &str, resource_path: &str) -> StableResourceOriginId {
    StableResourceOriginId::module_owned(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("renderer-tests"),
            module_path.to_owned(),
            ModuleRootRole::Normal,
        ),
        PortableResourcePath::from_relative_logical_path(Path::new(resource_path))
            .expect("fixture resource path should be portable"),
    )
}

fn renderer<'a>(
    plan: &'a HtmlResourceOutputPlan,
    context: &'a DocumentBase,
    site_origin: &'a str,
) -> StructuralUrlRenderer<'a> {
    StructuralUrlRenderer::new(plan, context, site_origin)
}

fn plan_origin_for(
    plan: &mut HtmlResourceOutputPlan,
    resource_origin: StableResourceOriginId,
    string_table: &mut StringTable,
) {
    let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
    plan.plan_origin(
        resource_origin,
        None,
        &mut diagnostic_strings,
        ResourceUseKind::Executable,
    )
    .expect("resource should be planned");
}

#[test]
fn nested_route_resource_is_relative_to_context_parent() {
    let resource_origin = origin("docs/getting-started", "assets/logo.svg");
    let mut plan = HtmlResourceOutputPlan::new("renderer-tests");
    let context = DocumentBase::of_file(Path::new("docs/getting-started/index.html"));
    plan_origin_for(&mut plan, resource_origin.clone(), &mut StringTable::new());

    let rendered = renderer(&plan, &context, "/moth")
        .render_owned(&OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Resource(resource_origin, 0),
        ]))
        .expect("resource URL should render");

    assert_eq!(rendered, "./assets/logo.svg");
}

#[test]
fn mixed_case_prefixes_follow_output_identity_and_preserve_url_spelling() {
    let resource_origin = origin("Docs", "Assets/Logo.svg");
    let mut plan = HtmlResourceOutputPlan::new("renderer-tests");
    let context = DocumentBase::of_file(Path::new("docs/index.html"));
    plan_origin_for(&mut plan, resource_origin.clone(), &mut StringTable::new());

    let rendered = renderer(&plan, &context, "/")
        .render_owned(&OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Resource(resource_origin, 0),
        ]))
        .expect("resource URL should render");

    assert_eq!(rendered, "./Assets/Logo.svg");
}

#[test]
fn parent_relative_resource_retains_parent_segments() {
    let resource_origin = origin("docs", "assets/logo.svg");
    let mut plan = HtmlResourceOutputPlan::new("renderer-tests");
    let context = DocumentBase::of_file(Path::new("docs/getting-started/index.html"));
    plan_origin_for(&mut plan, resource_origin.clone(), &mut StringTable::new());

    let rendered = renderer(&plan, &context, "/")
        .render_owned(&OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Resource(resource_origin, 0),
        ]))
        .expect("resource URL should render");

    assert_eq!(rendered, "../assets/logo.svg");
}

#[test]
fn resource_segments_are_percent_encoded_as_utf8() {
    let resource_origin = origin("docs/getting-started", "assets/my logo-é.svg");
    let mut plan = HtmlResourceOutputPlan::new("renderer-tests");
    let context = DocumentBase::of_file(Path::new("docs/getting-started/index.html"));
    plan_origin_for(&mut plan, resource_origin.clone(), &mut StringTable::new());

    let rendered = renderer(&plan, &context, "/docs")
        .render_owned(&OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Resource(resource_origin, 0),
        ]))
        .expect("resource URL should render");

    assert_eq!(rendered, "./assets/my%20logo-%C3%A9.svg");
    assert!(!rendered.contains("/docs"));
}

#[test]
fn one_planned_origin_renders_relative_to_each_consuming_page() {
    let resource_origin = origin("assets", "logo.svg");
    let mut plan = HtmlResourceOutputPlan::new("renderer-tests");
    let first_context = DocumentBase::of_file(Path::new("index.html"));
    let second_context = DocumentBase::of_file(Path::new("docs/index.html"));
    let mut string_table = StringTable::new();
    plan_origin_for(&mut plan, resource_origin.clone(), &mut string_table);
    plan_origin_for(&mut plan, resource_origin.clone(), &mut string_table);
    let value =
        OwnedFoldedString::Pieces(vec![OwnedFoldedStringPiece::Resource(resource_origin, 0)]);

    assert_eq!(
        renderer(&plan, &first_context, "/docs")
            .render_owned(&value)
            .unwrap(),
        "./assets/logo.svg"
    );
    assert_eq!(
        renderer(&plan, &second_context, "/docs")
            .render_owned(&value)
            .unwrap(),
        "../assets/logo.svg"
    );
}

#[test]
fn site_root_uses_consuming_origin_policy() {
    let plan = HtmlResourceOutputPlan::new("renderer-tests");
    let context = DocumentBase::of_file(Path::new("docs/index.html"));
    let value = OwnedFoldedString::Pieces(vec![
        OwnedFoldedStringPiece::SiteRoot(0),
        OwnedFoldedStringPiece::Text(String::from("docs/")),
    ]);

    assert_eq!(
        renderer(&plan, &context, "/").render_owned(&value).unwrap(),
        "/docs/"
    );
    assert_eq!(
        renderer(&plan, &context, "/moth")
            .render_owned(&value)
            .unwrap(),
        "/moth/docs/"
    );
}

#[test]
fn final_url_escaping_applies_each_anchor_depth_after_placement() {
    let resource_origin = origin("docs", "assets/a&b.svg");
    let mut plan = HtmlResourceOutputPlan::new("renderer-tests");
    let target = "/posts::guide";
    plan.register_generated_route(target.to_owned(), "/posts/guide?q=1&v=2".to_owned());
    plan_origin_for(&mut plan, resource_origin.clone(), &mut StringTable::new());

    // Supply an already chosen public origin with a legal URL sub-delimiter. The asset segment
    // still comes through path percent encoding, independently of the HTML escape depth.
    let site_origin = "/web&docs";
    let context = DocumentBase::Origin(site_origin.to_owned());
    for (depth, ampersand) in [(0, "&"), (1, "&amp;"), (2, "&amp;amp;")] {
        let expected = format!(
            "/web{ampersand}docs/docs/assets/a%26b.svg|/web{ampersand}docs/|\
             /web{ampersand}docs/posts/guide?q=1{ampersand}v=2"
        );
        let value = OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Resource(resource_origin.clone(), depth),
            OwnedFoldedStringPiece::Text("|".to_owned()),
            OwnedFoldedStringPiece::SiteRoot(depth),
            OwnedFoldedStringPiece::Text("|".to_owned()),
            OwnedFoldedStringPiece::GeneratedLink(target.to_owned(), depth),
        ]);
        assert_eq!(
            renderer(&plan, &context, site_origin)
                .render_owned(&value)
                .unwrap(),
            expected,
            "escape depth {depth}"
        );
    }
}

#[test]
fn lowering_map_preserves_raw_urls_for_each_anchor_identity() {
    let resource_origin = origin("docs", "assets/logo.svg");
    let mut resources = ModuleResourceTable::new();
    let resource_id = resources.intern_origin(resource_origin.clone(), None);
    let mut plan = HtmlResourceOutputPlan::new("renderer-tests");
    let context = DocumentBase::Origin("/web&docs".to_owned());
    let mut string_table = StringTable::new();
    let target = string_table.intern("/posts::guide");
    plan.register_generated_route("/posts::guide".to_owned(), "/posts/guide/".to_owned());
    plan_origin_for(&mut plan, resource_origin, &mut string_table);

    let mut reachability = HirReachability::default();
    reachability
        .reachable_resource_uses
        .push(ReachableResourceUse {
            resource_id,
            owner: FunctionId(0),
            span: None,
        });
    reachability
        .reachable_site_root_uses
        .push(ReachableSiteRootUse {
            owner: FunctionId(0),
            span: None,
        });
    reachability
        .reachable_generated_links
        .push(ReachableGeneratedLink { target, span: None });

    let urls = renderer(&plan, &context, "/web&docs")
        .lowering_map(&resources, &reachability, &string_table)
        .expect("the reachable anchors resolve through the module and output plan");

    assert_eq!(
        urls.resource_urls[&resource_id],
        "/web&docs/docs/assets/logo.svg"
    );
    assert_eq!(urls.site_root_url.as_deref(), Some("/web&docs/"));
    assert_eq!(urls.generated_urls[&target], "/web&docs/posts/guide/");
}

#[cfg(unix)]
#[test]
fn literal_backslash_context_component_is_rejected_not_re_split() {
    // WHAT: a native document path with a literal `\` component cannot become a URL context.
    // WHY: the renderer walks native artefact components. Splitting the filename would compute
    //       URLs for a different page parent instead of the template's real directory.
    let resource_origin = origin("", "assets/logo.svg");
    let mut plan = HtmlResourceOutputPlan::new("renderer-tests");
    let context = DocumentBase::of_file(Path::new("a\\b/page.html"));
    plan_origin_for(&mut plan, resource_origin.clone(), &mut StringTable::new());

    let error = renderer(&plan, &context, "/")
        .render_owned(&OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Resource(resource_origin, 0),
        ]))
        .expect_err("a literal backslash context component must not be re-split");

    assert!(
        error.message.contains("InvalidPathComponent"),
        "{}",
        error.message
    );
}
