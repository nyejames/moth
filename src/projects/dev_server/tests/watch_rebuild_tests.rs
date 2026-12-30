//! Tests that real watchers and builds converge on what a fresh build would select.

use super::{
    DevBuildCompilation, DevBuildExecutor, DevBuildRequest, DevBuildWorker, ProjectBuildExecutor,
    run_builds_until_stable, run_initial_build,
};
use crate::build_system::build::{BuildResult, BuilderSelection};
use crate::build_system::output::OutputWriteSummary;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::projects::dev_server::server::resolve_dev_runtime_paths;
use crate::projects::dev_server::state::DevServerState;
use crate::projects::dev_server::watch::{
    WatchScope, WatchSession, collect_fingerprints, detect_changes,
};
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use notify::{RecommendedWatcher, Watcher, WatcherKind};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Edit = fn(&Path);
type AfterRead = Box<dyn FnOnce(&Path) + Send>;
type StartSession = fn(WatchScope, Duration) -> WatchSession;

const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The page expected after an edit, or the code of the diagnosed failure.
#[derive(Clone, Copy, Debug)]
enum Expected {
    Texts(&'static str),
    Diagnosed(&'static str),
}

/// Each worker takes at most one edit and applies it only after reading its inputs.
#[derive(Clone)]
struct EditingExecutor {
    inner: ProjectBuildExecutor,
    root: PathBuf,
    edits: Arc<Mutex<VecDeque<AfterRead>>>,
}

struct EditingWorker {
    inner: Box<dyn DevBuildWorker>,
    root: PathBuf,
    edit_after_reading: Option<AfterRead>,
}

impl DevBuildExecutor for EditingExecutor {
    fn build_config_inputs(&self) -> &BuildConfigInputSet {
        self.inner.build_config_inputs()
    }

    fn create_worker(&self, request: DevBuildRequest) -> Box<dyn DevBuildWorker> {
        Box::new(EditingWorker {
            inner: self.inner.create_worker(request),
            root: self.root.clone(),
            edit_after_reading: self.edits.lock().expect("edit lock").pop_front(),
        })
    }
}

impl DevBuildWorker for EditingWorker {
    fn request(&self) -> &DevBuildRequest {
        self.inner.request()
    }

    fn build(&mut self) -> DevBuildCompilation {
        let compilation = self.inner.build();
        if let Some(edit) = self.edit_after_reading.take() {
            edit(&self.root);
        }
        compilation
    }

    fn write_outputs(
        &mut self,
        build_result: &mut BuildResult,
    ) -> Result<OutputWriteSummary, PreparedFailure> {
        self.inner.write_outputs(build_result)
    }
}

/// One dev project started the way the server starts it, with the watcher first.
struct DevProject {
    _temp: tempfile::TempDir,
    root: PathBuf,
    entry_target: PathBuf,
    state: Arc<DevServerState>,
    executor: EditingExecutor,
    session: WatchSession,
    consumed: u64,
}

impl DevProject {
    fn start(
        start: impl FnOnce(WatchScope, Duration) -> WatchSession,
        selection: &str,
        prepare: Edit,
        edit_after_reading: Option<Edit>,
    ) -> Self {
        Self::start_for_target(start, edit_after_reading, |root| {
            fs::create_dir(root.join("data")).expect("create data directory");
            fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("write config");
            let body = if selection.contains('*') {
                "[loop selected |text|: ([text])]"
            } else {
                "[:([selected])]"
            };
            fs::write(
                root.join("@entry.moth"),
                format!("selected #= {selection}::Utf8\n[:<main>]\n{body}\n[:</main>]\n"),
            )
            .expect("write entry");
            prepare(root);
            root.to_path_buf()
        })
    }

    fn start_for_target(
        start: impl FnOnce(WatchScope, Duration) -> WatchSession,
        edit_after_reading: Option<Edit>,
        prepare: impl FnOnce(&Path) -> PathBuf,
    ) -> Self {
        let temp = tempfile::tempdir().expect("create dev project");
        let root = temp.path().canonicalize().expect("canonical dev project");
        let entry_target = prepare(&root);

        let paths = resolve_dev_runtime_paths(&entry_target);
        let state = Arc::new(DevServerState::new(paths.output_dir));
        let executor = EditingExecutor {
            inner: ProjectBuildExecutor::new(
                || BuilderSelection::new(HtmlProjectBuilder::new()),
                BuildConfigInputSet::new(),
            ),
            root: root.clone(),
            edits: Arc::new(Mutex::new(
                edit_after_reading
                    .into_iter()
                    .map(|edit| Box::new(edit) as AfterRead)
                    .collect(),
            )),
        };
        let mut session = start(paths.watch_scope, POLL_INTERVAL);
        run_initial_build(&state, &executor, &entry_target, &[], &mut session);
        Self {
            _temp: temp,
            root,
            entry_target,
            state,
            executor,
            session,
            consumed: 0,
        }
    }

    fn rebuild(&mut self) {
        self.consumed = run_builds_until_stable(
            &self.state,
            &self.executor,
            &self.entry_target,
            &[],
            &mut self.session,
        );
    }

    fn version(&self) -> u64 {
        let build = self.state.build_state.lock().expect("build state");
        build.last_build_version
    }

    fn assert_result(&self, expected: Expected, context: &str) {
        let build = self.state.build_state.lock().expect("build state");
        let summary = &build.last_build_messages_summary;
        match expected {
            Expected::Texts(texts) => {
                assert!(build.last_build_ok, "{context}: {summary}");
                let page = fs::read_to_string(build.output_dir.join("index.html"))
                    .expect("read the published page");
                let shown = page
                    .split_once("<main>")
                    .and_then(|(_, rest)| rest.split_once("</main>"))
                    .map(|(main, _)| main.trim());
                assert_eq!(shown, Some(texts), "{context}: {page}");
            }
            Expected::Diagnosed(code) => assert!(
                !build.last_build_ok && summary.contains(code),
                "{context}: {summary}"
            ),
        }
    }

    /// Each edit alone must wake the watcher and reach the result of a fresh build.
    fn assert_edits_converge(
        &mut self,
        context: &str,
        initial: Expected,
        edits: &[(&str, Edit, Expected)],
    ) {
        self.assert_result(initial, &format!("{context}: initial"));
        // A native backend can still report the setup writes. Consume them before the first edit.
        self.rebuild();

        for &(name, edit, expected) in edits {
            let context = format!("{context}: {name}");
            let version = self.version();
            let root = &self.root;
            self.session
                .wait_for_stable_change_after_edit(self.consumed, || edit(root))
                .unwrap_or_else(|error| panic!("{context}: no wake: {error}"));
            self.rebuild();
            assert!(self.version() > version, "{context}: no new build");
            self.assert_result(expected, &context);
        }
    }
}

fn for_each_backend(run: impl Fn(&str, StartSession)) {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    run("polling", WatchSession::start_polling_for_test);
    if RecommendedWatcher::kind() != WatcherKind::PollWatcher {
        run("notify", WatchSession::start_native_for_test);
    }
}

fn assert_edits_converge(
    selection: &str,
    prepare: Edit,
    initial: Expected,
    edits: &[(&str, Edit, Expected)],
) {
    for_each_backend(|backend, start| {
        let mut project = DevProject::start(start, selection, prepare, None);
        project.assert_edits_converge(&format!("{backend}: {selection}"), initial, edits);
    });
}

fn nothing(_: &Path) {}

#[test]
fn changing_only_a_receiver_selection_invalidates_the_warmed_importer() {
    const FULL: &str = "Message.caption, Message.summary";
    const REORDERED: &str = "Message.summary, Message.caption";
    const REDUCED: &str = "Message.summary";

    fn write_provider(root: &Path, selectors: &str) {
        let source = format!(
            "\
$export
Message = (text String)

$export
message #{{ -> Message:
    return Message(\"selected\")
}}

caption #{{this Message -> String:
    return this.internal()
}}

internal #{{this Message -> String:
    return this.text
}}

