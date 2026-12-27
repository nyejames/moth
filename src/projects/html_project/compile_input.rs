//! Shared compile-time inputs for HTML module builder paths.
//!
//! WHAT: groups module data shared by the JS-only and HTML+Wasm builder paths.
//! WHY: common facts stay aligned while backend-specific facts are carried only to their consumer.

use crate::build_system::BuildProfile;
use crate::build_system::build::ProjectEntry;
use crate::compiler_frontend::hir::reachability::HirReachability;
use crate::compiler_frontend::module_compilation::{
    Module, ModuleRootActivity, ResolvedConstFragment,
};
use crate::projects::html_project::document_config::HtmlDocumentConfig;
use crate::projects::html_project::html_slot_plan::HtmlSlotPlan;
use crate::projects::html_project::output_plan::CanonicalPageRoute;
use crate::projects::html_project::structural_url_renderer::StructuralUrlRenderer;

/// Module-level inputs shared by all HTML builder compilation paths.
pub(crate) struct HtmlModuleCompileInput<'a> {
    /// External IDs must be lowered with the exact registry that supplied the HIR's evidence.
    /// Keep both backends and the JS companion on that module's immutable link facts.
    pub module: &'a Module,
    pub reachability: &'a HirReachability,
    pub const_fragments: &'a [ResolvedConstFragment],
    pub slot_plan: &'a HtmlSlotPlan,
    pub project_name: &'a str,
    pub document_config: &'a HtmlDocumentConfig,
    pub build_profile: BuildProfile,
    pub root_activity: &'a ModuleRootActivity,
}

/// Builder-owned context for compiling one selected HTML module entry.
///
/// The entry owns the module, reachability, linked modules, and generated-name maps as one
/// owner-bound unit. Keeping those values together prevents a route from combining facts from
/// different module assemblies.
pub(crate) struct HtmlModuleCompileContext<'a> {
    pub(crate) entry: ProjectEntry<'a>,
    pub(crate) slot_plan: &'a HtmlSlotPlan,
    /// Canonical route projections shared by JS output, Wasm placement and the HTML shell.
    pub(crate) route: &'a CanonicalPageRoute,
    pub(crate) structural_url_renderer: &'a StructuralUrlRenderer<'a>,
    pub(crate) project_name: &'a str,
    pub(crate) document_config: &'a HtmlDocumentConfig,
    pub(crate) build_profile: BuildProfile,
    pub(crate) wasm_enabled: bool,
}
