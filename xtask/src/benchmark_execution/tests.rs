use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tempfile::TempDir;

use crate::bench_types::BenchmarkGroup;

use super::{
    BenchmarkExecutionContext, BenchmarkFailureKind, average_case_observations, execute_case,
    preflight_cases, process_failure, validate_total_duration,
};
use crate::bench_types::{BenchmarkCaseObservations, BenchmarkMetric};
use crate::benchmark_manifest::{
    BenchmarkCase, BenchmarkEntryKind, BenchmarkExpectation, BenchmarkFingerprintMode,
    BenchmarkManifest, BenchmarkRunner, BenchmarkWorkload, CliBenchmarkCommand,
    FrontendBenchmarkProfile,
};
use crate::benchmark_status::BenchmarkDiagnosticStatus;
use crate::benchmark_workspace::BenchmarkExecutionWorkspace;
use crate::process_runner::{ProcessRun, ProcessStatus};

static FRONTEND_EXECUTION_TEST_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn cli_execution_uses_declared_build_command_entry_and_ordered_args() {
    let fixture = CliFixture::new();
    let compiler = fixture.mock_path("declared_build");
    let absolute_entry = fixture.root().join("benchmarks/fixture.moth");
    create_expected_invocation_executable(
        &compiler,
        &[
            "build",
            &absolute_entry.display().to_string(),
            "--release",
            "--terse",
        ],
    );
    let manifest = fixture.manifest(
        vec![fixture.workload("benchmarks/fixture.moth")],
        vec![cli_case(
            "declared_build",
            0,
            CliBenchmarkCommand::Build,
            &["--release", "--terse"],
        )],
    );
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);

    let execution =
        execute_case(&context, &manifest.cases[0]).expect("declared build case should pass");

    assert_eq!(execution.case_id, "declared_build");
    assert_eq!(execution.workload_id, "fixture");
    assert!(matches!(
        execution.runner,
        BenchmarkRunner::Cli {
            command: CliBenchmarkCommand::Build,
            ..
        }
    ));
    assert!(execution.total_duration_ms.is_finite());
    assert!(execution.total_duration_ms > 0.0);
    assert_eq!(execution.benchmark_status.error_count, 0);
    assert_eq!(execution.benchmark_status.warning_count, 0);
}

#[test]
fn cli_execution_uses_declared_check_command() {
    let fixture = CliFixture::new();
    let compiler = fixture.mock_path("declared_check");
    let absolute_entry = fixture.root().join("benchmarks/fixture.moth");
    create_expected_invocation_executable(
        &compiler,
        &["check", &absolute_entry.display().to_string(), "--terse"],
    );
    let manifest = fixture.manifest(
        vec![fixture.workload("benchmarks/fixture.moth")],
        vec![cli_case(
            "declared_check",
            0,
            CliBenchmarkCommand::Check,
            &["--terse"],
        )],
    );
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);

    execute_case(&context, &manifest.cases[0]).expect("declared check case should pass");
}

#[test]
fn clean_cli_execution_rejects_warning_status() {
    let fixture = CliFixture::new();
    let compiler = fixture.mock_path("warning");
    create_output_executable(&compiler, "MOTH_BENCH status errors=0 warnings=2", "", 0);
    let manifest = fixture.single_cli_manifest();
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);

    let failure =
        execute_case(&context, &manifest.cases[0]).expect_err("warnings must fail clean preflight");

    assert!(matches!(
        &failure.details.kind,
        BenchmarkFailureKind::CleanExpectationWarnings {
            warning_count: 2,
            ..
        }
    ));
    assert_eq!(
        failure
            .details
            .evidence
            .benchmark_status
            .expect("status should be retained")
            .warning_count,
        2
    );
}

