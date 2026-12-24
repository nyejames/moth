//! Self-tests for composable integration-case selection.
//!
//! WHAT: protects exact metadata matching, tag conjunctions, and stable ordering.
//! WHY: selection must operate on retained case metadata rather than display text.

use super::super::runner::select_cases;
use super::super::{
    BackendId, ExpectedOutcome, SuccessExpectation, TestCaseSpec, TestRunnerOptions,
    WarningExpectation,
};
use std::path::PathBuf;

fn case(
    case_id: &str,
    display_name: &str,
    tags: &[&str],
    contract: Option<&str>,
    backend_id: BackendId,
) -> TestCaseSpec {
    TestCaseSpec {
        display_name: display_name.to_owned(),
        case_id: case_id.to_owned(),
        manifest_relative_path: case_id.to_owned(),
        fixture_root: PathBuf::from("."),
        tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
        contract: contract.map(str::to_owned),
        role: None,
        backend_id,
        entry_path: PathBuf::from("input/@entry.moth"),
        flags: Vec::new(),
        expected: ExpectedOutcome::Success(SuccessExpectation {
            warnings: WarningExpectation::Ignore,
            success_contract: None,
            artifact_assertions: Vec::new(),
            golden: Default::default(),
            rendered_output: Default::default(),
            artifacts_must_not_exist: Vec::new(),
        }),
    }
}

fn selected_display_names(cases: Vec<TestCaseSpec>, options: &TestRunnerOptions) -> Vec<String> {
    select_cases(cases, options)
        .into_iter()
        .map(|case| case.display_name)
        .collect()
}

fn tag_filter_cases() -> Vec<TestCaseSpec> {
    vec![
        case(
            "case_c",
            "case_c [html]",
            &["integration", "borrows", "diagnostics"],
            Some("language.case_c"),
            BackendId::Html,
        ),
        case(
            "case_c_borrows_only",
            "case_c_borrows_only [html]",
            &["integration", "borrows"],
            Some("language.case_c"),
            BackendId::Html,
        ),
        case(
            "case_c_diagnostics_only",
            "case_c_diagnostics_only [html]",
            &["integration", "diagnostics"],
            Some("language.case_c"),
            BackendId::Html,
        ),
        case(
            "case_c_neither_tag",
            "case_c_neither_tag [html]",
            &["integration", "language"],
            Some("language.case_c"),
            BackendId::Html,
        ),
        case(
            "case_c",
            "case_c [html_wasm]",
            &["integration", "borrows", "diagnostics"],
            Some("language.case_c"),
            BackendId::HtmlWasm,
        ),
        case(
            "case_d",
            "case_d [html]",
            &["integration", "borrows", "diagnostics"],
            Some("language.case_d"),
            BackendId::Html,
        ),
    ]
}

#[test]
fn selection_uses_exact_case_id_and_preserves_input_order() {
    let cases = vec![
        case(
            "case_a",
            "unrelated display name [html]",
            &["integration", "borrows"],
            Some("language.case_a"),
            BackendId::Html,
        ),
        case(
            "case_a_extra",
            "case_a_extra [html]",
            &["integration", "borrows"],
            Some("language.case_a"),
            BackendId::Html,
        ),
        case(
            "prefix_case_a_suffix",
            "prefix_case_a_suffix [html]",
            &["integration", "borrows"],
            Some("language.case_a"),
            BackendId::Html,
        ),
        case(
            "Case_A",
            "Case_A [html]",
            &["integration", "borrows"],
            Some("language.case_a"),
            BackendId::Html,
        ),
        case(
            "case_a_display_decoy",
            "case_a [html]",
            &["integration", "borrows"],
            Some("language.case_a"),
            BackendId::Html,
        ),
        case(
            "case_a",
            "case_a [html_wasm]",
            &["integration", "borrows"],
            Some("language.case_a"),
            BackendId::HtmlWasm,
        ),
    ];

    assert_eq!(
        selected_display_names(
            cases,
            &TestRunnerOptions {
                case_id: Some("case_a".to_owned()),
                ..TestRunnerOptions::default()
            },
        ),
        vec!["unrelated display name [html]", "case_a [html_wasm]"]
    );
}

