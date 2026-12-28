//! Private staging and reverse-order recovery for one output batch.
//!
//! The writer decides what may change. This owner never walks the live tree for
//! cleanup or copies over a destination, even when a rename crosses a mount.

use super::platform;
use super::{OutputRejectionReason, WriteMode};
use crate::build_system::utils::{
    file_error, file_error_with_rejection_reason, should_skip_unchanged_write,
};
use crate::compiler_frontend::compiler_messages::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[cfg(test)]
use super::probe::{Step, before};

/// Survives fresh development workers. Recovery is manual, never inferred
/// from the presence or absence of a similarly named directory on disk.
static BLOCKED_ROOTS: Mutex<Vec<BlockedRoot>> = Mutex::new(Vec::new());

// Temp directories can be removed and their inode numbers reused by other tests.
#[cfg(test)]
pub(crate) fn clear_quarantine(root: &Path) {
    let root = root.canonicalize().expect("existing test root");
    BLOCKED_ROOTS
        .lock()
        .unwrap()
        .retain(|blocked| blocked.root != root);
}

#[derive(Clone)]
struct BlockedRoot {
    root: PathBuf,
    recovery: PathBuf,
    #[cfg(target_os = "linux")]
    affected_directories: std::collections::HashSet<(u64, u64)>,
}

impl BlockedRoot {
    fn overlaps(&self, path: &Path) -> bool {
        if path.starts_with(&self.root) || self.root.starts_with(path) {
            return true;
        }
        #[cfg(target_os = "linux")]
        {
            // An existing bind mount can enter the affected tree below
            // the root. Neither canonical spelling includes the other.
            if path
                .ancestors()
                .filter_map(directory_identity)
                .any(|id| self.affected_directories.contains(&id))
            {
                return true;
            }
            if let Some(id) = directory_identity(path) {
                return self
                    .root
                    .ancestors()
                    .any(|entry| directory_identity(entry) == Some(id));
            }
        }
        false
    }
}

#[cfg(target_os = "linux")]
fn directory_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::metadata(path).ok()?;
    metadata.is_dir().then(|| (metadata.dev(), metadata.ino()))
}

pub(super) struct Publication<'a> {
    root: &'a Path,
    // Disarm automatic deletion at creation. Even an unwind must not drop held originals.
    private: Option<PathBuf>,
    volume: Option<platform::Volume>,
    next_slot: usize,
    undo: Vec<Undo>,
}

pub(super) struct StagedFile {
    slot: PathBuf,
    replaces: bool,
}

enum Undo {
    Rename { from: PathBuf, to: PathBuf },
    RemoveFile(PathBuf),
    RemoveDirectory(PathBuf),
}

impl Undo {
    fn apply(&self) -> io::Result<()> {
        #[cfg(test)]
        before(
            Step::Undo,
            match self {
                Self::Rename { to, .. } => to,
                Self::RemoveFile(path) | Self::RemoveDirectory(path) => path,
            },
        )?;
        match self {
            Self::Rename { from, to } => fs::rename(from, to),
            Self::RemoveFile(path) => fs::remove_file(path),
            Self::RemoveDirectory(path) => fs::remove_dir(path),
        }
    }
}

impl<'a> Publication<'a> {
    pub(super) fn new(root: &'a Path) -> Result<Self, InfrastructureFailure> {
        let blocked = BLOCKED_ROOTS
            .lock()
            .expect("no fallible work runs under the recovery lock")
            .clone();
        for damaged in &blocked {
            if damaged.overlaps(root) {
                return Err(file_error(
                    root,
                    format!(
                        "Publication blocked after incomplete restoration of '{}'. Recover from '{}' before restarting.",
                        portable_path_text(&damaged.root),
                        portable_path_text(&damaged.recovery)
                    ),
                ));
            }
        }
        Ok(Self {
            root,
            private: None,
            volume: None,
            next_slot: 0,
            undo: Vec::new(),
        })
    }

    /// For a missing root, stage beside its first missing ancestor. Creating
    /// the output's parents already belongs to the reversible live phase.
    fn directory(&mut self) -> io::Result<&Path> {
        if self.private.is_none() {
            let parent = self
                .root
                .parent()
                .ok_or_else(|| io::Error::other("no private sibling location"))?;
            let parent = existing_ancestor(parent)?;
            #[cfg(test)]
            before(Step::Private, self.root)?;
            self.private = Some(platform::create_private_directory(parent)?);
        }
        Ok(self.private.as_deref().expect("initialised above"))
    }

    fn slot(&mut self) -> io::Result<PathBuf> {
        let number = self.next_slot;
        self.next_slot += 1;
        Ok(self.directory()?.join(number.to_string()))
    }

