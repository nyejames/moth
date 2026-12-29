//! Tests for dev-server watch scope derivation and change detection helpers.

#[cfg(unix)]
use super::ConfigFingerprint;
use super::{
    EntryState, FileFingerprint, PathInterest, WatchScope, WatchSession, WatchSnapshot,
    WatchTarget, WatchedEntry, WatchedLookups, collect_fingerprints, detect_changes,
    fingerprint_from_modified, fingerprint_timestamp_error, should_ignore_path,
};
use crate::build_system::build::BuilderSelection;
use crate::build_system::create_project_modules::resource_inputs::{
    DirectoryObservation, FileLookup,
};
use crate::build_system::package_libraries::validate_package_libraries;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::dev_server::build_loop::{ProjectBuildExecutor, run_single_build_cycle};
#[cfg(unix)]
use crate::projects::dev_server::build_loop::{run_builds_until_stable, run_initial_build};
use crate::projects::dev_server::state::DevServerState;
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use crate::projects::settings::{CONFIG_FILE_NAME, Config};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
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

fn revision_after_equal_polls(scope: &WatchScope, lookups: WatchedLookups) -> u64 {
    let (mut session, trigger) = WatchSession::manual(scope.clone());
    let mut adopted = scope.clone();
    adopted.lookups = lookups;
    session.begin_build();
    assert!(!session.finish_build(Some(adopted)));
    let mut poll_scope = session.scope();
    let mut previous = collect_fingerprints(&poll_scope).unwrap();
    let current = collect_fingerprints(&poll_scope).unwrap();
    assert!(!detect_changes(&previous, &current));
    trigger.dispatch_poll(&mut poll_scope, &mut previous, current);
    session.current_revision()
}

#[test]
fn an_output_blocker_in_a_listing_does_not_trigger_repeated_polls() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let data = root.join("data");
    fs::create_dir(&data).unwrap();
    let output = data.join("_out.txt");
    fs::write(&output, "blocker").unwrap();
    let scope = WatchScope::derive(&root, None, &output);
    let lookups = WatchedLookups::resolve(vec![FileLookup::Matches {
        directory: data.clone(),
        extension: "txt".to_owned(),
        observation: Some(DirectoryObservation::Listed {
            canonical: data,
            names: Arc::from([std::ffi::OsString::from("_out.txt")]),
        }),
    }]);
    assert_eq!(revision_after_equal_polls(&scope, lookups), 0);
}

#[test]
fn a_later_listing_does_not_erase_an_earlier_miss() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let data = root.join("data");
    fs::create_dir(&data).unwrap();
    let scope = WatchScope::derive(&root, None, &root.join("_dev"));
    let lookup = |observation| FileLookup::Matches {
        directory: data.clone(),
        extension: "txt".to_owned(),
        observation: Some(observation),
    };
    let lookups = WatchedLookups::resolve(vec![
        lookup(DirectoryObservation::NoDirectory),
        lookup(DirectoryObservation::Listed {
            canonical: data.clone(),
            names: Arc::from([]),
        }),
    ]);
    assert_eq!(revision_after_equal_polls(&scope, lookups), 1);
}

