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

use crate::build_system::create_project_modules::resource_inputs::FileLookup;
use crate::build_system::package_libraries::ValidatedPackageLibrary;
use crate::build_system::path_validation::exact_entry_exists;
use crate::compiler_frontend::paths::path_normalization::directory_name_is_hidden;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::projects::settings::{CONFIG_FILE_NAME, Config};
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
        let mut scope = Self {
            output_dir: canonical_if_exists(output_dir),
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
        self.observes(path, self.config_fingerprint().ok().flatten().as_ref())
    }

    fn observes(&self, path: &Path, config: Option<&ConfigFingerprint>) -> bool {
        match self.path_interest(path, config) {
            PathInterest::Always => true,
            PathInterest::IfLookedUp => self.lookups.reach(path),
            PathInterest::Never => false,
        }
    }

    fn path_interest(&self, path: &Path, config: Option<&ConfigFingerprint>) -> PathInterest {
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
        let is_directory = path.is_dir();
        let mut interest = PathInterest::Never;
        for target in &self.targets {
            if !target.contains(path, is_directory) {
                continue;
            }
            if !is_editor_temporary(path)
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

    /// The physical path behind an entry. A missing target only matters to a library exclusion.
    fn resolve_watch_path(&self, path: &Path) -> Option<PathBuf> {
        match path.canonicalize() {
            Ok(canonical) => Some(canonical),
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && !self.package_libraries.is_empty() =>
            {
                canonicalize_missing_watch_path(path)
            }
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
        let Some(entry) = self.config_entry.as_deref() else {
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
        let authored = fingerprint_from_modified(metadata.modified(), metadata.len(), entry)?;
        let target = if metadata.is_symlink()
            && entry.parent().is_some_and(|parent| {
                exact_entry_exists(parent, CONFIG_FILE_NAME.as_ref()).unwrap_or(false)
            }) {
            entry
                .canonicalize()
                .ok()
                .filter(|target| entry.parent().is_some_and(|root| target.starts_with(root)))
        } else {
            None
        };
        let target = if let Some(target) = target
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

/// The file names one build looked up, under each spelling a filesystem event can report.
#[derive(Debug, Clone, Default)]
pub(super) struct WatchedLookups {
    /// Every looked-up name with the directories that lead to it.
    names: HashSet<PathBuf>,
    /// The extensions selected directly inside each directory.
    matches: HashMap<PathBuf, Vec<String>>,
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
                } => (directory, Some(extension)),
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
                .zip(path.extension())
                .is_some_and(|(extensions, extension)| {
                    extensions
                        .iter()
                        .any(|selected| extension == selected.as_str())
                })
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

/// A removal can leave a dangling alias as the deepest existing ancestor. Retain the alias
/// target and the missing suffix so notify filtering still sees the library boundary.
fn canonicalize_missing_watch_path(path: &Path) -> Option<PathBuf> {
    let mut resolved_alias = None;
    'resolve: for _ in 0..=MAX_SYMLINK_FOLLOWS {
        let path = resolved_alias.as_deref().unwrap_or(path);
        for ancestor in path.ancestors() {
            match ancestor.canonicalize() {
                Ok(canonical) if ancestor == path => return Some(canonical),
                Ok(canonical) => return Some(canonical.join(path.strip_prefix(ancestor).ok()?)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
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
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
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
/// Directories count because a pattern can depend on one that holds no files. Links count even
/// when they lead nowhere, because a pattern reports them.
#[derive(Default)]
pub struct WatchSnapshot {
    config: Option<ConfigFingerprint>,
    entries: HashMap<PathBuf, WatchedEntry>,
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
    },
}

impl WatchSnapshot {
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

/// Every path that was added, removed or changed between two scans.
///
/// An entry that ordinary watching covered in either scan keeps that interest.
fn changed_entries<'a>(
    previous: &'a WatchSnapshot,
    current: &'a WatchSnapshot,
) -> impl Iterator<Item = (&'a Path, PathInterest)> {
    let added_or_changed = current.entries.iter().filter_map(|(path, entry)| {
        let interest = match previous.entries.get(path) {
            Some(known) if known.state == entry.state => return None,
            Some(known) if known.interest == PathInterest::Always => PathInterest::Always,
            _ => entry.interest,
        };
        Some((path.as_path(), interest))
    });
    let removed = previous
        .entries
        .iter()
        .filter(|(path, _)| !current.entries.contains_key(*path))
        .map(|(path, entry)| (path.as_path(), entry.interest));
    added_or_changed.chain(removed)
}

#[cfg(test)]
pub(super) fn detect_changes(previous: &WatchSnapshot, current: &WatchSnapshot) -> bool {
    previous.config != current.config
        || changed_entries(previous, current).any(|(_, interest)| interest == PathInterest::Always)
}

/// The current filter of a session, shared with its backend.
struct WatchState {
    scope: Arc<WatchScope>,
    /// Changes that only the finished build can judge. `None` while no build runs.
    deferred: Option<HashSet<(PathBuf, PathInterest)>>,
}

impl WatchState {
    /// Whether a change wakes the session now.
    ///
    /// A running build can still look up an entry that ordinary watching leaves out. The first
    /// one can also learn that a path belongs to a package library.
    fn admits(&mut self, path: &Path, interest: PathInterest) -> bool {
        let must_wait = match interest {
            PathInterest::Never => return false,
            PathInterest::IfLookedUp => !self.scope.lookups.reach(path),
            PathInterest::Always => self.scope.provisional && self.deferred.is_some(),
        };
        if must_wait && let Some(deferred) = &mut self.deferred {
            deferred.insert((path.to_path_buf(), interest));
        }
        !must_wait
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
            Some(mut scope) if is_covered || self.is_manual() => {
                // Names seen under the old scope still explain removals reported later.
                scope.observed_library_spellings =
                    Arc::clone(&state.scope.observed_library_spellings);
                scope.remember_present_library_spellings();
                state.scope = Arc::new(scope);
                None
            }
            other => other,
        };
        let Some(scope) = restart_scope else {
            let config = state.scope.config_fingerprint().ok().flatten();
            return !is_covered
                || deferred.iter().any(|(path, interest)| match interest {
                    PathInterest::IfLookedUp => state.scope.lookups.reach(path),
                    PathInterest::Always => state.scope.observes(path, config.as_ref()),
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
                    deferred: None,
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
            let interest = scope.path_interest(path, config.as_ref());
            changed |= state.admits(path, interest);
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
        *scope = Arc::clone(&state.scope);
        let mut changed = previous.config != current.config;
        for (path, interest) in changed_entries(previous, &current) {
            changed |= state.admits(path, interest);
        }
        drop(state);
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

    let mut watcher = notify::recommended_watcher(move |event_result: notify::Result<Event>| {
        if callback_stop_signal.load(Ordering::Relaxed) {
            return;
        }

        let Ok(event) = event_result else {
            return;
        };
        trigger.dispatch_event(&event, &mut config);
    })?;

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
        ..WatchSnapshot::default()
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

fn collect_exact_path_fingerprint(
    target_path: &Path,
    scope: &WatchScope,
    entries: &mut HashMap<PathBuf, WatchedEntry>,
) -> io::Result<()> {
    if should_ignore_path(target_path, &scope.output_dir)
        || scope.excludes_package_path(target_path, false)
        || (!scope.package_libraries.is_empty()
            && target_path
                .canonicalize()
                .is_ok_and(|path| scope.excludes_package_path(&path, false)))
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
            if scope.config_entry.as_deref() == Some(path.as_path()) {
                continue;
            }

            let fingerprint =
                fingerprint_from_modified(metadata.modified(), metadata.len(), &path)?;
            let entry = if metadata.is_symlink() {
                let is_directory = path.is_dir();
                // The library check above trusts the listed spelling. A link can hide behind a
                // different case.
                if scope.excludes_package_path(&path, true) || target.hides(&path, is_directory) {
                    continue;
                }
                let leads_to_excluded_tree =
                    scope.resolve_watch_path(&path).is_some_and(|canonical| {
                        scope.excludes_package_path(&canonical, false)
                            || target.hides(&canonical, is_directory)
                    });
                WatchedEntry {
                    state: EntryState::Link {
                        fingerprint,
                        target: path.canonicalize().ok(),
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
