//! Filesystem watch scope and change-notification helpers for the dev server.
//!
//! WHAT: derives the dev-server watch scope, starts either a `notify` watcher or a polling
//! fallback, and exposes a revision-based wait API to the build loop.
//! WHY: rebuild coordination should react to concrete source changes without re-scanning broad
//! unrelated trees on every loop iteration.
//!
//! Both backends leave out editor files and links into excluded trees unless the last build looked
//! them up. A session starts before the initial build and learns the coverage and lookups of each
//! build when it finishes, then judges the changes it deferred meanwhile.

use crate::build_system::create_project_modules::file_reference_resolution::matches_file_pattern;
use crate::build_system::create_project_modules::resource_inputs::{
    DirectoryObservation, FileLookup,
};
use crate::build_system::output::is_publication_path;
use crate::build_system::package_libraries::ValidatedPackageLibrary;
use crate::build_system::path_validation::exact_entry_exists;
use crate::compiler_frontend::paths::path_normalization::directory_name_is_hidden;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::projects::settings::{CONFIG_FILE_NAME, Config};
use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use saying::say;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

const WATCH_DEBOUNCE_WINDOW: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Default)]
pub struct WatchScope {
    pub output_dir: PathBuf,
    /// Start of the directory chain publication may create, captured before it writes.
    pub(super) first_missing_output_ancestor: Option<PathBuf>,
    pub targets: Vec<WatchTarget>,
    pub(super) config_entry: Option<PathBuf>,
    pub(super) package_libraries: Vec<ValidatedPackageLibrary>,
    pub(super) observed_library_spellings: Arc<Mutex<Vec<PathBuf>>>,
    /// Derived without a validated config, so it excludes no package library.
    pub(super) provisional: bool,
    pub(super) lookups: WatchedLookups,
}

impl WatchScope {
    pub fn derive(entry_target: &Path, config: Option<&Config>, output_dir: &Path) -> Self {
        let output_dir =
            canonicalize_missing_watch_path(output_dir).unwrap_or_else(|| output_dir.to_path_buf());
        let mut scope = Self {
            first_missing_output_ancestor: first_missing_output_ancestor(&output_dir),
            output_dir,
            targets: Vec::new(),
            config_entry: None,
            provisional: config.is_none(),
            ..Self::default()
        };

        if entry_target.is_dir() {
            let entry_dir = config.map_or(entry_target, |config| {
                scope
                    .package_libraries
                    .clone_from(&config.validated_package_libraries);
                &config.entry_dir
            });
            let project_root = canonical_if_exists(entry_dir);
            let config_entry = project_root.join(CONFIG_FILE_NAME);
            scope.config_entry = Some(config_entry);
            scope.watch_directory_or_parent(entry_dir);
            return scope;
        }

        let parent = entry_target
            .parent()
            .map(canonical_if_exists)
            .unwrap_or_else(|| PathBuf::from("."));
        scope.push_target(WatchTarget {
            watch_path: parent,
            interest_path: None,
            recursive: true,
        });
        scope
    }

    #[cfg(test)]
    pub(super) fn watches_path(&self, path: &Path) -> bool {
        self.observes(
            path,
            self.config_fingerprint().ok().flatten().as_ref(),
            ChangedEntry::read(path),
        )
    }

    fn observes(
        &self,
        path: &Path,
        config: Option<&ConfigFingerprint>,
        entry: ChangedEntry,
    ) -> bool {
        match self.path_interest(path, config, entry) {
            PathInterest::Always => self.observes_directory_change(path, entry),
            PathInterest::IfLookedUp => self.lookups.reach(path),
            PathInterest::Never => false,
        }
    }

    fn path_interest(
        &self,
        path: &Path,
        config: Option<&ConfigFingerprint>,
        entry: ChangedEntry,
    ) -> PathInterest {
        let is_config_target = config
            .and_then(|config| config.target.as_ref())
            .is_some_and(|(target, _)| path == target);
        if is_config_target || self.config_entry.as_deref() == Some(path) {
            return PathInterest::Always;
        }
        if is_excluded_location(path, &self.output_dir) || self.excludes_package_path(path, true) {
            return PathInterest::Never;
        }

        let canonical = self.resolve_watch_path(path);
        let private_target = canonical.as_deref().is_some_and(is_publication_path);
        if private_target
            && (entry != ChangedEntry::Link
                || path
                    .parent()
                    .and_then(|parent| self.resolve_watch_path(parent))
                    .is_some_and(|parent| is_publication_path(&parent)))
        {
            return PathInterest::Never;
        }
        let is_directory = matches!(entry, ChangedEntry::Directory | ChangedEntry::DirectoryEdit)
            || self.is_pending_output_directory(path, entry)
            || (entry == ChangedEntry::Link && !private_target && path.is_dir());
        let mut interest = PathInterest::Never;
        for target in &self.targets {
            if !target.contains(path, is_directory) {
                continue;
            }
            if !private_target
                && !is_editor_temporary(path)
                && canonical.as_deref().is_none_or(|canonical| {
                    canonical == path
                        || (!self.excludes_package_path(canonical, true)
                            && !target.hides(canonical, is_directory))
                })
            {
                return PathInterest::Always;
            }
            interest = PathInterest::IfLookedUp;
        }
        interest
    }

    fn is_pending_output_directory(&self, path: &Path, entry: ChangedEntry) -> bool {
        matches!(entry, ChangedEntry::Directory | ChangedEntry::Missing)
            && self.is_missing_output_ancestor(path)
    }

    fn observes_directory_change(&self, path: &Path, entry: ChangedEntry) -> bool {
        // Publication can create and roll back an empty ancestor during a build. Only a
        // surviving directory changes the visible namespace, unless the build looked it up.
        !self.is_pending_output_directory(path, entry) || path.is_dir() || self.lookups.reach(path)
    }

    fn is_missing_output_ancestor(&self, path: &Path) -> bool {
        self.first_missing_output_ancestor
            .as_deref()
            .is_some_and(|first| path.starts_with(first))
            && path != self.output_dir.as_path()
            && self.output_dir.starts_with(path)
    }

    /// Resolve missing targets only for library and publication exclusions.
    fn resolve_watch_path(&self, path: &Path) -> Option<PathBuf> {
        match path.canonicalize() {
            Ok(canonical) => Some(canonical),
            Err(error) if missing_watch_path(&error) => canonicalize_missing_watch_path(path)
                .filter(|target| !self.package_libraries.is_empty() || is_publication_path(target)),
            Err(_) => None,
        }
    }

    fn excludes_same_trees(&self, other: &Self) -> bool {
        self.output_dir == other.output_dir && self.package_libraries == other.package_libraries
    }

