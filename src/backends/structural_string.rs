//! Concrete structural-string URLs supplied by a builder for one physical variant.
//!
//! WHAT: carries the builder-rendered text for module-local resource handles, site-root
//! pieces and generated links into backend lowerers.
//! WHY: backends must lower structural strings without depending on HTML output planning or
//! cloning canonical HIR. The HTML builder owns URL rendering and supplies this small map at the
//! lowering boundary.

use crate::compiler_frontend::paths::module_resources::ResourceId;
use crate::compiler_frontend::symbols::string_interning::StringId;
use std::collections::HashMap;

/// Raw URLs for structural strings in one selected output variant. Each HIR occurrence
/// supplies its own escape depth when the lowerer materialises the string.
#[derive(Debug, Clone, Default)]
pub(crate) struct StructuralStringUrlMap {
    /// URL text keyed by the module-local resource handle carried in HIR.
    pub(crate) resource_urls: HashMap<ResourceId, String>,
    /// URL text for `SiteRoot` pieces, `None` when no reachable use rendered one.
    pub(crate) site_root_url: Option<String>,
    /// URL text keyed by the canonical target of each reachable generated link.
    pub(crate) generated_urls: HashMap<StringId, String>,
}