#[cfg(unix)]
#[test]
fn polling_uses_the_target_and_extension_the_worker_selected() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let scope = WatchScope::derive(&root, None, &root.join("_dev"));
    let link = root.join("data");
    let selected = |target: &str| {
        WatchedLookups::resolve(vec![FileLookup::Matches {
            directory: link.clone(),
            extension: "txt".to_owned(),
            observation: Some(DirectoryObservation::Listed {
                canonical: root.join(target),
                names: Arc::from([std::ffi::OsString::from("a.txt")]),
            }),
        }])
    };
    for dir in ["first", "second", ".git"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    fs::write(root.join("first/a.txt"), "A").unwrap();
    symlink("second", &link).unwrap();
    let observations = selected("first");
    assert_eq!(
        revision_after_equal_polls(&scope, observations.clone()),
        1,
        "link changed"
    );
    // The link pointed elsewhere when event spellings were resolved. Restore it
    // before polling, but remove the member that the worker saw in the first tree.
    fs::remove_file(&link).unwrap();
    symlink("first", &link).unwrap();
    fs::remove_file(root.join("first/a.txt")).unwrap();
    assert_eq!(
        revision_after_equal_polls(&scope, observations),
        1,
        "member removed"
    );
    fs::remove_file(&link).unwrap();
    symlink(".git", &link).unwrap();
    fs::write(root.join(".git/a.txt"), "A").unwrap();
    assert_eq!(
        revision_after_equal_polls(&scope, selected(".git")),
        0,
        "excluded tree"
    );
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
            observation: None,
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

#[cfg(unix)]
#[test]
fn publication_staging_leaves_the_config_link_but_not_its_target_watchable() {
    let temp = tempfile::tempdir().expect("project");
    let root = temp.path().canonicalize().expect("root");
    let output = root.join("_public/site");
    let scope = WatchScope::derive(&root, Some(&Config::new(root.clone())), &output);
    let alias = root.join(CONFIG_FILE_NAME);
    let target = root.join("_moth-publish-a1B2c3D4e5F6g7H8~/1");
    fs::create_dir(target.parent().expect("parent")).expect("staging");
    fs::write(&target, "old").expect("staged file");
    let before = collect_fingerprints(&scope).expect("initial scan");
    std::os::unix::fs::symlink(&target, &alias).expect("link");
    let linked = collect_fingerprints(&scope).expect("link scan");
    assert!(detect_changes(&before, &linked));
    assert!(scope.watches_path(&alias));
    fs::write(&target, "new contents").expect("update private bytes");
    assert!(!scope.watches_path(&target));
    assert!(!detect_changes(
        &linked,
        &collect_fingerprints(&scope).expect("final scan")
    ));
}

#[test]
fn publication_staging_cannot_wake_directory_or_single_file_watches() {
    use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
    use notify::{Event, EventKind};

    for directory_mode in [true, false] {
        let temp = tempfile::tempdir().expect("create dev project");
        let root = temp.path().canonicalize().expect("canonical project root");
        let source = root.join("main.moth");
        fs::write(&source, "[:page]\n").expect("write ordinary source");
        let entry = if directory_mode { &root } else { &source };
        let output = root.join(if directory_mode { "_dev" } else { "dev" });
        let config = Config::new(root.clone());
        let mut scope = WatchScope::derive(entry, Some(&config), &output);
        let staging = root.join("_MoTh-PuBLISH-a1B2c3D4e5F6g7H8~");
        let payload = staging.join("backup.txt");
        let editor_file = root.join("_moth-publish-not-staging~");
        let lookups = vec![
            FileLookup::File(staging.clone()),
            FileLookup::File(editor_file.clone()),
        ];
        let excluded = vec![staging.clone(), payload.clone()];
        #[cfg(unix)]
        let (excluded, lookups) = {
            use std::os::unix::fs::symlink;

            let mut lookups = lookups;
            let mut excluded = excluded;
            let alias = root.join("backup_alias");
            symlink(&staging, &alias).expect("create an alias to the staging directory");
            lookups.push(FileLookup::Matches {
                directory: alias.clone(),
                extension: "txt".to_owned(),
                observation: None,
            });
            excluded.push(alias.join("backup.txt"));
            (excluded, lookups)
        };
        scope.lookups = WatchedLookups::resolve(lookups);
        let mut previous = collect_fingerprints(&scope).expect("scan before staging");
        fs::create_dir(&staging).expect("leave a staging directory");
        fs::write(&payload, "previous output").expect("write backup bytes");

        let (session, trigger) = WatchSession::manual(scope);
        let mut scope = session.scope();
        let mut config_fingerprint = None;
        let during = collect_fingerprints(&scope).expect("scan while staging exists");
        trigger.dispatch_poll(&mut scope, &mut previous, during);
        assert_eq!(session.current_revision(), 0, "poll while staging exists");
        for path in &excluded {
            trigger.dispatch_event(
                &Event::new(EventKind::Create(CreateKind::Any)).add_path(path.clone()),
                &mut config_fingerprint,
            );
            assert_eq!(session.current_revision(), 0, "notify observes {path:?}");
        }

        fs::remove_dir_all(&staging).expect("remove staging without removing its aliases");
        let after = collect_fingerprints(&scope).expect("scan after staging was removed");
        trigger.dispatch_poll(&mut scope, &mut previous, after);
        assert_eq!(session.current_revision(), 0, "poll after removal");
        for path in excluded {
            for kind in [
                EventKind::Remove(RemoveKind::Any),
                EventKind::Modify(ModifyKind::Name(RenameMode::From)),
            ] {
                trigger.dispatch_event(
                    &Event::new(kind).add_path(path.clone()),
                    &mut config_fingerprint,
                );
                assert_eq!(session.current_revision(), 0, "{kind:?}: {path:?}");
            }
        }

        // The second side of a rename can be relevant, and a looked-up ordinary editor file
        // remains observable even though its name resembles a staging directory.
        fs::write(&editor_file, "selected input").expect("create ordinary looked-up file");
        let with_input = collect_fingerprints(&scope).expect("scan selected input");
        trigger.dispatch_poll(&mut scope, &mut previous, with_input);
        assert_eq!(session.current_revision(), 1, "poll notices the input");
        trigger.dispatch_event(
            &Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                .add_path(staging)
                .add_path(editor_file),
            &mut config_fingerprint,
        );
        assert_eq!(session.current_revision(), 2, "notify notices the input");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn inotify_watches_the_authored_link_not_the_private_directory_it_names() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().canonicalize().unwrap();
    let root = parent.join("project");
    let private = parent.join("_moth-publish-a1B2c3D4e5F6g7H8~");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&private).unwrap();
    let link = root.join("data");
    symlink(&private, &link).unwrap();
    let mut scope = WatchScope::derive(&root, Some(&Config::new(root.clone())), &root.join("_dev"));
    scope.lookups = WatchedLookups::resolve(vec![FileLookup::Matches {
        directory: link.clone(),
        extension: "txt".to_owned(),
        observation: None,
    }]);
    let session = WatchSession::start_native_for_test(scope, Duration::from_millis(10));
    let revision = session.current_revision();
    // The only watched entry change is unlinking the symlink. Inotify
    // orders any preceding target ATTRIB before the parent's DELETE.
    let next = session
        .wait_for_stable_change_after_edit(revision, || {
            fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
            fs::remove_file(&link).unwrap();
        })
        .unwrap();
    assert_eq!(next, revision + 1);
}

#[cfg(unix)]
#[test]
fn authored_resource_alias_to_private_backup_wakes_both_watch_backends() {
    use notify::{RecommendedWatcher, Watcher, WatcherKind};
    use std::os::unix::fs::symlink;

    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for polling in [true, false] {
        if !polling && RecommendedWatcher::kind() == WatcherKind::PollWatcher {
            continue;
        }
        let temp = tempfile::tempdir().expect("project");
        let root = temp.path().canonicalize().expect("root");
        fs::write(root.join("@config.moth"), "[in project_name:guide]\n").expect("write config");
        fs::create_dir(root.join("data")).expect("create resource directory");
        fs::write(root.join("data/visible.txt"), "Visible guide").expect("write resource");
        fs::write(
            root.join("@entry.moth"),
            "selected #= @data/*.txt::Utf8\n[loop selected |text|:<p>[text]</p>]\n",
        )
        .expect("write entry");
        let staging = root.join("_moth-publish-a1B2c3D4e5F6g7H8~");
        fs::create_dir(&staging).expect("create a private recovery directory");
        let private = staging.join("backup.txt");
        fs::write(&private, "Private backup").expect("write recovery file");
        let alias = root.join("data/guide.txt");
        let output = root.join("_dev");
        let state = Arc::new(DevServerState::new(output.clone()));
        let executor = html_executor();
        let scope = WatchScope::derive(&root, None, &output);
        let interval = Duration::from_millis(10);
        let mut session = if polling {
            WatchSession::start_polling_for_test(scope, interval)
        } else {
            WatchSession::start_native_for_test(scope, interval)
        };
        let rebuild = |session: &mut WatchSession| {
            run_builds_until_stable(&state, &executor, &root, &[], session)
        };
        assert!(run_initial_build(&state, &executor, &root, &[], &mut session).build_ok);
        let revision = rebuild(&mut session);

        session
            .wait_for_stable_change_after_edit(revision, || {
                symlink(&private, &alias).expect("add the authored alias");
            })
            .unwrap_or_else(|error| {
                panic!("polling={polling}: alias addition did not wake: {error}")
            });
        let revision = rebuild(&mut session);
        {
            let build = state.build_state.lock().expect("build state");
            let summary = &build.last_build_messages_summary;
            assert!(
                !build.last_build_ok
                    && summary.contains("MOTH-RULE-0063")
                    && summary.contains("starts with '_'"),
                "polling={polling}: {summary}"
            );
        }

        session
            .wait_for_stable_change_after_edit(revision, || {
                fs::remove_file(&alias).expect("remove the authored alias");
            })
            .unwrap_or_else(|error| {
                panic!("polling={polling}: alias removal did not wake: {error}")
            });
        rebuild(&mut session);
        assert!(state.build_state.lock().expect("build state").last_build_ok);
        let page = fs::read_to_string(output.join("index.html")).expect("read the recovered page");
        assert!(page.contains("<p>Visible guide</p>") && !page.contains("Private backup"));
    }
}

fn html_executor() -> ProjectBuildExecutor {
    ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    )
}

