//! Tests for dev-server watch scope derivation and change detection helpers.

#[cfg(unix)]
use super::ConfigFingerprint;
use super::{
    EntryState, FileFingerprint, PathInterest, WatchScope, WatchSession, WatchSnapshot,
    WatchTarget, WatchedEntry, WatchedLookups, collect_fingerprints, detect_changes,
    fingerprint_from_modified, fingerprint_timestamp_error, should_ignore_path,
};
use crate::build_system::create_project_modules::resource_inputs::FileLookup;
use crate::build_system::package_libraries::validate_package_libraries;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::settings::{CONFIG_FILE_NAME, Config};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant, SystemTime};

#[cfg(unix)]
impl WatchScope {
    /// Judge one event the way a running session does.
    pub(in crate::projects::dev_server) fn watches_event(
        &self,
        event: &notify::Event,
        config: &mut Option<ConfigFingerprint>,
    ) -> bool {
        let (session, trigger) = WatchSession::manual(self.clone());
        trigger.dispatch_event(event, config);
        session.current_revision() > 0
    }
}

impl WatchSession {
    /// Make the test edit only once the production wait observes an idle revision.
    pub(in crate::projects::dev_server) fn wait_for_stable_change_after_edit(
        &self,
        last_seen_revision: u64,
        edit: impl FnOnce(),
    ) -> io::Result<u64> {
        let mut edit = Some(edit);
        let revision = self.wait_with_deadline(last_seen_revision, || {
            if let Some(edit) = edit.take() {
                edit();
            }
        })?;
        if edit.is_some() {
            return Err(io::Error::other(
                "watch revision advanced before the idle edit",
            ));
        }
        Ok(revision)
    }

    pub(in crate::projects::dev_server) fn wait_for_stable_change_within_deadline(
        &self,
        last_seen_revision: u64,
    ) -> io::Result<u64> {
        self.wait_with_deadline(last_seen_revision, || {})
    }

    fn wait_with_deadline(
        &self,
        last_seen_revision: u64,
        mut on_idle: impl FnMut(),
    ) -> io::Result<u64> {
        let deadline =
            Instant::now() + crate::compiler_tests::test_support::WORKER_COMPLETION_DEADLINE;
        let remaining = || deadline.saturating_duration_since(Instant::now());
        self.wait_for_stable_change_with(
            last_seen_revision,
            || {
                on_idle();
                self.receiver.recv_timeout(remaining()).map_err(|error| {
                    let kind = match error {
                        RecvTimeoutError::Timeout => io::ErrorKind::TimedOut,
                        RecvTimeoutError::Disconnected => io::ErrorKind::BrokenPipe,
                    };
                    io::Error::new(kind, error)
                })
            },
            Some(&remaining),
        )
    }
}

fn file_entry(modified: SystemTime, len: u64) -> WatchedEntry {
    WatchedEntry {
        state: EntryState::File(FileFingerprint { modified, len }),
        interest: PathInterest::Always,
    }
}

fn file_fingerprint(snapshot: &WatchSnapshot, path: &Path) -> FileFingerprint {
    match snapshot.entries.get(path).map(|entry| &entry.state) {
        Some(EntryState::File(fingerprint)) => *fingerprint,
        _ => panic!("{} should be fingerprinted as a file", path.display()),
    }
}

#[test]
fn detects_added_and_removed_files() {
    let mut previous = WatchSnapshot::default();
    let mut current = WatchSnapshot::default();
    let path_a = PathBuf::from("a.moth");
    let path_b = PathBuf::from("b.moth");

    previous
        .entries
        .insert(path_a.clone(), file_entry(SystemTime::UNIX_EPOCH, 10));
    current
        .entries
        .insert(path_a, file_entry(SystemTime::UNIX_EPOCH, 10));
    current
        .entries
        .insert(path_b, file_entry(SystemTime::UNIX_EPOCH, 1));

    assert!(detect_changes(&previous, &current));
}

#[test]
fn detects_modified_file_fingerprints() {
    let path = PathBuf::from("test.moth");
    let mut previous = WatchSnapshot::default();
    let mut current = WatchSnapshot::default();

    previous
        .entries
        .insert(path.clone(), file_entry(SystemTime::UNIX_EPOCH, 5));
    current.entries.insert(
        path,
        file_entry(SystemTime::UNIX_EPOCH + Duration::from_secs(1), 5),
    );

    assert!(detect_changes(&previous, &current));
}

