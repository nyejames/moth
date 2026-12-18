//! CLI mode parser for xtask
//!
//! WHAT: Parses the command-line mode string into a typed benchmark mode.
//! WHY: Keeps mode parsing testable and separate from main dispatch logic,
//!      and replaces raw string matching with a descriptive enum.

use crate::profile::{ProfileOptions, ProfileParseResult, parse_profile_args};
use crate::release::ReleaseCheckTarget;
use crate::stress::DEFAULT_STRESS_REPEATS;

pub(crate) const TOP_LEVEL_USAGE: &str = "\
Usage: xtask <mode> [options]

Modes:
  bench                Run the full benchmark suite and update local/public summaries
  bench-check          Run the full benchmark suite without writing benchmark history
  bench-ci             Preflight all cases, then measure the quick subset without recording
  bench-validate       Preflight every manifest case without measurements
  bench-scaling        Check the declared scaling-series budgets without recording
  bench-report         Print a local-only benchmark drilldown report
  bench-frontend-check Run the focused frontend benchmark suite without writing history
  bench-frontend       Run the focused frontend benchmark suite and record
  bench-data-layout-check Run diagnostic/data-layout frontend benchmarks without writing history
  bench-data-layout    Run diagnostic/data-layout frontend benchmarks and record
  bench-profile        Run Samply-backed profiling (use --help for options)
  stress               Repeat the unit and integration suites across thread counts
                       (use --repeats <n>; default 3)
  timers-erasure-check Build a no-timer release binary and verify zero-cost erasure
  feature-matrix       Run every curated feature lane and report the outcome table
  feature-lane-check   Check feature-lane coverage and write the coverage report
  source-audit         Apply the broad-source architecture bans and write their report
  first-party-deps     Check first-party package roots for third-party runtime dependencies
  honesty-audit        Classify the test-honesty findings and write the canonical inventory
                       (use --update-evidence to refresh the tracked durable copy)
  cache-maintain       Prune old timing reports and report the target size budget
  release-check        Check VERSION and release history ([--revision <sha> | --tag <tag>])
  release-tag          Tag and push a validated revision (<sha>)
  span-census          Measure LocalSpan bit-split candidates over the corpus";

/// Distinguishes the supported xtask benchmark modes.
///
/// WHAT: Each variant represents a valid CLI mode the user can pass to xtask.
/// WHY: Using an enum prevents silent typos in dispatch code and makes the
///      set of supported modes explicit to readers and tests.
///
/// `Copy` is not derived because `BenchProfile` carries `ProfileOptions`,
/// which owns heap-allocated strings.
#[derive(Debug, Clone, PartialEq)]
pub enum BenchmarkMode {
    /// Run the full benchmark suite and update local/public summaries.
    Bench,
    /// Run the full benchmark suite without writing benchmark history.
    BenchCheck,
    /// Run the bounded all-preflight, quick-measurement development gate.
    BenchCi,
    /// Read local benchmark history and print a drilldown report.
    BenchReport,
    /// Run the focused frontend benchmark suite and record.
    BenchFrontend,
    /// Run the focused frontend benchmark suite without writing history.
    BenchFrontendCheck,
    /// Run the diagnostic/data-layout frontend suite and record.
    BenchDataLayout,
    /// Run the diagnostic/data-layout frontend suite without writing history.
    BenchDataLayoutCheck,
    /// Validate all benchmark cases compile without errors (no timing).
    BenchValidate,
    /// Fit and check the growth exponent of every declared scaling series.
    BenchScaling,
    /// Prune old timing reports while retaining all Cargo build artifacts.
    CacheMaintain,
    /// Validate the pinned release against candidate or tagged-release context.
    ReleaseCheck(ReleaseCheckTarget),
    /// Tag and push the revision after full validation.
    ReleaseTag(String),
    /// Run Samply-backed profiling on benchmark cases.
    BenchProfile(ProfileOptions),
    /// Prove that a no-timer release binary contains no timer-only markers.
    TimersErasureCheck,
    /// Run every curated feature lane and report the complete outcome table.
    FeatureMatrix,
    /// Check feature-lane coverage without running a lane.
    FeatureLaneCheck,
    /// Apply the broad-source architecture bans across the workspace.
    SourceAudit,
    /// Measure LocalSpan bit-split candidates over the representative corpus.
    SpanCensus,
    /// Check first-party package roots for third-party runtime dependencies.
    FirstPartyDeps,
    /// Classify the test-honesty findings and write the canonical honesty inventory.
    ///
    /// `update_evidence` additionally replaces the tracked durable copy. It is off by default so
    /// a CI gate, which must not modify the checkout, is the same command a developer runs.
    HonestyAudit { update_evidence: bool },
    /// Repeat the unit and integration suites across the stress thread counts.
    Stress { repeats: u32 },
}

/// Result of parsing the full xtask command line.
///
/// Distinguishes between a successful mode parse and different failure shapes
/// so `main.rs` can print the right error or help message.
pub enum ModeParseResult {
    /// Successfully parsed a benchmark mode.
    Mode(BenchmarkMode),
    /// `bench-profile` was requested with `--help`; print the contained message.
    ProfileHelp(String),
    /// Parsing failed; print the contained error message.
    Error(String),
}

