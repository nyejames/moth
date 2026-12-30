//! Tests for the frontend-only `check` command flow.

#[cfg(feature = "timers")]
use super::CheckCommandReport;
#[cfg(feature = "timers")]
use super::run_check_for_tests;
use super::{
    CheckOutcome, check_completion, execute_check, execute_check_messages_with_record_limit,
    run_check_command,
};
use crate::build_system::build::{BuilderSelection, build_project};
use crate::compiler_frontend::Flag;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_errors::{CompilationOutcome, CompilationResult};
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::{DiagnosticDiscoveryStops, DiagnosticSeverity};
use crate::compiler_frontend::module_compilation::AST_RECOVERY_WORK_TOKENS;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::compiler_tests::test_fs::assert_path_missing;
use crate::compiler_tests::test_support::run_stack_budgeted_child;
use crate::projects::build_command::run_build_command;
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
#[cfg(feature = "timers")]
use crate::timing::{TimingMetric, start_benchmark_collection};
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(feature = "timers")]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(feature = "timers")]
use std::time::Duration;

/// The builder every check test compiles under.
fn test_project_builder() -> BuilderSelection {
    BuilderSelection::new(HtmlProjectBuilder::new())
}

fn diagnostic_reports<T>(messages: &CompilationResult<T>) -> &DiagnosticReportSet {
    match messages {
        Ok(CompilationOutcome::Success {
            warnings: Some(reports),
            ..
        })
        | Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { warnings: None, .. }) => {
            panic!("expected diagnostic reports")
        }
        Err(errors) => panic!("expected diagnostics, got infrastructure failure: {errors:?}"),
    }
}

fn has_errors(messages: &CompilationResult<()>) -> bool {
    match messages {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports.counts().errors > 0,
        Ok(CompilationOutcome::Success { .. }) => false,
        Err(_) => true,
    }
}

fn warning_count(messages: &CompilationResult<()>) -> usize {
    match messages {
        Ok(CompilationOutcome::Success { warnings, .. }) => warnings
            .as_ref()
            .map_or(0, |reports| reports.counts().warnings as usize),
        Ok(CompilationOutcome::Diagnosed(reports)) => reports.counts().warnings as usize,
        Err(_) => 0,
    }
}

/// Default page-project config with no diagnostic-limit overrides.
const DEFAULT_PAGE_CONFIG: &str = "[in project_name:docs]\n";

/// Page config that disables both error-count limits through typed `I32?` constants.
const UNLIMITED_PAGE_CONFIG: &str = "\
module_error_limit #I32? = none\n\
project_error_limit #I32? = none\n\n\
[in project_name:docs]\n\
[in max_errors_per_module, module_error_limit]\n\
[in max_errors_per_project, project_error_limit]\n";

/// Six independent ordinary bodies that each fail on an unknown value name.
///
/// The bodies are small enough that the 4096-token recovery work guard never fires before the
/// default five-error module allowance is reached.
const SIX_FAILING_ORDINARY_BODIES: &str = "\
first {  -> I32:
    return missing_one
}

second {  -> I32:
    return missing_two
}

third {  -> I32:
    return missing_three
}

fourth {  -> I32:
    return missing_four
}

fifth {  -> I32:
    return missing_five
}

sixth {  -> I32:
    return missing_six
}
";

#[test]
fn byte_encoding_html_check_accepts_reachable_linked_calls_without_selecting_wasm() {
    let (_temp, root) = write_page_project(
        "byte_encoding",
        "@codec encode\ndata ~[Byte] = []\nword U16 = 1\nencode(~data, word)\n",
    );
    fs::create_dir(root.join("codec")).expect("codec module directory");
    fs::write(
        root.join("codec/@mod.moth"),
        "T = INTEGER\n$export\nencode {bytes ~[Byte], value T:\n    ~bytes.push_le(value)\n}\n",
    )
    .expect("codec module source");

    let outcome = execute_check(
        root.to_str().unwrap(),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    assert!(
        !has_errors(&outcome.messages),
        "HTML check should not enforce Wasm-only exclusions: {:?}",
        outcome.messages
    );
}

#[test]
fn check_compiles_single_file_without_writing_artifacts() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let entry_file = root.join("main.moth");
    fs::write(&entry_file, "value = 1\n").expect("should write source file");

    let outcome = execute_check(
        entry_file
            .to_str()
            .expect("temp file path should be valid UTF-8 for this test"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    assert!(
        !has_errors(&outcome.messages),
        "single-file check should compile without errors"
    );
    assert_eq!(
        warning_count(&outcome.messages),
        0,
        "warning-free single-file input should produce no check warnings"
    );
    assert_eq!(
        fs::read_dir(&root).expect("should read temp root").count(),
        1,
        "check should not write output artifacts to the source folder"
    );
}

#[test]
fn single_file_check_uses_default_module_allowance_without_authored_config() {
    // `run_check_command` records command timing into the shared collector under `timers`.
    let _test_guard = crate::timing::lock_instrumentation_tests();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let entry_file = _temp.path().join("main.moth");
    fs::write(&entry_file, SIX_FAILING_ORDINARY_BODIES).expect("should write source file");

    let outcome = execute_check(
        entry_file
            .to_str()
            .expect("temp file path should be valid UTF-8 for this test"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    let reports = diagnostic_reports(&outcome.messages);
    assert_eq!(
        reports.counts().errors,
        5,
        "an authored config must not be required for the default module allowance"
    );
    assert_eq!(reports.counts().warnings, 0);
    assert!(
        reports
            .iter()
            .all(|(_, view)| view.descriptor().code == "MOTH-RULE-0034"),
        "every retained default-limit diagnostic keeps its independent body code"
    );
    assert!(
        outcome
            .discovery_stops
            .contains(DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE),
        "the default allowance must set the module stop flag"
    );
    assert_eq!(
        outcome.discovery_stops.stop_line().as_deref(),
        Some(
            "Diagnostic discovery stopped early (module error limit): later code was not checked."
        )
    );
}

#[test]
fn warning_capacity_failure_marks_check_completion_as_failed() {
    let warning_source = "\
value ~= \"hello\"
result ~= \"unset\"

if value {
    case \"hello\": ~result = \"one\"
    case \"hello\": ~result = \"two\"
    case \"hello\": ~result = \"three\"
    case \"hello\": ~result = \"four\"
    else: ~result = \"other\"
}

$runtime
[:pattern_unreachable_after_duplicate_literal_warning result=[result]]
";
    let (_temporary, root) = write_page_project("warning_capacity_failure", warning_source);
    let (messages, _) = execute_check_messages_with_record_limit(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
        2,
    );
    let outcome = CheckOutcome {
        messages,
        discovery_stops: DiagnosticDiscoveryStops::NONE,
    };
    let completion = check_completion(&outcome);

    assert_eq!(
        completion.status,
        crate::projects::ProjectCommandStatus::Failure
    );
    let Ok(CompilationOutcome::Diagnosed(reports)) = &outcome.messages else {
        panic!("warning capacity exhaustion should diagnose check completion");
    };
    assert_eq!(reports.counts().errors, 1);
    assert_eq!(reports.counts().warnings, 0);
    let codes = reports
        .iter()
        .map(|(_, view)| view.descriptor().code)
        .collect::<Vec<_>>();
    assert_eq!(codes, vec!["MOTH-SYNTAX-0037"]);
}

#[cfg(unix)]
#[test]
fn check_reports_missing_config_input_from_unselected_source() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let source_root = root.to_path_buf();
    fs::create_dir_all(&source_root).expect("should create source root");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n")
        .expect("should write config file");
    fs::write(source_root.join("@entry.moth"), "value = 1\n").expect("should write page source");
    fs::write(
        source_root.join("orphan.moth"),
        "$config\nrequired_value #Bool\n",
    )
    .expect("should write unselected config source");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    assert!(
        diagnostic_reports(&outcome.messages)
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, view)| view.reason_key() == Some("invalid_config.missing_config_input"))
    );
}

#[test]
fn check_rejects_unselected_runtime_template_as_non_root_source() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let source_root = root.to_path_buf();
    fs::create_dir_all(&source_root).expect("should create source root");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n")
        .expect("should write config file");
    fs::write(source_root.join("@entry.moth"), "value = 1\n").expect("should write page source");
    fs::write(source_root.join("helper.moth"), "$runtime\n[\"hello\"]\n")
        .expect("should write non-root source");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    assert!(
        diagnostic_reports(&outcome.messages)
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, view)| view.reason_key()
                == Some("invalid_template_directive.directive_not_allowed_here"))
    );
}

#[test]
fn check_compiles_unselected_same_module_source_closure() {
    let _temp = tempfile::tempdir().expect("should create temporary project");
    let root = _temp.path().to_path_buf();
    let source_root = root.to_path_buf();
    fs::create_dir_all(&source_root).expect("should create source root");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n")
        .expect("should write config file");
    fs::write(source_root.join("@entry.moth"), "value = 1\n").expect("should write page source");
    fs::write(
        source_root.join("orphan.moth"),
        "@helper identity\nconsume {value I32  -> I32:\n    return identity(value)\n}\n",
    )
    .expect("should write unselected consumer source");
    fs::write(
        source_root.join("helper.moth"),
        "identity {value I32  -> I32:\n    return value\n}\n",
    )
    .expect("should write unselected provider source");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    assert!(
        !has_errors(&outcome.messages),
        "same-module source closure should compile in check mode"
    );
}

/// WHAT: a content alias that resolves to a Moth source must be rejected at the authored file
///       value instead of binding the root file's own `content` declaration.
/// WHY:  the shared physical resolver admits aliases by canonical target, so a `.mtf` spelling
///       can hide a `.moth` kind mismatch unless resolution rejects it before admission.
#[cfg(unix)]
#[test]
fn check_rejects_a_content_alias_that_resolves_to_a_moth_source() {
    use std::os::unix::fs::symlink;

    let (_temp, root) = write_page_project("content_alias_moth", "content #= \"private\"\n");
    symlink("@entry.moth", root.join("alias.mtf")).expect("content alias should be created");
    fs::write(root.join("orphan.moth"), "body #= @alias.mtf::Content\n")
        .expect("should write check-only consumer");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    assert!(
        has_errors(&outcome.messages),
        "a Moth source cannot satisfy a content file value"
    );
    let rows = diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
    assert_eq!(
        rows.len(),
        1,
        "the alias rejection must own the only error: {rows:?}"
    );
    assert_eq!(rows[0].0, "MOTH-SYNTAX-0023");
    assert_eq!(rows[0].2, "orphan.moth");
    assert_eq!(rows[0].3, 1);
}

/// A path that reaches a Moth file has no value, whatever its spelling or selected representation.
///
/// WHY: the source index retains one visible spelling per physical file. Trusting that spelling
/// would hand out private source text when the alias sorts before the physical entry.
#[cfg(unix)]
#[test]
fn check_rejects_every_view_of_an_alias_to_a_moth_file() {
    use std::os::unix::fs::symlink;

    for (alias, selector) in [
        ("alias.mtf", "::Content"),
        ("safe.txt", ""),
        ("safe.txt", "::Utf8"),
        ("safe.txt", "::Bytes"),
        ("safe.txt", "::File()"),
        ("safe.txt", "::File(Utf8, Url)"),
    ] {
        let (_temp, root) = write_page_project("alias_to_moth", "value = 1\n");
        fs::write(root.join("helper.moth"), "helper #= 1\n")
            .expect("should write ordinary Moth helper");
        symlink("helper.moth", root.join(alias)).expect("alias should be created");
        fs::write(
            root.join("orphan.moth"),
            format!("body #= @{alias}{selector}\n"),
        )
        .expect("should write check-only consumer");

        let outcome = execute_check(
            root.to_str()
                .expect("temporary project path should be valid UTF-8"),
            &BuildConfigInputSet::new(),
            &test_project_builder(),
        );

        let rows =
            diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
        assert_eq!(rows.len(), 1, "{alias}{selector}: {rows:?}");
        assert_eq!(rows[0].0, "MOTH-SYNTAX-0023", "{alias}{selector}");
        assert_eq!(rows[0].1, Some("invalid_expression.moth_file_has_no_value"));
        assert_eq!(rows[0].2, "orphan.moth");
        assert_eq!(rows[0].3, 1);
    }
}