    /// Whether a running session can switch to `next` without missing earlier changes.
    fn already_covers(&self, next: &Self) -> bool {
        if self.targets != next.targets || self.config_entry != next.config_entry {
            return false;
        }
        if self.excludes_same_trees(next) {
            return true;
        }
        // A provisional scope excluded only its assumed output, which hidden directories cover.
        self.provisional
            && (self.output_dir == next.output_dir
                || self
                    .targets
                    .iter()
                    .all(|target| target.hides(&self.output_dir, true)))
    }

    /// Observe the config independently of the ordinary tree. Directory moves and intermediate
    /// symlink edits can change its resolved identity without directly touching either file.
    pub(super) fn config_fingerprint(&self) -> io::Result<Option<ConfigFingerprint>> {
        let Some(entry) = self
            .config_entry
            .as_deref()
            .filter(|path| !is_publication_path(path))
        else {
            return Ok(None);
        };
        let metadata = match entry.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if metadata.is_dir() {
            return Ok(None);
        }
        let target = if metadata.is_symlink()
            && entry.parent().is_some_and(|parent| {
                exact_entry_exists(parent, CONFIG_FILE_NAME.as_ref()).unwrap_or(false)
            }) {
            self.resolve_watch_path(entry)
        } else {
            None
        };
        // An authored config link can be repaired even when its target
        // is private and therefore never read by bootstrap.
        let authored = fingerprint_from_modified(metadata.modified(), metadata.len(), entry)?;
        let target = if let Some(target) = target
            && !is_publication_path(&target)
            && entry.parent().is_some_and(|root| target.starts_with(root))
            && let Ok(metadata) = target.metadata()
            && metadata.is_file()
        {
            let fingerprint =
                fingerprint_from_modified(metadata.modified(), metadata.len(), &target)?;
            Some((target, fingerprint))
        } else {
            None
        };
        Ok(Some(ConfigFingerprint { authored, target }))
    }

    fn excludes_package_path(&self, path: &Path, verify_spelling: bool) -> bool {
        if self
            .package_libraries
            .iter()
            .any(|library| library.contains_path(path))
        {
            return true;
        }
        if self.package_libraries.is_empty() {
            return false;
        }
        let root = self.config_entry.as_deref().and_then(Path::parent);
        let Some(root) = root.filter(|root| path.starts_with(root)) else {
            return false;
        };
        let mut observed = self
            .observed_library_spellings
            .lock()
            .expect("watch exclusions lock");
        // Remember seen spellings for removal events; live names must still be checked
        // because an ancestor can be replaced by a case-sensitive directory.
        if observed.iter().any(|library| {
            path.starts_with(library)
                && library
                    .symlink_metadata()
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        }) {
            return true;
        }
        if !verify_spelling {
            return false;
        }
        let path_depth = path.components().count();
        for fixed in self.library_paths() {
            let Some(steps) = path_depth.checked_sub(fixed.components().count()) else {
                continue;
            };
            let Some(candidate) = path.ancestors().nth(steps) else {
                continue;
            };
            // Comparing stored entries avoids treating a bind mount (same inode, separate
            // directory entry) or a new symlink target as part of the validated exclusion.
            if lexical_entry_id(fixed).is_some_and(|id| lexical_entry_id(candidate) == Some(id))
                && stored_library_spelling(root, fixed).as_deref() == Some(candidate)
            {
                if !observed.iter().any(|observed| observed == candidate) {
                    observed.push(candidate.to_path_buf());
                }
                return true;
            }
        }
        false
    }

    fn library_paths(&self) -> impl Iterator<Item = &Path> {
        self.package_libraries.iter().flat_map(|library| {
            std::iter::once(library.canonical.as_path())
                .chain((library.lexical != library.canonical).then_some(library.lexical.as_path()))
        })
    }

    fn remember_present_library_spellings(&self) {
        if self.package_libraries.is_empty() {
            return;
        }
        let Some(root) = self.config_entry.as_deref().and_then(Path::parent) else {
            return;
        };
        let mut observed = self
            .observed_library_spellings
            .lock()
            .expect("watch exclusions lock");
        for fixed in self.library_paths() {
            if let Some(stored) = stored_library_spelling(root, fixed)
                && stored != fixed
                && !observed.contains(&stored)
            {
                observed.push(stored);
            }
        }
    }

    fn watch_directory_or_parent(&mut self, target_path: &Path) {
        if target_path.is_dir() {
            self.push_target(WatchTarget {
                watch_path: canonical_if_exists(target_path),
                interest_path: None,
                recursive: true,
            });
            return;
        }

        let watch_path = target_path
            .parent()
            .map(canonical_if_exists)
            .unwrap_or_else(|| PathBuf::from("."));
        self.push_target(WatchTarget {
            watch_path,
            interest_path: Some(target_path.to_path_buf()),
            recursive: false,
        });
    }

    fn push_target(&mut self, target: WatchTarget) {
        if self.targets.contains(&target) {
            return;
        }
        self.targets.push(target);
        self.targets.sort_by(|left, right| {
            left.watch_path
                .cmp(&right.watch_path)
                .then_with(|| left.interest_path.cmp(&right.interest_path))
                .then_with(|| left.recursive.cmp(&right.recursive))
        });
    }
}

fn first_missing_output_ancestor(output_dir: &Path) -> Option<PathBuf> {
    // A file, link or inaccessible entry here is not a directory publication can create.
    output_dir
        .parent()?
        .ancestors()
        .take_while(|path| {
            path.symlink_metadata()
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        })
        .last()
        .map(Path::to_path_buf)
}

/// Learn names already present when notify starts; a removal may be the first event received.
fn stored_library_spelling(root: &Path, fixed: &Path) -> Option<PathBuf> {
    let mut stored = root.to_path_buf();
    let mut components = fixed.strip_prefix(root).ok()?.components().peekable();
    while let Some(component) = components.next() {
        let expected = component.as_os_str();
        let id = lexical_entry_id(&stored.join(expected))?;
        let mut aliased = None;
        let mut ambiguous = false;
        let mut exact = None;
        for entry in fs::read_dir(&stored).ok()?.filter_map(Result::ok) {
            if entry.file_name() == expected {
                exact = Some(entry);
                break;
            }
            if lexical_entry_id(&entry.path()) == Some(id) {
                ambiguous |= aliased.replace(entry).is_some();
            }
        }
        let entry = exact.or_else(|| aliased.filter(|_| !ambiguous))?;
        if components.peek().is_some() && !entry.file_type().ok()?.is_dir() {
            return None;
        }
        stored.push(entry.file_name());
    }
    Some(stored)
}

