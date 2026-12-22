//! Conservative manifest-backed cleanup for build outputs.
//!
//! WHAT: owns manifest parsing, ownership recovery, persistence, output-root safety validation,
//! and stale artifact removal.
//! WHY: build orchestration should stay focused on compilation and file emission while manifest
//! lifecycle and cleanup remain isolated behind one safety-first module.

use crate::build_system::build_profile::BuildProfile;
use crate::build_system::output::{BuilderIdentity, CleanupPolicy, OutputOwner};
use crate::build_system::utils::{
    file_error, file_error_with_rejection_reason, should_skip_unchanged_write,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, InvalidConfigReason, InvalidOutputFolderReason, PreparedFailure,
};
use crate::compiler_frontend::source::SourceSpan;
#[cfg(windows)]
use crate::compiler_frontend::utilities::basic::normalize_windows_verbatim_path;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;

use std::collections::{BTreeSet, HashMap, HashSet};
#[cfg(windows)]
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::WriteMode;
use super::output_path::{
    canonicalize_output_path, is_lossless_portable_relative_path, normalize_relative_path,
    output_path_identity, parse_native_relative_path, path_starts_with_component_identity,
    relative_path_contains_symlink_component,
};
use super::policy::{join_extensions_csv, normalize_managed_extension};
use super::writer::OutputRejectionReason;

/// Manifest file written to the output root to track which managed build artifacts exist.
pub(crate) const BUILD_MANIFEST_FILENAME: &str = ".moth_manifest";
const BUILD_MANIFEST_HEADER_V4: &str = "# moth-manifest v4";
const BUILD_MANIFEST_HEADER_V3: &str = "# moth-manifest v3";
const BUILD_MANIFEST_HEADER_PREFIX: &str = "# moth-manifest ";
const BUILD_MANIFEST_BUILDER_PREFIX: &str = "# builder: ";
const BUILD_MANIFEST_PROFILE_PREFIX: &str = "# profile: ";
const BUILD_MANIFEST_MANAGED_EXTENSIONS_PREFIX: &str = "# managed_extensions: ";

fn build_profile_manifest_name(profile: BuildProfile) -> &'static str {
    match profile {
        BuildProfile::Dev => "dev",
        BuildProfile::Release => "release",
    }
}

fn build_profile_from_manifest_name(raw_value: &str) -> Option<BuildProfile> {
    match raw_value.trim() {
        "dev" => Some(BuildProfile::Dev),
        "release" => Some(BuildProfile::Release),
        _ => None,
    }
}

// -------------------------
//  Manifest Load Types
// -------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreparedOutputCleanup {
    manifest_read_result: Option<ManifestReadResult>,
}

impl PreparedOutputCleanup {
    /// A retained path must keep its manifest entry. Reject known conflicts before emission,
    /// while allowing case-only renames when stale cleanup can remove the old regular file.
    pub(super) fn reject_retained_path_conflicts(
        &self,
        output_root: &Path,
        canonical_output_root: &Path,
        current_paths: &HashSet<PathBuf>,
    ) -> Result<(), InfrastructureFailure> {
        let Some(ManifestReadResult::Valid(manifest)) = &self.manifest_read_result else {
            return Ok(());
        };
        let mut stale_paths = manifest
            .paths
            .iter()
            .filter(|path| !current_paths.contains(*path))
            .peekable();
        if current_paths.is_empty() || stale_paths.peek().is_none() {
            return Ok(());
        }

        let current_by_identity: HashMap<_, _> = current_paths
            .iter()
            .map(|path| {
                let identity = output_path_identity(path)
                    .expect("the writer validated every managed output path");
                (identity, path)
            })
            .collect();
        for stale_path in stale_paths {
            let identity = output_path_identity(stale_path)
                .expect("the reader validated every path in a valid manifest");
            let Some(current_path) = current_by_identity.get(&identity) else {
                continue;
            };
            let stale = inspect_stale_artifact(
                output_root,
                canonical_output_root,
                current_paths,
                stale_path,
            );
            if let StaleArtifact::Retained(retained_path) = stale {
                return Err(file_error_with_rejection_reason(
                    &output_root.join(current_path),
                    format!(
                        "Managed output '{}' conflicts with stale manifest path '{}', which must be retained.",
                        portable_path_text(current_path),
                        portable_path_text(&retained_path)
                    ),
                    OutputRejectionReason::RetainedManifestPathConflict,
                ));
            }
        }
        Ok(())
    }
}

