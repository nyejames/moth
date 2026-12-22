//! User-provided build path validation.
//!
//! WHAT: validates filesystem paths supplied to project/build commands.
//! WHY: this is build-system input handling, not compiler frontend semantics, so
//! file diagnostics should stay at the project orchestration boundary.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

/// Check the stored spelling after an exact-path metadata probe finds an entry.
///
/// Case-insensitive lookups can find a differently spelled entry, and canonicalization need not
/// recover the stored spelling. Only the immediate parent is listed.
pub(crate) fn exact_entry_exists(
    parent: &Path,
    name: &OsStr,
) -> Result<bool, InfrastructureFailure> {
    let inspection_failure = |error| {
        InfrastructureFailure::filesystem(
            CompilerStage::ProjectBuildAssembly,
            parent,
            format!("Failed to inspect directory entries: {error}"),
        )
    };
    for entry in fs::read_dir(parent).map_err(inspection_failure)? {
        if entry.map_err(inspection_failure)?.file_name().as_os_str() == name {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Default a blank command entry path and preserve every nonblank spelling.
pub(crate) fn normalize_entry_path(path: &str) -> &str {
    if path.trim().is_empty() { "." } else { path }
}

pub(crate) fn check_if_valid_path(path: &str) -> Result<PathBuf, InfrastructureFailure> {
    // If it contains Unix-style slashes, convert them on Windows before existence checks.
    let path = if cfg!(windows) && path.contains('/') {
        &path.replace('/', "\\")
    } else {
        path
    };

    let path = Path::new(path);

    if !path.exists() {
        return Err(InfrastructureFailure::filesystem(
            CompilerStage::ProjectBuildAssembly,
            path,
            "Path does not exist",
        ));
    }

    Ok(path.to_path_buf())
}

#[cfg(test)]
#[path = "tests/path_validation_tests.rs"]
mod tests;