#[test]
fn published_output_ancestor_reconciles_a_visible_namespace_collision() {
    use notify::event::CreateKind;
    use notify::{Event, EventKind};

    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for polling in [false, true] {
        let temp = tempfile::tempdir().expect("project");
        let root = temp.path().canonicalize().expect("root");
        fs::write(root.join("@entry.moth"), "[:<main>Guide</main>]\n").expect("write entry");
        fs::write(
            root.join("@config.moth"),
            "[in project_name:guide]\n[in dev_output:web/_site]\n",
        )
        .expect("select the nested output");
        fs::write(root.join("web.moth"), "value #= 1\n").expect("write the sibling helper");
        let (mut session, trigger) =
            WatchSession::manual(WatchScope::derive(&root, None, &root.join("_dev")));
        let mut scope = session.scope();
        let mut previous = collect_fingerprints(&scope).expect("scan before publication");
        let mut config = scope.config_fingerprint().unwrap();
        let state = Arc::new(DevServerState::new(root.join("_dev")));
        let executor = html_executor();
        let revision = session.begin_build();
        let initial = run_single_build_cycle(&state, &executor, &root, &[]);
        assert!(
            initial.build_ok,
            "publication should succeed before web/ exists"
        );
        let web = root.join("web");
        assert!(web.join("_site/index.html").is_file());

        if polling {
            let current = collect_fingerprints(&scope).expect("scan after publication");
            trigger.dispatch_poll(&mut scope, &mut previous, current);
        } else {
            trigger.dispatch_event(
                &Event::new(EventKind::Create(CreateKind::Folder)).add_path(web),
                &mut config,
            );
        }
        assert!(
            session.finish_build(initial.watch_scope) || session.current_revision() > revision,
            "polling={polling}: the visible namespace changed after discovery"
        );

        let fresh = run_single_build_cycle(&state, &executor, &root, &[]);
        let build = state.build_state.lock().expect("build state");
        let summary = &build.last_build_messages_summary;
        assert!(
            !fresh.build_ok
                && summary.contains("MOTH-CONFIG-0001")
                && summary.contains("'web.moth' and folder 'web' share the same dependency name"),
            "polling={polling}: {summary}"
        );
    }
}

