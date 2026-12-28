//! Self-tests for canonical manifest parsing and fixture ordering.
//!
//! WHAT: protects manifest validation and its authoritative case order.
//! WHY: manifest metadata controls which canonical fixtures the runner executes.

use super::super::fixture::load_test_suite_from_root;
use super::super::manifest::parse_manifest_file;
use super::super::{CaseRole, EXPECT_FILE_NAME, INPUT_DIR_NAME, MANIFEST_FILE_NAME};
use std::fs;
use std::path::Path;

fn assert_manifest_kind(error: &super::super::errors::FixtureLoadError) {
    assert_eq!(
        error.kind,
        super::super::errors::FixtureLoadErrorKind::Manifest,
        "unexpected kind: {:?} ({error})",
        error.kind
    );
}

fn parse_manifest_source(
    _name: &str,
    source: &str,
) -> Result<Vec<super::super::ManifestCaseSpec>, super::super::errors::FixtureLoadError> {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let path = root.join(MANIFEST_FILE_NAME);
    fs::write(&path, source).expect("should write manifest");
    parse_manifest_file(&path)
}

fn write_success_fixture(root: &Path, case_name: &str) {
    let case_root = root.join(case_name);
    let input_root = case_root.join(INPUT_DIR_NAME);
    fs::create_dir_all(&input_root).expect("should create fixture input directory");
    fs::write(input_root.join("@entry.moth"), "[:ok]\n").expect("should write fixture source");
    fs::write(
        case_root.join(EXPECT_FILE_NAME),
        "[backends.html]\nmode = \"success\"\nwarnings = \"forbid\"\nsuccess_contract = \"acceptance_only\"\n",
    )
    .expect("should write expect file");
}

#[test]
fn rejects_manifest_case_without_tags() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    write_success_fixture(&root, "case");

    fs::write(
        root.join(MANIFEST_FILE_NAME),
        "[[case]]\nid = \"case\"\npath = \"case\"\n",
    )
    .expect("should write manifest");

    let Err(error) = load_test_suite_from_root(&root) else {
        panic!("manifest missing tags should be rejected");
    };
    assert_manifest_kind(&error);
    assert!(
        error.message.contains("missing required tags"),
        "unexpected: {error}"
    );
}

#[test]
fn rejects_manifest_case_with_unknown_role() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    write_success_fixture(&root, "case");

    fs::write(
        root.join(MANIFEST_FILE_NAME),
        "[[case]]\nid = \"case\"\npath = \"case\"\ntags = [\"coverage\"]\nrole = \"unknown\"\n",
    )
    .expect("should write manifest");

    let Err(error) = load_test_suite_from_root(&root) else {
        panic!("unknown manifest role should be rejected");
    };
    assert_manifest_kind(&error);
    assert!(error.message.contains("case"), "unexpected: {error}");
    assert!(error.message.contains("unknown"), "unexpected: {error}");
    assert!(error.message.contains("role"), "unexpected: {error}");
}

#[test]
fn parses_every_supported_manifest_role() {
    let supported_roles = [
        ("primary", CaseRole::Primary),
        ("boundary", CaseRole::Boundary),
        ("backend", CaseRole::Backend),
        ("adversarial", CaseRole::Adversarial),
        ("smoke", CaseRole::Smoke),
    ];

    for (spelling, expected) in supported_roles {
        assert_eq!(CaseRole::parse(spelling), Ok(expected));
    }
}

#[test]
fn retains_primary_manifest_case_without_contract_for_policy_evaluation() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    write_success_fixture(&root, "case");

    fs::write(
        root.join(MANIFEST_FILE_NAME),
        "[[case]]\nid = \"case\"\npath = \"case\"\ntags = [\"coverage\"]\nrole = \"primary\"\n",
    )
    .expect("should write manifest");

    let suite = load_test_suite_from_root(&root)
        .expect("cross-case primary policy should be evaluated after loading");
    assert_eq!(suite.cases[0].role, Some(CaseRole::Primary));
    assert_eq!(suite.cases[0].contract, None);
}

