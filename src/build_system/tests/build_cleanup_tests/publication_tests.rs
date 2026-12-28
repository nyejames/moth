//! Real writer qualification at staging, reversible mutation and commit boundaries.

use super::*;
use crate::build_system::output::probe::{Step, clear_quarantine, observe};
use crate::build_system::output::{OutputWriteSummary, ValidatedOutputPlan, is_publication_path};
use crate::compiler_tests::test_fs::{directory_files, read_bytes};
use std::collections::BTreeMap;
use std::io;

const INJECTED: &str = "injected publication failure";

fn pages(contents: &[(&str, &str)]) -> Project {
    html_project(
        contents
            .iter()
            .map(|&(path, text)| OutputFile::new(path.into(), FileKind::Html(text.into())))
            .collect(),
        Vec::new(),
    )
}

#[derive(Debug, PartialEq, Eq)]
enum Node {
    Directory,
    File(Vec<u8>),
    Symlink(PathBuf),
    Special(fs::FileType),
}

// Native directory entries detect spelling changes even on a case-folding volume.
fn tree(root: &Path) -> BTreeMap<PathBuf, (fs::Permissions, Node)> {
    let mut entries = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path).unwrap();
        let node = if metadata.is_dir() {
            pending.extend(
                fs::read_dir(&path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
            Node::Directory
        } else if metadata.file_type().is_symlink() {
            Node::Symlink(fs::read_link(&path).unwrap())
        } else if metadata.is_file() {
            Node::File(read_bytes(&path))
        } else {
            Node::Special(metadata.file_type())
        };
        entries.insert(
            path.strip_prefix(root).unwrap().to_path_buf(),
            (metadata.permissions(), node),
        );
    }
    entries
}

#[track_caller]
fn restored_failure(
    result: CompilationResult<OutputWriteSummary>,
    path: &Path,
) -> InfrastructureFailure {
    let failure = result
        .expect_err("expected an operational publication failure")
        .primary;
    assert_eq!(failure.host_path.as_deref(), Some(path), "{failure:?}");
    assert!(
        failure.message.contains("Previous output state restored."),
        "{failure:?}"
    );
    failure
}

#[track_caller]
fn refuse_shape(
    project_root: &Path,
    current: &Project,
    options: &WriteOptions,
) -> CompilationResult<OutputWriteSummary> {
    let previous = tree(project_root);
    let result = observe(
        |step, path| {
            assert!(
                !matches!(
                    step,
                    Step::Private
                        | Step::Stage(_)
                        | Step::Hold
                        | Step::CreateDirectory
                        | Step::Rename
                        | Step::Install
                        | Step::Undo
                ),
                "shape must be proven before live {step:?} at {path:?}"
            );
            Ok(())
        },
        || write_project_outputs(current, options),
    );
    assert_eq!(tree(project_root), previous);
    result
}

fn private_directory(parent: &Path) -> PathBuf {
    let mut private = fs::read_dir(parent)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| is_publication_path(path));
    let directory = private.next().expect("recovery material should remain");
    assert!(
        private.next().is_none(),
        "expected one private publication directory"
    );
    assert_directory(&directory);
    directory
}

#[test]
fn ordinary_publication_errors_restore_the_exact_previous_tree() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = always_write_options(root.clone(), Some(project_root.clone()));
    let before = pages(&[
        ("index.html", "old parent"),
        ("sub/child.html", "old child"),
        ("retired/old.html", "old route"),
    ]);
    let after = pages(&[
        ("index.html", "new parent"),
        ("new/deep/extra.html", "extra"),
        ("sub/child.html", "new child"),
    ]);
    successful_compilation_value(write_project_outputs(&before, &options));

    let add_neighbours = |root: &Path| {
        fs::write(root.join("sub/keep.txt"), b"mine").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("sub/keep.txt", root.join("keep-link")).unwrap();
    };
    #[cfg(unix)]
    let set_modes = |root: &Path| {
        use std::os::unix::fs::PermissionsExt;
        for (name, mode) in [
            ("index.html", 0o640),
            ("sub", 0o750),
            (BUILD_MANIFEST_FILENAME, 0o660),
        ] {
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    fs::write(project_root.join("source.txt"), b"outside output").unwrap();
    add_neighbours(&root);
    #[cfg(unix)]
    set_modes(&root);
    let previous = tree(&project_root);

    let faults = [
        (Step::Stage("new child".len()), "sub/child.html"),
        (Step::CreateDirectory, "new/deep"),
        (Step::Hold, "sub/child.html"),
        (Step::Install, "sub/child.html"),
        (Step::Hold, BUILD_MANIFEST_FILENAME),
        (Step::Install, BUILD_MANIFEST_FILENAME),
    ];
    for (operation, relative_path) in faults {
        let target = root.join(relative_path);
        let fault_root = root.clone();
        let fault_path = target.clone();
        let result = observe(
            move |step, path| {
                if step != operation || path != fault_path {
                    return Ok(());
                }
                let parent = read_bytes(&fault_root.join("index.html"));
                if matches!(step, Step::Stage(_)) {
                    assert_eq!(parent, b"old parent");
                } else {
                    assert_eq!(parent, b"new parent");
                    assert_path_missing(&fault_root.join("retired/old.html"));
                }
                if step == Step::Install && relative_path == "sub/child.html" {
                    assert_path_missing(path);
                    assert_eq!(
                        read_bytes(&fault_root.join("new/deep/extra.html")),
                        b"extra"
                    );
                }
                if relative_path == BUILD_MANIFEST_FILENAME {
                    assert_eq!(read_bytes(&fault_root.join("sub/child.html")), b"new child");
                    if step == Step::Install {
                        assert_path_missing(path);
                    }
                }
                Err(io::Error::other(INJECTED))
            },
            || write_project_outputs(&after, &options),
        );
        let failure = restored_failure(result, &target);
        assert!(failure.message.contains(INJECTED), "{failure:?}");
        assert_eq!(
            tree(&project_root),
            previous,
            "{operation:?} at {relative_path}"
        );
    }

    successful_compilation_value(write_project_outputs(&after, &options));
    let fresh = project_root.join("fresh");
    successful_compilation_value(write_project_outputs(
        &after,
        &always_write_options(fresh.clone(), Some(project_root)),
    ));
    add_neighbours(&fresh);
    #[cfg(unix)]
    set_modes(&fresh);
    assert_eq!(tree(&root), tree(&fresh));
}

#[test]
fn late_failure_removes_a_new_directory_output_root_and_its_parents() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("_dev/site");
    let directory_options = |output_root| WriteOptions {
        output_plan: OutputPlan::Directory(ValidatedOutputPlan {
            output_root,
            project_root: project_root.clone(),
            owner: html_owner(BuildProfile::Dev),
            setting_span: None,
        }),
        write_mode: WriteMode::AlwaysWrite,
    };
    fs::write(project_root.join("keep.txt"), b"outside output").unwrap();
    let previous = tree(&project_root);
    let current = pages(&[("nested/index.html", "new page")]);
    let options = directory_options(root.clone());
    let manifest = root.join(BUILD_MANIFEST_FILENAME);
    let fault_path = manifest.clone();
    let installed = root.join("nested/index.html");
    let result = observe(
        move |step, path| {
            if step == Step::Install && path == fault_path {
                assert_eq!(read_bytes(&installed), b"new page");
                return Err(io::Error::other(INJECTED));
            }
            Ok(())
        },
        || write_project_outputs(&current, &options),
    );
    assert!(
        restored_failure(result, &manifest)
            .message
            .contains(INJECTED)
    );
    assert_eq!(tree(&project_root), previous);

    successful_compilation_value(write_project_outputs(&current, &options));
    let fresh = project_root.join("_fresh/site");
    successful_compilation_value(write_project_outputs(
        &current,
        &directory_options(fresh.clone()),
    ));
    assert_eq!(tree(&root), tree(&fresh));
}

