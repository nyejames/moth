//! Checks every live link to a generated output.
//!
//! WHAT: matches the canonical target of each link that some output uses against the site's
//!       generated outputs, and reports a link without a target where it was written.
//! WHY: a link folds before any route is known. Checking only live links leaves inactive code free
//!      to name outputs which this build does not have.

use crate::build_system::build::ProjectEntry;
use crate::build_system::output::parse_native_relative_path;
use crate::build_system::resource_unions::for_each_fragment_piece;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, DiagnosticBag, DiagnosticDraft, GeneratedLinkReason, PreparedFailure,
};
use crate::compiler_frontend::folded_value::OwnedFoldedStringPiece;
use crate::compiler_frontend::paths::generated_link::{
    GeneratedLinkSite, split_generated_link_target,
};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan, inline_span_within};
use crate::projects::html_project::diagnostics::capture_html_diagnostic;
use crate::projects::html_project::output_plan::CanonicalPageRoute;
use crate::projects::html_project::resource_output_plan::HtmlResourceOutputPlan;
use rustc_hash::FxHashSet;
use std::path::{Path, PathBuf};

/// Check the live links of every entry once all routes of the site are planned.
///
/// One renamed output can break links all over a site, so every broken site is reported at once.
pub(super) fn check_generated_links(
    entries: &[ProjectEntry<'_>],
    pages: &[(CanonicalPageRoute, PathBuf)],
    is_directory_build: bool,
    outputs: &HtmlResourceOutputPlan,
    strings: &mut DiagnosticStringBuilder,
) -> Result<(), PreparedFailure> {
    let mut reported = FxHashSet::default();
    let mut diagnostics = Vec::new();
    for entry in entries {
        for unresolved in unresolved_links(entry, outputs, strings)? {
            let target = &unresolved.target;
            let existing = outputs.generated_target_ignoring_case(target);
            let reason = if !is_directory_build {
                GeneratedLinkReason::NoSite
            } else if existing.is_some() {
                GeneratedLinkReason::CaseMismatch
            } else {
                missing_reason(target, pages)?
            };
            let (span, source_domain) = authored_site(entry, &unresolved);
            if reported.insert((unresolved.target.clone(), span, source_domain)) {
                diagnostics.push(unresolved_link_diagnostic(
                    reason,
                    target,
                    existing,
                    span,
                    source_domain,
                    strings,
                ));
            }
        }
    }
    if diagnostics.is_empty() {
        return Ok(());
    }
    Err(capture_html_diagnostic(
        DiagnosticBag::from_diagnostics(diagnostics),
        strings.strings(),
        None,
        || None,
    ))
}

/// One live link whose target no entry generates.
struct UnresolvedLink<'a> {
    target: String,
    span: Option<SourceSpan>,
    source_domain: Option<&'a StablePackageIdentity>,
}

fn unresolved_links<'a>(
    entry: &'a ProjectEntry<'_>,
    outputs: &HtmlResourceOutputPlan,
    strings: &DiagnosticStringBuilder,
) -> Result<Vec<UnresolvedLink<'a>>, InfrastructureFailure> {
    let mut unresolved = Vec::new();
    let fragments = &entry
        .module
        .metadata
        .require_entry("HTML link checks")?
        .const_top_level_fragments;
    for_each_fragment_piece(fragments, &mut |piece, span| {
        if let OwnedFoldedStringPiece::GeneratedLink(target, _) = piece
            && outputs.generated_route(target).is_none()
        {
            unresolved.push(UnresolvedLink {
                target: target.clone(),
                span,
                source_domain: entry.source_domain,
            });
        }
    });

    let executables = std::iter::once((entry.reachability, entry.source_domain)).chain(
        entry
            .linked_modules
            .iter()
            .map(|linked| (linked.reachability, linked.authored_source_domain())),
    );
    for (reachability, source_domain) in executables {
        for link in &reachability.reachable_generated_links {
            let target = strings.strings().resolve(link.target);
            if outputs.generated_route(target).is_none() {
                unresolved.push(UnresolvedLink {
                    target: target.to_owned(),
                    span: link.span,
                    source_domain,
                });
            }
        }
    }
    Ok(unresolved)
}