#[test]
fn hidden_directories_are_unwatched_but_underscore_files_stay_watched() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp
        .path()
        .canonicalize()
        .expect("temp root should canonicalize");
    fs::create_dir_all(root.join("_private")).expect("should create hidden directory");
    fs::write(root.join("_private/hidden.moth"), "").expect("should write hidden source");
    fs::write(root.join("_helper.moth"), "").expect("should write underscore helper");

    let scope = WatchScope::derive(&root, None, &root.join("_dev"));
    assert!(
        scope.watches_path(&root.join("_helper.moth")),
        "an underscore-prefixed file in a visible directory remains watched"
    );
    assert!(
        !scope.watches_path(&root.join("_private/hidden.moth")),
        "a hidden directory stays excluded from notifications"
    );

    let fingerprints = collect_fingerprints(&scope)
        .expect("scanner should complete")
        .entries;
    assert!(
        fingerprints.contains_key(&root.join("_helper.moth")),
        "polling must fingerprint underscore-prefixed files"
    );
    assert!(
        !fingerprints.contains_key(&root.join("_private/hidden.moth")),
        "polling must not fingerprint hidden directories"
    );

    let private = root.join("_private");
    assert!(!scope.watches_path(&private));
    fs::remove_dir_all(&private).expect("should remove hidden directory");
    assert!(
        scope.watches_path(&private),
        "a removed path has no terminal directory classification"
    );
    assert!(
        !scope.watches_path(&private.join("hidden.moth")),
        "a missing path still excludes hidden ancestors"
    );
}

/// Both dispatchers observe membership and ordinary resource edits, but not output writes.
#[test]
fn resource_root_rename_and_output_dispatch_in_notify_and_polling() {
    use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
    use notify::{Event, EventKind};

    let temp = tempfile::tempdir().expect("should create temp dir");
    let root = temp.path().canonicalize().expect("canonical project root");
    let output = root.join("_dev");
    fs::create_dir(&output).expect("create output");
    fs::create_dir_all(root.join("examples/posts")).expect("create shared subdirectory");
    fs::write(root.join("examples/@resources.moth"), "").expect("mark shared root");
    fs::write(root.join("examples/posts/a.mtf"), "").expect("write original match");
    let (session, trigger) = WatchSession::manual(WatchScope::derive(&root, None, &output));
    let mut scope = session.scope();
    let mut config = scope.config_fingerprint().expect("notify baseline");
    let mut before = collect_fingerprints(&scope).expect("polling baseline");
    let expect_wake = |observed, context: &str| {
        let expected = if observed {
            Ok(())
        } else {
            Err(std::sync::mpsc::TryRecvError::Empty)
        };
        assert_eq!(session.receiver.try_recv(), expected, "{context}");
    };

    type Change = fn(&Path);
    let changes: [(&str, EventKind, Change); 5] = [
        (
            "examples/posts/b.mtf",
            EventKind::Modify(ModifyKind::Name(RenameMode::To)),
            |path| fs::rename(path.with_file_name("a.mtf"), path).unwrap(),
        ),
        (
            "examples/posts/note.txt",
            EventKind::Create(CreateKind::File),
            |path| fs::write(path, "").unwrap(),
        ),
        (
            "_dev/index.html",
            EventKind::Create(CreateKind::File),
            |path| fs::write(path, "").unwrap(),
        ),
        (
            "examples/posts/note.txt",
            EventKind::Remove(RemoveKind::File),
            |path| fs::remove_file(path).unwrap(),
        ),
        (
            "examples/posts/b.mtf",
            EventKind::Remove(RemoveKind::File),
            |path| fs::remove_file(path).unwrap(),
        ),
    ];
    for (relative, kind, change) in changes {
        let path = root.join(relative);
        let observed = !path.starts_with(&output);
        change(&path);
        let after = collect_fingerprints(&scope).expect("poll after change");
        trigger.dispatch_poll(&mut scope, &mut before, after);
        expect_wake(observed, relative);
        let unchanged = collect_fingerprints(&scope).unwrap();
        trigger.dispatch_poll(&mut scope, &mut before, unchanged);
        expect_wake(false, "unchanged follow-up poll");
        trigger.dispatch_event(&Event::new(kind).add_path(path), &mut config);
        expect_wake(observed, relative);
    }
}

/// The scope a build reports once its config admits the default package library.
fn scope_after_build(root: &Path, lookups: Vec<FileLookup>) -> WatchScope {
    let mut config = Config::new(root.to_path_buf());
    config.validated_package_libraries =
        validate_package_libraries(root, None, None, None, &mut StringTable::new())
            .expect("default library validates");
    let mut scope = WatchScope::derive(root, Some(&config), &root.join("_dev"));
    scope.lookups = WatchedLookups::resolve(lookups);
    scope
}