#[test]
fn warned_cli_expectation_requires_success_and_a_warning() {
    let fixture = CliFixture::new();
    let output = "MOTH_BENCH timing-schema 2\nMOTH_BENCH timing command.check.total=1ms\nMOTH_BENCH status errors=0 warnings=2";
    let compiler = fixture.mock_path("warned");
    create_output_executable(&compiler, output, "", 0);
    let mut manifest = fixture.single_cli_manifest();
    manifest.cases[0].expectation = BenchmarkExpectation::Warned;
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);

    let execution =
        execute_case(&context, &manifest.cases[0]).expect("warned case should accept warnings");
    assert_eq!(execution.benchmark_status.error_count, 0);
    assert_eq!(execution.benchmark_status.warning_count, 2);

    let compiler = fixture.mock_path("warned_errors");
    create_output_executable(
        &compiler,
        "MOTH_BENCH timing-schema 2\nMOTH_BENCH timing command.check.total=1ms\nMOTH_BENCH status errors=2 warnings=1",
        "",
        1,
    );
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);
    let failure =
        execute_case(&context, &manifest.cases[0]).expect_err("warned errors should fail");
    assert!(matches!(
        &failure.details.kind,
        BenchmarkFailureKind::WarnedExpectationErrors { error_count: 2 }
    ));

    let compiler = fixture.mock_path("warned_without_warning");
    create_output_executable(
        &compiler,
        "MOTH_BENCH timing-schema 2\nMOTH_BENCH timing command.check.total=1ms\nMOTH_BENCH status errors=0 warnings=0",
        "",
        0,
    );
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);
    let failure = execute_case(&context, &manifest.cases[0])
        .expect_err("warned without warnings should fail");
    assert!(matches!(
        &failure.details.kind,
        BenchmarkFailureKind::WarnedExpectationWarnings {
            warning_count: 0,
            ..
        }
    ));
}

#[test]
fn diagnosed_cli_expectation_accepts_user_errors_and_rejects_other_outcomes() {
    let fixture = CliFixture::new();
    let mut manifest = fixture.single_cli_manifest();
    manifest.cases[0].expectation = BenchmarkExpectation::Diagnosed;
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");

    let compiler = fixture.mock_path("diagnosed");
    create_output_executable(
        &compiler,
        "MOTH_BENCH timing-schema 2\nMOTH_BENCH timing command.check.total=1ms\nMOTH_BENCH status errors=2 warnings=0",
        "",
        1,
    );
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);
    let execution =
        execute_case(&context, &manifest.cases[0]).expect("diagnosed errors should be accepted");
    assert_eq!(execution.benchmark_status.error_count, 2);
    assert_eq!(execution.benchmark_status.warning_count, 0);

    let compiler = fixture.mock_path("diagnosed_clean");
    create_output_executable(
        &compiler,
        "MOTH_BENCH timing-schema 2\nMOTH_BENCH timing command.check.total=1ms\nMOTH_BENCH status errors=0 warnings=2",
        "",
        0,
    );
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);
    let failure =
        execute_case(&context, &manifest.cases[0]).expect_err("diagnosed clean output should fail");
    assert!(matches!(
        &failure.details.kind,
        BenchmarkFailureKind::DiagnosedExpectationNoErrors {
            warning_count: 2,
            ..
        }
    ));

    let compiler = fixture.mock_path("diagnosed_success");
    create_output_executable(
        &compiler,
        "MOTH_BENCH timing-schema 2\nMOTH_BENCH timing command.check.total=1ms\nMOTH_BENCH status errors=2 warnings=0",
        "",
        0,
    );
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);
    let failure = execute_case(&context, &manifest.cases[0])
        .expect_err("diagnosed successful process should fail");
    assert!(matches!(
        &failure.details.kind,
        BenchmarkFailureKind::DiagnosedExpectationSucceeded { error_count: 2 }
    ));
}

#[test]
fn successful_cli_process_rejects_reported_errors() {
    let fixture = CliFixture::new();
    let compiler = fixture.mock_path("errors");
    create_output_executable(&compiler, "MOTH_BENCH status errors=3 warnings=0", "", 0);
    let manifest = fixture.single_cli_manifest();
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);

    let failure =
        execute_case(&context, &manifest.cases[0]).expect_err("reported errors must fail closed");

    assert!(matches!(
        &failure.details.kind,
        BenchmarkFailureKind::CleanExpectationErrors { error_count: 3 }
    ));
}