/// The authored place of an unresolved link, when only one can be meant.
///
/// A folded link has lost its own site, so only its target connects it to the code which wrote it.
/// A literal inside the live use is exact. An article or a constant holds its link elsewhere, so a
/// lone literal is taken wherever it stands. A computed key only shows its family, so a live use
/// which computes one is reported as a whole, as is anything else.
fn authored_site<'a>(
    entry: &'a ProjectEntry<'_>,
    unresolved: &UnresolvedLink<'a>,
) -> (Option<SourceSpan>, Option<&'a StablePackageIdentity>) {
    let live = (unresolved.span, unresolved.source_domain);
    let modules = std::iter::once((entry.module, entry.source_domain)).chain(
        entry
            .linked_modules
            .iter()
            .map(|linked| (linked.module, linked.authored_source_domain())),
    );
    let mut literals = Vec::new();
    let mut inside = Vec::new();
    for (module, domain) in modules {
        for site in sites_of_target(&module.executable.resource_table, &unresolved.target) {
            let Some(span) = site.span else { continue };
            let is_inside = domain == live.1
                && live.0.is_some_and(|live_span| {
                    inline_span_within(span, live_span, live_span) == Some(true)
                });
            if site.key.is_none() {
                if is_inside {
                    return live;
                }
                continue;
            }
            literals.push((Some(span), domain));
            if is_inside {
                inside.push((Some(span), domain));
            }
        }
    }
    match (inside.as_slice(), literals.as_slice()) {
        ([site], _) | (_, [site]) => *site,
        _ => live,
    }
}

/// The sites which name `target` or compute a key of its family.
pub(super) fn sites_of_target<'a>(
    table: &'a ModuleResourceTable,
    target: &'a str,
) -> impl Iterator<Item = &'a GeneratedLinkSite> {
    let (family, key) = split_generated_link_target(target);
    table.authored_links().iter().filter(move |site| {
        site.family == family && site.key.as_deref().is_none_or(|authored| authored == key)
    })
}

fn missing_reason(
    target: &str,
    pages: &[(CanonicalPageRoute, PathBuf)],
) -> Result<GeneratedLinkReason, InfrastructureFailure> {
    let families = pages
        .iter()
        .map(|(route, _)| portable_route(&route.route_base))
        .collect::<Result<FxHashSet<_>, _>>()?;
    let (family, key) = split_generated_link_target(target);
    let family = family.trim_start_matches('/');
    let page = if family.is_empty() {
        key.to_owned()
    } else {
        format!("{family}/{key}")
    };
    Ok(if families.contains(&page) {
        GeneratedLinkReason::AuthoredPage
    } else if families.contains(family) {
        GeneratedLinkReason::MissingKey
    } else {
        GeneratedLinkReason::MissingFamily
    })
}

/// The route of one page below the site origin, with `/` separators and no encoding.
pub(super) fn portable_route(route: &Path) -> Result<String, InfrastructureFailure> {
    if route.as_os_str().is_empty() {
        return Ok(String::new());
    }
    parse_native_relative_path(route)
        .map(|route| route.components().join("/"))
        .map_err(|reason| {
            InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                format!("page route {route:?} is not portable: {reason:?}"),
            )
        })
}

pub(super) fn unresolved_link_diagnostic(
    reason: GeneratedLinkReason,
    target: &str,
    existing: Option<&str>,
    span: Option<SourceSpan>,
    source_domain: Option<&StablePackageIdentity>,
    strings: &mut DiagnosticStringBuilder,
) -> DiagnosticDraft {
    let target = strings.intern(target);
    let existing = existing.map(|existing| strings.intern(existing));
    let mut diagnostic =
        project_config::unresolved_generated_link(reason, Some(target), existing, span);
    if let Some(domain) = source_domain {
        diagnostic = diagnostic
            .with_primary_frozen_identity_handle(FrozenIdentityHandle::for_domain(domain.clone()));
    }
    diagnostic
}
