//! Package library path validation tests with real directory and symlink identities.

use super::{ValidatedPackageLibrary, validate_package_libraries};
use crate::build_system::output::{ValidatedDirectoryOutputSettings, classify_output_folder};
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    InvalidConfigCode, InvalidConfigView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::{DiagnosticSeverity, PreparedFailure};
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use std::fs;
use std::path::Path;

fn field_span() -> SourceSpan {
    SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start())
}

fn validate(
    root: &Path,
    authored: Option<&[&str]>,
    outputs: Option<&ValidatedDirectoryOutputSettings>,
) -> Result<Vec<ValidatedPackageLibrary>, PreparedFailure> {
    let authored = authored.map(|values| {
        values
            .iter()
            .map(|value| (*value).to_owned())
            .collect::<Vec<_>>()
    });
    validate_package_libraries(
        root,
        authored.as_deref(),
        authored.as_ref().map(|_| field_span()),
        outputs,
        &mut StringTable::new(),
    )
}

fn assert_invalid(
    result: Result<Vec<ValidatedPackageLibrary>, PreparedFailure>,
    spelling: &str,
    expected_fact: &str,
) {
    let failure = result.expect_err("the library path should be rejected");
    let PreparedFailure::Diagnosed(batch) = failure else {
        panic!("expected a typed configuration diagnostic, got {failure:?}");
    };
    let mut accumulator = BoundaryAccumulator::new();
    accumulator.append_prepared(batch, None);
    let reports = accumulator
        .finish(InstallMode::Unfrozen)
        .expect("config diagnostic report");
    let (report, diagnostic) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("config diagnostic");
    let facts = diagnostic
        .family_view::<InvalidConfigView>()
        .expect("typed config facts");
    assert_eq!(facts.reason, InvalidConfigCode::InvalidProjectSettingValue);
    assert!(matches!(diagnostic.primary_site(), SiteRef::Local(span) if span == field_span()));
    let mut text = diagnostic
        .string_ids()
        .iter()
        .map(|id| report.context().strings().resolve(*id));
    assert_eq!(text.next(), Some(spelling));
    assert!(
        text.next()
            .is_some_and(|expected| expected.contains(expected_fact)),
        "missing restriction: {expected_fact}"
    );
    assert_eq!(text.next(), Some("package_libraries"));
}

fn outputs(root: &Path, development: &str) -> ValidatedDirectoryOutputSettings {
    ValidatedDirectoryOutputSettings {
        dev: classify_output_folder(Path::new(development), root).expect("development setting"),
        release: classify_output_folder(Path::new("_release"), root).expect("release setting"),
    }
}

#[test]
fn default_replacement_and_empty_have_distinct_filesystem_effects() {
    let temp = tempfile::tempdir().expect("project root");
    let project = temp.path().canonicalize().expect("canonical root");
    let default = validate(&project, None, None).expect("absent default library should be allowed");
    let packages = project.join("packages");
    assert_eq!(
        default,
        [ValidatedPackageLibrary {
            lexical: packages.clone(),
            canonical: packages.clone(),
        }]
    );
    assert!(
        !packages.exists(),
        "validation must not install the default"
    );

    // An invalid default would be diagnosed if explicit roots still consulted it.
    fs::write(&packages, "not a library").expect("wrong-kind default");
    let custom = validate(&project, Some(&[r"vendor\cache", "_installed"]), None)
        .expect("explicit roots replace the default");
    let vendor_cache = project.join("vendor/cache");
    let installed = project.join("_installed");
    assert_eq!(
        custom
            .iter()
            .map(|library| library.canonical.as_path())
            .collect::<Vec<_>>(),
        [vendor_cache.as_path(), installed.as_path()]
    );
    assert!(
        !project.join("vendor").exists(),
        "missing custom roots are not created"
    );
    let absent_project = project.join("removed-project");
    fs::create_dir(&absent_project).expect("project directory to remove");
    let absent_project = absent_project
        .canonicalize()
        .expect("canonical project root");
    fs::remove_dir(&absent_project).expect("project root removal after bootstrap");
    assert!(
        validate(&absent_project, Some(&[]), Some(&outputs(&project, "_dev")))
            .expect("empty roots do not probe any paths")
            .is_empty()
    );

    let failure = validate(&absent_project, None, None)
        .expect_err("stale selected root must not be an absent library");
    let PreparedFailure::Infrastructure(errors) = failure else {
        panic!("stale project root must be an operational failure");
    };
    assert_eq!(
        errors.primary.host_path.as_deref(),
        Some(absent_project.as_path())
    );
}