    pub(super) fn check_endpoint(&mut self, path: &Path) -> Result<(), InfrastructureFailure> {
        let mut check = || -> io::Result<()> {
            let existing = existing_ancestor(path)?;
            if self.volume.is_none() {
                self.volume = Some(platform::volume(self.directory()?)?);
            }
            platform::check_volume(self.volume.as_ref().expect("initialised above"), existing)
        };
        check().map_err(|error| {
            file_error(
                path,
                format!(
                    "Cannot stage '{}' on the output filesystem: {error}",
                    portable_path_text(path)
                ),
            )
        })
    }

    pub(super) fn check_retirement(&mut self, path: &Path) -> Result<(), InfrastructureFailure> {
        self.check_endpoint(path)?;
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        platform::check_retirement(path).map_err(|error| file_error(path, error.to_string()))?;
        Ok(())
    }

    pub(super) fn stage(
        &mut self,
        destination: &Path,
        bytes: &[u8],
        mode: WriteMode,
    ) -> Result<Option<StagedFile>, InfrastructureFailure> {
        if should_skip_unchanged_write(destination, bytes, mode) {
            return Ok(None);
        }
        self.check_endpoint(destination)?;
        let replaces = destination
            .try_exists()
            .map_err(|error| write_error(destination, error))?;
        self.prepare_file(destination, bytes, replaces).map(Some)
    }

    pub(super) fn stage_after_retirement(
        &mut self,
        destination: &Path,
        bytes: &[u8],
    ) -> Result<StagedFile, InfrastructureFailure> {
        // The old entry is a directory or an ancestor file. It cannot be
        // reused, inspected for equality or used as the inheritance source.
        self.prepare_file(destination, bytes, false)
    }

    fn prepare_file(
        &mut self,
        destination: &Path,
        bytes: &[u8],
        replaces: bool,
    ) -> Result<StagedFile, InfrastructureFailure> {
        let mut prepare = || -> io::Result<StagedFile> {
            let slot = self.slot()?;
            #[cfg(test)]
            before(Step::Stage(bytes.len()), destination)?;
            let mut staged = fs::File::create_new(&slot)?;
            staged.write_all(bytes)?;
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if replaces {
                platform::prepare_replacement(destination, &staged)?;
            } else {
                #[cfg(target_os = "macos")]
                let parent = destination.parent().expect("validated output parent");
                #[cfg(target_os = "linux")]
                let parent = existing_directory_above(destination)?;
                platform::prepare_new_file(parent, &staged, self.directory()?)?;
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            {
                drop(staged);
                if replaces {
                    platform::prepare_replacement(destination, &slot)?;
                } else {
                    let parent = destination
                        .parent()
                        .ok_or_else(|| io::Error::other("no output parent"))?;
                    platform::prepare_new_file(parent, &slot)?;
                }
            }
            Ok(StagedFile { slot, replaces })
        };
        prepare().map_err(|error| write_error(destination, error))
    }

    pub(super) fn create_directory(&mut self, path: &Path) -> Result<(), InfrastructureFailure> {
        let mut missing = Vec::new();
        for ancestor in path.ancestors() {
            match fs::metadata(ancestor) {
                Ok(metadata) if metadata.is_dir() => break,
                Ok(_) => {
                    return Err(directory_error(
                        ancestor,
                        io::ErrorKind::NotADirectory.into(),
                    ));
                }
                Err(error) if error.kind() == ErrorKind::NotFound => missing.push(ancestor),
                Err(error) => return Err(directory_error(ancestor, error)),
            }
        }
        for directory in missing.into_iter().rev() {
            #[cfg(test)]
            before(Step::CreateDirectory, directory)
                .map_err(|error| directory_error(directory, error))?;
            fs::create_dir(directory).map_err(|error| directory_error(directory, error))?;
            self.undo
                .push(Undo::RemoveDirectory(directory.to_path_buf()));
        }
        Ok(())
    }

    pub(super) fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        #[cfg(test)]
        before(Step::Rename, to)?;
        self.move_with_undo(from, to)
    }