#[cfg(unix)]
fn lexical_entry_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;

    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_dir() && !(metadata.is_symlink() && metadata.nlink() == 1) {
        return None;
    }
    Some((metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn lexical_entry_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        GetFileInformationByHandle,
    };

    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_dir() && !metadata.is_symlink() {
        return None;
    }
    let file = fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return None;
    }
    if metadata.is_symlink() && information.nNumberOfLinks != 1 {
        return None;
    }
    let index =
        (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow);
    Some((u64::from(information.dwVolumeSerialNumber), index))
}

#[cfg(not(any(unix, windows)))]
fn lexical_entry_id(_: &Path) -> Option<(u64, u64)> {
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchTarget {
    pub watch_path: PathBuf,
    pub interest_path: Option<PathBuf>,
    pub recursive: bool,
}

impl WatchTarget {
    fn contains(&self, path: &Path, is_directory: bool) -> bool {
        if let Some(interest_path) = &self.interest_path {
            return path == interest_path;
        }

        if self.recursive {
            return path.starts_with(&self.watch_path) && !self.hides(path, is_directory);
        }

        path == self.watch_path || path.parent() == Some(self.watch_path.as_path())
    }

    /// Whether a recursive target leaves `path` out as part of a hidden directory.
    fn hides(&self, path: &Path, is_directory: bool) -> bool {
        self.recursive && path_enters_hidden_directory(path, &self.watch_path, is_directory)
    }
}

/// How much a change to one path can matter to the next build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PathInterest {
    Always,
    /// An editor file or a link into an excluded tree. It matters only to a build that looks it up.
    IfLookedUp,
    Never,
}

/// Entry evidence travels with a deferred notification because the path may be gone at adoption.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ChangedEntry {
    Directory,
    /// A directory moved into the tree (possibly with contents) or access repaired.
    DirectoryEdit,
    File,
    Link,
    Missing,
}

impl ChangedEntry {
    fn read(path: &Path) -> Self {
        match path.symlink_metadata() {
            Ok(metadata) if metadata.is_dir() => Self::Directory,
            Ok(metadata) if metadata.is_symlink() => Self::Link,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::Missing,
            _ => Self::File,
        }
    }
}

/// The file names one build looked up, under each spelling a filesystem event can report.
#[derive(Debug, Clone, Default)]
pub(super) struct WatchedLookups {
    /// Every looked-up name with the directories that lead to it.
    names: HashSet<PathBuf>,
    /// The extensions selected directly inside each directory.
    matches: HashMap<PathBuf, Vec<String>>,
    /// Moved out on adoption. Only the first poll needs to compare the worker's listing.
    observations: Vec<ObservedSelection>,
}

/// Keep the worker's spelling and extension together. Resolving event aliases later
/// can see a different link, and two modules may have seen different targets.
#[derive(Clone, Debug)]
struct ObservedSelection {
    directory: PathBuf,
    extension: String,
    observation: DirectoryObservation,
}

impl WatchedLookups {
    pub(super) fn resolve(lookups: Vec<FileLookup>) -> Self {
        let mut resolved = Self::default();
        for lookup in lookups {
            let (path, extension) = match lookup {
                FileLookup::File(path) => (path, None),
                FileLookup::Matches {
                    directory,
                    extension,
                    observation,
                } => {
                    if let Some(observation) = observation {
                        resolved.observations.push(ObservedSelection {
                            directory: directory.clone(),
                            extension: extension.clone(),
                            observation,
                        });
                    }
                    (directory, Some(extension))
                }
            };
            for spelling in lookup_spellings(path) {
                for name in spelling.ancestors() {
                    if !resolved.names.insert(name.to_path_buf()) {
                        break;
                    }
                }
                if let Some(extension) = &extension {
                    let extensions = resolved.matches.entry(spelling).or_default();
                    if !extensions.contains(extension) {
                        extensions.push(extension.clone());
                    }
                }
            }
        }
        resolved
    }

    fn reach(&self, path: &Path) -> bool {
        self.names.contains(path)
            || path
                .parent()
                .and_then(|directory| self.matches.get(directory))
                .is_some_and(|extensions| matches_extension(path, extensions))
    }
}

/// The authored path, then each link it passes through and the entry it finally names.
///
/// An event reports the physical entry, and replacing any link on the way changes the selection.
fn lookup_spellings(path: PathBuf) -> Vec<PathBuf> {
    let mut next = path.clone();
    let mut spellings = vec![path];
    for _ in 0..=MAX_SYMLINK_FOLLOWS {
        let directory = next.parent().and_then(canonicalize_missing_watch_path);
        let (Some(directory), Some(name)) = (directory, next.file_name()) else {
            spellings.extend(canonicalize_missing_watch_path(&next));
            break;
        };
        let entry = directory.join(name);
        let target = fs::read_link(&entry);
        spellings.push(entry);
        let Ok(target) = target else {
            break;
        };
        next = directory.join(target);
    }
    spellings
}

/// Check hidden directories below the watch root.
///
/// Only a known directory contributes its final component. Files and removed paths still check
/// their ancestry, so an underscore-prefixed file in a visible directory stays watchable.
fn path_enters_hidden_directory(path: &Path, watch_root: &Path, is_directory: bool) -> bool {
    let Ok(relative) = path.strip_prefix(watch_root) else {
        return false;
    };
    let mut components = relative.components();
    if !is_directory {
        let _ = components.next_back();
    }
    components.any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(directory_name_is_hidden)
    })
}

const MAX_SYMLINK_FOLLOWS: usize = 40;

