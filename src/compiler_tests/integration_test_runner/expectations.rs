//! Expectation file parsing for integration test cases.
//!
//! WHAT: reads and validates `expect.toml`, building typed expectation contracts per backend.
//! WHY: isolating TOML parsing here keeps fixture loading free of deserialization details and
//!      makes expectation format changes easy to find and update.

use super::path_validation::{CurrentDirectoryRule, validate_relative_path};
use super::types::{
    DiagnosticAssertion, DiagnosticMatchMode, ExactWarningExpectation, RenderedOutputExpectation,
    SecondaryLabelAssertion, SuccessContract, WasmRenderedPageExpectation,
};
use super::{
    ArtifactAssertion, ArtifactKind, BackendId, ExpectationMode, GoldenMode,
    ParsedBackendExpectation, ParsedExpectationFile, WarningExpectation,
};
use crate::build_system::output::parse_relative_path;
use crate::compiler_frontend::Flag;
use crate::compiler_frontend::compiler_messages::is_well_formed_reason_key;
use crate::compiler_tests::integration_test_runner::errors::FixtureLoadError;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectationToml {
    mode: Option<ExpectationMode>,
    entry: Option<String>,
    #[serde(default)]
    flags: Vec<String>,
    builder: Option<String>,
    warnings: Option<String>,
    warning_codes: Option<Vec<String>>,
    #[serde(default)]
    message_contains: Vec<String>,
    #[serde(default)]
    artifact_assertions: Vec<ArtifactAssertionToml>,
    #[serde(default)]
    backends: BTreeMap<String, BackendExpectationToml>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BackendExpectationToml {
    mode: ExpectationMode,
    #[serde(default)]
    flags: Vec<String>,
    success_contract: Option<String>,
    warnings: Option<String>,
    warning_codes: Option<Vec<String>>,
    #[serde(default)]
    message_contains: Vec<String>,
    #[serde(default)]
    diagnostic_codes: Vec<String>,
    #[serde(default)]
    diagnostic_assertions: Vec<DiagnosticAssertionToml>,
    diagnostic_match: Option<String>,
    diagnostic_match_reason: Option<String>,
    #[serde(default)]
    artifact_assertions: Vec<ArtifactAssertionToml>,
    golden_mode: Option<String>,
    #[serde(default)]
    rendered_output_exact: Option<String>,
    #[serde(default)]
    rendered_output_contains: Vec<String>,
    #[serde(default)]
    rendered_output_not_contains: Vec<String>,
    #[serde(default)]
    rendered_output_contains_in_order: Option<Vec<String>>,
    #[serde(default)]
    rendered_output_contains_exactly_once: Option<Vec<String>>,
    #[serde(default)]
    runtime_error_contains: Option<Vec<String>>,
    #[serde(default)]
    runtime_trap_contains: Option<Vec<String>>,
    entry_error_code: Option<u32>,
    #[serde(default)]
    math_random_samples: Option<Vec<f64>>,
    #[serde(default)]
    rendered_wasm_pages: Vec<WasmRenderedPageToml>,
    #[serde(default)]
    artifacts_must_not_exist: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WasmRenderedPageToml {
    directory: String,
    wasm_fetch_path: Option<String>,
    document_path: Option<String>,
    rendered_output_exact: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiagnosticAssertionToml {
    code: String,
    occurrence: Option<usize>,
    reason: Option<String>,
    path: Option<String>,
    line: Option<usize>,
    column: Option<usize>,
    count: Option<usize>,
    #[serde(default)]
    secondary_labels: Vec<SecondaryLabelAssertionToml>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecondaryLabelAssertionToml {
    occurrence: Option<usize>,
    path: Option<String>,
    line: Option<usize>,
    column: Option<usize>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactAssertionToml {
    path: String,
    kind: String,
    #[serde(default)]
    must_contain: Vec<String>,
    #[serde(default)]
    must_not_contain: Vec<String>,
    #[serde(default)]
    must_contain_in_order: Vec<String>,
    #[serde(default)]
    must_contain_exactly_once: Vec<String>,
    #[serde(default)]
    normalized_contains: Vec<String>,
    #[serde(default)]
    normalized_not_contains: Vec<String>,
    #[serde(default)]
    validate_wasm: bool,
    #[serde(default)]
    must_export: Vec<String>,
    #[serde(default)]
    must_import: Vec<String>,
}

pub(crate) fn parse_expectation_file(
    path: &Path,
) -> Result<ParsedExpectationFile, FixtureLoadError> {
    let source = fs::read_to_string(path).map_err(|error| {
        FixtureLoadError::expectation_parse(format!(
            "Failed to read expectation file '{}': {error}",
            path.display()
        ))
    })?;

    let parsed: ExpectationToml = toml::from_str(&source).map_err(|error| {
        FixtureLoadError::expectation_parse(format!(
            "Failed to parse expectation file '{}' as TOML: {error}",
            path.display()
        ))
    })?;

    if let Some(builder) = &parsed.builder
        && builder != "html"
    {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' only supports builder = \"html\" right now",
            path.display()
        )));
    }

    if parsed.backends.is_empty() {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' must declare at least one '[backends.<id>]' section. Legacy top-level mode/flags/error fields are no longer supported.",
            path.display()
        )));
    }

    parse_matrix_expectation_file(path, parsed)
}