/// A pattern applies the rules of an exact path to its directory and to every member.
#[cfg(unix)]
#[test]
fn check_applies_exact_path_rules_to_a_pattern() {
    use std::os::unix::fs::symlink;

    type Setup = fn(&Path);
    let cases: [(&str, Setup, Option<&str>); 13] = [
        (
            "@d/*.txt::Utf8",
            |root| {
                symlink("../helper.moth", root.join("d/z.txt")).unwrap();
            },
            Some("invalid_expression.moth_file_has_no_value"),
        ),
        (
            "@d/*.txt",
            |root| {
                symlink("gone", root.join("d/z.txt")).unwrap();
            },
            Some("invalid_compile_time_path.missing_target"),
        ),
        (
            "@d/*.txt",
            |root| {
                symlink("/etc/hosts", root.join("d/z.txt")).unwrap();
            },
            Some("invalid_compile_time_path.escapes_symlink"),
        ),
        (
            "@d/*.txt",
            |root| {
                fs::write(root.join("d/CON.txt"), "").unwrap();
            },
            Some("invalid_compile_time_path.unportable_file_name"),
        ),
        (
            "@d/*.mtf::Content",
            |root| {
                symlink("a.txt", root.join("d/z.mtf")).unwrap();
            },
            Some("invalid_compile_time_path.content_kind_mismatch"),
        ),
        (
            "@child/*.txt",
            |_| {},
            Some("invalid_compile_time_path.escapes_module_boundary"),
        ),
        (
            "@_hidden/*.txt",
            |_| {},
            Some("invalid_compile_time_path.hidden_path"),
        ),
        (
            "@gone/*.txt",
            |_| {},
            Some("invalid_compile_time_path.missing_target"),
        ),
        (
            "@d/\"a.txt\"/*.txt",
            |_| {},
            Some("invalid_compile_time_path.target_not_directory"),
        ),
        (
            "@d/*.moth",
            |_| {},
            Some("invalid_expression.moth_file_has_no_value"),
        ),
        // Neither a directory nor a linked directory is a file, whatever its name.
        (
            "@d/*.txt",
            |root| {
                fs::create_dir(root.join("d/y.txt")).unwrap();
                symlink("y.txt", root.join("d/z.txt")).unwrap();
            },
            None,
        ),
        ("@d/*.zip::File(Url, Bytes)", |_| {}, None),
        ("@d/*.mtf::Content", |_| {}, None),
    ];
    for (selection, setup, reason) in cases {
        let (_temp, root) = write_page_project("pattern", &format!("files #= {selection}\n"));
        for directory in ["d", "child", "_hidden"] {
            fs::create_dir(root.join(directory)).expect("should create directory");
        }
        fs::write(root.join("helper.moth"), "helper #= 1\n").expect("should write helper");
        fs::write(root.join("child/@mod.moth"), "").expect("should write child root");
        fs::write(root.join("d/a.txt"), "a").expect("should write member");
        setup(&root);

        let outcome = execute_check(
            root.to_str()
                .expect("temporary project path should be valid UTF-8"),
            &BuildConfigInputSet::new(),
            &test_project_builder(),
        );

        let Some(reason) = reason else {
            assert!(!has_errors(&outcome.messages), "{selection}");
            continue;
        };
        let rows =
            diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
        assert_eq!(rows.len(), 1, "{selection}: {rows:?}");
        assert_eq!((rows[0].1, rows[0].3), (Some(reason), 1), "{selection}");
    }
}

/// A byte collection is charged like any other constant, so a large file reports the limit at the
/// path. Its text and metadata stay cheap.
#[test]
fn check_charges_selected_bytes_to_the_constant_budget() {
    for (selector, code) in [
        ("::Bytes", Some("MOTH-RULE-0053")),
        ("::File(Utf8, Bytes)", Some("MOTH-RULE-0053")),
        ("::Utf8", None),
        ("::File(Url)", None),
    ] {
        let source = format!("small #= @small.dat::Bytes\ndata #= @large.dat{selector}\n");
        let (_temp, root) = write_page_project("large_file", &source);
        fs::write(root.join("small.dat"), "ok").expect("should write small file");
        fs::write(root.join("large.dat"), vec![b'a'; 1_100_000]).expect("should write large file");

        let outcome = execute_check(
            root.to_str()
                .expect("temporary project path should be valid UTF-8"),
            &BuildConfigInputSet::new(),
            &test_project_builder(),
        );

        let Some(code) = code else {
            assert!(!has_errors(&outcome.messages), "{selector}");
            continue;
        };
        let rows =
            diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
        assert_eq!(rows.len(), 1, "{selector}: {rows:?}");
        assert_eq!((rows[0].0, rows[0].3), (code, 2), "{selector}");
    }
}

/// Every value takes the kind of the physical file, whatever other links in the module are named.
#[cfg(unix)]
#[test]
fn check_takes_a_linked_file_kind_from_its_physical_name() {
    use std::os::unix::fs::symlink;

    for (selected, error) in [
        ("plain.txt", None),
        ("plain.txt::Utf8", None),
        ("alias.mtf::Utf8", None),
        ("node_modules/guide.mtf::Utf8", None),
        (
            "alias.mtf::Content",
            Some("invalid_compile_time_path.content_kind_mismatch"),
        ),
        (
            "node_modules/guide.mtf::Content",
            Some("invalid_compile_time_path.excluded_directory"),
        ),
    ] {
        let (_temp, root) = write_page_project("linked_kind", &format!("value #= @{selected}\n"));
        fs::write(root.join("plain.txt"), "plain").expect("should write plain file");
        symlink("plain.txt", root.join("alias.mtf")).expect("should link content name");
        symlink("plain.txt", root.join("old.moth")).expect("should link Moth name");
        fs::create_dir(root.join("node_modules")).expect("should create skipped directory");
        fs::write(root.join("node_modules/guide.mtf"), "guide").expect("should write skipped file");

        let outcome = execute_check(
            root.to_str()
                .expect("temporary project path should be valid UTF-8"),
            &BuildConfigInputSet::new(),
            &test_project_builder(),
        );
        let Some(reason) = error else {
            assert!(!has_errors(&outcome.messages), "{selected}");
            continue;
        };
        let rows =
            diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
        assert_eq!(rows.len(), 1, "{selected}: {rows:?}");
        assert_eq!(rows[0].1, Some(reason), "{selected}");
    }
}

#[test]
fn resource_root_single_file_reports_the_first_provider_failure_before_a_later_miss() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("drawing.js"), [0xff]).unwrap();
    let entry = root.join("single.moth");
    fs::write(&entry, "@drawing.js as drawing\n@missing.js as missing\n").unwrap();
    let outcome = execute_check(
        entry.to_str().unwrap(),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    let rows = diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, root);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].0, "MOTH-IMPORT-0022");
    assert_eq!(rows[0].1, Some("invalid_external_module.non_utf8_source"));
    assert_eq!(rows[0].2, "single.moth");
    assert_eq!(rows[0].3, 1);
}

#[cfg(unix)]
#[test]
fn resource_root_single_file_preserves_bounded_claims_and_rejects_whole_collections() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("posts")).unwrap();
    fs::write(root.join("settings.txt"), "config").unwrap();
    fs::write(root.join("posts/a.mtf"), "[\"unterminated").unwrap();
    fs::write(root.join("posts/z.mtf"), "private").unwrap();
    let config = root.join("posts/@config.moth");
    for (entry, target, selected) in [
        ("@entry.moth", "../settings.txt", "@settings.txt::Utf8"),
        ("single.moth", "z.mtf", "@posts/*.mtf::Content"),
    ] {
        std::os::unix::fs::symlink(target, &config).unwrap();
        let path = root.join(entry);
        fs::write(&path, format!("body #= {selected}\n")).unwrap();
        let outcome = execute_check(
            path.to_str().unwrap(),
            &BuildConfigInputSet::new(),
            &test_project_builder(),
        );
        let rows = diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, root);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(
            rows[0].1,
            Some("invalid_compile_time_path.reserved_config_file"),
            "{selected}"
        );
        fs::remove_file(&config).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn resource_root_single_file_rejects_late_config_claims_before_reading_any_member() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("regular")).unwrap();
    fs::create_dir(root.join("posts")).unwrap();
    fs::write(root.join("regular/logo.svg"), "logo").unwrap();
    fs::write(root.join("posts/a.mtf"), "[\"broken").unwrap();
    fs::write(root.join("posts/z.mtf"), [0xff]).unwrap();
    std::os::unix::fs::symlink("../posts/z.mtf", root.join("regular/@config.moth")).unwrap();
    let entry = root.join("single.moth");
    for selected in ["@posts/*.mtf::Content", "@posts/z.mtf::Utf8"] {
        for logo_first in [true, false] {
            let mut lines = [
                format!("draft #= {selected}"),
                "logo #= @regular/logo.svg".to_owned(),
            ];
            if logo_first {
                lines.reverse();
            }
            fs::write(&entry, lines.join("\n")).unwrap();
            let outcome = execute_check(
                entry.to_str().unwrap(),
                &BuildConfigInputSet::new(),
                &test_project_builder(),
            );
            let rows =
                diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, root);
            assert_eq!(rows.len(), 1, "{rows:?}");
            assert_eq!(
                rows[0].1,
                Some("invalid_compile_time_path.reserved_config_file"),
                "{rows:?}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn resource_root_dependency_claim_rejects_a_queued_helper_at_its_import() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir(root.join("regular")).unwrap();
    fs::write(root.join("regular/helper.moth"), "other #= 1\n").unwrap();
    fs::write(root.join("private.moth"), [0xff]).unwrap();
    std::os::unix::fs::symlink("../private.moth", root.join("regular/@config.moth")).unwrap();
    let entry = root.join("main.moth");
    for (imports, line) in [
        ("@private value\n@regular/helper other\n", 1),
        ("@regular/helper other\n@private value\n", 2),
    ] {
        fs::write(&entry, imports).unwrap();
        let outcome = execute_check(
            entry.to_str().unwrap(),
            &BuildConfigInputSet::new(),
            &test_project_builder(),
        );
        let rows =
            diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].0, "MOTH-IMPORT-0015", "{rows:?}");
        assert_eq!(rows[0].3, line, "{rows:?}");
    }

    // A different source can expose the claim before or after the helper is prepared.
    fs::write(root.join("private.moth"), "value #= 1\n").unwrap();
    fs::write(root.join("regular/logo.svg"), "logo").unwrap();
    fs::write(root.join("bridge.moth"), "logo #= @regular/logo.svg\n").unwrap();
    for (imports, line) in [
        ("@private value\n@bridge logo\n", 1),
        ("@bridge logo\n@private value\n", 2),
    ] {
        fs::write(&entry, imports).unwrap();
        let outcome = execute_check(
            entry.to_str().unwrap(),
            &BuildConfigInputSet::new(),
            &test_project_builder(),
        );
        let rows =
            diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].0, "MOTH-IMPORT-0015", "{rows:?}");
        assert_eq!(rows[0].2, "main.moth");
        assert_eq!(rows[0].3, line, "{rows:?}");
    }
}

#[cfg(unix)]
#[test]
fn resource_root_dependency_probes_close_a_content_collection_before_admission() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir(root.join("regular")).unwrap();
    fs::create_dir(root.join("posts")).unwrap();
    fs::write(root.join("regular/helper.moth"), "value #= 1\n").unwrap();
    fs::write(root.join("posts/a.mtf"), [0xff]).unwrap();
    fs::write(root.join("posts/z.mtf"), "config").unwrap();
    std::os::unix::fs::symlink("../posts/z.mtf", root.join("regular/@config.moth")).unwrap();
    let entry = root.join("main.moth");
    fs::write(
        &entry,
        "@regular/helper value\ndraft #= @posts/*.mtf::Content\n[:[value]]\n",
    )
    .unwrap();
    let outcome = execute_check(
        entry.to_str().unwrap(),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    let reports = diagnostic_reports(&outcome.messages);
    assert!(
        reports
            .iter()
            .any(|(_, view)| view.reason_key()
                == Some("invalid_compile_time_path.reserved_config_file")),
        "{reports:?}"
    );
}

