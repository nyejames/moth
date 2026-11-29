//! xtask - Benchmark orchestration tool for Moth compiler
//!
//! This crate provides build automation and benchmark tooling for the Moth
//! compiler project. It is a workspace member that runs benchmarks and generates
//! timing reports.
//!
//! # Usage
//!
//! ```text
//! cargo run --package xtask --bin xtask -- <mode> [options]
//! ```
//!
//! Modes:
//! - `bench`                - Run the full benchmark suite and update local/public summaries
//! - `bench-check`          - Run the full benchmark suite without writing benchmark history
//! - `bench-ci`             - Preflight all cases, then measure the quick subset read-only
//! - `bench-report`         - Print a local-only benchmark drilldown report
//! - `bench-frontend-check` - Run the focused frontend benchmark suite without writing history
//! - `bench-frontend`       - Run the focused frontend benchmark suite and record
//! - `bench-validate`       - Preflight every benchmark case without measurements
//! - `bench-profile`        - Run Samply-backed profiling on benchmark cases
//! - `stress`               - Repeat the unit and integration suites across thread counts
//! - `feature-matrix`       - Run every curated feature lane and report the outcome table
//! - `feature-lane-check`   - Check feature-lane coverage and write the coverage report
//! - `source-audit`         - Apply the broad-source architecture bans and write their report
//! - `first-party-deps`     - Check first-party package roots for third-party runtime dependencies
//! - `honesty-audit`        - Classify the test-honesty findings and write the canonical inventory
//! - `span-census`          - Measure LocalSpan bit-split candidates over the corpus
//! - `cache-maintain`       - Prune old timing reports and report the target size budget
//! - `release-check`        - Validate the pinned ObVer release identity
//! - `release-tag`          - Tag and push the checked revision after release validation

mod architecture_boundary;
mod bench;
mod bench_ci;
mod bench_history;
mod bench_observations;
mod bench_report;
mod bench_scaling;
mod bench_summary;
mod bench_system;
mod bench_time;
mod bench_types;
mod bench_validate;
mod benchmark_execution;
mod benchmark_fingerprint;
mod benchmark_manifest;
mod benchmark_repository;
mod benchmark_run;
mod benchmark_status;
mod benchmark_suite;
mod benchmark_workspace;
mod cache;
mod command_line;
mod compiler_binary;
mod feature_matrix;
mod first_party_deps;
mod frontend_bench;
mod honesty_audit;
mod mode;
mod process_runner;
mod profile;
mod release;
mod report_file;
mod rust_scanner;
mod source_audit;
mod source_tree;
mod span_census;
mod stress;
#[cfg(test)]
mod test_fs;
mod timers_erasure_check;

use bench::run_benchmarks;
use bench_ci::run_bench_ci;
use bench_report::run_benchmark_report;
use bench_types::{BenchmarkRecording, BenchmarkRunPolicy, BenchmarkSelection};
use bench_validate::validate_all_benchmarks;
use feature_matrix::{run_feature_lane_check, run_feature_matrix};
use first_party_deps::run_first_party_deps;
use frontend_bench::{run_data_layout_benchmarks, run_frontend_benchmarks};
use honesty_audit::run_honesty_audit;
use mode::{BenchmarkMode, ModeParseResult, TOP_LEVEL_USAGE};
use release::{run_release_check, run_release_tag};
use source_audit::run_source_audit;
use span_census::run_span_census_command;
use std::env;
use std::process;
use stress::run_stress_matrix;
use timers_erasure_check::run_timers_erasure_check;

fn main() {
    let args: Vec<String> = env::args().collect();

    // The binary name is args[0]; mode and options follow.
    if args.len() < 2 {
        print_usage();
        process::exit(1);
    }

    // parse_args receives everything after the binary name.
    let mode = match BenchmarkMode::parse_args(&args[1..]) {
        ModeParseResult::Mode(mode) => mode,
        ModeParseResult::ProfileHelp(help) => {
            println!("{}", help);
            process::exit(0);
        }
        ModeParseResult::Error(error) => {
            eprintln!("Error: {}", error);
            eprintln!();
            print_usage();
            process::exit(1);
        }
    };

    match mode {
        BenchmarkMode::Bench => {
            exit_with_result(full_run_policy(BenchmarkRecording::Record).and_then(run_benchmarks));
        }
        BenchmarkMode::BenchCheck => {
            exit_with_result(
                full_run_policy(BenchmarkRecording::ReadOnly).and_then(run_benchmarks),
            );
        }
        BenchmarkMode::BenchCi => {
            exit_with_result(run_bench_ci());
        }
        BenchmarkMode::BenchReport => {
            exit_with_result(run_benchmark_report());
        }
        BenchmarkMode::BenchFrontendCheck => {
            exit_with_result(
                full_run_policy(BenchmarkRecording::ReadOnly).and_then(run_frontend_benchmarks),
            );
        }
        BenchmarkMode::BenchFrontend => {
            exit_with_result(
                full_run_policy(BenchmarkRecording::Record).and_then(run_frontend_benchmarks),
            );
        }
        BenchmarkMode::BenchDataLayoutCheck => {
            exit_with_result(
                full_run_policy(BenchmarkRecording::ReadOnly).and_then(run_data_layout_benchmarks),
            );
        }
        BenchmarkMode::BenchDataLayout => {
            exit_with_result(
                full_run_policy(BenchmarkRecording::Record).and_then(run_data_layout_benchmarks),
            );
        }
        BenchmarkMode::BenchProfile(options) => {
            exit_with_result(profile::run_profile_benchmarks(options));
        }
        BenchmarkMode::BenchValidate => {
            exit_with_result(validate_all_benchmarks());
        }
        BenchmarkMode::BenchScaling => {
            exit_with_result(bench_scaling::run_scaling_benchmarks());
        }
        BenchmarkMode::CacheMaintain => {
            exit_with_result(cache::run_cache_maintenance());
        }
        BenchmarkMode::ReleaseCheck(target) => {
            exit_with_result(run_release_check(target));
        }
        BenchmarkMode::ReleaseTag(revision) => {
            exit_with_result(run_release_tag(&revision));
        }
        BenchmarkMode::Stress { repeats } => {
            exit_with_result(run_stress_matrix(repeats));
        }
        BenchmarkMode::TimersErasureCheck => {
            exit_with_result(run_timers_erasure_check());
        }
        BenchmarkMode::FeatureMatrix => {
            exit_with_result(run_feature_matrix());
        }
        BenchmarkMode::FeatureLaneCheck => {
            exit_with_result(run_feature_lane_check());
        }
        BenchmarkMode::SourceAudit => {
            exit_with_result(run_source_audit());
        }
        BenchmarkMode::SpanCensus => {
            exit_with_result(run_span_census_command());
        }
        BenchmarkMode::FirstPartyDeps => {
            exit_with_result(run_first_party_deps());
        }
        BenchmarkMode::HonestyAudit { update_evidence } => {
            exit_with_result(run_honesty_audit(update_evidence));
        }
    }
}

/// Print the top-level usage message listing all supported modes.
fn print_usage() {
    eprintln!("{TOP_LEVEL_USAGE}");
}

fn full_run_policy(recording: BenchmarkRecording) -> Result<BenchmarkRunPolicy, String> {
    BenchmarkRunPolicy::new(10, BenchmarkSelection::Full, recording)
        .map_err(|error| error.to_string())
}

fn exit_with_result(result: Result<(), String>) -> ! {
    match result {
        Ok(()) => process::exit(0),
        Err(error) => {
            eprintln!("Error: {}", error);
            process::exit(1);
        }
    }
}
