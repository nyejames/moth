//! Prepared output destinations and filesystem-safe artifact emission.
//!
//! WHAT: validates a complete output batch, resolves every destination once, and emits only the
//! prepared destinations.
//! WHY: output safety must be decided before the first filesystem mutation, while route and
//! builder semantics remain owned by the backend that produced the output records.

use super::manifest::{BUILD_MANIFEST_FILENAME, validate_relative_output_path};
use super::output_path::{
    OutputPathIdentity, canonicalize_output_path, component_identity_prefixes,
    is_lossless_portable_relative_path, output_path_component_identities, output_path_identity,
    parse_native_relative_path, path_starts_with_component_identity, resolve_destination,
};
use super::publication::{Publication, StagedFile};
use crate::build_system::build::{FileKind, Project};
use crate::build_system::output::{OutputPlan, WriteMode};
use crate::build_system::utils::file_error_with_rejection_reason;
use crate::compiler_frontend::compiler_messages::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Typed reason for output-write rejection, used as a test-visible seam.
///
/// WHAT: distinguishes the specific safety contract violated when the writer
/// rejects an output batch, so tests can assert the exact rejection reason
/// rather than accepting any `InfrastructureFailureKind::Filesystem` infrastructure error.
/// WHY: all writer rejections share `InfrastructureFailureKind::Filesystem`, but they enforce
/// distinct safety contracts (path validity, destination uniqueness, symlink
/// containment, hard-link safety, etc.). Without a typed reason, a test for
/// one contract could pass when a different contract is violated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OutputRejectionReason {
    DanglingSymlinkInOutputRoot,
    NonPortablePathComponents,
    ReservedManifestDestination,
    DuplicateDestination,
    DanglingSymlinkInDestination,
    EscapesOutputRoot,
    DestinationIsOutputRoot,
    NonLosslessCanonicalPath,
    ReservedManifestDestinationCanonical,
    RetainedManifestPathConflict,
    ManifestPathConflict,
    DirectoryDestinationExistsAsNonDirectory,
    FileDestinationExistsAsNonFile,
    HardLinkedDestination,
    DestinationInspectionFailed,
    CanonicalDestinationCollision,
    FileAncestorConflict,
    ManifestHardLinkInspectionFailed,
    ManifestHardLinked,
    ManifestNotRegularFile,
    ManifestInspectionFailed,
    DirectoryCreationFailed,
    ReservedPublicationPath,
    DestinationRenameFailed,
    FileWriteFailed,
    InvalidRelativeOutputPath,
    OutputRootDanglingSymlink,
    OutputRootDangerousSystemPath,
    OutputRootNotInsideProject,
    OutputRootNotAdjacentToProject,
    OutputRootInspectionFailed,
}