fn parse_matrix_expectation_file(
    path: &Path,
    parsed: ExpectationToml,
) -> Result<ParsedExpectationFile, FixtureLoadError> {
    // In matrix mode, all mode/outcome keys must be declared inside explicit
    // backend sections so each backend can evolve independently.
    if parsed.mode.is_some()
        || !parsed.flags.is_empty()
        || parsed.warnings.is_some()
        || parsed.warning_codes.is_some()
        || !parsed.message_contains.is_empty()
        || !parsed.artifact_assertions.is_empty()
    {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' uses backend matrix mode and must keep mode/warnings/flags/error/artifact keys inside '[backends.<id>]'.",
            path.display()
        )));
    }

    let mut backend_expectations = Vec::new();
    for (backend_key, backend_expectation) in parsed.backends {
        let backend_id = BackendId::parse(&backend_key).map_err(|error| {
            FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' has invalid backend key '{}': {error}",
                path.display(),
                backend_key
            ))
        })?;
        let context = format!("[backends.{}]", backend_id.as_str());
        if backend_expectation.math_random_samples.is_some() && backend_id != BackendId::Html {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} uses 'math_random_samples', which is only supported for the 'html' backend.",
                path.display(),
                context
            )));
        }
        let warnings = parse_warning_expectation(
            backend_expectation.warnings.as_deref(),
            backend_expectation.warning_codes,
            path,
            &context,
        )?;
        let flags = parse_case_flags(&backend_expectation.flags, path, &context)?;
        let artifact_assertions =
            parse_artifact_assertions(path, &context, &backend_expectation.artifact_assertions)?;
        validate_code_identities(
            path,
            &context,
            "diagnostic_codes",
            &backend_expectation.diagnostic_codes,
        )?;
        let diagnostic_assertions = parse_diagnostic_assertions(
            path,
            &context,
            &backend_expectation.diagnostic_codes,
            &backend_expectation.diagnostic_assertions,
        )?;
        let success_contract = parse_success_contract(
            path,
            &context,
            backend_expectation.success_contract.as_deref(),
        )?;
        let diagnostic_match = parse_diagnostic_match_mode(
            path,
            &context,
            backend_expectation.diagnostic_match.as_deref(),
        )?;
        if backend_expectation.mode == ExpectationMode::Failure {
            validate_exact_diagnostic_match_reason(
                path,
                &context,
                diagnostic_match.unwrap_or(DiagnosticMatchMode::Exact),
                backend_expectation.diagnostic_match_reason.as_deref(),
            )?;
        }

        if backend_expectation.mode == ExpectationMode::Failure
            && backend_expectation.math_random_samples.is_some()
        {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} uses mode = \"failure\" and must not set 'math_random_samples'.",
                path.display(),
                context
            )));
        }

        if backend_expectation.mode == ExpectationMode::Failure && success_contract.is_some() {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} uses mode = \"failure\" and must not set 'success_contract'.",
                path.display(),
                context
            )));
        }

        let golden_mode =
            parse_golden_mode(path, &context, backend_expectation.golden_mode.as_deref())?;
        let mut rendered_output = parse_rendered_output_expectation(
            path,
            &context,
            AuthoredRenderedOutput {
                exact: backend_expectation.rendered_output_exact,
                contains: backend_expectation.rendered_output_contains,
                not_contains: backend_expectation.rendered_output_not_contains,
                contains_in_order: backend_expectation.rendered_output_contains_in_order,
                contains_exactly_once: backend_expectation.rendered_output_contains_exactly_once,
                runtime_error_contains: backend_expectation.runtime_error_contains,
                runtime_trap_contains: backend_expectation.runtime_trap_contains,
                entry_error_code: backend_expectation.entry_error_code,
                math_random_samples: backend_expectation.math_random_samples,
            },
        )?;
        if !rendered_output.runtime_trap_contains.is_empty() && backend_id != BackendId::HtmlWasm {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} uses 'runtime_trap_contains', which is only supported for the 'html_wasm' backend.",
                path.display(),
                context
            )));
        }

        if !backend_expectation.rendered_wasm_pages.is_empty() {
            if backend_id != BackendId::HtmlWasm
                || backend_expectation.mode != ExpectationMode::Success
            {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {} uses 'rendered_wasm_pages', which requires a successful 'html_wasm' backend.",
                    path.display(),
                    context
                )));
            }

            let mut pages = Vec::with_capacity(backend_expectation.rendered_wasm_pages.len());
            for (index, page) in backend_expectation
                .rendered_wasm_pages
                .into_iter()
                .enumerate()
            {
                let label = format!("{context}.rendered_wasm_pages[{index}]");
                let directory =
                    parse_authored_output_path(path, &label, "'directory'", &page.directory)?;
                let wasm_fetch_path = page
                    .wasm_fetch_path
                    .as_deref()
                    .map(|fetch_path| {
                        parse_authored_output_path(path, &label, "'wasm_fetch_path'", fetch_path)
                    })
                    .transpose()?;
                let document_path = page
                    .document_path
                    .as_deref()
                    .map(|address| {
                        parse_authored_output_path(path, &label, "'document_path'", address)
                    })
                    .transpose()?;
                pages.push(WasmRenderedPageExpectation {
                    document_path,
                    directory,
                    wasm_fetch_path,
                    exact: page.rendered_output_exact,
                });
            }
            rendered_output.wasm_pages = pages.into_boxed_slice();
        }

        let has_authored_expected_warning = matches!(&warnings, WarningExpectation::Exact(_));
        if success_contract.is_some()
            && (!artifact_assertions.is_empty()
                || backend_expectation.golden_mode.is_some()
                || rendered_output.is_present()
                || rendered_output.math_random_samples.is_some()
                || !backend_expectation.artifacts_must_not_exist.is_empty()
                || !diagnostic_assertions.is_empty()
                || has_authored_expected_warning)
        {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} declares success_contract = \"acceptance_only\" and must not combine it with artifact assertions, golden_mode, rendered-output assertions, 'math_random_samples' host inputs, artifact-absence assertions, or an authored expected-warning contract.",
                path.display(),
                context
            )));
        }

        // Rendered-output assertions are only valid for success mode; validate
        // here so the error message can reference the backend context.
        if backend_expectation.mode == ExpectationMode::Failure && rendered_output.is_present() {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} uses mode = \"failure\" and must not set \
                 'rendered_output_exact', 'rendered_output_contains', \
                 'rendered_output_not_contains', 'rendered_output_contains_in_order', \
                 'rendered_output_contains_exactly_once', 'runtime_error_contains', \
                 'runtime_trap_contains', or 'entry_error_code'.",
                path.display(),
                context
            )));
        }

        if backend_expectation.mode == ExpectationMode::Success
            && rendered_output.math_random_samples.is_some()
            && !rendered_output.is_present()
        {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} sets 'math_random_samples' without a rendered-output assertion; deterministic host inputs do not assert rendered output.",
                path.display(),
                context
            )));
        }

        // artifacts_must_not_exist is a success-only negative contract.
        // Reject it in failure mode so absence expectations never couple to
        // diagnostic assertions.
        if backend_expectation.mode == ExpectationMode::Failure
            && !backend_expectation.artifacts_must_not_exist.is_empty()
        {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} uses mode = \"failure\" and must not set \
                 'artifacts_must_not_exist'.",
                path.display(),
                context
            )));
        }

        let artifacts_must_not_exist = parse_artifacts_must_not_exist(
            path,
            &context,
            &backend_expectation.artifacts_must_not_exist,
        )?;

        backend_expectations.push(ParsedBackendExpectation {
            backend_id,
            flags,
            mode: backend_expectation.mode,
            warnings,
            success_contract,
            message_contains: backend_expectation.message_contains,
            diagnostic_codes: backend_expectation.diagnostic_codes,
            diagnostic_assertions,
            diagnostic_match,
            diagnostic_match_reason: backend_expectation.diagnostic_match_reason,
            artifact_assertions,
            golden_mode,
            rendered_output,
            artifacts_must_not_exist,
        });
    }

    Ok(ParsedExpectationFile {
        entry: parsed.entry,
        backend_expectations,
    })
}

