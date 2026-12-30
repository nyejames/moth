//! The first-party package dependency audit.
//!
//! WHAT: audits extracted Rust library dependency direction through Cargo metadata, walks the
//!       first-party package roots for package-manager metadata and vendored dependencies, and
//!       applies the JavaScript import policy to assets and compiler-owned JavaScript inventory.
//! WHY: independent libraries must not depend back on the compiler, while first-party packages
//!      promise zero third-party runtime dependencies. Both need explicit owned inventories.
//!
//! # What this module owns
//! - The scoped walk of first-party package implementation roots.
//! - Findings, the atomic JSON report and the `first-party-deps` command result.
//!
//! # What this module does NOT own
//! - JavaScript lexical scanning or the runtime-module allowlist; those live in the HTML JS parser
//!   and `RuntimeModuleRegistry`. `moth::first_party_js` maps scanner diagnostics onto this audit's
//!   two rules.
//! - User-owned or future dependency packages and their manifests.
//! - Moth package declarations, aliases, resolution or package-graph design.
//! - Generated HTML runtime glue, documentation, tests and benchmarks.
//! - Host-driven script loading: `importScripts`, `new Worker(url)`, injected `script` elements and
//!   specifiers reaching `eval`, `new Function` or a `fetch` response. Those are runtime behaviour
//!   rather than a declared dependency, so the scoped roots and review defend them, not this scan.

mod rust_dependencies;

use self::rust_dependencies::RustDependencyEdge;

use crate::report_file::{ReportRunIdentity, write_report_atomically};
use crate::source_tree::{WalkDecision, relative_display_path, walk_source_tree, workspace_root};
use moth::first_party_js::{
    FirstPartyJavascriptImportFindingKind, InventoriedJsSource, inventoried_javascript_sources,
    javascript_import_findings,
};
use serde::Serialize;
use std::fmt;
use std::fs;
use std::path::Path;

/// Where the first-party dependency report is written, relative to the workspace root.
pub const FIRST_PARTY_DEPS_REPORT_PATH: &str = "target/test-reports/first_party_deps.json";

/// Schema version of the first-party dependency report.
pub const FIRST_PARTY_DEPS_SCHEMA_VERSION: u32 = 4;

/// First-party implementation roots, in deterministic scan order.
///
/// These are deliberately package-owned roots rather than all source, documentation or fixture
/// trees. Keep this list synchronized with the ownership statement in `validation.mtf`.
pub const FIRST_PARTY_SOURCE_ROOTS: &[&str] = &[
    "packages",
    "src/builder_surface/core_packages",
    "src/backends/js/package_bindings",
    "src/projects/html_project/binding_packages",
];

const INVENTORIED_JS_ROOT_LABEL: &str = "moth::first_party_js::inventoried_javascript_sources";

/// Exact package-manager files forbidden inside a first-party implementation root.
const FORBIDDEN_MANIFEST_BASENAMES: &[&str] = &[
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lock",
    "bun.lockb",
    "deno.json",
    "deno.jsonc",
    "deno.lock",
];

/// Directory names that identify copied or vendored third-party code.
const FORBIDDEN_VENDOR_DIRECTORY_NAMES: &[&str] = &["node_modules", "vendor", "third_party"];

/// Which first-party dependency rule produced a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FirstPartyDepsRule {
    /// A package-manager manifest or lockfile was found by exact basename.
    PackageManagerManifest,
    /// A known vendored dependency directory was found by exact directory name.
    VendoredDependencyRoot,
    /// A JavaScript module-loading form is not an exact registered runtime module.
    UnapprovedModuleImport,
    /// A registered runtime module was imported with an unknown name or unsupported form.
    InvalidRuntimeImport,
    /// An extracted Rust library depends on a forbidden first-party workspace package.
    RustDependencyDirection,
    /// A path could not be read, decoded, or inspected as a regular file or directory.
    UnreadablePath,
}