#[test]
fn rolled_back_output_ancestors_stay_quiet_across_scope_adoption() {
    use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
    use notify::{Event, EventKind};

    let temp = tempfile::tempdir().expect("create dev project");
    let root = temp.path().canonicalize().expect("canonical project root");
    let output = root.join("public/nested/_generated/site");
    let public = root.join("public");
    let (mut session, trigger) =
        WatchSession::manual(WatchScope::derive(&root, None, &root.join("_dev")));
    let mut polling_scope = session.scope();
    let mut previous = collect_fingerprints(&polling_scope).expect("scan before the build");
    let mut config = None;
    let mut notify = |path: &Path, kind| {
        trigger.dispatch_event(&Event::new(kind).add_path(path.to_path_buf()), &mut config);
    };

    session.begin_build();
    let selected = WatchScope::derive(&root, Some(&Config::new(root.clone())), &output);
    fs::create_dir_all(&output).expect("create publication directories");
    for ancestor in output.ancestors().take(4) {
        notify(ancestor, EventKind::Create(CreateKind::Folder));
    }
    let during = collect_fingerprints(&polling_scope).expect("scan while publishing");
    trigger.dispatch_poll(&mut polling_scope, &mut previous, during);

    fs::remove_dir_all(&public).expect("roll back the new directories");
    notify(&public, EventKind::Remove(RemoveKind::Any));
    assert!(
        !session.finish_build(Some(selected)),
        "no input needs a second build"
    );

    // A scan of the provisional tree and a whole batch of native events can arrive after adoption.
    let after = collect_fingerprints(&polling_scope).expect("scan after rollback");
    trigger.dispatch_poll(&mut polling_scope, &mut previous, after);
    for ancestor in output.ancestors().take(4) {
        for kind in [
            EventKind::Create(CreateKind::Any),
            EventKind::Remove(RemoveKind::Folder),
            EventKind::Remove(RemoveKind::Any),
            EventKind::Modify(ModifyKind::Name(RenameMode::From)),
        ] {
            notify(ancestor, kind);
        }
    }
    assert_eq!(
        session.current_revision(),
        0,
        "publication alone must stay quiet"
    );

    // Ignore only directory membership on the output chain, not its visible input subtree.
    fs::create_dir(&public).expect("recreate the visible ancestor");
    let source = public.join("helper.moth");
    fs::write(&source, "").expect("write an ordinary input under the ancestor");
    let after = collect_fingerprints(&polling_scope).expect("scan added input");
    trigger.dispatch_poll(&mut polling_scope, &mut previous, after);
    assert_eq!(
        session.current_revision(),
        1,
        "poll still traverses the ancestor"
    );
    notify(&source, EventKind::Create(CreateKind::File));
    assert_eq!(
        session.current_revision(),
        2,
        "notify still watches its children"
    );
}