fn parse_diagnostic_assertions(
    path: &Path,
    context: &str,
    authored_codes: &[String],
    assertions: &[DiagnosticAssertionToml],
) -> Result<Vec<DiagnosticAssertion>, FixtureLoadError> {
    let mut authored_code_counts = BTreeMap::new();
    for code in authored_codes {
        *authored_code_counts.entry(code.as_str()).or_insert(0) += 1;
    }

    let mut selectors = BTreeSet::new();
    let mut parsed_assertions = Vec::with_capacity(assertions.len());

    for (index, assertion) in assertions.iter().enumerate() {
        let assertion_label = diagnostic_assertion_label(context, index);
        if assertion.code.trim().is_empty() {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} requires a non-empty 'code'.",
                path.display(),
                assertion_label
            )));
        }

        let Some(&authored_count) = authored_code_counts.get(assertion.code.as_str()) else {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} names diagnostic code '{}' which is absent from 'diagnostic_codes'.",
                path.display(),
                assertion_label,
                assertion.code
            )));
        };

        let occurrence = match assertion.occurrence {
            Some(0) => {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {} must use a one-based 'occurrence'.",
                    path.display(),
                    assertion_label
                )));
            }
            Some(occurrence) => occurrence,
            None if authored_count == 1 => 1,
            None => {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {} must author 'occurrence' because diagnostic code '{}' appears {} times in 'diagnostic_codes'.",
                    path.display(),
                    assertion_label,
                    assertion.code,
                    authored_count
                )));
            }
        };

        if occurrence > authored_count {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} selects occurrence {} of diagnostic code '{}', but 'diagnostic_codes' contains it {} time(s).",
                path.display(),
                assertion_label,
                occurrence,
                assertion.code,
                authored_count
            )));
        }

        if !selectors.insert((assertion.code.clone(), occurrence)) {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} duplicates diagnostic code '{}' occurrence {}.",
                path.display(),
                assertion_label,
                assertion.code,
                occurrence
            )));
        }

        validate_diagnostic_assertion_fields(path, &assertion_label, assertion)?;
        let secondary_labels =
            parse_secondary_label_assertions(path, &assertion_label, &assertion.secondary_labels)?;

        let has_structured_fact = assertion.reason.is_some()
            || assertion.path.is_some()
            || assertion.line.is_some()
            || assertion.column.is_some()
            || assertion.count.is_some()
            || !secondary_labels.is_empty();
        if !has_structured_fact {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} must assert at least one structured diagnostic fact besides its selector.",
                path.display(),
                assertion_label
            )));
        }

        if let Some(count) = assertion.count
            && count != authored_count
        {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} sets 'count = {}' for diagnostic code '{}', but 'diagnostic_codes' contains it {} time(s).",
                path.display(),
                assertion_label,
                count,
                assertion.code,
                authored_count
            )));
        }

        parsed_assertions.push(DiagnosticAssertion {
            code: assertion.code.clone(),
            occurrence,
            reason: assertion.reason.clone(),
            path: assertion
                .path
                .as_deref()
                .map(normalize_authored_source_path),
            line: assertion.line,
            column: assertion.column,
            count: assertion.count,
            secondary_labels,
        });
    }

    Ok(parsed_assertions)
}