impl BenchmarkMode {
    /// Parse the full xtask command-line arguments into a typed mode.
    ///
    /// For single-argument modes (`bench`, `bench-check`, etc.), `args` should
    /// contain exactly one element. For `bench-profile`, `args` may contain
    /// additional flags and values after the mode name.
    ///
    /// Returns a `ModeParseResult` so callers can distinguish help requests
    /// from hard errors.
    pub fn parse_args(args: &[String]) -> ModeParseResult {
        if args.is_empty() {
            return ModeParseResult::Error("No mode specified.".to_string());
        }

        let mode_str = &args[0];

        // Single-argument modes: accept exactly one argument.
        let single_mode = match mode_str.as_str() {
            "bench" => Some(BenchmarkMode::Bench),
            "bench-check" => Some(BenchmarkMode::BenchCheck),
            "bench-ci" => Some(BenchmarkMode::BenchCi),
            "bench-report" => Some(BenchmarkMode::BenchReport),
            "bench-frontend" => Some(BenchmarkMode::BenchFrontend),
            "bench-frontend-check" => Some(BenchmarkMode::BenchFrontendCheck),
            "bench-data-layout" => Some(BenchmarkMode::BenchDataLayout),
            "bench-data-layout-check" => Some(BenchmarkMode::BenchDataLayoutCheck),
            "bench-validate" => Some(BenchmarkMode::BenchValidate),
            "bench-scaling" => Some(BenchmarkMode::BenchScaling),
            "cache-maintain" => Some(BenchmarkMode::CacheMaintain),
            "timers-erasure-check" => Some(BenchmarkMode::TimersErasureCheck),
            "feature-matrix" => Some(BenchmarkMode::FeatureMatrix),
            "feature-lane-check" => Some(BenchmarkMode::FeatureLaneCheck),
            "source-audit" => Some(BenchmarkMode::SourceAudit),
            "span-census" => Some(BenchmarkMode::SpanCensus),
            "first-party-deps" => Some(BenchmarkMode::FirstPartyDeps),
            _ => None,
        };

        if let Some(mode) = single_mode {
            if args.len() > 1 {
                return ModeParseResult::Error(format!(
                    "Mode '{}' does not accept additional arguments.",
                    mode_str
                ));
            }
            return ModeParseResult::Mode(mode);
        }

        if mode_str == "release-check" {
            let target = match &args[1..] {
                [] => ReleaseCheckTarget::Candidate,
                [flag, revision] if flag == "--revision" => {
                    ReleaseCheckTarget::Revision(revision.clone())
                }
                [flag, tag] if flag == "--tag" => ReleaseCheckTarget::Tag(tag.clone()),
                _ => {
                    return ModeParseResult::Error(
                        "Mode 'release-check' accepts only '--revision <sha>' or '--tag <tag>'."
                            .to_string(),
                    );
                }
            };
            return ModeParseResult::Mode(BenchmarkMode::ReleaseCheck(target));
        }

        if mode_str == "release-tag" {
            return match &args[1..] {
                [revision] => ModeParseResult::Mode(BenchmarkMode::ReleaseTag(revision.clone())),
                _ => ModeParseResult::Error(
                    "Mode 'release-tag' requires exactly one revision.".to_string(),
                ),
            };
        }

        if mode_str == "honesty-audit" {
            return match parse_honesty_audit_flags(&args[1..]) {
                Ok(update_evidence) => {
                    ModeParseResult::Mode(BenchmarkMode::HonestyAudit { update_evidence })
                }
                Err(error) => ModeParseResult::Error(error),
            };
        }

        if mode_str == "stress" {
            return match parse_stress_repeats(&args[1..]) {
                Ok(repeats) => ModeParseResult::Mode(BenchmarkMode::Stress { repeats }),
                Err(error) => ModeParseResult::Error(error),
            };
        }

        // bench-profile: variable arguments parsed by the profile module.
        if mode_str == "bench-profile" {
            let remaining: Vec<&str> = args[1..].iter().map(|s| s.as_str()).collect();

            return match parse_profile_args(&remaining) {
                ProfileParseResult::Help(help) => ModeParseResult::ProfileHelp(help),
                ProfileParseResult::Options(options) => {
                    ModeParseResult::Mode(BenchmarkMode::BenchProfile(options))
                }
                ProfileParseResult::Error(error) => ModeParseResult::Error(error),
            };
        }

        ModeParseResult::Error(format!("Unknown mode '{}'", mode_str))
    }
}

/// Parse the optional `--update-evidence` flag for the honesty audit mode.
fn parse_honesty_audit_flags(args: &[String]) -> Result<bool, String> {
    match args {
        [] => Ok(false),
        [flag] if flag == "--update-evidence" => Ok(true),
        _ => Err("Mode 'honesty-audit' accepts only '--update-evidence'.".to_string()),
    }
}

/// Parse the optional `--repeats <n>` argument for the stress mode.
fn parse_stress_repeats(args: &[String]) -> Result<u32, String> {
    match args {
        [] => Ok(DEFAULT_STRESS_REPEATS),
        [flag, value] if flag == "--repeats" => value
            .parse::<u32>()
            .ok()
            .filter(|repeats| *repeats > 0)
            .ok_or_else(|| format!("--repeats must be a positive integer, got '{value}'")),
        [flag] if flag == "--repeats" => Err("--repeats requires a value.".to_string()),
        _ => Err("Mode 'stress' accepts only '--repeats <n>'.".to_string()),
    }
}

#[cfg(test)]
mod tests;