#[test]
fn output_ancestor_blocker_removal_wakes_both_dispatchers() {
    use notify::event::{CreateKind, RemoveKind};
    use notify::{Event, EventKind};

    for (initial_blocker, create, remove, replace_with_directory) in [
        (true, None, RemoveKind::Any, false),
        (true, None, RemoveKind::Any, true),
        (false, Some(CreateKind::Any), RemoveKind::Any, true),
        (false, None, RemoveKind::File, false),
    ] {
        let temp = tempfile::tempdir().expect("create dev project");
        let root = temp.path().canonicalize().expect("canonical project root");
        let blocker = root.join(if initial_blocker { "_public" } else { "public" });
        let output = blocker.join("_site");
        if initial_blocker {
            fs::write(&blocker, "existing blocker").expect("block the output path");
        }
        let (mut session, trigger) = WatchSession::manual(WatchScope::derive(
            &root,
            Some(&Config::new(root.clone())),
            &output,
        ));
        if !initial_blocker {
            fs::write(&blocker, "new blocker").expect("block the output path after registration");
        }
        let mut config = None;
        if let Some(kind) = create {
            trigger.dispatch_event(
                &Event::new(EventKind::Create(kind)).add_path(blocker.clone()),
                &mut config,
            );
            assert_eq!(session.current_revision(), 1, "observe the new blocker");
        }
        let mut polling_scope = session.scope();
        let mut previous = collect_fingerprints(&polling_scope).expect("scan the blocker");

        // A failed bootstrap may leave the old scope in place. The removal must still wake it.
        let before_removal = session.begin_build();
        assert!(!session.finish_build(None));
        fs::remove_file(&blocker).expect("remove the blocker");
        if replace_with_directory {
            fs::create_dir(&blocker).expect("replace the file before notification arrives");
        }
        let after = collect_fingerprints(&polling_scope).expect("scan the repair");
        trigger.dispatch_poll(&mut polling_scope, &mut previous, after);
        assert_eq!(
            session.current_revision(),
            before_removal + 1,
            "poll detects the repair: initial={initial_blocker}, event={remove:?}"
        );
        trigger.dispatch_event(
            &Event::new(EventKind::Remove(remove)).add_path(blocker),
            &mut config,
        );
        assert_eq!(
            session.current_revision(),
            before_removal + 2,
            "notify detects the repair: initial={initial_blocker}, event={remove:?}"
        );
    }
}