#[test]
fn manifest_free_publication_rolls_back_and_never_claims_stale_paths() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let prior = pages(&[("index.html", "old page"), ("stale.html", "never retire")]);
    successful_compilation_value(write_project_outputs(
        &prior,
        &always_write_options(root.clone(), Some(project_root.clone())),
    ));
    let options = always_write_options(root.clone(), None);
    let prior_manifest = read_bytes(&root.join(BUILD_MANIFEST_FILENAME));
    let mut current = pages(&[("index.html", "new page"), ("sub/child.html", "new child")]);
    current
        .output_files
        .insert(1, OutputFile::new("empty".into(), FileKind::Directory));
    let previous = tree(&project_root);
    let child = root.join("sub/child.html");
    let fault_path = child.clone();
    let fault_root = root.clone();
    let result = observe(
        move |step, path| {
            if step == Step::Install && path == fault_path {
                assert_eq!(read_bytes(&fault_root.join("index.html")), b"new page");
                assert_directory(&fault_root.join("empty"));
                return Err(io::Error::other(INJECTED));
            }
            Ok(())
        },
        || write_project_outputs(&current, &options),
    );
    assert!(restored_failure(result, &child).message.contains(INJECTED));
    assert_eq!(tree(&project_root), previous);

    let fresh = project_root.join("fresh");
    fs::create_dir(&fresh).unwrap();
    for name in ["stale.html", BUILD_MANIFEST_FILENAME] {
        fs::copy(root.join(name), fresh.join(name)).unwrap();
    }
    successful_compilation_value(write_project_outputs(&current, &options));
    successful_compilation_value(write_project_outputs(
        &current,
        &always_write_options(fresh.clone(), None),
    ));
    assert_eq!(tree(&root), tree(&fresh));
    assert_eq!(read_bytes(&root.join("stale.html")), b"never retire");
    assert_eq!(
        read_bytes(&root.join(BUILD_MANIFEST_FILENAME)),
        prior_manifest
    );
}