#[cfg(unix)]
#[test]
fn resource_root_encountered_config_cannot_promote_its_target_to_an_entry() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir(root.join("regular")).unwrap();
    fs::write(root.join("regular/logo.svg"), "logo").unwrap();
    let entry = root.join("main.moth");
    fs::write(&entry, "[:[@regular/logo.svg]]\n").unwrap();
    std::os::unix::fs::symlink("../main.moth", root.join("regular/@config.moth")).unwrap();
    let outcome = execute_check(
        entry.to_str().unwrap(),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    let reports = diagnostic_reports(&outcome.messages);
    let (report, diagnostic) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .unwrap();
    assert_eq!(
        diagnostic.reason_key(),
        Some("invalid_config.config_file_selected_as_entry")
    );
    let directory = portable_path_text(root.join("regular"));
    assert!(
        diagnostic
            .string_ids()
            .iter()
            .any(|id| report.context().strings().resolve(*id) == directory)
    );
}

#[cfg(unix)]
#[test]
fn resource_root_bounded_config_target_cannot_shadow_a_builder_import() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("nested")).unwrap();
    fs::write(root.join("builder.moth"), "not a helper {").unwrap();
    std::os::unix::fs::symlink("../builder.moth", root.join("nested/@config.moth")).unwrap();
    fs::write(root.join("nested/helper.moth"), "").unwrap();
    std::os::unix::fs::symlink("nested/helper.moth", root.join("z.moth")).unwrap();
    for name in ["main.moth", "@entry.moth"] {
        let entry = root.join(name);
        fs::write(&entry, "@builder/web/site Route\n[:page]\n").unwrap();
        let outcome = execute_check(
            entry.to_str().unwrap(),
            &BuildConfigInputSet::new(),
            &test_project_builder(),
        );
        assert!(!has_errors(&outcome.messages), "{name}");
        fs::remove_file(entry).unwrap();
        if name == "main.moth" {
            fs::remove_file(root.join("z.moth")).unwrap();
        }
    }
}

#[cfg(unix)]
#[test]
fn resource_root_single_file_check_withdraws_a_queued_collection_as_a_unit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("regular")).unwrap();
    fs::create_dir(root.join("posts")).unwrap();
    fs::write(root.join("regular/logo.svg"), "logo").unwrap();
    fs::write(root.join("bridge.mtf"), "[@regular/logo.svg]").unwrap();
    fs::write(root.join("posts/a.mtf"), "[from title = \"unterminated]").unwrap();
    fs::write(root.join("posts/z.mtf"), "config").unwrap();
    std::os::unix::fs::symlink("../posts/z.mtf", root.join("regular/@config.moth")).unwrap();
    let entry = root.join("single.moth");
    let body = "bridge #= @bridge.mtf::Content\nposts #= @posts/*.mtf::Content\n";
    for independent in [false, true] {
        let extra = if independent {
            "own #= @posts/a.mtf::Content\n"
        } else {
            ""
        };
        fs::write(&entry, format!("{body}{extra}")).unwrap();
        let outcome = execute_check(
            entry.to_str().unwrap(),
            &BuildConfigInputSet::new(),
            &test_project_builder(),
        );
        let rows = diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, root);
        assert_eq!(rows.len(), 1, "{rows:?}");
        if independent {
            assert_eq!(rows[0].2, "posts/a.mtf", "{rows:?}");
        } else {
            assert_eq!(
                rows[0].1,
                Some("invalid_compile_time_path.reserved_config_file"),
                "{rows:?}"
            );
            assert_eq!(rows[0].3, 2);
        }
    }
}

/// A single-file entry stays Moth source when its own name links to a file with another extension.
#[cfg(unix)]
#[test]
fn check_protects_a_linked_single_file_entry() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("should create temp dir");
    fs::write(temp.path().join("body.txt"), "source #= @body.txt::Utf8\n")
        .expect("should write entry target");
    symlink("body.txt", temp.path().join("standalone.moth")).expect("should link entry");

    let outcome = execute_check(
        temp.path()
            .join("standalone.moth")
            .to_str()
            .expect("temporary path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    let rows =
        diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, temp.path());
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].1, Some("invalid_expression.moth_file_has_no_value"));
}

/// A record stores its content, so content that still needs slot values is refused at the path.
#[test]
fn check_refuses_open_content_in_a_file_record() {
    let source = "applied #= [@open.mtf::Content: b]\nfile #= @open.mtf::File(Content)\n";
    let (_temp, root) = write_page_project("open_content", source);
    fs::write(root.join("open.mtf"), "a[from]c").expect("should write open content");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    let rows = diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].0, rows[0].3), ("MOTH-SYNTAX-0022", 2));
}

/// WHAT: a `.moth` alias whose physical target is an ordinary `.mtf` helper must not poison a
///       direct `@helper.mtf` content reference.
/// WHY:  the alias spelling must not decide the physical file's kind; otherwise the guard rejects
///       a valid template as a Moth file depending on alias sort order.
#[cfg(unix)]
#[test]
fn check_accepts_a_template_helper_reached_through_a_moth_alias() {
    use std::os::unix::fs::symlink;

    let (_temp, root) = write_page_project("content_alias_template_helper", "value = 1\n");
    fs::write(root.join("template.mtf"), "[:accepted]\n")
        .expect("should write ordinary template helper");
    symlink("template.mtf", root.join("alias.moth"))
        .expect("template Moth alias should be created");
    fs::write(root.join("orphan.moth"), "body #= @template.mtf::Content\n")
        .expect("should write check-only consumer");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    assert!(
        !has_errors(&outcome.messages),
        "the physical `.mtf` helper must satisfy the content reference"
    );
    assert!(
        matches!(outcome.messages, Ok(CompilationOutcome::Success { .. })),
        "the `.moth` alias must not turn the template into a Moth target"
    );
}

/// WHAT: a `.mtf` alias whose physical target is a provider-owned `.js` input must report a typed
///       compile-time path diagnostic instead of an internal index invariant.
/// WHY:  the physical provider entry owns the bytes; admitting it as content reaches
///       `indexed_source` with a non-compiler-semantic row and blames the compiler for user source.
#[cfg(unix)]
#[test]
fn check_rejects_a_content_alias_to_a_provider_owned_source() {
    use std::os::unix::fs::symlink;

    let (_temp, root) = write_page_project("content_alias_provider_owned", "value = 1\n");
    fs::write(root.join("drawing.js"), "export const drawing = 1;\n")
        .expect("should write provider source");
    symlink("drawing.js", root.join("alias.mtf"))
        .expect("provider content alias should be created");
    fs::write(root.join("orphan.moth"), "body #= @alias.mtf::Content\n")
        .expect("should write check-only consumer");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    let rows = diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
    assert_eq!(
        rows.len(),
        1,
        "the provider-target rejection must own the only error: {rows:?}"
    );
    assert_eq!(rows[0].0, "MOTH-RULE-0063");
    assert_eq!(
        rows[0].1,
        Some("invalid_compile_time_path.content_kind_mismatch")
    );
    assert_eq!(rows[0].2, "orphan.moth");
    assert_eq!(rows[0].3, 1);
}

/// WHAT: eager content-preparation errors keep source-index precedence when deeper content is
///       discovered from an earlier file.
/// WHY:  the unified worklist must not turn a breadth-first discovery order into diagnostic
///       precedence; the lowest pending source index owns the first reported failure.
#[test]
fn check_reports_eager_nested_template_errors_in_source_index_order() {
    let (_temp, root) = write_page_project("nested_template_precedence", "value = 1\n");
    fs::write(
        root.join("orphan.moth"),
        "first #= @a.mtf::Content\nsecond #= @z.mtf::Content\n",
    )
    .expect("should write check-only consumer");
    fs::write(root.join("a.mtf"), "[@b.mtf::Content]\n").expect("should write first hop");
    fs::write(root.join("b.mtf"), "[@./x name]\n").expect("should write earlier failing content");
    fs::write(root.join("z.mtf"), "[@./y name]\n").expect("should write later failing content");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    let rows = diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
    assert_eq!(
        rows.len(),
        1,
        "the first eager preparation failure aborts the unit: {rows:?}"
    );
    assert_eq!(rows[0].0, "MOTH-IMPORT-0016");
    assert_eq!(
        rows[0].2, "b.mtf",
        "source-index precedence must surface the deeper earlier source"
    );
    assert_eq!(rows[0].3, 1);
}

/// WHAT: a hidden target reached from a nested `.mtf` keeps the ordinary hidden-path diagnostic.
/// WHY:  nested content preview runs the same physical resolver, so discovery must report the
///       authored path rather than enqueue an excluded source or fail internally.
#[test]
fn check_rejects_a_hidden_target_reached_from_a_nested_template() {
    let (_temp, root) = write_page_project("nested_template_hidden", "value = 1\n");
    fs::create_dir_all(root.join("_private")).expect("should create hidden directory");
    fs::write(root.join("orphan.moth"), "body #= @outer.mtf::Content\n")
        .expect("should write check-only consumer");
    fs::write(root.join("outer.mtf"), "[@_private/inner.mtf::Content]\n")
        .expect("should write hidden-targeting template");
    fs::write(root.join("_private/inner.mtf"), "[:hidden]\n").expect("should write hidden content");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    let rows = diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
    assert_eq!(
        rows.len(),
        1,
        "the hidden target must be the only error: {rows:?}"
    );
    assert_eq!(rows[0].0, "MOTH-RULE-0063");
    assert_eq!(rows[0].1, Some("invalid_compile_time_path.hidden_path"));
    assert_eq!(rows[0].2, "outer.mtf");
    assert_eq!(rows[0].3, 1);
}

/// WHAT: a target owned by another module reached from a nested `.mtf` keeps the ordinary
///       module-boundary diagnostic.
/// WHY:  the unified worklist admits sources by ownership; a nested content level must reject a
///       foreign target through the resolver instead of publishing it as job-local content.
#[test]
fn check_rejects_a_foreign_target_reached_from_a_nested_template() {
    let (_temp, root) = write_page_project("nested_template_foreign", "value = 1\n");
    let second = root.join("second");
    fs::create_dir_all(&second).expect("should create foreign module directory");
    fs::write(second.join("@mod.moth"), "value #= 1\n").expect("should write foreign module root");
    fs::write(second.join("inner.mtf"), "[:other]\n").expect("should write foreign content");
    fs::write(root.join("orphan.moth"), "body #= @outer.mtf::Content\n")
        .expect("should write check-only consumer");
    fs::write(root.join("outer.mtf"), "[@second/inner.mtf::Content]\n")
        .expect("should write foreign-targeting template");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    let rows = diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
    assert_eq!(
        rows.len(),
        1,
        "the foreign target must be the only error: {rows:?}"
    );
    assert_eq!(rows[0].0, "MOTH-RULE-0063");
    assert_eq!(
        rows[0].1,
        Some("invalid_compile_time_path.escapes_module_boundary")
    );
    assert_eq!(rows[0].2, "outer.mtf");
    assert_eq!(rows[0].3, 1);
}

/// WHAT: check-only discovery must leave the canonical artefact byte-identical and must not add
///       the orphan-only provider's rendered content.
/// WHY:  nested template provider discovery mutates only transient job state; a build after
///       `moth check` must reproduce the same canonical page.
#[test]
fn check_only_provider_discovery_does_not_change_the_canonical_artefact() {
    let (_temp, root) = write_page_project("check_only_artefact", "$runtime\n[:entry-only]\n");
    fs::write(
        root.join("@config.moth"),
        "[in project_name:docs]\n[in dev_output:dev]\n[in release_output:release]\n",
    )
    .expect("should write config with explicit output roots");
    write_nested_template_provider_module(&root);
    fs::write(root.join("orphan.moth"), "body #= @outer.mtf::Content\n")
        .expect("should write check-only consumer");
    fs::write(root.join("outer.mtf"), "[@inner.mtf::Content]\n")
        .expect("should write first nested template");
    fs::write(root.join("inner.mtf"), "[@child/forms button(\"mtf\")]\n")
        .expect("should write provider-selecting template");

    let builder = test_project_builder();
    let artefact_path = root.join("_dev").join("index.html");

    let build_once = || {
        let completion = run_build_command(
            &builder,
            root.to_str()
                .expect("temporary project path should be valid UTF-8"),
            &[],
            &BuildConfigInputSet::new(),
            &root,
            |_| {},
        );
        assert_eq!(
            completion.status,
            crate::projects::ProjectCommandStatus::Success,
            "the canonical build should succeed"
        );
        fs::read_to_string(&artefact_path).expect("the canonical artefact should be readable")
    };

    let _test_guard = crate::timing::lock_instrumentation_tests();
    let before = build_once();
    assert!(
        before.contains("entry-only"),
        "the canonical artefact should render the entry"
    );
    assert!(
        !before.contains("button"),
        "the orphan-only provider output must stay outside the canonical artefact"
    );

    let check_outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    assert!(
        !has_errors(&check_outcome.messages),
        "check must accept the orphan-only provider chain"
    );
    assert_eq!(
        fs::read_to_string(&artefact_path).expect("check must leave the artefact in place"),
        before,
        "check must not change the canonical artefact"
    );
    assert_eq!(
        build_once(),
        before,
        "a build after check must reproduce the canonical artefact"
    );
}