#[test]
fn output_ancestor_repairs_wake_notify_without_a_child_event() {
    use notify::event::{CreateKind, MetadataKind, ModifyKind, RenameMode};
    use notify::{Event, EventKind};

    let temp = tempfile::tempdir().expect("project");
    let root = temp.path().canonicalize().expect("root");
    let public = root.join("public");
    let (session, trigger) =
        WatchSession::manual(WatchScope::derive(&root, None, &public.join("_site")));
    let mut config = None;
    let mut send =
        |kind| trigger.dispatch_event(&Event::new(kind).add_path(public.clone()), &mut config);
    fs::write(&public, "blocker").expect("block");
    send(EventKind::Create(CreateKind::File));
    fs::remove_file(&public).expect("repair");
    fs::create_dir(&public).expect("directory");
    send(EventKind::Modify(ModifyKind::Name(RenameMode::Any)));
    assert_eq!(session.current_revision(), 2);
    fs::write(public.join("@entry.moth"), "").expect("moved input");
    send(EventKind::Modify(ModifyKind::Name(RenameMode::To)));
    assert_eq!(session.current_revision(), 3);
    send(EventKind::Modify(ModifyKind::Metadata(
        MetadataKind::Permissions,
    )));
    assert_eq!(session.current_revision(), 4);
    send(EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)));
    assert_eq!(session.current_revision(), 5);
}

#[cfg(windows)]
#[test]
fn windows_polling_detects_an_output_parent_attribute_repair() {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, SetFileAttributesW,
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let public = root.join("public");
    fs::create_dir(&public).unwrap();
    let name: Vec<_> = public.as_os_str().encode_wide().chain([0]).collect();
    let original =
        fs::metadata(&public).unwrap().file_attributes() & !FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
    let set = |attributes| {
        // SAFETY: name owns a NUL-terminated path to this disposable directory.
        assert_ne!(unsafe { SetFileAttributesW(name.as_ptr(), attributes) }, 0);
    };
    set(original | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED);
    let (session, trigger) = WatchSession::manual(WatchScope::derive(
        &root,
        None,
        &public.join("missing/_site"),
    ));
    let mut scope = session.scope();
    let mut previous = collect_fingerprints(&scope).unwrap();
    set(original);
    let current = collect_fingerprints(&scope).unwrap();
    trigger.dispatch_poll(&mut scope, &mut previous, current);
    assert_eq!(session.current_revision(), 1);
}

