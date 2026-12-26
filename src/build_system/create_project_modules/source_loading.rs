//! Source reads, selected-source caching and read-failure classification.
//!
//! [`SelectedSourceTextMap`] keeps selected text until the source database can retain it. Read
//! failures stay typed until registration supplies the logical path for the diagnostic.
//! Shipped package reads can identify failures caused by an incomplete installation.

use super::source_discovery_error::SourceDiscoveryError;
use crate::builder_surface::definition::damaged_package_set_report;
use crate::builder_surface::package_metadata::PackageSetMembership;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::compiler_errors::{
    InfrastructureDetail, InfrastructureFailure,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::paths::file_references::FileSnapshot;
use crate::compiler_frontend::source::{
    SourceCapacityError, SourceDatabase, SourceDatabaseBuilder, SourceDatabaseError, SourceId,
};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use std::collections::BTreeMap;
#[cfg(not(test))]
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// -------------------------
//  Source Extraction
// -------------------------
// WHAT: choose one reader for the whole build rather than branching on every file.
// WHY: test-only read accounting stays in the test support module while shipping I/O remains
//      branch-free.

type SourceReader = fn(&Path) -> Result<String, std::io::Error>;

#[cfg(not(test))]
fn read_source_code_from_disk(file_path: &Path) -> Result<String, std::io::Error> {
    fs::read_to_string(file_path)
}

#[cfg(not(test))]
const SOURCE_READER: SourceReader = read_source_code_from_disk;

#[cfg(test)]
const SOURCE_READER: SourceReader = super::source_loading_test_support::read_source_code_for_test;

/// Reads raw UTF-8 source text without constructing compiler diagnostics.
///
/// WHAT: exposes the filesystem operation separately from classification and diagnostic
///       construction.
/// WHY: a selected read classifies its failure with the owning boundary's installation facts.
pub(crate) fn read_source_code(file_path: &Path) -> Result<String, std::io::Error> {
    SOURCE_READER(file_path)
}

/// Classified failure of one source read, before any diagnostic is built.
///
/// WHAT: separates invalid UTF-8 from filesystem failures.
/// WHY: the path-named `NON_UTF8_SOURCE` diagnostic needs the source's logical path, which only a
///      registered source has. Callers convert `NonUtf8` through `registered_source_read_error`
///      once the source owns a `SourceId`.
#[derive(Debug, Clone)]
pub(crate) enum SourceReadError {
    NonUtf8,
    Infrastructure(InfrastructureFailure),
}

/// Classifies the I/O failure of one read of `file_path`.
///
/// WHAT: `InvalidData` is how `read_to_string` reports bytes that are not UTF-8; every other
///       failure is a filesystem infrastructure fact that names the host path.
/// WHY: selected reads and `extract_source_code` share one classification.
pub(crate) fn classify_source_read_error(
    file_path: &Path,
    error: std::io::Error,
) -> SourceReadError {
    if error.kind() == std::io::ErrorKind::InvalidData {
        return SourceReadError::NonUtf8;
    }
    SourceReadError::Infrastructure(source_read_error(file_path, error))
}

/// Reads one source file and classifies a failure without constructing a diagnostic.
///
/// WHAT: invalid UTF-8 becomes `SourceReadError::NonUtf8`; every other I/O failure becomes a
///       path-preserving infrastructure failure.
/// WHY: a registered caller converts the result with `registered_source_read_error`, so every
///      invalid-UTF-8 source is reported through the same path-named diagnostic.
pub(crate) fn extract_source_code(file_path: &Path) -> Result<String, SourceReadError> {
    read_source_code(file_path).map_err(|error| classify_source_read_error(file_path, error))
}

/// Converts a read failure for a source that already owns a database slot into its diagnostic.
///
/// WHAT: invalid UTF-8 becomes `NON_UTF8_SOURCE` named by the slot's logical path, re-interned in
///       the caller's fork; infrastructure failures pass through unchanged.
/// WHY: a diagnostic may name only the portable logical path, and only a registered source has one.
pub(crate) fn registered_source_read_error(
    error: SourceReadError,
    source_id: SourceId,
    source_files: &SourceDatabase,
    path_fork: &mut PathInternerFork,
) -> SourceDiscoveryError {
    match error {
        SourceReadError::NonUtf8 => match source_files.logical_path_in_fork(source_id, path_fork) {
            Ok(path) => token_lexical::non_utf8_source(path, None).into(),
            Err(error) => error.into(),
        },
        SourceReadError::Infrastructure(error) => error.into(),
    }
}

/// Converts a retention failure for one registered source into its discovery error.
///
/// WHAT: a snapshot too large for `u32` byte offsets becomes a source-span capacity diagnostic
///       named by the source's logical path, re-interned in the caller's fork. Every other
///       database failure keeps its typed conversion.
/// WHY: the size limit belongs to one user file, so the diagnostic must say which file to shorten.
pub(crate) fn retained_source_error(
    error: SourceDatabaseError,
    source_id: SourceId,
    source_files: &SourceDatabase,
    path_fork: &mut PathInternerFork,
) -> SourceDiscoveryError {
    match source_files.snapshot_rejection_draft(error, source_id, path_fork) {
        Ok(draft) => draft.into(),
        Err(error) => error.into(),
    }
}

/// Reads a registered source through the selected texts, naming its logical path when the bytes are
/// not UTF-8.
///
/// Discovery registers a source before reading it, so a read failure can name the portable logical
/// path and settle the slot.
pub(crate) fn read_registered_source(
    file_path: &Path,
    source_id: SourceId,
    source_files: &mut SourceDatabase,
    source_texts: &mut SelectedSourceTextMap,
    path_fork: &mut PathInternerFork,
) -> Result<Arc<str>, SourceDiscoveryError> {
    source_texts
        .load(file_path)
        .cloned()
        .map_err(|error| registered_source_read_error(error, source_id, source_files, path_fork))
}

/// Source snapshots selected by the directory module-discovery walk.
///
/// Registration assigns every candidate a deterministic identity slot, but only sources reached
/// by compiler selection or by an external provider are read. Keeping this small path-keyed cache
/// beside the discovery pass lets that pass prepare a selected source before the final
/// `SourceDatabaseBuilder` can retain the text. Entries are drained into the builder after
/// selection; unselected slots remain pending and never allocate a snapshot.
///
/// A map that belongs to a compiler-shipped package boundary retains that boundary's
/// damaged-installation report. A selected read failure is then known to be a registered source
/// in that shipped set, so only this owner appends the installation explanation; project and
/// ordinary package reads keep their operational error unchanged.
#[derive(Debug, Default)]
pub(crate) struct SelectedSourceTextMap {
    entries: BTreeMap<PathBuf, Result<Arc<str>, SourceReadError>>,
    damaged_source_set: Option<DamagedSourceSet>,
    capacity_rejected_source_ids: Vec<SourceId>,
}

#[derive(Debug)]
struct DamagedSourceSet {
    package_prefix: String,
    report: String,
}

impl SelectedSourceTextMap {
    /// Build the selected-read cache for one source-package boundary.
    ///
    /// WHAT: keeps the damaged-installation report only when this boundary was registered as part
    ///       of the compiler-shipped package set.
    /// WHY: the read site, not a later failure wrapper, knows that every selected path belongs to
    ///      this registered package boundary.
    pub(crate) fn for_package_boundary(
        membership: PackageSetMembership,
        package_prefix: &str,
    ) -> Self {
        Self {
            entries: BTreeMap::new(),
            damaged_source_set: damaged_package_set_report(membership).map(|report| {
                DamagedSourceSet {
                    package_prefix: package_prefix.to_owned(),
                    report,
                }
            }),
            capacity_rejected_source_ids: Vec::new(),
        }
    }

    /// Read one selected source at most once and return its cached text.
    ///
    /// A failed read is cached as well, so a repeated selection reports the same classified
    /// failure without issuing another filesystem read. Invalid UTF-8 is a terminal `NonUtf8`
    /// outcome; the caller builds the path-named diagnostic from the registered slot.
    pub(crate) fn load(&mut self, canonical_path: &Path) -> Result<&Arc<str>, SourceReadError> {
        let Self {
            entries,
            damaged_source_set,
            ..
        } = self;
        let entry = entries
            .entry(canonical_path.to_path_buf())
            .or_insert_with(|| {
                read_source_code(canonical_path)
                    .map(Arc::from)
                    .map_err(|error| {
                        classify_selected_source_read(
                            canonical_path,
                            error,
                            damaged_source_set.as_ref(),
                        )
                    })
            });
        match entry {
            Ok(source) => Ok(source),
            Err(error) => Err(error.clone()),
        }
    }

    /// Whether a selected read succeeded while its text is still waiting for database retention.
    pub(crate) fn contains_successful(&self, canonical_path: &Path) -> bool {
        matches!(self.entries.get(canonical_path), Some(Ok(_)))
    }

    /// Retain provider-read text for a provider-owned source.
    ///
    /// WHAT: stores the exact snapshot the external provider already read and parsed, keyed by the
    ///       same canonical path the source database registered.
    /// WHY: provider diagnostics reference spans in that file, so it must be loaded into the
    ///      boundary source database without a second filesystem read. An existing successful
    ///      read wins because it is the same physical file.
    pub(crate) fn retain_provider_text(&mut self, canonical_path: &Path, source: String) {
        self.entries
            .entry(canonical_path.to_path_buf())
            .or_insert_with(|| Ok(source.into()));
    }

    /// The selected text already held for one source.
    pub(crate) fn snapshot(&self, canonical_path: &Path) -> Option<&Arc<str>> {
        self.entries.get(canonical_path)?.as_ref().ok()
    }

    /// Select a source whose bytes another owner already read. Bytes that are not text take the
    /// same outcome as a selected read of them.
    pub(crate) fn retain_snapshot(&mut self, canonical_path: &Path, snapshot: &FileSnapshot) {
        self.entries
            .entry(canonical_path.to_path_buf())
            .or_insert_with(|| match snapshot {
                FileSnapshot::Text(text) => Ok(Arc::clone(text)),
                FileSnapshot::Binary(_) => Err(SourceReadError::NonUtf8),
            });
    }

    /// Source identities whose cached reads succeeded and will become loaded records.
    ///
    /// Source discovery owns the last producer outcome for every successful selected read. The
    /// source owner uses this list after `retain_into` and pending-builder adoption to finalize
    /// those records individually.
    pub(crate) fn selected_source_ids(&self, source_files: &SourceDatabase) -> Vec<SourceId> {
        self.entries
            .iter()
            .filter(|(_, cached)| cached.is_ok())
            .filter_map(|(canonical_path, _)| {
                source_files
                    .get_by_canonical_path(canonical_path)
                    .map(|slot| slot.id)
            })
            .collect()
    }

    /// Move selected snapshots and infrastructure failures into their registration slots.
    ///
    /// The selected preparation boundary already returned every failed read, so this pass only
    /// records infrastructure failures and invalid-UTF-8 terminal states on their slots, and
    /// retains successful text. Invalid UTF-8 has no snapshot; its path-named diagnostic is the
    /// outcome that the boundary returned. An oversized snapshot or a database lifecycle violation
    /// is returned here as a path-named diagnostic.
    pub(crate) fn retain_into(
        &mut self,
        source_files: &mut SourceDatabase,
        path_fork: &mut PathInternerFork,
    ) -> Result<(), SourceDiscoveryError> {
        let entries = std::mem::take(&mut self.entries);
        let mut first_error: Option<SourceDiscoveryError> = None;
        for (canonical_path, cached) in entries {
            let Some(source_id) = source_files
                .get_by_canonical_path(&canonical_path)
                .map(|record| record.id)
            else {
                first_error.get_or_insert_with(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::SourceLoading,
                        format!(
                            "selected source path {} has no source database slot",
                            portable_path_text(canonical_path)
                        ),
                    )
                    .into()
                });
                continue;
            };

            match cached {
                Ok(source) => {
                    if let Err(error) = source_files.retain_text(source_id, source) {
                        if matches!(
                            &error,
                            SourceDatabaseError::Capacity(
                                SourceCapacityError::SourceSnapshotTooLarge
                            )
                        ) {
                            self.capacity_rejected_source_ids.push(source_id);
                        }
                        first_error.get_or_insert_with(|| {
                            retained_source_error(error, source_id, source_files, path_fork)
                        });
                    }
                }
                Err(SourceReadError::Infrastructure(error)) => {
                    if let Err(record_error) =
                        source_files.record_source_load_error(source_id, error)
                    {
                        first_error.get_or_insert(record_error.into());
                    }
                }
                Err(SourceReadError::NonUtf8) => {
                    if let Err(record_error) = source_files.record_source_non_utf8(source_id) {
                        first_error.get_or_insert(record_error.into());
                    }
                }
            }
        }

        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Retain selected snapshots before adopting the span producers they own.
    ///
    /// A size-rejected snapshot has no loaded owner, so discard only its pending producer.
    /// Every other pending producer must still pass the ordinary adoption invariants.
    pub(crate) fn retain_and_adopt(
        &mut self,
        source_owner: &mut SourceDatabaseBuilder,
        path_fork: &mut PathInternerFork,
    ) -> Result<(), SourceDiscoveryError> {
        let previous_rejections = self.capacity_rejected_source_ids.len();
        let result = self.retain_into(source_owner.sources_mut(), path_fork);
        if result.is_err() {
            source_owner.discard_pending_span_builders_for_capacity_rejected_sources(
                &self.capacity_rejected_source_ids[previous_rejections..],
            );
        }
        source_owner.adopt_pending_span_builders();
        result
    }

    /// Source identities explicitly rejected because their snapshot exceeded the size policy.
    pub(crate) fn capacity_rejected_source_ids(&self) -> &[SourceId] {
        &self.capacity_rejected_source_ids
    }
}