#[test]
fn a_stale_hold_failure_revises_the_manifest_or_restores_the_batch() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = always_write_options(root.clone(), Some(project_root.clone()));
    let before = pages(&[
        ("index.html", "old parent"),
        ("retired/old.html", "old route"),
        ("z-retained.html", "keep until next build"),
    ]);
    let after = pages(&[("index.html", "new parent"), ("extra.html", "new route")]);
    successful_compilation_value(write_project_outputs(&before, &options));
    let previous = tree(&project_root);
    let retained = root.join("z-retained.html");
    let manifest = root.join(BUILD_MANIFEST_FILENAME);

    for fail_revised_manifest in [true, false] {
        let fault_path = retained.clone();
        let manifest_path = manifest.clone();
        let retired = root.join("retired/old.html");
        let mut staged_manifest = false;
        let result = observe(
            move |step, path| {
                if step == Step::Hold && path == fault_path {
                    assert_path_missing(&retired);
                    return Err(io::Error::other("cannot retire stale page"));
                }
                if fail_revised_manifest
                    && matches!(step, Step::Stage(_))
                    && path == manifest_path
                    && std::mem::replace(&mut staged_manifest, true)
                {
                    assert_path_missing(&retired);
                    return Err(io::Error::other(INJECTED));
                }
                Ok(())
            },
            || write_project_outputs(&after, &options),
        );
        if fail_revised_manifest {
            assert!(
                restored_failure(result, &manifest)
                    .message
                    .contains(INJECTED)
            );
            assert_eq!(tree(&project_root), previous);
        } else {
            let warnings = successful_compilation_value(result).into_warning_messages();
            assert_eq!(
                warnings,
                [format!(
                    "Warning: failed to remove stale artifact '{}': cannot retire stale page",
                    portable_path_text(&retained)
                )]
            );
            assert_eq!(read_bytes(&retained), b"keep until next build");
            assert_path_missing(&root.join("retired"));
            assert_eq!(read_bytes(&root.join("index.html")), b"new parent");
            assert_eq!(
                read_html_manifest(&root),
                valid_manifest(
                    ["extra.html", "index.html", "z-retained.html"]
                        .map(PathBuf::from)
                        .into(),
                    BuildProfile::Dev
                ),
            );
        }
    }

    successful_compilation_value(write_project_outputs(&after, &options));
    let fresh = project_root.join("fresh");
    successful_compilation_value(write_project_outputs(
        &after,
        &always_write_options(fresh.clone(), Some(project_root)),
    ));
    assert_eq!(tree(&root), tree(&fresh));
}

#[test]
fn retained_stale_paths_follow_ancestor_renames_in_the_committed_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = skip_unchanged_options(root.clone(), Some(project_root));
    let before = pages(&[
        ("Blog/News/old.html", "keep"),
        ("Blog/News/index.html", "page"),
    ]);
    successful_compilation_value(write_project_outputs(&before, &options));
    if !root.join("blog/news/old.html").exists() {
        return; // Distinct directories, no spelling change.
    }
    let after = pages(&[("blog/news/index.html", "page")]);
    for repeat in [false, true] {
        let summary = observe(
            move |step, path| {
                if step == Step::Hold && path.ends_with("old.html") {
                    return Err(io::Error::other("persistent failure"));
                }
                assert!(
                    !repeat || step != Step::Install,
                    "no rewrite on retry: {path:?}"
                );
                Ok(())
            },
            || write_project_outputs(&after, &options),
        );
        let warnings = successful_compilation_value(summary).into_warning_messages();
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("persistent failure"))
        );
        assert!(tree(&root).contains_key(Path::new("blog/news/old.html")));
        assert_eq!(
            read_html_manifest(&root),
            valid_manifest(
                ["blog/news/index.html", "blog/news/old.html"]
                    .map(PathBuf::from)
                    .into(),
                BuildProfile::Dev,
            )
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_new_file_needs_rollback_delete_rights_before_stale_retirement() {
    // SAFETY: geteuid reads the effective identity without changing it.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = always_write_options(root.clone(), Some(project_root.clone()));
    successful_compilation_value(write_project_outputs(
        &pages(&[("old.html", "previous")]),
        &options,
    ));
    let assets = root.join("assets");
    fs::create_dir(&assets).unwrap();
    let chmod = |args: &[&str]| {
        assert!(
            std::process::Command::new("/bin/chmod")
                .args(args)
                .arg(&assets)
                .status()
                .unwrap()
                .success()
        );
    };
    chmod(&["+a", "everyone deny delete_child"]);
    let control = assets.join("control");
    fs::write(&control, b"unmanaged").unwrap();
    assert_eq!(
        fs::remove_file(&control).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    let before = tree(&project_root);
    let after = pages(&[("assets/new.html", "new"), ("last.html", "last")]);
    let mutated = std::rc::Rc::new(std::cell::Cell::new(false));
    let observed = mutated.clone();
    let result = observe(
        move |step, path| {
            if matches!(step, Step::Hold | Step::CreateDirectory | Step::Install) {
                observed.set(true);
            }
            if step == Step::Install && path.ends_with("last.html") {
                return Err(io::Error::other(INJECTED));
            }
            Ok(())
        },
        || write_project_outputs(&after, &options),
    );
    let failure = result.expect_err("the new file could not be removed on rollback");
    assert!(!mutated.get(), "refusal must precede even the stale hold");
    assert_eq!(
        failure.primary.host_path.as_deref(),
        Some(assets.join("new.html").as_path())
    );
    assert_eq!(tree(&project_root), before);
    chmod(&["-N"]);
}

#[cfg(target_os = "macos")]
#[test]
fn an_implicit_parent_with_inherited_delete_denial_stops_before_any_hold() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = always_write_options(root.clone(), Some(project_root.clone()));
    successful_compilation_value(write_project_outputs(
        &pages(&[("old.html", "old")]),
        &options,
    ));
    assert!(
        std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone deny delete,directory_inherit,only_inherit"])
            .arg(&root)
            .status()
            .unwrap()
            .success()
    );
    let before = tree(&project_root);
    let result = observe(
        |step, path| {
            assert!(
                !matches!(step, Step::Hold | Step::CreateDirectory | Step::Install),
                "{step:?} {path:?}"
            );
            Ok(())
        },
        || write_project_outputs(&pages(&[("implicit/page.html", "page")]), &options),
    );
    let failure = result.expect_err("a late failure could strand the new directory");
    assert!(failure.primary.message.contains("inheritable macOS ACL"));
    assert_eq!(tree(&project_root), before);
}

#[test]
fn late_retained_stale_conflict_restores_earlier_retirements() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = always_write_options(root.clone(), Some(project_root.clone()));
    let before = pages(&[("a-retired.html", "old route"), ("page.html", "old page")]);
    let after = pages(&[("PAGE.html", "new page"), ("extra.html", "new route")]);
    successful_compilation_value(write_project_outputs(&before, &options));
    if root.join("PAGE.html").try_exists().unwrap() {
        // On a folding volume `page.html` is already a live destination, not a stale claim.
        return;
    }
    let previous = tree(&project_root);
    let stale = root.join("page.html");
    let fault_path = stale.clone();
    let retired = root.join("a-retired.html");
    let result = observe(
        move |step, path| {
            if step == Step::Hold && path == fault_path {
                assert_path_missing(&retired);
                return Err(io::Error::other("cannot retire conflicting spelling"));
            }
            Ok(())
        },
        || write_project_outputs(&after, &options),
    );
    let failure = restored_failure(result, &stale);
    assert_output_rejection(&Err(failure.into()), "retained-manifest-path-conflict");
    assert_eq!(tree(&project_root), previous);

    successful_compilation_value(write_project_outputs(&after, &options));
    let fresh = project_root.join("fresh");
    successful_compilation_value(write_project_outputs(
        &after,
        &always_write_options(fresh.clone(), Some(project_root)),
    ));
    assert_eq!(tree(&root), tree(&fresh));
}