impl OutputRejectionReason {
    pub(crate) fn as_metadata_value(&self) -> &'static str {
        match self {
            Self::DanglingSymlinkInOutputRoot => "dangling-symlink-in-output-root",
            Self::NonPortablePathComponents => "non-portable-path-components",
            Self::ReservedManifestDestination => "reserved-manifest-destination",
            Self::DuplicateDestination => "duplicate-destination",
            Self::DanglingSymlinkInDestination => "dangling-symlink-in-destination",
            Self::EscapesOutputRoot => "escapes-output-root",
            Self::DestinationIsOutputRoot => "destination-is-output-root",
            Self::NonLosslessCanonicalPath => "non-lossless-canonical-path",
            Self::ReservedManifestDestinationCanonical => "reserved-manifest-destination-canonical",
            Self::RetainedManifestPathConflict => "retained-manifest-path-conflict",
            Self::ManifestPathConflict => "manifest-path-conflict",
            Self::DirectoryDestinationExistsAsNonDirectory => {
                "directory-destination-exists-as-non-directory"
            }
            Self::FileDestinationExistsAsNonFile => "file-destination-exists-as-non-file",
            Self::HardLinkedDestination => "hard-linked-destination",
            Self::DestinationInspectionFailed => "destination-inspection-failed",
            Self::CanonicalDestinationCollision => "canonical-destination-collision",
            Self::FileAncestorConflict => "file-ancestor-conflict",
            Self::ManifestHardLinkInspectionFailed => "manifest-hard-link-inspection-failed",
            Self::ManifestHardLinked => "manifest-hard-linked",
            Self::ManifestNotRegularFile => "manifest-not-regular-file",
            Self::ManifestInspectionFailed => "manifest-inspection-failed",
            Self::DirectoryCreationFailed => "directory-creation-failed",
            Self::ReservedPublicationPath => "reserved-publication-path",
            Self::DestinationRenameFailed => "destination-rename-failed",
            Self::FileWriteFailed => "file-write-failed",
            Self::InvalidRelativeOutputPath => "invalid-relative-output-path",
            Self::OutputRootDanglingSymlink => "output-root-dangling-symlink",
            Self::OutputRootDangerousSystemPath => "output-root-dangerous-system-path",
            Self::OutputRootNotInsideProject => "output-root-not-inside-project",
            Self::OutputRootNotAdjacentToProject => "output-root-not-adjacent-to-project",
            Self::OutputRootInspectionFailed => "output-root-inspection-failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PlannedCaseRename {
    depth: usize,
    from: PathBuf,
    to: PathBuf,
}

pub(super) struct PreparedOutputWrite {
    destinations: Vec<PreparedDestination>,
    planned_case_renames: Vec<PlannedCaseRename>,
    pub(super) canonical_output_root: PathBuf,
    pub(crate) managed_artifact_paths: HashSet<PathBuf>,
    pub(super) current_files: HashSet<PathBuf>,
    pub(crate) explicit_directory_paths: HashSet<PathBuf>,
    pub(crate) manifest_destination: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreparedDestinationKind {
    OutputFile(usize),
    DeferredResource(usize),
}

struct PreparedDestination {
    staged: Option<StagedFile>,
    /// Observed relative entry which must retire before this claim can be installed.
    blocker: Option<PathBuf>,
    kind: PreparedDestinationKind,
    relative_path: PathBuf,
    canonical_relative_path: PathBuf,
    destination: PathBuf,
    is_directory: bool,
}

struct DestinationPreparation<'a> {
    output_root: &'a Path,
    canonical_output_root: &'a Path,
    destinations: &'a mut Vec<PreparedDestination>,
    planned_case_renames: &'a mut HashMap<OutputPathIdentity, PlannedCaseRename>,
    managed_artifact_paths: &'a mut HashSet<PathBuf>,
    current_files: &'a mut HashSet<PathBuf>,
    explicit_directory_paths: &'a mut HashSet<PathBuf>,
    identities: &'a mut HashMap<OutputPathIdentity, PathBuf>,
}

struct DestinationRequest<'a> {
    authored_path: &'a Path,
    is_directory: bool,
    is_managed: bool,
    kind: PreparedDestinationKind,
}
/// Prepare all final destinations before the writer creates a root or emits one artifact.
pub(super) fn prepare_output_write(
    project: &Project,
    output_plan: &OutputPlan,
) -> Result<PreparedOutputWrite, InfrastructureFailure> {
    let output_root = output_plan.output_root();
    let canonical_output_root = canonicalize_output_path(output_root).map_err(|_| {
        file_error_with_rejection_reason(
            output_root,
            "Output root contains a dangling symlink component and cannot be prepared safely.",
            OutputRejectionReason::DanglingSymlinkInOutputRoot,
        )
    })?;
    if super::is_publication_path(&canonical_output_root) || super::is_publication_path(output_root)
    {
        return Err(reserved_publication_path(output_root));
    }
    let mut current_files = HashSet::new();
    let mut destinations = Vec::new();
    let mut planned_case_renames: HashMap<OutputPathIdentity, PlannedCaseRename> = HashMap::new();
    let mut managed_artifact_paths = HashSet::new();
    let mut explicit_directory_paths = HashSet::new();
    let mut identities: HashMap<OutputPathIdentity, PathBuf> = HashMap::new();
    let mut preparation = DestinationPreparation {
        output_root,
        canonical_output_root: &canonical_output_root,
        destinations: &mut destinations,
        planned_case_renames: &mut planned_case_renames,
        managed_artifact_paths: &mut managed_artifact_paths,
        current_files: &mut current_files,
        explicit_directory_paths: &mut explicit_directory_paths,
        identities: &mut identities,
    };

    for (output_file_index, output_file) in project.output_files.iter().enumerate() {
        if matches!(output_file.file_kind(), FileKind::NotBuilt) {
            continue;
        }

        let relative_path = output_file.relative_output_path();
        let is_directory = matches!(output_file.file_kind(), FileKind::Directory);
        let is_managed = !is_directory
            && (project.cleanup_policy.manages_path(relative_path)
                || matches!(output_file.file_kind(), FileKind::Bytes(_)));
        prepare_one_destination(
            &mut preparation,
            DestinationRequest {
                authored_path: relative_path,
                is_directory,
                is_managed,
                kind: PreparedDestinationKind::OutputFile(output_file_index),
            },
        )?;
    }

    for (deferred_resource_index, deferred_resource) in
        project.deferred_resources.iter().enumerate()
    {
        prepare_one_destination(
            &mut preparation,
            DestinationRequest {
                authored_path: &deferred_resource.relative_output_path,
                is_directory: false,
                is_managed: true,
                kind: PreparedDestinationKind::DeferredResource(deferred_resource_index),
            },
        )?;
    }

    reject_canonical_destination_conflicts(&canonical_output_root, &destinations)?;
    let manifest_destination = prepare_manifest_destination(output_root, &canonical_output_root)?;
    let mut planned_case_renames: Vec<PlannedCaseRename> =
        planned_case_renames.into_values().collect();
    planned_case_renames.sort_by(|left, right| {
        left.depth
            .cmp(&right.depth)
            .then_with(|| left.to.cmp(&right.to))
            .then_with(|| left.from.cmp(&right.from))
    });

    Ok(PreparedOutputWrite {
        destinations,
        planned_case_renames,
        canonical_output_root,
        managed_artifact_paths,
        current_files,
        explicit_directory_paths,
        manifest_destination,
    })
}

