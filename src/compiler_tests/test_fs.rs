//! Explicit filesystem assertion helpers for tests.
//!
//! WHAT: narrow helpers that distinguish `NotFound` from every other IO result.
//! WHY: `Path::exists`, `Path::is_file` and `Path::is_dir` return false for any
//!   metadata failure, turning permission errors and dangling symlinks into
//!   false absence. These helpers make the IO outcome explicit at every
//!   assertion boundary.
//!
//! Every helper uses `#[track_caller]` and includes the path and underlying IO
//! error in failure output so the caller location and the filesystem state are
//! both visible in a panic message.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Capture the complete on-disk file inventory, not only the writer's changed paths.
#[track_caller]
pub fn directory_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory)
            .unwrap_or_else(|error| panic!("cannot list {directory:?}: {error}"))
        {
            let entry = entry
                .unwrap_or_else(|error| panic!("cannot inspect entry in {directory:?}: {error}"));
            let path = entry.path();
            if entry
                .file_type()
                .unwrap_or_else(|error| panic!("cannot inspect {path:?}: {error}"))
                .is_dir()
            {
                pending.push(path);
            } else {
                assert_regular_file(&path);
                files.insert(
                    path.strip_prefix(root).unwrap().to_owned(),
                    read_bytes(&path),
                );
            }
        }
    }
    files
}

/// Assert that no filesystem node exists at `path`.
///
/// Uses `symlink_metadata` so a dangling symlink is detected as an existing
/// node, not absence. Only `NotFound` is accepted as missing.
#[track_caller]
pub fn assert_path_missing(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(metadata) => panic!("expected no filesystem node at {path:?}, found {metadata:?}"),
        Err(error) => panic!("failed to inspect {path:?} for absence assertion: {error}"),
    }
}

/// Assert that `path` is a regular file (not a directory or symlink).
///
/// Uses `symlink_metadata` to detect symlinks. A symlink to a regular file is
/// a symlink, not a regular file, and fails this assertion.
#[track_caller]
pub fn assert_regular_file(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            assert!(
                metadata.is_file(),
                "expected a regular file at {path:?}, found {metadata:?}"
            );
        }
        Err(error) => panic!("failed to inspect {path:?} for regular-file assertion: {error}"),
    }
}

/// Assert that `path` is a directory (not a file or symlink).
///
/// Uses `symlink_metadata` to detect symlinks. A symlink to a directory is
/// a symlink, not a directory, and fails this assertion.
#[track_caller]
pub fn assert_directory(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            assert!(
                metadata.is_dir(),
                "expected a directory at {path:?}, found {metadata:?}"
            );
        }
        Err(error) => panic!("failed to inspect {path:?} for directory assertion: {error}"),
    }
}

/// Assert that `path` is a symlink.
#[cfg(unix)]
#[track_caller]
pub fn assert_symlink(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            assert!(
                metadata.file_type().is_symlink(),
                "expected a symlink at {path:?}, found {metadata:?}"
            );
        }
        Err(error) => panic!("failed to inspect {path:?} for symlink assertion: {error}"),
    }
}

/// Read file bytes, panicking with the path and IO error on failure.
#[track_caller]
pub fn read_bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|error| panic!("failed to read bytes at {path:?}: {error}"))
}

/// Read file contents as UTF-8, panicking with the path and IO or decode error.
#[track_caller]
pub fn read_utf8(path: &Path) -> String {
    let bytes = read_bytes(path);
    String::from_utf8(bytes)
        .unwrap_or_else(|error| panic!("file at {path:?} is not valid UTF-8: {error}"))
}

/// A directory whose Unix permissions are restricted for one test and restored on drop.
///
/// WHAT: applies a restricted mode, proves the restriction is enforced, and restores owner
///   access when dropped, including while a failed assertion unwinds.
/// WHY: tests that rely on permission denial pass vacuously, or fail with a misleading
///   result, when the process can bypass permission checks (for example when it runs as
///   root in a container). The probe turns that environment into one explicit failure.
#[cfg(unix)]
pub struct RestrictedDirectory {
    path: std::path::PathBuf,
}

#[cfg(unix)]
impl RestrictedDirectory {
    /// Removes read access so the directory cannot be listed. Search and write remain,
    /// so paths inside it still resolve.
    #[track_caller]
    pub fn deny_listing(path: &Path) -> Self {
        let restricted = Self::apply(path, 0o300);
        let probe = std::fs::read_dir(path).map(|_| ());
        restricted.require_denied(probe, "listing");
        restricted
    }

    /// Removes write access so entries cannot be created or removed inside the directory.
    #[track_caller]
    pub fn deny_writes(path: &Path) -> Self {
        let restricted = Self::apply(path, 0o500);
        let probe_path = path.join(".moth-permission-probe");
        let probe = std::fs::create_dir(&probe_path);
        if probe.is_ok() {
            // Leave the directory as the test created it before reporting the bypass.
            let _ = std::fs::remove_dir(&probe_path);
        }
        restricted.require_denied(probe, "writing");
        restricted
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    #[track_caller]
    fn apply(path: &Path, mode: u32) -> Self {
        use std::os::unix::fs::PermissionsExt;

        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .unwrap_or_else(|error| panic!("failed to restrict {path:?} to {mode:o}: {error}"));

        Self {
            path: path.to_path_buf(),
        }
    }

    #[track_caller]
    fn require_denied(&self, probe: std::io::Result<()>, operation: &str) {
        match probe {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {}
            Ok(()) => panic!(
                "permission restrictions are not enforced for this process: {operation} {:?} \
                 still succeeded. Run the tests as an unprivileged user, not root.",
                self.path
            ),
            Err(error) => panic!(
                "unexpected error while probing {operation} {:?}: {error}",
                self.path
            ),
        }
    }
}

#[cfg(unix)]
impl Drop for RestrictedDirectory {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;