#[test]
fn successful_cli_process_rejects_missing_malformed_and_duplicate_status() {
    let fixture = CliFixture::new();
    let manifest = fixture.single_cli_manifest();

    for (name, stdout) in [
        ("missing", "ordinary output"),
        (
            "malformed",
            "MOTH_BENCH status errors=0 warnings=0 trailing",
        ),
        (
            "duplicate",
            "MOTH_BENCH status errors=0 warnings=0\nMOTH_BENCH status errors=0 warnings=0",
        ),
    ] {
        let compiler = fixture.mock_path(name);
        create_output_executable(&compiler, stdout, "", 0);
        let workspace = BenchmarkExecutionWorkspace::create(fixture.root())
            .expect("workspace should be creatable");
        let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);

        let failure = execute_case(&context, &manifest.cases[0])
            .expect_err("invalid machine status must fail closed");

        assert!(
            matches!(
                &failure.details.kind,
                BenchmarkFailureKind::InvalidMachineStatus { .. }
            ),
            "{name} should be classified as invalid machine status"
        );
    }
}

#[test]
fn successful_cli_process_rejects_invalid_live_observations_with_bounded_evidence() {
    let fixture = CliFixture::new();
    let manifest = fixture.single_cli_manifest();

    for (name, observation_output) in [
        ("missing_total", "AST created in: 1ms"),
        (
            "malformed_timing",
            "MOTH_BENCH timing command.check.total=1",
        ),
        ("legacy_only", "AST created in: 1ms\nHIR generated in: 2ms"),
    ] {
        let compiler = fixture.mock_path(name);
        let stdout = format!("MOTH_BENCH status errors=0 warnings=0\n{observation_output}");
        create_output_executable(&compiler, &stdout, "", 0);
        let workspace = BenchmarkExecutionWorkspace::create(fixture.root())
            .expect("workspace should be creatable");
        let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);

        let failure = execute_case(&context, &manifest.cases[0])
            .expect_err("invalid live observations must fail closed");

        assert!(
            matches!(
                &failure.details.kind,
                BenchmarkFailureKind::ObservationInfrastructureFailure { .. }
            ),
            "{name} should use the observation failure lane"
        );
        assert!(
            failure
                .details
                .evidence
                .stdout
                .as_deref()
                .is_some_and(|evidence| normalize_newlines(evidence).contains(observation_output)),
            "{name} should retain bounded stdout evidence"
        );
    }
}

#[test]
fn nonzero_process_status_fails_even_when_machine_status_is_clean() {
    let fixture = CliFixture::new();
    let compiler = fixture.mock_path("nonzero");
    create_output_executable(
        &compiler,
        "MOTH_BENCH status errors=0 warnings=0",
        "compiler infrastructure failed",
        7,
    );
    let manifest = fixture.single_cli_manifest();
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);

    let failure =
        execute_case(&context, &manifest.cases[0]).expect_err("nonzero process must fail");

    assert!(matches!(
        &failure.details.kind,
        BenchmarkFailureKind::NonZeroProcessStatus
    ));
    assert_eq!(failure.details.evidence.exit_code, Some(7));
    assert_eq!(
        failure
            .details
            .evidence
            .benchmark_status
            .expect("clean status evidence should be retained")
            .error_count,
        0
    );
    assert_eq!(
        failure.details.evidence.stderr.as_deref(),
        Some("compiler infrastructure failed")
    );
}

#[test]
fn missing_compiler_binary_is_a_process_spawn_failure() {
    let fixture = CliFixture::new();
    let compiler = fixture.root().join("missing-compiler");
    let manifest = fixture.single_cli_manifest();
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);

    let failure =
        execute_case(&context, &manifest.cases[0]).expect_err("spawn failure must be retained");

    assert!(matches!(
        &failure.details.kind,
        BenchmarkFailureKind::ProcessSpawnFailure { .. }
    ));
}

#[test]
fn cli_and_frontend_total_durations_must_be_positive_and_finite() {
    let fixture = CliFixture::new();
    let compiler = fixture.root().join("unused-compiler");
    let manifest = fixture.manifest(
        vec![fixture.workload("benchmarks/fixture.moth")],
        vec![
            cli_case("fixture_check", 0, CliBenchmarkCommand::Check, &[]),
            frontend_case("fixture_frontend", 0),
        ],
    );
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);
    let status = BenchmarkDiagnosticStatus {
        error_count: 0,
        warning_count: 0,
    };

    for case in &manifest.cases {
        for duration_ms in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let failure = validate_total_duration(&context, case, duration_ms, None, status)
                .expect_err("invalid duration must fail");

            assert!(matches!(
                &failure.details.kind,
                BenchmarkFailureKind::InvalidTotalDuration { .. }
            ));
        }
    }
}

