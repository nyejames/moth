//! Identity of a checked link to a generated output.
//!
//! WHAT: binds an authored family to the site root and joins it to one output key.
//! WHY: a link names an output which its own module can't see. The canonical target keeps that name
//!      stable through folding and module boundaries until the builder knows every output.

use crate::builder_surface::PackageOrigin;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::{DiagnosticDraft, GeneratedLinkReason};
use crate::compiler_frontend::paths::const_paths::is_reserved_windows_name;
use crate::compiler_frontend::semantic_identity::StableModuleOriginIdentity;
use crate::compiler_frontend::source::SourceSpan;

/// One authored site of a link, kept so that a missing output is reported where it was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GeneratedLinkSite {
    /// The canonical family, starting at the site root.
    pub(crate) family: String,
    /// `None` when the key is computed.
    pub(crate) key: Option<String>,
    pub(crate) span: Option<SourceSpan>,
}

/// The canonical spelling of one target, such as `/blog::hello` or `/::feed.xml`.
///
/// Neither side can contain a colon, so the separator is unambiguous.
pub(crate) fn generated_link_target(family: &str, key: &str) -> String {
    format!("{family}::{key}")
}

/// Split a canonical target into its family and its key.
pub(crate) fn split_generated_link_target(target: &str) -> (&str, &str) {
    target.split_once("::").unwrap_or((target, ""))
}

/// Resolve an authored family to its canonical spelling from the site root.
///
/// A relative family starts at the directory of the module which declares the link. A package has
/// no place in the site which uses it, so its links must start at the site root.
pub(crate) fn bind_generated_family(
    module_origin: Option<&StableModuleOriginIdentity>,
    from_site_root: bool,
    family: &str,
    span: Option<SourceSpan>,
) -> Result<String, DiagnosticDraft> {
    let module_path = if from_site_root {
        ""
    } else {
        module_origin
            .filter(|origin| origin.package().origin() == PackageOrigin::ProjectLocal)
            .ok_or_else(|| {
                project_config::invalid_generated_link(
                    GeneratedLinkReason::NeedsProjectModule,
                    None,
                    span,
                )
            })?
            .logical_module_path()
    };
    let separator = if module_path.is_empty() || family.is_empty() {
        ""
    } else {
        "/"
    };
    Ok(format!("/{module_path}{separator}{family}"))
}

/// Whether an authored family, without its leading slash, can name the directory of a page.
pub(crate) fn is_generated_family(family: &str) -> bool {
    family.is_empty()
        || !family
            .split('/')
            .any(|component| matches!(component, "" | "." | "..") || component.contains('*'))
}

/// Whether `key` can name one generated output below its page.
///
/// A key is both a portable file name and one URL segment. Nothing repairs a key, because two
/// authored keys could then meet.
pub(crate) fn is_generated_key(key: &str) -> bool {
    !key.is_empty()
        && !key.ends_with(['.', ' '])
        && !key.chars().any(|character| {
            character.is_control()
                || matches!(
                    character,
                    '/' | '\\' | ':' | '%' | '#' | '?' | '*' | '<' | '>' | '"' | '|'
                )
        })
        && !is_reserved_windows_name(key)
}