/// Writes the `@forms` routed const-function provider used by the nested-template check fixtures.
fn write_nested_template_provider_module(root: &Path) {
    let child = root.join("child");
    fs::create_dir_all(child.join("forms")).expect("should create provider module directories");
    fs::write(
        child.join("@mod.moth"),
        "@forms/helper suffix\n\n$export @forms\nbutton #{label String  -> String:\n    return [:button:[label]:[suffix]]\n}\n",
    )
    .expect("should write provider root");
    fs::write(
        child.join("forms").join("helper.moth"),
        "suffix #= \"private\"\n",
    )
    .expect("should write provider helper");
}

/// WHAT: an unselected owned source whose template chain selects a routed cross-module member
///       must pass `moth check` without affecting the canonically reached entry.
/// WHY:  check-only discovery used to skip qualified provider occurrences in nested `.mtf`
///       content, so the deferred job reported a missing target that a canonical build resolves.
#[test]
fn check_accepts_a_nested_template_provider_selection_from_an_unselected_source() {
    let (_temp, root) = write_page_project("nested_template_provider", "value = 1\n");
    write_nested_template_provider_module(&root);
    let shared = root.join("shared");
    fs::create_dir_all(&shared).expect("should create project-local package directory");
    fs::write(
        shared.join("@package.moth"),
        "$export @validation\nfield #= \"field\"\n",
    )
    .expect("should write project-local package");
    fs::write(root.join("orphan.moth"), "body #= @outer.mtf::Content\n")
        .expect("should write check-only consumer");
    fs::write(root.join("outer.mtf"), "[@inner.mtf::Content]\n")
        .expect("should write first nested template");
    // The nested head selects one cross-module provider member and one project-local support
    // package member. A project-local support package resolves as a cross-module binding, so this
    // case covers both provider kinds without claiming the registered source-package effect; the
    // dedicated Stage 0 test covers that effect with a builder-registered package root.
    fs::write(
        root.join("inner.mtf"),
        "[@child/forms button(\"mtf\")]\n\n[@shared/validation field]\n",
    )
    .expect("should write provider-selecting template");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    assert!(
        !has_errors(&outcome.messages),
        "a nested template provider selection must compile in check mode"
    );
}

/// WHAT: a nested template head selecting a member the provider does not export must report the
///       ordinary public-surface diagnostic at the authored reference.
/// WHY:  a missing check-only provider binding would instead surface as `missing_import_target`,
///       which misnames the cause and the file the author has to fix.
#[test]
fn check_reports_a_missing_nested_template_member_by_public_surface() {
    let (_temp, root) = write_page_project("nested_template_missing_member", "value = 1\n");
    write_nested_template_provider_module(&root);
    fs::write(root.join("orphan.moth"), "body #= @intro.mtf::Content\n")
        .expect("should write check-only consumer");
    fs::write(
        root.join("intro.mtf"),
        "[@child/forms nonexistent(\"mtf\")]\n",
    )
    .expect("should write provider-selecting template");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    assert!(
        has_errors(&outcome.messages),
        "a non-exported member must be rejected"
    );
    let rows = diagnostic_identity_sequence(&outcome.messages, DiagnosticSeverity::Error, &root);
    assert_eq!(
        rows.len(),
        1,
        "the missing member must own the only error: {rows:?}"
    );
    assert_eq!(rows[0].0, "MOTH-IMPORT-0011");
    assert_eq!(
        rows[0].2, "intro.mtf",
        "the diagnostic must name the authored template"
    );
    assert_eq!(
        rows[0].3, 1,
        "the diagnostic must sit on the authored reference line"
    );
}

/// WHAT: mutually dependent nested templates must terminate and report the circular dependency on
///       every repeated check with identical ordered identity.
/// WHY:  authored content edges now join the check-only source closure, so a cycle must reuse the
///       canonical dependency-cycle diagnostic rather than loop, panic or lose its binding.
#[test]
fn check_reports_a_nested_template_cycle_deterministically() {
    let (_temp, root) = write_page_project("nested_template_cycle", "value = 1\n");
    write_nested_template_provider_module(&root);
    fs::write(root.join("orphan.moth"), "body #= @a.mtf::Content\n")
        .expect("should write check-only consumer");
    fs::write(root.join("a.mtf"), "[@b.mtf::Content]\n").expect("should write first cycle member");
    fs::write(
        root.join("b.mtf"),
        "[@a.mtf::Content]\n\n[@child/forms button(\"mtf\")]\n",
    )
    .expect("should write second cycle member");

    let first = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    let second = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );

    let first_rows =
        diagnostic_identity_sequence(&first.messages, DiagnosticSeverity::Error, &root);
    let second_rows =
        diagnostic_identity_sequence(&second.messages, DiagnosticSeverity::Error, &root);
    assert_eq!(
        first_rows, second_rows,
        "repeated check must retain identical ordered cycle diagnostics"
    );
    assert!(
        !first_rows.is_empty(),
        "the circular template dependency must be rejected"
    );
    assert!(
        first_rows.iter().all(|row| row.0 == "MOTH-RULE-0033"),
        "the cycle must stay in the circular-dependency family: {first_rows:?}"
    );
}

