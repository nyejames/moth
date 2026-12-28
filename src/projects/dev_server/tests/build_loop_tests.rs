//! Tests for build-loop state transitions and queued rebuild behavior.

use super::{
    DevBuildCompilation, DevBuildExecutor, DevBuildRequest, DevBuildWorker, ProjectBuildExecutor,
    capture_served_artifacts, run_builds_until_stable, run_single_build_cycle,
};
use crate::build_system::BuildProfile;
use crate::build_system::build::{
    BuildResult, BuilderSelection, FileKind, OutputFile, Project, build_project,
};
use crate::build_system::create_project_modules::resource_inputs::ResourceInputRegistry;
use crate::build_system::output::manifest::BUILD_MANIFEST_FILENAME;
use crate::build_system::output::probe::{Step, observe};
use crate::build_system::output::{
    BuilderIdentity, CleanupPolicy, OutputOwner, OutputPlan, OutputWriteSummary,
    SingleFileOutputPlan, ValidatedOutputPlan, WriteMode, WriteOptions, write_project_outputs,
};
use crate::compiler_frontend::build_config::{
    BuildCommandLocation, BuildConfigInputEntry, BuildConfigInputSet, BuildConfigValueLocation,
    BuildInputName, PrimitiveBuildValue,
};
use crate::compiler_frontend::compiler_errors::{
    CompilationOutcome, CompilationResult, InfrastructureErrors, InfrastructureFailure,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::{
    BoundaryAccumulator, SuccessfulWarningBoundary, SuccessfulWarningPosition,
};
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::{
    CssTemplateWarning, DiagnosticBag, DiagnosticDiscoveryStops, DiagnosticDraft,
    DiagnosticSeverity, MalformedTemplateReason,
};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::projects::dev_server::dev_client::tests::run_client_test;
use crate::projects::dev_server::sse::tests::{close_sse, connect_sse, read_generations};
use crate::projects::dev_server::state::{
    DevServerState, OutputCapturePoint, ServedArtifactSnapshot,
};
use crate::projects::dev_server::watch;
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use crate::projects::settings::Config;
use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{Event, EventKind, RecommendedWatcher, Watcher, WatcherKind};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn invalid_css_property_warning(name: StringId) -> DiagnosticDraft {
    templates::malformed_template(
        MalformedTemplateReason::Css(CssTemplateWarning::InvalidPropertyName { name }),
        None,
    )
}
fn infrastructure_failure(error: InfrastructureFailure) -> InfrastructureErrors {
    error.into()
}

fn dev_server_failure(path: &Path, message: &str) -> InfrastructureErrors {
    InfrastructureFailure::development_server(path, message).into()
}

fn test_build_output_owner() -> OutputOwner {
    OutputOwner {
        builder: BuilderIdentity::html(),
        profile: BuildProfile::Dev,
    }
}

fn html_build_result() -> BuildResult {
    BuildResult {
        project: Project {
            output_files: vec![OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html><body>Hello</body></html>")),
            )],
            entry_pages: vec![PathBuf::from("index.html")],
            cleanup_policy: CleanupPolicy::html(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        },
        config: Config::new(PathBuf::from("main.moth")),
        source_database: None,
        warning_accumulator: BoundaryAccumulator::with_root_string_table(StringTable::new()),
        output_owner: test_build_output_owner(),
        directory_output_plan: None,
    }
}

fn watch_scope(root: &Path, output_dir: &Path) -> watch::WatchScope {
    watch::WatchScope {
        output_dir: output_dir.to_path_buf(),
        targets: vec![watch::WatchTarget {
            watch_path: root.to_path_buf(),
            interest_path: None,
            recursive: true,
        }],
        ..watch::WatchScope::default()
    }
}

fn multi_page_html_build_result() -> BuildResult {
    BuildResult {
        project: Project {
            output_files: vec![
                OutputFile::new(
                    PathBuf::from("index.html"),
                    FileKind::Html(String::from("<html><body>Home</body></html>")),
                ),
                OutputFile::new(
                    PathBuf::from("docs/basics/index.html"),
                    FileKind::Html(String::from("<html><body>Docs</body></html>")),
                ),
            ],
            entry_pages: vec![PathBuf::from("index.html")],
            cleanup_policy: CleanupPolicy::html(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        },
        config: Config::new(PathBuf::from("project")),
        source_database: None,
        warning_accumulator: BoundaryAccumulator::with_root_string_table(StringTable::new()),
        output_owner: test_build_output_owner(),
        directory_output_plan: None,
    }
}

fn html_build_result_with_warning() -> BuildResult {
    let mut string_table = StringTable::new();
    let warning =
        invalid_css_property_warning(string_table.get_or_intern("dev_warning".to_string()));
    let mut warning_accumulator = BoundaryAccumulator::with_root_string_table(string_table);
    let (strings, mut sink) = warning_accumulator.compiler_parts_mut();
    let batch = PreparedDiagnosticBatch::capture_from_root_string_table(
        DiagnosticBag::from_diagnostics(vec![warning]),
        strings,
        None,
        || None,
    )
    .expect("warning should capture against the build string table");
    sink.append(
        SuccessfulWarningBoundary::Project,
        SuccessfulWarningPosition::BaseModule(0),
        batch,
    );

    BuildResult {
        project: Project {
            output_files: vec![OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html><body>Hello</body></html>")),
            )],
            entry_pages: vec![PathBuf::from("index.html")],
            cleanup_policy: CleanupPolicy::html(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        },
        config: Config::new(PathBuf::from("main.moth")),
        source_database: None,
        warning_accumulator,
        output_owner: test_build_output_owner(),
        directory_output_plan: None,
    }
}
fn html_build_result_with_warning_capacity_failure() -> BuildResult {
    let mut build_result = html_build_result();
    {
        let (strings, mut sink) = build_result.warning_accumulator.compiler_parts_mut();
        let warnings = ["dev_warning_first", "dev_warning_second"]
            .into_iter()
            .map(|name| invalid_css_property_warning(strings.get_or_intern(name.to_string())))
            .collect();
        let batch = PreparedDiagnosticBatch::capture_from_root_string_table(
            DiagnosticBag::from_diagnostics(warnings),
            strings,
            None,
            || None,
        )
        .expect("warning capacity fixture should capture against the build string table");
        sink.append(
            SuccessfulWarningBoundary::Project,
            SuccessfulWarningPosition::BaseModule(0),
            batch,
        );
    }
    build_result
        .warning_accumulator
        .set_record_limit_for_test(2);
    build_result
}

#[test]
fn warning_capacity_failure_is_not_published_as_dev_success() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("should create temporary project");
    let root = temp.path();
    let output_dir = root.join("dev");
    let state = Arc::new(DevServerState::new(output_dir.clone()));
    let build_result = html_build_result_with_warning_capacity_failure();
    let executor = FakeExecutor::with_compilation_results(vec![Ok(
        successful_build_with_warnings(build_result),
    )]);

    let report = run_single_build_cycle(&state, &executor, &root.join("main.moth"), &[]);

    assert!(!report.build_ok);
    assert!(report.success_messages.is_none());
    assert_eq!(
        fs::read(output_dir.join("index.html")).expect("committed page survives report failure"),
        b"<html><body>Hello</body></html>"
    );
    assert!(
        fs::read_to_string(output_dir.join(BUILD_MANIFEST_FILENAME))
            .expect("committed manifest survives report failure")
            .contains("index.html")
    );
    let build_state = state
        .build_state
        .lock()
        .expect("build state should not be poisoned");
    assert!(!build_state.last_build_ok);
    assert!(build_state.last_error_html.is_some());
    assert!(
        build_state
            .last_build_messages_summary
            .contains("MOTH-SYNTAX-0037")
    );
    assert!(
        !build_state
            .last_build_messages_summary
            .lines()
            .any(|line| line.starts_with("W|"))
    );
}

fn successful_build_with_warnings(build_result: BuildResult) -> CompilationOutcome<BuildResult> {
    CompilationOutcome::Success {
        value: build_result,
        warnings: None,
    }
}

fn html_build_result_with_invalid_page_url_style() -> BuildResult {
    let mut build_result = html_build_result();
    build_result.config.builder_settings.set_string(
        "html",
        "page_url_style",
        String::from("bad_style"),
        None,
    );
    build_result
}

fn directory_build_result(project_root: &Path, output_folder: &str) -> BuildResult {
    let owner = test_build_output_owner();
    BuildResult {
        project: Project {
            output_files: vec![OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html><body>Directory</body></html>")),
            )],
            entry_pages: vec![PathBuf::from("index.html")],
            cleanup_policy: CleanupPolicy::html(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        },
        config: Config::new(project_root.to_path_buf()),
        source_database: None,
        warning_accumulator: BoundaryAccumulator::with_root_string_table(StringTable::new()),
        output_owner: owner.clone(),
        directory_output_plan: Some(ValidatedOutputPlan {
            output_root: project_root.join(output_folder),
            project_root: project_root.to_path_buf(),
            owner,
            setting_span: None,
        }),
    }
}

enum FakeWorkerResponse {
    Build {
        value: Box<BuildResult>,
        warnings: Option<DiagnosticReportSet>,
    },
    Diagnosed(DiagnosticReportSet),
    Infrastructure(InfrastructureErrors),
    CompilerBug,
}

#[derive(Clone)]
struct FakeExecutor {
    responses: Arc<Mutex<Vec<FakeWorkerResponse>>>,
    call_count: Arc<AtomicUsize>,
    worker_ids: Arc<Mutex<Vec<usize>>>,
    on_call: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    build_config_inputs: BuildConfigInputSet,
}

impl FakeExecutor {
    fn successful_results(
        responses: Vec<Result<BuildResult, InfrastructureErrors>>,
    ) -> Vec<CompilationResult<BuildResult>> {
        responses
            .into_iter()
            .map(|result| {
                result.map(|value| CompilationOutcome::Success {
                    value,
                    warnings: None,
                })
            })
            .collect()
    }

    fn new(responses: Vec<Result<BuildResult, InfrastructureErrors>>) -> Self {
        Self::with_compilation_results(Self::successful_results(responses))
    }

    fn with_compilation_results(responses: Vec<CompilationResult<BuildResult>>) -> Self {
        Self::with_worker_responses(
            responses
                .into_iter()
                .map(|response| match response {
                    Ok(CompilationOutcome::Success { value, warnings }) => {
                        FakeWorkerResponse::Build {
                            value: Box::new(value),
                            warnings,
                        }
                    }
                    Ok(CompilationOutcome::Diagnosed(reports)) => {
                        FakeWorkerResponse::Diagnosed(reports)
                    }
                    Err(errors) => FakeWorkerResponse::Infrastructure(errors),
                })
                .collect(),
        )
    }

    fn with_worker_responses(responses: Vec<FakeWorkerResponse>) -> Self {
        Self {
            responses: Arc::new(Mutex::new(responses)),
            call_count: Arc::new(AtomicUsize::new(0)),
            worker_ids: Arc::new(Mutex::new(Vec::new())),
            on_call: None,
            build_config_inputs: BuildConfigInputSet::new(),
        }
    }

    fn worker_ids(&self) -> Vec<usize> {
        self.worker_ids
            .lock()
            .expect("fake worker identity lock should not be poisoned")
            .clone()
    }

    fn with_on_call(
        responses: Vec<Result<BuildResult, InfrastructureErrors>>,
        on_call: Box<dyn Fn(usize) + Send + Sync>,
    ) -> Self {
        Self {
            on_call: Some(Arc::from(on_call)),
            ..Self::new(responses)
        }
    }
}

impl DevBuildExecutor for FakeExecutor {
    fn build_config_inputs(&self) -> &BuildConfigInputSet {
        &self.build_config_inputs
    }

    fn create_worker(&self, request: DevBuildRequest) -> Box<dyn DevBuildWorker> {
        let call_index = self.call_count.fetch_add(1, Ordering::SeqCst) + 1;
        self.worker_ids
            .lock()
            .expect("fake worker identity lock should not be poisoned")
            .push(call_index);
        if let Some(callback) = &self.on_call {
            callback(call_index);
        }

        let response = self
            .responses
            .lock()
            .expect("fake worker responses should not be poisoned")
            .remove(0);
        Box::new(FakeWorker {
            request,
            response: Some(response),
        })
    }
}

struct FakeWorker {
    request: DevBuildRequest,
    response: Option<FakeWorkerResponse>,
}

impl DevBuildWorker for FakeWorker {
    fn request(&self) -> &DevBuildRequest {
        &self.request
    }

    fn build(&mut self) -> DevBuildCompilation {
        let result = match self
            .response
            .take()
            .expect("each fake worker builds exactly once")
        {
            FakeWorkerResponse::Build { value, warnings } => Ok(CompilationOutcome::Success {
                value: *value,
                warnings,
            }),
            FakeWorkerResponse::Diagnosed(reports) => Ok(CompilationOutcome::Diagnosed(reports)),
            FakeWorkerResponse::Infrastructure(errors) => Err(errors),
            FakeWorkerResponse::CompilerBug => crate::compiler_bug!(
                CompilerStage::DevelopmentServer,
                "synthetic compiler bug during dev worker rebuild"
            ),
        };
        let watch_scope = match &result {
            Ok(CompilationOutcome::Success { value, .. }) => {
                let output_root = value
                    .directory_output_plan
                    .as_ref()
                    .map_or(self.request.output_root.as_path(), |plan| &plan.output_root);
                Some(watch::WatchScope::derive(
                    &self.request.entry_file,
                    Some(&value.config),
                    output_root,
                ))
            }
            _ => None,
        };
        DevBuildCompilation {
            compiled: result,
            discovery_stops: DiagnosticDiscoveryStops::NONE,
            watch_scope,
        }
    }

    fn write_outputs(
        &mut self,
        build_result: &mut BuildResult,
    ) -> Result<OutputWriteSummary, PreparedFailure> {
        let project_root = self
            .request
            .entry_file
            .parent()
            .expect("fake requests use absolute entry paths")
            .to_path_buf();
        let output_plan = if let Some(plan) = build_result.directory_output_plan.as_ref() {
            OutputPlan::Directory(plan.clone())
        } else {
            OutputPlan::SingleFile(SingleFileOutputPlan {
                output_root: self.request.output_root.clone(),
                project_root: Some(project_root),
                owner: build_result.output_owner.clone(),
            })
        };
        let mut diagnostic_strings =
            DiagnosticStringBuilder::new(build_result.warning_accumulator.string_table_mut());
        write_project_outputs(
            &mut build_result.project,
            &WriteOptions {
                output_plan,
                write_mode: self.request.write_mode,
            },
            &mut diagnostic_strings,
        )
    }
}

#[test]
fn successful_build_marks_state_ok_and_uses_declared_entry_page() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let output_dir = root.join("dev");
    let state = Arc::new(DevServerState::new(output_dir.clone()));
    let executor = FakeExecutor::new(vec![Ok(multi_page_html_build_result())]);

    let report = run_single_build_cycle(&state, &executor, &root.join("main.moth"), &Vec::new());
    assert!(report.build_ok);
    assert_eq!(report.version, 1);

    let build_state = state
        .build_state
        .lock()
        .expect("build state should not be poisoned");
    assert!(build_state.last_build_ok);
    assert_eq!(
        build_state
            .entry_page_rel
            .as_ref()
            .expect("declared entry page should be set"),
        &PathBuf::from("index.html")
    );
    assert!(output_dir.join("index.html").exists());
    assert!(output_dir.join("docs/basics/index.html").exists());
}

