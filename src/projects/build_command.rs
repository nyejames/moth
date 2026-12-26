//! Build command service for project tools.
//!
//! WHAT: runs the selected builder, plans and writes outputs, and publishes a completed report
//!       with the captured command duration and diagnostic counts.
//! WHY: build pipeline ownership stays in the compiler/build crate while the CLI supplies only
//!      terminal presentation at the report boundary.

use crate::build_system::build::{
    BuildResult, BuilderSelection, PublishedBuildOutput, build_project, publish_build_outputs,
};
use crate::build_system::output::{OutputPlan, SingleFileOutputPlan};
use crate::capture_command_duration;
use crate::command_timing_scope;
use crate::compiler_frontend::Flag;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_errors::{
    CompilationOutcome, CompilationResult, InfrastructureFailure,
};
use crate::compiler_frontend::compiler_messages::{CompilerStage, DiagnosticDiscoveryStops};
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::finish_command_timing;
use crate::projects::{ProjectCommandCompletion, ProjectCommandStatus, ProjectDiagnosticCounts};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// One completed build command, ready for caller-owned terminal presentation.
pub struct BuildCommandReport {
    pub duration: Duration,
    pub discovery_stops: DiagnosticDiscoveryStops,
    pub outcome: CompilationResult<BuildCommandSuccess>,
}

pub struct BuildCommandSuccess {
    pub output_file_count: usize,
    pub output_warnings: Vec<String>,
}

impl BuildCommandReport {
    fn completion(outcome: &CompilationResult<BuildCommandSuccess>) -> ProjectCommandCompletion {
        match outcome {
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
}

fn write_build_outputs_with_plan(
    build_result: BuildResult,
    output_plan_builder: impl FnOnce(&mut BuildResult) -> Result<OutputPlan, InfrastructureFailure>,
) -> CompilationResult<BuildCommandSuccess> {
    let publication = publish_build_outputs(build_result, output_plan_builder)?;

    Ok(match publication {
        PublishedBuildOutput::Written { outputs, warnings } => CompilationOutcome::Success {
            value: BuildCommandSuccess {
                output_file_count: outputs.written_paths.len(),
                output_warnings: outputs.output_warnings,
            },
            warnings,
        },
        PublishedBuildOutput::Failed { reports, .. }
        | PublishedBuildOutput::FinalisationFailed { reports } => {
            CompilationOutcome::Diagnosed(reports)
        }
    })
}

/// Execute, classify and write one build before presenting its outcome to the caller.
///
/// The presentation callback runs after the single command duration is captured and before the
/// timing session is finished. This preserves the established order while keeping all build
/// orchestration and output ownership on the compiler side of the CLI boundary.
/// The caller resolves `entry_path` and the single-file `output_root` before invoking the service, so output
/// planning does not consult process-global current-directory state. Directory builds retain their
/// validated project output plan.
pub fn run_build_command(
    builder_selection: &BuilderSelection,
    entry_path: &str,
    flags: &[Flag],
    build_config_inputs: &BuildConfigInputSet,
    output_root: &Path,
    present: impl FnOnce(BuildCommandReport),
) -> ProjectCommandCompletion {
    run_build_command_with_output_plan(
        builder_selection,
        entry_path,
        flags,
        build_config_inputs,
        |build_result| create_build_output_plan(build_result, output_root),
        present,
    )
}

fn run_build_command_with_output_plan(
    builder_selection: &BuilderSelection,
    entry_path: &str,
    flags: &[Flag],
    build_config_inputs: &BuildConfigInputSet,
    output_plan_builder: impl FnOnce(&mut BuildResult) -> Result<OutputPlan, InfrastructureFailure>,
    present: impl FnOnce(BuildCommandReport),
) -> ProjectCommandCompletion {
    command_timing_scope!(timing_session, crate::timing::TimingCommandKind::Build);
    let started = Instant::now();
    let (outcome, discovery_stops) = build_command_outcome(
        builder_selection,
        entry_path,
        flags,
        build_config_inputs,
        output_plan_builder,
    );
    let completion = BuildCommandReport::completion(&outcome);
    let duration =
        capture_command_duration!(crate::timing::TimingMetric::CommandBuildTotal, started,);
    let report = BuildCommandReport {
        duration,
        discovery_stops,
        outcome,
    };

    present(report);

    finish_command_timing!(
        timing_session,
        matches!(completion.status, ProjectCommandStatus::Success)
    );
    completion
}

fn build_command_outcome(
    builder_selection: &BuilderSelection,
    entry_path: &str,
    flags: &[Flag],
    build_config_inputs: &BuildConfigInputSet,
    output_plan_builder: impl FnOnce(&mut BuildResult) -> Result<OutputPlan, InfrastructureFailure>,
) -> (
    CompilationResult<BuildCommandSuccess>,
    DiagnosticDiscoveryStops,
) {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let build_result = match build_project(
        builder_selection.backend.as_ref(),
        entry_path,
        flags,
        build_config_inputs,
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {})
    {
        Ok(CompilationOutcome::Success { value, .. }) => value,
        Ok(CompilationOutcome::Diagnosed(reports)) => {
            return (Ok(CompilationOutcome::Diagnosed(reports)), discovery_stops);
        }
        Err(errors) => return (Err(errors), discovery_stops),
    };
    (
        write_build_outputs_with_plan(build_result, output_plan_builder),
        discovery_stops,
    )
}

fn create_build_output_plan(
    build_result: &mut BuildResult,
    output_root: &Path,
) -> Result<OutputPlan, InfrastructureFailure> {
    if let Some(plan) = build_result.directory_output_plan.as_ref() {
        return Ok(OutputPlan::Directory(plan.clone()));
    }

    let project_root = single_file_project_entry_dir(&build_result.config.entry_dir)?;

    Ok(OutputPlan::SingleFile(SingleFileOutputPlan {
        output_root: output_root.to_path_buf(),
        project_root: Some(project_root),
        owner: build_result.output_owner.clone(),
    }))
}

fn single_file_project_entry_dir(entry_path: &Path) -> Result<PathBuf, InfrastructureFailure> {
    let Some(parent) = entry_path.parent() else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            format!(
                "Could not resolve containing directory for single-file build entry '{}'",
                portable_path_text(entry_path)
            ),
        ));
    };

    if parent.as_os_str().is_empty() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            format!(
                "Could not resolve containing directory for single-file build entry '{}': its path must be absolute",
                portable_path_text(entry_path)
            ),
        ));
    }

    // The directory can disappear or become unreadable after source validation, so this is host
    // filesystem state rather than a compiler invariant. The OS error names the exact cause.
    let problem = match std::fs::metadata(parent) {
        Ok(metadata) if metadata.is_dir() => return Ok(parent.to_path_buf()),
        Ok(_) => String::from("it is not a directory"),
        Err(error) => error.to_string(),
    };
    Err(InfrastructureFailure::filesystem(
        CompilerStage::ProjectBuildAssembly,
        parent,
        format!(
            "Could not use containing directory '{}' for single-file build entry '{}': {problem}",
            portable_path_text(parent),
            portable_path_text(entry_path)
        ),
    ))
}

#[cfg(test)]
#[path = "tests/build_command_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/generated_site_tests.rs"]
mod generated_site_tests;
