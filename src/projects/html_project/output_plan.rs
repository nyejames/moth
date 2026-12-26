//! Canonical HTML route and artifact output planning for the HTML builder.
//!
//! WHAT: derives filesystem artifact locations from entry-file paths and route conventions.
//! WHY: both the JS-only and HTML+Wasm builder paths need to agree on where outputs land.
//!      Centralising this here means there is one place to change layout conventions later.
//!
//! This module owns path derivation only. Artifact emission (lowering JS, Wasm, generating HTML)
//! lives in the respective `js_path` and `wasm/artifacts` modules.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The canonical route projections shared by every HTML output consumer.
///
/// Route semantics are derived from the entry path exactly once. Consumers use the projection
/// they need: JS output uses `logical_html_path`, Wasm co-location uses `route_base`, and page
/// metadata uses `route_segment` for its display fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CanonicalPageRoute {
    /// Logical HTML path derived from the entry file.
    pub(crate) logical_html_path: PathBuf,
    /// Route folder used to colocate Wasm artifacts.
    pub(crate) route_base: PathBuf,
    /// Raw final route component used by page-title formatting. Keeping the OS string preserves
    /// the shell's existing non-UTF-8 infrastructure error boundary.
    pub(crate) route_segment: Option<OsString>,
}

impl CanonicalPageRoute {
    /// The route of a page named `key` directly below this one.
    ///
    /// A page is always folder-backed, so dots in the key never turn it into a file name.
    pub(crate) fn child(&self, key: &str) -> Self {
        let route_base = self.route_base.join(key);
        Self {
            logical_html_path: route_base.join("index.html"),
            route_base,
            route_segment: Some(OsString::from(key)),
        }
    }
}

/// A resolved output plan for one HTML route.
///
/// `html_path` is the physical HTML file location on disk. Directory builds keep it equal to
/// `logical_html_path`, while single-file builds place the page at `<route>/index.html` in Wasm
/// mode and use `<route>.html` for JS-only output.
///
/// `js_path` and `wasm_path` are `None` for JS-only builds and `Some` for Wasm builds.
#[allow(clippy::struct_field_names)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HtmlRouteOutputPlan {
    /// Physical HTML file destination (may differ from the route's logical path in Wasm mode).
    pub html_path: PathBuf,
    /// Bootstrap JS path colocated with the HTML file (Wasm mode only).
    pub js_path: Option<PathBuf>,
    /// Wasm binary path colocated with the HTML file (Wasm mode only).
    pub wasm_path: Option<PathBuf>,
}

/// Build an output plan for one route in HTML+Wasm mode.
///
/// WHAT: colocates JS bootstrap and Wasm binary alongside `index.html` under the route folder.
/// WHY: the HTML project builder derives the canonical page route once, then every downstream
///      output consumer uses this structured route without re-parsing a path string.
pub(crate) fn plan_wasm_output_from_route(route: &CanonicalPageRoute) -> HtmlRouteOutputPlan {
    let (html_path, js_path, wasm_path) = if route.route_base.as_os_str().is_empty() {
        (
            PathBuf::from("index.html"),
            PathBuf::from("page.js"),
            PathBuf::from("page.wasm"),
        )
    } else {
        (
            route.route_base.join("index.html"),
            route.route_base.join("page.js"),
            route.route_base.join("page.wasm"),
        )
    };

    HtmlRouteOutputPlan {
        html_path,
        js_path: Some(js_path),
        wasm_path: Some(wasm_path),
    }
}

/// Derive the canonical HTML page route from an entry file.
///
/// WHAT: maps Moth entry conventions to one route value:
///
/// - Directory builds use only the module root directory relative to the selected source root, so a root
///   module emits `index.html` and a nested module emits `<directory>/index.html`.
/// - A single-file build whose selected entry is `@entry.moth` maps to the homepage.
/// - Every other single-file build names the page `<stem>.html`. The stem never carries a root
///   marker: retired `@` spellings are rejected before output planning.
///
/// WHY: all HTML output consumers must use the same route projections rather than re-deriving
/// route semantics from the logical path.
pub(crate) fn derive_logical_html_path(
    entry_point: &Path,
    source_root: Option<&Path>,
) -> Result<CanonicalPageRoute, InfrastructureFailure> {
    if let Some(source_root) = source_root {
        return derive_logical_html_path_from_source_root(entry_point, source_root);
    }

    derive_single_file_logical_html_path(entry_point)
}