/// Both dispatchers leave editor files alone until a build looks one up, and a build that does so
/// reconsiders exactly the changes made while it ran.
#[test]
fn editor_files_dispatch_only_once_a_build_looks_them_up() {
    use notify::event::{CreateKind, ModifyKind};
    use notify::{Event, EventKind};

    let temp = tempfile::tempdir().expect("should create temp dir");
    let root = temp.path().canonicalize().expect("canonical project root");
    fs::create_dir_all(root.join("packages/kit")).expect("create the default library");
    fs::write(root.join("packages/kit/@package.moth"), "").expect("install a package");
    fs::create_dir(root.join("data")).expect("create data");
    let selected = root.join("data/a.tmp");
    let noise = [root.join("a.tmp"), root.join("data/a.swp")];
    let validated_scope = |lookups| scope_after_build(&root, lookups);
    let lookup = || {
        vec![FileLookup::Matches {
            directory: root.join("data"),
            extension: "tmp".to_owned(),
        }]
    };
    const CREATE: EventKind = EventKind::Create(CreateKind::File);
    const MODIFY: EventKind = EventKind::Modify(ModifyKind::Any);

    for polling in [false, true] {
        let provisional = WatchScope::derive(&root, None, &root.join("_dev"));
        let (mut session, trigger) = WatchSession::manual(provisional);
        let mut config = None;
        let mut scope = session.scope();
        let mut known = collect_fingerprints(&scope).expect("polling baseline");
        let mut change = |kind, path: &Path, text: &str| {
            fs::write(path, text).expect("change an input");
            if polling {
                let current = collect_fingerprints(&scope).expect("poll after change");
                trigger.dispatch_poll(&mut scope, &mut known, current);
            } else {
                trigger.dispatch_event(&Event::new(kind).add_path(path.to_path_buf()), &mut config);
            }
        };

        // The first validated scope only narrows a provisional one, so it needs no rebuild.
        assert_eq!(session.begin_build(), 0);
        change(CREATE, &noise[0], "noise");
        change(
            MODIFY,
            &root.join("packages/kit/@package.moth"),
            "-- edited\n",
        );
        assert_eq!(session.current_revision(), 0, "polling={polling}");
        assert!(!session.finish_build(Some(validated_scope(Vec::new()))));
        change(MODIFY, &noise[0], "more noise");
        assert_eq!(session.current_revision(), 0, "polling={polling}");

        // Only the running build can say whether a change made meanwhile was selected.
        session.begin_build();
        change(CREATE, &selected, "early");
        assert_eq!(session.current_revision(), 0, "polling={polling}");
        assert!(session.finish_build(Some(validated_scope(lookup()))));

        session.begin_build();
        assert!(!session.finish_build(Some(validated_scope(lookup()))));
        change(CREATE, &noise[1], "noise");
        assert_eq!(session.current_revision(), 0, "polling={polling}");
        change(MODIFY, &selected, "selected");
        assert_eq!(session.current_revision(), 1, "polling={polling}");

        for path in noise.iter().chain([&selected]) {
            fs::remove_file(path).expect("reset the project");
        }
    }
}

/// A scan can finish while the build that decides its fate does. Its changes must survive, and an
/// alias whose exclusion only the validated config reveals must not look like a new entry.
#[cfg(unix)]
#[test]
fn polling_scan_survives_a_scope_swap() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("should create temp dir");
    let root = temp.path().canonicalize().expect("canonical project root");
    fs::create_dir_all(root.join("packages/kit")).expect("create the default library");
    fs::write(root.join("packages/kit/a.txt"), "A").expect("write a library file");
    fs::create_dir(root.join("data")).expect("create data");
    symlink("../packages/kit/a.txt", root.join("data/alias.txt")).expect("link into the library");
    symlink("../packages/kit", root.join("data/kit.txt")).expect("link to a library directory");
    let validated_scope = || {
        let selection = FileLookup::Matches {
            directory: root.join("data"),
            extension: "txt".to_owned(),
        };
        scope_after_build(&root, vec![selection])
    };

    let (mut session, trigger) =
        WatchSession::manual(WatchScope::derive(&root, None, &root.join("_dev")));
    let mut scope = session.scope();
    let mut known = collect_fingerprints(&scope).expect("polling baseline");

    // No edit happened, so narrowing the provisional scan wakes nothing.
    session.begin_build();
    let raced = collect_fingerprints(&scope).expect("scan during the first build");
    assert!(!session.finish_build(Some(validated_scope())));
    trigger.dispatch_poll(&mut scope, &mut known, raced);
    let settled = collect_fingerprints(&scope).expect("scan after the first build");
    trigger.dispatch_poll(&mut scope, &mut known, settled);
    assert_eq!(session.current_revision(), 0);

    // The build read this member, which is gone again before the next scan.
    let member = root.join("data/member.txt");
    session.begin_build();
    fs::write(&member, "read by the build").expect("add a member");
    let raced = collect_fingerprints(&scope).expect("scan the member");
    fs::remove_file(&member).expect("remove the member");
    session.finish_build(Some(validated_scope()));
    trigger.dispatch_poll(&mut scope, &mut known, raced);
    assert_eq!(session.current_revision(), 1);
}