#[test]
fn failed_inverse_reports_backups_and_quarantines_overlapping_publications() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = always_write_options(root.clone(), Some(project_root.clone()));
    let before = pages(&[("index.html", "old parent"), ("sub/leaf.html", "old leaf")]);
    let after = pages(&[("index.html", "new parent"), ("sub/leaf.html", "new leaf")]);
    successful_compilation_value(write_project_outputs(&before, &options));
    let previous_manifest = read_bytes(&root.join(BUILD_MANIFEST_FILENAME));
    let leaf = root.join("sub/leaf.html");
    let fault_path = leaf.clone();
    let result = observe(
        move |step, path| match (step, path == fault_path) {
            (Step::Install, true) => Err(io::Error::other(INJECTED)),
            (Step::Undo, true) => Err(io::Error::other("injected inverse failure")),
            _ => Ok(()),
        },
        || write_project_outputs(&after, &options),
    );
    // Even an assertion failure must not leave inode-based blocks after the fixture is deleted.
    struct ClearQuarantine<'a>(&'a Path);
    impl Drop for ClearQuarantine<'_> {
        fn drop(&mut self) {
            clear_quarantine(self.0);
        }
    }
    let quarantine = ClearQuarantine(&root);
    let failure = result.expect_err("failed install and inverse").primary;
    assert_eq!(failure.host_path.as_deref(), Some(leaf.as_path()));
    let message = &failure.message;
    let recovery = private_directory(&project_root);
    for text in [INJECTED, "injected inverse failure", "Publication blocked."] {
        assert!(message.contains(text), "{message}");
    }
    assert!(
        message.contains(&format!(
            "Recovery location: '{}'",
            portable_path_text(&recovery)
        )),
        "{message}"
    );
    let backups = directory_files(&recovery);
    let mapping = |original: &Path, old_bytes: &[u8]| {
        let (slot, _) = backups
            .iter()
            .find(|(_, bytes)| bytes.as_slice() == old_bytes)
            .expect("original bytes in a recovery slot");
        format!(
            "Restore '{}' to '{}'.",
            portable_path_text(recovery.join(slot)),
            portable_path_text(original)
        )
    };
    let parent = root.join("index.html");
    assert_eq!(
        message.split_once("Pending actions in order:\n").unwrap().1,
        [
            mapping(&leaf, b"old leaf"),
            format!("Remove new file '{}'.", portable_path_text(&parent)),
            mapping(&parent, b"old parent"),
        ]
        .join("\n")
    );
    assert_path_missing(&leaf);
    assert_eq!(read_bytes(&root.join("index.html")), b"new parent");
    assert_eq!(
        read_bytes(&root.join(BUILD_MANIFEST_FILENAME)),
        previous_manifest
    );

    let damaged = tree(&project_root);
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let fresh_worker = pages(&[("worker.html", "retry")]);
                let assert_blocked = |candidate: &Path| {
                    let failure = write_project_outputs(
                        &fresh_worker,
                        &always_write_options(candidate.to_path_buf(), None),
                    )
                    .expect_err("a fresh worker must not publish into quarantined output")
                    .primary;
                    assert_eq!(failure.host_path.as_deref(), Some(candidate));
                    assert!(
                        failure.message.contains("Publication blocked"),
                        "{failure:?}"
                    );
                    assert!(
                        failure
                            .message
                            .contains(portable_path_text(&recovery).as_str()),
                        "{failure:?}"
                    );
                };
                for candidate in [root.as_path(), &root.join("sub"), project_root.as_path()] {
                    assert_blocked(candidate);
                }
                assert_eq!(tree(&project_root), damaged);

                #[cfg(target_os = "linux")]
                {
                    // Give the pending directory a new path without changing its device/inode.
                    let relocated = project_root.join("relocated");
                    fs::rename(root.join("sub"), &relocated).unwrap();
                    assert_blocked(&relocated);
                    assert_path_missing(&relocated.join("worker.html"));
                }

                let unrelated = project_root.join("unrelated");
                successful_compilation_value(write_project_outputs(
                    &fresh_worker,
                    &always_write_options(unrelated.clone(), None),
                ));
                assert_eq!(read_bytes(&unrelated.join("worker.html")), b"retry");
            })
            .join()
            .unwrap();
    });
    drop(quarantine);
}

