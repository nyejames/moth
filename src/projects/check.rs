//! Frontend-only `check` command orchestration.
//!
//! WHAT: compiles input through Stage 0 + frontend validation (including borrow checking), then
//! checks the outputs every build would plan, without running backend lowering or writing output
//! artifacts.
//! WHY: users and tooling need a fast diagnostic pass that validates source correctness while
//! remaining backend-agnostic.

use crate::build_system::build::{
    BackendBuilder, BackendInvocationFailure, BuildBootstrap, BuilderSelection,
    ProjectAssemblyError, ProjectCompilation, bootstrap_project_build, finalize_backend_failure,
    finalize_project_assembly_failure, finish_successful_project_warnings,
    validate_frontend_facade_boundaries,
};
use crate::build_system::create_project_modules::compiled_boundary::ProjectFrontendCompilation;
use crate::build_system::create_project_modules::{
    FrontendCompilationMode, compile_project_frontend_with_inputs,
};
use crate::build_system::path_validation::{check_if_valid_path, normalize_entry_path};
use crate::capture_command_duration;
use crate::command_timing_scope;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_errors::{CompilationOutcome, CompilationResult};
use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::finish_command_timing;
use crate::projects::settings::Config;
use crate::projects::{ProjectCommandCompletion, ProjectCommandStatus, ProjectDiagnosticCounts};
use std::time::{Duration, Instant};

struct CheckOutcome {
    messages: CompilationResult<()>,
    discovery_stops: DiagnosticDiscoveryStops,
}

/// One completed frontend-only check, ready for caller-owned terminal presentation.
pub struct CheckCommandReport {
    pub duration: Duration,
    pub status: ProjectCommandStatus,
    pub error_count: usize,
    pub warning_count: usize,
    pub discovery_stops: DiagnosticDiscoveryStops,
    pub messages: CompilationResult<()>,
}

/// Execute one frontend-only check before presenting its result to the caller.
///
/// The presentation callback runs after the single command duration is captured and before the
/// timing session is finished. This leaves terse and ordinary terminal rendering with the CLI.
pub fn run_check_command(
    path: &str,
    build_config_inputs: &BuildConfigInputSet,
    builder_selection: &BuilderSelection,
    present: impl FnOnce(CheckCommandReport),
) -> ProjectCommandCompletion {
    command_timing_scope!(timing_session, crate::timing::TimingCommandKind::Check);
    let start = Instant::now();
    let outcome = execute_check(path, build_config_inputs, builder_selection);
    let completion = check_completion(&outcome);
    let (error_count, warning_count) = diagnostic_counts(&outcome.messages);

    // Classification is decided inside `execute_check`, so the captured boundary includes it.
    let duration =
        capture_command_duration!(crate::timing::TimingMetric::CommandCheckTotal, start,);
    let report = CheckCommandReport {
        duration,
        status: completion.status,
        error_count,
        warning_count,
        discovery_stops: outcome.discovery_stops,
        messages: outcome.messages,
    };

    present(report);

    finish_command_timing!(
        timing_session,
        matches!(completion.status, ProjectCommandStatus::Success)
    );
    completion
}

/// Test-only boundary seam for proving check work, capture and rendering order.
///
/// WHAT: classifies a completed check outcome, records a scripted command
///       duration, hands the classified outcome to an injected renderer, then
///       renders it.
/// WHY:  focused tests need an exact duration and an observation point after
///       capture without introducing a general clock abstraction into
///       production.
#[cfg(all(test, feature = "timers"))]
fn run_check_for_tests(
    outcome: CheckOutcome,
    duration: Duration,
    renderer: impl FnOnce(&CheckCommandReport),
) -> ProjectCommandCompletion {
    let completion = check_completion(&outcome);
    let (error_count, warning_count) = diagnostic_counts(&outcome.messages);
    crate::timing::record_command_total_timing(
        crate::timing::TimingMetric::CommandCheckTotal,
        duration,
    );
    let report = CheckCommandReport {
        duration,
        status: completion.status,
        error_count,
        warning_count,
        discovery_stops: outcome.discovery_stops,
        messages: outcome.messages,
    };
    renderer(&report);
    completion
}

fn diagnostic_counts(messages: &CompilationResult<()>) -> (usize, usize) {
    match messages {
        Ok(CompilationOutcome::Success { warnings, .. }) => (
            0,
            warnings
                .as_ref()
                .map_or(0, |reports| reports.counts().warnings as usize),
        ),
        Ok(CompilationOutcome::Diagnosed(reports)) => {
            let counts = ProjectDiagnosticCounts::from_reports(reports);
            (counts.errors, counts.warnings)
        }
        Err(_) => (1, 0),
    }
}

fn check_completion(outcome: &CheckOutcome) -> ProjectCommandCompletion {
    match &outcome.messages {
        Ok(CompilationOutcome::Success { warnings, .. }) => ProjectCommandCompletion {
            status: ProjectCommandStatus::Success,
            diagnostic_counts: Some(ProjectDiagnosticCounts {
                errors: 0,
                warnings: warnings
                    .as_ref()
                    .map_or(0, |reports| reports.counts().warnings as usize),
            }),
        },
        Ok(CompilationOutcome::Diagnosed(reports)) => ProjectCommandCompletion {
            status: ProjectCommandStatus::Failure,
            diagnostic_counts: Some(ProjectDiagnosticCounts::from_reports(reports)),
        },
        Err(_) => ProjectCommandCompletion {
            status: ProjectCommandStatus::Failure,
            diagnostic_counts: None,
        },
    }
}

fn execute_check(
    path: &str,
    build_config_inputs: &BuildConfigInputSet,
    builder_selection: &BuilderSelection,
) -> CheckOutcome {
    let (messages, discovery_stops) =
        execute_check_messages(path, build_config_inputs, builder_selection);
    CheckOutcome {
        messages,
        discovery_stops,
    }
}