summary #{{this Message -> String:
    return \"summary\"
}}

$export
{selectors}
"
        );
        fs::write(root.join("provider/@mod.moth"), source).expect("write provider");
    }

    assert_edits_converge(
        "receiver publication",
        |root| {
            fs::create_dir(root.join("provider")).expect("create receiver provider");
            write_provider(root, FULL);
            fs::write(
                root.join("@entry.moth"),
                "@provider message\n\nvalue #= message()\ncaption #= value.caption()\n[:<main>[caption]</main>]\n",
            )
            .expect("write fixed importer");
        },
        Expected::Texts("selected"),
        &[
            (
                "reorder",
                |root| write_provider(root, REORDERED),
                Expected::Texts("selected"),
            ),
            (
                "remove used method",
                |root| write_provider(root, REDUCED),
                Expected::Diagnosed("MOTH-RULE-0048"),
            ),
            (
                "restore method",
                |root| write_provider(root, FULL),
                Expected::Texts("selected"),
            ),
        ],
    );
}

#[test]
fn editor_suffixed_selections_converge() {
    assert_edits_converge(
        "@data/*.tmp",
        nothing,
        Expected::Texts(""),
        &[
            (
                "add a match",
                |root| fs::write(root.join("data/a.tmp"), "A").unwrap(),
                Expected::Texts("(A)"),
            ),
            (
                "edit a match",
                |root| fs::write(root.join("data/a.tmp"), "BB").unwrap(),
                Expected::Texts("(BB)"),
            ),
            (
                "make a match invalid",
                |root| fs::write(root.join("data/a.tmp"), [0xff]).unwrap(),
                Expected::Diagnosed("MOTH-RULE-0063"),
            ),
            (
                "remove a match",
                |root| fs::remove_file(root.join("data/a.tmp")).unwrap(),
                Expected::Texts(""),
            ),
        ],
    );
    assert_edits_converge(
        "@cache.tmp/*.txt",
        |root| fs::create_dir(root.join("cache.tmp")).unwrap(),
        Expected::Texts(""),
        &[
            (
                "add a match below an editor-suffixed directory",
                |root| fs::write(root.join("cache.tmp/a.txt"), "A").unwrap(),
                Expected::Texts("(A)"),
            ),
            (
                "remove that directory",
                |root| fs::rename(root.join("cache.tmp"), root.join("_cache")).unwrap(),
                Expected::Diagnosed("MOTH-RULE-0063"),
            ),
            (
                "restore that directory",
                |root| fs::rename(root.join("_cache"), root.join("cache.tmp")).unwrap(),
                Expected::Texts("(A)"),
            ),
        ],
    );
}

