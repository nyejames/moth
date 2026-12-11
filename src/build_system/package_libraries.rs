//! Validates the project's package search roots before exact selection and source discovery.
//!
//! The lexical spelling and canonical target both establish source exclusion boundaries, even when
//! the root has a genuinely absent suffix. A dangling alias is not an absent directory.

use super::output::{
    ValidatedDirectoryOutputSettings, canonical_output_root_for_identity, parse_relative_path,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidConfigReason, PreparedFailure,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ValidatedPackageLibrary {
    pub(crate) lexical: PathBuf,
    pub(crate) canonical: PathBuf,
}

impl ValidatedPackageLibrary {
    pub(crate) fn contains_path(&self, path: &Path) -> bool {
        path.starts_with(&self.lexical) || path.starts_with(&self.canonical)
    }
}

/// Validate libraries under the canonical directory already selected by bootstrap.
pub(crate) fn validate_package_libraries(
    project_root: &Path,
    authored: Option<&[String]>,
    field_span: Option<SourceSpan>,
    outputs: Option<&ValidatedDirectoryOutputSettings>,
    strings: &mut StringTable,
) -> Result<Vec<ValidatedPackageLibrary>, PreparedFailure> {
    if authored.is_some_and(<[String]>::is_empty) {
        return Ok(Vec::new());
    }

    let spellings = authored
        .into_iter()
        .flatten()
        .map(String::as_str)
        .chain(authored.is_none().then_some("packages"));
    let mut libraries: Vec<ValidatedPackageLibrary> =
        Vec::with_capacity(authored.map_or(1, <[String]>::len));
    for spelling in spellings.clone() {
        let mut invalid = |expected| invalid_library(spelling, expected, field_span, strings);
        if matches!(spelling, "" | ".") {
            return Err(invalid(
                "a subdirectory, not the selected project root itself",
            ));
        }
        let relative = parse_relative_path(spelling).map_err(|_| {
            invalid("a portable project-relative directory path without roots or dot segments")
        })?;
        let mut lexical = project_root.to_path_buf();
        lexical.extend(relative.components());
        let canonical = canonical_library_path(&lexical, project_root, &mut invalid)?;
        let library = ValidatedPackageLibrary { lexical, canonical };
        if libraries.iter().any(|other| {
            paths_overlap(&library.lexical, &other.lexical)
                || paths_overlap(&library.lexical, &other.canonical)
                || paths_overlap(&library.canonical, &other.lexical)
                || paths_overlap(&library.canonical, &other.canonical)
        }) {
            return Err(invalid(
                "a directory that does not overlap another package library, including through symlinks",
            ));
        }
        libraries.push(library);
    }

    if let Some(outputs) = outputs {
        for (output, expected) in [
            (
                &outputs.dev,
                "a directory disjoint from the development output root",
            ),
            (
                &outputs.release,
                "a directory disjoint from the release output root",
            ),
        ] {
            let lexical_output = project_root.join(&output.relative_path);
            let canonical_output = canonical_output_root_for_identity(&output.resolved_path)
                .map_err(|_| {
                    InfrastructureFailure::filesystem(
                        CompilerStage::ProjectBuildAssembly,
                        &output.resolved_path,
                        "Could not revalidate directory output identity while checking package library overlap",
                    )
                })?;
            for (spelling, library) in spellings.clone().zip(&libraries) {
                #[cfg(windows)]
                let aliases_output = {
                    use crate::compiler_frontend::utilities::basic::normalize_windows_verbatim_path;
                    // The output owner compares normal Windows paths; source discovery uses the
                    // native verbatim form returned by canonicalize.
                    let lexical = normalize_windows_verbatim_path(&library.lexical);
                    let canonical = normalize_windows_verbatim_path(&library.canonical);
                    paths_overlap(&lexical, &canonical_output)
                        || paths_overlap(&canonical, &canonical_output)
                };
                #[cfg(not(windows))]
                let aliases_output = paths_overlap(&library.lexical, &canonical_output)
                    || paths_overlap(&library.canonical, &canonical_output);
                if paths_overlap(&library.lexical, &lexical_output)
                    || paths_overlap(&library.canonical, &lexical_output)
                    || aliases_output
                {
                    return Err(invalid_library(spelling, expected, field_span, strings));
                }
            }
        }
    }

    Ok(libraries)
}

/// Only `NotFound` on a non-symlink can start a missing suffix. Stop at the selected root so a
/// removed or replaced project can never be accepted by canonicalizing one of its parents.
fn canonical_library_path(
    lexical: &Path,
    project_root: &Path,
    invalid: &mut impl FnMut(&'static str) -> PreparedFailure,
) -> Result<PathBuf, PreparedFailure> {
    let mut ancestor = lexical;
    loop {
        if ancestor == project_root {
            // Bootstrap already canonicalized this directory. Check that it still exists as a
            // directory instead of following a replacement symlink or falling back above it.
            let metadata = fs::symlink_metadata(project_root).map_err(|error| {
                library_io(project_root, "inspect the selected project root", error)
            })?;
            if !metadata.is_dir() {
                return Err(library_io(
                    project_root,
                    "inspect the selected project root",
                    ErrorKind::NotADirectory.into(),
                )
                .into());
            }
            let suffix = lexical
                .strip_prefix(project_root)
                .expect("the lexical library is under the selected project root");
            return Ok(project_root.join(suffix));
        }
        match fs::canonicalize(ancestor) {
            Ok(canonical) => {
                if !canonical.starts_with(project_root) {
                    return Err(invalid(
                        "a directory that stays inside the selected project root after following symlinks",
                    ));
                }
                let metadata = fs::metadata(&canonical).map_err(|error| {
                    library_io(&canonical, "inspect the package library path", error)
                })?;
                if !metadata.is_dir() {
                    return Err(invalid("a directory with only directory ancestors"));
                }
                let suffix = lexical
                    .strip_prefix(ancestor)
                    .expect("ancestor was taken from lexical path");
                if suffix.as_os_str().is_empty() {
                    if canonical == project_root {
                        return Err(invalid(
                            "a subdirectory, not a symlink to the selected project root",
                        ));
                    }
                    return Ok(canonical);
                }
                return Ok(canonical.join(suffix));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                match fs::symlink_metadata(ancestor) {
                    Ok(metadata) if metadata.is_symlink() => {
                        return Err(invalid("a directory path without dangling symlinks"));
                    }
                    Ok(_) => {
                        return Err(library_io(
                            ancestor,
                            "resolve the package library path",
                            error,
                        )
                        .into());
                    }
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(library_io(
                            ancestor,
                            "inspect the package library path",
                            error,
                        )
                        .into());
                    }
                }
                ancestor = ancestor
                    .parent()
                    .expect("strictly below the selected project root");
            }
            Err(error) if error.kind() == ErrorKind::NotADirectory => {
                return Err(invalid("a directory with only directory ancestors"));
            }
            Err(error) => {
                return Err(library_io(ancestor, "resolve the package library path", error).into());
            }
        }
    }
}

fn paths_overlap(first: &Path, second: &Path) -> bool {
    let mut second = second.components();
    for left in first.components() {
        let Some(right) = second.next() else {
            return true;
        };
        if left == right {
            continue;
        }
        // Canonicalizing an absent path preserves its authored suffix. Compare portable
        // component identities as well so a future directory cannot introduce overlap.
        let (Component::Normal(left), Component::Normal(right)) = (left, right) else {
            return false;
        };
        let (Some(left), Some(right)) = (left.to_str(), right.to_str()) else {
            return false;
        };
        let case_equivalent = if left.is_ascii() && right.is_ascii() {
            left.eq_ignore_ascii_case(right)
        } else {
            // A normalisation-insensitive volume can merge canonically equivalent absent suffixes.
            left.nfd()
                .flat_map(char::to_lowercase)
                .eq(right.nfd().flat_map(char::to_lowercase))
        };
        if !case_equivalent {
            return false;
        }
    }
    true
}

fn invalid_library(
    spelling: &str,
    expected: &str,
    span: Option<SourceSpan>,
    strings: &mut StringTable,
) -> PreparedFailure {
    let mut diagnostic_strings = DiagnosticStringBuilder::new(strings);
    let field = diagnostic_strings.intern("package_libraries");
    let reason = InvalidConfigReason::InvalidProjectSettingValue {
        value: diagnostic_strings.intern(spelling),
        expected: diagnostic_strings.intern(expected),
    };
    let diagnostic = project_config::invalid_config_reason(Some(field), reason, span);
    PreparedFailure::capture_diagnosed(diagnostic.into(), strings.take_for_handoff(), None, None)
}

fn library_io(path: &Path, operation: &str, error: io::Error) -> InfrastructureFailure {
    InfrastructureFailure::filesystem(
        CompilerStage::ProjectBuildAssembly,
        path,
        format!("Failed to {operation}: {error}"),
    )
}

#[cfg(test)]
#[path = "tests/package_libraries_tests.rs"]
mod tests;