fn diagnostic_assertion_label(context: &str, index: usize) -> String {
    if context.is_empty() {
        format!("diagnostic_assertions[{index}]")
    } else {
        format!("{context}.diagnostic_assertions[{index}]")
    }
}

fn validate_diagnostic_assertion_fields(
    path: &Path,
    assertion_label: &str,
    assertion: &DiagnosticAssertionToml,
) -> Result<(), FixtureLoadError> {
    if let Some(reason) = &assertion.reason {
        if reason.trim().is_empty() {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} requires a non-empty 'reason'.",
                path.display(),
                assertion_label
            )));
        }

        if !is_well_formed_reason_key(reason) {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} has invalid 'reason' '{}'; expected a qualified lowercase snake-case key.",
                path.display(),
                assertion_label,
                reason
            )));
        }
    }

    validate_diagnostic_path(path, assertion_label, assertion.path.as_deref())?;

    validate_positive_diagnostic_number(path, assertion_label, "line", assertion.line)?;
    validate_positive_diagnostic_number(path, assertion_label, "column", assertion.column)?;

    Ok(())
}

fn parse_secondary_label_assertions(
    path: &Path,
    diagnostic_assertion_label: &str,
    assertions: &[SecondaryLabelAssertionToml],
) -> Result<Vec<SecondaryLabelAssertion>, FixtureLoadError> {
    let mut parsed_assertions = Vec::with_capacity(assertions.len());

    for (index, assertion) in assertions.iter().enumerate() {
        let assertion_label = format!("{diagnostic_assertion_label}.secondary_labels[{index}]");
        let occurrence = match assertion.occurrence {
            None => {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {} requires a one-based 'occurrence'.",
                    path.display(),
                    assertion_label
                )));
            }
            Some(0) => {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {} must use a one-based 'occurrence'.",
                    path.display(),
                    assertion_label
                )));
            }
            Some(occurrence) => occurrence,
        };

        validate_diagnostic_path(path, &assertion_label, assertion.path.as_deref())?;

        validate_positive_diagnostic_number(path, &assertion_label, "line", assertion.line)?;
        validate_positive_diagnostic_number(path, &assertion_label, "column", assertion.column)?;

        if assertion.path.is_none() && assertion.line.is_none() && assertion.column.is_none() {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} must assert at least one secondary-label location fact ('path', 'line', or 'column').",
                path.display(),
                assertion_label
            )));
        }

        parsed_assertions.push(SecondaryLabelAssertion {
            occurrence,
            path: assertion
                .path
                .as_deref()
                .map(normalize_authored_source_path),
            line: assertion.line,
            column: assertion.column,
        });
    }

    Ok(parsed_assertions)
}