#[test]
fn rejects_manifest_case_with_empty_contract() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    write_success_fixture(&root, "case");

    fs::write(
        root.join(MANIFEST_FILE_NAME),
        "[[case]]\nid = \"case\"\npath = \"case\"\ntags = [\"coverage\"]\ncontract = \" \"\n",
    )
    .expect("should write manifest");

    let Err(error) = load_test_suite_from_root(&root) else {
        panic!("empty manifest contract should be rejected");
    };
    assert!(error.message.contains("case"), "unexpected: {error}");
    assert!(error.message.contains("empty"), "unexpected: {error}");
    assert!(error.message.contains("contract"), "unexpected: {error}");
}

#[test]
fn retains_duplicate_primary_contracts_for_policy_evaluation() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    write_success_fixture(&root, "case_a");
    write_success_fixture(&root, "case_b");

    fs::write(
        root.join(MANIFEST_FILE_NAME),
        "[[case]]\nid = \"case_a\"\npath = \"case_a\"\ntags = [\"coverage\"]\ncontract = \"language.example\"\nrole = \"primary\"\n\n[[case]]\nid = \"case_b\"\npath = \"case_b\"\ntags = [\"coverage\"]\ncontract = \"language.example\"\nrole = \"primary\"\n",
    )
    .expect("should write manifest");

    let suite = load_test_suite_from_root(&root)
        .expect("cross-case primary policy should be evaluated after loading");
    assert_eq!(suite.cases.len(), 2);
    assert_eq!(suite.cases[0].contract, Some("language.example".to_owned()));
    assert_eq!(suite.cases[1].contract, Some("language.example".to_owned()));
}

#[test]
fn permits_shared_contracts_for_distinct_non_primary_roles() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    write_success_fixture(&root, "case_a");
    write_success_fixture(&root, "case_b");

    fs::write(
        root.join(MANIFEST_FILE_NAME),
        "[[case]]\nid = \"case_a\"\npath = \"case_a\"\ntags = [\"coverage\"]\ncontract = \"language.example\"\nrole = \"boundary\"\n\n[[case]]\nid = \"case_b\"\npath = \"case_b\"\ntags = [\"coverage\"]\ncontract = \"language.example\"\nrole = \"backend\"\n",
    )
    .expect("should write manifest");

    let suite =
        load_test_suite_from_root(&root).expect("non-primary cases may share a semantic contract");
    assert_eq!(suite.cases.len(), 2);
    assert_eq!(suite.cases[0].role, Some(CaseRole::Boundary));
    assert_eq!(suite.cases[1].role, Some(CaseRole::Backend));
}

#[test]
fn retains_unclassified_manifest_metadata_as_optional() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    write_success_fixture(&root, "case");

    fs::write(
        root.join(MANIFEST_FILE_NAME),
        "[[case]]\nid = \"case\"\npath = \"case\"\ntags = [\"coverage\"]\n",
    )
    .expect("should write manifest");

    let suite = load_test_suite_from_root(&root).expect("unclassified case should load");
    let case = &suite.cases[0];
    assert_eq!(case.case_id, "case");
    assert_eq!(case.tags, vec!["coverage"]);
    assert_eq!(case.contract, None);
    assert_eq!(case.role, None);
}

#[test]
fn manifest_order_is_preserved_with_canonical_backend_order_per_case() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    // Reverse the authored tables to distinguish backend order from TOML source order.
    for name in ["case_a", "case_b"] {
        write_success_fixture(&root, name);
        fs::write(
            root.join(name).join(EXPECT_FILE_NAME),
            concat!(
                "[backends.html_wasm]\nmode = \"success\"\nwarnings = \"forbid\"\nsuccess_contract = \"acceptance_only\"\n",
                "[backends.html]\nmode = \"success\"\nwarnings = \"forbid\"\nsuccess_contract = \"acceptance_only\"\n",
            ),
        )
        .expect("should write backend matrix");
    }
    write_success_fixture(&root, "case_c");

    fs::write(
        root.join(MANIFEST_FILE_NAME),
        "[[case]]\nid = \"case_b\"\npath = \"case_b\"\ntags = [\"ordered\"]\n\n[[case]]\nid = \"case_a\"\npath = \"case_a\"\ntags = [\"ordered\"]\n\n[[case]]\nid = \"case_c\"\npath = \"case_c\"\ntags = [\"ordered\"]\n",
    )
    .expect("should write manifest");

    let suite = load_test_suite_from_root(&root).expect("suite should load");
    let names = suite
        .cases
        .iter()
        .map(|case| case.display_name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "case_b [html]",
            "case_b [html_wasm]",
            "case_a [html]",
            "case_a [html_wasm]",
            "case_c [html]",
        ]
    );
}

