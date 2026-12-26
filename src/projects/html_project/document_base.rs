//! How a browser reaches one output of a site from another.
//!
//! WHAT: derives where the relative URLs of a document start and renders the URL of any emitted
//!       file from there.
//! WHY: the configured page address decides the base, not the place of the HTML file. Markup,
//!      metadata, runtime strings and script loading must all agree on it.

use crate::build_system::output::{
    PortableRelativePath, parse_native_relative_path, percent_encode_url_segment,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::projects::routing::{HtmlSiteConfig, PageUrlStyle, prefix_origin};
use std::path::{Path, PathBuf};

/// Where the relative URLs of one output start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DocumentBase {
    /// Every address of the output resolves relative URLs from this directory of the site.
    Directory(PathBuf),
    /// The page answers at two depths, so only a path from this site origin works at both.
    Origin(String),
}

impl DocumentBase {
    /// The base of an output which is served under its own file name.
    pub(crate) fn of_file(output_path: &Path) -> Self {
        Self::Directory(parent_directory(output_path))
    }

    /// The base of a page at its public addresses.
    pub(crate) fn of_page(html_path: &Path, site: &HtmlSiteConfig) -> Self {
        let directory = parent_directory(html_path);
        let is_site_root = directory.as_os_str().is_empty();
        if is_site_root
            || html_path
                .file_name()
                .is_none_or(|name| name != "index.html")
        {
            return Self::Directory(directory);
        }
        match site.page_url_style {
            PageUrlStyle::TrailingSlash => Self::Directory(directory),
            PageUrlStyle::NoTrailingSlash if site.redirect_index_html => {
                Self::Directory(parent_directory(&directory))
            }
            PageUrlStyle::NoTrailingSlash | PageUrlStyle::Ignore => {
                Self::Origin(site.origin.clone())
            }
        }
    }

    /// The URL of one emitted file, ready for markup, a script or an import specifier.
    ///
    /// Every component is percent-encoded, so the result needs no further escaping.
    pub(crate) fn url_to(&self, output_path: &Path) -> Result<String, InfrastructureFailure> {
        match self {
            Self::Directory(directory) => relative_url(directory, output_path),
            Self::Origin(origin) => {
                let output = portable_path(output_path, "output")?;
                let mut site_path = String::new();
                for component in output.components() {
                    site_path.push('/');
                    site_path.push_str(&percent_encode_url_segment(component));
                }
                Ok(prefix_origin(origin, &site_path))
            }
        }
    }
}

fn parent_directory(path: &Path) -> PathBuf {
    path.parent().unwrap_or(Path::new("")).to_path_buf()
}

/// The URL of one emitted file from a directory of the same site.
///
/// The shared prefix follows output identity, which ignores ASCII case, while the URL keeps the
/// spelling of the file.
pub(crate) fn relative_url(
    directory: &Path,
    output_path: &Path,
) -> Result<String, InfrastructureFailure> {
    let from = if directory.as_os_str().is_empty() {
        Vec::new()
    } else {
        portable_path(directory, "base directory")?.identity_components()
    };
    let output = portable_path(output_path, "output")?;
    let common = from
        .iter()
        .zip(output.identity_components())
        .take_while(|(from, to)| *from == to)
        .count();
    let below = &output.components()[common..];
    if below.is_empty() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            format!("HTML output {output_path:?} names no file below {directory:?}"),
        ));
    }

    let mut url = String::new();
    if common == from.len() {
        url.push_str("./");
    }
    for _ in common..from.len() {
        url.push_str("../");
    }
    for (index, component) in below.iter().enumerate() {
        if index > 0 {
            url.push('/');
        }
        url.push_str(&percent_encode_url_segment(component));
    }
    Ok(url)
}

fn portable_path(path: &Path, kind: &str) -> Result<PortableRelativePath, InfrastructureFailure> {
    // This is a native artefact path, not an authored string. A literal `\` inside one component is
    // a filename character, so re-splitting it would address a different artefact.
    parse_native_relative_path(path).map_err(|reason| {
        InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            format!("HTML URL rendering received an invalid {kind} path {path:?}: {reason:?}"),
        )
    })
}

#[cfg(test)]
#[path = "tests/document_base_tests.rs"]
mod tests;