fn reserved_publication_path(path: &Path) -> InfrastructureFailure {
    file_error_with_rejection_reason(
        path,
        "Private publication paths cannot be used as output destinations.",
        OutputRejectionReason::ReservedPublicationPath,
    )
}

fn prepare_one_destination(
    preparation: &mut DestinationPreparation<'_>,
    request: DestinationRequest<'_>,
) -> Result<(), InfrastructureFailure> {
    let DestinationRequest {
        authored_path,
        is_directory,
        is_managed,
        kind,
    } = request;
    let relative_path = validate_relative_output_path(authored_path)?;
    let identity = output_path_identity(&relative_path).map_err(|_| {
        file_error_with_rejection_reason(
            &relative_path,
            "Output path must use normal portable path components.",
            OutputRejectionReason::NonPortablePathComponents,
        )
    })?;
    if path_starts_with_component_identity(&relative_path, Path::new(BUILD_MANIFEST_FILENAME)) {
        return Err(file_error_with_rejection_reason(
            &relative_path,
            format!(
                "Output destination '{}' uses a path reserved for the internal build manifest.",
                portable_path_text(&relative_path)
            ),
            OutputRejectionReason::ReservedManifestDestination,
        ));
    }
    if let Some(existing_path) = preparation.identities.get(&identity) {
        let message = if existing_path == &relative_path {
            format!(
                "Duplicate output destination '{}'. Each output path must be unique.",
                portable_path_text(&relative_path)
            )
        } else {
            format!(
                "Output destinations '{}' and '{}' differ only by ASCII case or path spelling and cannot coexist safely.",
                portable_path_text(existing_path),
                portable_path_text(&relative_path)
            )
        };
        return Err(file_error_with_rejection_reason(
            &relative_path,
            message,
            OutputRejectionReason::DuplicateDestination,
        ));
    }
    preparation
        .identities
        .insert(identity, relative_path.clone());

    let (canonical_destination, inspected) = resolve_destination(preparation.canonical_output_root, &relative_path).map_err(|_| {
        file_error_with_rejection_reason(
            &relative_path,
            "Output destination contains a dangling symlink component and cannot be prepared safely.",
            OutputRejectionReason::DanglingSymlinkInDestination,
        )
    })?;
    if !canonical_destination.starts_with(preparation.canonical_output_root) {
        return Err(file_error_with_rejection_reason(
            &relative_path,
            format!(
                "Output destination '{}' resolves outside the validated output root '{}'.",
                portable_path_text(&relative_path),
                portable_path_text(preparation.output_root)
            ),
            OutputRejectionReason::EscapesOutputRoot,
        ));
    }
    if canonical_destination == preparation.canonical_output_root {
        return Err(file_error_with_rejection_reason(
            &relative_path,
            format!(
                "Output destination '{}' resolves to the output root itself.",
                portable_path_text(&relative_path)
            ),
            OutputRejectionReason::DestinationIsOutputRoot,
        ));
    }
    let canonical_relative_path = canonical_destination
        .strip_prefix(preparation.canonical_output_root)
        .expect("preflight already validated output-root containment")
        .to_path_buf();
    if !is_lossless_portable_relative_path(&canonical_relative_path) {
        // WHAT: name the canonical relative path through its Debug spelling.
        // WHY: the authored path is representable, but a symlink target may contain a Unix
        // literal `\` or non-UTF-8 bytes. Portable display text would show a different, valid
        // path instead of the canonical component the rejection is about.
        return Err(file_error_with_rejection_reason(
            &relative_path,
            format!(
                "Output destination '{}' resolves to canonical path {canonical_relative_path:?}, which cannot be represented safely in the build manifest.",
                portable_path_text(&relative_path)
            ),
            OutputRejectionReason::NonLosslessCanonicalPath,
        ));
    }
    if path_starts_with_component_identity(
        &canonical_relative_path,
        Path::new(BUILD_MANIFEST_FILENAME),
    ) {
        return Err(file_error_with_rejection_reason(
            &relative_path,
            format!(
                "Output destination '{}' resolves to a path reserved for the internal build manifest.",
                portable_path_text(&relative_path)
            ),
            OutputRejectionReason::ReservedManifestDestinationCanonical,
        ));
    }

    if super::is_publication_path(&relative_path)
        || super::is_publication_path(&canonical_relative_path)
    {
        return Err(reserved_publication_path(&relative_path));
    }
    let blocker = if let Some(ancestor) = inspected.file_ancestor {
        Some(
            ancestor
                .strip_prefix(preparation.canonical_output_root)
                .expect("checked contained destination")
                .to_path_buf(),
        )
    } else if validate_existing_destination(
        &canonical_destination,
        &relative_path,
        is_directory,
        inspected.linked,
    )? {
        Some(canonical_relative_path.clone())
    } else {
        None
    };
    // Keep the observed path for collision checks. Two distinct authored
    // names can already reach one entry on a normalising filesystem.
    let (planned_relative_path, destination) = if !inspected.linked
        && plan_case_only_renames(
            preparation.canonical_output_root,
            &relative_path,
            &canonical_relative_path,
            blocker.as_deref(),
            preparation.planned_case_renames,
        ) {
        // On a folding filesystem the previous spelling is not a stale file.
        if !is_directory {
            preparation
                .current_files
                .insert(canonical_relative_path.clone());
        }
        let planned_destination = preparation.canonical_output_root.join(&relative_path);
        (&relative_path, planned_destination)
    } else {
        (&canonical_relative_path, canonical_destination)
    };
    if is_directory {
        preparation
            .explicit_directory_paths
            .insert(planned_relative_path.clone());
    } else {
        preparation
            .current_files
            .insert(planned_relative_path.clone());
        if is_managed {
            preparation
                .managed_artifact_paths
                .insert(planned_relative_path.clone());
        }
    }

    preparation.destinations.push(PreparedDestination {
        staged: None,
        blocker,
        kind,
        relative_path,
        canonical_relative_path,
        destination,
        is_directory,
    });
    Ok(())
}

