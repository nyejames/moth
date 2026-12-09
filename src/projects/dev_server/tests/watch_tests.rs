//! Tests for dev-server watch scope derivation and change detection helpers.

use super::{
    FileFingerprint, WatchScope, WatchSession, WatchTarget, collect_fingerprints, detect_changes,
    fingerprint_from_modified, fingerprint_timestamp_error, should_ignore_path,
};
use crate::projects::settings::{CONFIG_FILE_NAME, Config};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[test]
fn detects_added_and_removed_files() {
    let mut previous = HashMap::new();
    let mut current = HashMap::new();
    let path_a = PathBuf::from("a.moth");
    let path_b = PathBuf::from("b.moth");

    previous.insert(
        path_a.clone(),
        FileFingerprint {
            modified: SystemTime::UNIX_EPOCH,
            len: 10,
        },
    );
    current.insert(
        path_a,
        FileFingerprint {
            modified: SystemTime::UNIX_EPOCH,
            len: 10,
        },
    );
    current.insert(
        path_b,
        FileFingerprint {
            modified: SystemTime::UNIX_EPOCH,
            len: 1,
        },
    );

    assert!(detect_changes(&previous, &current));
}

#[test]
fn detects_modified_file_fingerprints() {
    let path = PathBuf::from("test.moth");
    let mut previous = HashMap::new();
    let mut current = HashMap::new();

    previous.insert(
        path.clone(),
        FileFingerprint {
            modified: SystemTime::UNIX_EPOCH,
            len: 5,
        },
    );
    current.insert(
        path,
        FileFingerprint {
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(1),
            len: 5,
        },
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

    let fingerprints = collect_fingerprints(&scope).expect("scanner should complete");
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
    };

    let fingerprints = collect_fingerprints(&scope).expect("scanner should complete");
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
    };

    let fingerprints = collect_fingerprints(&scope).expect("exact-file scan should complete");
    assert_eq!(
        fingerprints.len(),
        1,
        "exact-file target should collect one file"
    );
    let fingerprint = fingerprints
        .get(&source_file)
        .expect("source file should be fingerprinted");
    assert_eq!(fingerprint.len, 5);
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
    };

    let fingerprints = collect_fingerprints(&scope).expect("recursive scan should complete");
    assert_eq!(
        fingerprints.len(),
        2,
        "recursive target should collect nested files"
    );
    assert!(fingerprints.keys().any(|path| path.ends_with("main.moth")));
    assert!(fingerprints.keys().any(|path| path.ends_with("about.moth")));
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
    };

    let before = collect_fingerprints(&scope).expect("initial scan should complete");
    let before_fingerprint = before
        .get(&source_file)
        .expect("source file should be fingerprinted before edit");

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
    let after_fingerprint = after
        .get(&source_file)
        .expect("source file should be fingerprinted after edit");
    assert_eq!(after_fingerprint.len, before_fingerprint.len);
    assert_ne!(after_fingerprint.modified, before_fingerprint.modified);
    assert!(
        detect_changes(&before, &after),
        "same-length edit with a changed timestamp must be detected"
    );

    fs::remove_dir_all(&root).expect("should remove temp test dir");
}