/// Check records its bootstrap and frontend boundaries in owner order.
#[cfg(feature = "timers")]
#[test]
fn successful_check_finishes_bootstrap_before_frontend() {
    let _test_guard = crate::timing::lock_instrumentation_tests();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let entry_file = root.join("main.moth");
    fs::write(&entry_file, "value = 1\n").expect("should write source file");

    let timing_session = start_benchmark_collection(true).expect("timing session should start");
    let outcome = execute_check(
        entry_file
            .to_str()
            .expect("temporary path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    let snapshot = timing_session.finish();

    assert!(!has_errors(&outcome.messages));
    assert_timing_sequence(
        &snapshot,
        &[
            TimingMetric::BuildBootstrapTotal,
            TimingMetric::BuildFrontendTotal,
        ],
    );
}

/// Config AST stages use their dedicated v1 identities and finish in owner order.
#[cfg(feature = "timers")]
#[test]
fn config_ast_timers_use_dedicated_identities() {
    let _test_guard = crate::timing::lock_instrumentation_tests();
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let source_root = root.to_path_buf();
    fs::create_dir_all(&source_root).expect("should create source root");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n")
        .expect("should write config file");
    fs::write(source_root.join("@entry.moth"), "value = 1\n").expect("should write source file");

    let timing_session = start_benchmark_collection(true).expect("timing session should start");
    let outcome = execute_check(
        root.to_str().expect("temporary path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    let snapshot = timing_session.finish();

    assert!(!has_errors(&outcome.messages));
    assert_timing_sequence(
        &snapshot,
        &[
            TimingMetric::ConfigAstTotal,
            TimingMetric::ConfigAstEnvironment,
            TimingMetric::ConfigAstEmit,
            TimingMetric::ConfigAstFinalise,
        ],
    );
}

#[cfg(feature = "timers")]
fn assert_timing_sequence(
    snapshot: &crate::timing::BenchmarkObservationSnapshot,
    expected_metrics: &[TimingMetric],
) {
    let positions = expected_metrics
        .iter()
        .map(|metric| {
            snapshot
                .timings
                .iter()
                .position(|aggregate| aggregate.metric == *metric && aggregate.samples > 0)
                .unwrap_or_else(|| panic!("missing timing metric {:?}", metric))
        })
        .collect::<Vec<_>>();
    assert!(
        positions.windows(2).all(|window| window[0] < window[1]),
        "timing metrics must follow canonical schema order: {expected_metrics:?}"
    );
}

#[test]
fn check_retains_source_package_warning() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let package = root.join("src/warnpkg");
    let src = root.to_path_buf();
    fs::create_dir_all(&package).expect("should create package root");
    fs::create_dir_all(&src).expect("should create entry root");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(src.join("@entry.moth"), "value = 1\n").expect("should write project root");
    fs::write(
        package.join("@package.moth"),
        "$export\nrun {  -> I32:\n    value ~= \"hello\"\n    result ~= \"unset\"\n\n    if value {\n        case \"one\": ~result = \"one\"\n        case \"one\": ~result = \"one\"\n        else: ~result = \"other\"\n    }\n    return 1\n}\n",
    )
    .expect("should write warning package root");

    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    assert!(
        !has_errors(&outcome.messages),
        "check should not treat a source-package warning as an error"
    );
    assert!(
        warning_count(&outcome.messages) >= 1,
        "check should retain the source-package warning"
    );
    let leaked_warning_reports = match outcome.messages {
        Ok(CompilationOutcome::Success {
            warnings: Some(reports),
            ..
        }) => reports,
        other => panic!("warning fixture should retain its report set: {other:?}"),
    };
    let expected_warning_count = leaked_warning_reports.counts().warnings as usize;
    let diagnosed_with_warning: CompilationResult<()> =
        Ok(CompilationOutcome::Diagnosed(leaked_warning_reports));
    assert_eq!(
        warning_count(&diagnosed_with_warning),
        expected_warning_count,
        "negative checks must observe warnings if they leak into diagnosed reports"
    );
}

#[test]
fn check_freezes_project_local_generic_warning_identity() {
    let source = "\
T = {}
choose_generic {value T  -> I32:
    if \"one\" {
        case \"one\": return 1
        case \"one\": return 1
        else: return 1
    }
    return 1
}

result I32 = choose_generic(1)
";
    let (_temporary, root) = write_page_project("project_generic_warning", source);
    let outcome = execute_check(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    let warnings = match &outcome.messages {
        Ok(CompilationOutcome::Success {
            warnings: Some(warnings),
            ..
        }) => warnings,
        other => panic!("project-local generic warning should remain successful: {other:?}"),
    };
    let (report, view) = warnings
        .iter_severity(DiagnosticSeverity::Warning)
        .find(|(_, view)| view.descriptor().code == "MOTH-RULE-0022")
        .expect("generic instantiation should retain its unreachable-arm warning");
    let position = DiagnosticRenderContext::for_report(report)
        .site_position(view.primary_site())
        .expect("named project identity should resolve the generic warning source");
    assert_eq!(
        position.host_path,
        Some(
            root.canonicalize()
                .expect("project root should canonicalize")
                .join("@entry.moth")
                .as_path()
        )
    );
}

#[test]
fn check_accepts_a_directory_with_only_an_api_facade() {
    // `run_check_command` opens a command timing session in timed builds, so it shares the
    // process-global collector with every timing test.
    let _test_guard = crate::timing::lock_instrumentation_tests();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    fs::write(root.join("@config.moth"), DEFAULT_PAGE_CONFIG).expect("should write project config");
    fs::write(root.join("@mod.moth"), "$export\nanswer #= 42\n")
        .expect("should write the API facade");

    let completion = run_check_command(
        root.to_str().expect("temporary path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
        |report| {
            assert_eq!(
                report.error_count, 0,
                "a zero-entry facade must check cleanly"
            );
            assert_eq!(report.warning_count, 0);
        },
    );
    assert_eq!(
        completion.status,
        crate::projects::ProjectCommandStatus::Success
    );
}

#[test]
fn check_counts_infrastructure_failure_as_one_error() {
    // `run_check_command` opens a command timing session in timed builds.
    let _test_guard = crate::timing::lock_instrumentation_tests();
    let temporary = tempfile::tempdir().expect("should create temporary directory");
    let missing = temporary.path().join("missing.moth");
    let completion = run_check_command(
        missing
            .to_str()
            .expect("temporary path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
        |report| {
            assert_eq!(report.error_count, 1);
            assert_eq!(report.warning_count, 0);
            assert!(
                report.messages.is_err(),
                "the check renderer must receive the infrastructure failure"
            );
        },
    );
    assert_eq!(
        completion.status,
        crate::projects::ProjectCommandStatus::Failure
    );
    assert!(
        completion.diagnostic_counts.is_none(),
        "infrastructure failures should keep diagnostic counts on the renderer path"
    );
}

#[cfg(unix)]
#[test]
fn check_rejects_symlinked_directory_output_roots_before_frontend_work() {
    use std::os::unix::fs::symlink;

    for (_case_name, target_name, expected_reason_key) in [
        (
            "sibling",
            "outside",
            "invalid_config.invalid_output_folder.resolves_outside_project_root",
        ),
        (
            "project_root",
            "self",
            "invalid_config.invalid_output_folder.resolves_outside_project_root",
        ),
    ] {
        let _tmp_root = tempfile::tempdir().expect("should create temp dir");
        let root = _tmp_root.path().to_path_buf();
        let _temp1 = tempfile::tempdir().expect("should create temp dir");
        let outside = _temp1.path().to_path_buf();
        fs::create_dir_all(&outside).expect("should create outside root");
        let output_root = root.join("_dev");
        if target_name == "self" {
            symlink(&root, &output_root).expect("should create project-root symlink");
        } else {
            symlink(&outside, &output_root).expect("should create sibling symlink");
        }
        fs::write(
            root.join("@config.moth"),
            "[in project_name:docs]\n[in dev_output:dev]\n[in release_output:release]\n",
        )
        .expect("should write config");
        fs::write(root.join("@entry.moth"), "[:<h1>Check</h1>]\n").expect("should write source");

        let outcome = execute_check(
            root.to_str()
                .expect("temporary project path should be valid UTF-8"),
            &BuildConfigInputSet::new(),
            &test_project_builder(),
        );
        assert!(
            diagnostic_reports(&outcome.messages)
                .iter_severity(DiagnosticSeverity::Error)
                .any(|(_, view)| view.reason_key() == Some(expected_reason_key))
        );
        assert_path_missing(&outside.join("index.html"));
        assert_path_missing(&root.join("index.html"));

        fs::remove_dir_all(&outside).expect("should remove target root");
    }
}

/// Stable source-facing identity for one frontend diagnostic.
type DiagnosticIdentityRow = (&'static str, Option<&'static str>, String, i32);

/// Create a directory project whose `src/@entry.moth` holds `source`.
fn write_page_project(_prefix: &str, source: &str) -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let root = temp.path().to_path_buf();
    let src = root.to_path_buf();
    fs::create_dir_all(&src).expect("should create src");
    fs::write(root.join("@config.moth"), DEFAULT_PAGE_CONFIG).expect("should write config");
    fs::write(src.join("@entry.moth"), source).expect("should write @entry.moth source");
    (temp, root)
}

/// Write a page project whose config declares a module error allowance.
fn write_page_project_with_module_limit(limit: &str, source: &str) -> (tempfile::TempDir, PathBuf) {
    let (temp, root) = write_page_project("module_limit", source);
    fs::write(
        root.join("@config.moth"),
        format!("[in project_name:docs]\n[in max_errors_per_module, {limit}]\n"),
    )
    .expect("should write limited config");
    (temp, root)
}

/// Collect ordered identity rows for the selected severity from compiler reports.
///
/// WHAT: records each report view's stable code and reason key, plus its frozen source path and
///       one-based start line.
/// WHY: check/build parity must exercise the same immutable report data that production renders.
fn diagnostic_identity_sequence<T>(
    messages: &CompilationResult<T>,
    severity: DiagnosticSeverity,
    project_root: &std::path::Path,
) -> Vec<DiagnosticIdentityRow> {
    let canonical_project_root = project_root
        .canonicalize()
        .expect("diagnostic fixture root should canonicalize");

    diagnostic_reports(messages)
        .iter_severity(severity)
        .map(|(report, view)| {
            let position = DiagnosticRenderContext::for_report(report)
                .site_position(view.primary_site())
                .expect("frontend diagnostics should retain a resolvable primary source span");
            let relative_path = position
                .path
                .strip_prefix(&canonical_project_root)
                .unwrap_or(position.path.as_path());
            let normalized_path = portable_path_text(relative_path);
            let line = position.start.line.saturating_add(1) as i32;
            (
                view.descriptor().code,
                view.reason_key(),
                normalized_path,
                line,
            )
        })
        .collect()
}

#[test]
fn check_and_build_frontends_produce_identical_diagnostics_and_check_writes_no_artifacts() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let builder = HtmlProjectBuilder::new();

    // --------------------------------------------
    //  Warning parity: success with frontend warnings
    // --------------------------------------------
    // Repeated literal patterns make the later duplicate arms unreachable,
    // producing three `MOTH-RULE-0022` warnings. Both `check` and
    // `build_project` succeed.
    let warning_source = "\
value ~= \"hello\"
result ~= \"unset\"

if value {
    case \"hello\": ~result = \"one\"
    case \"hello\": ~result = \"two\"
    case \"hello\": ~result = \"three\"
    case \"hello\": ~result = \"four\"
    else: ~result = \"other\"
}

$runtime
[:pattern_unreachable_after_duplicate_literal_warning result=[result]]
";
    let (_warning_temp, warning_root) =
        write_page_project("check_build_parity_warning", warning_source);

    let check_warning_outcome = execute_check(
        warning_root
            .to_str()
            .expect("temp project path should be valid UTF-8 for this test"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    assert!(
        !has_errors(&check_warning_outcome.messages),
        "warning fixture should not produce frontend errors"
    );
    let build_warning_outcome = match build_project(
        &builder,
        warning_root
            .to_str()
            .expect("temp project path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {})
    {
        Ok(CompilationOutcome::Success { value, .. }) => value.finish_output(Ok(())),
        result => result,
    };
    assert!(
        matches!(
            &build_warning_outcome,
            Ok(CompilationOutcome::Success {
                warnings: Some(_),
                ..
            })
        ),
        "warning fixture should build successfully with success warnings"
    );

    assert_path_missing(&warning_root.join("dev"));
    assert_path_missing(&warning_root.join("release"));
    assert_path_missing(&warning_root.join("index.html"));
    let remaining: Vec<_> = fs::read_dir(&warning_root)
        .expect("should read warning project root")
        .map(|entry| entry.expect("dirent").file_name())
        .collect();
    assert!(
        remaining.iter().any(|name| name == "@config.moth")
            && remaining.iter().any(|name| name == "@entry.moth"),
        "check should leave the authored config and source tree, got {remaining:?}"
    );
    let check_warning_identity = diagnostic_identity_sequence(
        &check_warning_outcome.messages,
        DiagnosticSeverity::Warning,
        &warning_root,
    );
    let build_warning_identity = diagnostic_identity_sequence(
        &build_warning_outcome,
        DiagnosticSeverity::Warning,
        &warning_root,
    );

    let expected_warning_identity = vec![
        ("MOTH-RULE-0022", None, "@entry.moth".to_owned(), 6),
        ("MOTH-RULE-0022", None, "@entry.moth".to_owned(), 7),
        ("MOTH-RULE-0022", None, "@entry.moth".to_owned(), 8),
    ];
    assert_eq!(
        check_warning_identity, expected_warning_identity,
        "check should report the exact ordered frontend warning contract"
    );
    assert_eq!(
        build_warning_identity, expected_warning_identity,
        "check and build should report identical ordered frontend warning identity"
    );

    fs::remove_dir_all(&warning_root).expect("should remove warning project dir");

    // --------------------------------------------
    //  Error parity: shared frontend rejection
    // --------------------------------------------
    // Missing mutable call access has a compiler-owned reason key and is rejected by the shared
    // frontend before backend lowering.
    let error_source = "\
increment {value ~I32 :
    ~value += 1
}

count ~= 0
increment(count)
";
    let (_error_temp, error_root) = write_page_project("check_build_parity_error", error_source);

    let check_error_outcome = execute_check(
        error_root
            .to_str()
            .expect("temp project path should be valid UTF-8 for this test"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    assert!(
        has_errors(&check_error_outcome.messages),
        "error fixture should produce frontend errors"
    );

    let build_error_outcome = build_project(
        &builder,
        error_root
            .to_str()
            .expect("temp project path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});
    assert!(
        matches!(&build_error_outcome, Ok(CompilationOutcome::Diagnosed(_))),
        "error fixture should diagnose the build frontend"
    );

    let check_error_identity = diagnostic_identity_sequence(
        &check_error_outcome.messages,
        DiagnosticSeverity::Error,
        &error_root,
    );
    let build_error_identity =
        diagnostic_identity_sequence(&build_error_outcome, DiagnosticSeverity::Error, &error_root);

    let expected_error_identity = vec![(
        "MOTH-RULE-0054",
        Some("invalid_call_shape.mutable_access_required"),
        "@entry.moth".to_owned(),
        6,
    )];
    assert_eq!(
        check_error_identity, expected_error_identity,
        "check should report the exact frontend error contract"
    );
    assert_eq!(
        build_error_identity, expected_error_identity,
        "check and build should report identical ordered frontend error diagnostics"
    );

    fs::remove_dir_all(&error_root).expect("should remove error project dir");
}

/// Build and check one project, and return the shared failure as reason, primary and secondary line.
fn site_failure(
    files: &[(&str, &str)],
    flags: &[Flag],
    check_agrees: bool,
) -> (Option<&'static str>, String, Option<String>) {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let root = temp.path().canonicalize().expect("root should resolve");
    fs::write(root.join("@config.moth"), DEFAULT_PAGE_CONFIG).expect("should write config");
    for (path, source) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().expect("file has a parent")).expect("should create dir");
        fs::write(path, source).expect("should write source");
    }
    let entry = root.to_str().expect("path should be UTF-8");
    let describe = |reports: &DiagnosticReportSet| {
        let (report, view) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .expect("failure should have an error");
        let context = DiagnosticRenderContext::for_report(report);
        let line_of = |site| {
            let position = context
                .site_position(site)
                .unwrap_or_else(|| panic!("site should resolve: {files:?}"));
            let path = position.path.strip_prefix(&root).unwrap_or(&position.path);
            format!(
                "{}:{}",
                portable_path_text(path),
                position.start.line.saturating_add(1)
            )
        };
        (
            view.reason_key(),
            line_of(view.primary_site()),
            view.durable_labels()
                .next()
                .map(|label| line_of(label.site)),
        )
    };

    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let built = build_project(
        &HtmlProjectBuilder::new(),
        entry,
        flags,
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});
    let Ok(CompilationOutcome::Diagnosed(reports)) = &built else {
        panic!("the site should be rejected: {files:?}");
    };
    let failure = describe(reports);
    let checked = execute_check(entry, &BuildConfigInputSet::new(), &test_project_builder());
    assert_path_missing(&root.join("_dev"));
    assert_path_missing(&root.join("_release"));
    if check_agrees {
        assert_eq!(describe(diagnostic_reports(&checked.messages)), failure);
    } else {
        assert!(!has_errors(&checked.messages));
    }
    failure
}

#[test]
fn check_and_build_reject_a_route_path_which_is_no_portable_name() {
    let reject = |route: &str| {
        let source = format!("@builder/web/site Route\n\n[in routes: [Route::{route}]]\n");
        let (reason, site, _) = site_failure(&[("@entry.moth", &source)], &[], true);
        assert_eq!(site, "@entry.moth:3", "{route}");
        reason.expect("route failures have a reason key")
    };
    for key in [
        "", ".", "..", "a/b", "a\\\\b", "%2f", "a?q", "a#q", "CON", "x.", "x ",
    ] {
        assert_eq!(
            reject(&format!("Page(path = \"{key}\", body = \"\")")),
            "invalid_html_slot_contribution.invalid_route_path",
            "{key:?}"
        );
    }
    assert_eq!(
        reject("File(path = \"feed\", content = \"\")"),
        "invalid_html_slot_contribution.route_file_without_extension"
    );
    assert_eq!(
        reject("Page(path = [:[@/]x], body = \"\")"),
        "invalid_html_slot_contribution.unresolved_route_path"
    );
}

#[test]
fn resource_root_check_and_build_reject_paired_route_collisions_before_emission() {
    for route in [
        r#"File(path = "dot.svg", content = "same")"#,
        r#"File(path = "DOT.svg", content = "same")"#,
        r#"Page(path = "dot.svg", body = "same")"#,
    ] {
        let page = format!("@builder/web/site Route\n[in routes: [Route::{route}]]\n");
        let files = [
            (
                "@entry.moth",
                "[:Home]\n[$html:<img src=\"[@blog/dot.svg]\">]\n",
            ),
            ("blog/@entry.moth", page.as_str()),
            ("blog/@resources.moth", ""),
            ("blog/dot.svg", "same"),
        ];
        let (reason, site, other) = site_failure(&files, &[], true);
        assert_eq!(
            reason,
            Some("invalid_config.output_path_conflict"),
            "{route}"
        );
        assert_eq!(site, "@entry.moth:2", "{route}");
        assert_eq!(other.as_deref(), Some("blog/@entry.moth:2"), "{route}");
    }
}

#[test]
fn check_and_build_give_every_output_path_one_producer() {
    let conflict = |files: &[(&str, &str)], primary: &str, secondary: Option<&str>| {
        let (reason, site, existing) = site_failure(files, &[], true);
        assert_eq!(
            reason,
            Some("invalid_config.output_path_conflict"),
            "{files:?}"
        );
        assert_eq!(site, primary, "{files:?}");
        assert_eq!(existing.as_deref(), secondary, "{files:?}");
    };
    let page = |routes: &str| format!("@builder/web/site Route\n{routes}\n");

    // Two values of one loop share a source site.
    conflict(
        &[(
            "@entry.moth",
            &page(
                "keys #= [\"a\", \"A\"]\n[in routes, loop keys |key|: [Route::Page(path = key, body = \"\")]]",
            ),
        )],
        "@entry.moth:3",
        Some("@entry.moth:3"),
    );
    // A page needs a directory where a file wants its exact path, whichever comes first.
    let file = "[in routes: [Route::File(path = \"x.txt\", content = \"\")]]";
    let folder = "[in routes: [Route::Page(path = \"x.txt\", body = \"\")]]";
    for routes in [[file, folder], [folder, file]] {
        conflict(
            &[("@entry.moth", &page(&routes.join("\n")))],
            "@entry.moth:3",
            Some("@entry.moth:2"),
        );
    }
    // Discovery order never decides which of two entries owns the page.
    for (generated, authored) in [("a", "a/b"), ("z", "z/b")] {
        let generated = format!("{generated}/@entry.moth");
        let authored = format!("{authored}/@entry.moth");
        conflict(
            &[
                (
                    &generated,
                    &page("[in routes: [Route::Page(path = \"b\", body = \"\")]]"),
                ),
                (&authored, "[:Authored]\n"),
            ],
            &format!("{generated}:2"),
            Some(&format!("{authored}:1")),
        );
    }
    conflict(
        &[
            (
                "@entry.moth",
                &page(
                    "[in routes: [Route::File(path = \"logo.svg\", content = \"\")]]\n[:<img src=\"[@logo.svg]\">]",
                ),
            ),
            ("logo.svg", "<svg/>"),
        ],
        "@entry.moth:3",
        Some("@entry.moth:2"),
    );
    // One directory needs one spelling, or a host which keeps case would split it.
    conflict(
        &[
            (
                "@entry.moth",
                &page(
                    "[in routes: [Route::Page(path = \"Img\", body = \"\")]]\n[:<img src=\"[@img/logo.svg]\">]",
                ),
            ),
            ("img/logo.svg", "<svg/>"),
        ],
        "@entry.moth:3",
        Some("@entry.moth:2"),
    );
    // The toolchain's own paths have no source site.
    for (entry, reserved) in [
        ("@entry.moth", ".moth_manifest"),
        ("@entry.moth", "_moth-publish-a1B2c3D4e5F6g7H8~"),
        ("news/@entry.moth", "_MP123AB.PB~"),
    ] {
        conflict(
            &[(
                entry,
                &page(&format!(
                    "[in routes: [Route::Page(path = \"{reserved}\", body = \"\")]]"
                )),
            )],
            &format!("{entry}:2"),
            None,
        );
    }
}

#[test]
fn the_routes_slot_takes_only_the_exported_route_type() {
    for source in [
        "[in routes: Route]\n",
        "Route = (path String, : Page = (body String))\n[in routes: [Route::Page(path = \"a\", body = \"\")]]\n",
        "@builder/web/site Route\n[in routes: [Route::Page(path = \"a\", body = \"\")] and text]\n",
    ] {
        let (reason, _, _) = site_failure(&[("@entry.moth", source)], &[], true);
        assert_eq!(
            reason,
            Some("invalid_template_slot.argument_type_mismatch"),
            "{source}"
        );
    }
}

#[test]
fn a_route_from_a_package_is_located_at_its_insert() {
    // The package's own source shares numeric source IDs with the project.
    let padding = "-- unrelated project text, long enough to hold any package offset\n".repeat(20);
    for make in [
        "make #{-> Route: return Route::Page(path = \"CON\", body = \"\")}",
        "make #{-> Route:\n    out ~= Route::Page(path = \"a\", body = \"\")\n    ~out = Route::Page(path = \"CON\", body = \"\")\n    return out\n}",
    ] {
        let (_, site, _) = site_failure(
            &[
                (
                    "@config.moth",
                    "@renderer::2027.2\n[in project_name:docs]\n[in package_libraries, [\"packages\"]]\n",
                ),
                (
                    "@entry.moth",
                    &format!("@renderer make\n[in routes: [make()]]\n{padding}"),
                ),
                (
                    "packages/renderer/2027.2/@config.moth",
                    "[in project_name:renderer]\n[in version:2027.2]\n",
                ),
                (
                    "packages/renderer/2027.2/@package.moth",
                    &format!(
                        "@builder/web/site Route\n$export\n@builder/web/site Route\n\n$export\n{make}\n"
                    ),
                ),
            ],
            &[],
            true,
        );
        assert_eq!(site, "@entry.moth:2", "{make}");
    }
}

#[test]
fn only_a_wasm_build_reserves_the_page_companions() {
    let files = [(
        "@entry.moth",
        "@builder/web/site Route\n[in routes: [Route::File(path = \"page.wasm\", content = \"\")]]\n",
    )];
    let (reason, site, _) = site_failure(&files, &[Flag::HtmlWasm], false);
    assert_eq!(reason, Some("invalid_config.output_path_conflict"));
    assert_eq!(site, "@entry.moth:2");
}

#[test]
fn a_single_file_build_has_no_page_to_add_routes_below() {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let path = temp.path().join("one.moth");
    fs::write(
        &path,
        "@builder/web/site Route\n[in routes: [Route::Page(path = \"a\", body = \"\")]]\n",
    )
    .expect("should write source");
    let checked = execute_check(
        path.to_str().expect("path should be UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
    );
    let (_, view) = diagnostic_reports(&checked.messages)
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("the route should be rejected");
    assert_eq!(
        view.reason_key(),
        Some("invalid_html_slot_contribution.needs_directory_build")
    );
}

/// Baseline test: run_check records command.check.total with exactly one sample.
#[cfg(feature = "timers")]
#[test]
fn run_check_records_command_check_total() {
    let _test_guard = crate::timing::lock_instrumentation_tests();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let entry_file = root.join("main.moth");
    fs::write(&entry_file, "value = 1\n").expect("should write source file");

    let timing_session = start_benchmark_collection(true).expect("timing session should start");
    let completion = run_check_command(
        entry_file
            .to_str()
            .expect("temporary path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
        |_| {},
    );
    let snapshot = timing_session.finish();

    assert_eq!(
        completion.status,
        crate::projects::ProjectCommandStatus::Success
    );
    let command_total = snapshot
        .timings
        .iter()
        .find(|observation| observation.metric.descriptor().stable_name == "command.check.total")
        .expect("command.check.total must be recorded");
    assert_eq!(command_total.samples, 1);
}

/// Boundary regression: a scripted check duration is recorded before rendering and
/// renderer work cannot change the command total.
///
/// WHAT: proves execute/classify -> capture scripted duration -> render ordering
///       by injecting a renderer callback that performs observable work after capture.
/// WHY:  the structured command total must equal the scripted duration exactly,
///       regardless of renderer work, pinning the execution-to-presentation boundary.
#[cfg(feature = "timers")]
#[test]
fn check_command_total_excludes_renderer_work() {
    let _test_guard = crate::timing::lock_instrumentation_tests();

    let outcome = CheckOutcome {
        messages: Ok(CompilationOutcome::Success {
            value: (),
            warnings: None,
        }),
        discovery_stops: DiagnosticDiscoveryStops::NONE,
    };
    let scripted_duration = Duration::from_millis(37);
    let renderer_calls = AtomicUsize::new(0);

    let timing_session = start_benchmark_collection(true).expect("timing session should start");
    let completion =
        run_check_for_tests(outcome, scripted_duration, |report: &CheckCommandReport| {
            // The renderer receiving the captured duration is the ordering evidence: capture
            // already happened. Sleeping here would add wall-clock time to the test without
            // strengthening that, because the recorded total is the scripted value, not a
            // measurement of this callback.
            assert_eq!(report.duration, scripted_duration);
            assert!(
                !has_errors(&report.messages),
                "renderer receives an outcome whose classification is already decided"
            );
            renderer_calls.fetch_add(1, Ordering::SeqCst);
        });
    let snapshot = timing_session.finish();

    assert_eq!(
        completion.status,
        crate::projects::ProjectCommandStatus::Success
    );
    assert_eq!(
        renderer_calls.load(Ordering::SeqCst),
        1,
        "renderer must run after capture"
    );

    let command_total = snapshot
        .timings
        .iter()
        .find(|observation| observation.metric.descriptor().stable_name == "command.check.total")
        .expect("command.check.total must be recorded");

    // The structured total must equal the scripted duration exactly, proving
    // renderer work did not enter the captured boundary.
    assert_eq!(command_total.total, scripted_duration);
    assert_eq!(command_total.samples, 1, "exactly one command-total sample");
}

/// Marks the child copy of this test binary that performs the stack-budgeted check.
const STACK_BUDGET_CHILD_ENV: &str = "MOTH_CHECK_STACK_BUDGET_CHILD";

/// Windows reserves 1 MiB for a process main thread by default, and the dev-built benchmark
/// harness compiles in-process on that thread.
const WINDOWS_MAIN_THREAD_STACK_BYTES: usize = 1024 * 1024;

/// Ordinary statement nesting, matching the depth that overflowed the dev-built Windows
/// benchmark gate when inline AST payloads inflated every recursive body-parser frame.
const NESTED_CONDITIONAL_DEPTH: usize = 9;

#[test]
fn nested_conditionals_check_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_check_test(
        "nested_conditionals_check_within_the_default_windows_main_thread_stack",
        || nested_conditional_source(NESTED_CONDITIONAL_DEPTH),
        "nested conditionals",
    );
}

/// Constant grouped origins at the depth the flat grouping stream must check within the Windows
/// main-thread budget. The dev and release profiles both run these tests.
const NESTED_NUMERIC_GROUP_DEPTH_512: usize = 512;
const NESTED_NUMERIC_GROUP_DEPTH_2048: usize = 2048;

#[test]
fn nested_numeric_groups_512_check_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_check_test(
        "nested_numeric_groups_512_check_within_the_default_windows_main_thread_stack",
        || nested_numeric_group_source(NESTED_NUMERIC_GROUP_DEPTH_512),
        "512 nested constant numeric groups",
    );
}

#[test]
fn nested_numeric_groups_2048_check_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_check_test(
        "nested_numeric_groups_2048_check_within_the_default_windows_main_thread_stack",
        || nested_numeric_group_source(NESTED_NUMERIC_GROUP_DEPTH_2048),
        "2048 nested constant numeric groups",
    );
}

/// Shallow sequential declarations exercise an exported const-record chain without nested
/// parser syntax. This bounded source check also traverses the owned public projection.
const CHAINED_CONST_RECORD_DEPTH: usize = 256;

#[test]
fn chained_const_records_check_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_check_test(
        "chained_const_records_check_within_the_default_windows_main_thread_stack",
        || chained_const_record_source(CHAINED_CONST_RECORD_DEPTH),
        "256 chained anonymous const records with an exported root",
    );
}

/// Runtime-leaf chains keep their operands live until the walkers visit the whole tree.
/// The depth is capped because borrow-state memory grows cubically, independently of stack use.
const RUNTIME_LEAF_NUMERIC_CHAIN_DEPTH: usize = 256;

#[test]
fn runtime_leaf_grouped_numeric_chain_256_check_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_check_test(
        "runtime_leaf_grouped_numeric_chain_256_check_within_the_default_windows_main_thread_stack",
        || runtime_leaf_grouped_source(RUNTIME_LEAF_NUMERIC_CHAIN_DEPTH),
        "256 nested grouped operations over a parameter",
    );
}

#[test]
fn runtime_leaf_ungrouped_numeric_chain_256_check_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_check_test(
        "runtime_leaf_ungrouped_numeric_chain_256_check_within_the_default_windows_main_thread_stack",
        || runtime_leaf_ungrouped_source(RUNTIME_LEAF_NUMERIC_CHAIN_DEPTH),
        "256 ungrouped operations over a parameter",
    );
}

/// A pending binding is typed by an independent U64 consumer before the chain reads it.
#[test]
fn pending_binding_leaf_numeric_chain_256_check_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_check_test(
        "pending_binding_leaf_numeric_chain_256_check_within_the_default_windows_main_thread_stack",
        || pending_binding_leaf_grouped_source(RUNTIME_LEAF_NUMERIC_CHAIN_DEPTH),
        "256 nested grouped operations over a pending binding",
    );
}

/// Malformed deep groups must end in one diagnostic, never a native stack overflow. The unclosed
/// groups leave the function body unterminated, so the header names the innermost missing `)` at
/// end of file.
#[test]
fn unclosed_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_rejection_test(
        "unclosed_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack",
        || unclosed_numeric_group_source(NESTED_NUMERIC_GROUP_DEPTH_2048),
        "MOTH-SYNTAX-0017",
        "2048 unclosed numeric groups",
    );
}

#[test]
fn stray_close_after_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_rejection_test(
        "stray_close_after_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack",
        || stray_close_numeric_group_source(NESTED_NUMERIC_GROUP_DEPTH_2048),
        "MOTH-SYNTAX-0002",
        "a stray close after 2048 balanced numeric groups",
    );
}