#[cfg(windows)]
#[test]
fn windows_polling_detects_an_output_parent_acl_repair() {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
        SetNamedSecurityInfoW,
    };
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
    };

    let temp = tempfile::tempdir().expect("project");
    let root = temp.path().canonicalize().expect("root");
    let parent = root.join("_public");
    fs::create_dir(&parent).expect("create the hidden parent");
    let name: Vec<_> = parent.as_os_str().encode_wide().chain([0]).collect();
    let set_acl = |sddl: &str| {
        let sddl: Vec<_> = sddl.encode_utf16().chain([0]).collect();
        let mut descriptor = ptr::null_mut();
        // SAFETY: the SDDL is NUL-terminated and descriptor is a writable output.
        let parsed = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        };
        assert_ne!(parsed, 0, "{}", io::Error::last_os_error());
        let mut present = 0;
        let mut defaulted = 0;
        let mut dacl = ptr::null_mut();
        // SAFETY: the descriptor is live and all output slots are writable.
        let found = unsafe {
            GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted)
        };
        assert_ne!(found, 0, "{}", io::Error::last_os_error());
        assert_ne!(present, 0, "test descriptor should contain a DACL");
        // SAFETY: the name is NUL-terminated and the DACL borrows the live descriptor.
        let status = unsafe {
            SetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null_mut(),
            )
        };
        // SAFETY: the conversion above allocated the descriptor with LocalAlloc.
        unsafe { LocalFree(descriptor) };
        assert_eq!(status, 0, "{}", io::Error::from_raw_os_error(status as i32));
    };

    // Deny FILE_ADD_SUBDIRECTORY, but keep the parent listable and its ACL readable.
    set_acl("D:P(D;;0x4;;;WD)(A;;FA;;;WD)");
    let missing = parent.join("nested");
    assert_eq!(
        fs::create_dir(&missing)
            .expect_err("the parent denies creation")
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    let scope = WatchScope::derive(&root, None, &missing.join("_site"));
    let session = WatchSession::start(scope, Duration::from_millis(10));
    session
        .wait_for_stable_change_after_edit(0, || set_acl("D:P(A;;FA;;;WD)"))
        .expect("polling must notice the ACL repair without a membership change");
    fs::create_dir(missing).expect("the repaired parent permits creation");
}

#[test]
fn output_ancestor_directory_still_wakes_selected_lookup() {
    use notify::event::CreateKind;
    use notify::{Event, EventKind};

    let temp = tempfile::tempdir().expect("create dev project");
    let root = temp.path().canonicalize().expect("canonical project root");
    let directory = root.join("public");
    let mut scope = WatchScope::derive(
        &root,
        Some(&Config::new(root.clone())),
        &directory.join("_site"),
    );
    scope.lookups = WatchedLookups::resolve(vec![FileLookup::Matches {
        directory: directory.clone(),
        extension: "mtf".to_owned(),
        observation: None,
    }]);
    let (session, trigger) = WatchSession::manual(scope);
    let mut scope = session.scope();
    let mut previous = collect_fingerprints(&scope).expect("scan the absent target");

    fs::create_dir(&directory).expect("repair the absent directory");
    let after = collect_fingerprints(&scope).expect("scan the empty target");
    trigger.dispatch_poll(&mut scope, &mut previous, after);
    assert_eq!(
        session.current_revision(),
        1,
        "poll notices the directory lookup"
    );
    trigger.dispatch_event(
        &Event::new(EventKind::Create(CreateKind::Folder)).add_path(directory),
        &mut None,
    );
    assert_eq!(
        session.current_revision(),
        2,
        "notify notices the directory lookup"
    );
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
            observation: None,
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
    // A selected dependency may have listed files in its installation. The project
    // poll deliberately omits them and must not schedule another build on every scan.
    let selected = WatchedLookups::resolve(vec![FileLookup::Matches {
        directory: library.clone(),
        extension: "moth".to_owned(),
        observation: Some(DirectoryObservation::Listed {
            canonical: library.clone(),
            names: Arc::from([std::ffi::OsString::from("package.moth")]),
        }),
    }]);
    assert_eq!(revision_after_equal_polls(&scope, selected), 0);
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

#[cfg(unix)]
#[test]
fn config_directory_alias_preserves_the_selected_target_between_polls() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let data = root.join("data");
    fs::create_dir(&data).unwrap();
    let alias = root.join(CONFIG_FILE_NAME);
    std::os::unix::fs::symlink("data", &alias).unwrap();
    let scope = WatchScope::derive(&root, None, &root.join("_dev"));
    let lookups = WatchedLookups::resolve(vec![FileLookup::Matches {
        directory: alias,
        extension: "txt".to_owned(),
        observation: Some(DirectoryObservation::Listed {
            canonical: data.clone(),
            names: Arc::from([]),
        }),
    }]);
    assert_eq!(revision_after_equal_polls(&scope, lookups.clone()), 0);
    fs::write(data.join("new.txt"), "new").unwrap();
    assert_eq!(revision_after_equal_polls(&scope, lookups), 1);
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