#[test]
fn exact_editor_suffixed_file_recovers_and_updates() {
    assert_edits_converge(
        "@data/note.swp",
        nothing,
        Expected::Diagnosed("MOTH-RULE-0063"),
        &[
            (
                "create the missing file",
                |root| fs::write(root.join("data/note.swp"), "A").unwrap(),
                Expected::Texts("(A)"),
            ),
            (
                "edit the file",
                |root| fs::write(root.join("data/note.swp"), "BB").unwrap(),
                Expected::Texts("(BB)"),
            ),
        ],
    );
}

#[cfg(unix)]
#[test]
fn unusable_link_members_are_diagnosed_and_recover() {
    use std::os::unix::fs::symlink;

    assert_edits_converge(
        "@data/*.txt",
        |root| {
            fs::create_dir(root.join("_drafts")).unwrap();
            fs::write(root.join("_drafts/a.txt"), "hidden").unwrap();
        },
        Expected::Texts(""),
        &[
            (
                "add a dangling match",
                |root| symlink("absent", root.join("data/a.txt")).unwrap(),
                Expected::Diagnosed("MOTH-RULE-0063"),
            ),
            (
                "remove the dangling match",
                |root| fs::remove_file(root.join("data/a.txt")).unwrap(),
                Expected::Texts(""),
            ),
            (
                "add a match that leads into a hidden directory",
                |root| symlink("../_drafts/a.txt", root.join("data/a.txt")).unwrap(),
                Expected::Diagnosed("MOTH-RULE-0063"),
            ),
            (
                "retarget it to a missing editor-suffixed file",
                |root| {
                    symlink("../store.tmp", root.join("next")).unwrap();
                    fs::rename(root.join("next"), root.join("data/a.txt")).unwrap();
                },
                Expected::Diagnosed("MOTH-RULE-0063"),
            ),
            (
                "create the target",
                |root| fs::write(root.join("store.tmp"), "A").unwrap(),
                Expected::Texts("(A)"),
            ),
            (
                "make the intermediate link dangle",
                |root| {
                    fs::write(root.join("ready.md"), "BB").unwrap();
                    fs::remove_file(root.join("store.tmp")).unwrap();
                    symlink("absent", root.join("store.tmp")).unwrap();
                },
                Expected::Diagnosed("MOTH-RULE-0063"),
            ),
            (
                "repair only the intermediate link",
                |root| {
                    symlink("ready.md", root.join("next.swp")).unwrap();
                    fs::rename(root.join("next.swp"), root.join("store.tmp")).unwrap();
                },
                Expected::Texts("(BB)"),
            ),
        ],
    );
}