#[test]
fn dangling_operator_in_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_rejection_test(
        "dangling_operator_in_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack",
        || dangling_operator_numeric_group_source(NESTED_NUMERIC_GROUP_DEPTH_2048),
        "MOTH-SYNTAX-0024",
        "a dangling operator inside 2048 numeric groups",
    );
}

#[test]
fn consecutive_operands_in_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack()
{
    run_stack_budgeted_rejection_test(
        "consecutive_operands_in_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack",
        || consecutive_operand_numeric_group_source(NESTED_NUMERIC_GROUP_DEPTH_2048),
        "MOTH-SYNTAX-0023",
        "consecutive operands inside 2048 numeric groups",
    );
}

#[test]
fn unknown_member_after_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_rejection_test(
        "unknown_member_after_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack",
        || {
            grouped_numeric_function(&format!(
                "{}.missing",
                grouped_numeric_expression("1", NESTED_NUMERIC_GROUP_DEPTH_2048)
            ))
        },
        "MOTH-RULE-0048",
        "an unknown member after 2048 numeric groups",
    );
}

#[test]
fn bang_after_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_rejection_test(
        "bang_after_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack",
        || {
            grouped_numeric_function(&format!(
                "{}!",
                grouped_numeric_expression("1", NESTED_NUMERIC_GROUP_DEPTH_2048)
            ))
        },
        "MOTH-RULE-0051",
        "a fallible propagation suffix after 2048 non-fallible numeric groups",
    );
}