impl FirstPartyDepsRule {
    const fn label(self) -> &'static str {
        match self {
            Self::PackageManagerManifest => "package-manager-manifest",
            Self::VendoredDependencyRoot => "vendored-dependency-root",
            Self::UnapprovedModuleImport => "unapproved-module-import",
            Self::InvalidRuntimeImport => "invalid-runtime-import",
            Self::RustDependencyDirection => "rust-dependency-direction",
            Self::UnreadablePath => "unreadable-path",
        }
    }
}

/// One first-party dependency finding, named by the implementation file or directory involved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FirstPartyDepsFinding {
    /// Workspace-relative path with `/` separators, or an inventoried JavaScript label.
    pub file: String,
    pub rule: FirstPartyDepsRule,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rust_dependency: Option<RustDependencyEdge>,
}

impl fmt::Display for FirstPartyDepsFinding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "[{}] {}: {}",
            self.rule.label(),
            self.file,
            self.message
        )
    }
}

/// Complete machine-readable first-party dependency audit report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FirstPartyDepsReport {
    pub schema_version: u32,
    pub run: ReportRunIdentity,
    pub audited_roots: Vec<String>,
    pub visited_file_count: usize,
    pub javascript_source_count: usize,
    pub findings: Vec<FirstPartyDepsFinding>,
}

/// Run the scoped first-party dependency audit and write its report.
pub fn run_first_party_deps() -> Result<(), String> {
    let workspace_root = workspace_root()?;
    let report_path = workspace_root.join(FIRST_PARTY_DEPS_REPORT_PATH);
    let run = ReportRunIdentity::started("first-party-deps", None);

    write_first_party_deps_report(&report_path, &started_report(run.clone()))?;

    let state = audit_first_party_deps(&workspace_root)?;
    let report = FirstPartyDepsReport {
        schema_version: FIRST_PARTY_DEPS_SCHEMA_VERSION,
        run: run.completed(),
        audited_roots: state.audited_roots,
        visited_file_count: state.visited_file_count,
        javascript_source_count: state.javascript_source_count,
        findings: state.findings,
    };

    write_first_party_deps_report(&report_path, &report)?;

    println!(
        "first-party-deps: {} files visited, {} JavaScript sources, {} finding(s)",
        report.visited_file_count,
        report.javascript_source_count,
        report.findings.len()
    );
    for root in &report.audited_roots {
        println!("  inspected root: {root}");
    }

    if report.findings.is_empty() {
        return Ok(());
    }

    for finding in &report.findings {
        println!("  {finding}");
    }
    Err(format!(
        "first-party dependency audit failed with {} finding(s)",
        report.findings.len()
    ))
}

/// Audit Rust workspace dependency direction, first-party roots and the JavaScript inventory.
///
/// Metadata and root traversal errors return `Err`; unreadable files become typed findings so a
/// completed report still records exactly which paths prevented inspection.
pub(crate) fn audit_first_party_deps(workspace_root: &Path) -> Result<ScanState, String> {
    let mut state = ScanState::default();
    rust_dependencies::audit_rust_dependencies(workspace_root, &mut state)?;

    for root in FIRST_PARTY_SOURCE_ROOTS {
        scan_first_party_root(workspace_root, root, &mut state)?;
        state.audited_roots.push((*root).to_owned());
    }

    scan_inventoried_javascript(&inventoried_javascript_sources(), &mut state);
    state
        .audited_roots
        .push(INVENTORIED_JS_ROOT_LABEL.to_owned());
    Ok(state)
}

fn started_report(run: ReportRunIdentity) -> FirstPartyDepsReport {
    FirstPartyDepsReport {
        schema_version: FIRST_PARTY_DEPS_SCHEMA_VERSION,
        run,
        audited_roots: Vec::new(),
        visited_file_count: 0,
        javascript_source_count: 0,
        findings: Vec::new(),
    }
}

fn write_first_party_deps_report(path: &Path, report: &FirstPartyDepsReport) -> Result<(), String> {
    let json = serde_json::to_string_pretty(report).map_err(|error| {
        format!("failed to serialise the first-party dependency report: {error}")
    })?;
    write_report_atomically(path, json.as_bytes())
}