#[cfg(unix)]
#[test]
fn successful_build_snapshot_serves_only_contained_symlink_targets() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create symlinked snapshot project");
    let root = temp.path().to_path_buf();
    let output_dir = root.join("_dev");
    let external = root.join("outside");

    fs::create_dir_all(&external).expect("create external directory");
    fs::write(external.join("secret.txt"), "external secret").expect("write external secret");
    fs::create_dir_all(output_dir.join("shared")).expect("create shared output directory");
    fs::write(output_dir.join("shared/data.txt"), "contained data")
        .expect("write contained shared file");
    std::os::unix::fs::symlink(&external, output_dir.join("external"))
        .expect("symlink to an external directory");
    std::os::unix::fs::symlink(
        external.join("secret.txt"),
        output_dir.join("external-secret.txt"),
    )
    .expect("symlink to an external file");
    std::os::unix::fs::symlink(
        output_dir.join("shared/data.txt"),
        output_dir.join("alias.txt"),
    )
    .expect("contained file symlink");
    std::os::unix::fs::symlink(output_dir.join("shared"), output_dir.join("alias-dir"))
        .expect("contained directory symlink");
    // Stale and cyclic links must not fail capture, and a cycle must not republish its subtree.
    std::os::unix::fs::symlink(root.join("missing"), output_dir.join("dangling"))
        .expect("dangling output symlink");
    std::os::unix::fs::symlink(&output_dir, output_dir.join("cycle"))
        .expect("self-referential directory symlink");

    let state = Arc::new(DevServerState::new(output_dir.clone()));
    let executor = FakeExecutor::new(vec![Ok(directory_build_result(&root, "_dev"))]);
    let report = run_single_build_cycle(&state, &executor, &root, &Vec::new());
    assert!(
        report.build_ok,
        "an unrelated output symlink must not fail an otherwise successful build"
    );

    // External, stale and cyclic links are all unpublished: none of them names a reachable
    // output-relative file.
    for request_path in [
        "/external/secret.txt",
        "/external-secret.txt",
        "/dangling",
        "/cycle/shared/data.txt",
    ] {
        let response = String::from_utf8(request_bytes(
            Arc::clone(&state),
            &format!("GET {request_path} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        ))
        .expect("response is UTF-8");
        assert!(
            response.starts_with("HTTP/1.1 404 NOT FOUND"),
            "only contained symlink targets are published: {response}"
        );
        assert!(!response.contains("external secret"));
    }

    let alias_response = String::from_utf8(request_bytes(
        Arc::clone(&state),
        "GET /alias.txt HTTP/1.1\r\nHost: localhost\r\n\r\n",
    ))
    .expect("response is UTF-8");
    assert!(
        alias_response.starts_with("HTTP/1.1 200 OK") && alias_response.ends_with("contained data"),
        "a contained file symlink remains served: {alias_response}"
    );

    let alias_directory_response = String::from_utf8(request_bytes(
        Arc::clone(&state),
        "GET /alias-dir/data.txt HTTP/1.1\r\nHost: localhost\r\n\r\n",
    ))
    .expect("response is UTF-8");
    assert!(
        alias_directory_response.starts_with("HTTP/1.1 200 OK")
            && alias_directory_response.ends_with("contained data"),
        "a contained directory symlink remains traversable: {alias_directory_response}"
    );

    let page = get_page(&state);
    assert!(
        page.contains("Directory"),
        "the successful build page remains served"
    );
}

#[test]
fn publication_staging_stays_private_when_the_served_root_moves_up() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create snapshot project");
    let root = temp.path();
    let public = root.join("_public");
    let nested = public.join("site");
    let staging_name = "_MoTh-PuBLISH-a1B2c3D4e5F6g7H8~";
    let staging = public.join(staging_name);
    fs::create_dir_all(&staging).expect("leave a staging directory beside the nested output");
    fs::write(staging.join("backup.txt"), "previous private output").expect("write backup");
    let ordinary_names = [
        "_moth-publish-a1B2c3D4e5F6g7H~",
        "_moth-publish-a1B2c3D4e5F6g7H-~",
        "_moth-publish-a1B2c3D4e5F6g7H8",
    ];
    for name in ordinary_names {
        fs::create_dir(public.join(name)).expect("create non-reserved output directory");
        fs::write(public.join(name).join("notes.txt"), "ordinary output")
            .expect("write ordinary output");
    }
    let private_requests = vec![format!("/{staging_name}/backup.txt")];
    #[cfg(unix)]
    let private_requests = {
        use std::os::unix::fs::symlink;

        symlink(&staging, public.join("backup-dir")).expect("alias of the staging directory");
        symlink(staging.join("backup.txt"), public.join("backup.txt"))
            .expect("alias of a staged file");
        symlink(
            public.join(ordinary_names[0]).join("notes.txt"),
            public.join("notes.txt"),
        )
        .expect("alias of an ordinary file");
        let mut private_requests = private_requests;
        private_requests.extend([
            "/backup-dir/backup.txt".to_owned(),
            "/backup.txt".to_owned(),
        ]);
        private_requests
    };

    let state = Arc::new(DevServerState::new(nested));
    let executor = FakeExecutor::new(vec![
        Ok(directory_build_result(root, "_public/site")),
        Ok(directory_build_result(root, "_public")),
    ]);
    for expected_output in [public.join("site"), public.clone()] {
        let report = run_single_build_cycle(&state, &executor, root, &[]);
        assert!(report.build_ok);
        let expected_output = expected_output
            .canonicalize()
            .expect("published output exists");
        {
            let build_state = state.build_state.lock().expect("build state");
            assert_eq!(build_state.output_dir, expected_output);
        }
        for request_path in &private_requests {
            let response = request_bytes(
                Arc::clone(&state),
                &format!("GET {request_path} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
            );
            assert!(
                response.starts_with(b"HTTP/1.1 404 NOT FOUND"),
                "private request {request_path} under {}: {}",
                expected_output.display(),
                String::from_utf8_lossy(&response)
            );
        }
    }
    for name in ordinary_names {
        assert_eq!(
            get_bytes(&state, &format!("/{name}/notes.txt")),
            b"ordinary output"
        );
    }
    #[cfg(unix)]
    assert_eq!(get_bytes(&state, "/notes.txt"), b"ordinary output");
    assert_eq!(
        fs::read(staging.join("backup.txt")).expect("capture does not delete a backup"),
        b"previous private output"
    );
}

#[test]
fn publication_staging_is_not_discovered_by_real_dev_builds() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );
    for directory_mode in [true, false] {
        let temp = tempfile::tempdir().expect("create dev project");
        let root = temp.path().join("docs");
        let staging = root.join("_moth-publish-a1B2c3D4e5F6g7H8~");
        fs::create_dir_all(&staging).expect("leave staging inside the source boundary");
        fs::write(staging.join("@entry.moth"), "[:abandoned entry]\n")
            .expect("write staged source");
        fs::write(staging.join("@mod.moth"), "").expect("write staged module root");
        // If discovery followed this alias, the staged module could claim a Core namespace.
        #[cfg(unix)]
        std::os::unix::fs::symlink(&staging, root.join("core")).expect("alias the staged module");

        let source = root.join(if directory_mode {
            "@entry.moth"
        } else {
            "main.moth"
        });
        fs::write(&source, "[:<h1>Live page</h1>]\n").expect("write live entry");
        let entry = if directory_mode { &root } else { &source };
        let output = root.join(if directory_mode { "_dev" } else { "dev" });
        let state = Arc::new(DevServerState::new(output.clone()));
        let report = run_single_build_cycle(&state, &executor, entry, &[]);
        assert!(report.build_ok, "compilation of {entry:?} admitted staging");
        assert!(get_page(&state).contains("<h1>Live page</h1>"));
        assert!(
            !output.join("core/index.html").exists()
                && !output
                    .join(staging.file_name().expect("staging name"))
                    .exists(),
            "discovery must not generate a page for the staged entry"
        );
    }
}

#[cfg(unix)]
#[test]
fn snapshot_omits_symlink_aliases_with_unverifiable_target_containment() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().expect("create permission-restricted project");
    let root = temp.path().to_path_buf();
    let output_dir = root.join("_dev");
    let restricted = root.join("restricted");
    fs::create_dir_all(&output_dir).expect("create output directory");
    fs::write(output_dir.join("page.html"), "page").expect("write verified output page");
    fs::create_dir_all(&restricted).expect("create restricted directory");
    fs::write(restricted.join("secret.txt"), "restricted secret").expect("write restricted file");
    std::os::unix::fs::symlink(
        restricted.join("secret.txt"),
        output_dir.join("unverifiable.txt"),
    )
    .expect("symlink through a restricted directory");
    fs::set_permissions(&restricted, fs::Permissions::from_mode(0o000))
        .expect("remove directory permissions");

    if std::fs::canonicalize(output_dir.join("unverifiable.txt")).is_ok() {
        // A privileged process bypasses the mode, so containment stays verifiable and this test
        // cannot simulate the canonicalisation failure that omits the alias.
        fs::set_permissions(&restricted, fs::Permissions::from_mode(0o755))
            .expect("restore directory permissions");
        return;
    }

    let snapshot = super::capture_served_artifacts(&output_dir)
        .expect("an unverifiable symlink alias must not abort the snapshot");
    fs::set_permissions(&restricted, fs::Permissions::from_mode(0o755))
        .expect("restore directory permissions");

    assert!(
        snapshot.contains_key(Path::new("page.html")),
        "verified output remains captured"
    );
    assert!(
        !snapshot.contains_key(Path::new("unverifiable.txt")),
        "an alias whose target containment cannot be verified stays unpublished"
    );
}

#[test]
fn successful_rebuild_updates_output_and_watch_roots_from_new_plan() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let state = Arc::new(DevServerState::new(root.join("dev")));
    let executor = FakeExecutor::new(vec![
        Ok(directory_build_result(&root, "_dev")),
        Ok(directory_build_result(&root, "_preview")),
    ]);

    let first_report = run_single_build_cycle(&state, &executor, &root, &Vec::new());
    assert!(first_report.build_ok);
    assert_eq!(
        state
            .build_state
            .lock()
            .expect("build state should not be poisoned")
            .output_dir,
        fs::canonicalize(&root)
            .expect("test root should canonicalize")
            .join("_dev")
    );

    let second_report = run_single_build_cycle(&state, &executor, &root, &Vec::new());
    assert!(second_report.build_ok);
    let build_state = state
        .build_state
        .lock()
        .expect("build state should not be poisoned");
    let canonical_root = fs::canonicalize(&root).expect("test root should canonicalize");
    assert_eq!(build_state.output_dir, canonical_root.join("_preview"));
    assert_eq!(
        second_report
            .watch_scope
            .expect("successful rebuild should return a watch scope")
            .output_dir,
        canonical_root.join("_preview")
    );
    assert!(root.join("_preview/index.html").exists());

    drop(build_state);
}