#[test]
fn question_after_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_rejection_test(
        "question_after_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack",
        || {
            grouped_numeric_function(&format!(
                "{}?",
                grouped_numeric_expression("1", NESTED_NUMERIC_GROUP_DEPTH_2048)
            ))
        },
        "MOTH-RULE-0051",
        "an optional propagation suffix after 2048 non-optional numeric groups",
    );
}

#[test]
fn catch_inside_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack() {
    run_stack_budgeted_rejection_test(
        "catch_inside_numeric_groups_2048_reject_within_the_default_windows_main_thread_stack",
        || {
            grouped_numeric_function(&format!(
                "({} + 1 catch)",
                grouped_numeric_expression("1", NESTED_NUMERIC_GROUP_DEPTH_2048 - 1)
            ))
        },
        "MOTH-RULE-0051",
        "catch after the last operand inside 2048 numeric groups",
    );
}

fn run_stack_budgeted_check_test(
    test_suffix: &str,
    source: impl FnOnce() -> String,
    description: &str,
) {
    if std::env::var_os(STACK_BUDGET_CHILD_ENV).is_some() {
        let (error_codes, warning_count) = check_source_on_budgeted_thread(source());
        assert!(
            error_codes.is_empty(),
            "{description} should check cleanly, found {error_codes:?}"
        );
        assert_eq!(warning_count, 0, "{description} should not warn");
        return;
    }

    run_stack_budgeted_child(
        module_path!(),
        test_suffix,
        STACK_BUDGET_CHILD_ENV,
        &format!("checking {description} must fit a {WINDOWS_MAIN_THREAD_STACK_BYTES}-byte stack"),
    );
}

/// Malformed input must end in exactly one diagnostic with `expected_code`.
fn run_stack_budgeted_rejection_test(
    test_suffix: &str,
    source: impl FnOnce() -> String,
    expected_code: &str,
    description: &str,
) {
    if std::env::var_os(STACK_BUDGET_CHILD_ENV).is_some() {
        let (error_codes, warning_count) = check_source_on_budgeted_thread(source());
        assert_eq!(
            error_codes,
            [expected_code],
            "{description} should reject with exactly one {expected_code} diagnostic"
        );
        assert_eq!(warning_count, 0, "{description} should not warn");
        return;
    }

    run_stack_budgeted_child(
        module_path!(),
        test_suffix,
        STACK_BUDGET_CHILD_ENV,
        &format!("checking {description} must fit a {WINDOWS_MAIN_THREAD_STACK_BYTES}-byte stack"),
    );
}

/// Runs the check on a thread with the Windows main-thread budget and returns each error code
/// together with the warning count.
fn check_source_on_budgeted_thread(source: String) -> (Vec<String>, usize) {
    let temp = tempfile::tempdir().expect("should create temp dir");
    // The exported-root stack fixture needs an API facade role, which only a directory project
    // assigns by root filename; runtime-only stack fixtures are ordinary selected files. The
    // source shape is the only channel the child re-execution has.
    let check_target = if source.contains("$export\n") {
        let root = temp.path().to_path_buf();
        fs::write(root.join("@config.moth"), DEFAULT_PAGE_CONFIG)
            .expect("should write project config");
        fs::write(root.join("@mod.moth"), source).expect("should write API facade");
        root
    } else {
        let entry_file = temp.path().join("main.moth");
        fs::write(&entry_file, source).expect("should write source file");
        entry_file
    };

    let worker = std::thread::Builder::new()
        .name("stack-budgeted-check".to_owned())
        .stack_size(WINDOWS_MAIN_THREAD_STACK_BYTES)
        .spawn(move || {
            let outcome = execute_check(
                check_target
                    .to_str()
                    .expect("temp file path should be valid UTF-8 for this test"),
                &BuildConfigInputSet::new(),
                &test_project_builder(),
            );
            let error_codes = match &outcome.messages {
                Ok(CompilationOutcome::Success {
                    warnings: Some(reports),
                    ..
                })
                | Ok(CompilationOutcome::Diagnosed(reports)) => reports
                    .iter_severity(DiagnosticSeverity::Error)
                    .map(|(_, view)| view.descriptor().code.to_owned())
                    .collect(),
                Ok(CompilationOutcome::Success { warnings: None, .. }) => Vec::new(),
                Err(errors) => {
                    panic!("budgeted check should not fail as infrastructure: {errors:?}")
                }
            };
            (error_codes, warning_count(&outcome.messages))
        })
        .expect("should spawn the stack-budgeted check thread");

    worker
        .join()
        .expect("stack-budgeted check thread should not panic")
}

fn nested_conditional_source(depth: usize) -> String {
    let mut source = String::from("nested {seed I32  -> I32:\n");
    for level in 1..=depth {
        source.push_str(&format!("{}if seed > 0 {{\n", "    ".repeat(level)));
    }
    source.push_str(&format!("{}return seed\n", "    ".repeat(depth + 1)));
    for level in (1..=depth).rev() {
        source.push_str(&format!("{}}}\n", "    ".repeat(level)));
    }
    source.push_str("    return seed\n}\n\nio.line([:[nested(1)]])\n");
    source
}

/// Wraps `innermost` in `depth` numeric groups that each add one.
fn grouped_numeric_expression(innermost: &str, depth: usize) -> String {
    let mut expression = innermost.to_owned();
    for _ in 0..depth {
        expression = format!("({expression} + 1)");
    }
    expression
}

/// Chains `depth` anonymous const records through earlier-declaration references and exports the
/// last row, so the public folded-value walk covers the whole chain while parsing stays shallow.
fn chained_const_record_source(depth: usize) -> String {
    let mut source = String::from("node_0 #= (leaf = \"payload\")\n");
    let mut node = String::from("node_0");
    for level in 1..depth {
        node = format!("node_{level}");
        source.push_str(&format!("{node} #= (child = node_{})\n", level - 1));
    }
    source.push_str("\n$export\nroot #= (child = ");
    source.push_str(&node);
    source.push_str(")\n");
    source
}

fn grouped_numeric_function(expression: &str) -> String {
    format!("grouped {{  -> U64:\n    value = {expression}\n    return value\n}}\n")
}

fn nested_numeric_group_source(depth: usize) -> String {
    grouped_numeric_function(&grouped_numeric_expression("1", depth))
}

/// A parameter leaf keeps every operation runtime, so the expression stays a binop tree until
/// the walkers visit it.
fn runtime_leaf_source(expression: &str) -> String {
    format!(
        "grouped {{x U64  -> U64:\n    value = {expression}\n    return value\n}}\n\nio.line([: [grouped(2)]])\n"
    )
}

fn runtime_leaf_grouped_source(depth: usize) -> String {
    runtime_leaf_source(&grouped_numeric_expression("x", depth))
}

fn runtime_leaf_ungrouped_source(depth: usize) -> String {
    runtime_leaf_source(&format!("x{}", " + 1".repeat(depth)))
}

/// The binding stays pending until the independent `take_u64` consumer types it as `U64`.
fn pending_binding_leaf_grouped_source(depth: usize) -> String {
    let expression = grouped_numeric_expression("x", depth);
    format!(
        "take_u64 {{value U64 :\n    io.line([: [value]])\n}}\n\n\
         grouped {{  -> U64:\n    x = 1\n    take_u64(x)\n    value = {expression}\n    return value\n}}\n\n\
         io.line([: [grouped()]])\n"
    )
}

/// Opens `depth` groups that are never closed.
fn unclosed_numeric_group_source(depth: usize) -> String {
    grouped_numeric_function(&format!("{}1{}", "(".repeat(depth), " + 1".repeat(depth)))
}

/// Closes `depth` balanced groups and then closes once more.
fn stray_close_numeric_group_source(depth: usize) -> String {
    grouped_numeric_function(&format!("{})", grouped_numeric_expression("1", depth)))
}

/// Puts a dangling operator at the innermost group, then wraps it `depth` times.
fn dangling_operator_numeric_group_source(depth: usize) -> String {
    grouped_numeric_function(&grouped_numeric_expression("(1 + )", depth))
}

/// Puts two adjacent operands at the innermost group, then wraps it `depth` times.
fn consecutive_operand_numeric_group_source(depth: usize) -> String {
    grouped_numeric_function(&grouped_numeric_expression("(1 2)", depth))
}

