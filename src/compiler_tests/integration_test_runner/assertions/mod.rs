//! Integration-test result validation and assertion-family wiring.
//!
//! WHAT: sequences success and failure checks against the canonical expectation model.
//! WHY: each assertion family owns its checks while this module preserves their established
//!      order and converts failures into runner results.
//!
//! Family owners: `artifacts` (artifact index, kinds, HTML shell contract), `diagnostics`,
//! `goldens`, `warnings`, `wasm` (module structure and the HTML-Wasm runtime export contract),
//! `rendered_output` (harness JavaScript, event protocol, rendered expectations), and its two
//! supporting owners `html_scripts` (supported `<script>` shapes) and `node_harness` (owned
//! temporary workspace, bounded Node execution, typed harness failures).

mod artifacts;
mod diagnostics;
mod goldens;
mod html_scripts;
mod node_harness;
mod rendered_output;
mod warnings;
mod wasm;

#[cfg(test)]
pub(crate) use artifacts::{ArtifactIndexError, HtmlShellViolation, html_shell_violation};
pub(crate) use goldens::discover_golden_expectation;
#[cfg(test)]
pub(crate) use html_scripts::extract_executable_scripts;
#[cfg(test)]
pub(crate) use node_harness::{
    RenderHarnessError, RenderHarnessErrorKind, parse_node_major_for_test,
    probe_node_runtime_for_test, run_node_script, run_node_script_within,
    run_script_with_executable_for_test, with_harness_workspace,
};
#[cfg(test)]
pub(crate) use rendered_output::{RuntimeEvent, SlotOutput, parse_harness_output};
#[cfg(test)]
pub(crate) use rendered_output::{
    execute_html_harness_for_test, execute_wasm_harness_for_test, required_text_artifact_for_test,
};

#[cfg(test)]
use super::GoldenMode;
#[cfg(test)]
use super::types::GoldenExpectation;
#[cfg(test)]
use super::types::RenderedOutputExpectation;
use super::{
    BackendId, CaseExecutionResult, FailureExpectation, FailureKind, SuccessExpectation,
    TestCaseSpec,
};
use crate::build_system::build::{BuildResult, DeferredResourceOutput, OutputFile};
use crate::build_system::create_project_modules::resource_inputs::ResourceInputRegistry;
use crate::compiler_frontend::compiler_errors::{CompilationOutcome, CompilationResult};
use crate::compiler_frontend::compiler_messages::DiagnosticSeverity;
use std::collections::BTreeMap;
use std::path::Path;

/// Unordered-code difference shared by diagnostic and warning assertions.
pub(super) struct CodeMultisetDifference {
    pub missing: BTreeMap<String, (usize, usize)>,
    pub unexpected: BTreeMap<String, (usize, usize)>,
    pub count_mismatches: BTreeMap<String, (usize, usize)>,
}

/// Compares stable codes without assigning diagnostic- or warning-specific policy or wording.
pub(super) fn compare_exact_code_multisets<'code>(
    expected_codes: impl IntoIterator<Item = &'code str>,
    actual_codes: impl IntoIterator<Item = &'code str>,
) -> Option<CodeMultisetDifference> {
    let expected_counts = count_code_multiset(expected_codes);
    let actual_counts = count_code_multiset(actual_codes);

    let mut missing = BTreeMap::new();
    let mut unexpected = BTreeMap::new();
    let mut count_mismatches = BTreeMap::new();

    for (code, expected_count) in &expected_counts {
        match actual_counts.get(code) {
            None => {
                missing.insert((*code).to_owned(), (*expected_count, 0));
            }
            Some(actual_count) if actual_count != expected_count => {
                count_mismatches.insert((*code).to_owned(), (*expected_count, *actual_count));
            }
            Some(_) => {}
        }
    }

    for (code, actual_count) in &actual_counts {
        if !expected_counts.contains_key(code) {
            unexpected.insert((*code).to_owned(), (0, *actual_count));
        }
    }

    if missing.is_empty() && unexpected.is_empty() && count_mismatches.is_empty() {
        return None;
    }

    Some(CodeMultisetDifference {
        missing,
        unexpected,
        count_mismatches,
    })
}