#[test]
fn diagnosed_config_change_exposes_source_only_repair_to_dev_watchers() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create dev project");
    let root = temp
        .path()
        .canonicalize()
        .expect("canonicalize dev project");
    let config = root.join("@config.moth");
    let source = root.join("packages/@entry.moth");
    fs::create_dir(root.join("packages")).expect("create default library");
    fs::write(&source, "message #String = 42\n").expect("write broken source in library");
    fs::write(root.join("@entry.moth"), "[: Home page]\n").expect("write root page");
    fs::write(&config, "[in project_name:docs]\n").expect("write default config");

    let state = Arc::new(DevServerState::new(root.join("_dev")));
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );
    let initial = run_single_build_cycle(&state, &executor, &root, &[]);
    assert!(initial.build_ok);
    let old_scope = initial.watch_scope.expect("default config watch scope");
    assert!(old_scope.watches_path(&config));
    assert!(!old_scope.watches_path(&source));

    fs::write(
        &config,
        "roots #[String] = []\n\n\
         [in project_name:docs]\n\
         [in package_libraries, roots]\n\
         [in dev_output:_next]\n",
    )
    .expect("expose the library as ordinary source and change output settings");

    let (mut session, _trigger) = watch::WatchSession::manual(old_scope);
    run_builds_until_stable(&state, &executor, &root, &[], &mut session);
    let scope = session.scope();
    {
        let build = state.build_state.lock().expect("dev build state");
        assert!(!build.last_build_ok);
        assert_eq!(
            build.last_build_version,
            initial.version + 2,
            "expanded watch scope reconciles even without a filesystem event"
        );
        assert!(
            build
                .last_build_messages_summary
                .contains("packages/@entry.moth")
        );
        assert_eq!(build.output_dir, root.join("_dev"));
        assert_eq!(build.served_artifacts_version, initial.version);
    }
    assert_eq!(scope.output_dir, root.join("_next"));
    assert!(!scope.watches_path(&root.join("_next/index.html")));

    let before = watch::collect_fingerprints(&scope).expect("polling baseline");
    fs::write(&source, "[: Repaired package directory page]\n").expect("repair source only");
    assert!(
        scope.watches_path(&source),
        "notify must dispatch the repair"
    );
    let after = watch::collect_fingerprints(&scope).expect("polling after repair");
    assert!(
        watch::detect_changes(&before, &after),
        "polling must dispatch the repair"
    );

    let repaired = run_single_build_cycle(&state, &executor, &root, &[]);
    assert!(repaired.build_ok);
    let page = fs::read_to_string(root.join("_next/packages/index.html"))
        .expect("repaired descendant entry was published");
    assert!(page.contains("Repaired package directory page"));
}

#[test]
fn a_rebuild_applies_only_the_current_config() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create dev project");
    let root = temp
        .path()
        .canonicalize()
        .expect("canonicalize dev project");
    let config = root.join("@config.moth");
    let page = root.join("_dev/index.html");
    fs::write(root.join("@entry.moth"), "[: Home page]\n").expect("write root page");
    let state = Arc::new(DevServerState::new(root.join("_dev")));
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );
    let rebuild = |source: &str| {
        fs::write(&config, source).expect("write config");
        run_single_build_cycle(&state, &executor, &root, &[]).build_ok
    };
    let language = |tag: &str| {
        fs::read_to_string(&page)
            .expect("the last good page")
            .contains(&format!("lang=\"{tag}\""))
    };

    assert!(rebuild("[in project_name:docs]\n[in html_lang:cy]\n"));
    assert!(language("cy"));
    assert!(!rebuild(
        "[in project_name:docs]\n[in html_lang:fr]\n[in redirect_index_html, 3]\n"
    ));
    assert!(language("cy"), "a failed build keeps the last good output");
    assert!(rebuild("[in project_name:docs]\n"));
    assert!(language("en"), "an omitted setting returns to its default");
}

#[test]
fn exact_selection_diagnostic_keeps_installs_out_of_ordinary_watch_dispatch() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create dev project");
    let root = temp.path().canonicalize().expect("canonical project root");
    let config = root.join("@config.moth");
    fs::write(
        &config,
        "@renderer::2027.2-debug\n\n[in project_name:docs]\n[in package_libraries, [\"vendor\"]]\n",
    )
    .expect("configure a missing exact dependency");
    fs::write(root.join("@entry.moth"), "[: Home page]\n").expect("write app page");
    let state = Arc::new(DevServerState::new(root.join("_dev")));
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );

    let report = run_single_build_cycle(&state, &executor, &root, &[]);
    assert!(!report.build_ok);
    let scope = report
        .watch_scope
        .expect("validated watch scope despite selection failure");
    assert!(scope.watches_path(&config));
    let before = watch::collect_fingerprints(&scope).expect("polling baseline");
    let install = root.join("Vendor/renderer/2027.2-debug");
    fs::create_dir_all(&install).expect("install with a differently cased library directory");
    let facade = install.join("@package.moth");
    fs::write(&facade, "").expect("install a facade");
    let aliases_configured_library = root.join("vendor").is_dir();
    assert_eq!(scope.watches_path(&facade), !aliases_configured_library);
    let after = watch::collect_fingerprints(&scope).expect("polling after install");
    assert_eq!(
        watch::detect_changes(&before, &after),
        !aliases_configured_library
    );

    if !aliases_configured_library {
        let exact = root.join("vendor/renderer/2027.2-debug");
        fs::create_dir_all(&exact).expect("install under the configured library spelling");
        let facade = exact.join("@package.moth");
        fs::write(&facade, "").expect("install the exact facade");
        assert!(!scope.watches_path(&facade));
        let exact_install =
            watch::collect_fingerprints(&scope).expect("polling after exact install");
        assert!(!watch::detect_changes(&after, &exact_install));
    } else {
        let library = root.join("Vendor");
        fs::remove_dir_all(&library).expect("remove the observed library");
        assert!(!scope.watches_path(&library));
        assert!(!scope.watches_path(&facade));
        let removed = watch::collect_fingerprints(&scope).expect("polling after install removal");
        assert!(!watch::detect_changes(&after, &removed));
    }
}

#[cfg(unix)]
#[test]
fn config_entry_alias_can_disable_the_previous_default_library() {
    use std::os::unix::fs::symlink;

    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create dev project");
    let root = temp
        .path()
        .canonicalize()
        .expect("canonical project parent")
        .join("docs");
    fs::create_dir_all(root.join("packages")).expect("default library");
    fs::write(root.join("@entry.moth"), "[: Home page]\n").expect("app entry");
    let settings = root.join("packages/live/settings.moth");
    let state = Arc::new(DevServerState::new(root.join("_dev")));
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );
    let initial = run_single_build_cycle(&state, &executor, &root, &[]);
    assert!(initial.build_ok);
    let scope = initial.watch_scope.expect("default library watch scope");
    let before = watch::collect_fingerprints(&scope).expect("polling before config exists");
    let config = root.join("@config.moth");
    symlink("packages/live/settings.moth", &config).expect("introduce authored config entry");

    assert!(scope.watches_path(&config));
    assert!(!scope.watches_path(&settings));
    let after = watch::collect_fingerprints(&scope).expect("polling after authored config appears");
    assert!(watch::detect_changes(&before, &after));
    let mut config_fingerprint = scope
        .config_fingerprint()
        .expect("dangling config fingerprint");
    let diagnosed = run_single_build_cycle(&state, &executor, &root, &[]);
    assert!(!diagnosed.build_ok, "dangling config alias cannot build");
    let staged = root.join("packages/staged");
    fs::create_dir(&staged).expect("stage a replacement directory");

    fs::write(
        staged.join("settings.moth"),
        "roots #[String] = []\n\n[in project_name:docs]\n[in package_libraries, roots]\n",
    )
    .expect("stage valid config under an unrelated library path");
    let installed = root.join("packages/live");
    let rename = |path| {
        use notify::event::{ModifyKind, RenameMode};
        notify::Event::new(notify::EventKind::Modify(ModifyKind::Name(RenameMode::To)))
            .add_path(path)
    };
    assert!(!scope.watches_event(&rename(staged.clone()), &mut config_fingerprint));
    fs::rename(&staged, &installed).expect("make config reachable by moving its parent");
    assert!(scope.watches_event(&rename(installed), &mut config_fingerprint));
    assert!(scope.watches_path(&settings));
    let repaired = watch::collect_fingerprints(&scope).expect("polling after target repair");
    assert!(watch::detect_changes(&after, &repaired));

    let rebuilt = run_single_build_cycle(&state, &executor, &root, &[]);
    assert!(rebuilt.build_ok);
    let updated = rebuilt.watch_scope.expect("watch scope after alias config");
    assert!(updated.watches_path(&settings));
}

#[test]
fn failed_build_marks_state_and_stores_error_page() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let state = Arc::new(DevServerState::new(root.join("dev")));
    let failure = infrastructure_failure(InfrastructureFailure::internal(
        CompilerStage::ProjectBuildAssembly,
        "boom",
    ));
    let executor = FakeExecutor::new(vec![Err(failure)]);

    let report = run_single_build_cycle(&state, &executor, &root.join("main.moth"), &Vec::new());
    assert!(!report.build_ok);
    assert_eq!(report.version, 1);

    let build_state = state
        .build_state
        .lock()
        .expect("build state should not be poisoned");
    assert!(!build_state.last_build_ok);
    assert!(build_state.last_error_html.is_some());
}

#[test]
fn build_without_declared_entry_page_is_treated_as_failure() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let state = Arc::new(DevServerState::new(root.join("dev")));
    let mut warning_build = html_build_result_with_warning();
    warning_build.project.entry_pages.clear();
    let executor = FakeExecutor::with_compilation_results(vec![Ok(
        successful_build_with_warnings(warning_build),
    )]);

    let report = run_single_build_cycle(&state, &executor, &root, &Vec::new());
    assert!(!report.build_ok);

    let build_state = state
        .build_state
        .lock()
        .expect("build state should not be poisoned");
    assert!(!build_state.last_build_ok);
    let summary = &build_state.last_build_messages_summary;
    assert!(summary.contains("did not declare a dev entry page"));
    assert!(summary.contains("COMPILER BUG:"));
    assert!(!summary.contains("OPERATIONAL FAILURE:"));
    assert_eq!(
        summary
            .lines()
            .filter(|line| line.starts_with("E|MOTH-INFRA-0001|"))
            .count(),
        1,
    );
    assert_eq!(
        summary
            .lines()
            .filter(|line| line.starts_with("W|"))
            .count(),
        0,
        "failed builds must not expose success warnings"
    );
    assert_eq!(summary.lines().count(), 1);
    let html = build_state
        .last_error_html
        .as_ref()
        .expect("failed publication should retain the error page");
    assert_eq!(
        html.matches("data-diagnostic-code=\"MOTH-INFRA-0001\"")
            .count(),
        1,
    );
}

#[test]
fn invalid_site_config_preserves_interned_diagnostic_values() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let state = Arc::new(DevServerState::new(root.join("dev")));
    let executor = FakeExecutor::new(vec![Ok(html_build_result_with_invalid_page_url_style())]);

    let report = run_single_build_cycle(&state, &executor, &root, &Vec::new());
    assert!(!report.build_ok);

    let build_state = state
        .build_state
        .lock()
        .expect("build state should not be poisoned");
    assert!(
        build_state
            .last_build_messages_summary
            .contains("bad_style")
    );
    assert!(
        build_state
            .last_build_messages_summary
            .contains("'trailing_slash', 'no_trailing_slash', or 'ignore'")
    );
}

#[test]
fn invalid_site_config_failure_drops_success_warnings() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let mut build_result = html_build_result_with_warning();
    build_result.config.builder_settings.set_string(
        "html",
        "page_url_style",
        String::from("bad_style"),
        None,
    );
    let executor = FakeExecutor::with_compilation_results(vec![Ok(
        successful_build_with_warnings(build_result),
    )]);
    let state = Arc::new(DevServerState::new(root.join("dev")));

    let entry_file = root.join("main.moth");
    let report = run_single_build_cycle(&state, &executor, &entry_file, &[]);
    assert!(!report.build_ok);
    assert!(report.success_messages.is_none());
    assert!(
        report.watch_scope.is_some(),
        "site-config parsing should fail after a successful compile and output write"
    );
    assert!(
        root.join("dev/index.html").exists(),
        "the build should write outputs before site-config parsing fails"
    );

    let build_state = state.build_state.lock().expect("build state");
    assert!(!build_state.last_build_ok);
    let rows: Vec<_> = build_state.last_build_messages_summary.lines().collect();
    assert_eq!(rows.len(), 1, "failed compilation carries only its error");
    assert_eq!(
        rows.iter().filter(|row| row.starts_with("E|")).count(),
        1,
        "site-config failure should render exactly one error"
    );
    assert_eq!(
        rows.iter().filter(|row| row.starts_with("W|")).count(),
        0,
        "warnings from a successful build are unavailable after a later failure"
    );

    let error_fields: Vec<_> = rows[0].split('|').collect();
    assert_eq!(error_fields.len(), 5);
    assert_eq!(error_fields[0], "E");
    assert_eq!(error_fields[1], "MOTH-CONFIG-0001");
    assert_eq!(
        error_fields[4],
        "Invalid value 'bad_style' for config setting 'page_url_style'. Expected 'trailing_slash', 'no_trailing_slash', or 'ignore'."
    );

    let html = build_state
        .last_error_html
        .as_ref()
        .expect("site-config failure should publish an error page");
    assert_eq!(html.matches("<article class=\"diagnostic\"").count(), 1);
    assert_eq!(
        html.matches("data-diagnostic-code=\"MOTH-CONFIG-0001\"")
            .count(),
        1
    );
    assert!(!html.contains("data-diagnostic-code=\"MOTH-SYNTAX-0004\""));
}

#[test]
fn build_version_increments_on_each_attempt() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let state = Arc::new(DevServerState::new(root.join("dev")));
    let executor = FakeExecutor::new(vec![Ok(html_build_result()), Ok(html_build_result())]);

    let first = run_single_build_cycle(&state, &executor, &root.join("main.moth"), &Vec::new());
    let second = run_single_build_cycle(&state, &executor, &root.join("main.moth"), &Vec::new());

    assert_eq!(first.version, 1);
    assert_eq!(second.version, 2);
}

#[test]
fn queued_rebuild_runs_when_files_change_during_build() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().canonicalize().expect("canonical project root");

    fs::write(root.join("main.moth"), "start").expect("should write initial source file");
    let output_dir = root.join("dev");
    let state = Arc::new(DevServerState::new(output_dir.clone()));
    let (mut watch_session, watch_trigger) =
        watch::WatchSession::manual(watch_scope(&root, &output_dir));

    let watched_file = root.join("main.moth");
    let executor = FakeExecutor::with_on_call(
        vec![
            Ok(html_build_result()),
            Err(dev_server_failure(
                &root.join("@config.moth"),
                "follow-up bootstrap failed",
            )),
        ],
        Box::new(move |call_index| {
            if call_index == 1 {
                fs::write(&watched_file, "updated")
                    .expect("should mutate watched file during first build");
                watch_trigger.notify_change();
            }
        }),
    );

    run_builds_until_stable(
        &state,
        &executor,
        &root.join("main.moth"),
        &Vec::new(),
        &mut watch_session,
    );

    assert!(watch_session.scope().watches_path(&root.join("main.moth")));
    assert_eq!(executor.call_count.load(Ordering::SeqCst), 2);
}