/// Editor directories stay quiet and cannot break polling for the inputs around them.
#[cfg(unix)]
#[test]
fn unselected_editor_directory_does_not_disturb_polling() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().expect("should create temp dir");
    let root = temp.path().canonicalize().expect("canonical project root");
    let scratch = root.join("scratch.tmp");
    fs::create_dir(&scratch).expect("create an editor directory");
    let scope = WatchScope::derive(&root, None, &root.join("_dev"));

    let empty = collect_fingerprints(&scope).expect("scan the empty directory");
    fs::write(scratch.join("note.txt"), "noise").expect("write unselected noise");
    let filled = collect_fingerprints(&scope).expect("scan the filled directory");
    assert!(!detect_changes(&empty, &filled));

    let source = root.join("@entry.moth");
    fs::write(&source, "").expect("write a source");
    fs::set_permissions(&scratch, fs::Permissions::from_mode(0o000)).expect("lock the directory");
    let locked = collect_fingerprints(&scope);
    fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700)).expect("unlock it");
    let locked = locked.expect("an unreadable editor directory does not stop the scan");
    assert!(detect_changes(&filled, &locked));
}

/// A pattern can name a directory through a link, so the link's target is part of the input.
#[cfg(unix)]
#[test]
fn directory_link_changes_are_observed() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("should create temp dir");
    let root = temp
        .path()
        .canonicalize()
        .expect("temp root should canonicalize");
    for directory in ["first", "second"] {
        fs::create_dir(root.join(directory)).expect("should create directory");
    }
    fs::write(root.join("first/a.txt"), "").expect("should write file");
    let scope = WatchScope::derive(&root, None, &root.join("_dev"));
    let mut before = collect_fingerprints(&scope).expect("initial scan");
    let mut assert_observed = |change: &str| {
        let after = collect_fingerprints(&scope).expect("scan after change");
        assert!(detect_changes(&before, &after), "{change}");
        before = after;
    };

    let link = root.join("posts");
    symlink("first", &link).expect("should create link");
    assert_observed("directory link appears");
    fs::remove_file(&link).expect("should remove link");
    symlink("second", &link).expect("should retarget link");
    assert_observed("directory link names another directory");
    symlink("../first/a.txt", root.join("second/b.txt")).expect("should link file");
    assert_observed("file link appears");
    let dangling = root.join("second/c.txt");
    symlink("absent", &dangling).expect("should link to nothing");
    assert_observed("dangling link appears");
    fs::remove_file(&dangling).expect("should remove dangling link");
    assert_observed("dangling link disappears");

    // Notify ignores these links, so polling must too.
    fs::create_dir(root.join("_drafts")).expect("should create hidden directory");
    let unhidden = collect_fingerprints(&scope).expect("scan before hidden links");
    symlink("_drafts", root.join("notes")).expect("should link to hidden directory");
    symlink("first", root.join("_first")).expect("should create hidden link");
    let hidden = collect_fingerprints(&scope).expect("scan after hidden links");
    assert!(!detect_changes(&unhidden, &hidden), "hidden links appear");
    for link in ["notes", "_first"] {
        assert!(
            !scope.watches_path(&root.join(link)),
            "notify observes {link}"
        );
    }
}

#[test]
fn directory_scope_watches_selected_root_except_outputs() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let output_dir = root.join("_dev");
    fs::create_dir_all(root.join("src")).expect("should create src dir");
    fs::create_dir_all(root.join("assets/vendor")).expect("should create assets dir");
    fs::write(root.join("src/helper.js"), "export function draw() {}")
        .expect("should write source js file");
    fs::write(
        root.join("assets/vendor/lib.js"),
        "export function lib() {}",
    )
    .expect("should write nested package-folder js file");
    let canonical_root = root.canonicalize().expect("root should canonicalize");

    let config = Config::new(root.clone());

    let scope = WatchScope::derive(&root, Some(&config), &output_dir);

    assert!(scope.watches_path(&canonical_root.join(CONFIG_FILE_NAME)));
    assert!(scope.watches_path(&canonical_root.join("src/main.moth")));
    assert!(scope.watches_path(&canonical_root.join("src/helper.js")));
    assert!(scope.watches_path(&canonical_root.join("assets/logo.png")));
    assert!(scope.watches_path(&canonical_root.join("assets/vendor/lib.js")));
    assert!(scope.watches_path(&canonical_root.join("target/debug/app")));
    assert!(!scope.watches_path(&canonical_root.join("_dev/bundle.js")));
}