fn validate_diagnostic_path(
    expectation_path: &Path,
    assertion_label: &str,
    expected_path: Option<&str>,
) -> Result<(), FixtureLoadError> {
    let Some(expected_path) = expected_path else {
        return Ok(());
    };

    if expected_path.trim().is_empty() {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} requires a non-empty 'path'.",
            expectation_path.display(),
            assertion_label
        )));
    }

    let field_name = format!("{assertion_label} 'path'");
    validate_relative_path(expected_path, &field_name, CurrentDirectoryRule::Forbid).map_err(
        |error| {
            FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}': {error}.",
                expectation_path.display()
            ))
        },
    )
}

/// Normalise separators in an authored fixture-relative source path.
///
/// Diagnostic assertions name sources, which are not output destinations. Authored TOML may use
/// either separator on any host, so the comparison key rewrites both to `/`. This reads the
/// authored text directly; no native path or display rendering is involved.
fn normalize_authored_source_path(raw: &str) -> String {
    raw.replace('\\', "/")
}

fn validate_positive_diagnostic_number(
    path: &Path,
    assertion_label: &str,
    field_name: &str,
    value: Option<usize>,
) -> Result<(), FixtureLoadError> {
    if value == Some(0) {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} requires a positive '{}' value.",
            path.display(),
            assertion_label,
            field_name
        )));
    }

    Ok(())
}

/// Parse one authored output path into the portable spelling used by artifact contracts.
///
/// WHAT: validates the authored text through the output-path parser and returns its `/`-joined
///       validated spelling.
/// WHY: artifact assertions and absence contracts must key on exactly the spelling the built
///      artifact index uses, and a rejection names the authored field that must hold a portable
///      output path.
fn parse_authored_output_path(
    path: &Path,
    label: &str,
    field: &str,
    raw_path: &str,
) -> Result<String, FixtureLoadError> {
    parse_relative_path(raw_path)
        .map(|portable| portable.portable_spelling())
        .map_err(|reason| {
            FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {label} {field} {raw_path:?} is not a portable output path ({reason:?}).",
                path.display()
            ))
        })
}

fn parse_artifact_assertions(
    path: &Path,
    context: &str,
    assertions: &[ArtifactAssertionToml],
) -> Result<Vec<ArtifactAssertion>, FixtureLoadError> {
    let mut parsed_assertions = Vec::with_capacity(assertions.len());

    for (index, assertion) in assertions.iter().enumerate() {
        let assertion_label = artifact_assertion_label(context, index);

        if assertion.path.trim().is_empty() {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} requires a non-empty 'path'.",
                path.display(),
                assertion_label
            )));
        }

        let portable_path =
            parse_authored_output_path(path, &assertion_label, "'path'", &assertion.path)?;

        let kind = parse_artifact_kind(path, &assertion.kind, &assertion_label)?;
        validate_artifact_assertion_fields(path, &assertion_label, assertion)?;
        validate_artifact_assertion_shape(path, &assertion_label, kind, assertion)?;

        parsed_assertions.push(ArtifactAssertion {
            path: portable_path,
            kind,
            must_contain: assertion.must_contain.clone(),
            must_not_contain: assertion.must_not_contain.clone(),
            must_contain_in_order: assertion.must_contain_in_order.clone(),
            must_contain_exactly_once: assertion.must_contain_exactly_once.clone(),
            normalized_contains: assertion.normalized_contains.clone(),
            normalized_not_contains: assertion.normalized_not_contains.clone(),
            validate_wasm: assertion.validate_wasm,
            must_export: assertion.must_export.clone(),
            must_import: assertion.must_import.clone(),
        });
    }

    Ok(parsed_assertions)
}

fn artifact_assertion_label(context: &str, index: usize) -> String {
    if context.is_empty() {
        format!("artifact_assertions[{index}]")
    } else {
        format!("{context}.artifact_assertions[{index}]")
    }
}

fn validate_artifact_assertion_fields(
    path: &Path,
    assertion_label: &str,
    assertion: &ArtifactAssertionToml,
) -> Result<(), FixtureLoadError> {
    for (field_name, values) in [
        ("must_contain", &assertion.must_contain),
        ("must_not_contain", &assertion.must_not_contain),
        ("must_contain_in_order", &assertion.must_contain_in_order),
        (
            "must_contain_exactly_once",
            &assertion.must_contain_exactly_once,
        ),
        ("normalized_contains", &assertion.normalized_contains),
        (
            "normalized_not_contains",
            &assertion.normalized_not_contains,
        ),
        ("must_export", &assertion.must_export),
        ("must_import", &assertion.must_import),
    ] {
        validate_artifact_strings(path, assertion_label, field_name, values)?;
    }

    Ok(())
}