#[test]
fn rebuild_loop_stops_at_max_consecutive_rebuilds() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    use super::MAX_CONSECUTIVE_REBUILDS;

    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    fs::write(root.join("main.moth"), "start").expect("should write initial source file");
    let output_dir = root.join("dev");
    let state = Arc::new(DevServerState::new(output_dir.clone()));
    let (mut watch_session, watch_trigger) =
        watch::WatchSession::manual(watch_scope(&root, &output_dir));

    // Build enough responses for every possible rebuild cycle.
    let responses: Vec<_> = (0..MAX_CONSECUTIVE_REBUILDS + 2)
        .map(|_| Ok(html_build_result()))
        .collect();

    let watched_file = root.join("main.moth");
    let counter = Arc::new(AtomicUsize::new(0));
    let counter_clone = counter.clone();

    // Mutate the watched file on every call so fingerprints always change.
    let executor = FakeExecutor::with_on_call(
        responses,
        Box::new(move |call_index| {
            counter_clone.store(call_index, Ordering::SeqCst);
            let content = format!("version_{call_index}");
            fs::write(&watched_file, content).expect("should mutate watched file during build");
            watch_trigger.notify_change();
        }),
    );

    run_builds_until_stable(
        &state,
        &executor,
        &root.join("main.moth"),
        &Vec::new(),
        &mut watch_session,
    );

    // The loop must stop at the safety limit rather than running forever.
    assert_eq!(
        executor.call_count.load(Ordering::SeqCst),
        MAX_CONSECUTIVE_REBUILDS
    );
}

#[test]
fn scope_change_at_rebuild_cap_leaves_reconciliation_pending() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    use super::MAX_CONSECUTIVE_REBUILDS;

    let temp = tempfile::tempdir().expect("project directory");
    let root = temp.path().canonicalize().expect("canonical project root");
    let initial = directory_build_result(&root, "_old");
    let output = root.join("_old");
    let scope = watch::WatchScope::derive(&root, Some(&initial.config), &output);
    let (mut session, trigger) = watch::WatchSession::manual(scope);
    let responses = (1..=MAX_CONSECUTIVE_REBUILDS)
        .map(|pass| {
            let output = if pass == MAX_CONSECUTIVE_REBUILDS {
                "_new"
            } else {
                "_old"
            };
            Ok(directory_build_result(&root, output))
        })
        .collect();
    let executor = FakeExecutor::with_on_call(
        responses,
        Box::new(move |pass| {
            if pass < MAX_CONSECUTIVE_REBUILDS {
                trigger.notify_change();
            }
        }),
    );
    let state = Arc::new(DevServerState::new(output));
    let consumed = run_builds_until_stable(&state, &executor, &root, &[], &mut session);

    assert_eq!(
        executor.call_count.load(Ordering::SeqCst),
        MAX_CONSECUTIVE_REBUILDS
    );
    assert_eq!(session.scope().output_dir, root.join("_new"));
    assert!(session.current_revision() > consumed);
}

#[test]
fn successful_build_with_warnings_preserves_structured_success_messages() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let build_result = html_build_result_with_warning();
    let executor = FakeExecutor::with_compilation_results(vec![Ok(
        successful_build_with_warnings(build_result),
    )]);

    let state = Arc::new(DevServerState::new(root.join("dev")));
    let outcome = run_single_build_cycle(&state, &executor, &root.join("main.moth"), &[]);

    assert!(outcome.build_ok);
    let messages = outcome
        .success_messages
        .expect("successful build with warnings should carry structured warnings");
    assert_eq!(messages.counts().warnings, 1);
    assert_eq!(messages.counts().errors, 0);
    assert!(
        state
            .build_state
            .lock()
            .expect("build state")
            .last_build_messages_summary
            .contains("Malformed CSS template"),
        "summary should name the warning",
    );
}

#[test]
fn successful_build_without_warnings_has_no_success_messages() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let executor = FakeExecutor::new(vec![Ok(html_build_result())]);

    let state = Arc::new(DevServerState::new(root.join("dev")));
    let outcome = run_single_build_cycle(&state, &executor, &root.join("main.moth"), &[]);

    assert!(outcome.build_ok);
    assert!(
        outcome.success_messages.is_none(),
        "clean successful builds should not allocate an empty warning container"
    );
}

#[test]
fn dev_cycle_warning_context_is_released_with_its_cycle_report() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let source_root = root.to_path_buf();
    fs::create_dir_all(&source_root).expect("should create source root");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        source_root.join("@entry.moth"),
        "value ~= \"hello\"\nresult ~= \"unset\"\n\nif value {\n    case \"one\": ~result = \"one\"\n    case \"one\": ~result = \"one\"\n    else: ~result = \"other\"\n}\n",
    )
    .expect("should write page source with a frontend warning");

    let state = Arc::new(DevServerState::new(root.join("dev")));
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );
    let report = run_single_build_cycle(&state, &executor, &root, &Vec::new());
    assert!(report.build_ok);

    let context = {
        let messages = report
            .success_messages
            .as_ref()
            .expect("a successful build with a warning should carry its warning report");
        let (warning_report, warning) = messages
            .iter_severity(DiagnosticSeverity::Warning)
            .next()
            .expect("the warning report should hold the frontend warning");
        assert_eq!(warning.descriptor().code, "MOTH-RULE-0022");
        let position = DiagnosticRenderContext::for_report(warning_report)
            .site_position(warning.primary_site())
            .expect("the warning should resolve through its report context");
        assert!(position.path.ends_with("@entry.moth"));
        assert!(position.line.contains("case \"one\": ~result = \"one\""));
        Arc::downgrade(&warning_report.shared_context())
    };
    assert!(
        context.upgrade().is_some(),
        "a held cycle report keeps its warning identity context alive"
    );

    drop(report);
    assert!(
        context.upgrade().is_none(),
        "the live dev state and executor must not retain the cycle's identity context"
    );
    assert!(
        state
            .build_state
            .lock()
            .expect("build state")
            .last_build_messages_summary
            .contains("Unreachable match arm"),
        "the dev state keeps only the rendered warning summary"
    );
}

#[test]
fn rebuild_loop_success_with_warnings_updates_summary() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().canonicalize().expect("canonical project root");

    fs::write(root.join("main.moth"), "start").expect("should write initial source file");
    let output_dir = root.join("dev");
    let state = Arc::new(DevServerState::new(output_dir.clone()));
    let (mut watch_session, _watch_trigger) =
        watch::WatchSession::manual(watch_scope(&root, &output_dir));

    let build_result = html_build_result_with_warning();
    let executor = FakeExecutor::with_compilation_results(vec![Ok(
        successful_build_with_warnings(build_result),
    )]);

    run_builds_until_stable(
        &state,
        &executor,
        &root.join("main.moth"),
        &Vec::new(),
        &mut watch_session,
    );

    let build_state = state
        .build_state
        .lock()
        .expect("build state should not be poisoned");
    assert!(build_state.last_build_ok);
    assert!(
        build_state
            .last_build_messages_summary
            .contains("Malformed CSS template"),
        "state summary should surface warning details to SSE/state consumers, got: {}",
        build_state.last_build_messages_summary
    );
}

#[cfg(unix)]
#[test]
fn project_build_executor_preserves_non_utf8_entry_path_as_file_failure() {
    use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let current_directory = std::env::current_dir().expect("resolve absolute test path");
    let entry_file = current_directory.join(OsString::from_vec(b"entry-\xff.moth".to_vec()));
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );
    let request = DevBuildRequest {
        entry_file: entry_file.clone(),
        flags: Vec::new(),
        build_config_inputs: executor.build_config_inputs().clone(),
        output_root: current_directory.join("dev"),
        write_mode: WriteMode::SkipUnchanged,
    };
    let mut worker = executor.create_worker(request);
    let failure = match worker.build().compiled {
        Ok(_) => panic!("an unrepresentable entry path must not reach compilation"),
        Err(failure) => failure,
    };
    let error = &failure.primary;
    assert_eq!(error.kind, InfrastructureFailureKind::Filesystem);
    assert_eq!(error.host_path.as_deref(), Some(entry_file.as_path()));
}
#[test]
fn project_build_executor_separates_warnings_from_output_write_failures() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let entry_file = root.join("main.moth");
    fs::write(
        &entry_file,
        "value ~= \"hello\"\nresult ~= \"unset\"\n\nif value {\n    case \"one\": ~result = \"one\"\n    case \"one\": ~result = \"one\"\n    else: ~result = \"other\"\n}\n",
    )
    .expect("should write source with a frontend warning");

    #[cfg(feature = "timers")]
    let timing_session =
        crate::timing::start_raw_benchmark_collection(true).expect("timing session should start");
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );
    let request = DevBuildRequest {
        entry_file: entry_file.clone(),
        flags: Vec::new(),
        build_config_inputs: executor.build_config_inputs().clone(),
        output_root: root.join("dev"),
        write_mode: WriteMode::SkipUnchanged,
    };
    let mut worker = executor.create_worker(request);
    let mut compiled = match worker.build().compiled {
        Ok(CompilationOutcome::Success {
            value,
            warnings: None,
        }) => value,
        Ok(CompilationOutcome::Success {
            warnings: Some(warnings),
            ..
        }) => {
            panic!("build_project should leave warning freezing to its output owner: {warnings:?}")
        }
        Ok(CompilationOutcome::Diagnosed(reports)) => {
            panic!(
                "warning fixture unexpectedly diagnosed: {:?}",
                reports.counts()
            )
        }
        Err(errors) => panic!("warning fixture failed: {errors:?}"),
    };
    assert_eq!(compiled.warning_accumulator.diagnostic_count(), 1);
    compiled.project.output_files[0] = OutputFile::new(
        PathBuf::from("../escape.js"),
        FileKind::Js(String::from("console.log('broken');")),
    );
    let failure = match worker.write_outputs(&mut compiled) {
        Err(failure) => match compiled.finish_output(Err(failure)) {
            Err(errors) => errors,
            Ok(CompilationOutcome::Diagnosed(reports)) => {
                panic!(
                    "invalid output path unexpectedly produced diagnostics: {:?}",
                    reports.counts()
                )
            }
            Ok(CompilationOutcome::Success { .. }) => {
                panic!("invalid output path unexpectedly finalized successfully")
            }
        },
        Ok(_) => panic!("invalid output path should fail writing"),
    };

    #[cfg(feature = "timers")]
    {
        let timing_snapshot = timing_session.finish();
        assert_eq!(
            timing_snapshot
                .timings
                .iter()
                .find(|observation| observation.metric.descriptor().stable_name
                    == "build.output.total")
                .expect("failed dev output writes retain a dense output-total row")
                .samples,
            1,
            "the failed output-plan/write span must finish"
        );
    }

    assert_eq!(
        failure.primary.host_path.as_deref(),
        Some(Path::new("../escape.js")),
        "output path failures should retain the rejected host path"
    );
}

#[test]
fn project_build_executor_writes_the_validated_directory_plan() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let source_root = root.to_path_buf();
    fs::create_dir_all(&source_root).expect("should create source root");
    fs::write(
        root.join("@config.moth"),
        "$config\nversion #String = \"authored\"\n\n[in project_name:docs]\n[in version, version]\n[in dev_output:preview]\n[in release_output:release]\n",
    )
    .expect("should write project config");
    fs::write(
        source_root.join("@entry.moth"),
        "$config\nversion #String = \"authored\"\n[:<h1>[version]</h1>]\n",
    )
    .expect("should write page source");
    let mut build_config_inputs = BuildConfigInputSet::new();
    build_config_inputs
        .insert(BuildConfigInputEntry::new(
            BuildInputName::new("version").expect("test input name should validate"),
            PrimitiveBuildValue::String("cli".to_owned()),
            BuildConfigValueLocation::Command(BuildCommandLocation::new(1)),
        ))
        .expect("test command input should be unique");
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        build_config_inputs,
    );
    let state = Arc::new(DevServerState::new(root.join("dev")));
    #[cfg(feature = "timers")]
    let timing_session =
        crate::timing::start_raw_benchmark_collection(true).expect("timing session should start");
    let first = run_single_build_cycle(&state, &executor, &root, &[]);
    assert!(first.build_ok);
    let first_output = fs::read_to_string(root.join("_preview/index.html"))
        .expect("first directory dev build should write its page");
    assert!(
        first_output.contains("<h1>cli</h1>"),
        "first directory dev build must render the retained CLI input"
    );
    #[cfg(feature = "timers")]
    let timing_snapshot = timing_session.finish();

    #[cfg(feature = "timers")]
    let second_timing_session =
        crate::timing::start_raw_benchmark_collection(true).expect("timing session should start");
    let second = run_single_build_cycle(&state, &executor, &root, &[]);
    assert!(second.build_ok);
    #[cfg(feature = "timers")]
    let _second_timing_snapshot = second_timing_session.finish();
    let second_output = fs::read_to_string(root.join("_preview/index.html"))
        .expect("repeated directory dev build should write its page");
    assert!(
        second_output.contains("<h1>cli</h1>"),
        "repeated directory dev build must retain and render the CLI input"
    );

    #[cfg(feature = "timers")]
    assert_eq!(
        timing_snapshot
            .timings
            .iter()
            .find(|observation| observation.metric.descriptor().stable_name == "build.output.total")
            .expect("successful dev output writes retain a dense output-total row")
            .samples,
        1,
        "the output-plan/filesystem-write span must finish before the executor returns"
    );

    let published_output_dir = state
        .build_state
        .lock()
        .expect("build state")
        .output_dir
        .clone();
    assert_eq!(
        published_output_dir,
        root.join("_preview")
            .canonicalize()
            .expect("published preview directory should canonicalize")
    );
    assert!(root.join("_preview/index.html").exists());
    assert!(!root.join("_dev/index.html").exists());
}

