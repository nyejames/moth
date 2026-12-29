//! Build execution and watch-triggered rebuild coordination for the dev server.
//!
//! This module delegates compilation and artifact writing to the core build APIs, then translates
//! build outcomes into dev-server state updates and SSE reload broadcasts.

use crate::build_system::BuildProfile;
use crate::build_system::build::{self, BuildResult, BuilderSelection, FileKind};
use crate::build_system::create_project_modules::resource_inputs::FileLookupRecorder;
use crate::build_system::output::{
    OutputPlan, OutputWriteSummary, SingleFileOutputPlan, WriteMode, WriteOptions,
    is_publication_path, write_project_outputs,
};
use crate::build_system::path_validation::check_if_valid_path;
use crate::command_timing_scope;
use crate::compiler_frontend::Flag;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_errors::{
    CompilationOutcome, CompilationResult, InfrastructureErrors, InfrastructureFailure,
};
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet;
use crate::compiler_frontend::compiler_messages::display_messages::print_diagnostic_reports;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, DiagnosticDiscoveryStops, DiagnosticSeverity, PreparedFailure,
};
use crate::projects::dev_server::error_page::{
    format_compiler_messages, render_compiler_bug_page, render_compiler_error_page,
};
use crate::projects::dev_server::sse;
use crate::projects::dev_server::state::{DevServerState, ServedArtifactSnapshot};
use crate::projects::dev_server::static_files::{
    content_type_for_path, is_html_content_type, validated_html_entries,
};
use crate::projects::dev_server::watch;
use crate::projects::routing::{HtmlSiteConfig, parse_html_site_config};
#[cfg(feature = "detailed_timers")]
use crate::timing_scope;
use saying::say;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct BuildCycleReport {
    pub version: u64,
    pub build_ok: bool,
    pub build_duration: Duration,
    pub clients_notified: usize,
    pub watch_scope: Option<watch::WatchScope>,
    pub discovery_stops: DiagnosticDiscoveryStops,
    pub success_messages: Option<DiagnosticReportSet>,
    pub output_warnings: Vec<String>,
    /// Drained timing observations for this cycle, rendered by the caller
    /// after its own status line.
    #[cfg(feature = "timers")]
    pub timing_snapshot: Option<crate::timing::BenchmarkObservationSnapshot>,
}

/// The host hands each cycle a fully owned request; the factory uses it to create one fresh worker.
pub(crate) struct DevBuildRequest {
    entry_file: PathBuf,
    flags: Vec<Flag>,
    build_config_inputs: BuildConfigInputSet,
    output_root: PathBuf,
    write_mode: WriteMode,
}

pub(crate) trait DevBuildExecutor: Clone + Send + Sync + 'static {
    fn build_config_inputs(&self) -> &BuildConfigInputSet;
    fn create_worker(&self, request: DevBuildRequest) -> Box<dyn DevBuildWorker>;
}

pub(crate) trait DevBuildWorker {
    fn request(&self) -> &DevBuildRequest;
    fn build(&mut self) -> DevBuildCompilation;
    fn write_outputs(
        &mut self,
        build_result: &mut BuildResult,
    ) -> Result<OutputWriteSummary, PreparedFailure>;
}

pub(crate) struct DevBuildCompilation {
    compiled: CompilationResult<BuildResult>,
    discovery_stops: DiagnosticDiscoveryStops,
    /// Captured before semantic compilation mutates the bootstrap config.
    watch_scope: Option<watch::WatchScope>,
}

/// Immutable builder factory and common build inputs shared across dev cycles.
pub(crate) struct ProjectBuildExecutor {
    builder_factory: Arc<dyn Fn() -> BuilderSelection + Send + Sync>,
    build_config_inputs: Arc<BuildConfigInputSet>,
}

impl Clone for ProjectBuildExecutor {
    fn clone(&self) -> Self {
        Self {
            builder_factory: Arc::clone(&self.builder_factory),
            build_config_inputs: Arc::clone(&self.build_config_inputs),
        }
    }
}