#[test]
fn manifest_must_declare_every_fixture_directory() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    write_success_fixture(&root, "case_a");
    write_success_fixture(&root, "case_b");

    fs::write(
        root.join(MANIFEST_FILE_NAME),
        "[[case]]\nid = \"case_a\"\npath = \"case_a\"\ntags = [\"coverage\"]\n",
    )
    .expect("should write manifest");

    let Err(error) = load_test_suite_from_root(&root) else {
        panic!("manifest should reject undeclared fixtures");
    };
    assert_manifest_kind(&error);
    assert!(
        error.message.contains("undeclared fixtures"),
        "unexpected error: {error}"
    );
}

#[test]
fn rejects_unsafe_manifest_case_paths() {
    let unsafe_paths = [
        "/outside",
        "../outside",
        "./case",
        "nested/../case",
        "nested/./case",
        "C:/outside",
    ];

    for unsafe_path in unsafe_paths {
        let result = parse_manifest_source(
            "manifest_unsafe_case_path",
            &format!("[[case]]\nid = \"case\"\npath = \"{unsafe_path}\"\ntags = [\"coverage\"]\n"),
        );
        let Err(error) = result else {
            panic!("unsafe manifest path should be rejected: {unsafe_path}");
        };
        assert_manifest_kind(&error);
        assert!(
            error.message.contains("invalid path"),
            "unexpected: {error}"
        );
        assert!(error.message.contains(unsafe_path), "unexpected: {error}");
    }
}

#[test]
fn rejects_padded_metadata_and_reserved_selector_prefixes() {
    let padding = "leading or trailing whitespace";
    let reserved = "must not start with '--'";
    let invalid_fields = [
        ("id", " case ", padding),
        ("path", " case ", padding),
        ("tags", " tag ", padding),
        ("contract", " contract ", padding),
        ("id", "--probe", reserved),
        ("tags", "--tagged", reserved),
        ("contract", "--contracted", reserved),
    ];

    for (field, value, reason) in invalid_fields {
        let source = match field {
            "tags" => format!("[[case]]\nid = \"case\"\npath = \"case\"\ntags = [\"{value}\"]\n"),
            "contract" => format!(
                "[[case]]\nid = \"case\"\npath = \"case\"\ntags = [\"coverage\"]\ncontract = \"{value}\"\n"
            ),
            "path" => {
                format!("[[case]]\nid = \"case\"\npath = \"{value}\"\ntags = [\"coverage\"]\n")
            }
            _ => {
                format!("[[case]]\n{field} = \"{value}\"\npath = \"case\"\ntags = [\"coverage\"]\n")
            }
        };
        let result = parse_manifest_source("manifest_invalid_metadata", &source);
        let Err(error) = result else {
            panic!("invalid manifest {field} should be rejected: {value:?}");
        };
        assert_manifest_kind(&error);
        assert!(error.message.contains(reason), "unexpected: {error}");
        assert!(error.message.contains(value), "unexpected: {error}");
    }
}

#[test]
fn rejects_duplicate_manifest_ids_with_distinct_paths() {
    let result = parse_manifest_source(
        "manifest_duplicate_ids",
        "[[case]]\nid = \"shared\"\npath = \"first\"\ntags = [\"coverage\"]\n\n[[case]]\nid = \"shared\"\npath = \"second\"\ntags = [\"coverage\"]\n",
    );
    let Err(error) = result else {
        panic!("duplicate manifest IDs should be rejected");
    };
    assert_manifest_kind(&error);
    assert!(
        error.message.contains("duplicate case id 'shared'"),
        "unexpected: {error}"
    );
}