/// Record case-only renames for non-symlink components whose on-disk spelling differs from the
/// planned output path.
///
/// WHY: on case-insensitive filesystems, `canonicalize` returns the existing directory entry's
/// spelling instead of the planned route spelling, leaving links pointing at the new case while
/// disk and the manifest keep the old case. Symlinked paths keep their canonical target untouched.
fn plan_case_only_renames(
    canonical_output_root: &Path,
    relative_path: &Path,
    canonical_relative_path: &Path,
    blocker: Option<&Path>,
    planned_renames: &mut HashMap<OutputPathIdentity, PlannedCaseRename>,
) -> bool {
    if canonical_relative_path == relative_path {
        return false;
    }
    let Ok(planned) = parse_native_relative_path(relative_path) else {
        return false;
    };
    let Ok(canonical) = parse_native_relative_path(canonical_relative_path) else {
        return false;
    };
    if planned.components().len() != canonical.components().len() {
        return false;
    }

    // Blockers are held under their observed spelling before ancestor
    // renames. Their replacements already use the new spelling.
    let surviving_depth = blocker.map_or(usize::MAX, |path| path.components().count() - 1);
    let mut planned_prefix = PathBuf::new();
    let mut planned_parent = canonical_output_root.to_path_buf();
    for (index, (planned_component, canonical_component)) in planned
        .components()
        .iter()
        .zip(canonical.components())
        .take(surviving_depth)
        .enumerate()
    {
        planned_prefix.push(planned_component);
        if canonical_component != planned_component
            && let Ok(prefix_identity) = output_path_identity(&planned_prefix)
        {
            planned_renames
                .entry(prefix_identity)
                .or_insert_with(|| PlannedCaseRename {
                    depth: index + 1,
                    from: planned_parent.join(canonical_component),
                    to: planned_parent.join(planned_component),
                });
        }
        planned_parent.push(planned_component);
    }

    true
}