impl ProjectBuildExecutor {
    pub(crate) fn new(
        builder_factory: impl Fn() -> BuilderSelection + Send + Sync + 'static,
        build_config_inputs: BuildConfigInputSet,
    ) -> Self {
        Self {
            builder_factory: Arc::new(builder_factory),
            build_config_inputs: Arc::new(build_config_inputs),
        }
    }
}

impl DevBuildExecutor for ProjectBuildExecutor {
    fn build_config_inputs(&self) -> &BuildConfigInputSet {
        &self.build_config_inputs
    }

    fn create_worker(&self, request: DevBuildRequest) -> Box<dyn DevBuildWorker> {
        Box::new(ProjectBuildWorker {
            builder: (self.builder_factory)(),
            request,
        })
    }
}

struct ProjectBuildWorker {
    builder: BuilderSelection,
    request: DevBuildRequest,
}

impl DevBuildWorker for ProjectBuildWorker {
    fn request(&self) -> &DevBuildRequest {
        &self.request
    }

    fn build(&mut self) -> DevBuildCompilation {
        let Some(entry_path) = self.request.entry_file.to_str() else {
            let errors = InfrastructureErrors::from(InfrastructureFailure::filesystem(
                CompilerStage::DevelopmentServer,
                &self.request.entry_file,
                "Dev server entry path contains invalid UTF-8 and cannot be compiled.",
            ));
            return DevBuildCompilation {
                compiled: Err(errors),
                discovery_stops: DiagnosticDiscoveryStops::NONE,
                watch_scope: None,
            };
        };

        let backend = self.builder.backend.as_ref();
        let build_profile = BuildProfile::from_flags(&self.request.flags);
        let mut watch_scope = None;
        let bootstrap = check_if_valid_path(entry_path)
            .map_err(|error| build::BootstrapFailure::Infrastructure(error.into()))
            .and_then(|path| {
                build::bootstrap_project_build(
                    backend,
                    path,
                    &self.request.build_config_inputs,
                    Some(&mut |config, outputs| {
                        let output_root = match (outputs, build_profile) {
                            (Some(settings), BuildProfile::Dev) => &settings.dev.resolved_path,
                            (Some(settings), BuildProfile::Release) => {
                                &settings.release.resolved_path
                            }
                            (None, _) => &self.request.output_root,
                        };
                        watch_scope = Some(watch::WatchScope::derive(
                            &config.entry_dir,
                            Some(config),
                            output_root,
                        ));
                    }),
                )
            });
        let mut bootstrap = match bootstrap {
            Ok(bootstrap) => bootstrap,
            Err(failure) => {
                return DevBuildCompilation {
                    compiled: failure
                        .into_diagnostic_reports()
                        .map(CompilationOutcome::Diagnosed),
                    discovery_stops: DiagnosticDiscoveryStops::NONE,
                    watch_scope,
                };
            }
        };

        let lookups = FileLookupRecorder::default();
        bootstrap.config.file_lookups = Some(lookups.clone());
        let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
        let compiled = build::compile_bootstrapped_project(
            backend,
            bootstrap,
            build_profile,
            &self.request.flags,
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {});
        if let Some(scope) = &mut watch_scope {
            scope.lookups = watch::WatchedLookups::resolve(lookups.take());
        }
        DevBuildCompilation {
            compiled,
            discovery_stops,
            watch_scope,
        }
    }

