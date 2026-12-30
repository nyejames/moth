//! HTML project backend components.
//!
//! WHAT: groups HTML document generation, routing/output planning, and backend-specific helpers.
//! WHY: HTML builds stitch together several focused subsystems around the shared frontend/HIR
//! pipeline.
//!
//! Output planning, resource placement and URL text are separate owners:
//! - `site_plan`               — every page, generated output and slot meaning of one site, shared by
//!   `check` and `build`
//! - `resource_output_plan`    — one producer per output path and byte-free placement of planned
//!   resource origins, before any provider or resource reader runs
//! - `structural_url_renderer` — final context-sensitive URL text, rendered per consuming
//!   artefact once output planning has assigned that artefact a URL context

pub(crate) mod annotation_signature;
pub(crate) mod binding_packages;
pub(crate) mod compile_input;
pub(crate) mod diagnostics;
pub(crate) mod document_base;
pub(crate) mod document_config;
pub(crate) mod document_shell;
pub(crate) mod external_js;
mod external_source;
pub(crate) mod external_wat;
pub mod html_project_builder;
pub(crate) mod html_slot_plan;
pub(crate) mod js_path;
// WHY: production `.mtf` compilation uses the integrated Stage 0
// `module_preparation`/`canonical` dependency path; this direct service is used only by its tests.
#[cfg(test)]
pub(crate) mod moth_template;
pub(crate) mod output_plan;
pub(crate) mod path_policy;
pub(crate) mod resource_output_plan;
mod site_links;
pub(crate) mod site_plan;
pub(crate) mod structural_url_renderer;
pub(crate) mod wasm;

#[cfg(test)]
pub(crate) mod tests;