pub(crate) struct OutputCleanupFinalization<'a> {
    pub(crate) output_root: &'a Path,
    pub(crate) manifest_destination: &'a Path,
    pub(crate) current_managed_artifact_paths: &'a HashSet<PathBuf>,
    pub(crate) current_explicit_directory_paths: &'a HashSet<PathBuf>,
    pub(crate) owner: &'a OutputOwner,
    pub(crate) cleanup_policy: &'a CleanupPolicy,
    pub(crate) write_mode: WriteMode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ManifestReadResult {
    Uninitialised,
    Recoverable {
        reason: ManifestRecoveryReason,
    },
    RecoverableWithOwner {
        reason: ManifestRecoveryReason,
        owner: OutputOwner,
    },
    ForeignOwner {
        reason: ManifestRecoveryReason,
        builder: String,
        profile: String,
    },
    Valid(BuildManifest),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BuildManifest {
    pub(crate) owner: OutputOwner,
    pub(crate) managed_extensions: BTreeSet<String>,
    pub(crate) paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ManifestRecoveryReason {
    Missing,
    Unreadable,
    UnsupportedVersion,
    InvalidMetadata,
    ManagedExtensionsMismatch {
        manifest_extensions: BTreeSet<String>,
        active_extensions: BTreeSet<String>,
    },
}

impl ManifestRecoveryReason {
    fn describe(&self) -> String {
        match self {
            Self::Missing => String::from("build manifest is missing"),
            Self::Unreadable => String::from("build manifest is unreadable"),
            Self::UnsupportedVersion => String::from("build manifest version is unsupported"),
            Self::InvalidMetadata => String::from("build manifest metadata is invalid"),

            Self::ManagedExtensionsMismatch {
                manifest_extensions,
                active_extensions,
            } => format!(
                "build manifest managed extensions {} do not match active extensions {}",
                describe_extension_set(manifest_extensions),
                describe_extension_set(active_extensions)
            ),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ManifestCleanupReport {
    pub(crate) removed_paths: Vec<PathBuf>,
    pub(crate) retained_paths: Vec<PathBuf>,
    pub(crate) ignored_paths: Vec<PathBuf>,
    pub(crate) warning_messages: Vec<String>,
}

// -------------------------
//  Core Cleanup Workflow
// -------------------------

/// Prepare cleanup state before outputs are written.
///
/// WHAT: validates the output root and loads the previous manifest when cleanup is enabled.
/// WHY: cleanup decisions must be based on the pre-write state and never run on unsafe roots.
pub(crate) fn prepare_output_cleanup(
    output_root: &Path,
    project_root: Option<&Path>,
    directory_output: bool,
    owner: &OutputOwner,
    setting_span: Option<SourceSpan>,
    cleanup_policy: &CleanupPolicy,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<PreparedOutputCleanup, PreparedFailure> {
    if let Some(project_root) = project_root {
        if directory_output {
            validate_directory_output_root_safety(output_root, project_root)?;
        } else {
            validate_single_file_output_root_safety(output_root, project_root)?;
        }
    }
    let manifest_read_result = if project_root.is_some() {
        let manifest_read_result = read_build_manifest(output_root, &owner.builder, cleanup_policy);
        let existing_owner = match &manifest_read_result {
            ManifestReadResult::Valid(manifest) => Some((
                manifest.owner.builder.as_str(),
                build_profile_manifest_name(manifest.owner.profile),
            )),
            ManifestReadResult::RecoverableWithOwner { owner, .. } => Some((
                owner.builder.as_str(),
                build_profile_manifest_name(owner.profile),
            )),
            ManifestReadResult::ForeignOwner {
                builder, profile, ..
            } => {
                return Err(manifest_owner_conflict_failure(
                    output_root,
                    builder,
                    profile,
                    owner,
                    setting_span,
                    diagnostic_strings,
                ));
            }
            ManifestReadResult::Uninitialised | ManifestReadResult::Recoverable { .. } => None,
        };
        if let Some((existing_builder, existing_profile)) = existing_owner
            && (existing_builder != owner.builder.as_str()
                || existing_profile != build_profile_manifest_name(owner.profile))
        {
            return Err(manifest_owner_conflict_failure(
                output_root,
                existing_builder,
                existing_profile,
                owner,
                setting_span,
                diagnostic_strings,
            ));
        }
        Some(manifest_read_result)
    } else {
        None
    };

    Ok(PreparedOutputCleanup {
        manifest_read_result,
    })
}

/// Finalize cleanup after outputs are written.
///
/// WHAT: removes stale managed artifacts tracked by a valid manifest and writes the new manifest.
/// WHY: cleanup must compare the previous manifest against the outputs that were actually emitted
/// without inferring ownership from legacy route shapes or unsupported manifest formats.
pub(crate) fn finalize_output_cleanup(
    cleanup_state: &PreparedOutputCleanup,
    finalization: &OutputCleanupFinalization<'_>,
) -> Result<Vec<String>, InfrastructureFailure> {
    let Some(manifest_read_result) = cleanup_state.manifest_read_result.as_ref() else {
        return Ok(Vec::new());
    };

    let mut manifest_paths_to_write = finalization.current_managed_artifact_paths.clone();
    let mut warning_messages = Vec::new();
    match manifest_read_result {
        ManifestReadResult::Uninitialised => {}
        ManifestReadResult::Valid(manifest) => {
            let cleanup_report = remove_manifest_tracked_stale_artifacts(
                finalization.output_root,
                finalization.current_managed_artifact_paths,
                finalization.current_explicit_directory_paths,
                &manifest.paths,
            );
            manifest_paths_to_write.extend(cleanup_report.retained_paths);
            warning_messages.extend(cleanup_report.warning_messages);
        }

        ManifestReadResult::Recoverable { reason }
        | ManifestReadResult::RecoverableWithOwner { reason, .. } => {
            warning_messages.push(recoverable_manifest_warning(reason));
        }
        ManifestReadResult::ForeignOwner { .. } => {
            crate::compiler_bug!(
                CompilerStage::Output,
                "foreign manifest owners fail during cleanup preparation"
            )
        }
    }

    write_build_manifest(
        finalization.manifest_destination,
        &manifest_paths_to_write,
        finalization.owner,
        finalization.cleanup_policy,
        finalization.write_mode,
    )?;

    Ok(warning_messages)
}

// -------------------------
//  Safety Validation
// -------------------------

/// Validate an output path before writing or deleting under the output root.
pub(crate) fn validate_relative_output_path(
    relative_output_path: &Path,
) -> Result<PathBuf, InfrastructureFailure> {
    if relative_output_path
        .to_str()
        .is_some_and(|path| path.contains(['\r', '\n']))
    {
        return Err(file_error_with_rejection_reason(
            relative_output_path,
            "Output paths cannot contain line-break characters.",
            super::writer::OutputRejectionReason::InvalidRelativeOutputPath,
        ));
    }

    super::output_path::normalize_relative_path(relative_output_path).map_err(|reason| {
        let message = match reason {
            InvalidOutputFolderReason::Empty => "Output path cannot be empty for built artifacts.",
            InvalidOutputFolderReason::NonUtf8 => {
                "Output path must use valid UTF-8 portable path components."
            }
            InvalidOutputFolderReason::AbsolutePath => {
                "Output path must be relative, not absolute."
            }
            InvalidOutputFolderReason::ParentDirectorySegment => {
                "Output path cannot contain '..' traversal components."
            }
            InvalidOutputFolderReason::CurrentDirectory
            | InvalidOutputFolderReason::InvalidPathComponent
            | InvalidOutputFolderReason::RootOrPrefix
            | InvalidOutputFolderReason::VisibleDirectoryOutputPath
            | InvalidOutputFolderReason::ResolvesOutsideProjectRoot => {
                "Output path must only contain normal portable path components."
            }
        };
        file_error_with_rejection_reason(
            relative_output_path,
            message,
            super::writer::OutputRejectionReason::InvalidRelativeOutputPath,
        )
    })
}

/// Reject dangerous canonical output targets shared by every output lane.
fn reject_dangerous_output_root(
    output_root: &Path,
    canonical_root: &Path,
) -> Result<(), InfrastructureFailure> {
    if is_dangerous_system_path(canonical_root) {
        return Err(file_error_with_rejection_reason(
            output_root,
            format!(
                "Refusing to use '{}' as the build output root because it is a protected system path. \
                 Configure a project-relative output folder in @config.moth.",
                portable_path_text(output_root)
            ),
            super::writer::OutputRejectionReason::OutputRootDangerousSystemPath,
        ));
    }
    Ok(())
}

/// Validate one directory-project output root before any manifest read, write or cleanup.
///
/// WHY: stale artifact cleanup deletes files, so the output root must be inside the project and
/// hidden before any removal. Config validation applies the same rule earlier; this check keeps
/// the write boundary safe when a plan is constructed programmatically.
pub(crate) fn validate_directory_output_root_safety(
    output_root: &Path,
    project_root: &Path,
) -> Result<(), InfrastructureFailure> {
    let canonical_root = canonicalize_output_path(output_root).map_err(|_| {
        file_error_with_rejection_reason(
            output_root,
            "Build output root contains a dangling symlink component and cannot be used safely.",
            super::writer::OutputRejectionReason::OutputRootDanglingSymlink,
        )
    })?;
    reject_dangerous_output_root(output_root, &canonical_root)?;

    if let Err(reason) =
        super::policy::validate_directory_output_root_containment(output_root, project_root)
    {
        let message = match reason {
            InvalidOutputFolderReason::VisibleDirectoryOutputPath => format!(
                "Directory build output root '{}' must stay hidden from source discovery by a directory component starting with '_'.",
                portable_path_text(output_root)
            ),
            _ => format!(
                "Directory build output root '{}' must resolve strictly inside the project directory '{}'.",
                portable_path_text(output_root),
                portable_path_text(project_root)
            ),
        };
        return Err(file_error_with_rejection_reason(
            output_root,
            message,
            super::writer::OutputRejectionReason::OutputRootNotInsideProject,
        ));
    }

    Ok(())
}

/// Validate one single-file output root before any manifest read, write or cleanup.
///
/// Single-file output is not directory-project source, so it retains the adjacent-project
/// boundary chosen by the command rather than the hidden-subtree rule.
pub(crate) fn validate_single_file_output_root_safety(
    output_root: &Path,
    project_root: &Path,
) -> Result<(), InfrastructureFailure> {
    // WHAT: Canonicalize the output root, falling back to the nearest existing ancestor.
    // WHY: Symlinks or relative segments could disguise a dangerous target path.
    let canonical_root = canonicalize_output_path(output_root).map_err(|_| {
        file_error_with_rejection_reason(
            output_root,
            "Build output root contains a dangling symlink component and cannot be used safely.",
            super::writer::OutputRejectionReason::OutputRootDanglingSymlink,
        )
    })?;
    reject_dangerous_output_root(output_root, &canonical_root)?;

    // WHAT: Verify a single-file output root is near the project directory.
    // WHY: An output root in a completely unrelated location is likely a misconfiguration.
    let canonical_project = canonicalize_output_path(project_root).map_err(|_| {
        file_error_with_rejection_reason(
            project_root,
            "Project root contains a dangling symlink component and cannot validate output safety.",
            super::writer::OutputRejectionReason::OutputRootInspectionFailed,
        )
    })?;
    let project_parent = canonical_project.parent().unwrap_or(&canonical_project);

    let is_inside_project = canonical_root.starts_with(&canonical_project);
    let is_sibling_of_project = canonical_root.starts_with(project_parent);

    if !is_inside_project && !is_sibling_of_project {
        return Err(file_error_with_rejection_reason(
            output_root,
            format!(
                "Build output root '{}' is not inside or adjacent to the project directory '{}'. \
                 Stale artifact cleanup requires the output root to be near the project to prevent \
                 accidental file deletion.",
                portable_path_text(output_root),
                portable_path_text(project_root)
            ),
            super::writer::OutputRejectionReason::OutputRootNotAdjacentToProject,
        ));
    }

    Ok(())
}

// -------------------------
//  Manifest Persistence
// -------------------------

/// Read the build manifest and retain any owner its metadata identifies.
///
/// Missing or unreadable manifests without an identifiable foreign builder enter recoverable
/// state. In v4, incomplete profile metadata may recover ownerless only for the active builder.
/// Path records are revalidated individually so corrupt entries cannot broaden cleanup.
///
/// v4 manifests carry builder identity, profile and managed extensions. v3 manifests lack profile
/// identity, so their declared builder recovers without stale cleanup only when it matches the
/// active builder.
pub(crate) fn read_build_manifest(
    output_root: &Path,
    active_builder: &BuilderIdentity,
    active_policy: &CleanupPolicy,
) -> ManifestReadResult {
    let manifest_path = output_root.join(BUILD_MANIFEST_FILENAME);
    let content = match fs::read(&manifest_path) {
        Ok(content) => content,

        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return if output_root.exists()
                && fs::read_dir(output_root).is_ok_and(|mut entries| entries.next().is_some())
            {
                ManifestReadResult::Recoverable {
                    reason: ManifestRecoveryReason::Missing,
                }
            } else {
                ManifestReadResult::Uninitialised
            };
        }

        Err(_) => {
            return ManifestReadResult::Recoverable {
                reason: ManifestRecoveryReason::Unreadable,
            };
        }
    };

    let mut manifest_lines = content
        .split(|byte| *byte == b'\n')
        .map(|line| std::str::from_utf8(line).map_err(|_| ()));

    let Some(first_line) = manifest_lines.next() else {
        return invalid_manifest_metadata();
    };
    let Ok(first_line) = first_line else {
        return ManifestReadResult::Recoverable {
            reason: ManifestRecoveryReason::Unreadable,
        };
    };
    let first_line = first_line.trim();

    if !first_line.starts_with('#') {
        return ManifestReadResult::Recoverable {
            reason: ManifestRecoveryReason::UnsupportedVersion,
        };
    }

    if first_line == BUILD_MANIFEST_HEADER_V4 {
        return read_v4_build_manifest(manifest_lines, active_builder, active_policy);
    }

    if first_line == BUILD_MANIFEST_HEADER_V3 {
        return read_v3_build_manifest(manifest_lines, active_builder);
    }

    let reason = if first_line.starts_with(BUILD_MANIFEST_HEADER_PREFIX) {
        ManifestRecoveryReason::UnsupportedVersion
    } else {
        ManifestRecoveryReason::InvalidMetadata
    };
    ManifestReadResult::Recoverable { reason }
}

/// Write the build manifest listing all current managed artifact paths.
///
/// The v4 manifest records builder identity, build profile and managed extensions so
/// cleanup can reject mismatched builder, profile or extension ownership safely.
pub(crate) fn write_build_manifest(
    manifest_destination: &Path,
    current_paths: &HashSet<PathBuf>,
    owner: &OutputOwner,
    cleanup_policy: &CleanupPolicy,
    write_mode: WriteMode,
) -> Result<(), InfrastructureFailure> {
    // Serialize each managed path through the same parser the reader and writer use, so the
    // manifest always holds the validated `/`-joined spelling rather than host text.
    let mut sorted_paths = Vec::with_capacity(current_paths.len());
    for path in current_paths {
        let Ok(portable) = parse_native_relative_path(path) else {
            // WHAT: name the rejected native path through its Debug spelling.
            // WHY: portable display text would rewrite a Unix literal `\` to `/`, so the message
            // would identify a different, valid output path instead of the rejected one.
            return Err(file_error(
                path,
                format!(
                    "Managed output path {path:?} cannot be represented safely in the build manifest."
                ),
            ));
        };
        sorted_paths.push((portable.portable_spelling(), portable.identity()));
    }
    sorted_paths.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));

    // Cleanup can retain a regular file if removal fails. Validate the actual path set before
    // replacing the previous manifest, so even that failure cannot invalidate ownership records.
    let mut path_identities = HashMap::with_capacity(sorted_paths.len());
    for (path, identity) in &sorted_paths {
        if let Some(previous) = path_identities.insert(identity, path) {
            return Err(file_error_with_rejection_reason(
                manifest_destination,
                format!(
                    "Build manifest paths '{previous}' and '{path}' share a portable output identity."
                ),
                OutputRejectionReason::ManifestPathConflict,
            ));
        }
    }

    let mut manifest_lines = vec![
        String::from(BUILD_MANIFEST_HEADER_V4),
        format!("{BUILD_MANIFEST_BUILDER_PREFIX}{}", owner.builder.as_str()),
        format!(
            "{BUILD_MANIFEST_PROFILE_PREFIX}{}",
            build_profile_manifest_name(owner.profile)
        ),
        format!(
            "{BUILD_MANIFEST_MANAGED_EXTENSIONS_PREFIX}{}",
            cleanup_policy.manifest_extensions_csv()
        ),
    ];
    manifest_lines.extend(sorted_paths.into_iter().map(|(path, _)| path));

    let content = manifest_lines.join("\n");
    if should_skip_unchanged_write(manifest_destination, content.as_bytes(), write_mode) {
        return Ok(());
    }

    fs::write(manifest_destination, content).map_err(|error| {
        file_error(
            manifest_destination,
            format!(
                "Failed to write build manifest '{}': {error}",
                portable_path_text(manifest_destination)
            ),
        )
    })
}

// -------------------------
//  Stale Removal Logic
// -------------------------

enum StaleArtifact {
    CurrentOrMissing,
    Ignored,
    Retained(PathBuf),
    Removable {
        relative_path: PathBuf,
        absolute_path: PathBuf,
    },
}

/// Use the same stale path safety checks in preflight and cleanup, before deciding whether a
/// path can still require ownership in the next manifest.
fn inspect_stale_artifact(
    output_root: &Path,
    canonical_output_root: &Path,
    current_paths: &HashSet<PathBuf>,
    stale_path: &Path,
) -> StaleArtifact {
    if current_paths.contains(stale_path) {
        return StaleArtifact::CurrentOrMissing;
    }

    // Revalidate each manifest entry before deletion as defence against corrupted manifests.
    if !is_lossless_portable_relative_path(stale_path) {
        return StaleArtifact::Ignored;
    }
    let Ok(relative_path) = normalize_relative_path(stale_path) else {
        return StaleArtifact::Ignored;
    };
    if path_starts_with_component_identity(&relative_path, Path::new(BUILD_MANIFEST_FILENAME)) {
        return StaleArtifact::Ignored;
    }
    if current_paths.contains(&relative_path) {
        return StaleArtifact::CurrentOrMissing;
    }

    let absolute_path = output_root.join(&relative_path);
    let Ok(canonical_target) = canonicalize_output_path(&absolute_path) else {
        return StaleArtifact::Ignored;
    };
    let Ok(canonical_relative) = canonical_target.strip_prefix(canonical_output_root) else {
        return StaleArtifact::Ignored;
    };
    if current_paths.contains(canonical_relative) {
        return StaleArtifact::CurrentOrMissing;
    }

    // A tracked symlink may have moved since emission. The stale record cannot authorize
    // deleting a different target reached through that spelling.
    if !matches!(
        relative_path_contains_symlink_component(output_root, &relative_path),
        Ok(false)
    ) {
        return StaleArtifact::Ignored;
    }

    let Ok(metadata) = fs::symlink_metadata(&absolute_path) else {
        return StaleArtifact::CurrentOrMissing;
    };
    if !metadata.file_type().is_file() {
        return StaleArtifact::Retained(relative_path);
    }
    StaleArtifact::Removable {
        relative_path,
        absolute_path,
    }
}

/// Remove stale managed files tracked by the previous manifest.
///
/// WHAT: deletes stale manifest-tracked files after revalidating each relative path for safety.
/// WHY: v4 manifests are the supported ownership contract, so stale removal trusts the manifest's
/// emitted-path list instead of trying to infer ownership from extensions or route shapes.
pub(crate) fn remove_manifest_tracked_stale_artifacts(
    output_root: &Path,
    current_managed_artifact_paths: &HashSet<PathBuf>,
    current_explicit_directory_paths: &HashSet<PathBuf>,
    previous_manifest_paths: &[PathBuf],
) -> ManifestCleanupReport {
    let mut report = ManifestCleanupReport::default();
    let Ok(canonical_output_root) = canonicalize_output_path(output_root) else {
        return report;
    };

    for stale_path in previous_manifest_paths {
        let (relative_path, absolute_path) = match inspect_stale_artifact(
            output_root,
            &canonical_output_root,
            current_managed_artifact_paths,
            stale_path,
        ) {
            StaleArtifact::Removable {
                relative_path,
                absolute_path,
            } => (relative_path, absolute_path),
            StaleArtifact::CurrentOrMissing => continue,
            StaleArtifact::Ignored => {
                report.ignored_paths.push(stale_path.clone());
                continue;
            }
            StaleArtifact::Retained(relative_path) => {
                report.retained_paths.push(relative_path);
                continue;
            }
        };

        if let Err(error) = fs::remove_file(&absolute_path) {
            report.warning_messages.push(format!(
                "Warning: failed to remove stale artifact '{}': {error}",
                portable_path_text(&absolute_path)
            ));
            report.retained_paths.push(relative_path);
            continue;
        }

        remove_empty_parent_dirs(
            output_root,
            &absolute_path,
            current_explicit_directory_paths,
        );
        report.removed_paths.push(relative_path);
    }

    report
}

// -------------------------
//  Internal Helpers
// -------------------------

fn parse_manifest_paths<'a, I>(lines: I) -> Result<Vec<PathBuf>, ()>
where
    I: IntoIterator<Item = Result<&'a str, ()>>,
{
    let mut paths = Vec::new();
    let mut path_identities = HashSet::new();
    for line in lines {
        let Ok(line) = line else {
            continue;
        };
        if line.is_empty() || line.contains(['\r', '\n']) {
            continue;
        }
        let path = PathBuf::from(line);
        if !is_lossless_portable_relative_path(&path) {
            continue;
        }
        let Ok(identity) = output_path_identity(&path) else {
            continue;
        };
        if let Ok(normalized_path) = super::output_path::normalize_relative_path(&path)
            && !path_starts_with_component_identity(
                &normalized_path,
                Path::new(BUILD_MANIFEST_FILENAME),
            )
        {
            if !path_identities.insert(identity) {
                return Err(());
            }
            paths.push(normalized_path);
        }
    }
    Ok(paths)
}

fn read_v4_build_manifest<'a, I>(
    mut manifest_lines: I,
    active_builder: &BuilderIdentity,
    active_policy: &CleanupPolicy,
) -> ManifestReadResult
where
    I: Iterator<Item = Result<&'a str, ()>>,
{
    // 1. Parse builder kind.
    let Some(builder_line) = manifest_lines.next() else {
        return invalid_manifest_metadata();
    };
    let Ok(builder_line) = builder_line else {
        return ManifestReadResult::Recoverable {
            reason: ManifestRecoveryReason::Unreadable,
        };
    };
    let builder_line = builder_line.trim_end_matches('\r');
    let Some(raw_builder_kind) = builder_line.strip_prefix(BUILD_MANIFEST_BUILDER_PREFIX) else {
        return invalid_manifest_metadata();
    };
    let manifest_builder_kind = BuilderIdentity::new(raw_builder_kind.trim());

    // 2. Parse build profile.
    let Some(profile_line) = manifest_lines.next() else {
        return manifest_owner_metadata_result(
            manifest_builder_kind.as_ref() == Some(active_builder),
            ManifestRecoveryReason::InvalidMetadata,
            raw_builder_kind,
            "<missing>",
        );
    };
    let Ok(profile_line) = profile_line else {
        return manifest_owner_metadata_result(
            manifest_builder_kind.as_ref() == Some(active_builder),
            ManifestRecoveryReason::Unreadable,
            raw_builder_kind,
            "<unreadable>",
        );
    };
    let profile_line = profile_line.trim_end_matches('\r');
    let Some(raw_profile) = profile_line.strip_prefix(BUILD_MANIFEST_PROFILE_PREFIX) else {
        return manifest_owner_metadata_result(
            manifest_builder_kind.as_ref() == Some(active_builder),
            ManifestRecoveryReason::InvalidMetadata,
            raw_builder_kind,
            "<invalid>",
        );
    };
    let manifest_profile = build_profile_from_manifest_name(raw_profile);

    if manifest_builder_kind.is_none() || manifest_profile.is_none() {
        return ManifestReadResult::ForeignOwner {
            reason: ManifestRecoveryReason::InvalidMetadata,
            builder: raw_builder_kind.trim().to_owned(),
            profile: raw_profile.trim().to_owned(),
        };
    }

    let owner = OutputOwner {
        builder: manifest_builder_kind.expect("foreign builder was handled above"),
        profile: manifest_profile.expect("foreign profile was handled above"),
    };

    // 3. Parse managed extensions (normalized so order, leading dot and ASCII case do not matter).
    let Some(managed_extensions_line) = manifest_lines.next() else {
        return invalid_manifest_metadata_with_owner(owner);
    };
    let Ok(managed_extensions_line) = managed_extensions_line else {
        return invalid_manifest_metadata_with_owner(owner);
    };
    let managed_extensions_line = managed_extensions_line.trim_end_matches('\r');
    let Some(raw_managed_extensions) =
        managed_extensions_line.strip_prefix(BUILD_MANIFEST_MANAGED_EXTENSIONS_PREFIX)
    else {
        return invalid_manifest_metadata_with_owner(owner);
    };
    let Some(manifest_managed_extensions) =
        parse_manifest_managed_extensions(raw_managed_extensions)
    else {
        return invalid_manifest_metadata_with_owner(owner);
    };

    // Require exact managed-extension ownership. Any set difference enters recoverable mode
    //    so stale files are preserved instead of being deleted under a mismatched ownership set.
    if manifest_managed_extensions != active_policy.managed_extensions {
        return ManifestReadResult::RecoverableWithOwner {
            reason: ManifestRecoveryReason::ManagedExtensionsMismatch {
                manifest_extensions: manifest_managed_extensions,
                active_extensions: active_policy.managed_extensions.clone(),
            },
            owner,
        };
    }

    let paths = match parse_manifest_paths(manifest_lines) {
        Ok(paths) => paths,
        Err(()) => return invalid_manifest_metadata_with_owner(owner),
    };

    ManifestReadResult::Valid(BuildManifest {
        owner,
        managed_extensions: active_policy.managed_extensions.clone(),
        paths,
    })
}

/// Parses the v3 builder identity while preserving recovery for its active builder.
///
/// v3 records no profile, so another declared builder remains foreign and cannot be adopted.
fn read_v3_build_manifest<'a, I>(
    mut manifest_lines: I,
    active_builder: &BuilderIdentity,
) -> ManifestReadResult
where
    I: Iterator<Item = Result<&'a str, ()>>,
{
    let Some(builder_line) = manifest_lines.next() else {
        return ManifestReadResult::Recoverable {
            reason: ManifestRecoveryReason::UnsupportedVersion,
        };
    };
    let Ok(builder_line) = builder_line else {
        return ManifestReadResult::Recoverable {
            reason: ManifestRecoveryReason::Unreadable,
        };
    };
    let builder_line = builder_line.trim_end_matches('\r');
    let Some(raw_builder) = builder_line.strip_prefix(BUILD_MANIFEST_BUILDER_PREFIX) else {
        return ManifestReadResult::Recoverable {
            reason: ManifestRecoveryReason::UnsupportedVersion,
        };
    };
    let builder = raw_builder.trim();
    if builder == active_builder.as_str() {
        return ManifestReadResult::Recoverable {
            reason: ManifestRecoveryReason::UnsupportedVersion,
        };
    }

    ManifestReadResult::ForeignOwner {
        reason: ManifestRecoveryReason::UnsupportedVersion,
        builder: builder.to_owned(),
        profile: String::from("<missing>"),
    }
}

fn invalid_manifest_metadata() -> ManifestReadResult {
    ManifestReadResult::Recoverable {
        reason: ManifestRecoveryReason::InvalidMetadata,
    }
}

fn invalid_manifest_metadata_with_owner(owner: OutputOwner) -> ManifestReadResult {
    ManifestReadResult::RecoverableWithOwner {
        reason: ManifestRecoveryReason::InvalidMetadata,
        owner,
    }
}

/// Classifies a v4 manifest whose profile metadata cannot be parsed.
///
/// Only the active builder's own manifest may recover without an owner. Any other declared
/// builder keeps its foreign ownership so the active builder cannot adopt the root.
fn manifest_owner_metadata_result(
    is_active_builder: bool,
    reason: ManifestRecoveryReason,
    raw_builder: &str,
    raw_profile: &str,
) -> ManifestReadResult {
    match is_active_builder {
        true => ManifestReadResult::Recoverable { reason },
        false => ManifestReadResult::ForeignOwner {
            reason,
            builder: raw_builder.trim().to_owned(),
            profile: raw_profile.to_owned(),
        },
    }
}

fn parse_manifest_managed_extensions(raw_value: &str) -> Option<BTreeSet<String>> {
    let trimmed_value = raw_value.trim();
    if trimmed_value.is_empty() {
        return None;
    }
    if trimmed_value == super::policy::NO_MANAGED_EXTENSIONS {
        return Some(BTreeSet::new());
    }

    let mut managed_extensions = BTreeSet::new();
    for raw_extension in raw_value.split(',') {
        let trimmed_extension = raw_extension.trim();
        if trimmed_extension.is_empty() {
            return None;
        }
        managed_extensions.insert(normalize_managed_extension(trimmed_extension));
    }

    Some(managed_extensions)
}

/// Render a managed-extension set for a diagnostic description, using `(none)` for the empty set.
fn describe_extension_set(extensions: &BTreeSet<String>) -> String {
    if extensions.is_empty() {
        String::from(super::policy::NO_MANAGED_EXTENSIONS)
    } else {
        join_extensions_csv(extensions)
    }
}

fn manifest_owner_conflict_failure(
    output_root: &Path,
    existing_builder: &str,
    existing_profile: &str,
    active_owner: &OutputOwner,
    setting_span: Option<SourceSpan>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> PreparedFailure {
    let reason = InvalidConfigReason::OutputManifestOwnerConflict {
        output_root: diagnostic_strings.intern_path(output_root),
        existing_builder: diagnostic_strings.intern(existing_builder),
        existing_profile: diagnostic_strings.intern(existing_profile),
        active_builder: diagnostic_strings.intern(active_owner.builder.as_str()),
        active_profile: diagnostic_strings
            .intern(build_profile_manifest_name(active_owner.profile)),
    };
    let diagnostic = project_config::invalid_config_reason(None, reason, setting_span);
    PreparedDiagnosticBatch::capture_from_root_string_table(
        DiagnosticBag::from(diagnostic),
        diagnostic_strings.strings(),
        None,
        || None,
    )
    .map(PreparedFailure::Diagnosed)
    .unwrap_or_else(PreparedFailure::from)
}

fn recoverable_manifest_warning(reason: &ManifestRecoveryReason) -> String {
    format!(
        "Warning: full manifest-based stale cleanup was unavailable because {}. Cleanup entered recoverable mode; stale artifacts were preserved intentionally until a valid manifest is available.",
        reason.describe()
    )
}

/// Walk from a removed file's parent directory upward toward the output root, removing each
/// directory if it is empty. Stops as soon as a removal fails (directory not empty) or the
/// output root is reached.
fn remove_empty_parent_dirs(
    output_root: &Path,
    removed_file: &Path,
    current_explicit_directory_paths: &HashSet<PathBuf>,
) {
    let mut current = match removed_file.parent() {
        Some(parent) => parent.to_path_buf(),
        None => return,
    };

    let Ok(output_root_canonical) = canonicalize_output_path(output_root) else {
        return;
    };

    while current != output_root {
        let Ok(current_canonical) = canonicalize_output_path(&current) else {
            break;
        };
        if current_canonical == output_root_canonical
            || !current_canonical.starts_with(&output_root_canonical)
        {
            break;
        }

        let Ok(current_relative) = current_canonical.strip_prefix(&output_root_canonical) else {
            break;
        };
        if current_explicit_directory_paths.contains(current_relative) {
            break;
        }

        if remove_empty_dir_if_safe(&current).is_err() {
            break;
        }

        current = match current.parent() {
            Some(parent) => parent.to_path_buf(),
            None => break,
        };
    }
}

/// Check whether a path names a protected system root that must never become an output root.
///
/// WHY: cleanup removes files, so it must never operate on OS-critical directories like `/usr`
/// or their platform equivalents. Native path components are the identity here; display text,
/// lossy spellings and string containment are never safe inputs for this boundary. Only an exact
/// protected root is rejected, so descendants such as `/usr/local` stay the containment checks'
/// concern. Visible to sibling output tests so Windows share-root and case-fold handling can be
/// asserted directly, without network access or reliance on the host's stored casing.
pub(super) fn is_dangerous_system_path(path: &Path) -> bool {
    #[cfg(windows)]
    {
        let system_locations = WindowsSystemLocations::from_process_environment();
        is_dangerous_system_path_with_locations(path, &system_locations)
    }

    #[cfg(not(windows))]
    {
        is_dangerous_system_path_with_fixed_roots(path)
    }
}

/// Check a path against filesystem roots and the fixed Unix protected directories.
///
/// WHY: Unix protected roots are stable paths, so they need no runtime location input. The
/// Windows named roots follow the system drive and live in
/// `is_dangerous_system_path_with_locations`.
#[cfg(not(windows))]
fn is_dangerous_system_path_with_fixed_roots(path: &Path) -> bool {
    if is_filesystem_root(path) {
        return true;
    }

    #[cfg(unix)]
    {
        const DANGEROUS_UNIX_ROOTS: &[&str] = &[
            "/usr", "/bin", "/sbin", "/etc", "/var", "/lib", "/boot", "/sys", "/proc", "/dev",
            "/home", "/tmp", "/opt", "/root", "/run", "/snap", "/srv",
        ];

        if DANGEROUS_UNIX_ROOTS
            .iter()
            .any(|dangerous| unix_system_root_matches(path, dangerous))
        {
            return true;
        }
    }

    false
}

/// Check a path against protected Windows roots derived from runtime system locations.
///
/// WHAT: rejects filesystem and share roots plus the Windows installation directory, its
/// `System32` subdirectory and the named system directories on the system drive.
/// WHY: a Windows installation can live on any drive, so hard-coded `C:` roots leave equivalent
/// directories on the system drive unprotected. Tests inject locations because edition 2024
/// `std::env::set_var` is unsafe and process-global mutation races under parallel tests.
#[cfg(windows)]
pub(super) fn is_dangerous_system_path_with_locations(
    path: &Path,
    system_locations: &WindowsSystemLocations,
) -> bool {
    if is_filesystem_root(path) {
        return true;
    }

    // WHAT: strip the verbatim prefix that canonicalisation adds before comparing.
    // WHY: `\\?\D:\Windows` and `D:\Windows` are one Windows identity, but `Path` equality
    // distinguishes their prefix kinds. This normalisation is for comparison only; the native
    // path stays authoritative for IO and containment.
    let comparison_path = normalize_windows_verbatim_path(path);
    system_locations
        .protected_roots()
        .any(|protected_root| windows_paths_equal(&comparison_path, &protected_root))
}

/// Reject a single-component path or a path with no normal component.
///
/// WHAT: `/`, `C:\`, `\\?\C:\` and a `\\server\share` UNC root contain only a prefix and/or a
/// root separator.
/// WHY: cleanup must never treat any filesystem or share root as an output root.
fn is_filesystem_root(path: &Path) -> bool {
    let mut component_count = 0;
    let mut has_normal_component = false;
    for component in path.components() {
        component_count += 1;
        has_normal_component |= matches!(component, Component::Normal(_));
    }

    component_count < 2 || !has_normal_component
}

/// Runtime locations that place the protected Windows directories.
///
/// WHAT: captures `SystemRoot` (authoritative Windows directory) and `SystemDrive` (drive root)
/// once for one output-root validation.
/// WHY: protected directories live beside and under the operating system installation, which is
/// not always on `C:`. Injecting the captured values keeps tests deterministic without mutating
/// process-global environment state.
#[cfg(windows)]
pub(super) struct WindowsSystemLocations {
    system_root: Option<OsString>,
    system_drive: Option<OsString>,
}

#[cfg(windows)]
impl WindowsSystemLocations {
    /// Capture the runtime locations that own the protected Windows directories.
    pub(super) fn from_process_environment() -> Self {
        Self {
            system_root: std::env::var_os("SystemRoot"),
            system_drive: std::env::var_os("SystemDrive"),
        }
    }

    /// Construct locations from explicit values instead of the process environment.
    #[cfg(test)]
    pub(super) fn from_parts(system_root: Option<&str>, system_drive: Option<&str>) -> Self {
        Self {
            system_root: system_root.map(OsString::from),
            system_drive: system_drive.map(OsString::from),
        }
    }

    /// Directory roots that must never become an output root.
    ///
    /// WHAT: the Windows installation directory and its `System32` subdirectory plus
    /// `Program Files`, `Program Files (x86)` and `Users` on the system drive, unioned with the
    /// same layout spelled from `C:`.
    /// WHY: `System32` lives below the installation directory, which is usually but not always
    /// below the drive root, so it must follow `SystemRoot`. The literal `C:` roots keep the
    /// previous protection when the resolved drive differs, so a relocated installation cannot
    /// silently drop a named root. Both sets come from `protected_roots_for`, so their spellings
    /// cannot drift apart. The drive root comes from
    /// `SystemDrive` or `SystemRoot`'s disk prefix, never from `SystemRoot`'s parent directory.
    /// Every derived path is built from a rooted drive path because
    /// `PathBuf::from("D:").join("Windows")` is the drive-relative `D:Windows`.
    pub(super) fn protected_roots(&self) -> impl Iterator<Item = PathBuf> {
        let windows_directory = self
            .system_root
            .as_deref()
            .and_then(rooted_windows_directory);
        let drive_root = self
            .system_drive
            .as_deref()
            .and_then(rooted_system_drive)
            .or_else(|| windows_directory.as_deref().and_then(rooted_drive_path))
            .unwrap_or_else(|| PathBuf::from(r"C:\"));

        let windows_directory = windows_directory.unwrap_or_else(|| drive_root.join("Windows"));

        protected_roots_for(&drive_root, &windows_directory)
            .into_iter()
            .chain(protected_roots_for(
                Path::new(r"C:\"),
                Path::new(r"C:\Windows"),
            ))
    }
}

/// The protected roots that belong to one Windows installation.
///
/// WHAT: the installation directory, its `System32` subdirectory and the named system directories
/// on `drive_root`.
/// WHY: the runtime-derived roots and the literal `C:` mirror share this layout, so a protected
/// directory cannot drift between them. `System32` sits below the installation directory, which
/// can itself be a drive root. `drive_root` must already be rooted because
/// `PathBuf::from("D:").join("Windows")` is the drive-relative `D:Windows`.
#[cfg(windows)]
fn protected_roots_for(drive_root: &Path, windows_directory: &Path) -> [PathBuf; 5] {
    [
        windows_directory.to_path_buf(),
        windows_directory.join("System32"),
        drive_root.join("Program Files"),
        drive_root.join("Program Files (x86)"),
        drive_root.join("Users"),
    ]
}

/// Parse the authoritative Windows installation directory from `SystemRoot`.
///
/// WHAT: requires an ordinary rooted disk path. A bare drive root such as `D:\` is valid.
/// WHY: Windows can install at the drive root, where `System32` is `D:\System32`. Rejecting that
/// `SystemRoot` would fall back to `D:\Windows` and leave the real system directory unprotected.
/// Drive-relative `D:Windows`, UNC shares and device paths cannot name the installation directory
/// or the local disk that owns its named system directories.
#[cfg(windows)]
fn rooted_windows_directory(raw: &OsStr) -> Option<PathBuf> {
    use std::path::Prefix;

    let path = Path::new(raw);
    let mut components = path.components();
    let Component::Prefix(prefix) = components.next()? else {
        return None;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_)) {
        return None;
    }

    let mut is_rooted = false;
    for component in components {
        match component {
            Component::RootDir => is_rooted = true,
            Component::Normal(_) => {}
            Component::Prefix(_) | Component::CurDir | Component::ParentDir => return None,
        }
    }

    is_rooted.then(|| path.to_path_buf())
}

/// Parse `SystemDrive` as a rooted drive path such as `D:\`.
///
/// WHAT: accepts `D:`, `D:\` and `D:/`, and rejects relative, UNC and deeper paths.
/// WHY: derived roots must start from a path that already has a root, or joining a directory name
/// produces a drive-relative spelling that never matches the canonical output path.
#[cfg(windows)]
fn rooted_system_drive(raw: &OsStr) -> Option<PathBuf> {
    let path = Path::new(raw);
    let mut components = path.components();
    let Component::Prefix(_) = components.next()? else {
        return None;
    };

    match (components.next(), components.next()) {
        (None, None) | (Some(Component::RootDir), None) => {}
        _ => return None,
    }

    rooted_drive_path(path)
}

/// Build the rooted drive path (`D:\`) that contains an ordinary local disk path.
///
/// WHAT: accepts only `Prefix::Disk` paths; UNC, device and verbatim prefixes name no local
/// drive root.
/// WHY: `PathBuf::from("D:").join("Windows")` is drive-relative `D:Windows`, so derived roots
/// must start from a rooted path. Deriving from `SystemRoot`'s disk prefix also keeps a nested
/// installation such as `D:\OS\Windows` on drive `D:` instead of treating `D:\OS` as its root.
#[cfg(windows)]
fn rooted_drive_path(path: &Path) -> Option<PathBuf> {
    use std::path::Prefix;

    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_)) {
        return None;
    }

    let mut drive_root = PathBuf::from(prefix.as_os_str());
    drive_root.push(std::path::MAIN_SEPARATOR_STR);
    Some(drive_root)
}

/// Compare a canonical candidate against one protected Unix root in both its literal and
/// canonical spellings.
///
/// WHAT: exact native component equality, never a descendant or prefix match.
/// WHY: usr-merged Linux exposes `/bin`, `/sbin` and `/lib` as symlinks into `/usr`, so a
/// canonical candidate arrives as `/usr/bin` and would not equal the literal root. macOS has the
/// same relationship for `/etc`, `/tmp` and `/var` through `/private`. A literal match returns
/// before canonicalising that entry; an unresolvable entry cannot be the canonical candidate.
#[cfg(unix)]
fn unix_system_root_matches(path: &Path, dangerous: &str) -> bool {
    let dangerous = Path::new(dangerous);
    if path.components().eq(dangerous.components()) {
        return true;
    }

    let Ok(canonical_dangerous) = fs::canonicalize(dangerous) else {
        return false;
    };
    path.components().eq(canonical_dangerous.components())
}

/// Compare two Windows paths by component identity, folding ASCII case.
///
/// WHAT: compares a normalised path against an ordinary drive-root spelling.
/// WHY: Windows treats drive letters and directory names case-insensitively, while `Path`
/// equality is case-sensitive and distinguishes verbatim from ordinary prefixes.
#[cfg(windows)]
fn windows_paths_equal(left: &Path, right: &Path) -> bool {
    use std::path::Prefix;

    fn prefixes_equal(left: Prefix<'_>, right: Prefix<'_>) -> bool {
        match (left, right) {
            (Prefix::Disk(left_drive), Prefix::Disk(right_drive)) => {
                left_drive.eq_ignore_ascii_case(&right_drive)
            }
            _ => left == right,
        }
    }

    let mut left_components = left.components();
    let mut right_components = right.components();

    loop {
        match (left_components.next(), right_components.next()) {
            (None, None) => return true,
            (Some(Component::Prefix(left_prefix)), Some(Component::Prefix(right_prefix))) => {
                if !prefixes_equal(left_prefix.kind(), right_prefix.kind()) {
                    return false;
                }
            }
            (Some(Component::Normal(left_name)), Some(Component::Normal(right_name))) => {
                let (Some(left_name), Some(right_name)) = (left_name.to_str(), right_name.to_str())
                else {
                    return false;
                };
                if !left_name.eq_ignore_ascii_case(right_name) {
                    return false;
                }
            }
            (Some(Component::RootDir), Some(Component::RootDir)) => {}
            _ => return false,
        }
    }
}

/// Attempt to remove a directory only if it is empty. Returns `Ok(())` if removed, `Err`
/// otherwise.
fn remove_empty_dir_if_safe(path: &Path) -> io::Result<()> {
    fs::remove_dir(path)
}