#[cfg(feature = "timers")]
#[test]
fn dev_cycle_records_build_and_write_and_drains_one_collection_per_build() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let source_root = root.to_path_buf();
    fs::create_dir_all(&source_root).expect("should create source root");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(source_root.join("@entry.moth"), "[:<h1>Dev Cycle</h1>]\n")
        .expect("should write page source");

    let state = Arc::new(DevServerState::new(root.join("dev")));
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );

    let first = run_single_build_cycle(&state, &executor, &root, &Vec::new());
    let second = run_single_build_cycle(&state, &executor, &root, &Vec::new());

    let first_snapshot = first
        .timing_snapshot
        .expect("every dev cycle must drain a timing snapshot");
    let second_snapshot = second
        .timing_snapshot
        .expect("every dev cycle must drain a timing snapshot");

    assert_eq!(
        first.build_duration,
        first_snapshot
            .timings
            .iter()
            .find(|observation| {
                observation.metric.descriptor().stable_name == "command.dev.build_write"
            })
            .expect("first dev cycle must retain a build/write row")
            .total,
        "first report.build_duration must exactly equal the structured command.dev.build_write total"
    );
    assert_eq!(
        second.build_duration,
        second_snapshot
            .timings
            .iter()
            .find(|observation| {
                observation.metric.descriptor().stable_name == "command.dev.build_write"
            })
            .expect("second dev cycle must retain a build/write row")
            .total,
        "second report.build_duration must exactly equal the structured command.dev.build_write total"
    );

    for snapshot in [&first_snapshot, &second_snapshot] {
        assert_eq!(
            snapshot
                .timings
                .iter()
                .find(|observation| {
                    observation.metric.descriptor().stable_name == "command.dev.build_write"
                })
                .expect("each dev cycle must retain a dense build/write row")
                .samples,
            1,
            "each dev cycle records exactly one build-and-write observation"
        );
        assert_eq!(
            snapshot
                .timings
                .iter()
                .find(|observation| {
                    observation.metric.descriptor().stable_name == "build.output.total"
                })
                .expect("each dev cycle must retain a dense output-total row")
                .samples,
            1,
            "each dev cycle records one output-plan/filesystem-write observation"
        );
    }

    #[cfg(feature = "detailed_timers")]
    {
        assert_eq!(
            first_snapshot
                .timings
                .iter()
                .find(|observation| {
                    observation.metric.descriptor().stable_name == "command.dev.cycle"
                })
                .expect("the first dev cycle must retain a dense cycle row")
                .samples,
            1,
            "each dev cycle records exactly one full-cycle observation"
        );
        assert_eq!(
            second_snapshot
                .timings
                .iter()
                .find(|observation| {
                    observation.metric.descriptor().stable_name == "command.dev.cycle"
                })
                .expect("the second dev cycle must retain a dense cycle row")
                .samples,
            1,
            "cycle observations must not leak across builds"
        );
    }
}

#[cfg(feature = "timers")]
#[test]
fn failed_dev_build_still_drains_timing_snapshot() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let state = Arc::new(DevServerState::new(root.join("dev")));
    let failure = dev_server_failure(&root.join("main.moth"), "synthetic failure");
    let executor = FakeExecutor::new(vec![Err(failure)]);

    let report = run_single_build_cycle(&state, &executor, &root.join("main.moth"), &Vec::new());

    assert!(!report.build_ok);
    assert!(
        report.timing_snapshot.is_some(),
        "a failed dev build must still drain its timing collection"
    );
    assert_eq!(
        report
            .timing_snapshot
            .as_ref()
            .expect("failed dev builds retain their timing snapshot")
            .timings
            .iter()
            .find(|observation| {
                observation.metric.descriptor().stable_name == "command.dev.build_write"
            })
            .expect("the dev build/write total must retain a dense row")
            .samples,
        1,
        "the failed executor call must finish the dev build/write span before formatting errors"
    );
}

/// Each generation changes both the page and companions, including binary Wasm bytes.
fn generation_build_result(generation: u8) -> BuildResult {
    let mut result = multi_page_html_build_result();
    result.project.output_files[0] = OutputFile::new(
        PathBuf::from("index.html"),
        FileKind::Html(format!("<html><body>generation-{generation}</body></html>")),
    );
    result.project.output_files.push(OutputFile::new(
        PathBuf::from("page.js"),
        FileKind::Js(format!("generation-{generation}")),
    ));
    result.project.output_files.push(OutputFile::new(
        PathBuf::from("page.wasm"),
        FileKind::Wasm(vec![0, 97, 115, 109, generation]),
    ));
    result
}

fn request_bytes(state: Arc<DevServerState>, request: &str) -> Vec<u8> {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind dev request listener");
    let address = listener.local_addr().expect("listener address");
    let worker = std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept dev request");
        crate::projects::dev_server::http::handle_connection(stream, state)
            .expect("serve dev request");
    });
    let mut client = TcpStream::connect(address).expect("connect dev client");
    client
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .expect("bound dev client read");
    client
        .write_all(request.as_bytes())
        .expect("send dev request");
    client.shutdown(Shutdown::Write).expect("finish request");
    let mut response = Vec::new();
    client
        .read_to_end(&mut response)
        .expect("read dev response");
    worker.join().expect("dev request worker should finish");
    response
}

fn get_bytes(state: &Arc<DevServerState>, path: &str) -> Vec<u8> {
    let response = request_bytes(
        Arc::clone(state),
        &format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert!(response.starts_with(b"HTTP/1.1 200 "));
    let body = response
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .expect("response has header separator")
        + 4;
    response[body..].to_vec()
}

fn get_page(state: &Arc<DevServerState>) -> String {
    String::from_utf8(get_bytes(state, "/")).expect("page is UTF-8")
}

fn post_entry_error(state: &Arc<DevServerState>, version: u64) -> String {
    post_error_of(state, version, "", "index.html")
}

fn post_error_of(state: &Arc<DevServerState>, version: u64, mount: &str, entry: &str) -> String {
    let body = serde_json::json!({
        "build": version,
        "entry": entry,
        "invocation": "startup-1",
        "category": "entry_error",
        "code": 301,
        "message": "Integer overflow",
    })
    .to_string();
    let response = request_bytes(
        Arc::clone(state),
        &format!(
            "POST {mount}/__moth/runtime-report HTTP/1.1\r\nHost: localhost\r\nOrigin: http://localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len(),
        ),
    );
    String::from_utf8(response).expect("report response is UTF-8")
}

#[test]
fn output_reader_capture_keeps_generation_bytes_stable_across_rebuild() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create publication project");
    let entry = temp.path().join("main.moth");
    let state = Arc::new(DevServerState::new(temp.path().join("dev")));
    let first = FakeExecutor::new(vec![Ok(generation_build_result(1))]);
    assert!(run_single_build_cycle(&state, &first, &entry, &[]).build_ok);

    let (captured_sender, captured_receiver) = std::sync::mpsc::channel();
    let (release_sender, release_receiver) = std::sync::mpsc::channel();
    *state.capture_hook.lock().expect("read hook") = Some(Box::new(move |point| {
        if matches!(point, OutputCapturePoint::BeforeLock) {
            return;
        }
        captured_sender.send(()).expect("signal captured state");
        release_receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("release reader");
    }));
    let reader_state = Arc::clone(&state);
    let reader = std::thread::spawn(move || get_page(&reader_state));
    captured_receiver
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("reader captures generation before output read");

    assert!(
        matches!(
            state.build_state.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ),
        "the response must capture published metadata and bytes under the state lock"
    );

    let (compiled_sender, compiled_receiver) = std::sync::mpsc::channel();
    let compile_state = Arc::clone(&state);
    let next = FakeExecutor::with_on_call(
        vec![Ok(generation_build_result(2))],
        Box::new(move |_| {
            let build_state = compile_state
                .build_state
                .try_lock()
                .expect("worker construction must happen outside the state lock");
            drop(build_state);
            compiled_sender
                .send(())
                .expect("signal worker construction");
        }),
    );
    let rebuild_state = Arc::clone(&state);
    let rebuild =
        std::thread::spawn(move || run_single_build_cycle(&rebuild_state, &next, &entry, &[]));
    release_sender.send(()).expect("release reader capture");
    let old_page = reader.join().expect("reader should finish");
    compiled_receiver
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("rebuild starts after captured response bytes are released");
    assert!(old_page.contains("generation-1"));
    assert!(old_page.contains("const build = \"1\";"));
    assert!(!old_page.contains("generation-2"));
    assert_eq!(rebuild.join().expect("rebuild finishes").version, 2);
    *state.capture_hook.lock().expect("read hook") = None;
    let current_page = get_page(&state);
    assert!(current_page.contains("generation-2"));
    assert!(current_page.contains("const build = \"2\";"));
}

#[test]
fn companion_requests_cross_publication_but_reports_keep_page_generation() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create publication project");
    let entry = temp.path().join("main.moth");
    let state = Arc::new(DevServerState::new(temp.path().join("dev")));
    let executor = FakeExecutor::new(vec![
        Ok(generation_build_result(1)),
        Ok(generation_build_result(2)),
    ]);
    assert!(run_single_build_cycle(&state, &executor, &entry, &[]).build_ok);
    let old_page = get_page(&state);
    assert!(old_page.contains("generation-1"));
    assert!(old_page.contains("const build = \"1\";"));
    assert_eq!(get_bytes(&state, "/page.js"), b"generation-1");
    assert!(run_single_build_cycle(&state, &executor, &entry, &[]).build_ok);

    assert_eq!(get_bytes(&state, "/page.js"), b"generation-2");
    assert_eq!(get_bytes(&state, "/page.wasm"), vec![0, 97, 115, 109, 2]);
    assert!(post_entry_error(&state, 1).starts_with("HTTP/1.1 409 "));
    assert!(
        state
            .runtime_reports
            .lock()
            .expect("report ledger")
            .keys
            .is_empty()
    );
    let current = get_page(&state);
    assert!(current.contains("generation-2"));
    assert!(current.contains("const build = \"2\";"));
    let other_before_report = get_bytes(&state, "/docs/basics/");
    assert!(post_entry_error(&state, 2).starts_with("HTTP/1.1 204 "));
    assert!(post_entry_error(&state, 2).starts_with("HTTP/1.1 204 "));
    assert_eq!(
        state
            .runtime_reports
            .lock()
            .expect("report ledger")
            .keys
            .len(),
        1
    );
    assert_eq!(
        get_page(&state),
        current,
        "runtime failure must not replace compiled HTML"
    );
    let other = String::from_utf8(get_bytes(&state, "/docs/basics/")).expect("other page");
    assert!(other.contains("Docs"));
    assert_eq!(other.as_bytes(), other_before_report);
    let build = state.build_state.lock().expect("build state");
    assert!(build.last_build_ok);
    assert!(build.last_error_html.is_none());
    assert_eq!(build.last_build_version, 2);
}

#[test]
fn stale_page_that_missed_the_publication_broadcast_reloads_on_connection() {
    // WHAT: capture a generation-1 page, publish generation 2 before that page registers SSE,
    //       straddle its companions across the publication, then run the page's own client
    //       against the generation a real SSE connection announces.
    // WHY: the missed broadcast and the rejected stale report produce no further rebuild, so
    //      only the connection handshake can start the fresh invocation without a source edit.
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create publication project");
    let entry = temp.path().join("main.moth");
    let state = Arc::new(DevServerState::new(temp.path().join("dev")));
    let executor = FakeExecutor::new(vec![
        Ok(generation_build_result(1)),
        Ok(generation_build_result(2)),
    ]);
    assert!(run_single_build_cycle(&state, &executor, &entry, &[]).build_ok);
    let stale_page = get_page(&state);
    assert!(stale_page.contains("generation-1"));

    let missed = run_single_build_cycle(&state, &executor, &entry, &[]);
    assert_eq!((missed.version, missed.clients_notified), (2, 0));
    assert_eq!(get_bytes(&state, "/page.js"), b"generation-2");
    assert!(post_entry_error(&state, 1).starts_with("HTTP/1.1 409 "));

    let Some(mut connection) = connect_sse(&state) else {
        return;
    };
    let announced = read_generations(&mut connection.client, 1).remove(0);
    close_sse(&state, connection);
    assert_eq!(announced, "2");

    let announced = serde_json::Value::String(announced);
    let assertions = format!(
        r#"
const tab = page(clientScript, 'accept');
tab.context.__moth_record_entry_failure(301, 'Integer overflow');
tab.sources[0].listeners.generation({{data: {announced}}});
assert.equal(tab.reloads(), 1);
"#
    );
    run_client_test(&stale_page, &assertions);

    // The reloaded page carries the announced generation, so its own connection stays put.
    let current_page = get_page(&state);
    let assertions = format!(
        r#"
const tab = page(clientScript, 'accept');
tab.sources[0].listeners.generation({{data: {announced}}});
assert.equal(tab.reloads(), 0);
"#
    );
    run_client_test(&current_page, &assertions);
}