#[cfg(unix)]
#[test]
fn provider_link_retargets_rebuild_and_recover() {
    use std::os::unix::fs::symlink;

    fn retarget(root: &Path, target: &str) {
        // Keep the staging link out of ordinary watch interest so only the replacement can wake.
        let staging = root.join("_private/next");
        symlink(target, &staging).unwrap();
        fs::rename(staging, root.join("probe.wat")).unwrap();
    }

    const WAT: &str =
        "(module\n;; @moth.sig score {-> I32}\n(func (export \"run\") (result i32) i32.const 42))";

    fn restore_file(root: &Path) {
        let staging = root.join("_private/next");
        fs::write(&staging, WAT).unwrap();
        fs::rename(staging, root.join("probe.wat")).unwrap();
    }

    fn restore_link(root: &Path) {
        retarget(root, "visible.wat");
    }

    for_each_backend(|backend, start| {
        for (entry_name, restore) in [
            ("index.moth", restore_link as Edit),
            ("@entry.moth", restore_file),
        ] {
            let mut project = DevProject::start_for_target(start, None, |root| {
                fs::create_dir(root.join("_private")).unwrap();
                for target in ["visible.wat", "_private/first.wat", "_private/second.wat"] {
                    fs::write(root.join(target), WAT).unwrap();
                }
                // Only standalone discovery admits a visible provider under an alias.
                restore(root);
                let entry = root.join(entry_name);
                fs::write(&entry, "@probe.wat score\n[:<main>ready</main>]\n").unwrap();
                if entry_name == "@entry.moth" {
                    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").unwrap();
                    root.to_path_buf()
                } else {
                    entry
                }
            });
            project.assert_edits_converge(
                &format!("{backend}: {entry_name} provider link"),
                Expected::Texts("ready"),
                &[
                    (
                        "retarget into a hidden directory",
                        |root| retarget(root, "_private/first.wat"),
                        Expected::Diagnosed("MOTH-IMPORT-0005"),
                    ),
                    (
                        "retarget after the failed lookup",
                        |root| retarget(root, "_private/second.wat"),
                        Expected::Diagnosed("MOTH-IMPORT-0005"),
                    ),
                    (
                        "restore the public provider",
                        restore,
                        Expected::Texts("ready"),
                    ),
                ],
            );
        }
    });
}

#[test]
fn diagnosed_rebuild_at_cap_leaves_the_unread_repair_pending() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let mut trigger = None;
    let mut project = DevProject::start(
        |scope, _| {
            let (session, sender) = WatchSession::manual(scope);
            trigger = Some(sender);
            session
        },
        "@data/*.txt",
        |root| fs::write(root.join("data/a.txt"), "first").unwrap(),
        None,
    );
    let trigger = trigger.unwrap();
    let edits: [&[u8]; 5] = [b"second", b"third", b"fourth", &[0xff], b"repaired"];
    for bytes in edits {
        let trigger = trigger.clone();
        project
            .executor
            .edits
            .lock()
            .unwrap()
            .push_back(Box::new(move |root| {
                fs::write(root.join("data/a.txt"), bytes).unwrap();
                trigger.notify_change();
            }));
    }
    project.rebuild();
    assert_eq!(project.version(), 6);
    project.assert_result(Expected::Diagnosed("MOTH-RULE-0063"), "fifth rebuild");
    {
        let build = project.state.build_state.lock().unwrap();
        assert_eq!(build.served_artifacts_version, 5);
        let page = std::str::from_utf8(&build.served_artifacts[Path::new("index.html")]).unwrap();
        assert!(page.contains("(fourth)"));
    }
    let repair = project
        .session
        .wait_for_stable_change_within_deadline(project.consumed)
        .expect("the outer wait must see the repair without another edit");
    project.rebuild();
    assert_eq!(project.consumed, repair);
    assert_eq!(project.version(), 7);
    project.assert_result(Expected::Texts("(repaired)"), "next debounced build");
}