fn validate_artifact_assertion_shape(
    path: &Path,
    assertion_label: &str,
    kind: ArtifactKind,
    assertion: &ArtifactAssertionToml,
) -> Result<(), FixtureLoadError> {
    match kind {
        ArtifactKind::Html | ArtifactKind::Js => {
            if assertion.validate_wasm
                || !assertion.must_export.is_empty()
                || !assertion.must_import.is_empty()
            {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {} uses wasm-only fields on a text artifact assertion.",
                    path.display(),
                    assertion_label
                )));
            }
            if assertion.must_contain.is_empty()
                && assertion.must_not_contain.is_empty()
                && assertion.must_contain_in_order.is_empty()
                && assertion.must_contain_exactly_once.is_empty()
                && assertion.normalized_contains.is_empty()
                && assertion.normalized_not_contains.is_empty()
            {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {} must define at least one of 'must_contain', \
                     'must_not_contain', 'must_contain_in_order', 'must_contain_exactly_once', \
                     'normalized_contains', or 'normalized_not_contains' for text artifacts.",
                    path.display(),
                    assertion_label
                )));
            }
        }
        ArtifactKind::Wasm => {
            if !assertion.must_contain.is_empty()
                || !assertion.must_not_contain.is_empty()
                || !assertion.must_contain_in_order.is_empty()
                || !assertion.must_contain_exactly_once.is_empty()
                || !assertion.normalized_contains.is_empty()
                || !assertion.normalized_not_contains.is_empty()
            {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {} uses text-only fields on a wasm artifact assertion.",
                    path.display(),
                    assertion_label
                )));
            }
            if !assertion.validate_wasm
                && assertion.must_export.is_empty()
                && assertion.must_import.is_empty()
            {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {} must enable 'validate_wasm' or require imports/exports for wasm assertions.",
                    path.display(),
                    assertion_label
                )));
            }
        }
        ArtifactKind::Binary => {
            if !assertion.must_contain.is_empty()
                || !assertion.must_not_contain.is_empty()
                || !assertion.must_contain_in_order.is_empty()
                || !assertion.must_contain_exactly_once.is_empty()
                || !assertion.normalized_contains.is_empty()
                || !assertion.normalized_not_contains.is_empty()
                || assertion.validate_wasm
                || !assertion.must_export.is_empty()
                || !assertion.must_import.is_empty()
            {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {} uses text-only or wasm-only fields on a binary artifact assertion.",
                    path.display(),
                    assertion_label
                )));
            }
        }
    }

    Ok(())
}

fn validate_artifact_strings(
    path: &Path,
    assertion_label: &str,
    field_name: &str,
    values: &[String],
) -> Result<(), FixtureLoadError> {
    for value in values {
        if value.is_empty() {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} contains an empty '{}' value.",
                path.display(),
                assertion_label,
                field_name
            )));
        }
    }

    Ok(())
}

fn parse_golden_mode(
    path: &Path,
    context: &str,
    raw: Option<&str>,
) -> Result<Option<GoldenMode>, FixtureLoadError> {
    match raw {
        None => Ok(None),
        Some("strict") => Ok(Some(GoldenMode::Strict)),
        Some("normalized") => Ok(Some(GoldenMode::Normalized)),
        Some(other) => Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} has unsupported golden_mode '{other}'. \
             Supported values: \"strict\", \"normalized\".",
            path.display(),
            context
        ))),
    }
}

fn parse_success_contract(
    path: &Path,
    context: &str,
    raw: Option<&str>,
) -> Result<Option<SuccessContract>, FixtureLoadError> {
    match raw {
        None => Ok(None),
        Some("acceptance_only") => Ok(Some(SuccessContract::AcceptanceOnly)),
        Some(other) => Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} has unsupported success_contract '{other}'. Supported values: \"acceptance_only\".",
            path.display(),
            context
        ))),
    }
}

fn parse_diagnostic_match_mode(
    path: &Path,
    context: &str,
    raw: Option<&str>,
) -> Result<Option<DiagnosticMatchMode>, FixtureLoadError> {
    match raw {
        None => Ok(None),
        Some("exact") => Ok(Some(DiagnosticMatchMode::Exact)),
        Some("contains") => Ok(Some(DiagnosticMatchMode::Contains)),
        Some(other) => Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} has unsupported diagnostic_match '{}'. Supported values: \"exact\", \"contains\".",
            path.display(),
            context,
            other
        ))),
    }
}

fn validate_exact_diagnostic_match_reason(
    path: &Path,
    context: &str,
    mode: DiagnosticMatchMode,
    reason: Option<&str>,
) -> Result<(), FixtureLoadError> {
    if mode == DiagnosticMatchMode::Exact && reason.is_some() {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} uses diagnostic_match = \"exact\" and must not set 'diagnostic_match_reason'.",
            path.display(),
            context
        )));
    }

    Ok(())
}

/// Rendered-output fields exactly as one backend block authored them, before validation.
struct AuthoredRenderedOutput {
    exact: Option<String>,
    contains: Vec<String>,
    not_contains: Vec<String>,
    contains_in_order: Option<Vec<String>>,
    contains_exactly_once: Option<Vec<String>>,
    runtime_error_contains: Option<Vec<String>>,
    runtime_trap_contains: Option<Vec<String>>,
    entry_error_code: Option<u32>,
    math_random_samples: Option<Vec<f64>>,
}