/// Classify one selected-source read, explaining a shipped package's damaged installation.
///
/// WHAT: reads the operating-system cause before classification consumes it. A cause that means
///       a registered installed asset is missing, unreadable or undecodable rewrites the failure
///       to name the package and append its damaged-set report; transient I/O such as descriptor
///       exhaustion passes through unchanged, and every ordinary boundary keeps invalid UTF-8 as
///       its authored `NonUtf8` outcome.
/// WHY: `SelectedSourceTextMap::load` is the exact registered-source read site, so its known I/O
///      cause can prove an incomplete shipped installation. Shipped sources are UTF-8 by
///      construction, so invalid bytes there are installation damage, not something the author
///      can edit. Unrelated discovery, provider and file-value failures never pass through here.
fn classify_selected_source_read(
    file_path: &Path,
    error: std::io::Error,
    damaged_source_set: Option<&DamagedSourceSet>,
) -> SourceReadError {
    let Some(damaged_source_set) =
        damaged_source_set.filter(|_| io_kind_indicates_damaged_install(error.kind()))
    else {
        return classify_source_read_error(file_path, error);
    };
    let mut failure = source_read_error(file_path, error);
    failure.message = format!(
        "Source package @{} could not be read from its installed source set: {}. {}",
        damaged_source_set.package_prefix, failure.message, damaged_source_set.report
    )
    .into_boxed_str();
    SourceReadError::Infrastructure(failure)
}