#[test]
fn inconsistent_measured_metric_sets_use_typed_observation_failure() {
    let fixture = CliFixture::new();
    let manifest = fixture.single_cli_manifest();
    let compiler = fixture.root().join("unused-compiler");
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);
    let observations = vec![
        BenchmarkCaseObservations {
            timing_schema_version: 2,
            stage_timings: vec![BenchmarkMetric {
                name: "command.check.total".to_owned(),
                value: 1.0,
            }],
            counters: Vec::new(),
        },
        BenchmarkCaseObservations {
            timing_schema_version: 2,
            stage_timings: vec![BenchmarkMetric {
                name: "frontend.ast.total".to_owned(),
                value: 1.0,
            }],
            counters: Vec::new(),
        },
    ];

    let failure = average_case_observations(&context, &manifest.cases[0], &observations)
        .expect_err("timing metric drift must fail through the typed lane");

    assert!(matches!(
        &failure.details.kind,
        BenchmarkFailureKind::ObservationInfrastructureFailure { .. }
    ));
    assert!(failure.to_string().contains("missing: command.check.total"));
    assert!(
        failure
            .to_string()
            .contains("additional: frontend.ast.total")
    );
}

#[test]
fn preflight_executes_every_case_once_and_aggregates_failures_in_manifest_order() {
    let fixture = CliFixture::new();
    let count_path = fixture.root().join("invocations.txt");
    let compiler = fixture.mock_path("aggregate");
    create_counting_failure_executable(&compiler, &count_path);
    let manifest = fixture.manifest(
        vec![
            fixture.workload("benchmarks/first.moth"),
            fixture.workload("benchmarks/second.moth"),
        ],
        vec![
            cli_case("first_case", 0, CliBenchmarkCommand::Check, &[]),
            cli_case("second_case", 1, CliBenchmarkCommand::Build, &[]),
        ],
    );
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &compiler, &workspace);

    let failures =
        preflight_cases(&context, &manifest.cases).expect_err("both cases should fail preflight");

    assert_eq!(failures.len(), 2);
    assert_eq!(failures[0].case_id, "first_case");
    assert_eq!(failures[1].case_id, "second_case");
    assert_eq!(
        normalize_newlines(&fs::read_to_string(count_path).expect("invocation log should exist")),
        "check\nbuild\n"
    );
}

// Subprocess capture is owned by `process_runner` tests. This test feeds a captured run straight
// into failure classification so evidence bounding never depends on spawning a script.
#[test]
fn failure_evidence_keeps_stdout_and_stderr_separate_and_bounded() {
    let fixture = CliFixture::new();
    let stdout = "o".repeat(2_500);
    let stderr = "e".repeat(2_500);
    let manifest = fixture.single_cli_manifest();
    let unused_compiler = fixture.root().join("unused-compiler");
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &unused_compiler, &workspace);
    let run = ProcessRun {
        duration_ms: 1.0,
        status: ProcessStatus {
            success: false,
            code: Some(1),
        },
        stdout: stdout.clone(),
        stderr: stderr.clone(),
    };

    let failure = process_failure(
        &context,
        &manifest.cases[0],
        BenchmarkFailureKind::NonZeroProcessStatus,
        &run,
        None,
    );
    let stdout_evidence = failure
        .details
        .evidence
        .stdout
        .as_deref()
        .expect("stdout evidence should exist");
    let stderr_evidence = failure
        .details
        .evidence
        .stderr
        .as_deref()
        .expect("stderr evidence should exist");
    let rendered = failure.to_string();

    assert!(stdout_evidence.len() < stdout.len());
    assert!(stderr_evidence.len() < stderr.len());
    assert!(stdout_evidence.ends_with("[output truncated]"));
    assert!(stderr_evidence.ends_with("[output truncated]"));
    assert!(rendered.contains("\n  stdout:\n"));
    assert!(rendered.contains("\n  stderr:\n"));
}