fn parse_rendered_output_expectation(
    path: &Path,
    context: &str,
    authored: AuthoredRenderedOutput,
) -> Result<RenderedOutputExpectation, FixtureLoadError> {
    let AuthoredRenderedOutput {
        exact,
        contains,
        not_contains,
        contains_in_order,
        contains_exactly_once,
        runtime_error_contains,
        runtime_trap_contains,
        entry_error_code,
        math_random_samples,
    } = authored;
    if runtime_error_contains.is_some() && runtime_trap_contains.is_some() {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} must not combine 'runtime_trap_contains' with 'runtime_error_contains'.",
            path.display(),
            context
        )));
    }

    if entry_error_code.is_some()
        && (runtime_error_contains.is_some() || runtime_trap_contains.is_some())
    {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} must not combine 'entry_error_code' with 'runtime_error_contains' or 'runtime_trap_contains'.",
            path.display(),
            context
        )));
    }

    if exact.is_some()
        && (!contains.is_empty()
            || !not_contains.is_empty()
            || contains_in_order.is_some()
            || contains_exactly_once.is_some())
    {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} sets 'rendered_output_exact' and must not \
             combine it with any other text-output assertion field.",
            path.display(),
            context
        )));
    }

    validate_rendered_output_strings(path, context, "rendered_output_contains", &contains)?;
    validate_rendered_output_strings(path, context, "rendered_output_not_contains", &not_contains)?;

    let contains_in_order_was_authored = contains_in_order.is_some();
    let contains_in_order = contains_in_order.unwrap_or_default();
    if contains_in_order_was_authored && contains_in_order.len() < 2 {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} requires 'rendered_output_contains_in_order' to contain at least two entries.",
            path.display(),
            context
        )));
    }
    validate_rendered_output_strings(
        path,
        context,
        "rendered_output_contains_in_order",
        &contains_in_order,
    )?;

    let contains_exactly_once_was_authored = contains_exactly_once.is_some();
    let contains_exactly_once = contains_exactly_once.unwrap_or_default();
    if contains_exactly_once_was_authored && contains_exactly_once.is_empty() {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} requires 'rendered_output_contains_exactly_once' to contain at least one entry.",
            path.display(),
            context
        )));
    }
    validate_rendered_output_strings(
        path,
        context,
        "rendered_output_contains_exactly_once",
        &contains_exactly_once,
    )?;

    let mut authored_exactly_once = BTreeSet::new();
    for fragment in &contains_exactly_once {
        if !authored_exactly_once.insert(fragment) {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} contains duplicate 'rendered_output_contains_exactly_once' value '{}'.",
                path.display(),
                context,
                fragment
            )));
        }
    }
    let runtime_error_contains_was_authored = runtime_error_contains.is_some();
    let runtime_error_contains = runtime_error_contains.unwrap_or_default();
    if runtime_error_contains_was_authored && runtime_error_contains.is_empty() {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} requires 'runtime_error_contains' to contain at least one entry.",
            path.display(),
            context
        )));
    }
    validate_rendered_output_strings(
        path,
        context,
        "runtime_error_contains",
        &runtime_error_contains,
    )?;
    let runtime_trap_contains_was_authored = runtime_trap_contains.is_some();
    let runtime_trap_contains = runtime_trap_contains.unwrap_or_default();
    if runtime_trap_contains_was_authored && runtime_trap_contains.is_empty() {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} requires 'runtime_trap_contains' to contain at least one entry.",
            path.display(),
            context
        )));
    }
    validate_rendered_output_strings(
        path,
        context,
        "runtime_trap_contains",
        &runtime_trap_contains,
    )?;
    if let Some(samples) = &math_random_samples {
        for (index, sample) in samples.iter().enumerate() {
            if !sample.is_finite() || !(0.0..1.0).contains(sample) {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {} has invalid 'math_random_samples[{index}]' value {sample:?}; samples must be finite values in [0, 1).",
                    path.display(),
                    context
                )));
            }
        }
    }

    Ok(RenderedOutputExpectation {
        exact,
        contains,
        not_contains,
        contains_in_order,
        contains_exactly_once,
        runtime_error_contains,
        runtime_trap_contains,
        entry_error_code,
        math_random_samples,
        wasm_pages: Box::default(),
    })
}

fn validate_rendered_output_strings(
    path: &Path,
    context: &str,
    field_name: &str,
    values: &[String],
) -> Result<(), FixtureLoadError> {
    for value in values {
        if value.is_empty() {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} contains an empty '{field_name}' value.",
                path.display(),
                context
            )));
        }
    }
    Ok(())
}