fn derive_logical_html_path_from_source_root(
    entry_point: &Path,
    source_root: &Path,
) -> Result<CanonicalPageRoute, InfrastructureFailure> {
    // Route derivation is deterministic: discovery order never affects output paths.
    let relative_entry = entry_point.strip_prefix(source_root).map_err(|_| {
        InfrastructureFailure::filesystem(
            CompilerStage::ProjectBuildAssembly,
            entry_point,
            format!(
                "HTML entry '{}' is not inside the selected source root '{}'.",
                portable_path_text(entry_point),
                portable_path_text(source_root),
            ),
        )
    })?;
    let parent = relative_entry.parent().unwrap_or_else(|| Path::new(""));

    // Directory routes describe module directories, not root filenames. The
    // active root module is the homepage and every nested module is folder-backed at its
    // source-root-relative directory.
    if parent.as_os_str().is_empty() {
        return Ok(CanonicalPageRoute {
            logical_html_path: PathBuf::from("index.html"),
            route_base: PathBuf::new(),
            route_segment: None,
        });
    }

    Ok(CanonicalPageRoute {
        logical_html_path: parent.join("index.html"),
        route_base: parent.to_path_buf(),
        route_segment: parent.file_name().map(OsString::from),
    })
}

/// Derive the logical HTML route for a single-file build.
///
/// WHAT: converts the entry stem to an exact UTF-8 route name and maps an explicitly selected
/// `@entry.moth` (and the conventional `index` stem) to the homepage.
/// WHY: the stem comes from the host or builder entry path, so an absent, empty or non-UTF-8
///      stem is a File infrastructure error. Every root-marker spelling other than the canonical
///      entry is rejected before output planning, so no cosmetic `@` stripping or empty-route
///      diagnostic is reachable here. It must never collapse to a generic `main` fallback,
///      which would alias distinct source identities to one route.
fn derive_single_file_logical_html_path(
    entry_point: &Path,
) -> Result<CanonicalPageRoute, InfrastructureFailure> {
    let raw_stem = entry_point.file_stem().ok_or_else(|| {
        InfrastructureFailure::filesystem(
            CompilerStage::ProjectBuildAssembly,
            entry_point,
            format!(
                "HTML single-file entry {entry_point:?} has no file stem; Moth routes need a non-empty UTF-8 stem."
            ),
        )
    })?;

    let file_stem = raw_stem.to_str().ok_or_else(|| {
        InfrastructureFailure::filesystem(
            CompilerStage::ProjectBuildAssembly,
            entry_point,
            "HTML single-file entry stem is not valid UTF-8; Moth routes require UTF-8 stems."
                .to_string(),
        )
    })?;

    if file_stem.is_empty() {
        return Err(InfrastructureFailure::filesystem(
            CompilerStage::ProjectBuildAssembly,
            entry_point,
            "HTML single-file entry has an empty stem; Moth routes require a non-empty UTF-8 stem."
                .to_string(),
        ));
    }

    if file_stem == "@entry" {
        return Ok(CanonicalPageRoute {
            logical_html_path: PathBuf::from("index.html"),
            route_base: PathBuf::new(),
            route_segment: None,
        });
    }

    let logical_html_path = PathBuf::from(format!("{file_stem}.html"));
    let is_homepage = file_stem == "index";

    Ok(CanonicalPageRoute {
        logical_html_path,
        route_base: if is_homepage {
            PathBuf::new()
        } else {
            PathBuf::from(file_stem)
        },
        route_segment: (!is_homepage).then(|| OsString::from(file_stem)),
    })
}

#[cfg(test)]
#[path = "tests/output_plan_tests.rs"]
mod tests;