#[test]
fn late_output_write_failure_restores_disk_and_dev_serving_recovers() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create publication project");
    let root = temp.path().canonicalize().expect("canonical project root");
    let output = root.join("_dev");
    let entry = root.join("@entry.moth");
    let asset = root.join("guide.txt");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").unwrap();
    fs::write(&entry, "[:<h1>Original page</h1>[@guide.txt]]\n").expect("write initial site");
    fs::write(&asset, b"original guide").expect("write initial asset");
    let state = Arc::new(DevServerState::new(output.clone()));
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );
    let first = run_single_build_cycle(&state, &executor, &root, &[]);
    assert!(first.build_ok, "initial site must build");
    let previous_disk = capture_served_artifacts(&output).expect("capture original output");
    let manifest = output.join(BUILD_MANIFEST_FILENAME);
    let previous_manifest = fs::read(&manifest).expect("read original manifest");

    // A new resource changes the manifest so skip-unchanged mode still installs it last.
    fs::write(
        &entry,
        "[:<h1>Updated page</h1>[@guide.txt] [@notes.txt]]\n",
    )
    .expect("write valid site update");
    fs::write(&asset, b"updated guide").expect("update asset");
    fs::write(root.join("notes.txt"), b"new notes").expect("add asset");
    let observed_state = Arc::clone(&state);
    let observed_output = output.clone();
    let failed = observe(
        move |step, path| {
            if step != Step::Install || !path.ends_with(BUILD_MANIFEST_FILENAME) {
                return Ok(());
            }
            assert!(
                observed_state.build_state.try_lock().is_ok(),
                "disk publication must not hold the dev state lock"
            );
            let disk_page = fs::read_to_string(observed_output.join("index.html"))
                .expect("page is installed before the manifest");
            assert!(disk_page.contains("<h1>Updated page</h1>"), "{disk_page}");
            assert_eq!(
                fs::read(observed_output.join("guide.txt")).expect("updated guide was installed"),
                b"updated guide"
            );
            assert_eq!(
                fs::read(observed_output.join("notes.txt")).expect("new notes were installed"),
                b"new notes"
            );
            let served_page = get_page(&observed_state);
            assert!(
                served_page.contains("<h1>Original page</h1>"),
                "{served_page}"
            );
            assert!(
                served_page.contains("const build = \"1\";"),
                "{served_page}"
            );
            assert_eq!(get_bytes(&observed_state, "/guide.txt"), b"original guide");
            Err(std::io::Error::other("injected manifest install failure"))
        },
        || run_single_build_cycle(&state, &executor, &root, &[]),
    );

    assert!(!failed.build_ok);
    assert_eq!(failed.version, 2);
    let scope = failed
        .watch_scope
        .expect("output failure keeps validated watch facts");
    assert_eq!(
        scope.output_dir,
        output.canonicalize().expect("canonical output root")
    );
    assert!(!scope.watches_path(&output.join("index.html")));
    assert_eq!(
        capture_served_artifacts(&output).expect("capture restored output"),
        previous_disk
    );
    let page = get_page(&state);
    assert!(page.contains("Build Version: 2"), "{page}");
    assert!(page.contains("injected manifest install failure"), "{page}");
    assert!(page.contains("Previous output state restored."), "{page}");
    assert!(!page.contains("<h1>Original page</h1>"), "{page}");
    assert!(!page.contains("<h1>Updated page</h1>"), "{page}");
    assert_eq!(get_bytes(&state, "/guide.txt"), b"original guide");
    assert!(post_entry_error(&state, failed.version).starts_with("HTTP/1.1 409 "));

    // Retry without editing the valid inputs or replacing the dev server state.
    let retried = run_single_build_cycle(&state, &executor, &root, &[]);
    assert!(
        retried.build_ok,
        "the same inputs must publish after recovery"
    );
    assert_eq!(retried.version, 3);
    let page = get_page(&state);
    assert!(page.contains("<h1>Updated page</h1>"), "{page}");
    assert!(page.contains("const build = \"3\";"), "{page}");
    assert_eq!(get_bytes(&state, "/guide.txt"), b"updated guide");
    assert_eq!(get_bytes(&state, "/notes.txt"), b"new notes");
    assert_ne!(
        fs::read(&manifest).expect("read updated manifest"),
        previous_manifest
    );
}

#[test]
fn artifact_snapshot_failure_keeps_committed_disk_and_previous_served_bytes() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create snapshot project");
    let root = temp.path();
    let output = root.join("_dev");
    let entry = root.join("@entry.moth");
    let asset = root.join("guide.txt");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").unwrap();
    fs::write(&entry, "[:<h1>Original page</h1>[@guide.txt]]\n").expect("write initial site");
    fs::write(&asset, b"original guide").expect("write initial asset");
    let state = Arc::new(DevServerState::new(output.clone()));
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );
    assert!(run_single_build_cycle(&state, &executor, root, &[]).build_ok);

    let manifest = output.join(BUILD_MANIFEST_FILENAME);
    let previous = fs::read_to_string(&manifest).expect("initial manifest");
    fs::write(root.join("notes.txt"), "new notes").expect("add asset");
    fs::write(
        &entry,
        "[:<h1>Updated page</h1>[@guide.txt] [@notes.txt]]\n",
    )
    .expect("update site");
    fs::write(&asset, b"updated guide").expect("update asset");
    let observed_state = Arc::clone(&state);
    let failed = observe(
        move |step, _| {
            if step == Step::Capture {
                assert!(
                    observed_state.build_state.try_lock().is_ok(),
                    "snapshot I/O must not hold the dev state lock"
                );
                return Err(std::io::Error::other("injected snapshot failure"));
            }
            Ok(())
        },
        || run_single_build_cycle(&state, &executor, root, &[]),
    );
    assert!(!failed.build_ok);
    assert_eq!(failed.version, 2);
    let failure_page = get_page(&state);
    assert!(
        failure_page.contains("Failed to capture dev-server artifact snapshot"),
        "{failure_page}"
    );
    assert!(
        failure_page.contains("injected snapshot failure"),
        "{failure_page}"
    );
    assert_eq!(get_bytes(&state, "/guide.txt"), b"original guide");
    let disk_page = fs::read_to_string(output.join("index.html")).expect("read committed page");
    assert!(disk_page.contains("<h1>Updated page</h1>"), "{disk_page}");
    assert_eq!(
        fs::read(output.join("guide.txt")).expect("read committed asset"),
        b"updated guide"
    );

    assert_eq!(fs::read(output.join("notes.txt")).unwrap(), b"new notes");
    assert_eq!(
        fs::read_to_string(&manifest).unwrap(),
        format!("{previous}\nnotes.txt")
    );
    let retried = run_single_build_cycle(&state, &executor, root, &[]);
    assert!(retried.build_ok, "the committed site can now be captured");
    assert_eq!(retried.version, 3);
    assert!(get_page(&state).contains("<h1>Updated page</h1>"));
    assert_eq!(get_bytes(&state, "/guide.txt"), b"updated guide");
}

#[test]
fn exact_html_asset_uses_failed_generation_page_after_rebuild_failure() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create exact HTML publication project");
    let entry = temp.path().join("main.moth");
    let output = temp.path().join("dev");
    let state = Arc::new(DevServerState::new(output));

    let mut first_build = html_build_result();
    first_build.project.output_files = vec![OutputFile::new(
        PathBuf::from("main.html"),
        FileKind::Html(String::from(
            "<html><body>generation-1 exact HTML</body></html>",
        )),
    )];
    first_build.project.entry_pages = vec![PathBuf::from("main.html")];
    let executor = FakeExecutor::with_worker_responses(vec![
        FakeWorkerResponse::Build {
            value: Box::new(first_build),
            warnings: None,
        },
        FakeWorkerResponse::Infrastructure(dev_server_failure(&entry, "rebuild failed")),
    ]);

    assert!(run_single_build_cycle(&state, &executor, &entry, &[]).build_ok);
    let failed = run_single_build_cycle(&state, &executor, &entry, &[]);
    assert!(!failed.build_ok);
    assert_eq!(failed.version, 2);

    let body = String::from_utf8(get_bytes(&state, "/main.html")).expect("HTML response is UTF-8");
    assert!(body.contains("Build Version: 2"), "failure page: {body}");
    assert!(body.contains("rebuild failed"), "failure page: {body}");
    assert!(
        !body.contains("generation-1 exact HTML"),
        "stale page: {body}"
    );
    assert!(
        !body.contains("Build #1 succeeded"),
        "stale dev-client version: {body}"
    );

    let build = state.build_state.lock().expect("build state");
    assert_eq!(build.last_build_version, 2);
    assert_eq!(build.served_artifacts_version, 1);
}

#[test]
fn compiler_bug_rebuild_keeps_last_good_artifacts_and_runs_the_queued_rebuild() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create compiler-bug rebuild project");
    let root = temp.path().canonicalize().expect("canonical project root");
    let entry = root.join("main.moth");
    fs::write(&entry, "watch this").expect("write watched entry");
    let output_dir = root.join("dev");
    let state = Arc::new(DevServerState::new(output_dir.clone()));
    let (mut watch_session, watch_trigger) =
        watch::WatchSession::manual(watch_scope(&root, &output_dir));
    let watch_trigger = Arc::new(watch_trigger);
    let success = |generation| FakeWorkerResponse::Build {
        value: Box::new(generation_build_result(generation)),
        warnings: None,
    };
    let mut executor = FakeExecutor::with_worker_responses(vec![
        success(1),
        FakeWorkerResponse::CompilerBug,
        success(3),
    ]);
    let observed_failure = Arc::new(Mutex::new(None));
    let callback_state = Arc::clone(&state);
    let callback_observation = Arc::clone(&observed_failure);
    let callback_trigger = Arc::clone(&watch_trigger);
    executor.on_call = Some(Arc::new(move |worker_id| match worker_id {
        2 => callback_trigger.notify_change(),
        3 => {
            let (build_ok, version, served_version, summary) = {
                let build = callback_state.build_state.lock().expect("build state");
                (
                    build.last_build_ok,
                    build.last_build_version,
                    build.served_artifacts_version,
                    build.last_build_messages_summary.clone(),
                )
            };
            *callback_observation
                .lock()
                .expect("compiler-bug observation lock") = Some((
                build_ok,
                version,
                served_version,
                summary,
                get_page(&callback_state),
                get_bytes(&callback_state, "/page.js"),
            ));
        }
        _ => {}
    }));

    let initial = run_single_build_cycle(&state, &executor, &entry, &[]);
    assert!(initial.build_ok);
    assert_eq!(executor.worker_ids(), vec![1]);
    watch_trigger.notify_change();

    run_builds_until_stable(&state, &executor, &entry, &[], &mut watch_session);
    assert_eq!(executor.worker_ids(), vec![1, 2, 3]);
    let (build_ok, version, served_version, summary, page, js) = observed_failure
        .lock()
        .expect("compiler-bug observation lock")
        .take()
        .expect("the queued rebuild starts a fresh worker after the compiler bug");
    assert!(!build_ok);
    assert_eq!(version, 2);
    assert_eq!(served_version, 1);
    assert!(
        summary.to_ascii_lowercase().contains("compiler bug"),
        "host state should summarize the compiler bug"
    );
    assert!(page.contains("Compiler Bug"));
    assert_eq!(js, b"generation-1");

    let build = state.build_state.lock().expect("build state");
    assert!(build.last_build_ok);
    assert_eq!(build.last_build_version, 3);
    drop(build);
    assert!(get_page(&state).contains("generation-3"));
}

/// Records the existing writer's explicit branch, not timestamps or a parallel output writer.
#[derive(Clone)]
struct RecordingProjectExecutor {
    inner: ProjectBuildExecutor,
    last_write: Arc<Mutex<Option<OutputWriteSummary>>>,
    check_diagnosed: Option<fn(&DiagnosticReportSet)>,
}

impl RecordingProjectExecutor {
    fn last_write(&self) -> Option<OutputWriteSummary> {
        self.last_write
            .lock()
            .expect("recorded output summary lock should not be poisoned")
            .clone()
    }

    fn clear_last_write(&self) {
        *self
            .last_write
            .lock()
            .expect("recorded output summary lock should not be poisoned") = None;
    }
}

impl DevBuildExecutor for RecordingProjectExecutor {
    fn build_config_inputs(&self) -> &BuildConfigInputSet {
        self.inner.build_config_inputs()
    }

    fn create_worker(&self, request: DevBuildRequest) -> Box<dyn DevBuildWorker> {
        Box::new(RecordingProjectWorker {
            inner: self.inner.create_worker(request),
            last_write: Arc::clone(&self.last_write),
            check_diagnosed: self.check_diagnosed,
        })
    }
}

struct RecordingProjectWorker {
    inner: Box<dyn DevBuildWorker>,
    last_write: Arc<Mutex<Option<OutputWriteSummary>>>,
    check_diagnosed: Option<fn(&DiagnosticReportSet)>,
}

impl DevBuildWorker for RecordingProjectWorker {
    fn request(&self) -> &DevBuildRequest {
        self.inner.request()
    }

    fn build(&mut self) -> DevBuildCompilation {
        let compilation = self.inner.build();
        if let (Some(check), Ok(CompilationOutcome::Diagnosed(messages))) =
            (self.check_diagnosed, &compilation.compiled)
        {
            check(messages);
        }
        compilation
    }

    fn write_outputs(
        &mut self,
        build_result: &mut BuildResult,
    ) -> Result<OutputWriteSummary, PreparedFailure> {
        let summary = self.inner.write_outputs(build_result)?;
        *self
            .last_write
            .lock()
            .expect("recorded output summary lock should not be poisoned") = Some(summary.clone());
        Ok(summary)
    }
}

fn assert_invalid_export_diagnostic(messages: &DiagnosticReportSet) {
    let mut diagnostics = messages.iter_severity(DiagnosticSeverity::Error);
    let (report, diagnostic) = diagnostics
        .next()
        .expect("one invalid export should have an error report");
    assert!(
        diagnostics.next().is_none(),
        "one invalid export should produce exactly one diagnostic"
    );
    assert_eq!(
        diagnostic.reason_key(),
        Some("invalid_fallible_handling.unhandled_builtin_failure_in_exported_function"),
    );
    let mut origin_labels = diagnostic
        .durable_labels()
        .filter(|label| matches!(label.message, DurableLabelMessage::BuiltinFailureOrigin));
    let origin = origin_labels
        .next()
        .expect("invalid export should retain its builtin failure origin label");
    assert!(
        origin_labels.next().is_none(),
        "invalid export should have exactly one builtin failure origin label"
    );
    assert!(
        DiagnosticRenderContext::for_report(report)
            .site_position(origin.site)
            .is_some(),
        "the builtin failure origin label should retain a resolvable source site"
    );
}