#[derive(Debug, Default)]
pub(crate) struct ScanState {
    audited_roots: Vec<String>,
    visited_file_count: usize,
    javascript_source_count: usize,
    findings: Vec<FirstPartyDepsFinding>,
}

fn scan_first_party_root(
    workspace_root: &Path,
    relative_root: &str,
    state: &mut ScanState,
) -> Result<(), String> {
    let root = workspace_root.join(relative_root);
    let metadata = fs::symlink_metadata(&root).map_err(|error| {
        format!(
            "failed to read first-party root '{}': {error}",
            root.display()
        )
    })?;
    if !metadata.is_dir() {
        return Err(format!(
            "first-party root '{}' is not a directory",
            root.display()
        ));
    }

    walk_source_tree(&root, |path, metadata| {
        let relative = relative_display_path(workspace_root, path)?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                format!(
                    "path '{}' has a file name that is not valid UTF-8",
                    path.display()
                )
            })?;

        if FORBIDDEN_MANIFEST_BASENAMES.contains(&name) {
            state.findings.push(FirstPartyDepsFinding {
                file: relative.clone(),
                rule: FirstPartyDepsRule::PackageManagerManifest,
                message: format!("forbidden package-manager file '{name}'"),
                rust_dependency: None,
            });
        }

        if metadata.is_dir() {
            if FORBIDDEN_VENDOR_DIRECTORY_NAMES.contains(&name) {
                state.findings.push(FirstPartyDepsFinding {
                    file: relative,
                    rule: FirstPartyDepsRule::VendoredDependencyRoot,
                    message: format!("forbidden vendored dependency directory '{name}'"),
                    rust_dependency: None,
                });
                return Ok(WalkDecision::SkipDescendants);
            }

            return Ok(WalkDecision::Continue);
        }

        if metadata.is_file() {
            state.visited_file_count += 1;

            if is_javascript_file(path) {
                let bytes = match fs::read(path) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        state.findings.push(FirstPartyDepsFinding {
                            file: relative,
                            rule: FirstPartyDepsRule::UnreadablePath,
                            message: format!("unreadable file ({error})"),
                            rust_dependency: None,
                        });
                        return Ok(WalkDecision::Continue);
                    }
                };

                match String::from_utf8(bytes) {
                    Ok(source) => {
                        state.javascript_source_count += 1;
                        state
                            .findings
                            .extend(audit_javascript_source(&relative, &source));
                    }
                    Err(error) => state.findings.push(FirstPartyDepsFinding {
                        file: relative,
                        rule: FirstPartyDepsRule::UnreadablePath,
                        message: format!("JavaScript source is not valid UTF-8 ({error})"),
                        rust_dependency: None,
                    }),
                }
            }

            return Ok(WalkDecision::Continue);
        }

        state.visited_file_count += 1;
        state.findings.push(FirstPartyDepsFinding {
            file: relative,
            rule: FirstPartyDepsRule::UnreadablePath,
            message: "path is neither a regular file nor a directory".to_owned(),
            rust_dependency: None,
        });
        Ok(WalkDecision::Continue)
    })
}

fn scan_inventoried_javascript(sources: &[InventoriedJsSource], state: &mut ScanState) {
    for source in sources {
        state.javascript_source_count += 1;
        state
            .findings
            .extend(audit_javascript_source(&source.label, &source.source));
    }
}

fn is_javascript_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("js" | "mjs" | "cjs")
    )
}

fn audit_javascript_source(file: &str, source: &str) -> Vec<FirstPartyDepsFinding> {
    javascript_import_findings(file, source)
        .into_iter()
        .map(|finding| FirstPartyDepsFinding {
            file: file.to_owned(),
            rule: match finding.kind {
                FirstPartyJavascriptImportFindingKind::UnapprovedModuleImport => {
                    FirstPartyDepsRule::UnapprovedModuleImport
                }
                FirstPartyJavascriptImportFindingKind::InvalidRuntimeImport => {
                    FirstPartyDepsRule::InvalidRuntimeImport
                }
            },
            message: finding.message,
            rust_dependency: None,
        })
        .collect()
}

#[cfg(test)]
mod tests;