fn prepare_manifest_destination(
    output_root: &Path,
    canonical_output_root: &Path,
) -> Result<PathBuf, InfrastructureFailure> {
    let authored_manifest_path = output_root.join(BUILD_MANIFEST_FILENAME);
    match fs::symlink_metadata(&authored_manifest_path) {
        Ok(metadata) if metadata.file_type().is_file() => {
            let has_multiple_hard_links =
                inspect_hard_link_count(&authored_manifest_path, &metadata).map_err(|error| {
                    file_error_with_rejection_reason(
                        &authored_manifest_path,
                        format!(
                            "The existing build manifest cannot be inspected safely for hard-link aliases: {error}"
                        ),
                        OutputRejectionReason::ManifestHardLinkInspectionFailed,
                    )
                })?;
            if has_multiple_hard_links {
                return Err(file_error_with_rejection_reason(
                    &authored_manifest_path,
                    "The existing build manifest is hard-linked to another filesystem path and cannot be overwritten safely.",
                    OutputRejectionReason::ManifestHardLinked,
                ));
            }
            return fs::canonicalize(&authored_manifest_path).map_err(|error| {
                file_error_with_rejection_reason(
                    &authored_manifest_path,
                    format!("Cannot resolve the existing build manifest: {error}"),
                    OutputRejectionReason::ManifestInspectionFailed,
                )
            });
        }
        Ok(_) => {
            return Err(file_error_with_rejection_reason(
                &authored_manifest_path,
                "The existing build manifest destination must be a regular file; symlinks, directories, and special files are not allowed.",
                OutputRejectionReason::ManifestNotRegularFile,
            ));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            return Err(file_error_with_rejection_reason(
                &authored_manifest_path,
                format!("The build manifest destination cannot be inspected safely: {error}"),
                OutputRejectionReason::ManifestInspectionFailed,
            ));
        }
    }

    Ok(canonical_output_root.join(BUILD_MANIFEST_FILENAME))
}