fn missing_watch_path(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// A removal can leave a dangling alias as the deepest existing ancestor. Retain the alias
/// target and the missing suffix so the watch filter can still see excluded ancestry.
fn canonicalize_missing_watch_path(path: &Path) -> Option<PathBuf> {
    let mut resolved_alias = None;
    'resolve: for _ in 0..=MAX_SYMLINK_FOLLOWS {
        let path = resolved_alias.as_deref().unwrap_or(path);
        for ancestor in path.ancestors() {
            match ancestor.canonicalize() {
                Ok(canonical) if ancestor == path => return Some(canonical),
                Ok(canonical) => return Some(canonical.join(path.strip_prefix(ancestor).ok()?)),
                Err(error) if missing_watch_path(&error) => {}
                Err(_) => return None,
            }

            match fs::symlink_metadata(ancestor) {
                Ok(metadata) if metadata.is_symlink() => {
                    let target = fs::read_link(ancestor).ok()?;
                    let target = if target.is_absolute() {
                        target
                    } else {
                        ancestor.parent()?.join(target)
                    };
                    resolved_alias = Some(if ancestor == path {
                        target
                    } else {
                        target.join(path.strip_prefix(ancestor).ok()?)
                    });
                    continue 'resolve;
                }
                Ok(_) => return None,
                Err(error) if missing_watch_path(&error) => {}
                Err(_) => return None,
            }
        }
        return None;
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileFingerprint {
    pub modified: SystemTime,
    pub len: u64,
}

#[derive(PartialEq, Eq)]
pub(super) struct ConfigFingerprint {
    authored: FileFingerprint,
    target: Option<(PathBuf, FileFingerprint)>,
}

/// Every entry one scan saw, by its own name.
///
/// Directories count because a pattern can depend on one that holds no files. Keep them even
/// if their ordinary notifications will be filtered out. Links count even when they lead nowhere.
#[derive(Default)]
pub struct WatchSnapshot {
    config: Option<ConfigFingerprint>,
    entries: HashMap<PathBuf, WatchedEntry>,
    #[cfg(windows)]
    output_policies: HashMap<PathBuf, OutputDirectoryPolicy>,
}

struct WatchedEntry {
    state: EntryState,
    interest: PathInterest,
}

#[derive(PartialEq, Eq)]
enum EntryState {
    Directory,
    File(FileFingerprint),
    Link {
        fingerprint: FileFingerprint,
        target: Option<PathBuf>,
        /// Private targets are never inspected to determine their kind.
        is_directory: Option<bool>,
    },
}

impl EntryState {
    fn kind(&self) -> ChangedEntry {
        match self {
            Self::Directory => ChangedEntry::Directory,
            Self::File(_) => ChangedEntry::File,
            Self::Link { .. } => ChangedEntry::Link,
        }
    }
}

impl WatchSnapshot {
    /// A directory can be reached through a link at any component. Use the target from
    /// this scan, not the link's current destination after the scan completed.
    fn directory_target(&self, path: &Path) -> Option<&Path> {
        let mut resolved = None;
        for _ in 0..=MAX_SYMLINK_FOLLOWS {
            let path = resolved.as_deref().unwrap_or(path);
            let (ancestor, entry) = path
                .ancestors()
                .find_map(|part| self.entries.get_key_value(part))?;
            match &entry.state {
                EntryState::Directory if ancestor == path => return Some(ancestor),
                EntryState::Link {
                    target: Some(target),
                    is_directory: Some(true),
                    ..
                } => {
                    if ancestor == path {
                        return Some(target);
                    }
                    resolved = Some(target.join(path.strip_prefix(ancestor).ok()?));
                }
                _ => return None,
            }
        }
        None
    }

    /// A selection can appear and disappear between equal scans. Compare the first scan
    /// after adoption with the worker's actual directory membership, not just the last poll.
    fn selection_changed(&self, scope: &WatchScope, observations: &[ObservedSelection]) -> bool {
        let covered = |path: &Path| {
            scope
                .targets
                .iter()
                .any(|target| target.recursive && target.contains(path, true))
                && !is_excluded_location(path, &scope.output_dir)
                && !scope.excludes_package_path(path, false)
        };
        let mut listings = HashMap::new();
        let mut expected = 0;
        for selection in observations {
            if !covered(&selection.directory) {
                continue;
            }
            let target = self.directory_target(&selection.directory);
            let DirectoryObservation::Listed { canonical, names } = &selection.observation else {
                if target.is_some() {
                    return true;
                }
                continue;
            };
            // A visible link can lead into a tree the poll does not enumerate.
            // Its target is observable, but the absence of its members is not.
            if target != Some(canonical.as_path()) {
                if target.is_some() || covered(canonical) {
                    return true;
                }
                continue;
            }
            if !matches!(
                self.entries.get(canonical).map(|entry| &entry.state),
                Some(EntryState::Directory)
            ) {
                continue;
            }
            let extension = selection.extension.as_str();
            if listings
                .insert((canonical.as_path(), extension), names)
                .is_none()
            {
                // A file can block a configured directory. The worker lists that
                // name, but the scan excludes it regardless of its current kind.
                let output = scope.output_dir.strip_prefix(canonical).ok();
                expected += names
                    .iter()
                    .filter(|name| {
                        let name = Path::new(name);
                        matches_file_pattern(name, extension)
                            && Some(name) != output
                            && !is_publication_path(name)
                            && !scope
                                .library_paths()
                                .any(|library| library.strip_prefix(canonical).ok() == Some(name))
                    })
                    .count();
            }
        }
        if listings.is_empty() {
            return false;
        }

        // Stage 0 sorted each listing by encoded name. Check membership as well as count
        // so replacing one member with another cannot look like an unchanged selection.
        let mut found = 0usize;
        for (path, entry) in &self.entries {
            if matches!(
                entry.state,
                EntryState::Directory
                    | EntryState::Link {
                        is_directory: Some(true),
                        ..
                    }
            ) {
                continue;
            }
            let Some(parent) = path.parent() else {
                continue;
            };
            let Some(extension) = path.extension().and_then(OsStr::to_str) else {
                continue;
            };
            let Some(names) = listings.get(&(parent, extension)) else {
                continue;
            };
            if !matches_file_pattern(path, extension) {
                continue;
            }
            let name = path.file_name().expect("a listed file has a name");
            if names
                .binary_search_by(|listed| listed.as_encoded_bytes().cmp(name.as_encoded_bytes()))
                .is_err()
            {
                // Only private targets have unknown kind. Dangling links still count.
                if matches!(
                    entry.state,
                    EntryState::Link {
                        is_directory: None,
                        ..
                    }
                ) {
                    continue;
                }
                return true;
            }
            found += 1;
        }
        found != expected
    }

    /// Apply the exclusions of a scope that replaced the scanned one, as a new scan would.
    fn narrow_to(&mut self, scope: &WatchScope) {
        self.entries.retain(|path, entry| {
            if is_excluded_location(path, &scope.output_dir)
                || scope.excludes_package_path(path, true)
            {
                return false;
            }
            if matches!(entry.state, EntryState::Link { .. })
                && scope
                    .resolve_watch_path(path)
                    .is_some_and(|target| scope.excludes_package_path(&target, true))
            {
                entry.interest = PathInterest::IfLookedUp;
            }
            true
        });
    }
}

fn matches_extension(path: &Path, extensions: &[String]) -> bool {
    path.extension().is_some_and(|extension| {
        extensions
            .iter()
            .any(|selected| extension == selected.as_str())
    })
}

/// Every path that was added, removed or changed between two scans.
///
/// An entry that ordinary watching covered in either scan keeps that interest. Replacing a file
/// or link with a directory is still a file or link change, not just a directory creation.
fn changed_entries<'a>(
    previous: &'a WatchSnapshot,
    current: &'a WatchSnapshot,
) -> impl Iterator<Item = (&'a Path, PathInterest, ChangedEntry)> {
    let added_or_changed = current.entries.iter().filter_map(|(path, entry)| {
        let known = previous.entries.get(path);
        if known.is_some_and(|known| known.state == entry.state) {
            return None;
        }
        let interest = if known.is_some_and(|known| known.interest == PathInterest::Always) {
            PathInterest::Always
        } else {
            entry.interest
        };
        let mut kind = entry.state.kind();
        if kind == ChangedEntry::Directory
            && let Some(known) = known
        {
            kind = match known.state.kind() {
                ChangedEntry::Directory => ChangedEntry::DirectoryEdit,
                previous => previous,
            };
        }
        Some((path.as_path(), interest, kind))
    });
    let removed = previous
        .entries
        .iter()
        .filter(|(path, _)| !current.entries.contains_key(*path))
        .map(|(path, entry)| (path.as_path(), entry.interest, entry.state.kind()));
    added_or_changed.chain(removed)
}

#[cfg(test)]
pub(super) fn detect_changes(previous: &WatchSnapshot, current: &WatchSnapshot) -> bool {
    previous.config != current.config
        || changed_entries(previous, current)
            .any(|(_, interest, _)| interest == PathInterest::Always)
}

/// The current filter of a session, shared with its backend.
struct WatchState {
    scope: Arc<WatchScope>,
    /// Files and links seen at candidate ancestors, for backends with untyped removal events.
    observed_output_blockers: HashSet<PathBuf>,
    /// Changes that only the finished build can judge. `None` while no build runs.
    deferred: Option<HashSet<(PathBuf, PathInterest, ChangedEntry)>>,
    pending_observations: Vec<ObservedSelection>,
}

impl WatchState {
    fn event_entry(&mut self, path: &Path, kind: EventKind) -> ChangedEntry {
        // The current entry cannot tell us what an earlier removal took away.
        let entry = match kind {
            EventKind::Remove(RemoveKind::Folder) => ChangedEntry::Directory,
            EventKind::Remove(RemoveKind::File | RemoveKind::Other) => ChangedEntry::File,
            EventKind::Remove(RemoveKind::Any)
            | EventKind::Modify(ModifyKind::Name(RenameMode::From)) => ChangedEntry::Missing,
            _ => match ChangedEntry::read(path) {
                ChangedEntry::Missing => match kind {
                    EventKind::Create(CreateKind::Folder) => ChangedEntry::Directory,
                    EventKind::Create(CreateKind::File | CreateKind::Other) => ChangedEntry::File,
                    _ => ChangedEntry::Missing,
                },
                entry => entry,
            },
        };
        if !self.scope.is_missing_output_ancestor(path) {
            return entry;
        }
        match entry {
            ChangedEntry::Missing if self.observed_output_blockers.remove(path) => {
                return ChangedEntry::File;
            }
            ChangedEntry::Directory => {
                if self.observed_output_blockers.remove(path) {
                    return ChangedEntry::File;
                }
                if matches!(
                    kind,
                    EventKind::Modify(
                        ModifyKind::Name(RenameMode::To | RenameMode::Both | RenameMode::Any)
                            | ModifyKind::Metadata(
                                notify::event::MetadataKind::Permissions
                                    | notify::event::MetadataKind::Any
                            )
                    )
                ) {
                    return ChangedEntry::DirectoryEdit;
                }
            }
            ChangedEntry::File | ChangedEntry::Link => {
                if kind.is_remove() {
                    self.observed_output_blockers.remove(path);
                } else {
                    self.observed_output_blockers.insert(path.to_path_buf());
                }
            }
            ChangedEntry::Missing | ChangedEntry::DirectoryEdit => {}
        }
        entry
    }

    /// Whether a change wakes the session now.
    ///
    /// A running build can still look up an entry that ordinary watching leaves out. The first
    /// one can also learn that a path belongs to a package library.
    fn admits(&mut self, path: &Path, interest: PathInterest, entry: ChangedEntry) -> bool {
        let must_wait = match interest {
            PathInterest::Never => return false,
            PathInterest::IfLookedUp => !self.scope.lookups.reach(path),
            PathInterest::Always => {
                // The config read by this build can choose a new output chain.
                self.deferred.is_some()
                    && (self.scope.provisional
                        || matches!(entry, ChangedEntry::Directory | ChangedEntry::Missing))
            }
        };
        if must_wait {
            if let Some(deferred) = &mut self.deferred {
                deferred.insert((path.to_path_buf(), interest, entry));
            }
            return false;
        }
        self.scope.observes_directory_change(path, entry)
    }
}

pub struct WatchSession {
    trigger: WatchTrigger,
    receiver: Receiver<()>,
    stop_signal: Arc<AtomicBool>,
    backend: WatchBackend,
    poll_interval: Duration,
    #[cfg(test)]
    start_for_adoption: fn(WatchScope, Duration) -> Self,
}

enum WatchBackend {
    Notify {
        _watcher: RecommendedWatcher,
    },
    Polling {
        join_handle: Option<JoinHandle<()>>,
    },
    #[cfg(test)]
    Manual,
}

impl WatchSession {
    pub fn start(scope: WatchScope, poll_interval: Duration) -> Self {
        Self::start_with_notify(scope, poll_interval, |scope, trigger, stop_signal| {
            // A removed NTFS ancestor can be reported under an unrecoverable
            // short alias. Scans use listed names, including during rollback.
            if cfg!(windows) && scope.first_missing_output_ancestor.is_some() {
                return None;
            }
            match start_notify_backend(scope, trigger, stop_signal) {
                Ok(watcher) => Some(watcher),
                Err(error) => {
                    say!(
                        Yellow "Dev server watch warning: notify backend unavailable, falling back to polling: ",
                        Yellow error.to_string()
                    );
                    None
                }
            }
        })
    }

    fn start_with_notify(
        scope: WatchScope,
        poll_interval: Duration,
        start_notify: impl FnOnce(
            &WatchScope,
            WatchTrigger,
            Arc<AtomicBool>,
        ) -> Option<RecommendedWatcher>,
    ) -> Self {
        let (trigger, receiver) = WatchTrigger::channel(scope.clone());
        let stop_signal = Arc::new(AtomicBool::new(false));

        let backend = match start_notify(&scope, trigger.clone(), Arc::clone(&stop_signal)) {
            Some(watcher) => WatchBackend::Notify { _watcher: watcher },
            None => {
                let join_handle =
                    start_polling_backend(trigger.clone(), Arc::clone(&stop_signal), poll_interval);
                WatchBackend::Polling {
                    join_handle: Some(join_handle),
                }
            }
        };

        Self {
            trigger,
            receiver,
            stop_signal,
            backend,
            poll_interval,
            #[cfg(test)]
            start_for_adoption: Self::start,
        }
    }

    pub fn current_revision(&self) -> u64 {
        self.trigger.revision.load(Ordering::Relaxed)
    }

    pub(super) fn queue_reconciliation(&self) {
        self.trigger.notify_change();
    }

    #[cfg(test)]
    pub fn scope(&self) -> Arc<WatchScope> {
        self.trigger.scope()
    }

    /// Start deferring changes that this build will judge. Returns the revision it includes.
    pub(super) fn begin_build(&self) -> u64 {
        self.trigger.state().deferred = Some(HashSet::new());
        self.current_revision()
    }

    /// Apply the coverage and lookups of a finished build.
    ///
    /// Returns whether a change could have passed unnoticed while it ran. A build without a scope
    /// failed before discovery or hit a compiler bug, so the session keeps its previous scope.
    pub(super) fn finish_build(&mut self, scope: Option<WatchScope>) -> bool {
        let mut state = self.trigger.state();
        let deferred = state.deferred.take().unwrap_or_default();
        let is_covered = scope
            .as_ref()
            .is_none_or(|scope| state.scope.already_covers(scope));
        let restart_scope = match scope {
            Some(mut scope)
                if self.is_manual()
                    || (is_covered
                        && !(cfg!(windows)
                            && scope.first_missing_output_ancestor.is_some()
                            && matches!(self.backend, WatchBackend::Notify { .. }))) =>
            {
                // Names seen under the old scope still explain removals reported later.
                scope.observed_library_spellings =
                    Arc::clone(&state.scope.observed_library_spellings);
                scope.remember_present_library_spellings();
                state
                    .observed_output_blockers
                    .retain(|path| scope.is_missing_output_ancestor(path));
                let observations = std::mem::take(&mut scope.lookups.observations);
                if !matches!(self.backend, WatchBackend::Notify { .. }) {
                    state.pending_observations = observations;
                }
                state.scope = Arc::new(scope);
                None
            }
            other => other,
        };
        let Some(scope) = restart_scope else {
            let config = state.scope.config_fingerprint().ok().flatten();
            return !is_covered
                || deferred
                    .iter()
                    .any(|(path, interest, entry)| match interest {
                        PathInterest::IfLookedUp => state.scope.lookups.reach(path),
                        PathInterest::Always => state.scope.observes(path, config.as_ref(), *entry),
                        PathInterest::Never => false,
                    });
        };
        drop(state);
        #[cfg(test)]
        let start = self.start_for_adoption;
        #[cfg(not(test))]
        let start = Self::start;
        *self = start(scope, self.poll_interval);
        true
    }

    #[cfg(test)]
    fn is_manual(&self) -> bool {
        matches!(self.backend, WatchBackend::Manual)
    }

    #[cfg(not(test))]
    fn is_manual(&self) -> bool {
        false
    }

    pub fn wait_for_stable_change(&self, last_seen_revision: u64) -> io::Result<u64> {
        self.wait_for_stable_change_with(
            last_seen_revision,
            || {
                self.receiver.recv().map_err(|_| {
                    io::Error::other("Dev server watch session closed while waiting for changes")
                })
            },
            #[cfg(test)]
            None,
        )
    }

    fn wait_for_stable_change_with(
        &self,
        last_seen_revision: u64,
        mut receive_idle_wakeup: impl FnMut() -> io::Result<()>,
        #[cfg(test)] remaining: Option<&dyn Fn() -> Duration>,
    ) -> io::Result<u64> {
        while self.current_revision() <= last_seen_revision {
            receive_idle_wakeup()?;
        }

        loop {
            #[cfg(test)]
            if remaining.is_some_and(|remaining| remaining() < WATCH_DEBOUNCE_WINDOW) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "watch changes did not settle",
                ));
            }
            match self.receiver.recv_timeout(WATCH_DEBOUNCE_WINDOW) {
                Ok(()) => continue,
                Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {
                    return Ok(self.current_revision());
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn start_native_for_test(scope: WatchScope, poll_interval: Duration) -> Self {
        let mut session = Self::start(scope, poll_interval);
        assert!(
            matches!(session.backend, WatchBackend::Notify { .. }),
            "native notify registration must succeed instead of falling back to polling"
        );
        session.start_for_adoption = Self::start_native_for_test;
        session
    }

    #[cfg(test)]
    pub(super) fn start_polling_for_test(scope: WatchScope, poll_interval: Duration) -> Self {
        let mut session = Self::start_with_notify(scope, poll_interval, |_, _, _| None);
        session.start_for_adoption = Self::start_polling_for_test;
        session
    }

    #[cfg(test)]
    pub(super) fn manual(scope: WatchScope) -> (Self, WatchTrigger) {
        let (trigger, receiver) = WatchTrigger::channel(scope);
        let stop_signal = Arc::new(AtomicBool::new(false));
        let session = Self {
            trigger: trigger.clone(),
            receiver,
            stop_signal,
            backend: WatchBackend::Manual,
            poll_interval: Duration::ZERO,
            start_for_adoption: Self::start,
        };
        (session, trigger)
    }
}

impl Drop for WatchSession {
    fn drop(&mut self) {
        self.stop_signal.store(true, Ordering::Relaxed);
        if let WatchBackend::Polling { join_handle } = &mut self.backend
            && let Some(join_handle) = join_handle.take()
            && join_handle.join().is_err()
        {
            // A polling worker that panicked stopped watching for changes. Discarding the join
            // result would leave the dev server reporting a live watch it does not have.
            say!(Yellow "Dev server watch warning: the polling worker panicked and stopped watching.");
        }
    }
}

/// The revision and its coalescing wakeup always travel together.
///
/// The filter is shared too, so an event is either judged by the new scope or deferred to it,
/// never lost between the two.
#[derive(Clone)]
pub(super) struct WatchTrigger {
    revision: Arc<AtomicU64>,
    sender: SyncSender<()>,
    state: Arc<Mutex<WatchState>>,
}

impl WatchTrigger {
    fn channel(scope: WatchScope) -> (Self, Receiver<()>) {
        let (sender, receiver) = mpsc::sync_channel(1);
        (
            Self {
                revision: Arc::new(AtomicU64::new(0)),
                sender,
                state: Arc::new(Mutex::new(WatchState {
                    scope: Arc::new(scope),
                    observed_output_blockers: HashSet::new(),
                    deferred: None,
                    pending_observations: Vec::new(),
                })),
            },
            receiver,
        )
    }

    fn state(&self) -> MutexGuard<'_, WatchState> {
        self.state.lock().expect("watch filter lock")
    }

    fn scope(&self) -> Arc<WatchScope> {
        Arc::clone(&self.state().scope)
    }

    pub(super) fn notify_change(&self) {
        self.revision.fetch_add(1, Ordering::Relaxed);
        let _ = self.sender.try_send(());
    }

    pub(super) fn dispatch_event(&self, event: &Event, config: &mut Option<ConfigFingerprint>) {
        if !is_actionable_event(event) {
            return;
        }
        let mut state = self.state();
        let scope = Arc::clone(&state.scope);
        let mut changed = false;
        if let Ok(current) = scope.config_fingerprint()
            && current != *config
        {
            *config = current;
            changed = true;
        }
        for path in &event.paths {
            let entry = state.event_entry(path, event.kind);
            let interest = scope.path_interest(path, config.as_ref(), entry);
            changed |= state.admits(path, interest, entry);
        }
        drop(state);
        if changed {
            self.notify_change();
        }
    }

    /// Compare a scan of `scope` with the previous one, then move both on to the current scope.
    pub(super) fn dispatch_poll(
        &self,
        scope: &mut Arc<WatchScope>,
        previous: &mut WatchSnapshot,
        mut current: WatchSnapshot,
    ) {
        let mut state = self.state();
        if !scope.excludes_same_trees(&state.scope) {
            previous.narrow_to(&state.scope);
            current.narrow_to(&state.scope);
        }
        let mut changed = previous.config != current.config;
        #[cfg(windows)]
        {
            // Membership in a private or hidden output directory is not input. Compare
            // policies only at directories present in both scans.
            changed |= current.output_policies.iter().any(|(path, policy)| {
                previous
                    .output_policies
                    .get(path)
                    .is_some_and(|previous| previous != policy)
            });
        }
        for (path, interest, entry) in changed_entries(previous, &current) {
            changed |= state.admits(path, interest, entry);
        }
        *scope = Arc::clone(&state.scope);
        let observations = std::mem::take(&mut state.pending_observations);
        drop(state);
        if !changed && !observations.is_empty() {
            changed = current.selection_changed(scope, &observations);
        }
        *previous = current;
        if changed {
            self.notify_change();
        }
    }
}

fn start_notify_backend(
    scope: &WatchScope,
    trigger: WatchTrigger,
    stop_signal: Arc<AtomicBool>,
) -> notify::Result<RecommendedWatcher> {
    scope.remember_present_library_spellings();
    let callback_stop_signal = stop_signal;
    let mut config = scope.config_fingerprint().ok().flatten();

    // Match polling's physical traversal. Following directory links can
    // report private-target events under a looked-up authored link name.
    let mut watcher = RecommendedWatcher::new(
        move |event_result: notify::Result<Event>| {
            if callback_stop_signal.load(Ordering::Relaxed) {
                return;
            }

            let Ok(event) = event_result else {
                return;
            };
            trigger.dispatch_event(&event, &mut config);
        },
        notify::Config::default().with_follow_symlinks(false),
    )?;

    for target in &scope.targets {
        let recursive_mode = if target.recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        watcher.watch(&target.watch_path, recursive_mode)?;
    }
    scope.remember_present_library_spellings();

    Ok(watcher)
}

fn start_polling_backend(
    trigger: WatchTrigger,
    stop_signal: Arc<AtomicBool>,
    poll_interval: Duration,
) -> JoinHandle<()> {
    let mut scope = trigger.scope();
    let mut known_fingerprints = match collect_fingerprints(&scope) {
        Ok(fingerprints) => fingerprints,
        Err(error) => {
            say!(
                Yellow "Dev server watch warning: failed to collect initial polling fingerprints: ",
                Yellow error.to_string()
            );
            WatchSnapshot::default()
        }
    };
    thread::spawn(move || {
        while !stop_signal.load(Ordering::Relaxed) {
            thread::sleep(poll_interval);

            let current_fingerprints = match collect_fingerprints(&scope) {
                Ok(fingerprints) => fingerprints,
                Err(error) => {
                    say!(
                        Yellow "Dev server watch warning: polling scan failed: ",
                        Yellow error.to_string()
                    );
                    continue;
                }
            };

            trigger.dispatch_poll(&mut scope, &mut known_fingerprints, current_fingerprints);
        }
    })
}

fn is_actionable_event(event: &Event) -> bool {
    matches!(
        event.kind,
        EventKind::Any | EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    )
}

/// Builds a [`FileFingerprint`] from a modification-time result and length.
///
/// WHAT: converts `metadata.modified()` into a fingerprint, propagating timestamp-read failures
/// instead of silently falling back to the Unix epoch.
/// WHY: an epoch sentinel could make a failed timestamp read look identical to a real file whose
/// modification time is genuinely the epoch, hiding same-length edits or read errors. Passing the
/// `modified` result in (rather than `&fs::Metadata`) lets tests inject a synthetic failure
/// without platform-specific tricks that coerce a real file's metadata into failing.
fn fingerprint_from_modified(
    modified: io::Result<SystemTime>,
    len: u64,
    path: &Path,
) -> io::Result<FileFingerprint> {
    Ok(FileFingerprint {
        modified: modified.map_err(|error| fingerprint_timestamp_error(path, error))?,
        len,
    })
}

/// Wraps a modification-time read failure with the affected path while preserving the underlying
/// [`io::ErrorKind`].
fn fingerprint_timestamp_error(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!(
            "dev-server watch: failed to read modification time for {}: {error}",
            portable_path_text(path)
        ),
    )
}