        // A panic here would abort while unwinding, and the temp directory owner reports
        // any cleanup that still fails, so restoration is best effort.
        let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o700));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_tests::test_support::assert_panics_with;

    #[test]
    fn assert_path_missing_accepts_nonexistent_path() {
        let dir = tempfile::tempdir().expect("should create temp dir");
        let missing = dir.path().join("does_not_exist");
        assert_path_missing(&missing);
    }

    #[test]
    fn assert_path_missing_rejects_existing_file() {
        let dir = tempfile::tempdir().expect("should create temp dir");
        let file = dir.path().join("exists.txt");
        std::fs::write(&file, b"data").expect("should write file");
        assert_panics_with("expected no filesystem node at", || {
            assert_path_missing(&file);
        });
    }

    #[test]
    fn assert_regular_file_accepts_file() {
        let dir = tempfile::tempdir().expect("should create temp dir");
        let file = dir.path().join("file.txt");
        std::fs::write(&file, b"data").expect("should write file");
        assert_regular_file(&file);
    }

    #[test]
    fn assert_regular_file_rejects_directory() {
        let dir = tempfile::tempdir().expect("should create temp dir");
        let subdir = dir.path().join("subdir");
        std::fs::create_dir(&subdir).expect("should create directory");
        assert_panics_with("expected a regular file at", || {
            assert_regular_file(&subdir);
        });
    }

    #[test]
    fn assert_directory_accepts_directory() {
        let dir = tempfile::tempdir().expect("should create temp dir");
        assert_directory(dir.path());
    }

    #[test]
    fn assert_directory_rejects_file() {
        let dir = tempfile::tempdir().expect("should create temp dir");
        let file = dir.path().join("file.txt");
        std::fs::write(&file, b"data").expect("should write file");
        assert_panics_with("expected a directory at", || {
            assert_directory(&file);
        });
    }

    #[test]
    fn read_utf8_returns_file_contents() {
        let dir = tempfile::tempdir().expect("should create temp dir");
        let file = dir.path().join("text.txt");
        std::fs::write(&file, "hello world").expect("should write file");
        assert_eq!(read_utf8(&file), "hello world");
    }

    #[test]
    fn read_bytes_returns_raw_contents() {
        let dir = tempfile::tempdir().expect("should create temp dir");
        let file = dir.path().join("data.bin");
        std::fs::write(&file, b"\x00\x01\x02").expect("should write file");
        assert_eq!(read_bytes(&file), vec![0x00, 0x01, 0x02]);
    }

    #[test]
    #[cfg(unix)]
    fn assert_symlink_detects_dangling_link_as_existing() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().expect("should create temp dir");
        let target = dir.path().join("nonexistent_target");
        let link = dir.path().join("dangling_link");
        symlink(&target, &link).expect("should create symlink");

        // A dangling symlink is NOT missing — it exists as a symlink node.
        assert_panics_with("expected no filesystem node at", || {
            assert_path_missing(&link);
        });

        // The link target itself really is absent, so the distinction is meaningful.
        assert_path_missing(&target);

        // The symlink itself is a symlink.
        assert_symlink(&link);
    }

    #[test]
    #[cfg(unix)]
    fn assert_regular_file_rejects_symlink_to_file() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().expect("should create temp dir");
        let target = dir.path().join("target.txt");
        std::fs::write(&target, b"data").expect("should write target");
        let link = dir.path().join("link.txt");
        symlink(&target, &link).expect("should create symlink");

        assert_panics_with("expected a regular file at", || {
            assert_regular_file(&link);
        });
    }

    #[test]
    #[cfg(unix)]
    fn assert_directory_rejects_symlink_to_directory() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().expect("should create temp dir");
        let target = dir.path().join("target_dir");
        std::fs::create_dir(&target).expect("should create target dir");
        let link = dir.path().join("link_dir");
        symlink(&target, &link).expect("should create symlink");

        assert_panics_with("expected a directory at", || {
            assert_directory(&link);
        });
    }

    #[test]
    fn read_utf8_rejects_invalid_utf8_bytes() {
        let dir = tempfile::tempdir().expect("should create temp dir");
        let file = dir.path().join("invalid.txt");
        std::fs::write(&file, [0x66, 0x6f, 0xff, 0x6f]).expect("should write file");

        assert_panics_with("is not valid UTF-8", || {
            read_utf8(&file);
        });
    }

    #[test]
    fn read_bytes_reports_the_path_when_the_file_is_missing() {
        let dir = tempfile::tempdir().expect("should create temp dir");
        let missing = dir.path().join("absent.bin");

        assert_panics_with("failed to read bytes at", || {
            read_bytes(&missing);
        });
    }
}