/// Whether one read cause means a registered installed asset is missing, unreadable or corrupt.
///
/// Transient conditions such as descriptor exhaustion stay ordinary operational errors; only a
/// cause that contradicts the installed package layout explains the shipped set as incomplete.
/// `InvalidData` is how `read_to_string` reports bytes that are not UTF-8.
pub(crate) fn io_kind_indicates_damaged_install(io_kind: std::io::ErrorKind) -> bool {
    matches!(
        io_kind,
        std::io::ErrorKind::NotFound
            | std::io::ErrorKind::PermissionDenied
            | std::io::ErrorKind::IsADirectory
            | std::io::ErrorKind::NotADirectory
            | std::io::ErrorKind::InvalidData
    )
}

/// Converts raw source-read failures into typed filesystem infrastructure facts.
pub(crate) fn source_read_error(file_path: &Path, error: std::io::Error) -> InfrastructureFailure {
    let suggestion: &'static str = if error.kind() == std::io::ErrorKind::NotFound {
        "Check that the file exists at the specified path"
    } else if error.kind() == std::io::ErrorKind::PermissionDenied {
        "Check that you have permission to read this file"
    } else {
        "Verify the file is accessible and not corrupted"
    };

    InfrastructureFailure::filesystem(
        CompilerStage::SourceLoading,
        file_path,
        format!(
            "Error reading file when adding new moth files to parse: {:?}",
            error
        ),
    )
    .with_detail(InfrastructureDetail::PrimarySuggestion(suggestion.into()))
}

#[cfg(test)]
#[path = "tests/source_loading_tests.rs"]
mod tests;