fn parse_artifact_kind(
    path: &Path,
    raw_kind: &str,
    assertion_label: &str,
) -> Result<ArtifactKind, FixtureLoadError> {
    match raw_kind {
        "html" => Ok(ArtifactKind::Html),
        "js" => Ok(ArtifactKind::Js),
        "wasm" => Ok(ArtifactKind::Wasm),
        "binary" => Ok(ArtifactKind::Binary),
        other => Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {} has unsupported artifact kind '{}'.",
            path.display(),
            assertion_label,
            other
        ))),
    }
}

pub(crate) fn parse_warning_expectation(
    warnings_mode: Option<&str>,
    warning_codes: Option<Vec<String>>,
    path: &Path,
    context: &str,
) -> Result<WarningExpectation, FixtureLoadError> {
    let context_prefix = if context.is_empty() {
        String::new()
    } else {
        format!("{context} ")
    };

    let Some(mode) = warnings_mode else {
        return Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {}is missing required key 'warnings'.",
            path.display(),
            context_prefix
        )));
    };

    match mode {
        "ignore" => {
            if warning_codes.is_some() {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {}sets 'warning_codes' but warnings != \"exact\".",
                    path.display(),
                    context_prefix
                )));
            }
            Ok(WarningExpectation::Ignore)
        }
        "forbid" => {
            if warning_codes.is_some() {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {}sets 'warning_codes' but warnings != \"exact\".",
                    path.display(),
                    context_prefix
                )));
            }
            Ok(WarningExpectation::Forbid)
        }
        "exact" => {
            let Some(expected_codes) = warning_codes else {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {}uses warnings = \"exact\" but must author 'warning_codes'.",
                    path.display(),
                    context_prefix
                )));
            };

            if expected_codes.is_empty() {
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {}uses warnings = \"exact\" with an empty 'warning_codes' list; an exact warning contract must contain at least one warning identity.",
                    path.display(),
                    context_prefix
                )));
            }

            validate_code_identities(path, context, "warning_codes", &expected_codes)?;

            Ok(WarningExpectation::Exact(ExactWarningExpectation {
                expected_codes,
            }))
        }
        other => Err(FixtureLoadError::expectation_contract(format!(
            "Expectation file '{}' {}has unsupported warnings mode '{other}'.",
            path.display(),
            context_prefix
        ))),
    }
}

pub(crate) fn parse_case_flags(
    flag_names: &[String],
    path: &Path,
    context: &str,
) -> Result<Vec<Flag>, FixtureLoadError> {
    let mut flags = Vec::with_capacity(flag_names.len());
    for flag_name in flag_names {
        let parsed = match flag_name.as_str() {
            "release" => Flag::Release,
            "html_wasm" => Flag::HtmlWasm,
            other => {
                if context.is_empty() {
                    return Err(FixtureLoadError::expectation_contract(format!(
                        "Expectation file '{}' has unsupported flag '{}'.",
                        path.display(),
                        other
                    )));
                }
                return Err(FixtureLoadError::expectation_contract(format!(
                    "Expectation file '{}' {} has unsupported flag '{}'.",
                    path.display(),
                    context,
                    other
                )));
            }
        };
        flags.push(parsed);
    }
    Ok(flags)
}

/// Parses, validates and normalises `artifacts_must_not_exist` entries.
///
/// WHAT: rejects empty or non-portable entries and stores each validated portable spelling.
/// WHY: keeps absence-contract paths identical to the built-artifact index keys and catches
///      degenerate expectations early at parse time.
fn parse_artifacts_must_not_exist(
    path: &Path,
    context: &str,
    raw_paths: &[String],
) -> Result<Vec<String>, FixtureLoadError> {
    let mut normalized = Vec::with_capacity(raw_paths.len());
    for raw_path in raw_paths {
        if raw_path.trim().is_empty() {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {} contains an empty 'artifacts_must_not_exist' entry.",
                path.display(),
                context
            )));
        }

        normalized.push(parse_authored_output_path(
            path,
            context,
            "'artifacts_must_not_exist' entry",
            raw_path,
        )?);
    }

    Ok(normalized)
}

/// Validates that every diagnostic or warning code identity is non-blank.
///
/// WHAT: rejects blank entries in the selected code field while preserving exact multisets and
///       duplicates.
/// WHY: a blank identity cannot match a structured compiler diagnostic, so it cannot form a
///      truthful error or warning contract.
fn validate_code_identities(
    path: &Path,
    context: &str,
    field_name: &str,
    codes: &[String],
) -> Result<(), FixtureLoadError> {
    let context_prefix = if context.is_empty() {
        String::new()
    } else {
        format!("{context} ")
    };

    for code in codes {
        if code.trim().is_empty() {
            return Err(FixtureLoadError::expectation_contract(format!(
                "Expectation file '{}' {}contains an empty '{field_name}' entry.",
                path.display(),
                context_prefix
            )));
        }
    }

    Ok(())
}