    fn move_with_undo(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)?;
        self.undo.push(Undo::Rename {
            from: to.to_path_buf(),
            to: from.to_path_buf(),
        });
        Ok(())
    }

    pub(super) fn hold(&mut self, path: &Path) -> io::Result<()> {
        let slot = self.slot()?;
        #[cfg(test)]
        before(Step::Hold, path)?;
        self.move_with_undo(path, &slot)
    }

    pub(super) fn hold_empty_directory(
        &mut self,
        path: &Path,
    ) -> Result<(), InfrastructureFailure> {
        let mut retire = || -> io::Result<()> {
            if fs::read_dir(path)?.next().transpose()?.is_some() {
                return Err(ErrorKind::DirectoryNotEmpty.into());
            }
            self.hold(path)
        };
        retire().map_err(|error| {
            file_error(
                path,
                format!(
                    "Cannot hold blocking directory '{}': {error}",
                    portable_path_text(path)
                ),
            )
        })
    }

    pub(super) fn install(
        &mut self,
        path: &Path,
        file: StagedFile,
    ) -> Result<(), InfrastructureFailure> {
        if file.replaces {
            self.hold(path).map_err(|error| write_error(path, error))?;
        } else {
            // The filesystem can fold spellings beyond portable ASCII case
            // (e.g. APFS normalisation). Never overwrite an earlier install.
            match fs::symlink_metadata(path) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(write_error(path, error)),
                Ok(_) => return Err(write_error(path, ErrorKind::AlreadyExists.into())),
            }
        }
        #[cfg(test)]
        before(Step::Install, path).map_err(|error| write_error(path, error))?;
        fs::rename(file.slot, path).map_err(|error| write_error(path, error))?;
        self.undo.push(Undo::RemoveFile(path.to_path_buf()));
        Ok(())
    }

    /// Stop at a failed inverse: continuing might overwrite a path whose
    /// removal just failed or invalidate a pending nested rename.
    pub(super) fn abort(mut self, mut failure: InfrastructureFailure) -> InfrastructureFailure {
        let mut message = failure.message.into_string();
        while let Some(action) = self.undo.last() {
            if let Err(error) = action.apply() {
                let recovery = self.private.as_deref().unwrap_or(self.root);
                message.push_str(&format!("\nIncomplete restoration of '{}': {error}. Publication blocked. Recovery location: '{}'. Pending actions in order:", portable_path_text(self.root), portable_path_text(recovery)));
                for pending in self.undo.iter().rev() {
                    message.push_str(&match pending {
                        Undo::Rename { from, to } => format!(
                            "\nRestore '{}' to '{}'.",
                            portable_path_text(from),
                            portable_path_text(to)
                        ),
                        Undo::RemoveFile(path) => {
                            format!("\nRemove new file '{}'.", portable_path_text(path))
                        }
                        Undo::RemoveDirectory(path) => format!(
                            "\nRemove new empty directory '{}'.",
                            portable_path_text(path)
                        ),
                    });
                }
                let blocked = BlockedRoot {
                    root: self.root.to_path_buf(),
                    recovery: recovery.to_path_buf(),
                    #[cfg(target_os = "linux")]
                    affected_directories: self
                        .undo
                        .iter()
                        .flat_map(|action| {
                            let (path, other) = match action {
                                Undo::Rename { from, to } => (to, Some(from)),
                                Undo::RemoveFile(path) | Undo::RemoveDirectory(path) => {
                                    (path, None)
                                }
                            };
                            std::iter::once(path)
                                .chain(other)
                                .flat_map(|path| path.ancestors())
                        })
                        .filter(|path| path.starts_with(self.root))
                        .filter_map(directory_identity)
                        .collect(),
                };
                BLOCKED_ROOTS
                    .lock()
                    .expect("no fallible work runs under the recovery lock")
                    .push(blocked);
                failure.message = message.into();
                return failure;
            }
            self.undo.pop();
        }
        message.push_str("\nPrevious output state restored.");
        if let Some(warning) = self.discard() {
            message.push('\n');
            message.push_str(&warning);
        }
        failure.message = message.into();
        failure
    }

    pub(super) fn discard(self) -> Option<String> {
        let private = self.private?;
        let discard = || {
            #[cfg(test)]
            before(Step::Discard, &private)?;
            fs::remove_dir_all(&private)
        };
        discard().err().map(|error| {
            format!(
                "Warning: failed to remove private output directory '{}': {error}",
                portable_path_text(&private)
            )
        })
    }
}

#[cfg(target_os = "linux")]
fn existing_directory_above(path: &Path) -> io::Result<&Path> {
    for parent in path.ancestors().skip(1) {
        match fs::metadata(parent) {
            Ok(metadata) if metadata.is_dir() => return Ok(parent),
            Ok(_) => continue,
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("no existing output directory"))
}

fn existing_ancestor(path: &Path) -> io::Result<&Path> {
    for candidate in path.ancestors() {
        if candidate.try_exists()? {
            return Ok(candidate);
        }
    }
    Err(io::Error::other("no existing output ancestor"))
}

fn directory_error(path: &Path, error: io::Error) -> InfrastructureFailure {
    file_error_with_rejection_reason(
        path,
        format!(
            "Failed to create output directory '{}': {error}",
            portable_path_text(path)
        ),
        OutputRejectionReason::DirectoryCreationFailed,
    )
}

fn write_error(path: &Path, error: io::Error) -> InfrastructureFailure {
    file_error_with_rejection_reason(
        path,
        format!(
            "Failed to write output file '{}': {error}",
            portable_path_text(path)
        ),
        OutputRejectionReason::FileWriteFailed,
    )
}