#[test]
fn diagnostic_recovery_request_policy_isolation() {
    let _test_guard = crate::timing::lock_instrumentation_tests();
    let (_temp, root) = write_page_project_with_module_limit("1", SIX_FAILING_ORDINARY_BODIES);
    let root_text = root
        .to_str()
        .expect("temporary project path should be valid UTF-8");

    let mut limited_report = None;
    let limited_completion = run_check_command(
        root_text,
        &BuildConfigInputSet::new(),
        &test_project_builder(),
        |report| limited_report = Some(report),
    );
    let limited_report = limited_report.expect("check must present its report exactly once");
    assert_eq!(
        limited_completion.status,
        crate::projects::ProjectCommandStatus::Failure
    );
    assert_eq!(limited_report.error_count, 1);
    assert_eq!(
        diagnostic_reports(&limited_report.messages).counts().errors,
        1
    );
    assert!(
        limited_report
            .discovery_stops
            .contains(DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE)
    );

    // A second request in the same process sees the rewritten config, applies the default
    // allowance and starts counting from zero.
    fs::write(root.join("@config.moth"), DEFAULT_PAGE_CONFIG).expect("should write default config");
    let mut default_report = None;
    let default_completion = run_check_command(
        root_text,
        &BuildConfigInputSet::new(),
        &test_project_builder(),
        |report| default_report = Some(report),
    );
    let default_report = default_report.expect("check must present its report exactly once");
    assert_eq!(
        default_completion.status,
        crate::projects::ProjectCommandStatus::Failure
    );
    assert_eq!(
        default_report.error_count, 5,
        "omitted limits must reset to the five-error default, not reuse the prior request's one"
    );
    assert_eq!(
        diagnostic_reports(&default_report.messages).counts().errors,
        5
    );
    assert!(
        default_report
            .discovery_stops
            .contains(DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE),
        "the default allowance stops after five retained independent errors"
    );
    assert_eq!(
        default_report.discovery_stops.stop_line().as_deref(),
        Some(
            "Diagnostic discovery stopped early (module error limit): later code was not checked."
        )
    );

    // A third request disables both counts. The fresh request retains every independent body and
    // carries no stop from either earlier request.
    fs::write(root.join("@config.moth"), UNLIMITED_PAGE_CONFIG)
        .expect("should write unlimited config");
    let mut unlimited_report = None;
    let unlimited_completion = run_check_command(
        root_text,
        &BuildConfigInputSet::new(),
        &test_project_builder(),
        |report| unlimited_report = Some(report),
    );
    let unlimited_report = unlimited_report.expect("check must present its report exactly once");
    assert_eq!(
        unlimited_completion.status,
        crate::projects::ProjectCommandStatus::Failure
    );
    assert_eq!(
        unlimited_report.error_count, 6,
        "explicit none must retain every independent body rather than the prior request's count"
    );
    assert_eq!(
        diagnostic_reports(&unlimited_report.messages)
            .counts()
            .errors,
        6
    );
    assert!(
        unlimited_report.discovery_stops.is_empty(),
        "explicit none must not leak the earlier module allowance stop"
    );
    assert_eq!(unlimited_report.discovery_stops.stop_line(), None);
}

#[test]
fn diagnostic_recovery_ast_work_guard_stop_reaches_check_report() {
    // `run_check_command` records command timing into the shared collector under `timers`.
    let _test_guard = crate::timing::lock_instrumentation_tests();

    // One retained simple body is the newline after the signature colon, `return`, its value and
    // the newline before the standalone closer. The first failed body is uncharged, so admitting
    // `AST_RECOVERY_WORK_TOKENS / 4` valid bodies leaves no token. The final failing body needs
    // four and is therefore refused by the work guard rather than reported.
    const VALID_BODY_WORK_TOKENS: u32 = 4;
    let valid_body_count = AST_RECOVERY_WORK_TOKENS / VALID_BODY_WORK_TOKENS;
    let mut source = String::from("first {  -> I32:\n    return missing\n}\n");
    for index in 0..valid_body_count {
        source.push_str(&format!("\nvalid{index} {{  -> I32:\n    return 1\n}}\n"));
    }
    source.push_str("\nzz_last {  -> I32:\n    return also_missing\n}\n");

    let (_temp, root) = write_page_project("ast_work_guard", &source);
    let mut presented = None;
    let completion = run_check_command(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
        |report| presented = Some(report),
    );
    let report = presented.expect("check must present its report exactly once");

    assert_eq!(
        completion.status,
        crate::projects::ProjectCommandStatus::Failure
    );
    assert_eq!(report.error_count, 1);
    let reports = diagnostic_reports(&report.messages);
    assert_eq!(
        reports.counts().errors,
        1,
        "only the first failing body is admitted"
    );
    assert!(
        reports
            .iter()
            .all(|(_, view)| view.descriptor().code == "MOTH-RULE-0034")
    );
    assert!(
        report
            .discovery_stops
            .contains(DiagnosticDiscoveryStops::AST_RECOVERY_WORK_GUARD),
        "the refused suffix body must record the work-guard stop"
    );
    assert!(
        !report
            .discovery_stops
            .contains(DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE),
        "the default module allowance was never reached"
    );
    assert_eq!(
        report.discovery_stops.stop_line().as_deref(),
        Some(
            "Diagnostic discovery stopped early (AST recovery work guard): later code was not checked."
        )
    );
}

#[test]
fn diagnostic_stop_metadata_preserves_failure_lanes() {
    let _test_guard = crate::timing::lock_instrumentation_tests();
    let source = "\
warn {  -> I32:
    value ~= \"hello\"
    result ~= \"unset\"
    if value {
        case \"hello\": ~result = \"one\"
        case \"hello\": ~result = \"two\"
        case \"hello\": ~result = \"three\"
        case \"hello\": ~result = \"four\"
        else: ~result = \"other\"
    }
    return 0
}
first {  -> I32:
    return missing
}
second {  -> I32:
    return also_missing
}
third {  -> I32:
    return third_missing
}
";

    let (_limited_temp, limited_root) = write_page_project_with_module_limit("2", source);
    let mut limited_report = None;
    let completion = run_check_command(
        limited_root
            .to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
        |report| limited_report = Some(report),
    );
    let limited_report = limited_report.expect("check must present its report exactly once");
    assert_eq!(
        completion.status,
        crate::projects::ProjectCommandStatus::Failure
    );
    assert_eq!(
        limited_report.error_count, 2,
        "three leading warnings do not consume the allowance, so limit 2 retains two errors"
    );
    assert_eq!(
        limited_report.warning_count, 0,
        "a diagnosed module freezes errors without its successful-body warnings"
    );
    assert!(
        limited_report
            .discovery_stops
            .contains(DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE),
        "reaching the module allowance after skipping an eligible body records the stop"
    );
    assert_eq!(
        limited_report.discovery_stops.stop_line().as_deref(),
        Some(
            "Diagnostic discovery stopped early (module error limit): later code was not checked."
        )
    );
    let Ok(CompilationOutcome::Diagnosed(reports)) = &limited_report.messages else {
        panic!("a limited module must keep its diagnosed report set");
    };
    assert_eq!(
        reports.counts().errors,
        2,
        "stop metadata is not a diagnostic and adds no error"
    );
    assert_eq!(reports.counts().warnings, 0);

    let (_open_temp, open_root) = write_page_project_with_module_limit("3", source);
    let mut open_report = None;
    let open_completion = run_check_command(
        open_root
            .to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
        |report| open_report = Some(report),
    );
    let open_report = open_report.expect("check must present its report exactly once");
    assert_eq!(
        open_completion.status,
        crate::projects::ProjectCommandStatus::Failure
    );
    let Ok(CompilationOutcome::Diagnosed(open_reports)) = &open_report.messages else {
        panic!("all three failing bodies should retain independent errors");
    };
    assert_eq!(open_report.error_count, 3);
    assert_eq!(open_reports.counts().errors, 3);
    assert_eq!(
        open_reports.counts().warnings,
        0,
        "the diagnosed warning policy is unchanged by the module allowance"
    );
    assert!(
        open_report.discovery_stops.is_empty(),
        "the allowance was not reached before any available body"
    );

    // The warning-producing body really emits three warnings. A warning never satisfies the
    // allowance, and a diagnosed module's freeze policy drops successful-body warnings equally
    // under either allowance rather than converting them into counted errors.
    let warning_only_source = "\
warn {  -> I32:
    value ~= \"hello\"
    result ~= \"unset\"
    if value {
        case \"hello\": ~result = \"one\"
        case \"hello\": ~result = \"two\"
        case \"hello\": ~result = \"three\"
        case \"hello\": ~result = \"four\"
        else: ~result = \"other\"
    }
    return 0
}
";
    let (_control_temp, control_root) = write_page_project("warning_control", warning_only_source);
    let mut control_report = None;
    let completion = run_check_command(
        control_root
            .to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
        |report| control_report = Some(report),
    );
    let control_report = control_report.expect("check must present its report exactly once");
    assert_eq!(
        completion.status,
        crate::projects::ProjectCommandStatus::Success
    );
    assert_eq!(control_report.error_count, 0);
    assert_eq!(control_report.warning_count, 3);
    assert!(!has_errors(&control_report.messages));
    assert_eq!(warning_count(&control_report.messages), 3);
    assert!(
        control_report.discovery_stops.is_empty(),
        "a successful check that skipped nothing must not report a stop"
    );
}

/// Eager check-only preparation must diagnose the first malformed orphan at Stage 0 even when the
/// project threshold is already one, because the semantic scheduler has not been consulted yet.
///
/// WHAT: a clean canonical page, `max_errors_per_project = 1` / `max_errors_per_module = 1`, and two
///       malformed orphans — `orphan_a.moth` declares two reserved names, `orphan_b.moth` one; the
///       command must return only the first orphan's retained preparation error and the
///       module-allowance stop line.
/// WHY: `docs/build-system-design.md` (diagnostic budgets) records that directory discovery
///      prepares every module before semantic scheduling and ends the request at the first
///      diagnosed preparation, returning at most one module allowance, so the project threshold
///      first changes admission after discovery. Pinning this earlier fail-fast boundary keeps a
///      later reader from treating the absent `PROJECT_SCHEDULING_CUTOFF` flag as a missing cutoff.
#[test]
fn eager_check_only_preparation_stops_at_stage0_before_the_project_cutoff() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let (_temp, root) = write_page_project("eager_preparation", "[:site]\n");
    let source_root = root.to_path_buf();
    fs::write(
        root.join("@config.moth"),
        "[in project_name:docs]\n[in max_errors_per_project, 1]\n[in max_errors_per_module, 1]\n",
    )
    .expect("should write two-limit config");
    fs::write(
        source_root.join("orphan_a.moth"),
        "Error as I32\nCASTABLE_TO_I8 = { to_i8 {This -> I8} }\n",
    )
    .expect("should write first orphan source");
    fs::write(source_root.join("orphan_b.moth"), "Error as I32\n")
        .expect("should write second orphan source");

    let mut presented = None;
    let completion = run_check_command(
        root.to_str()
            .expect("temporary project path should be valid UTF-8"),
        &BuildConfigInputSet::new(),
        &test_project_builder(),
        |report| presented = Some(report),
    );
    let report = presented.expect("check must present its report exactly once");

    assert_eq!(
        completion.status,
        crate::projects::ProjectCommandStatus::Failure
    );
    assert_eq!(
        report.error_count, 1,
        "Stage 0 ends at the first diagnosed orphan and retains one module allowance"
    );
    let Ok(CompilationOutcome::Diagnosed(reports)) = &report.messages else {
        panic!("an eager preparation failure must diagnose without assembling a project");
    };
    assert_eq!(reports.counts().errors, 1);
    assert_eq!(reports.counts().warnings, 0);

    let errors = reports
        .iter_severity(DiagnosticSeverity::Error)
        .collect::<Vec<_>>();
    assert_eq!(errors.len(), 1);
    let (record, view) = errors[0];
    assert_eq!(
        view.descriptor().code,
        "MOTH-RULE-0039",
        "the retained error is the orphan's reserved-name collision"
    );
    let position = DiagnosticRenderContext::for_report(record)
        .site_position(view.primary_site())
        .expect("preparation diagnostics retain a resolvable primary span");
    assert!(
        position.path.ends_with("orphan_a.moth"),
        "the second orphan is never prepared, so only the first orphan's error survives: {}",
        position.path.display()
    );
    assert_eq!(
        position.start.line, 0,
        "the module allowance retains the earliest declaration in the first orphan"
    );
    assert_eq!(position.line, "Error as I32");

    assert!(
        report
            .discovery_stops
            .contains(DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE),
        "the dropped second declaration must record the module allowance stop"
    );
    assert!(
        !report
            .discovery_stops
            .contains(DiagnosticDiscoveryStops::PROJECT_SCHEDULING_CUTOFF),
        "eager Stage 0 preparation precedes the semantic scheduler, so no cutoff was recorded"
    );
    assert!(
        report
            .discovery_stops
            .stop_line()
            .is_some_and(|line| line.contains("module error limit")),
        "the stop line must name the module error limit"
    );
}