fn assert_served_entry_outcome(
    state: &Arc<DevServerState>,
    version: u64,
    error_code: Option<u32>,
) -> String {
    use crate::compiler_tests::integration_test_runner::assertions::{
        RuntimeEvent, execute_html_harness_for_test,
    };

    let page = get_page(state);
    assert!(page.contains(&format!("const build = \"{version}\";")));
    assert!(page.contains("static-survives"));

    // The existing Node harness owns application execution. Remove only the dev-only client,
    // which needs a browser EventSource, then give it the bytes actually returned by HTTP.
    let mut application_html = page.clone();
    let client_start = application_html
        .find(crate::projects::dev_server::dev_client::DEV_CLIENT_MARKER)
        .expect("served page installs dev client");
    let client_end = client_start
        + application_html[client_start..]
            .find("</script>")
            .expect("dev client script closes")
        + "</script>".len();
    application_html.drain(client_start..client_end);
    let mut served_result = html_build_result();
    served_result.project.output_files[0] = OutputFile::new(
        PathBuf::from("index.html"),
        FileKind::Html(application_html),
    );
    let rendered = execute_html_harness_for_test(&mut served_result)
        .expect("served application executes in existing Node harness");
    let expected = match error_code {
        Some(code) => RuntimeEvent::EntryFailure { code },
        None => RuntimeEvent::Console {
            text: "value-50000".to_owned(),
        },
    };
    assert_eq!(rendered.events(), &[expected]);
    assert!(rendered.runtime_error_message().is_none());
    assert_eq!(
        rendered.combined_output(),
        if error_code.is_some() {
            ""
        } else {
            "value-50000"
        },
    );
    page
}

#[test]
fn m02_real_rebuild_write_serve_tracks_private_body_entry_outcomes_and_invalid_exports() {
    use crate::build_system::output::OutputWriteOutcome;

    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create real rebuild project");
    let root = temp.path();
    let source = root.to_path_buf();
    fs::create_dir_all(source.join("support")).expect("create support module");
    fs::create_dir_all(source.join("other")).expect("create other page");
    fs::write(
        root.join("@config.moth"),
        "[in project_name:rebuild_contract]\n",
    )
    .expect("write config");
    fs::write(
        source.join("@entry.moth"),
        "@support product\n\
         asset #= @site.css\n\
         [:<main>static-survives</main><link rel=\"stylesheet\" href=\"[asset]\">]\n\
         argument ~= 50000\n\
         result = product(argument)!\n\
         io.line([:value-[result]])\n",
    )
    .expect("write homepage");
    fs::write(source.join("site.css"), "body { color: green; }").expect("write supporting asset");
    fs::write(
        source.join("other/@entry.moth"),
        "[:<main>other-page</main>]\n",
    )
    .expect("write independent page");

    const PUBLIC_API: &str = "\n$export\n\
        product {value I32  -> I32, Error!:\n\
            return multiply(value)\n\
        }\n\
        $export\n\
        success_only {value I32  -> I32:\n\
            return plain(value)\n\
        }\n";
    let helper_path = source.join("support/@package.moth");
    let successful = format!(
        "multiply {{value I32  -> I32:\n    return value\n}}\n\
         plain {{value I32  -> I32:\n    return value\n}}\n{PUBLIC_API}"
    );
    let failing_entry = format!(
        "multiply {{value I32  -> I32:\n    return value * value\n}}\n\
         plain {{value I32  -> I32:\n    return value\n}}\n{PUBLIC_API}"
    );
    let invalid_export = format!(
        "multiply {{value I32  -> I32:\n    return value\n}}\n\
         plain {{value I32  -> I32:\n    return value * value\n}}\n{PUBLIC_API}"
    );
    fs::write(&helper_path, &successful).expect("write successful private helpers");
    let state = Arc::new(DevServerState::new(root.join("dev")));
    let executor = RecordingProjectExecutor {
        inner: ProjectBuildExecutor::new(
            || BuilderSelection::new(HtmlProjectBuilder::new()),
            BuildConfigInputSet::new(),
        ),
        last_write: Arc::new(Mutex::new(None)),
        check_diagnosed: Some(assert_invalid_export_diagnostic),
    };

    let first = run_single_build_cycle(&state, &executor, root, &[]);
    assert!(
        first.build_ok,
        "{}",
        state
            .build_state
            .lock()
            .expect("build state")
            .last_build_messages_summary
    );
    let first_page = assert_served_entry_outcome(&state, first.version, None);
    assert_eq!(
        executor
            .last_write()
            .expect("first write summary")
            .outcome_for(Path::new("index.html")),
        Some(OutputWriteOutcome::Written),
    );

    // Only the private body changes. The public Error! signature and entry source stay identical.
    fs::write(&helper_path, &failing_entry).expect("widen private helper");
    let second = run_single_build_cycle(&state, &executor, root, &[]);
    assert!(
        second.build_ok,
        "{}",
        state
            .build_state
            .lock()
            .expect("build state")
            .last_build_messages_summary
    );
    let failed_entry_page = assert_served_entry_outcome(&state, second.version, Some(301));
    assert_ne!(first_page, failed_entry_page);
    assert!(post_entry_error(&state, second.version).starts_with("HTTP/1.1 204 "));
    assert!(post_entry_error(&state, second.version).starts_with("HTTP/1.1 204 "));
    assert_eq!(
        state
            .runtime_reports
            .lock()
            .expect("report ledger")
            .keys
            .len(),
        1
    );
    assert!(state.build_state.lock().expect("build state").last_build_ok);
    assert!(
        String::from_utf8(get_bytes(&state, "/other/"))
            .expect("other page")
            .contains("other-page")
    );

    fs::write(&helper_path, &successful).expect("restore private helper");
    let restored = run_single_build_cycle(&state, &executor, root, &[]);
    assert!(restored.build_ok);
    assert_served_entry_outcome(&state, restored.version, None);
    assert_eq!(
        executor
            .last_write()
            .expect("restore summary")
            .outcome_for(Path::new("index.html")),
        Some(OutputWriteOutcome::Written),
    );
    assert!(post_entry_error(&state, second.version).starts_with("HTTP/1.1 409 "));

    let unchanged = run_single_build_cycle(&state, &executor, root, &[]);
    assert!(unchanged.build_ok);
    assert_served_entry_outcome(&state, unchanged.version, None);
    let summary = executor.last_write().expect("unchanged summary");
    assert_eq!(
        summary.outcome_for(Path::new("index.html")),
        Some(OutputWriteOutcome::SkippedUnchanged),
    );
    assert!(
        summary
            .destinations()
            .iter()
            .all(|destination| { destination.outcome == OutputWriteOutcome::SkippedUnchanged })
    );
    let successful_bytes = fs::read(root.join("_dev/index.html")).expect("latest successful page");
    let supporting_asset = get_bytes(&state, "/site.css");
    assert_eq!(supporting_asset, b"body { color: green; }");

    // Turning the success-only export into an escaping implicit failure rejects the build.
    // No stale successful output may stand in for this diagnosed attempt.
    fs::write(&helper_path, &invalid_export).expect("invalidate success-only export");
    executor.clear_last_write();
    let rejected = run_single_build_cycle(&state, &executor, root, &[]);
    assert!(!rejected.build_ok);
    assert_eq!(rejected.version, unchanged.version + 1);
    assert!(
        executor.last_write().is_none(),
        "diagnosed compilation must never write"
    );
    assert_eq!(
        fs::read(root.join("_dev/index.html")).expect("old artifact remains"),
        successful_bytes,
    );
    let error_page = get_page(&state);
    assert!(!error_page.contains("static-survives"));
    assert!(error_page.contains("success_only"));
    assert!(
        state
            .build_state
            .lock()
            .expect("build state")
            .last_error_html
            .is_some()
    );
    assert_eq!(get_bytes(&state, "/site.css"), supporting_asset);
    assert!(post_entry_error(&state, rejected.version).starts_with("HTTP/1.1 409 "));
}