#[test]
fn selection_uses_exact_contract_and_excludes_near_misses_and_missing_contract() {
    let cases = vec![
        case(
            "case_c",
            "case_c [html]",
            &["integration", "borrows", "diagnostics"],
            Some("language.case_c"),
            BackendId::Html,
        ),
        case(
            "case_c_prefix",
            "case_c_prefix [html]",
            &["integration", "borrows", "diagnostics"],
            Some("language.case_c.extra"),
            BackendId::Html,
        ),
        case(
            "case_c_substring",
            "case_c_substring [html]",
            &["integration", "borrows", "diagnostics"],
            Some("prefix.language.case_c.suffix"),
            BackendId::Html,
        ),
        case(
            "case_c_case",
            "case_c_case [html]",
            &["integration", "borrows", "diagnostics"],
            Some("Language.Case_C"),
            BackendId::Html,
        ),
        case(
            "case_c_none",
            "case_c_none [html]",
            &["integration", "borrows", "diagnostics"],
            None,
            BackendId::Html,
        ),
        case(
            "case_c",
            "case_c [html_wasm]",
            &["integration", "borrows", "diagnostics"],
            Some("language.case_c"),
            BackendId::HtmlWasm,
        ),
    ];

    assert_eq!(
        selected_display_names(
            cases,
            &TestRunnerOptions {
                contract: Some("language.case_c".to_owned()),
                ..TestRunnerOptions::default()
            },
        ),
        vec!["case_c [html]", "case_c [html_wasm]"]
    );
}

#[test]
fn repeated_tags_require_all_tags_without_other_filters() {
    assert_eq!(
        selected_display_names(
            tag_filter_cases(),
            &TestRunnerOptions {
                tag_filters: vec!["borrows".to_owned(), "diagnostics".to_owned()],
                ..TestRunnerOptions::default()
            },
        ),
        vec!["case_c [html]", "case_c [html_wasm]", "case_d [html]"]
    );
}

#[test]
fn repeated_tags_compose_as_logical_and_with_other_filters() {
    assert_eq!(
        selected_display_names(
            tag_filter_cases(),
            &TestRunnerOptions {
                tag_filters: vec!["borrows".to_owned(), "diagnostics".to_owned()],
                contract: Some("language.case_c".to_owned()),
                backend_filter: Some(BackendId::Html),
                ..TestRunnerOptions::default()
            },
        ),
        vec!["case_c [html]"]
    );
}

#[test]
fn selection_preserves_manifest_then_backend_order() {
    let cases = vec![
        case(
            "case_a",
            "unrelated display name [html]",
            &["integration", "borrows"],
            Some("language.case_a"),
            BackendId::Html,
        ),
        case(
            "case_a",
            "case_a [html_wasm]",
            &["integration", "borrows"],
            Some("language.case_a"),
            BackendId::HtmlWasm,
        ),
        case(
            "case_other_tag",
            "case_other_tag [html]",
            &["language"],
            Some("language.other"),
            BackendId::Html,
        ),
        case(
            "case_b",
            "case_b [html]",
            &["integration", "language"],
            Some("language.case_b"),
            BackendId::Html,
        ),
        case(
            "case_c",
            "case_c [html]",
            &["integration", "borrows", "diagnostics"],
            Some("language.case_c"),
            BackendId::Html,
        ),
    ];

    assert_eq!(
        selected_display_names(
            cases,
            &TestRunnerOptions {
                tag_filters: vec!["integration".to_owned()],
                ..TestRunnerOptions::default()
            },
        ),
        vec![
            "unrelated display name [html]",
            "case_a [html_wasm]",
            "case_b [html]",
            "case_c [html]",
        ]
    );
}