#[test]
fn frontend_execution_returns_the_common_success_shape() {
    let _guard = FRONTEND_EXECUTION_TEST_LOCK
        .lock()
        .expect("frontend execution test lock should not be poisoned");
    let fixture = CliFixture::new();
    fs::write(fixture.root().join("clean.moth"), "value = 42\n")
        .expect("clean fixture should be written");
    let manifest = fixture.manifest(
        vec![fixture.workload("clean.moth")],
        vec![frontend_case("clean_frontend", 0)],
    );
    let unused_compiler = fixture.root().join("unused-compiler");
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &unused_compiler, &workspace);

    let execution =
        execute_case(&context, &manifest.cases[0]).expect("clean frontend case should pass");

    assert_eq!(execution.case_id, "clean_frontend");
    assert_eq!(execution.workload_id, "clean");
    assert!(matches!(
        execution.runner,
        BenchmarkRunner::Frontend {
            profile: FrontendBenchmarkProfile::Dev
        }
    ));
    assert!(execution.total_duration_ms > 0.0);
    assert_eq!(execution.benchmark_status.error_count, 0);
    assert_eq!(execution.benchmark_status.warning_count, 0);
    assert!(
        execution
            .observations
            .stage_timings
            .iter()
            .all(|metric| metric.value.is_finite())
    );
}

#[test]
fn frontend_execution_uses_public_api_and_rejects_clean_warnings() {
    let _guard = FRONTEND_EXECUTION_TEST_LOCK
        .lock()
        .expect("frontend execution test lock should not be poisoned");
    let fixture = CliFixture::new();
    let warning_path = fixture.root().join("warning.moth");
    fs::write(
        &warning_path,
        "\
value ~= \"hello\"
result ~= \"unset\"

if value {
    case \"one\": ~result = \"one\"
    case \"one\": ~result = \"one\"
    case \"one\": ~result = \"one\"
    case \"one\": ~result = \"one\"
    else: ~result = \"other\"
}
",
    )
    .expect("warning fixture should be written");
    let manifest = fixture.manifest(
        vec![fixture.workload("warning.moth")],
        vec![frontend_case("warning_frontend", 0)],
    );
    let unused_compiler = fixture.root().join("unused-compiler");
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &unused_compiler, &workspace);

    let failure = execute_case(&context, &manifest.cases[0])
        .expect_err("frontend warnings must fail clean preflight");

    assert!(matches!(
        &failure.details.kind,
        BenchmarkFailureKind::CleanExpectationWarnings {
            warning_count: 3,
            ..
        }
    ));
    assert_eq!(
        failure
            .details
            .evidence
            .benchmark_status
            .expect("frontend warning status should be retained")
            .warning_count,
        3
    );
}

#[test]
fn frontend_compilation_failure_is_typed_and_bounded() {
    let _guard = FRONTEND_EXECUTION_TEST_LOCK
        .lock()
        .expect("frontend execution test lock should not be poisoned");
    let fixture = CliFixture::new();
    fs::write(fixture.root().join("invalid.moth"), "value =\n")
        .expect("invalid fixture should be written");
    let manifest = fixture.manifest(
        vec![fixture.workload("invalid.moth")],
        vec![frontend_case("invalid_frontend", 0)],
    );
    let unused_compiler = fixture.root().join("unused-compiler");
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &unused_compiler, &workspace);

    let failure = execute_case(&context, &manifest.cases[0])
        .expect_err("frontend compiler failure must fail preflight");

    assert!(matches!(
        &failure.details.kind,
        BenchmarkFailureKind::CleanExpectationErrors { error_count: 1 }
    ));
    assert_eq!(
        failure
            .details
            .evidence
            .benchmark_status
            .expect("frontend diagnostic status should be retained")
            .error_count,
        1
    );
}