pub fn collect_fingerprints(scope: &WatchScope) -> io::Result<WatchSnapshot> {
    let mut snapshot = WatchSnapshot {
        config: scope.config_fingerprint()?,
        entries: HashMap::new(),
        #[cfg(windows)]
        output_policies: collect_output_directory_policies(scope),
    };

    for target in &scope.targets {
        if let Some(interest_path) = &target.interest_path {
            collect_exact_path_fingerprint(interest_path, scope, &mut snapshot.entries)?;
            continue;
        }

        collect_directory_fingerprints(target, scope, &mut snapshot)?;
    }

    Ok(snapshot)
}

#[cfg(windows)]
#[derive(PartialEq, Eq)]
struct OutputDirectoryPolicy {
    attributes: u32,
    security: Result<Vec<u32>, u32>,
}

#[cfg(windows)]
fn collect_output_directory_policies(
    scope: &WatchScope,
) -> HashMap<PathBuf, OutputDirectoryPolicy> {
    use std::os::windows::fs::MetadataExt;

    // Polling may replace short-name notifications on Windows. Query only the
    // output chain, including hidden parents where publication checks inheritance.
    scope
        .output_dir
        .ancestors()
        .take_while(|path| {
            scope
                .targets
                .iter()
                .any(|target| path.starts_with(&target.watch_path))
        })
        .filter(|path| !is_publication_path(path))
        .filter_map(|path| {
            let metadata = path.symlink_metadata().ok().filter(fs::Metadata::is_dir)?;
            let policy = OutputDirectoryPolicy {
                attributes: metadata.file_attributes(),
                security: directory_security(path),
            };
            Some((path.to_path_buf(), policy))
        })
        .collect()
}

