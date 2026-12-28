//! Warning identity checks for integration results.
//!
//! WHAT: applies ignore, forbid and exact warning-code expectation contracts.
//! WHY: warning diagnostics remain structured through both success and failure result lanes, so
//!      identity matching never needs to parse rendered warning prose.

use super::super::WarningExpectation;

pub(super) fn validate_warning_expectation<'code>(
    actual_codes: impl IntoIterator<Item = &'code str>,
    expectation: &WarningExpectation,
) -> Option<String> {
    let actual_codes: Vec<&str> = actual_codes.into_iter().collect();

    match expectation {
        WarningExpectation::Ignore => None,
        WarningExpectation::Forbid => (!actual_codes.is_empty())
            .then(|| format!("Expected no warnings, but found {}.", actual_codes.len())),
        WarningExpectation::Exact(exact) => {
            compare_warning_code_multisets(&exact.expected_codes, &actual_codes)
        }
    }
}

fn compare_warning_code_multisets(
    expected_codes: &[String],
    actual_codes: &[&str],
) -> Option<String> {
    let difference = super::compare_exact_code_multisets(
        expected_codes.iter().map(String::as_str),
        actual_codes.iter().copied(),
    )?;

    let mut mismatch = String::from("Warning code multiset mismatch.");
    super::append_code_category(&mut mismatch, "Missing warning codes", &difference.missing);
    super::append_code_category(
        &mut mismatch,
        "Unexpected warning codes",
        &difference.unexpected,
    );
    super::append_code_category(
        &mut mismatch,
        "Count-mismatched warning codes",
        &difference.count_mismatches,
    );
    Some(mismatch)
}