#[test]
fn polling_reconciles_the_selection_read_between_equal_scans() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    // The two polls agree. Only the initial worker sees the intermediate membership.
    let add: Edit = |root| fs::write(root.join("data/a.txt"), "A").unwrap();
    let remove: Edit = |root| fs::remove_file(root.join("data/a.txt")).unwrap();
    let hide: Edit = |root| fs::rename(root.join("data/a.txt"), root.join("a.bin")).unwrap();
    let unhide: Edit = |root| fs::rename(root.join("a.bin"), root.join("data/a.txt")).unwrap();
    let pair: Edit = |root| {
        fs::write(root.join("data/a.txt"), "A").unwrap();
        fs::write(root.join("data/m.txt"), "M").unwrap();
    };
    let swap: Edit = |root| fs::rename(root.join("data/a.txt"), root.join("data/z.txt")).unwrap();
    let restore: Edit =
        |root| fs::rename(root.join("data/z.txt"), root.join("data/a.txt")).unwrap();
    let hide_directory: Edit = |root| fs::rename(root.join("data"), root.join("_away")).unwrap();
    let restore_directory: Edit = |root| fs::rename(root.join("_away"), root.join("data")).unwrap();
    let replace_directory: Edit = |root| {
        fs::rename(root.join("data"), root.join("_away")).unwrap();
        fs::write(root.join("data"), "not a directory").unwrap();
    };
    let undo_replacement: Edit = |root| {
        fs::remove_file(root.join("data")).unwrap();
        fs::rename(root.join("_away"), root.join("data")).unwrap();
    };
    use Expected::{Diagnosed, Texts};
    let direct = "@data/*.txt";
    for (selection, prepare, before_read, after_read, initial, settled) in [
        (
            direct,
            nothing as Edit,
            add,
            remove,
            Texts("(A)"),
            Texts(""),
        ),
        (direct, add, hide, unhide, Texts(""), Texts("(A)")),
        (
            direct,
            pair,
            swap,
            restore,
            Texts("(M) (A)"),
            Texts("(A) (M)"),
        ),
        (
            direct,
            add,
            hide_directory,
            restore_directory,
            Diagnosed("MOTH-RULE-0063"),
            Texts("(A)"),
        ),
        (
            "@data/nested/*.txt",
            |root: &Path| {
                fs::create_dir(root.join("data/nested")).unwrap();
                fs::write(root.join("data/nested/a.txt"), "A").unwrap();
            },
            replace_directory,
            undo_replacement,
            Diagnosed("MOTH-RULE-0063"),
            Texts("(A)"),
        ),
        (
            direct,
            add,
            replace_directory,
            undo_replacement,
            Diagnosed("MOTH-RULE-0063"),
            Texts("(A)"),
        ),
        #[cfg(unix)]
        (
            direct,
            |root: &Path| std::os::unix::fs::symlink("absent", root.join("data/a.txt")).unwrap(),
            hide,
            unhide,
            Texts(""),
            Diagnosed("MOTH-RULE-0063"),
        ),
    ] {
        let mut polling = None;
        let mut project = DevProject::start(
            |scope, _| {
                let previous = collect_fingerprints(&scope).expect("poll before initial build");
                before_read(&scope.targets[0].watch_path);
                let (session, trigger) = WatchSession::manual(scope);
                polling = Some((trigger, session.scope(), previous));
                session
            },
            selection,
            prepare,
            Some(after_read),
        );
        project.assert_result(initial, "initial selection");
        assert_eq!(project.session.current_revision(), project.consumed);
        let (trigger, mut scope, mut previous) = polling.unwrap();
        let mut poll = || {
            let current = collect_fingerprints(&scope).expect("poll after build");
            assert!(!detect_changes(&previous, &current), "polls must agree");
            trigger.dispatch_poll(&mut scope, &mut previous, current);
        };
        project
            .session
            .wait_for_stable_change_after_edit(project.consumed, &mut poll)
            .expect("an equal poll must wake the idle receiver for a stale selection");
        project.rebuild();
        project.assert_result(settled, "reconciled selection");
        poll();
        assert_eq!(project.session.current_revision(), project.consumed);
    }
}

/// The gap between the initial build and the rebuild loop must not lose an edit, including one
/// to a name that only this build proved to be selected.
#[test]
fn edit_after_the_initial_build_read_its_inputs_is_not_lost() {
    for (selection, edit) in [
        (
            "@data/*.txt",
            (|root| fs::write(root.join("data/a.txt"), "A").unwrap()) as Edit,
        ),
        ("@data/*.tmp", |root| {
            fs::write(root.join("data/a.tmp"), "A").unwrap()
        }),
    ] {
        for_each_backend(|backend, start| {
            let context = format!("{backend}: {selection}");
            let mut project = DevProject::start(start, selection, nothing, Some(edit));
            project.assert_result(Expected::Texts(""), &context);
            project
                .session
                .wait_for_stable_change_within_deadline(0)
                .unwrap_or_else(|error| panic!("{context}: the edit was lost: {error}"));
            project.rebuild();
            project.assert_result(Expected::Texts("(A)"), &context);
            if backend == "polling" {
                assert_eq!(project.version(), 2, "{context}: one rebuild catches up");
            }
        });
    }
}