#[cfg(windows)]
fn directory_security(path: &Path) -> Result<Vec<u32>, u32> {
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError};
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, GetFileSecurityW,
        OWNER_SECURITY_INFORMATION,
    };

    const SECURITY: u32 =
        OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut needed = 0;
    // SAFETY: the path is NUL-terminated and the zero-length query returns the required size.
    unsafe { GetFileSecurityW(name.as_ptr(), SECURITY, ptr::null_mut(), 0, &mut needed) };
    // SAFETY: this reads the thread-local error from the size query.
    let status = unsafe { GetLastError() };
    if status != ERROR_INSUFFICIENT_BUFFER {
        return Err(status);
    }

    // Windows writes a self-relative descriptor. A word buffer supplies its alignment and
    // zero-initialises any trailing bytes included in the comparison.
    let mut descriptor = vec![0_u32; (needed as usize).div_ceil(size_of::<u32>())];
    // SAFETY: the live buffer is aligned and has at least the advertised byte length.
    if unsafe {
        GetFileSecurityW(
            name.as_ptr(),
            SECURITY,
            descriptor.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        // SAFETY: this reads the thread-local error from the descriptor query.
        return Err(unsafe { GetLastError() });
    }
    Ok(descriptor)
}

fn collect_exact_path_fingerprint(
    target_path: &Path,
    scope: &WatchScope,
    entries: &mut HashMap<PathBuf, WatchedEntry>,
) -> io::Result<()> {
    if should_ignore_path(target_path, &scope.output_dir)
        || scope.excludes_package_path(target_path, false)
        || scope.resolve_watch_path(target_path).is_some_and(|path| {
            is_publication_path(&path) || scope.excludes_package_path(&path, false)
        })
    {
        return Ok(());
    }

    record_file_fingerprint(target_path, fs::metadata(target_path), entries)
}