#[test]
fn discard_failure_warns_after_commit_and_allows_the_next_publication() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = always_write_options(root.clone(), Some(project_root.clone()));
    let before = pages(&[
        ("index.html", "old parent"),
        ("retired/old.html", "old route"),
    ]);
    let after = pages(&[("index.html", "new parent"), ("extra.html", "new route")]);
    successful_compilation_value(write_project_outputs(&before, &options));
    let result = observe(
        |step, _| {
            if step == Step::Discard {
                return Err(io::Error::other(INJECTED));
            }
            Ok(())
        },
        || write_project_outputs(&after, &options),
    );
    let warnings = successful_compilation_value(result).into_warning_messages();
    let private = private_directory(&project_root);
    assert_eq!(
        warnings,
        [format!(
            "Warning: failed to remove private output directory '{}': {INJECTED}",
            portable_path_text(&private)
        )]
    );
    let abandoned = tree(&private);
    assert!(
        abandoned
            .values()
            .any(|(_, node)| matches!(node, Node::File(bytes) if bytes == b"old parent"))
    );
    let fresh = project_root.join("fresh");
    successful_compilation_value(write_project_outputs(
        &after,
        &always_write_options(fresh.clone(), Some(project_root)),
    ));
    let committed = tree(&fresh);
    assert_eq!(tree(&root), committed);

    successful_compilation_value(write_project_outputs(&after, &options));
    assert_eq!(tree(&root), committed);
    assert_eq!(tree(&private), abandoned);
}

#[test]
fn file_and_nested_case_transitions_restore_native_spellings_on_failure() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = skip_unchanged_options(root.clone(), Some(project_root.clone()));
    let before = pages(&[("page.html", "page"), ("docs/chapter/entry.html", "entry")]);
    let after = pages(&[("PAGE.html", "page"), ("Docs/Chapter/Entry.html", "entry")]);
    successful_compilation_value(write_project_outputs(&before, &options));
    fs::write(root.join("docs/chapter/keep.txt"), b"unmanaged").unwrap();
    let folding = root.join("PAGE.html").try_exists().unwrap();
    let previous = tree(&project_root);
    let nested = root.join("Docs/Chapter/Entry.html");
    let fault_path = nested.clone();
    let fault_root = root.clone();
    // Folding volumes rename existing entries; sensitive volumes retire and install distinct names.
    let operation = if folding { Step::Rename } else { Step::Install };
    let result = observe(
        move |step, path| {
            if step == operation && path == fault_path {
                let live = tree(&fault_root);
                assert!(live.contains_key(Path::new("PAGE.html")), "{live:?}");
                assert!(live.contains_key(Path::new("Docs/Chapter")), "{live:?}");
                assert_eq!(
                    live.contains_key(Path::new("Docs/Chapter/entry.html")),
                    folding,
                    "{live:?}"
                );
                return Err(io::Error::other(INJECTED));
            }
            Ok(())
        },
        || write_project_outputs(&after, &options),
    );
    assert!(restored_failure(result, &nested).message.contains(INJECTED));
    assert_eq!(tree(&project_root), previous);

    successful_compilation_value(write_project_outputs(&after, &options));
    let fresh = project_root.join("fresh");
    successful_compilation_value(write_project_outputs(
        &after,
        &skip_unchanged_options(fresh.clone(), Some(project_root)),
    ));
    let unmanaged = fresh.join(if folding {
        "Docs/Chapter"
    } else {
        "docs/chapter"
    });
    fs::create_dir_all(&unmanaged).unwrap();
    fs::write(unmanaged.join("keep.txt"), b"unmanaged").unwrap();
    assert_eq!(tree(&root), tree(&fresh));
}