#[test]
fn package_library_changes_do_not_dispatch_in_notify_or_polling() {
    let temp = tempfile::tempdir().expect("should create a project directory");
    let root = temp
        .path()
        .canonicalize()
        .expect("should canonicalize root");
    let library = root.join("vendor/installed");
    fs::create_dir_all(&library).expect("should create a library");
    let package_source = library.join("package.moth");
    fs::write(&package_source, "package source").expect("should write package source");
    let visible_source = root.join("ordinary.moth");
    fs::write(&visible_source, "ordinary source").expect("should write ordinary source");
    let mut config = Config::new(root.clone());
    config.validated_package_libraries = validate_package_libraries(
        &root,
        Some(&[
            "vendor/installed".to_owned(),
            "vendor/pending/library".to_owned(),
        ]),
        None,
        None,
        &mut StringTable::new(),
    )
    .expect("package library roots should validate");
    let scope = WatchScope::derive(&root, Some(&config), &root.join("_dev"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        symlink("vendor", root.join("parent_alias")).expect("should alias the library's parent");
        symlink("vendor/installed", root.join("alias")).expect("should alias the library root");
        let aliased_source = root.join("alias/package.moth");
        assert!(!scope.watches_path(&aliased_source));
        assert!(!scope.watches_path(&root.join("parent_alias/pending/library/future.moth")));

        let mut aliased_scope = scope.clone();
        aliased_scope.push_target(WatchTarget {
            watch_path: aliased_source.clone(),
            interest_path: Some(aliased_source.clone()),
            recursive: false,
        });
        let aliased_fingerprints = collect_fingerprints(&aliased_scope)
            .expect("exact target scan should complete")
            .entries;
        assert!(!aliased_fingerprints.contains_key(&aliased_source));
    }

    assert!(!scope.watches_path(&package_source));
    assert!(scope.watches_path(&visible_source));
    let before = collect_fingerprints(&scope).expect("initial scan should complete");
    assert!(before.entries.contains_key(&visible_source));
    assert!(!before.entries.contains_key(&package_source));
    fs::remove_dir_all(&library).expect("should remove package installation");
    let after = collect_fingerprints(&scope).expect("post-removal scan should complete");
    assert!(!scope.watches_path(&library));
    #[cfg(unix)]
    {
        assert!(!scope.watches_path(&root.join("alias")));
        assert!(!scope.watches_path(&root.join("alias/package.moth")));
        assert!(!scope.watches_path(&root.join("parent_alias/installed/package.moth")));
    }
    assert!(!detect_changes(&before, &after));

    fs::write(&visible_source, "ordinary source with a longer edit").expect("should edit source");
    let ordinary_edit = collect_fingerprints(&scope).expect("ordinary edit scan should complete");
    assert!(detect_changes(&after, &ordinary_edit));
}

#[cfg(unix)]
#[test]
fn late_library_symlink_does_not_exclude_its_new_target() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("project root");
    let root = temp.path().canonicalize().expect("canonical project root");
    let source = root.join("src/@entry.moth");
    fs::create_dir(root.join("src")).expect("ordinary source directory");
    fs::write(&source, "[: initial]").expect("ordinary source");
    let mut config = Config::new(root.clone());
    config.validated_package_libraries = validate_package_libraries(
        &root,
        Some(&["vendor".to_owned()]),
        None,
        None,
        &mut StringTable::new(),
    )
    .expect("missing library validates");
    let scope = WatchScope::derive(&root, Some(&config), &root.join("_dev"));
    let before = collect_fingerprints(&scope).expect("ordinary source baseline");

    let actual = root.join("Vendor");
    symlink("src", &actual).expect("introduce an alias after validation");
    let aliases_configured_library = root.join("vendor").symlink_metadata().is_ok();
    assert_eq!(scope.watches_path(&actual), !aliases_configured_library);
    assert_eq!(
        scope.watches_path(&actual.join("@entry.moth")),
        !aliases_configured_library
    );
    assert!(scope.watches_path(&source));
    let aliased = collect_fingerprints(&scope).expect("scan after alias appears");
    assert_eq!(
        detect_changes(&before, &aliased),
        !aliases_configured_library
    );
    fs::write(&source, "[: edited ordinary source]").expect("edit the ordinary source");
    let edited = collect_fingerprints(&scope).expect("scan after ordinary edit");
    assert!(detect_changes(&aliased, &edited));
}