fn reject_canonical_destination_conflicts(
    root: &Path,
    destinations: &[PreparedDestination],
) -> Result<(), InfrastructureFailure> {
    // A native alias can have a distinct portable key. Check both the
    // existing entry and its final spelling, including their ancestors.
    let claims = || {
        destinations
            .iter()
            .enumerate()
            .flat_map(|(index, destination)| {
                let observed = destination.canonical_relative_path.as_path();
                let planned = destination
                    .destination
                    .strip_prefix(root)
                    .expect("contained destination");
                let alias = !observed
                    .as_os_str()
                    .eq_ignore_ascii_case(planned.as_os_str());
                std::iter::once(observed)
                    .chain(alias.then_some(planned))
                    .map(move |path| {
                        let identity = output_path_component_identities(path)
                            .expect("preflight already validated canonical relative output path");
                        (index, destination, identity)
                    })
            })
    };
    let mut destinations_by_identity: HashMap<Vec<String>, usize> = HashMap::new();
    for (destination_index, destination, identity) in claims() {
        if let Some(&existing_index) = destinations_by_identity.get(&identity) {
            let existing = &destinations[existing_index];
            return Err(file_error_with_rejection_reason(
                &destination.relative_path,
                format!(
                    "Output destinations '{}' and '{}' resolve to the same portable filesystem path and cannot coexist safely.",
                    portable_path_text(&existing.relative_path),
                    portable_path_text(&destination.relative_path)
                ),
                OutputRejectionReason::CanonicalDestinationCollision,
            ));
        }
        destinations_by_identity.insert(identity, destination_index);
    }

    for (_, destination, identity) in claims() {
        for ancestor_identity in component_identity_prefixes(&identity) {
            let Some(&ancestor_index) = destinations_by_identity.get(ancestor_identity) else {
                continue;
            };
            let ancestor = &destinations[ancestor_index];
            if !ancestor.is_directory {
                return Err(file_error_with_rejection_reason(
                    &destination.relative_path,
                    format!(
                        "Output destination '{}' resolves below file '{}'. Only an explicit directory output may contain child destinations.",
                        portable_path_text(&destination.relative_path),
                        portable_path_text(&ancestor.relative_path)
                    ),
                    OutputRejectionReason::FileAncestorConflict,
                ));
            }
        }
    }

    Ok(())
}

fn validate_existing_destination(
    destination: &Path,
    relative_path: &Path,
    expects_directory: bool,
    linked: bool,
) -> Result<bool, InfrastructureFailure> {
    let metadata = match fs::metadata(destination) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(file_error_with_rejection_reason(
                relative_path,
                format!(
                    "Existing output destination '{}' cannot be inspected safely: {error}",
                    portable_path_text(relative_path)
                ),
                OutputRejectionReason::DestinationInspectionFailed,
            ));
        }
    };

    if !linked
        && ((expects_directory && metadata.is_file()) || (!expects_directory && metadata.is_dir()))
    {
        return Ok(true);
    }
    if expects_directory && !metadata.is_dir() {
        return Err(file_error_with_rejection_reason(
            relative_path,
            format!(
                "Directory output destination '{}' already exists as a non-directory path.",
                portable_path_text(relative_path)
            ),
            OutputRejectionReason::DirectoryDestinationExistsAsNonDirectory,
        ));
    }
    if !expects_directory && !metadata.is_file() {
        return Err(file_error_with_rejection_reason(
            relative_path,
            format!(
                "File output destination '{}' already exists as a non-regular path.",
                portable_path_text(relative_path)
            ),
            OutputRejectionReason::FileDestinationExistsAsNonFile,
        ));
    }
    if metadata.is_file() {
        let has_multiple_hard_links = inspect_hard_link_count(destination, &metadata).map_err(
            |error| {
                file_error_with_rejection_reason(
                    relative_path,
                    format!(
                        "Existing output destination '{}' cannot be inspected safely for hard-link aliases: {error}",
                        portable_path_text(relative_path)
                    ),
                    OutputRejectionReason::DestinationInspectionFailed,
                )
            },
        )?;
        if has_multiple_hard_links {
            return Err(file_error_with_rejection_reason(
                relative_path,
                format!(
                    "Output destination '{}' is hard-linked to another filesystem path and cannot be overwritten safely.",
                    portable_path_text(relative_path)
                ),
                OutputRejectionReason::HardLinkedDestination,
            ));
        }
    }

    Ok(false)
}

