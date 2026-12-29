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
use crate::projects::dev_server::watch::{WatchScope, WatchSession};
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use notify::{RecommendedWatcher, Watcher, WatcherKind};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Edit = fn(&Path);
type StartSession = fn(WatchScope, Duration) -> WatchSession;

const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The page expected after an edit, or the code of the diagnosed failure.
#[derive(Clone, Copy, Debug)]
enum Expected {
    Texts(&'static str),
    Diagnosed(&'static str),
}

/// A real project executor that makes one edit after compilation has read its inputs.
#[derive(Clone)]
struct EditingExecutor {
    inner: ProjectBuildExecutor,
    root: PathBuf,
    edit_after_reading: Arc<Mutex<Option<Edit>>>,
}

struct EditingWorker {
    inner: Box<dyn DevBuildWorker>,
    root: PathBuf,
    edit_after_reading: Option<Edit>,
}

impl DevBuildExecutor for EditingExecutor {
    fn build_config_inputs(&self) -> &BuildConfigInputSet {
        self.inner.build_config_inputs()
    }

    fn create_worker(&self, request: DevBuildRequest) -> Box<dyn DevBuildWorker> {
        Box::new(EditingWorker {
            inner: self.inner.create_worker(request),
            root: self.root.clone(),
            edit_after_reading: self.edit_after_reading.lock().expect("edit lock").take(),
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
    state: Arc<DevServerState>,
    executor: EditingExecutor,
    session: WatchSession,
    consumed: u64,
}

impl DevProject {
    fn start(
        start: StartSession,
        selection: &str,
        prepare: Edit,
        edit_after_reading: Option<Edit>,
    ) -> Self {
        let temp = tempfile::tempdir().expect("create dev project");
        let root = temp.path().canonicalize().expect("canonical dev project");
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
        prepare(&root);

        let paths = resolve_dev_runtime_paths(&root);
        let state = Arc::new(DevServerState::new(paths.output_dir));
        let executor = EditingExecutor {
            inner: ProjectBuildExecutor::new(
                || BuilderSelection::new(HtmlProjectBuilder::new()),
                BuildConfigInputSet::new(),
            ),
            root: root.clone(),
            edit_after_reading: Arc::new(Mutex::new(edit_after_reading)),
        };
        let mut session = start(paths.watch_scope, POLL_INTERVAL);
        run_initial_build(&state, &executor, &root, &[], &mut session);
        Self {
            _temp: temp,
            root,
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
            &self.root,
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
                let page = fs::read_to_string(self.root.join("_dev/index.html"))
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
}

fn for_each_backend(run: impl Fn(&str, StartSession)) {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    run("polling", WatchSession::start_polling_for_test);
    if RecommendedWatcher::kind() != WatcherKind::PollWatcher {
        run("notify", WatchSession::start_native_for_test);
    }
}

/// Each edit alone must wake the watcher and reach the result of a fresh build.
fn assert_edits_converge(
    selection: &str,
    prepare: Edit,
    initial: Expected,
    edits: &[(&str, Edit, Expected)],
) {
    for_each_backend(|backend, start| {
        let mut project = DevProject::start(start, selection, prepare, None);
        project.assert_result(initial, &format!("{backend}: {selection}: initial"));
        // A native backend can still report the setup writes. Consume them before the first edit.
        project.rebuild();

        for &(name, edit, expected) in edits {
            let context = format!("{backend}: {selection}: {name}");
            let root = &project.root;
            project
                .session
                .wait_for_stable_change_after_edit(project.consumed, || edit(root))
                .unwrap_or_else(|error| panic!("{context}: no wake: {error}"));
            project.rebuild();
            project.assert_result(expected, &context);
        }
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
