//! HTML-builder-owned rendering of structural string pieces.
//!
//! WHAT: resolves resource and site-root pieces to text only after output planning has assigned an
//! artefact URL context, turning the configured project origin into the URL that the bare
//! site-root spelling `@/` renders.
//! WHY: resource identity and site-root policy belong to the builder, while HIR and owned folded
//! values must remain structural until this final output boundary. A site-root URL and a resource
//! URL answer different questions, and keeping them apart is what makes both correct: a site-root
//! URL addresses a route rather than a file the build emits, so it is absolute and always carries
//! the origin, while a resource URL starts at the base of the document that observes it. The site root names no file: it has no resource origin, owner, byte source
//! or watch interest, and is never checked, copied, hashed, rewritten or included in a resource
//! union.

use crate::backends::structural_string::StructuralStringUrlMap;
use crate::compiler_frontend::ast::templates::styles::escape_html::push_html_text_at_depth;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::folded_value::{OwnedFoldedString, OwnedFoldedStringPiece};
use crate::compiler_frontend::hir::reachability::HirReachability;
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::resource_identity::StableResourceOriginId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::html_project::document_base::DocumentBase;
use crate::projects::html_project::resource_output_plan::HtmlResourceOutputPlan;
use crate::projects::routing::{origin_root_url, prefix_origin};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

/// Renders structural strings for one consuming HTML artefact.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StructuralUrlRenderer<'a> {
    output_plan: &'a HtmlResourceOutputPlan,
    base: &'a DocumentBase,
    site_origin: &'a str,
}

impl<'a> StructuralUrlRenderer<'a> {
    /// Create a renderer for one planned artefact and the builder's configured site origin.
    pub(crate) fn new(
        output_plan: &'a HtmlResourceOutputPlan,
        base: &'a DocumentBase,
        site_origin: &'a str,
    ) -> Self {
        Self {
            output_plan,
            base,
            site_origin,
        }
    }

    /// Render an owned folded string at this artefact boundary.
    pub(crate) fn render_owned(
        &self,
        value: &OwnedFoldedString,
    ) -> Result<String, InfrastructureFailure> {
        match value {
            OwnedFoldedString::Text(text) => Ok(text.clone()),
            OwnedFoldedString::Pieces(pieces) => {
                let mut rendered = String::new();
                for piece in pieces {
                    match piece {
                        OwnedFoldedStringPiece::Text(text) => rendered.push_str(text),
                        OwnedFoldedStringPiece::Resource(origin, depth) => {
                            let url = self.render_resource_origin(origin)?;
                            push_html_text_at_depth(&mut rendered, &url, *depth);
                        }
                        OwnedFoldedStringPiece::SiteRoot(depth) => {
                            let url = origin_root_url(self.site_origin);
                            push_html_text_at_depth(&mut rendered, &url, *depth);
                        }
                        OwnedFoldedStringPiece::GeneratedLink(target, depth) => {
                            let url = self.render_generated_link(target)?;
                            push_html_text_at_depth(&mut rendered, &url, *depth);
                        }
                    }
                }
                Ok(rendered)
            }
        }
    }

    /// Where the relative URLs of this artefact start.
    pub(crate) fn base(&self) -> &'a DocumentBase {
        self.base
    }

    /// Build the concrete map consumed by a JS or Wasm lowerer for one selected module variant.
    pub(crate) fn lowering_map(
        &self,
        resources: &ModuleResourceTable,
        reachability: &HirReachability,
        string_table: &StringTable,
    ) -> Result<Arc<StructuralStringUrlMap>, InfrastructureFailure> {
        let mut resource_urls = HashMap::with_capacity(reachability.reachable_resource_uses.len());
        for resource_use in &reachability.reachable_resource_uses {
            if let Entry::Vacant(url) = resource_urls.entry(resource_use.resource_id) {
                let origin = &resources.try_origin(resource_use.resource_id)?.origin;
                url.insert(self.render_resource_origin(origin)?);
            }
        }

        let site_root_url = if reachability.reachable_site_root_uses.is_empty() {
            None
        } else {
            Some(origin_root_url(self.site_origin))
        };

        let mut generated_urls = HashMap::new();
        for link in &reachability.reachable_generated_links {
            if let Entry::Vacant(url) = generated_urls.entry(link.target) {
                url.insert(self.render_generated_link(string_table.resolve(link.target))?);
            }
        }

        Ok(Arc::new(StructuralStringUrlMap {
            resource_urls,
            site_root_url,
            generated_urls,
        }))
    }

    /// Render one tracked resource origin in this artefact's URL context.
    ///
    /// WHY: builder-specific structural slots, such as stylesheet links, need the same final URL
    ///      text as an ordinary structural string without constructing a temporary value.
    pub(crate) fn render_resource_origin(
        &self,
        origin: &StableResourceOriginId,
    ) -> Result<String, InfrastructureFailure> {
        let record = self
            .output_plan
            .record_for_origin(origin)
            .ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::ProjectBuildAssembly, format!(
                    "HTML structural URL renderer has no planned output path for resource origin {origin:?}"
                ))
            })?;

        self.base.url_to(&record.output_path)
    }

    /// Render the public URL of one planned output from its canonical target.
    fn render_generated_link(&self, target: &str) -> Result<String, InfrastructureFailure> {
        let route = self.output_plan.generated_route(target).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                format!("HTML structural URL renderer received the unchecked link '@{target}'"),
            )
        })?;
        Ok(prefix_origin(self.site_origin, route))
    }
}

#[cfg(test)]
#[path = "tests/structural_url_renderer_tests.rs"]
mod tests;