// Windows inspection can fail, and unsupported targets report inability, so retain `Result`.
pub(super) fn inspect_hard_link_count(
    path: &Path,
    metadata: &fs::Metadata,
) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let _ = path;
        Ok(metadata.nlink() > 1)
    }

    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };

        let _ = metadata;
        let file = fs::File::open(path)?;
        let mut information = BY_HANDLE_FILE_INFORMATION::default();
        let succeeded =
            unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) };
        if succeeded == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(information.nNumberOfLinks > 1)
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        let _ = metadata;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "hard-link identity inspection is unsupported on this target",
        ))
    }
}

/// What one prepared destination did on disk.
///
/// WHAT: the emission result for a single output destination.
/// WHY: `SkipUnchanged` mode is only observable through the writer. Inferring it from filesystem
/// timestamps depends on the filesystem's timestamp resolution, so a rewrite can look identical
/// to a skip. The writer already knows which branch it took, so it reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputWriteOutcome {
    /// Content was written to the destination.
    Written,
    /// `SkipUnchanged` found identical existing content and left the file untouched.
    SkippedUnchanged,
    /// An explicit directory destination exists after emission.
    DirectoryCreated,
}

/// What one authored output path did on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OutputDestinationOutcome {
    /// The output-root-relative path the build authored for this artifact.
    pub(crate) relative_path: PathBuf,
    pub(crate) outcome: OutputWriteOutcome,
}

/// The emission result for every prepared destination, in preparation order.
///
/// Destinations are named by their authored relative path rather than the canonical filesystem
/// destination, because the relative path is the identity the caller chose and the canonical one
/// resolves symlinks the caller never wrote.
///
/// Recoverable cleanup warnings remain plain data for the successful host-side presentation path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OutputWriteSummary {
    destinations: Vec<OutputDestinationOutcome>,
    warning_messages: Vec<String>,
}

impl OutputWriteSummary {
    /// The outcome recorded for one output-root-relative output path.
    ///
    /// Lookup uses the canonical output-path identity, so a caller finds the destination the
    /// writer would have collided with, not a different spelling of the same path.
    #[cfg(test)]
    pub(crate) fn outcome_for(&self, relative_path: &Path) -> Option<OutputWriteOutcome> {
        let identity = output_path_identity(relative_path).ok()?;
        self.destinations
            .iter()
            .find(|destination| {
                output_path_identity(&destination.relative_path)
                    .is_ok_and(|candidate| candidate == identity)
            })
            .map(|destination| destination.outcome)
    }

    /// How many destinations this write actually created on disk.
    ///
    /// Skipped-unchanged destinations are already correct on disk but were not emitted by this
    /// write, so they are not counted.
    #[cfg(test)]
    pub(crate) fn emitted_count(&self) -> usize {
        self.emitted().count()
    }

    /// The authored output-root-relative paths this write created on disk, in preparation order.
    ///
    /// Skipped-unchanged destinations are omitted for the same reason they are not counted.
    pub(crate) fn emitted_paths(&self) -> Vec<PathBuf> {
        self.emitted()
            .map(|destination| destination.relative_path.clone())
            .collect()
    }

    fn emitted(&self) -> impl Iterator<Item = &OutputDestinationOutcome> {
        self.destinations.iter().filter(|destination| {
            matches!(
                destination.outcome,
                OutputWriteOutcome::Written | OutputWriteOutcome::DirectoryCreated
            )
        })
    }

    /// Append non-fatal output cleanup messages produced after artifact emission.
    pub(crate) fn append_warning_messages(&mut self, warning_messages: Vec<String>) {
        self.warning_messages.extend(warning_messages);
    }

    pub(crate) fn into_warning_messages(self) -> Vec<String> {
        self.warning_messages
    }

    /// Every destination this write considered, in preparation order.
    #[cfg(test)]
    pub(crate) fn destinations(&self) -> &[OutputDestinationOutcome] {
        &self.destinations
    }
}

impl PreparedOutputWrite {
    pub(super) fn blockers(&self) -> impl Iterator<Item = (&Path, &Path)> {
        self.destinations.iter().filter_map(|destination| {
            Some((
                destination.blocker.as_deref()?,
                destination.relative_path.as_path(),
            ))
        })
    }