#[test]
fn each_shape_blocker_requires_a_matching_v4_manifest() {
    #[derive(Debug)]
    enum PriorManifest {
        Unlisted,
        Missing,
        Legacy,
        OtherExtensions,
        OtherBuilder,
        OtherProfile,
        Disabled,
    }

    for (before_path, other_path, after_path, reason) in [
        (
            "route.html",
            "sibling.html",
            "route.html/a/leaf.html",
            "directory-destination-exists-as-non-directory",
        ),
        (
            "route.html/a/leaf.html",
            "route.html/peer.html",
            "route.html",
            "file-destination-exists-as-non-file",
        ),
    ] {
        for state in [
            PriorManifest::Unlisted,
            PriorManifest::Missing,
            PriorManifest::Legacy,
            PriorManifest::OtherExtensions,
            PriorManifest::OtherBuilder,
            PriorManifest::OtherProfile,
            PriorManifest::Disabled,
        ] {
            let temp = tempfile::tempdir().unwrap();
            let project_root = temp.path().canonicalize().unwrap();
            let root = project_root.join("dev");
            let manifest = root.join(BUILD_MANIFEST_FILENAME);
            let before = pages(&[
                ("index.html", "old parent"),
                (before_path, "old route"),
                (other_path, "old peer"),
            ]);
            let mut after = pages(&[("index.html", "new parent"), (after_path, "new route")]);
            // Reading the deferred source would mask the earlier ownership refusal.
            let source_id = after
                .resource_inputs
                .register_source(project_root.join("absent.bin"));
            after
                .deferred_resources
                .push(crate::build_system::build::DeferredResourceOutput {
                    source_id,
                    relative_output_path: "asset.bin".into(),
                });
            let options = always_write_options(root.clone(), Some(project_root.clone()));
            successful_compilation_value(write_project_outputs(&before, &options));
            fs::write(root.join("keep.txt"), b"unmanaged neighbour").unwrap();

            let paths = ["index.html", before_path, other_path];
            match state {
                PriorManifest::Unlisted => write_v4_manifest_text(
                    &root,
                    "html",
                    "dev",
                    ".html,.js,.wasm",
                    &["index.html", other_path],
                ),
                PriorManifest::Missing => fs::remove_file(manifest).unwrap(),
                PriorManifest::Legacy => {
                    fs::write(
                        manifest,
                        format!("# moth-manifest v3\n# builder: html\n{}", paths.join("\n")),
                    )
                    .unwrap();
                }
                PriorManifest::OtherExtensions => {
                    write_v4_manifest_text(&root, "html", "dev", ".html,.js", &paths);
                }
                PriorManifest::OtherBuilder => {
                    write_v4_manifest_text(&root, "other", "dev", ".html,.js,.wasm", &paths);
                }
                PriorManifest::OtherProfile => {
                    write_v4_manifest_text(&root, "html", "release", ".html,.js,.wasm", &paths);
                }
                PriorManifest::Disabled => {}
            }
            let options = if matches!(state, PriorManifest::Disabled) {
                always_write_options(root.clone(), None)
            } else {
                options
            };
            let result = refuse_shape(&project_root, &after, &options);
            match state {
                PriorManifest::OtherBuilder | PriorManifest::OtherProfile => {
                    assert_output_owner_conflict(&result, &root);
                }
                _ => {
                    let Err(failure) = result else {
                        panic!("{state:?} must not authorize {before_path} → {after_path}");
                    };
                    // An ordinary file ancestor is not a dangling link.
                    assert_output_rejection(&Err(failure), reason);
                }
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn native_and_planned_spellings_both_enforce_file_ancestor_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = always_write_options(root.clone(), Some(project_root.clone()));
    fs::create_dir_all(root.join("slots")).unwrap();
    std::os::unix::fs::symlink("slots", root.join("alias")).unwrap();
    let claims = pages(&[
        ("alias/CAFE\u{301}.html", "file"),
        ("slots/cafe\u{301}.html/index.html", "page"),
    ]);
    for seeded in [false, true] {
        if seeded {
            successful_compilation_value(write_project_outputs(
                &pages(&[("slots/café.html/index.html", "old")]),
                &options,
            ));
        }
        let failure = refuse_shape(&project_root, &claims, &options)
            .expect_err("a planned file is an ancestor of the other claim");
        let reason = if root.join("alias/CAFE\u{301}.html").is_dir() {
            // Folding volumes already reject a linked directory as a blocker.
            "file-destination-exists-as-non-file"
        } else {
            "file-ancestor-conflict"
        };
        assert_output_rejection(&Err(failure), reason);
    }
}

#[test]
fn a_manifest_file_record_under_a_native_alias_blocks_directory_collapse() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = always_write_options(root.clone(), Some(project_root.clone()));
    let leaf = "café.html/index.html";
    let alias = "cafe\u{301}.html";
    successful_compilation_value(write_project_outputs(&pages(&[(leaf, "page")]), &options));
    if !root.join(alias).is_dir() {
        return; // Distinct names on a normalization-sensitive filesystem.
    }
    write_v4_manifest_text(&root, "html", "dev", ".html,.js,.wasm", &[alias, leaf]);
    let failure = refuse_shape(&project_root, &pages(&[(alias, "file")]), &options)
        .expect_err("the old directory is also recorded as a file");
    assert_output_rejection(&Err(failure), "file-destination-exists-as-non-file");
}

#[test]
fn directory_collapse_refuses_unsafe_or_unproven_descendants() {
    const BRANCH: &str = "route.html/a/b.html";
    const LEAF: &str = "route.html/a/b.html/leaf.html";
    const PEER: &str = "route.html/peer.html";

    for case in [
        "empty root",
        "empty descendant",
        "untracked file",
        "retained directory record",
        "read-only file",
        "retained folded spelling",
        "retained folded root",
        #[cfg(unix)]
        "read-only directory",
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        "denied to owner",
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        "directory attribute",
        #[cfg(windows)]
        "directory stream",
        #[cfg(any(unix, windows))]
        "hard-linked file",
        #[cfg(unix)]
        "linked file",
        #[cfg(unix)]
        "linked directory",
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        "fifo",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let project_root = temp.path().canonicalize().unwrap();
        let root = project_root.join("dev");
        let options = always_write_options(root.clone(), Some(project_root.clone()));
        let before = pages(&[
            ("index.html", "old parent"),
            (LEAF, "old leaf"),
            (PEER, "old peer"),
        ]);
        let after = pages(&[("index.html", "new parent"), ("route.html", "flat route")]);
        successful_compilation_value(write_project_outputs(&before, &options));
        fs::write(root.join("keep.txt"), b"unmanaged neighbour").unwrap();
        let leaf = root.join(LEAF);
        let original_permissions = fs::metadata(&leaf).unwrap().permissions();

        match case {
            "empty root" => {
                fs::remove_dir_all(root.join("route.html")).unwrap();
                fs::create_dir(root.join("route.html")).unwrap();
            }
            "empty descendant" => fs::create_dir(root.join(BRANCH).join("empty")).unwrap(),
            "untracked file" => fs::write(root.join(BRANCH).join("manual.html"), b"mine").unwrap(),
            #[cfg(unix)]
            "read-only directory" => {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(root.join(BRANCH), fs::Permissions::from_mode(0o555)).unwrap();
            }
            "retained folded root" => {
                if !root.join("Route.html").is_dir() {
                    continue;
                }
                write_v4_manifest_text(
                    &root,
                    "html",
                    "dev",
                    ".html,.js,.wasm",
                    &["index.html", "Route.html", LEAF, PEER],
                );
            }
            "retained directory record" | "retained folded spelling" => {
                let record = if case == "retained folded spelling" {
                    let alias = "route.html/a/B.html";
                    if !root.join(alias).is_dir() {
                        continue;
                    }
                    alias
                } else {
                    BRANCH
                };
                // All actual files remain tracked, but the directory also has a stale file claim.
                write_v4_manifest_text(
                    &root,
                    "html",
                    "dev",
                    ".html,.js,.wasm",
                    &["index.html", record, LEAF, PEER],
                );
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "denied to owner" => {
                use std::os::unix::fs::PermissionsExt;
                // SAFETY: geteuid only queries the effective identity.
                if unsafe { libc::geteuid() } == 0 {
                    continue;
                }
                fs::set_permissions(&leaf, fs::Permissions::from_mode(0o460)).unwrap();
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "directory attribute" => {
                use rustix::fs::{XattrFlags, setxattr};
                setxattr(
                    root.join(BRANCH),
                    c"user.moth",
                    b"unknown",
                    XattrFlags::empty(),
                )
                .unwrap();
            }
            #[cfg(windows)]
            "directory stream" => {
                fs::write(root.join(format!("{BRANCH}:local")), b"unknown").unwrap()
            }
            "read-only file" => {
                let mut read_only = original_permissions.clone();
                read_only.set_readonly(true);
                fs::set_permissions(&leaf, read_only).unwrap();
            }
            #[cfg(any(unix, windows))]
            "hard-linked file" => {
                fs::hard_link(&leaf, project_root.join("outside-link")).unwrap();
            }
            #[cfg(unix)]
            "linked file" => {
                fs::remove_file(&leaf).unwrap();
                std::os::unix::fs::symlink("../../peer.html", &leaf).unwrap();
            }
            #[cfg(unix)]
            "linked directory" => {
                fs::rename(root.join(BRANCH), root.join("neighbour")).unwrap();
                std::os::unix::fs::symlink("../../neighbour", root.join(BRANCH)).unwrap();
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "fifo" => {
                use std::os::unix::ffi::OsStrExt;
                fs::remove_file(&leaf).unwrap();
                let path = std::ffi::CString::new(leaf.as_os_str().as_bytes()).unwrap();
                // SAFETY: path names a missing entry and is NUL terminated.
                assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
            }
            _ => unreachable!("unexpected fixture: {case}"),
        }

        let result = refuse_shape(&project_root, &after, &options);
        #[cfg(unix)]
        if case == "read-only directory" {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(root.join(BRANCH), fs::Permissions::from_mode(0o755)).unwrap();
        }
        if matches!(case, "read-only file" | "denied to owner") {
            fs::set_permissions(&leaf, original_permissions).unwrap();
        }
        #[cfg(windows)]
        if case == "directory stream" {
            assert_eq!(
                fs::read(root.join(format!("{BRANCH}:local"))).unwrap(),
                b"unknown"
            );
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if case == "directory attribute" {
            let mut bytes = [0; 7];
            rustix::fs::getxattr(root.join(BRANCH), c"user.moth", &mut bytes[..]).unwrap();
            assert_eq!(&bytes, b"unknown");
        }
        let failure = result.expect_err(case);
        assert_output_rejection(
            &Err(failure),
            if case == "retained folded root" {
                "retained-manifest-path-conflict"
            } else {
                "file-destination-exists-as-non-file"
            },
        );

        #[cfg(any(unix, windows))]
        if case == "hard-linked file" {
            fs::write(project_root.join("outside-link"), b"still linked").unwrap();
            assert_eq!(read_bytes(&leaf), b"still linked");
        }
    }
}

#[test]
fn live_descendant_claims_cannot_be_consumed_by_a_shape_transition() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = always_write_options(root.clone(), Some(project_root.clone()));
    let before = pages(&[
        ("index.html", "old parent"),
        ("route.html/sub/leaf.html", "old leaf"),
    ]);
    successful_compilation_value(write_project_outputs(&before, &options));

    for claim in [
        OutputFile::new(
            "route.html/sub/leaf.html".into(),
            FileKind::Html("still live".into()),
        ),
        OutputFile::new("route.html/sub".into(), FileKind::Directory),
    ] {
        let mut after = pages(&[("index.html", "new parent"), ("route.html", "flat route")]);
        after.output_files.push(claim);
        let result = refuse_shape(&project_root, &after, &options);
        let failure = result.expect_err("a live descendant cannot coexist with a file ancestor");
        assert_output_rejection(&Err(failure), "file-ancestor-conflict");
    }
}

#[test]
fn shape_changes_roll_back_after_blocking_holds_and_late_install_failures() {
    let flat = [("route.html", "flat route")];
    let nested = [
        ("route.html/sub/child.html", "child"),
        ("route.html/sub/deep/leaf.html", "leaf"),
    ];

    for (before_shape, after_shape, collapse) in [
        (flat.as_slice(), nested.as_slice(), false),
        (nested.as_slice(), flat.as_slice(), true),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let project_root = temp.path().canonicalize().unwrap();
        let root = project_root.join("dev");
        let options = skip_unchanged_options(root.clone(), Some(project_root.clone()));
        let mut before = pages(before_shape);
        before
            .output_files
            .extend(pages(&[("page.html", "neighbour page")]).output_files);
        let mut after = pages(&[("PAGE.html", "neighbour page")]);
        if !collapse {
            after
                .output_files
                .push(OutputFile::new("route.html".into(), FileKind::Directory));
        }
        after.output_files.extend(pages(after_shape).output_files);
        after
            .output_files
            .extend(pages(&[("zz-last.html", "last page")]).output_files);
        successful_compilation_value(write_project_outputs(&before, &options));

        let add_neighbours = |root: &Path| {
            fs::write(root.join("route-keep.txt"), b"unmanaged neighbour").unwrap();
            fs::create_dir(root.join("route-keep")).unwrap();
        };
        add_neighbours(&root);
        fs::write(project_root.join("source.txt"), b"outside output").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let set_mode = |relative, mode| {
                fs::set_permissions(root.join(relative), fs::Permissions::from_mode(mode)).unwrap();
            };
            if collapse {
                set_mode("route.html/sub", 0o750);
                set_mode(nested[1].0, 0o640);
            } else {
                set_mode(flat[0].0, 0o640);
            }
        }
        let previous = tree(&project_root);

        let blocker = root.join("route.html");
        let fault_path = blocker.clone();
        let mut held = Vec::new();
        let result = observe(
            move |step, path| {
                if step != Step::Hold || !path.starts_with(&fault_path) {
                    return Ok(());
                }
                if path != fault_path {
                    if fs::symlink_metadata(path).unwrap().is_dir() {
                        assert!(fs::read_dir(path).unwrap().next().is_none(), "{path:?}");
                    }
                    held.push(path.strip_prefix(&fault_path).unwrap().to_path_buf());
                    return Ok(());
                }

                if collapse {
                    // The shape blocker can move only after its files and deeper directories.
                    assert_eq!(held.len(), 4, "{held:?}");
                    for (relative, _) in nested {
                        let relative = Path::new(relative).strip_prefix("route.html").unwrap();
                        assert!(
                            held[..2].iter().any(|path| path.as_path() == relative),
                            "{held:?}"
                        );
                    }
                    assert_eq!(held[2..], ["sub/deep", "sub"].map(PathBuf::from));
                    assert!(fs::read_dir(path).unwrap().next().is_none());
                } else {
                    assert_eq!(read_bytes(path), b"flat route");
                }
                Err(io::Error::other(INJECTED))
            },
            || write_project_outputs(&after, &options),
        );
        assert!(
            restored_failure(result, &blocker)
                .message
                .contains(INJECTED)
        );
        assert_eq!(tree(&project_root), previous);

        let last = root.join("zz-last.html");
        let fault_path = last.clone();
        let fault_root = root.clone();
        let result = observe(
            move |step, path| {
                if step != Step::Install || path != fault_path {
                    return Ok(());
                }
                if collapse {
                    assert_eq!(read_bytes(&fault_root.join("route.html")), b"flat route");
                } else {
                    assert_eq!(read_bytes(&fault_root.join(nested[0].0)), b"child");
                    assert_eq!(read_bytes(&fault_root.join(nested[1].0)), b"leaf");
                }
                let live = tree(&fault_root);
                assert!(live.contains_key(Path::new("PAGE.html")), "{live:?}");
                assert!(!live.contains_key(Path::new("page.html")), "{live:?}");
                Err(io::Error::other(INJECTED))
            },
            || write_project_outputs(&after, &options),
        );
        assert!(restored_failure(result, &last).message.contains(INJECTED));
        assert_eq!(tree(&project_root), previous);

        let summary = successful_compilation_value(write_project_outputs(&after, &options));
        assert!(summary.into_warning_messages().is_empty());
        let fresh = project_root.join("fresh");
        successful_compilation_value(write_project_outputs(
            &after,
            &skip_unchanged_options(fresh.clone(), Some(project_root)),
        ));
        add_neighbours(&fresh);
        let expected = tree(&fresh);
        assert_eq!(tree(&root), expected);

        successful_compilation_value(write_project_outputs(&after, &options));
        assert_eq!(tree(&root), expected);
    }
}

#[test]
fn case_changed_shapes_include_explicit_directory_only_claims() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().canonicalize().unwrap();
    let root = project_root.join("dev");
    let options = always_write_options(root.clone(), Some(project_root));
    let flat = pages(&[("route.html", "flat route"), ("empty.html", "old file")]);
    successful_compilation_value(write_project_outputs(&flat, &options));

    let mut nested = pages(&[("Route.html/leaf.html", "leaf")]);
    nested
        .output_files
        .push(OutputFile::new("Empty.html".into(), FileKind::Directory));
    successful_compilation_value(write_project_outputs(&nested, &options));
    let expanded = tree(&root);
    assert!(expanded.contains_key(Path::new("Route.html/leaf.html")));
    assert_eq!(expanded[Path::new("Empty.html")].1, Node::Directory);
    assert!(!expanded.contains_key(Path::new("route.html")));
    assert!(!expanded.contains_key(Path::new("empty.html")));
    assert_eq!(
        read_html_manifest(&root),
        valid_manifest(
            vec![PathBuf::from("Route.html/leaf.html")],
            BuildProfile::Dev
        )
    );

    let collapsed = pages(&[("route.html", "flat again")]);
    successful_compilation_value(write_project_outputs(&collapsed, &options));
    let committed = tree(&root);
    assert_eq!(
        committed[Path::new("route.html")].1,
        Node::File(b"flat again".to_vec())
    );
    assert_eq!(committed[Path::new("Empty.html")].1, Node::Directory);
    assert!(!committed.contains_key(Path::new("Route.html")));
    assert_eq!(
        read_html_manifest(&root),
        valid_manifest(vec![PathBuf::from("route.html")], BuildProfile::Dev)
    );
}