    fn write_outputs(
        &mut self,
        build_result: &mut BuildResult,
    ) -> Result<OutputWriteSummary, PreparedFailure> {
        crate::timed_stage!(crate::timing::TimingMetric::BuildOutputTotal, {
            let output_plan = if let Some(plan) = build_result.directory_output_plan.as_ref() {
                OutputPlan::Directory(plan.clone())
            } else {
                let project_root = self
                    .request
                    .entry_file
                    .parent()
                    .expect("absolute dev entry path must have a parent")
                    .to_path_buf();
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
        })
    }
}

enum BuildOutcomeKind {
    Success {
        entry_pages: Vec<PathBuf>,
        generated_html: HashSet<PathBuf>,
        html_site_config: HtmlSiteConfig,
        success_messages: Option<DiagnosticReportSet>,
        output_warnings: Vec<String>,
    },
    Failure(CompilationResult<()>),
    CompilerBug(Option<String>),
}

struct BuildOutcome {
    kind: BuildOutcomeKind,
    watch_scope: Option<watch::WatchScope>,
    output_dir: Option<PathBuf>,
    discovery_stops: DiagnosticDiscoveryStops,
}

fn finish_build_failure(
    build_result: BuildResult,
    failure: PreparedFailure,
) -> CompilationResult<()> {
    match build_result.finish_output(Err(failure))? {
        CompilationOutcome::Diagnosed(reports) => Ok(CompilationOutcome::Diagnosed(reports)),
        CompilationOutcome::Success { value, .. } => {
            drop(value);
            crate::compiler_bug!(
                CompilerStage::DevelopmentServer,
                "a failed dev-server output step unexpectedly finalized a successful build"
            )
        }
    }
}

fn run_dev_build_worker(mut worker: Box<dyn DevBuildWorker>) -> BuildOutcome {
    let compilation = worker.build();
    let outcome = build_once(worker.as_mut(), compilation);
    drop(worker);
    outcome
}

fn build_once(worker: &mut dyn DevBuildWorker, compilation: DevBuildCompilation) -> BuildOutcome {
    let DevBuildCompilation {
        compiled,
        discovery_stops,
        mut watch_scope,
    } = compilation;
    let build_result = match compiled {
        Err(errors) => {
            return failed_build_outcome(Err(errors), discovery_stops, watch_scope);
        }
        Ok(CompilationOutcome::Diagnosed(reports)) => {
            return failed_build_outcome(
                Ok(CompilationOutcome::Diagnosed(reports)),
                discovery_stops,
                watch_scope,
            );
        }
        Ok(CompilationOutcome::Success { value, .. }) => value,
    };

    let mut build_result = build_result;
    let output_summary = match worker.write_outputs(&mut build_result) {
        Ok(summary) => summary,
        Err(failure) => {
            return failed_build_outcome(
                finish_build_failure(build_result, failure),
                discovery_stops,
                watch_scope,
            );
        }
    };
    let output_warnings = output_summary.into_warning_messages();
    let output_dir = build_result
        .directory_output_plan
        .as_ref()
        .map(|plan| canonical_output_dir(&plan.output_root))
        .unwrap_or_else(|| canonical_output_dir(&worker.request().output_root));
    if let Some(scope) = &mut watch_scope {
        // The writer can create a previously absent output root. Dispatch then uses the same
        // physical spelling as serving, including a canonicalised parent alias.
        scope.output_dir.clone_from(&output_dir);
    }

    let html_site_config_result = {
        let mut diagnostic_strings =
            DiagnosticStringBuilder::new(build_result.warning_accumulator.string_table_mut());
        parse_html_site_config(&build_result.config, &mut diagnostic_strings)
            .map_err(|error| error.into_prepared_failure(diagnostic_strings.strings()))
    };
    let html_site_config = match html_site_config_result {
        Ok(config) => config,
        Err(failure) => {
            return failed_build_outcome(
                finish_build_failure(build_result, failure),
                discovery_stops,
                watch_scope,
            );
        }
    };

    if build_result.project.entry_pages.is_empty() {
        let error = InfrastructureFailure::internal(
            CompilerStage::DevelopmentServer,
            "Build completed, but the project builder did not declare a dev entry page.",
        );
        return failed_build_outcome(
            finish_build_failure(build_result, PreparedFailure::Infrastructure(error.into())),
            discovery_stops,
            watch_scope,
        );
    }
    let entry_pages = std::mem::take(&mut build_result.project.entry_pages);
    // The HTML builder writes its own pages as text, so only a generated file has raw bytes here.
    let generated_html = build_result
        .project
        .output_files
        .iter()
        .filter(|output| matches!(output.file_kind(), FileKind::Bytes(_)))
        .map(|output| output.relative_output_path())
        .filter(|path| is_html_content_type(content_type_for_path(path)))
        .map(Path::to_path_buf)
        .collect();

    let warnings = match build_result.finish_output(Ok(())) {
        Ok(CompilationOutcome::Success { value, warnings }) => {
            drop(value);
            warnings
        }
        Ok(CompilationOutcome::Diagnosed(reports)) => {
            return failed_build_outcome(
                Ok(CompilationOutcome::Diagnosed(reports)),
                discovery_stops,
                watch_scope,
            );
        }
        Err(errors) => {
            return failed_build_outcome(Err(errors), discovery_stops, watch_scope);
        }
    };

    BuildOutcome {
        kind: BuildOutcomeKind::Success {
            entry_pages,
            generated_html,
            html_site_config,
            success_messages: warnings,
            output_warnings,
        },
        watch_scope,
        output_dir: Some(output_dir),
        discovery_stops,
    }
}

fn format_warning_titles(reports: &DiagnosticReportSet) -> String {
    reports
        .iter_severity(DiagnosticSeverity::Warning)
        .map(|(_, view)| view.descriptor().title.to_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn run_single_build_cycle<E: DevBuildExecutor>(
    state: &Arc<DevServerState>,
    executor: &E,
    entry_file: &Path,
    flags: &[Flag],
) -> BuildCycleReport {
    command_timing_scope!(timing_session, crate::timing::TimingCommandKind::Dev);
    #[cfg(feature = "detailed_timers")]
    timing_scope!(
        timing_guard_command_dev_cycle,
        crate::timing::TimingMetric::CommandDevCycle
    );
    let start = Instant::now();

    let (outcome, report_entry_file) = match resolve_absolute_path(entry_file) {
        Ok(absolute_entry_file) => {
            let report_entry_file = absolute_entry_file.clone();
            let output_root = {
                let build_state = state
                    .build_state
                    .lock()
                    .expect("dev-server host bug: build-state lock poisoned before build request");
                build_state.output_dir.clone()
            };
            let outcome = match resolve_absolute_path(&output_root) {
                Ok(output_root) => {
                    let factory = executor.clone();
                    let request = DevBuildRequest {
                        entry_file: absolute_entry_file,
                        flags: flags.to_vec(),
                        build_config_inputs: executor.build_config_inputs().clone(),
                        output_root,
                        write_mode: WriteMode::SkipUnchanged,
                    };
                    // The wrapper is safe because it captures only owned request/factory values;
                    // the fresh worker and all its mutable build state are dropped on unwind
                    // before host state is published.
                    match catch_unwind(AssertUnwindSafe(move || {
                        let worker = factory.create_worker(request);
                        run_dev_build_worker(worker)
                    })) {
                        Ok(outcome) => outcome,
                        Err(payload) => {
                            let report = crate::render_compiler_bug_payload(payload.as_ref());
                            if let Some(report) = &report {
                                say!(Bold Yellow report);
                            }
                            BuildOutcome {
                                kind: BuildOutcomeKind::CompilerBug(report),
                                watch_scope: None,
                                output_dir: None,
                                discovery_stops: DiagnosticDiscoveryStops::NONE,
                            }
                        }
                    }
                }
                Err(errors) => {
                    failed_build_outcome(Err(errors), DiagnosticDiscoveryStops::NONE, None)
                }
            };
            (outcome, Some(report_entry_file))
        }
        Err(errors) => (
            failed_build_outcome(Err(errors), DiagnosticDiscoveryStops::NONE, None),
            None,
        ),
    };
    let report_entry_file = report_entry_file.as_deref().unwrap_or(entry_file);
    let report = publish_build_outcome(state, outcome, start, report_entry_file);
    #[cfg(feature = "detailed_timers")]
    drop(timing_guard_command_dev_cycle);
    #[cfg(feature = "timers")]
    let report = {
        let mut report = report;
        report.timing_snapshot = Some(timing_session.finish());
        report
    };
    report
}

fn publish_build_outcome(
    state: &Arc<DevServerState>,
    mut outcome: BuildOutcome,
    start: Instant,
    entry_file: &Path,
) -> BuildCycleReport {
    let served_artifacts = if matches!(&outcome.kind, BuildOutcomeKind::Success { .. }) {
        match outcome.output_dir.as_deref() {
            Some(output_dir) => match capture_served_artifacts(output_dir) {
                Ok(artifacts) => Some(artifacts),
                Err(failure) => {
                    outcome.kind = BuildOutcomeKind::Failure(Err(failure.into()));
                    outcome.output_dir = None;
                    None
                }
            },
            None => {
                outcome.kind = BuildOutcomeKind::Failure(Err(InfrastructureFailure::internal(
                    CompilerStage::DevelopmentServer,
                    "Successful dev build did not provide an output root to capture.",
                )
                .into()));
                None
            }
        }
    } else {
        None
    };
    let served_html_entries = match (&outcome.kind, &served_artifacts, &outcome.output_dir) {
        (BuildOutcomeKind::Success { entry_pages, .. }, Some(artifacts), Some(output_root)) => {
            Some(validated_html_entries(output_root, artifacts, entry_pages))
        }
        _ => None,
    };

    let build_duration =
        crate::capture_command_duration!(crate::timing::TimingMetric::CommandDevBuildWrite, start,);
    let project_root = dev_server_project_root(entry_file);
    // The initial build publishes before the watch loop starts. The single watch loop owns every
    // later publication. Read the version and origin now to render outside the host lock, then
    // reacquire it to publish the outcome and its metadata together.
    let (version, origin) = {
        let build_state = state
            .build_state
            .lock()
            .expect("dev-server host bug: build-state lock poisoned");
        (
            build_state.last_build_version.saturating_add(1),
            build_state.html_site_config.origin.clone(),
        )
    };
    let discovery_stops = outcome.discovery_stops;

    let (
        build_ok,
        diagnostics_summary,
        success_messages,
        output_warnings,
        success_metadata,
        error_html,
    ) = match outcome.kind {
        BuildOutcomeKind::Success {
            entry_pages,
            generated_html,
            html_site_config,
            success_messages,
            output_warnings,
        } => {
            let warnings_summary = success_messages
                .as_ref()
                .map(format_warning_titles)
                .unwrap_or_default();
            let output_warnings_summary = output_warnings.join("\n");
            let diagnostics_summary = match (
                warnings_summary.is_empty(),
                output_warnings_summary.is_empty(),
            ) {
                (true, true) => String::from("Build succeeded."),
                (false, true) => format!("Build succeeded with warnings:\n{warnings_summary}"),
                (true, false) => {
                    format!("Build succeeded with warnings:\n{output_warnings_summary}")
                }
                (false, false) => format!(
                    "Build succeeded with warnings:\n{warnings_summary}\n{output_warnings_summary}"
                ),
            };
            (
                true,
                diagnostics_summary,
                success_messages,
                output_warnings,
                Some((entry_pages, generated_html, html_site_config)),
                None,
            )
        }
        BuildOutcomeKind::Failure(failure) => {
            let mut diagnostics_summary = format_compiler_messages(&failure);
            if let Some(stop_line) = discovery_stops.stop_line() {
                diagnostics_summary.push('\n');
                diagnostics_summary.push_str(&stop_line);
            }
            let error_html = render_compiler_error_page(
                &failure,
                &project_root,
                &origin,
                version,
                discovery_stops,
            );
            (
                false,
                diagnostics_summary,
                None,
                Vec::new(),
                None,
                Some(error_html),
            )
        }
        BuildOutcomeKind::CompilerBug(report) => {
            let details = report.map_or_else(
                || {
                    String::from(
                        "Compiler bug in the dev build worker. The worker was discarded; watching remains active.",
                    )
                },
                |report| format!("Compiler bug:\n{report}"),
            );
            let error_html = render_compiler_bug_page(&details, &origin, version);
            (false, details, None, Vec::new(), None, Some(error_html))
        }
    };

    let watch_scope = outcome.watch_scope;
    let output_dir = outcome.output_dir;
    let mut build_state = state
        .build_state
        .lock()
        .expect("dev-server host bug: build-state lock poisoned");
    build_state.last_build_version = version;
    build_state.last_build_ok = build_ok;
    build_state.last_build_messages_summary = diagnostics_summary;
    if build_ok {
        build_state.last_error_html = None;
        if let Some((entry_pages, generated_html, html_site_config)) = success_metadata {
            build_state.entry_page_rel = entry_pages.into_iter().next();
            build_state.served_generated_html = Arc::new(generated_html);
            build_state.html_site_config = html_site_config;
        }
        if let Some(output_dir) = output_dir {
            build_state.output_dir = output_dir;
        }
        build_state.served_artifacts =
            served_artifacts.expect("successful dev build must have a captured artifact snapshot");
        build_state.served_html_entries = served_html_entries
            .expect("successful dev build must have validated HTML entries for its snapshot");
        build_state.served_artifacts_version = version;
    } else {
        // Failure publication keeps the last successful output root, metadata, and artifact snapshot.
        build_state.last_error_html = error_html;
    }
    drop(build_state);

    let clients_notified = sse::broadcast_generation(state);
    BuildCycleReport {
        version,
        build_ok,
        build_duration,
        clients_notified,
        watch_scope,
        discovery_stops,
        success_messages,
        output_warnings,
        #[cfg(feature = "timers")]
        timing_snapshot: None,
    }
}

/// Bound consecutive rebuilds when watch revisions keep advancing during builds.
/// A build that modifies watched files can otherwise keep scheduling follow-up builds.
const MAX_CONSECUTIVE_REBUILDS: usize = 5;

pub fn run_builds_until_stable<E: DevBuildExecutor>(
    state: &Arc<DevServerState>,
    executor: &E,
    entry_file: &Path,
    flags: &[Flag],
    watch_session: &mut watch::WatchSession,
) -> u64 {
    let mut build_count = 0usize;
    loop {
        let build_start_revision = watch_session.begin_build();

        let report = run_single_build_cycle(state, executor, entry_file, flags);

        build_count += 1;

        if report.build_ok {
            say!(
                "Dev build ",
                Blue "#", report.version,
                Reset " done in ",
                Green report.build_duration.as_millis(), " ms ",
                Reset "- Broadcast to ",
                Blue report.clients_notified,
                Reset " clients."
            );
            if let Some(messages) = report.success_messages {
                print_diagnostic_reports(&messages);
            }
            for warning in report.output_warnings {
                say!(Yellow warning);
            }
        } else {
            say!(
                "Dev build #",
                Yellow report.version,
                Yellow " failed. Reload broadcast to ",
                Yellow report.clients_notified,
                Yellow " clients."
            );
            if let Some(stop_line) = report.discovery_stops.stop_line() {
                say!(Yellow stop_line);
            }
        }
        #[cfg(feature = "timers")]
        if let Some(snapshot) = &report.timing_snapshot {
            crate::timing::render_command_timing_summary(
                snapshot,
                crate::timing::TimingCommandKind::Dev,
                report.build_ok,
            );
        }

        let observed_revision = watch_session.current_revision();
        let changed_during_build = observed_revision != build_start_revision;
        // A newly visible tree or a newly selected file might have changed before this scope applied.
        // Reconcile under the new scope without waiting for another filesystem event.
        let needs_reconciliation = watch_session.finish_build(report.watch_scope);
        if !needs_reconciliation && !changed_during_build {
            return build_start_revision;
        }

        if build_count >= MAX_CONSECUTIVE_REBUILDS {
            say!(
                Yellow "Dev server reached ",
                Yellow MAX_CONSECUTIVE_REBUILDS,
                Yellow " consecutive rebuilds without stabilising — pausing rebuild loop. ",
                Yellow "This usually means the build is modifying watched source files."
            );
            if needs_reconciliation {
                // Reconciliation may have replaced the session and reset its revision.
                let consumed = watch_session.current_revision();
                watch_session.queue_reconciliation();
                return consumed;
            }

            // Stop successful builds that keep rewriting their own inputs. A failed
            // build may have missed its repair; leave that edit for the debounced wait.
            return if report.build_ok {
                observed_revision
            } else {
                build_start_revision
            };
        }
    }
}

/// Run the first build under a watcher that was registered before the build read anything.
///
/// A change since registration leaves an unseen revision, so [`run_watch_build_loop`] rebuilds
/// at once instead of serving the stale result until the next edit.
pub(crate) fn run_initial_build<E: DevBuildExecutor>(
    state: &Arc<DevServerState>,
    executor: &E,
    entry_file: &Path,
    flags: &[Flag],
    watch_session: &mut watch::WatchSession,
) -> BuildCycleReport {
    watch_session.begin_build();
    let mut report = run_single_build_cycle(state, executor, entry_file, flags);
    if watch_session.finish_build(report.watch_scope.take()) {
        watch_session.queue_reconciliation();
    }
    report
}

pub fn run_watch_build_loop<E: DevBuildExecutor>(
    state: Arc<DevServerState>,
    executor: E,
    entry_file: PathBuf,
    flags: Vec<Flag>,
    mut watch_session: watch::WatchSession,
) {
    let mut last_seen_revision = 0;

    loop {
        match watch_session.wait_for_stable_change(last_seen_revision) {
            Ok(_) => {}
            Err(error) => {
                say!(
                    Yellow "Dev server watch warning: failed while waiting for file changes: ",
                    Yellow error.to_string()
                );
                return;
            }
        }
        last_seen_revision =
            run_builds_until_stable(&state, &executor, &entry_file, &flags, &mut watch_session);
    }
}

fn failed_build_outcome(
    failure: CompilationResult<()>,
    discovery_stops: DiagnosticDiscoveryStops,
    watch_scope: Option<watch::WatchScope>,
) -> BuildOutcome {
    BuildOutcome {
        kind: BuildOutcomeKind::Failure(failure),
        watch_scope,
        output_dir: None,
        discovery_stops,
    }
}

fn resolve_absolute_path(path: &Path) -> Result<PathBuf, InfrastructureErrors> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }

    std::env::current_dir()
        .map(|current_directory| current_directory.join(path))
        .map_err(|error| {
            InfrastructureFailure::filesystem(
                CompilerStage::DevelopmentServer,
                path,
                format!("Failed to resolve an absolute dev-server path: {error}"),
            )
            .into()
        })
}

fn canonical_output_dir(output_dir: &Path) -> PathBuf {
    output_dir
        .canonicalize()
        .unwrap_or_else(|_| output_dir.to_path_buf())
}

fn dev_server_project_root(entry_file: &Path) -> PathBuf {
    if entry_file.is_dir() {
        return entry_file.to_path_buf();
    }

    match entry_file.parent() {
        Some(parent) => parent.to_path_buf(),
        None => PathBuf::from("."),
    }
}

/// Capture one immutable generation of output bytes for HTTP serving.
///
/// Entries are published under output-relative keys only when they resolve inside `output_root`.
/// Private publication paths are never served, even if a later build serves an enclosing root.
pub(crate) fn capture_served_artifacts(
    output_root: &Path,
) -> Result<ServedArtifactSnapshot, InfrastructureFailure> {
    #[cfg(test)]
    {
        use crate::build_system::output::probe::{Step, before};
        before(Step::Capture, output_root)
            .map_err(|error| artifact_snapshot_failure(output_root, error.to_string()))?;
    }
    let root = output_root
        .canonicalize()
        .map_err(|error| artifact_snapshot_failure(output_root, error.to_string()))?;
    if is_publication_path(output_root) || is_publication_path(&root) {
        return Ok(Arc::new(HashMap::new()));
    }
    let mut directories = vec![(root.clone(), PathBuf::new(), HashSet::new())];
    let mut artifacts = HashMap::new();

    while let Some((directory, relative_directory, mut ancestors)) = directories.pop() {
        let canonical_directory = directory
            .canonicalize()
            .map_err(|error| artifact_snapshot_failure(&directory, error.to_string()))?;
        // A directory symlink can point outside the output root. Traversing it would publish
        // foreign bytes under output-relative keys the server can resolve, so omit the subtree.
        if !canonical_directory.starts_with(&root) || is_publication_path(&canonical_directory) {
            continue;
        }

        let entries = fs::read_dir(&canonical_directory)
            .map_err(|error| artifact_snapshot_failure(&directory, error.to_string()))?;
        // A canonical directory is visited at most once per path, so a symlink cycle cannot
        // republish its subtree forever.
        if !ancestors.insert(canonical_directory) {
            continue;
        }
        for entry in entries {
            let entry =
                entry.map_err(|error| artifact_snapshot_failure(&directory, error.to_string()))?;
            let name = entry.file_name();
            if is_publication_path(Path::new(&name)) {
                continue;
            }
            let path = entry.path();
            let relative_path = relative_directory.join(name);
            let file_type = entry
                .file_type()
                .map_err(|error| artifact_snapshot_failure(&path, error.to_string()))?;

            // Symlinks are captured through their canonical target. A target outside the output
            // root is not build output, even when an output symlink exposes it.
            if file_type.is_symlink() {
                let canonical_target = match path.canonicalize() {
                    Ok(target) => target,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::NotFound
                            || symlink_target_containment_unverifiable(&error) =>
                    {
                        continue;
                    }
                    Err(error) => {
                        return Err(artifact_snapshot_failure(&path, error.to_string()));
                    }
                };
                if !canonical_target.starts_with(&root) || is_publication_path(&canonical_target) {
                    continue;
                }
                let target_metadata = match fs::metadata(&canonical_target) {
                    Ok(metadata) => metadata,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => {
                        return Err(artifact_snapshot_failure(&path, error.to_string()));
                    }
                };
                if target_metadata.is_dir() {
                    directories.push((canonical_target, relative_path, ancestors.clone()));
                    continue;
                }
                if !target_metadata.is_file() {
                    continue;
                }
                let bytes = fs::read(&canonical_target)
                    .map_err(|error| artifact_snapshot_failure(&path, error.to_string()))?;
                artifacts.insert(relative_path, Arc::new(bytes));
                continue;
            }

            if file_type.is_dir() {
                directories.push((path, relative_path, ancestors.clone()));
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let bytes = fs::read(&path)
                .map_err(|error| artifact_snapshot_failure(&path, error.to_string()))?;
            artifacts.insert(relative_path, Arc::new(bytes));
        }
    }

    Ok(Arc::new(artifacts))
}

/// `ERROR_INVALID_FUNCTION` from canonicalisation on a volume the Windows Mount Manager does not
/// manage, such as an OSFMount volume. Rust reports this instead of a typed `ErrorKind`; see
/// <https://github.com/rust-lang/rust/issues/79449>.
#[cfg(windows)]
const WINDOWS_ERROR_INVALID_FUNCTION: i32 = 1;

/// Whether a symlink-target canonicalisation failure leaves containment unverified.
///
/// Windows can refuse to open a target for canonicalisation, for example a readable SMB file,
/// with an access or sharing error even though the artefact itself is readable. Such an alias
/// cannot be proven to stay inside the output root, so it is omitted rather than failing a
/// successful build. Broken links are already skipped by `NotFound`, while symlink loops stay
/// capture failures because they never resolve to a verifiable target.
fn symlink_target_containment_unverifiable(error: &std::io::Error) -> bool {
    if matches!(
        error.kind(),
        std::io::ErrorKind::PermissionDenied
            | std::io::ErrorKind::NotConnected
            | std::io::ErrorKind::StaleNetworkFileHandle
            | std::io::ErrorKind::ResourceBusy
    ) {
        return true;
    }

    #[cfg(windows)]
    if error.raw_os_error() == Some(WINDOWS_ERROR_INVALID_FUNCTION) {
        return true;
    }

    false
}

fn artifact_snapshot_failure(path: &Path, detail: String) -> InfrastructureFailure {
    InfrastructureFailure::filesystem(
        CompilerStage::DevelopmentServer,
        path,
        format!("Failed to capture dev-server artifact snapshot: {detail}"),
    )
}

/// Constructs a host-operation failure.
pub fn dev_server_error(path: &Path, msg: impl Into<String>) -> InfrastructureFailure {
    InfrastructureFailure::development_server(path, msg.into())
}

#[cfg(test)]
#[path = "tests/build_loop_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/watch_rebuild_tests.rs"]
mod watch_rebuild_tests;