#[test]
fn rejects_duplicate_manifest_tags() {
    let result = parse_manifest_source(
        "manifest_duplicate_tags",
        "[[case]]\nid = \"case\"\npath = \"case\"\ntags = [\"coverage\", \"coverage\"]\n",
    );
    let Err(error) = result else {
        panic!("duplicate manifest tags should be rejected");
    };
    assert_manifest_kind(&error);
    assert!(
        error.message.contains("duplicate tag 'coverage'"),
        "unexpected: {error}"
    );
}

#[test]
fn accepts_nested_manifest_path_and_preserves_metadata_order() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    write_success_fixture(&root, "nested/case");
    fs::write(
        root.join(MANIFEST_FILE_NAME),
        "[[case]]\nid = \"-case-id\"\npath = \"nested/case\"\ntags = [\"zeta-tag\", \"-alpha\"]\ncontract = \"-case.contract\"\n",
    )
    .expect("should write manifest");

    let suite = load_test_suite_from_root(&root).expect("nested manifest path should load");
    let case = &suite.cases[0];
    assert_eq!(case.manifest_relative_path, "nested/case");
    assert_eq!(case.case_id, "-case-id");
    assert_eq!(case.tags, ["zeta-tag", "-alpha"]);
    assert_eq!(case.contract.as_deref(), Some("-case.contract"));
}

#[cfg(unix)]
fn symlink_directory(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn symlink_directory(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(target, link)
}

#[cfg(any(unix, windows))]
#[test]
fn rejects_manifest_fixture_symlink_escape() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let _tmp_outside = tempfile::tempdir().expect("should create temp dir");
    let outside = _tmp_outside.path().to_path_buf();

    write_success_fixture(&outside, "case");
    let link = root.join("link");
    if symlink_directory(&outside.join("case"), &link).is_err() {
        return;
    }
    fs::write(
        root.join(MANIFEST_FILE_NAME),
        "[[case]]\nid = \"case\"\npath = \"link\"\ntags = [\"coverage\"]\n",
    )
    .expect("should write manifest");

    let Err(error) = load_test_suite_from_root(&root) else {
        panic!("fixture symlink escaping the suite root should be rejected");
    };
    assert_eq!(
        error.kind,
        super::super::errors::FixtureLoadErrorKind::PathBoundary,
        "symlink escape should be a path-boundary rejection: {error}"
    );
    assert!(
        error.message.contains("case") && error.message.contains("outside"),
        "unexpected: {error}"
    );

    fs::remove_dir_all(&root).expect("should clean up root");
}

#[cfg(any(unix, windows))]
#[test]
fn rejects_duplicate_canonical_fixture_root_through_in_suite_alias() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    write_success_fixture(&root, "case_a");

    let alias = root.join("alias");
    if symlink_directory(&root.join("case_a"), &alias).is_err() {
        return;
    }

    fs::write(
        root.join(MANIFEST_FILE_NAME),
        "[[case]]\nid = \"primary_case\"\npath = \"case_a\"\ntags = [\"coverage\"]\n\n[[case]]\nid = \"alias_case\"\npath = \"alias\"\ntags = [\"coverage\"]\n",
    )
    .expect("should write manifest");

    let Err(error) = load_test_suite_from_root(&root) else {
        panic!("duplicate canonical fixture root should be rejected");
    };
    assert_manifest_kind(&error);
    assert!(
        error.message.contains("primary_case")
            && error.message.contains("case_a")
            && error.message.contains("alias_case")
            && error.message.contains("alias"),
        "error must retain both conflicting case ids and authored paths: {error}"
    );
    assert!(
        error.message.contains("duplicate canonical fixture root"),
        "unexpected: {error}"
    );

    fs::remove_dir_all(&root).expect("should clean up root");
}