#[test]
fn frontend_diagnosed_expectation_returns_common_success_shape() {
    let _guard = FRONTEND_EXECUTION_TEST_LOCK
        .lock()
        .expect("frontend execution test lock should not be poisoned");
    let fixture = CliFixture::new();
    fs::write(fixture.root().join("invalid.moth"), "value =\n")
        .expect("invalid fixture should be written");
    let mut manifest = fixture.manifest(
        vec![fixture.workload("invalid.moth")],
        vec![frontend_case("invalid_frontend", 0)],
    );
    manifest.cases[0].expectation = BenchmarkExpectation::Diagnosed;
    let unused_compiler = fixture.root().join("unused-compiler");
    let workspace =
        BenchmarkExecutionWorkspace::create(fixture.root()).expect("workspace should be creatable");
    let context = BenchmarkExecutionContext::new(&manifest, &unused_compiler, &workspace);

    let execution = execute_case(&context, &manifest.cases[0])
        .expect("diagnosed frontend case should retain timing evidence");

    assert_eq!(execution.case_id, "invalid_frontend");
    assert_eq!(execution.benchmark_status.error_count, 1);
    assert_eq!(execution.benchmark_status.warning_count, 0);
    assert!(execution.total_duration_ms > 0.0);
    assert!(
        !execution.observations.stage_timings.is_empty(),
        "diagnosed frontend case should retain stage observations"
    );
}

struct CliFixture {
    temp_dir: TempDir,
}

impl CliFixture {
    fn new() -> Self {
        Self {
            temp_dir: tempfile::tempdir().expect("temporary directory should exist"),
        }
    }

    fn root(&self) -> &Path {
        self.temp_dir.path()
    }

    fn mock_path(&self, name: &str) -> PathBuf {
        let path = self.root().join(name);

        #[cfg(windows)]
        let path = path.with_extension("bat");

        path
    }

    fn workload(&self, entry: &str) -> BenchmarkWorkload {
        BenchmarkWorkload {
            id: entry
                .rsplit('/')
                .next()
                .unwrap_or(entry)
                .trim_end_matches(".moth")
                .to_owned(),
            entry: PathBuf::from(entry),
            entry_kind: if entry.ends_with(".moth") {
                BenchmarkEntryKind::File
            } else {
                BenchmarkEntryKind::Directory
            },
            fingerprint_mode: BenchmarkFingerprintMode::FullTree,
            fingerprint_roots: vec![PathBuf::from(entry)],
            fingerprint_excludes: Vec::new(),
            generated_output_roots: Vec::new(),
        }
    }

    fn manifest(
        &self,
        workloads: Vec<BenchmarkWorkload>,
        cases: Vec<BenchmarkCase>,
    ) -> BenchmarkManifest {
        BenchmarkManifest {
            workloads,
            cases,
            scaling_series: Vec::new(),
            manifest_path: self.root().join("manifest.toml"),
            repository_root: self.root().to_path_buf(),
        }
    }

    fn single_cli_manifest(&self) -> BenchmarkManifest {
        self.manifest(
            vec![self.workload("benchmarks/fixture.moth")],
            vec![cli_case(
                "fixture_check",
                0,
                CliBenchmarkCommand::Check,
                &[],
            )],
        )
    }
}

fn cli_case(
    id: &str,
    workload_index: usize,
    command: CliBenchmarkCommand,
    args: &[&str],
) -> BenchmarkCase {
    BenchmarkCase {
        id: id.to_owned(),
        case_index: 0,
        workload_index,
        group_name: BenchmarkGroup::Core,
        quick: false,
        expectation: BenchmarkExpectation::Clean,
        runner: BenchmarkRunner::Cli {
            command,
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        },
    }
}

fn frontend_case(id: &str, workload_index: usize) -> BenchmarkCase {
    BenchmarkCase {
        id: id.to_owned(),
        case_index: 0,
        workload_index,
        group_name: BenchmarkGroup::Core,
        quick: false,
        expectation: BenchmarkExpectation::Clean,
        runner: BenchmarkRunner::Frontend {
            profile: FrontendBenchmarkProfile::Dev,
        },
    }
}

fn normalize_newlines(value: &str) -> String {
    value.replace("\r\n", "\n")
}