#[test]
fn unsafe_lexical_roots_and_output_overlap_are_diagnosed_at_the_field() {
    let temp = tempfile::tempdir().expect("project root");
    let project = temp.path().canonicalize().expect("canonical root");
    fs::write(project.join("file"), "ordinary file").expect("non-directory ancestor");
    let absolute = project.to_str().expect("UTF-8 temp path");
    let outputs = outputs(&project, "vendor/_generated");
    for (spelling, expected) in [
        ("vendor/../library", "project-relative"),
        (r"vendor\..\library", "project-relative"),
        (r"C:\escape", "project-relative"),
        ("C:/escape", "project-relative"),
        (r"\escape", "project-relative"),
        (r"\\server\share", "project-relative"),
        (absolute, "project-relative"),
        (".", "selected project root"),
        ("", "selected project root"),
        ("file", "directory ancestors"),
        ("file/library", "directory ancestors"),
        ("vendor", "development output root"),
        ("_release/library", "release output root"),
    ] {
        assert_invalid(
            validate(&project, Some(&[spelling]), Some(&outputs)),
            spelling,
            expected,
        );
    }
    assert_invalid(
        validate(&project, Some(&["vendor", "vendor/library"]), None),
        "vendor/library",
        "another package library",
    );
}

#[test]
fn absent_case_equivalent_library_and_output_paths_overlap() {
    let temp = tempfile::tempdir().expect("project root");
    let project = temp.path().canonicalize().expect("canonical root");
    assert_invalid(
        validate(
            &project,
            Some(&["_DEV/install"]),
            Some(&outputs(&project, "_dev")),
        ),
        "_DEV/install",
        "development output root",
    );
    assert_invalid(
        validate(
            &project,
            Some(&["_É/install"]),
            Some(&outputs(&project, "_e\u{301}")),
        ),
        "_É/install",
        "development output root",
    );
    assert_invalid(
        validate(&project, Some(&["Lib", "lib/nested"]), None),
        "lib/nested",
        "another package library",
    );
}

#[cfg(unix)]
#[test]
fn aliases_preserve_canonical_suffix_and_cannot_hide_conflicts_or_invalid_roots() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("workspace root");
    let checkout = temp.path().canonicalize().expect("canonical workspace");
    let project = checkout.join("project");
    let sibling = checkout.join("outside");
    fs::create_dir_all(project.join("_physical")).expect("real library ancestor");
    fs::create_dir_all(&sibling).expect("outside directory");
    symlink("_physical", project.join("alias")).expect("library alias");
    symlink("_physical", project.join("_output_alias")).expect("output alias");
    symlink("../outside", project.join("escape")).expect("outside alias");
    symlink("missing", project.join("dangling")).expect("dangling alias");
    symlink(".", project.join("root_alias")).expect("root alias");
    symlink("loop", project.join("loop")).expect("symlink loop");

    let retained = validate(&project, Some(&["alias/missing/deeper"]), None)
        .expect("genuine missing suffix is allowed");
    assert_eq!(
        retained,
        [ValidatedPackageLibrary {
            lexical: project.join("alias/missing/deeper"),
            canonical: project.join("_physical/missing/deeper"),
        }]
    );
    for (spelling, expected) in [
        ("escape/missing", "after following symlinks"),
        ("dangling/missing", "dangling symlinks"),
        ("root_alias", "symlink to the selected project root"),
    ] {
        assert_invalid(
            validate(&project, Some(&[spelling]), None),
            spelling,
            expected,
        );
    }
    assert_invalid(
        validate(&project, Some(&["alias", "_physical/nested"]), None),
        "_physical/nested",
        "another package library",
    );
    assert_invalid(
        validate(
            &project,
            Some(&["alias/nested"]),
            Some(&outputs(&project, "_output_alias")),
        ),
        "alias/nested",
        "development output root",
    );

    let failure = validate(&project, Some(&["loop/missing"]), None)
        .expect_err("symlink loop must not become absence");
    let PreparedFailure::Infrastructure(errors) = failure else {
        panic!("an unresolvable symlink loop is an operational error");
    };
    assert_eq!(
        errors.primary.host_path.as_deref(),
        Some(project.join("loop/missing").as_path())
    );
}