fn count_code_multiset<'code>(
    codes: impl IntoIterator<Item = &'code str>,
) -> BTreeMap<&'code str, usize> {
    let mut counts = BTreeMap::new();
    for code in codes {
        *counts.entry(code).or_insert(0) += 1;
    }
    counts
}

fn append_code_category(
    mismatch: &mut String,
    category: &str,
    codes: &BTreeMap<String, (usize, usize)>,
) {
    if codes.is_empty() {
        return;
    }

    mismatch.push(' ');
    mismatch.push_str(category);
    mismatch.push_str(": ");

    let mut first = true;
    for (code, (expected_count, actual_count)) in codes {
        if !first {
            mismatch.push_str(", ");
        }
        first = false;
        mismatch.push_str(code);
        mismatch.push_str(" (expected ");
        mismatch.push_str(&expected_count.to_string());
        mismatch.push_str(", actual ");
        mismatch.push_str(&actual_count.to_string());
        mismatch.push(')');
    }
    mismatch.push('.');
}

#[cfg(test)]
pub(crate) fn normalize_text_for_comparison(text: &str) -> String {
    goldens::normalize_text_for_comparison(text)
}

#[cfg(test)]
pub(crate) fn compare_text_golden(
    expected: &str,
    actual: &str,
    mode: GoldenMode,
) -> Option<String> {
    goldens::compare_text_golden(expected, actual, mode)
}

#[cfg(test)]
pub(crate) fn validate_golden_outputs(
    build_result: &BuildResult,
    golden: &GoldenExpectation,
) -> Option<(String, FailureKind)> {
    let index = match artifacts::BuiltArtifactIndex::build(
        &build_result.project.output_files,
        &build_result.project.deferred_resources,
    ) {
        Ok(index) => index,
        Err(error) => {
            return Some((
                format!("Artifact inventory is ambiguous: {error}."),
                FailureKind::HarnessFailed,
            ));
        }
    };
    goldens::validate_golden_outputs(&index, golden)
}

/// Test-only view of the artifact index construction contract.
///
/// The typed error is handed back unchanged so self-tests identify a rejection by its variant
/// rather than by matching prose.
#[cfg(test)]
pub(crate) fn build_artifact_index_error(build_result: &BuildResult) -> Option<ArtifactIndexError> {
    artifacts::BuiltArtifactIndex::build(
        &build_result.project.output_files,
        &build_result.project.deferred_resources,
    )
    .err()
}

#[cfg(test)]
pub(crate) fn validate_rendered_output_fragments(
    rendered_output: &str,
    expectation: &RenderedOutputExpectation,
) -> Option<(String, FailureKind)> {
    rendered_output::validate_rendered_output_fragments(rendered_output, expectation)
}

pub(crate) fn validate_success_result(
    case: &TestCaseSpec,
    mut build_result: BuildResult,
    warnings: Option<
        crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet,
    >,
    expectation: &SuccessExpectation,
) -> CaseExecutionResult {
    let warning_codes = warnings.as_ref().into_iter().flat_map(|reports| {
        reports
            .iter_severity(DiagnosticSeverity::Warning)
            .map(|(_, view)| view.descriptor().code)
    });
    if let Some(reason) =
        warnings::validate_warning_expectation(warning_codes, &expectation.warnings)
    {
        return fail(
            build_result,
            warnings,
            reason,
            FailureKind::ExpectationViolation,
        );
    }

    // The index borrows the output slices while rendered-output execution reads the disjoint
    // resource registry. This scope ends before moving the whole result into its owner.
    if let Some((reason, kind)) = validate_indexed_success_assertions(
        case,
        &build_result.project.output_files,
        &build_result.project.deferred_resources,
        &mut build_result.project.resource_inputs,
        expectation,
    ) {
        return fail(build_result, warnings, reason, kind);
    }

    CaseExecutionResult {
        passed: true,
        panic_message: None,
        messages: warnings.map(|reports| {
            Ok(CompilationOutcome::Success {
                value: (),
                warnings: Some(reports),
            })
        }),
        failure_reason: None,
        failure_kind: None,
    }
}