#[test]
fn spelling_present_at_registration_is_excluded_after_removal() {
    let temp = tempfile::tempdir().expect("project root");
    let root = temp.path().canonicalize().expect("canonical project root");
    let mut config = Config::new(root.clone());
    config.validated_package_libraries = validate_package_libraries(
        &root,
        Some(&["vendor".to_owned()]),
        None,
        None,
        &mut StringTable::new(),
    )
    .expect("missing library validates");
    let scope = WatchScope::derive(&root, Some(&config), &root.join("_dev"));
    let actual = root.join("Vendor");
    fs::create_dir(&actual).expect("install before registration");
    let aliases_configured_library = root.join("vendor").is_dir();
    scope.remember_present_library_spellings();
    fs::remove_dir(&actual).expect("first notified event is removal");
    assert_eq!(scope.watches_path(&actual), !aliases_configured_library);
}

#[cfg(unix)]
#[test]
fn config_alias_to_library_directory_does_not_watch_its_installations() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("project root");
    let root = temp.path().canonicalize().expect("canonical project root");
    let library = root.join("packages");
    fs::create_dir(&library).expect("library");
    symlink("packages", root.join(CONFIG_FILE_NAME)).expect("config alias to directory");
    let mut config = Config::new(root.clone());
    config.validated_package_libraries =
        validate_package_libraries(&root, None, None, None, &mut StringTable::new())
            .expect("default library validates");
    let scope = WatchScope::derive(&root, Some(&config), &root.join("_dev"));
    let before = collect_fingerprints(&scope).expect("initial polling scan");
    fs::create_dir(library.join("renderer")).expect("start installation in library");
    assert!(!scope.watches_path(&library));
    let after = collect_fingerprints(&scope).expect("polling after installation");
    assert!(!detect_changes(&before, &after));
}

#[test]
fn config_named_directory_keeps_ordinary_children_watchable() {
    let temp = tempfile::tempdir().expect("project root");
    let root = temp.path().canonicalize().expect("canonical project root");
    let directory = root.join(CONFIG_FILE_NAME);
    fs::create_dir(&directory).expect("ordinary directory with config basename");
    let source = directory.join("@entry.moth");
    fs::write(&source, "[: initial]").expect("ordinary source");
    let scope = WatchScope::derive(&root, None, &root.join("_dev"));
    let before = collect_fingerprints(&scope).expect("initial directory scan");
    assert!(scope.watches_path(&source));
    fs::write(&source, "[: edited ordinary source]").expect("edit the ordinary source");
    let edited = collect_fingerprints(&scope).expect("scan after ordinary edit");
    assert!(detect_changes(&before, &edited));
}

#[cfg(unix)]
#[test]
fn escaped_config_alias_watches_only_the_authored_entry() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("project parent");
    let parent = temp.path().canonicalize().expect("canonical parent");
    let root = parent.join("project");
    fs::create_dir(&root).expect("project root");
    let target = parent.join("unrelated.moth");
    fs::write(&target, "").expect("external target");
    let config = root.join(CONFIG_FILE_NAME);
    symlink(&target, &config).expect("config alias outside the project");
    let scope = WatchScope::derive(&root, None, &root.join("_dev"));

    assert!(scope.watches_path(&config));
    assert!(!scope.watches_path(&target));
    let before = collect_fingerprints(&scope).expect("authored config baseline");
    fs::write(&target, "external target changed").expect("edit the external target");
    let after = collect_fingerprints(&scope).expect("scan after external edit");
    assert!(!detect_changes(&before, &after));
}

#[cfg(unix)]
#[test]
fn config_retarget_through_excluded_library_changes_both_watch_backends() {
    use notify::event::{ModifyKind, RenameMode};
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("project root");
    let root = temp.path().canonicalize().expect("canonical project root");
    let package = root.join("packages");
    fs::create_dir(&package).expect("default library");
    fs::create_dir(root.join("directory")).expect("non-file config target");
    for settings in ["first.moth", "second.moth"] {
        fs::write(root.join(settings), "[in project_name:game]\n").expect("visible source");
    }
    symlink("packages/active", root.join(CONFIG_FILE_NAME)).expect("authored config alias");
    let active = package.join("active");
    symlink("../first.moth", &active).expect("initial intermediate link");
    let mut config = Config::new(root.clone());
    config.validated_package_libraries =
        validate_package_libraries(&root, None, None, None, &mut StringTable::new())
            .expect("default library validates");
    let scope = WatchScope::derive(&root, Some(&config), &root.join("_dev"));
    let mut known = scope.config_fingerprint().expect("initial notify snapshot");
    let mut previous = collect_fingerprints(&scope).expect("initial polling snapshot");
    let unrelated = package.join("unrelated");
    symlink("../first.moth", &unrelated).expect("unrelated alias to current config target");
    let event = notify::Event::new(notify::EventKind::Create(notify::event::CreateKind::Any))
        .add_path(unrelated);
    assert!(!scope.watches_event(&event, &mut known));

    for target in ["../second.moth", "../directory"] {
        let replacement = package.join("next");
        symlink(target, &replacement).expect("stage intermediate link");
        fs::rename(replacement, &active).expect("replace only the excluded intermediate link");
        let event = notify::Event::new(notify::EventKind::Modify(ModifyKind::Name(RenameMode::To)))
            .add_path(active.clone());
        assert!(scope.watches_event(&event, &mut known), "{target}");
        let current = collect_fingerprints(&scope).expect("poll after config retarget");
        assert!(detect_changes(&previous, &current), "{target}");
        previous = current;
    }
}