    /// Stale holds and undo use the original name. The new manifest needs
    /// the spelling after the same shallow-first moves as live entries.
    pub(super) fn retain_path(&mut self, mut path: PathBuf) {
        for rename in &self.planned_case_renames {
            let from = rename
                .from
                .strip_prefix(&self.canonical_output_root)
                .expect("planned within root");
            if let Ok(suffix) = path.strip_prefix(from) {
                let to = rename
                    .to
                    .strip_prefix(&self.canonical_output_root)
                    .expect("planned within root");
                path = to.join(suffix);
            }
        }
        self.managed_artifact_paths.insert(path);
    }

    /// Complete placement and owner checks before resolving deferred bytes.
    /// No staged handle remains open when the first live rename starts.
    pub(super) fn stage(
        &mut self,
        project: &mut Project,
        publication: &mut Publication<'_>,
        mode: WriteMode,
    ) -> Result<OutputWriteSummary, InfrastructureFailure> {
        #[cfg(any(windows, target_os = "macos"))]
        for path in std::iter::once(&self.canonical_output_root).chain(
            self.destinations
                .iter()
                .filter(|entry| entry.is_directory)
                .map(|entry| &entry.destination),
        ) {
            super::platform::check_directory(path).map_err(|error| {
                file_error_with_rejection_reason(
                    path,
                    format!("Cannot prepare output directory: {error}"),
                    OutputRejectionReason::DirectoryCreationFailed,
                )
            })?;
        }
        for rename in &self.planned_case_renames {
            publication.check_endpoint(&rename.to)?;
        }
        let mut destinations = Vec::with_capacity(self.destinations.len());
        for destination in &mut self.destinations {
            let bytes: Option<&[u8]> = match destination.kind {
                PreparedDestinationKind::DeferredResource(index) => {
                    let source = project.deferred_resources[index].source_id;
                    Some(project.resource_inputs.read_source(source)?)
                }
                PreparedDestinationKind::OutputFile(index) => {
                    match project.output_files[index].file_kind() {
                        FileKind::NotBuilt => continue,
                        FileKind::Directory => None,
                        FileKind::Js(content) | FileKind::Html(content) => Some(content.as_bytes()),
                        FileKind::Wasm(bytes) | FileKind::Bytes(bytes) => Some(bytes.as_slice()),
                    }
                }
            };
            let outcome = if let Some(bytes) = bytes {
                destination.staged = if destination.blocker.is_some() {
                    Some(publication.stage_after_retirement(&destination.destination, bytes)?)
                } else {
                    publication.stage(&destination.destination, bytes, mode)?
                };
                if destination.staged.is_some() {
                    OutputWriteOutcome::Written
                } else {
                    OutputWriteOutcome::SkippedUnchanged
                }
            } else {
                OutputWriteOutcome::DirectoryCreated
            };
            destinations.push(OutputDestinationOutcome {
                relative_path: destination.relative_path.clone(),
                outcome,
            });
        }
        Ok(OutputWriteSummary {
            destinations,
            warning_messages: Vec::new(),
        })
    }

    pub(super) fn apply(
        &mut self,
        publication: &mut Publication<'_>,
    ) -> Result<(), InfrastructureFailure> {
        publication.create_directory(&self.canonical_output_root)?;
        for rename in &self.planned_case_renames {
            publication
                .rename(&rename.from, &rename.to)
                .map_err(|error| {
                    file_error_with_rejection_reason(
                        &rename.to,
                        format!(
                            "Failed to rename output path '{}' to '{}': {error}",
                            portable_path_text(&rename.from),
                            portable_path_text(&rename.to)
                        ),
                        OutputRejectionReason::DestinationRenameFailed,
                    )
                })?;
        }
        for destination in &mut self.destinations {
            if destination.is_directory {
                publication.create_directory(&destination.destination)?;
            } else if let Some(file) = destination.staged.take() {
                let parent = destination
                    .destination
                    .parent()
                    .expect("validated nonempty relative destination");
                publication.create_directory(parent)?;
                publication.install(&destination.destination, file)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests/writer_tests.rs"]
mod tests;