fn record_file_fingerprint(
    target_path: &Path,
    metadata: io::Result<fs::Metadata>,
    entries: &mut HashMap<PathBuf, WatchedEntry>,
) -> io::Result<()> {
    let metadata = match metadata {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };

    let fingerprint = fingerprint_from_modified(metadata.modified(), metadata.len(), target_path)?;
    entries.insert(
        target_path.to_path_buf(),
        WatchedEntry {
            state: EntryState::File(fingerprint),
            interest: PathInterest::Always,
        },
    );

    Ok(())
}

fn collect_directory_fingerprints(
    target: &WatchTarget,
    scope: &WatchScope,
    snapshot: &mut WatchSnapshot,
) -> io::Result<()> {
    if !target.watch_path.exists() {
        return Ok(());
    }

    let mut stack = vec![(target.watch_path.clone(), PathInterest::Always)];
    while let Some((dir_path, interest)) = stack.pop() {
        if is_excluded_location(&dir_path, &scope.output_dir)
            || scope.excludes_package_path(&dir_path, true)
        {
            continue;
        }
        let Some(entries) = scanned(fs::read_dir(&dir_path), interest)? else {
            continue;
        };
        snapshot.entries.insert(
            dir_path,
            WatchedEntry {
                state: EntryState::Directory,
                interest,
            },
        );

        for entry_result in entries {
            let Some(entry) = scanned(entry_result, interest)? else {
                continue;
            };
            let path = entry.path();
            if is_excluded_location(&path, &scope.output_dir)
                || scope.excludes_package_path(&path, false)
            {
                continue;
            }
            let Some(metadata) = scanned(entry.metadata(), interest)? else {
                continue;
            };
            let interest = if is_editor_temporary(&path) {
                PathInterest::IfLookedUp
            } else {
                interest
            };
            if metadata.is_dir() {
                if target.recursive && !target.hides(&path, true) {
                    stack.push((path, interest));
                }
                continue;
            }
            // The config fingerprint owns file-shaped entries. A directory alias
            // can also be the parent of a selection, just like an ordinary directory.
            let config_entry = scope.config_entry.as_deref() == Some(path.as_path());
            if config_entry && !metadata.is_symlink() {
                continue;
            }

            let fingerprint =
                fingerprint_from_modified(metadata.modified(), metadata.len(), &path)?;
            let entry = if metadata.is_symlink() {
                let canonical = scope.resolve_watch_path(&path);
                let private_target = canonical.as_deref().is_some_and(is_publication_path);
                let is_directory = !private_target && path.is_dir();
                // The library check above trusts the listed spelling. A link can hide behind a
                // different case.
                if (config_entry && !is_directory)
                    || scope.excludes_package_path(&path, true)
                    || target.hides(&path, is_directory)
                {
                    continue;
                }
                let leads_to_excluded_tree = private_target
                    || canonical.as_deref().is_some_and(|canonical| {
                        scope.excludes_package_path(canonical, false)
                            || target.hides(canonical, is_directory)
                    });
                // Keep an authored link that a file lookup can reject or later repair. A
                // private target's appearance or disappearance is not a change to the link.
                WatchedEntry {
                    state: EntryState::Link {
                        fingerprint,
                        is_directory: (!private_target).then_some(is_directory),
                        target: if private_target {
                            None
                        } else {
                            path.canonicalize().ok()
                        },
                    },
                    interest: if leads_to_excluded_tree {
                        PathInterest::IfLookedUp
                    } else {
                        interest
                    },
                }
            } else {
                WatchedEntry {
                    state: EntryState::File(fingerprint),
                    interest,
                }
            };
            snapshot.entries.insert(path, entry);
        }
    }

    Ok(())
}

/// The value a scan read, or `None` for an entry it can leave out.
///
/// Files can vanish mid-scan. An unreadable editor directory must not stop ordinary watching.
fn scanned<T>(result: io::Result<T>, interest: PathInterest) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound || interest == PathInterest::IfLookedUp =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn should_ignore_path(path: &Path, output_dir: &Path) -> bool {
    is_excluded_location(path, output_dir) || is_editor_temporary(path)
}

fn is_excluded_location(path: &Path, output_dir: &Path) -> bool {
    path.starts_with(output_dir)
        || is_publication_path(path)
        || path
            .components()
            .any(|component| component.as_os_str() == OsStr::new(".git"))
}

fn is_editor_temporary(path: &Path) -> bool {
    path.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(is_editor_temporary_name)
}

fn is_editor_temporary_name(name: &str) -> bool {
    name == ".DS_Store"
        || name.starts_with(".#")
        || (name.starts_with('#') && name.ends_with('#'))
        || name.ends_with('~')
        || name.ends_with(".swp")
        || name.ends_with(".swo")
        || name.ends_with(".swx")
        || name.ends_with(".tmp")
        || name.ends_with(".temp")
}

fn canonical_if_exists(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
#[path = "tests/watch_tests.rs"]
mod tests;