#[cfg(unix)]
#[test]
fn differently_cased_config_alias_does_not_watch_a_library_file() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("project root");
    let root = temp.path().canonicalize().expect("canonical project root");
    fs::create_dir(root.join("packages")).expect("default library");
    let settings = root.join("packages/settings.moth");
    fs::write(&settings, "").expect("excluded config target");
    symlink("packages/settings.moth", root.join("@Config.moth"))
        .expect("differently spelled alias");
    let mut config = Config::new(root.clone());
    config.validated_package_libraries =
        validate_package_libraries(&root, None, None, None, &mut StringTable::new())
            .expect("default library validates");
    let scope = WatchScope::derive(&root, Some(&config), &root.join("_dev"));
    let before = collect_fingerprints(&scope).expect("initial polling snapshot");
    fs::write(&settings, "edited library settings").expect("edit excluded config target");
    assert!(!scope.watches_path(&settings));
    let after = collect_fingerprints(&scope).expect("poll after library edit");
    assert!(!detect_changes(&before, &after));
}

#[test]
fn directory_scope_without_config_watches_entry_directory() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let output_dir = root.join("dev");
    fs::create_dir_all(root.join("src")).expect("should create src dir");
    fs::create_dir_all(&output_dir).expect("should create output dir");
    let canonical_root = root.canonicalize().expect("root should canonicalize");

    let scope = WatchScope::derive(&root, None, &output_dir);

    assert!(scope.watches_path(&canonical_root.join("src/main.moth")));
    assert!(!scope.watches_path(&canonical_root.join("dev/main.html")));
}

#[test]
fn scanner_only_scans_declared_watch_targets() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    let src_dir = root.join("src");
    let unrelated_dir = root.join("target");
    fs::create_dir_all(&output_dir).expect("should create output dir");
    fs::create_dir_all(&src_dir).expect("should create source dir");
    fs::create_dir_all(&unrelated_dir).expect("should create unrelated dir");

    fs::write(src_dir.join("main.moth"), "main").expect("should write source file");
    fs::write(output_dir.join("bundle.js"), "js").expect("should write output file");
    fs::write(unrelated_dir.join("debug.txt"), "ignore me").expect("should write unrelated file");

    let scope = WatchScope {
        output_dir: output_dir.clone(),
        targets: vec![WatchTarget {
            watch_path: src_dir.clone(),
            interest_path: None,
            recursive: true,
        }],
        ..WatchScope::default()
    };

    let fingerprints = collect_fingerprints(&scope)
        .expect("scanner should complete")
        .entries;
    assert!(fingerprints.keys().all(|path| path.starts_with(&src_dir)));
    assert!(fingerprints.keys().any(|path| path.ends_with("main.moth")));
    assert!(
        fingerprints
            .keys()
            .all(|path| !path.starts_with(&output_dir)),
        "scanner should ignore output directory files"
    );
}

#[test]
fn manual_watch_session_coalesces_bursty_changes() {
    let scope = WatchScope {
        output_dir: PathBuf::from("dev"),
        targets: vec![WatchTarget {
            watch_path: PathBuf::from("src"),
            interest_path: None,
            recursive: true,
        }],
        ..WatchScope::default()
    };
    let (session, trigger) = WatchSession::manual(scope);

    trigger.notify_change();
    trigger.notify_change();
    trigger.notify_change();

    let seen_revision = session
        .wait_for_stable_change(0)
        .expect("manual watch session should settle");
    assert_eq!(seen_revision, 3);
}

#[test]
fn ignore_rules_cover_git_output_and_editor_temp_files() {
    let root = PathBuf::from("/tmp/project");
    let output_dir = root.join("dev");
    assert!(should_ignore_path(&root.join(".git/index"), &output_dir));
    assert!(should_ignore_path(&root.join("dev/main.js"), &output_dir));
    assert!(should_ignore_path(
        &root.join("src/main.moth.swp"),
        &output_dir
    ));
    assert!(should_ignore_path(
        &root.join("src/#main.moth#"),
        &output_dir
    ));
    assert!(!should_ignore_path(
        &root.join("src/main.moth"),
        &output_dir
    ));
}