#[cfg(unix)]
fn create_expected_invocation_executable(path: &Path, expected_args: &[&str]) {
    use std::os::unix::fs::PermissionsExt;

    let checks = expected_args
        .iter()
        .enumerate()
        .map(|(index, expected)| {
            format!(
                "if [ \"${}\" != \"{}\" ]; then exit 9; fi",
                index + 1,
                expected
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let required_timing = match expected_args.first().copied() {
        Some("check") => "command.check.total",
        Some("build") => "command.build.total",
        command => panic!("unexpected mock benchmark command: {command:?}"),
    };
    let script = format!(
        "#!/bin/sh\n{checks}\nif [ \"$#\" -ne \"{}\" ]; then exit 9; fi\nprintf '%s\\n' 'MOTH_BENCH timing-schema 2' 'MOTH_BENCH timing {required_timing}=1ms' 'MOTH_BENCH status errors=0 warnings=0'\n",
        expected_args.len(),
    );

    fs::write(path, script).expect("mock executable should be written");
    let mut permissions = fs::metadata(path)
        .expect("mock metadata should exist")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("mock executable should be executable");
}

#[cfg(windows)]
fn create_expected_invocation_executable(path: &Path, expected_args: &[&str]) {
    let checks = expected_args
        .iter()
        .enumerate()
        .map(|(index, expected)| format!("if not \"%~{}\"==\"{}\" exit /b 9", index + 1, expected))
        .collect::<Vec<_>>()
        .join("\r\n");
    let required_timing = match expected_args.first().copied() {
        Some("check") => "command.check.total",
        Some("build") => "command.build.total",
        command => panic!("unexpected mock benchmark command: {command:?}"),
    };
    let script = format!(
        "@echo off\r\n{checks}\r\nif not \"%~{}\"==\"\" exit /b 9\r\necho MOTH_BENCH timing-schema 2\r\necho MOTH_BENCH timing {required_timing}=1ms\r\necho MOTH_BENCH status errors=0 warnings=0\r\n",
        expected_args.len() + 1,
    );

    fs::write(path, script).expect("mock executable should be written");
}

#[cfg(unix)]
fn create_output_executable(path: &Path, stdout: &str, stderr: &str, exit_code: i32) {
    use std::os::unix::fs::PermissionsExt;

    let script = format!(
        "#!/bin/sh\nprintf '%s' '{}'\nprintf '%s' '{}' >&2\nexit {exit_code}\n",
        shell_single_quote(stdout),
        shell_single_quote(stderr)
    );
    fs::write(path, script).expect("mock executable should be written");
    let mut permissions = fs::metadata(path)
        .expect("mock metadata should exist")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("mock executable should be executable");
}

#[cfg(windows)]
fn create_output_executable(path: &Path, stdout: &str, stderr: &str, exit_code: i32) {
    let stdout_commands = batch_output_commands(stdout, "");
    let stderr_commands = batch_output_commands(stderr, " 1>&2");
    let script = format!("@echo off\r\n{stdout_commands}{stderr_commands}exit /b {exit_code}\r\n");
    fs::write(path, script).expect("mock executable should be written");
}

#[cfg(windows)]
fn batch_output_commands(output: &str, redirect: &str) -> String {
    if output.is_empty() {
        return String::new();
    }

    let output_without_trailing_newline = output.strip_suffix('\n').unwrap_or(output);
    output_without_trailing_newline
        .split('\n')
        .map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            format!("echo({}{redirect}\r\n", escape_batch_line(line))
        })
        .collect::<Vec<_>>()
        .concat()
}

#[cfg(windows)]
fn escape_batch_line(line: &str) -> String {
    let mut escaped = String::with_capacity(line.len());
    for character in line.chars() {
        match character {
            '%' => escaped.push_str("%%"),
            '^' | '&' | '|' | '<' | '>' => {
                escaped.push('^');
                escaped.push(character);
            }
            _ => escaped.push(character),
        }
    }
    escaped
}

#[cfg(unix)]
fn create_counting_failure_executable(path: &Path, count_path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\nexit 1\n",
        shell_single_quote(&count_path.display().to_string())
    );
    fs::write(path, script).expect("mock executable should be written");
    let mut permissions = fs::metadata(path)
        .expect("mock metadata should exist")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("mock executable should be executable");
}

#[cfg(windows)]
fn create_counting_failure_executable(path: &Path, count_path: &Path) {
    let script = format!(
        "@echo off\r\necho %~1>>\"{}\"\r\nexit /b 1\r\n",
        count_path.display()
    );
    fs::write(path, script).expect("mock executable should be written");
}

#[cfg(unix)]
fn shell_single_quote(value: &str) -> String {
    value.replace('\'', "'\"'\"'")
}