fn execute_check_messages(
    path: &str,
    build_config_inputs: &BuildConfigInputSet,
    builder_selection: &BuilderSelection,
) -> (CompilationResult<()>, DiagnosticDiscoveryStops) {
    execute_check_messages_with_warning_owner(
        path,
        build_config_inputs,
        builder_selection,
        BoundaryAccumulator::with_root_string_table,
    )
}

fn execute_check_messages_with_warning_owner(
    path: &str,
    build_config_inputs: &BuildConfigInputSet,
    builder_selection: &BuilderSelection,
    create_warning_owner: impl FnOnce(
        crate::compiler_frontend::symbols::string_interning::StringTable,
    ) -> BoundaryAccumulator,
) -> (CompilationResult<()>, DiagnosticDiscoveryStops) {
    let backend = builder_selection.backend.as_ref();
    check_with_backend(
        normalize_entry_path(path),
        build_config_inputs,
        backend,
        create_warning_owner,
        |frontend, config, strings| {
            // A site needs the same assembly a build makes. Without one to plan,
            // proving the facades is enough and avoids assembling unused entries.
            let site = backend
                .site_check()
                .filter(|_| !frontend.project.structure.entry_modules().is_empty());
            if let Some(check) = site {
                let compilation = ProjectCompilation::from_frontend(frontend)?;
                Ok(
                    check(&compilation, config, strings)
                        .map_err(BackendInvocationFailure::Prepared),
                )
            } else {
                validate_frontend_facade_boundaries(&frontend)?;
                Ok(Ok(()))
            }
        },
    )
    .unwrap_or_else(|never| match never {})
}

/// Share discovery, check-only consumers and warning finalisation with borrowed SDK
/// builders. Only the client knows whether validation needs an assembled project.
pub(crate) fn check_with_backend<E>(
    path: &str,
    build_config_inputs: &BuildConfigInputSet,
    backend: &dyn BackendBuilder<Error = E>,
    create_warning_owner: impl FnOnce(
        crate::compiler_frontend::symbols::string_interning::StringTable,
    ) -> BoundaryAccumulator,
    validate: impl FnOnce(
        ProjectFrontendCompilation,
        &Config,
        &mut DiagnosticStringBuilder<'_>,
    ) -> Result<Result<(), BackendInvocationFailure<E>>, ProjectAssemblyError>,
) -> Result<(CompilationResult<()>, DiagnosticDiscoveryStops), E> {
    let valid_path = match check_if_valid_path(path) {
        Ok(path) => path,
        Err(error) => return Ok((Err(error.into()), DiagnosticDiscoveryStops::NONE)),
    };
    let bootstrap = match bootstrap_project_build(backend, valid_path, build_config_inputs, None) {
        Ok(bootstrap) => bootstrap,
        Err(failure) => {
            return Ok((
                failure
                    .into_diagnostic_reports()
                    .map(CompilationOutcome::Diagnosed),
                DiagnosticDiscoveryStops::NONE,
            ));
        }
    };
    let BuildBootstrap {
        mut config,
        style_directives,
        string_table,
        mut frontend_surface,
        validated_directory_output_settings,
        mut project_source_builder,
        selected_packages,
        build_config_inputs,
    } = bootstrap;
    let mut project_source_files = None;
    let mut warning_owner = create_warning_owner(string_table);
    let frontend_outcome = match compile_project_frontend_with_inputs(
        &mut config,
        validated_directory_output_settings.as_ref(),
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
        &mut project_source_files,
        &mut project_source_builder,
        selected_packages,
        &build_config_inputs,
        FrontendCompilationMode::Check,
    ) {
        Ok(outcome) => outcome,
        Err(errors) => return Ok((Err(errors), warning_owner.discovery_stops())),
    };
    let discovery_stops = warning_owner.discovery_stops();
    let messages = match frontend_outcome {
        CompilationOutcome::Diagnosed(reports) => Ok(CompilationOutcome::Diagnosed(reports)),
        CompilationOutcome::Success { value, .. } => {
            let project_source_database = value
                .project_source_database
                .clone()
                .or(project_source_files.take());
            let validation = validate(
                value,
                &config,
                &mut DiagnosticStringBuilder::new(warning_owner.string_table_mut()),
            );
            match validation {
                Err(error) => {
                    finalize_project_assembly_failure(error, warning_owner, project_source_database)
                        .map(CompilationOutcome::Diagnosed)
                }
                Ok(Err(BackendInvocationFailure::Builder(error))) => {
                    warning_owner.discard_successful_warnings();
                    return Err(error);
                }
                Ok(Err(BackendInvocationFailure::Prepared(failure))) => {
                    finalize_backend_failure(failure, warning_owner, project_source_database)
                        .map(CompilationOutcome::Diagnosed)
                }
                Ok(Ok(())) => finish_successful_project_warnings(
                    &mut warning_owner,
                    project_source_database,
                    (),
                ),
            }
        }
    };
    Ok((messages, discovery_stops))
}

#[cfg(test)]
fn execute_check_messages_with_record_limit(
    path: &str,
    build_config_inputs: &BuildConfigInputSet,
    builder_selection: &BuilderSelection,
    records: usize,
) -> (CompilationResult<()>, DiagnosticDiscoveryStops) {
    execute_check_messages_with_warning_owner(
        path,
        build_config_inputs,
        builder_selection,
        |string_table| {
            let mut warning_owner = BoundaryAccumulator::with_root_string_table(string_table);
            warning_owner.set_record_limit_for_test(records);
            warning_owner
        },
    )
}

#[cfg(test)]
#[path = "tests/check_tests.rs"]
mod tests;