#[test]
fn exact_file_target_collects_single_fingerprint() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let output_dir = root.join("dev");

    let source_file = root.join("page.moth");
    fs::write(&source_file, "hello").expect("should write source file");

    let scope = WatchScope {
        output_dir: output_dir.clone(),
        targets: vec![WatchTarget {
            watch_path: source_file.clone(),
            interest_path: Some(source_file.clone()),
            recursive: false,
        }],
        ..WatchScope::default()
    };

    let snapshot = collect_fingerprints(&scope).expect("exact-file scan should complete");
    assert_eq!(
        snapshot.entries.len(),
        1,
        "exact-file target should collect one file"
    );
    assert_eq!(file_fingerprint(&snapshot, &source_file).len, 5);
}

#[test]
fn recursive_directory_target_collects_nested_files() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let output_dir = root.join("dev");
    let src_dir = root.join("src");
    let nested_dir = src_dir.join("pages");
    fs::create_dir_all(&nested_dir).expect("should create nested dirs");
    fs::write(src_dir.join("main.moth"), "main").expect("should write main");
    fs::write(nested_dir.join("about.moth"), "about").expect("should write nested file");

    let scope = WatchScope {
        output_dir: output_dir.clone(),
        targets: vec![WatchTarget {
            watch_path: src_dir.clone(),
            interest_path: None,
            recursive: true,
        }],
        ..WatchScope::default()
    };

    let snapshot = collect_fingerprints(&scope).expect("recursive scan should complete");
    let mut paths: Vec<_> = snapshot.entries.keys().collect();
    paths.sort();
    assert_eq!(
        paths,
        [
            &src_dir,
            &src_dir.join("main.moth"),
            &nested_dir,
            &nested_dir.join("about.moth"),
        ],
        "recursive target should collect nested files and their directories"
    );
}

#[test]
fn timestamp_failure_propagates_with_path_context() {
    let path = PathBuf::from("unreachable.moth");
    let result = fingerprint_from_modified(
        Err(io::Error::from(io::ErrorKind::PermissionDenied)),
        12,
        &path,
    );

    let error = result.expect_err("modified-time failure should propagate");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(
        error.to_string().contains("unreachable.moth"),
        "error should name the affected path: {error}"
    );
}

#[test]
fn timestamp_failure_renders_native_paths_as_portable_text() {
    let error = fingerprint_timestamp_error(
        Path::new("watched\\directory/page.moth"),
        io::Error::new(io::ErrorKind::PermissionDenied, "denied"),
    );

    assert_eq!(
        error.to_string(),
        "dev-server watch: failed to read modification time for watched/directory/page.moth: denied"
    );
}

#[test]
fn same_length_edit_detected_via_timestamp_change() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let output_dir = root.join("dev");

    let source_file = root.join("page.moth");
    fs::write(&source_file, "first value").expect("should write initial content");

    let scope = WatchScope {
        output_dir: output_dir.clone(),
        targets: vec![WatchTarget {
            watch_path: source_file.clone(),
            interest_path: Some(source_file.clone()),
            recursive: false,
        }],
        ..WatchScope::default()
    };

    let before = collect_fingerprints(&scope).expect("initial scan should complete");
    let before_fingerprint = file_fingerprint(&before, &source_file);

    fs::write(&source_file, "second word").expect("should rewrite same-length content");
    let advanced_modified = before_fingerprint
        .modified
        .checked_add(Duration::from_secs(1))
        .expect("test timestamp should advance");
    let file = fs::OpenOptions::new()
        .write(true)
        .open(&source_file)
        .expect("should reopen source file");
    let set_times_result = file.set_times(fs::FileTimes::new().set_modified(advanced_modified));
    drop(file);
    if let Err(error) = set_times_result {
        if error.kind() == io::ErrorKind::Unsupported {
            return;
        }
        panic!("supported modified-time update should succeed: {error}");
    }

    let after = collect_fingerprints(&scope).expect("post-edit scan should complete");
    let after_fingerprint = file_fingerprint(&after, &source_file);
    assert_eq!(after_fingerprint.len, before_fingerprint.len);
    assert_ne!(after_fingerprint.modified, before_fingerprint.modified);
    assert!(
        detect_changes(&before, &after),
        "same-length edit with a changed timestamp must be detected"
    );

    fs::remove_dir_all(&root).expect("should remove temp test dir");
}