fn clean_resource_root_artifacts(root: &Path) -> ServedArtifactSnapshot {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let compilation = build_project(
        &HtmlProjectBuilder::new(),
        root.to_str().expect("UTF-8 project path"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .expect("HTML builder has no separate error result")
    .expect("clean compilation has no operational failure");
    let CompilationOutcome::Success {
        value: mut build, ..
    } = compilation
    else {
        panic!("clean compilation should succeed after the same edit");
    };

    // Exercise the real writer from a cold directory, including deferred resource copies
    // and the manifest, without changing the source tree or the development output.
    let clean_root = root.join("_clean");
    let mut plan = build
        .directory_output_plan
        .take()
        .expect("directory output plan");
    plan.output_root.clone_from(&clean_root);
    let write = write_project_outputs(
        &mut build.project,
        &WriteOptions {
            output_plan: OutputPlan::Directory(plan),
            write_mode: WriteMode::AlwaysWrite,
        },
        &mut DiagnosticStringBuilder::new(build.warning_accumulator.string_table_mut()),
    );
    assert!(matches!(
        build
            .finish_output(write.map(drop))
            .expect("write clean output"),
        CompilationOutcome::Success { .. }
    ));
    let artifacts = capture_served_artifacts(&clean_root).expect("capture clean output");
    fs::remove_dir_all(clean_root).expect("discard clean output before the next edit");
    artifacts
}

#[test]
fn resource_root_rebuild_recovers_missing_targets_and_recomputes_access() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    assert_resource_root_rebuild("polling", watch::WatchSession::start_polling_for_test);
    if RecommendedWatcher::kind() != WatcherKind::PollWatcher {
        assert_resource_root_rebuild("native notify", watch::WatchSession::start_native_for_test);
    }
}

fn assert_resource_root_rebuild(
    backend: &str,
    start: fn(watch::WatchScope, Duration) -> watch::WatchSession,
) {
    let temp = tempfile::tempdir().expect("create dev project");
    let root = temp.path().canonicalize().expect("canonical dev project");
    let output = root.join("_dev");
    let selected = root.join("examples/snippets");
    let sample = selected.join("guide.mtf");
    let download = root.join("examples/guide.txt");
    let marker = root.join("examples/@resources.moth");
    let module = root.join("examples/@mod.moth");
    fs::create_dir_all(&selected).expect("create shared directory");
    fs::create_dir(root.join("blog")).expect("create sibling consumer");
    fs::write(
        root.join("@config.moth"),
        "[in project_name:dev_examples]\n",
    )
    .expect("write project settings");
    fs::write(root.join("@entry.moth"), "[: Homepage]\n").expect("write the owner entry");
    fs::write(
        root.join("blog/@entry.moth"),
        "samples #= @examples/snippets/*.mtf::Utf8\n\
         download #= @examples/guide.txt\n\n\
         count #{values [String]  -> I32: return values.length() }\n\
         [$html:<a href=\"[download]\">Download</a><p>samples=[count(samples)]</p>]\n\
         [loop samples |sample|: [:<code>[sample]</code>]]\n",
    )
    .expect("write the sibling consumer");
    fs::write(&marker, "").expect("open shared raw access");
    fs::write(&sample, "# Original sample").expect("write a raw document");
    fs::write(&download, "original download\n").expect("write a live download");

    let state = Arc::new(DevServerState::new(output.clone()));
    let executor = RecordingProjectExecutor {
        inner: ProjectBuildExecutor::new(
            || BuilderSelection::new(HtmlProjectBuilder::new()),
            BuildConfigInputSet::new(),
        ),
        last_write: Arc::new(Mutex::new(None)),
        check_diagnosed: None,
    };
    let initial = run_single_build_cycle(&state, &executor, &root, &[]);
    let (session, trigger) =
        watch::WatchSession::manual(initial.watch_scope.expect("initial watch scope"));
    let rebuild = |session: &mut watch::WatchSession| {
        executor.clear_last_write();
        run_builds_until_stable(&state, &executor, &root, &[], session)
    };
    let dispatch_edit = |session: &watch::WatchSession,
                         trigger: &watch::WatchTrigger,
                         kind,
                         path: &Path,
                         edit: &dyn Fn()| {
        let mut scope = session.scope();
        let mut config = scope.config_fingerprint().expect("notify baseline");
        let mut before = watch::collect_fingerprints(&scope).expect("polling baseline");
        let revision = session.current_revision();
        edit();
        let event = Event::new(kind).add_path(path.to_path_buf());
        trigger.dispatch_event(&event, &mut config);
        assert_eq!(
            session.current_revision(),
            revision + 1,
            "notify: {event:?}"
        );
        let after = watch::collect_fingerprints(&scope).expect("poll after edit");
        trigger.dispatch_poll(&mut scope, &mut before, after);
        assert_eq!(
            session.current_revision(),
            revision + 2,
            "polling: {event:?}"
        );
    };
    let edit_and_rebuild = |session: &mut watch::WatchSession,
                            trigger: &watch::WatchTrigger,
                            kind,
                            path: &Path,
                            edit: &dyn Fn()| {
        dispatch_edit(session, trigger, kind, path, edit);
        rebuild(session);
    };

    let assert_success = |sample_text: Option<&str>, download_bytes: &[u8]| {
        let (version, published) = {
            let build = state.build_state.lock().expect("build state");
            assert!(build.last_build_ok, "{}", build.last_build_messages_summary);
            assert!(build.last_error_html.is_none());
            assert_eq!(build.served_artifacts_version, build.last_build_version);
            (
                build.last_build_version,
                Arc::clone(&build.served_artifacts),
            )
        };
        assert_eq!(published, clean_resource_root_artifacts(&root));
        let page = String::from_utf8(get_bytes(&state, "/blog/")).expect("serve blog page");
        assert!(page.contains(&format!("const build = \"{version}\";")));
        let count = usize::from(sample_text.is_some());
        assert!(page.contains(&format!("<p>samples={count}</p>")), "{page}");
        assert!(page.contains("href=\"../examples/guide.txt\""), "{page}");
        if let Some(sample_text) = sample_text {
            assert!(
                page.contains(&format!("<code>{sample_text}</code>")),
                "{page}"
            );
        } else {
            assert!(!page.contains("<code>"), "{page}");
        }
        assert!(!published.contains_key(Path::new("examples/snippets/guide.mtf")));
        assert!(!published.contains_key(Path::new("examples/@resources.moth")));
        assert_eq!(get_bytes(&state, "/examples/guide.txt"), download_bytes);
        (version, published)
    };

    let assert_failure =
        |expected: &[(&str, &str, &str)],
         (last_good_version, last_good): &(u64, ServedArtifactSnapshot)| {
            {
                let build = state.build_state.lock().expect("build state");
                assert!(!build.last_build_ok, "the edit should diagnose");
                assert!(build.last_build_version > *last_good_version);
                assert_eq!(build.served_artifacts_version, *last_good_version);
                assert_eq!(&build.served_artifacts, last_good);
            }
            assert!(
                executor.last_write().is_none(),
                "a diagnosed build must not write"
            );
            assert_eq!(
                &capture_served_artifacts(&output).expect("unchanged disk output"),
                last_good
            );
            let page = String::from_utf8(get_bytes(&state, "/blog/")).expect("serve build error");
            let cards: Vec<_> = page.split("data-diagnostic-code=\"").skip(1).collect();
            assert_eq!(cards.len(), expected.len(), "{page}");
            for &(code, site, reason) in expected {
                assert_eq!(
                    cards
                        .iter()
                        .filter(|card| {
                            card.split_once('"').is_some_and(|(actual, body)| {
                                actual == code && body.contains(site) && body.contains(reason)
                            })
                        })
                        .count(),
                    1,
                    "expected {code} at {site}: {reason}\n{page}"
                );
            }
            assert_eq!(
                get_bytes(&state, "/examples/guide.txt").as_slice(),
                last_good[Path::new("examples/guide.txt")].as_slice(),
            );
        };

    let restore =
        |path: &Path, expected, last_good: &(u64, ServedArtifactSnapshot), edit: &dyn Fn()| {
            // Start with narrower coverage after removal. Only the diagnosed build can install a
            // watcher that reaches the missing target, with no earlier removal left to wake it.
            let narrow_scope = watch::WatchScope::derive(&root.join("blog"), None, &output);
            assert!(!narrow_scope.watches_path(path));
            let mut watcher = start(narrow_scope, Duration::from_millis(10));
            let consumed = rebuild(&mut watcher);
            assert_failure(&[expected], last_good);
            let after = watcher
                .wait_for_stable_change_after_edit(consumed, edit)
                .unwrap_or_else(|error| {
                    panic!("{backend}: no stable wake after restoring {path:?}: {error}")
                });
            assert!(
                after > consumed,
                "{backend}: restoring {path:?} must advance the revision"
            );
            rebuild(&mut watcher);
            watch::WatchSession::manual((*watcher.scope()).clone())
        };

    const CREATE_FILE: EventKind = EventKind::Create(CreateKind::File);
    const REMOVE_FILE: EventKind = EventKind::Remove(RemoveKind::File);
    const MODIFY: EventKind = EventKind::Modify(ModifyKind::Any);
    let missing_directory = ("MOTH-RULE-0063", "blog/@entry.moth:1:", "does not exist");
    let missing_download = ("MOTH-RULE-0063", "blog/@entry.moth:2:", "does not exist");
    let original = b"original download\n";
    let restored = b"replacement download\n";

    let last_good = assert_success(Some("# Original sample"), original);
    dispatch_edit(
        &session,
        &trigger,
        EventKind::Remove(RemoveKind::Folder),
        &selected,
        &|| {
            fs::remove_dir_all(&selected).expect("remove the selected directory");
        },
    );
    let (mut session, trigger) = restore(&selected, missing_directory, &last_good, &|| {
        fs::create_dir(&selected).expect("restore the selected directory without members");
    });
    assert_success(None, original);
    edit_and_rebuild(&mut session, &trigger, CREATE_FILE, &sample, &|| {
        fs::write(&sample, "# New sample").expect("repopulate the selection");
    });
    let last_good = assert_success(Some("# New sample"), original);

    dispatch_edit(&session, &trigger, REMOVE_FILE, &download, &|| {
        fs::remove_file(&download).expect("remove the exact selection");
    });
    let (mut session, trigger) = restore(&download, missing_download, &last_good, &|| {
        fs::write(&download, restored).expect("restore the exact selection");
    });
    let last_good = assert_success(Some("# New sample"), restored);

    edit_and_rebuild(&mut session, &trigger, MODIFY, &marker, &|| {
        fs::write(&marker, "value = 1\n").expect("invalidate the resource marker");
    });
    assert_failure(
        &[(
            "MOTH-CONFIG-0001",
            "examples/@resources.moth:1:",
            "accepts only whitespace",
        )],
        &last_good,
    );
    edit_and_rebuild(&mut session, &trigger, MODIFY, &marker, &|| {
        fs::write(&marker, "-- Share raw documents\n").expect("repair the resource marker");
    });
    let last_good = assert_success(Some("# New sample"), restored);

    edit_and_rebuild(&mut session, &trigger, CREATE_FILE, &module, &|| {
        fs::write(&module, "").expect("pair the resource root with a semantic root");
    });
    assert_failure(
        &[(
            "MOTH-RULE-0063",
            "blog/@entry.moth:1:",
            "names protected source",
        )],
        &last_good,
    );
    edit_and_rebuild(&mut session, &trigger, REMOVE_FILE, &module, &|| {
        fs::remove_file(&module).expect("restore resource-only ownership");
    });
    let last_good = assert_success(Some("# New sample"), restored);

    // The raw files stay present. Removing only the marker revokes the sibling's lookup.
    edit_and_rebuild(&mut session, &trigger, REMOVE_FILE, &marker, &|| {
        fs::remove_file(&marker).expect("revoke shared access");
    });
    assert_failure(&[missing_directory], &last_good);
    edit_and_rebuild(&mut session, &trigger, CREATE_FILE, &marker, &|| {
        fs::write(&marker, "").expect("restore shared access");
    });
    assert_success(Some("# New sample"), restored);
}

/// Dev project config that retains one module error before discovery stops.
const MODULE_LIMIT_CONFIG_SOURCE: &str =
    "[in project_name:diagnostic_stop]\n[in max_errors_per_module, 1]\n";

/// Two independent ordinary bodies whose unknown names end discovery after the first error.
const TWO_FAILING_BODIES_SOURCE: &str = "\
first {  -> I32:
    return missing_one
}

second {  -> I32:
    return missing_two
}
";

/// The same two bodies repaired, plus a page, so a later cycle can publish a successful build.
const REPAIRED_BODIES_SOURCE: &str = "\
first {  -> I32:
    return 1
}

second {  -> I32:
    return 2
}

[:<main>repaired</main>]
";

#[test]
fn real_module_allowance_stop_reaches_browser_error_page_and_clears_after_repair() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("create real stop project");
    let root = temp.path();
    let source = root.to_path_buf();
    fs::create_dir_all(&source).expect("create source directory");
    fs::write(root.join("@config.moth"), MODULE_LIMIT_CONFIG_SOURCE).expect("write config");
    fs::write(source.join("@entry.moth"), TWO_FAILING_BODIES_SOURCE).expect("write failing page");

    let state = Arc::new(DevServerState::new(root.join("dev")));
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );

    let stopped = run_single_build_cycle(&state, &executor, root, &[]);
    assert!(
        !stopped.build_ok,
        "the real worker must report the module allowance stop as a failed build"
    );
    assert_eq!(
        stopped.discovery_stops,
        DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE,
        "the real worker must retain the module allowance stop"
    );
    let served_error_page = get_page(&state);
    let stop_line = DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE
        .stop_line()
        .expect("module allowance must provide a stop line");
    let failed_error_html = {
        let build = state.build_state.lock().expect("build state");
        assert!(!build.last_build_ok);
        assert_eq!(
            build
                .last_build_messages_summary
                .matches(&stop_line)
                .count(),
            1,
            "the terminal summary must explain the stop exactly once"
        );
        build
            .last_error_html
            .clone()
            .expect("a diagnosed build must publish an error page")
    };
    assert_eq!(
        served_error_page.matches(&stop_line).count(),
        1,
        "the served error page must explain the stop exactly once"
    );
    assert_eq!(
        failed_error_html.matches(&stop_line).count(),
        1,
        "the stored browser error page must explain the stop exactly once"
    );

    fs::write(source.join("@entry.moth"), REPAIRED_BODIES_SOURCE).expect("write repaired page");
    let repaired = run_single_build_cycle(&state, &executor, root, &[]);
    assert!(repaired.build_ok, "the repaired page must build");
    let build = state.build_state.lock().expect("build state");
    assert!(build.last_build_ok);
    assert!(
        build.last_error_html.is_none(),
        "a successful rebuild must clear the stale error page"
    );
    assert_eq!(
        build
            .last_build_messages_summary
            .matches(&stop_line)
            .count(),
        0,
        "a complete build must not retain an earlier stop explanation"
    );
    drop(build);
    let repaired_page = get_page(&state);
    assert!(
        repaired_page.contains("repaired"),
        "the served page must come from the repaired build"
    );
    assert_eq!(
        repaired_page.matches(&stop_line).count(),
        0,
        "a successful build must not retain the stop explanation"
    );
}

/// A blog-only site launches its blog, and each HTML output gets the client that suits its kind.
#[test]
fn generated_outputs_are_served_by_kind_across_failure_and_recovery() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let project = tempfile::tempdir().expect("project directory");
    let root = project.path();
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().expect("fixture parent")).expect("fixture directory");
        fs::write(path, text).expect("fixture file");
    };
    let entry = |body: &str| {
        format!(
            "@builder/web/site Route\n\nio.line(\"started\")\n[:{body}]\n[in routes:\n    \
             [Route::Page(path = \"hello\", body = \"generated page\")]\n    \
             [Route::File(path = \"embed.html\", content = \"<head></head>raw\")]\n    \
             [Route::File(path = \"feed.xml\", content = \"<feed/>\")]\n]\n"
        )
    };
    write(
        "@config.moth",
        "[in project_name:blog_only]\n[in origin:/site]\n",
    );
    write("blog/@entry.moth", &entry("[@::hello]"));
    let state = Arc::new(DevServerState::new(root.join("_dev")));
    let executor = ProjectBuildExecutor::new(
        || BuilderSelection::new(HtmlProjectBuilder::new()),
        BuildConfigInputSet::new(),
    );
    let get = |path: &str| {
        String::from_utf8(request_bytes(
            Arc::clone(&state),
            &format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        ))
        .expect("response is UTF-8")
    };
    let reports = "globalThis.__moth_record_entry_failure";
    let reloads = "new EventSource(";

    let first = run_single_build_cycle(&state, &executor, root, &[]);
    assert!(first.build_ok);
    // An unmanaged neighbour is served after the next build, but it is no entry.
    write("_dev/notes.html", "<head></head>unmanaged");
    let second = run_single_build_cycle(&state, &executor, root, &[]);
    assert!(second.build_ok);

    let assert_served = |version: u64| {
        assert_eq!(
            state
                .build_state
                .lock()
                .expect("build state")
                .entry_page_rel,
            Some(PathBuf::from("blog/index.html"))
        );
        // The root has no page, but a reader waiting there is told where the site starts.
        let root = get("/site/");
        assert!(root.starts_with("HTTP/1.1 404 "));
        assert!(root.contains("/site/blog/") && root.contains("EventSource"));
        let page = get("/site/blog/");
        assert!(page.contains("/site/blog/hello/") && page.contains(reports));
        for (path, text) in [
            ("/site/blog/hello/", "generated page"),
            ("/site/notes.html", "unmanaged"),
        ] {
            let page = get(path);
            assert!(page.contains(text), "{path}");
            assert!(page.contains(reloads) && !page.contains(reports), "{path}");
        }
        assert!(get("/site/blog/embed.html").ends_with("\r\n\r\n<head></head>raw"));
        let feed = get("/site/blog/feed.xml");
        assert!(feed.contains("Content-Type: application/xml") && feed.ends_with("<feed/>"));
        for (entry, status) in [
            ("blog/hello/index.html", "409"),
            ("blog/embed.html", "409"),
            ("notes.html", "409"),
            ("blog/index.html", "204"),
        ] {
            let response = post_error_of(&state, version, "/site", entry);
            assert!(
                response.starts_with(&format!("HTTP/1.1 {status} ")),
                "{entry}: {response}"
            );
        }
    };
    assert_served(second.version);

    write("blog/@entry.moth", &entry("[@::missing]"));
    assert!(!run_single_build_cycle(&state, &executor, root, &[]).build_ok);
    for path in ["/site/", "/site/blog/", "/site/blog/hello/"] {
        let response = get(path);
        assert!(response.starts_with("HTTP/1.1 200 "), "{path}");
        assert!(response.contains("MOTH-RULE-0095"), "{path}");
    }
    assert!(get("/site/blog/embed.html").ends_with("\r\n\r\n<head></head>raw"));

    write("blog/@entry.moth", &entry("[@::hello]"));
    let repaired = run_single_build_cycle(&state, &executor, root, &[]);
    assert!(repaired.build_ok);
    assert_served(repaired.version);
}