/// Runs every success assertion that consumes the built-artifact index.
///
/// WHAT: builds one unique artifact index, then evaluates the baseline, artifact, golden and
///       rendered-output families against it.
/// WHY: artifact identity is proved once, before any assertion consumes it. An ambiguous output
///      set (duplicate paths, case aliases, non-UTF-8 paths) is a harness failure, because every
///      later assertion would silently inspect whichever artifact won a first-match lookup.
pub(super) fn validate_indexed_success_assertions(
    case: &TestCaseSpec,
    output_files: &[OutputFile],
    deferred_resources: &[DeferredResourceOutput],
    resource_inputs: &mut ResourceInputRegistry,
    expectation: &SuccessExpectation,
) -> Option<(String, FailureKind)> {
    let index = match artifacts::BuiltArtifactIndex::build(output_files, deferred_resources) {
        Ok(index) => index,
        Err(error) => {
            return Some((
                format!("Artifact inventory is ambiguous: {error}."),
                FailureKind::HarnessFailed,
            ));
        }
    };

    if case.backend_id == BackendId::Html
        && let Some(reason) = artifacts::validate_html_baseline_contract(&index)
    {
        return Some((reason, FailureKind::ExpectationViolation));
    }

    if case.backend_id == BackendId::HtmlWasm
        && let Some(reason) = wasm::validate_html_wasm_baseline_contract(
            &index,
            &expectation.rendered_output.wasm_pages,
        )
    {
        return Some((reason, FailureKind::ExpectationViolation));
    }

    if let Some(reason) =
        artifacts::validate_artifact_assertions(&index, &expectation.artifact_assertions)
    {
        return Some((reason, FailureKind::ExpectationViolation));
    }

    if let Some(reason) =
        artifacts::validate_artifacts_must_not_exist(&index, &expectation.artifacts_must_not_exist)
    {
        return Some((reason, FailureKind::ExpectationViolation));
    }

    if let Some(failure) = goldens::validate_golden_outputs(&index, &expectation.golden) {
        return Some(failure);
    }

    if expectation.rendered_output.is_present() {
        let rendered_output_result = if case.backend_id == BackendId::HtmlWasm {
            rendered_output::validate_wasm_rendered_output(&index, &expectation.rendered_output)
        } else {
            rendered_output::validate_rendered_output(
                &index,
                resource_inputs,
                &expectation.rendered_output,
            )
        };
        if let Some(failure) = rendered_output_result {
            return Some(failure);
        }
    }

    None
}

fn fail(
    _build_result: BuildResult,
    warnings: Option<
        crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet,
    >,
    reason: String,
    kind: FailureKind,
) -> CaseExecutionResult {
    CaseExecutionResult {
        passed: false,
        panic_message: None,
        messages: warnings.map(|reports| {
            Ok(CompilationOutcome::Success {
                value: (),
                warnings: Some(reports),
            })
        }),
        failure_reason: Some(reason),
        failure_kind: Some(kind),
    }
}

pub(crate) fn validate_failure_result(
    messages: CompilationResult<()>,
    expectation: &FailureExpectation,
    fixture_root: &Path,
) -> CaseExecutionResult {
    if let Some(reason) =
        warnings::validate_warning_expectation(std::iter::empty(), &expectation.warnings)
    {
        return failure_messages(messages, reason);
    }

    if let Some(reason) = diagnostics::validate_diagnostics(&messages, expectation, fixture_root) {
        return failure_messages(messages, reason);
    }

    CaseExecutionResult {
        passed: true,
        panic_message: None,
        messages: Some(messages),
        failure_reason: None,
        failure_kind: None,
    }
}

fn failure_messages(messages: CompilationResult<()>, reason: String) -> CaseExecutionResult {
    CaseExecutionResult {
        passed: false,
        panic_message: None,
        messages: Some(messages),
        failure_reason: Some(reason),
        failure_kind: Some(FailureKind::ExpectationViolation),
    }
}

/// Checks whether every fragment appears in order without requiring adjacency.
fn contains_ordered_substrings(text: &str, substrings: &[String]) -> bool {
    let mut offset = 0usize;

    for substring in substrings {
        let Some(position) = text[offset..].find(substring) else {
            return false;
        };
        offset += position + substring.len();
    }

    true
}
