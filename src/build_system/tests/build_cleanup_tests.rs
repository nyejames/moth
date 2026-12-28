//! Tests for the core build orchestration and output writer APIs.
// NOTE: temp file creation processes have to be explicitly dropped
// Or these tests will fail on Windows due to attempts to delete non-empty temp directories while files are still open.

use super::*;
use crate::build_system::BuildProfile;
use crate::build_system::build::{FileKind, OutputFile};
use crate::build_system::output::manifest::{
    BuildManifest, ManifestReadResult, ManifestRecoveryReason,
};
use crate::build_system::output::{
    BuilderIdentity, OutputOwner, OutputWriteOutcome, WriteMode, WriteOptions,
};
use crate::compiler_frontend::compiler_errors::CompilationResult;
use crate::compiler_frontend::compiler_messages::DiagnosticSeverity;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    InvalidConfigCode, InvalidConfigView, decode_invalid_config,
};
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::render::terse::format_terse_compilation_result;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use std::fs;
use std::path::{Path, PathBuf};

use crate::build_system::output::manifest::{
    BUILD_MANIFEST_FILENAME, plan_stale_artifacts, read_build_manifest, serialize_build_manifest,
    validate_directory_output_root_safety,
};
use crate::compiler_tests::test_diagnostics::assert_output_rejection;
use crate::compiler_tests::test_fs::{assert_directory, assert_path_missing};

use std::collections::{BTreeSet, HashSet};

mod publication_tests;

fn assert_output_owner_conflict<T>(failure: &CompilationResult<T>, expected_output_root: &Path) {
    let (report, view) = diagnosed_reports(failure)
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("owner conflict diagnostic should exist");
    let facts = view
        .family_view::<InvalidConfigView>()
        .expect("owner conflict should retain typed invalid-config facts");
    assert_eq!(facts.reason, InvalidConfigCode::OutputManifestOwnerConflict);

    let (_, reason) = decode_invalid_config(&facts, view.string_ids())
        .expect("owner conflict should decode to its typed reason");
    let InvalidConfigReason::OutputManifestOwnerConflict { output_root, .. } = reason else {
        panic!("owner conflict should decode to its typed reason");
    };
    let context = DiagnosticRenderContext::for_report(report);
    assert_eq!(
        context.string_table.resolve(output_root),
        portable_path_text(expected_output_root),
        "the conflict names the output root the writer was asked to use"
    );
}

fn html_owner(profile: BuildProfile) -> OutputOwner {
    OutputOwner {
        builder: BuilderIdentity::html(),
        profile,
    }
}

fn read_html_manifest(root: &Path) -> ManifestReadResult {
    read_build_manifest(root, &BuilderIdentity::html(), &html_cleanup_policy())
}

fn seed_manifest(
    root: &Path,
    paths: &HashSet<PathBuf>,
    owner: &OutputOwner,
    policy: &CleanupPolicy,
) {
    let destination = root.join(BUILD_MANIFEST_FILENAME);
    let contents =
        serialize_build_manifest(&destination, paths, owner, policy).expect("valid manifest");
    fs::write(destination, contents).expect("seed prior manifest");
}

fn valid_manifest(paths: Vec<PathBuf>, profile: BuildProfile) -> ManifestReadResult {
    ManifestReadResult::Valid(BuildManifest {
        paths,
        owner: html_owner(profile),
    })
}

#[test]
fn cleanup_manifest_diff_removes_stale_managed_files() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");

    // Build A: index.html + about/index.html
    let project_a = html_project(
        vec![
            OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>Home</html>")),
            ),
            OutputFile::new(
                PathBuf::from("about/index.html"),
                FileKind::Html(String::from("<html>About</html>")),
            ),
            OutputFile::new(
                PathBuf::from("scripts/page.js"),
                FileKind::Js(String::from("console.log('about');")),
            ),
        ],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project_a,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert!(output_root.join("index.html").exists());
    assert!(output_root.join("about/index.html").exists());
    assert!(output_root.join("scripts/page.js").exists());
    assert!(output_root.join(BUILD_MANIFEST_FILENAME).exists());

    // Build B: only index.html
    let project_b = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Home v2</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project_b,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert!(output_root.join("index.html").exists());
    assert!(
        !output_root.join("about/index.html").exists(),
        "stale about/index.html should have been removed"
    );
    assert!(
        !output_root.join("scripts/page.js").exists(),
        "stale scripts/page.js should have been removed"
    );
    assert!(
        !output_root.join("about").exists(),
        "empty about/ directory should have been removed"
    );
}

#[test]
fn cleanup_manifest_diff_removes_stale_tracked_byte_assets_from_manifest() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");

    let project_a = html_project(
        vec![
            OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>Home</html>")),
            ),
            OutputFile::new(
                PathBuf::from("assets/logo.png"),
                FileKind::Bytes(vec![1, 2, 3, 4]),
            ),
        ],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project_a,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert_eq!(
        read_html_manifest(&output_root),
        valid_manifest(
            vec![
                PathBuf::from("assets/logo.png"),
                PathBuf::from("index.html")
            ],
            BuildProfile::Dev,
        )
    );
    assert!(output_root.join("assets/logo.png").exists());

    let project_b = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Home v2</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project_b,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert!(
        !output_root.join("assets/logo.png").exists(),
        "stale tracked byte asset should have been removed"
    );
}

#[test]
fn cleanup_missing_manifest_preserves_stale_html_route_alias() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(output_root.join("docs")).expect("should create docs output dir");
    fs::write(
        output_root.join("docs/basics.html"),
        "<html>stale flat route</html>",
    )
    .expect("should write stale alias");

    let manifest = read_html_manifest(&output_root);
    assert_eq!(
        manifest,
        ManifestReadResult::Recoverable {
            reason: ManifestRecoveryReason::Missing,
        }
    );

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("docs/basics/index.html"),
            FileKind::Html(String::from("<html>Docs</html>")),
        )],
        vec![PathBuf::from("docs/basics/index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert!(
        output_root.join("docs/basics.html").exists(),
        "missing manifests must preserve stale aliases until a valid manifest is available"
    );
    assert!(output_root.join("docs/basics/index.html").exists());
}

#[test]
fn cleanup_first_build_writes_manifest_without_removing() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");

    assert_path_missing(&output_root.join(BUILD_MANIFEST_FILENAME));

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Home</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert!(output_root.join("index.html").exists());
    assert!(
        output_root.join(BUILD_MANIFEST_FILENAME).exists(),
        "manifest should be written on first build"
    );

    assert_eq!(
        read_html_manifest(&output_root),
        valid_manifest(vec![PathBuf::from("index.html")], BuildProfile::Dev)
    );
}

#[test]
fn cleanup_removes_empty_parent_directories_after_deleting_managed_files() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");

    let project_a = html_project(
        vec![OutputFile::new(
            PathBuf::from("a/b/c/file.js"),
            FileKind::Js(String::from("console.log('deep');")),
        )],
        Vec::new(),
    );
    successful_compilation_value(write_project_outputs(
        &project_a,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));
    assert!(output_root.join("a/b/c/file.js").exists());

    let project_b = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html></html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project_b,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert!(
        !output_root.join("a").exists(),
        "empty parent directories should be removed after safe file deletion"
    );
}

#[test]
fn cleanup_preserves_current_explicit_directory_after_removing_stale_child() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(output_root.join("assets")).expect("should create assets directory");
    fs::write(output_root.join("assets/stale.js"), "stale").expect("should write stale asset");

    let manifest_paths: HashSet<PathBuf> = [PathBuf::from("assets/stale.js")].into_iter().collect();
    seed_manifest(
        &output_root,
        &manifest_paths,
        &html_owner(BuildProfile::Dev),
        &html_cleanup_policy(),
    );

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("assets"),
            FileKind::Directory,
        )],
        Vec::new(),
    );
    successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert!(
        output_root.join("assets").is_dir(),
        "a current explicit directory must survive stale child cleanup"
    );
    assert_path_missing(&output_root.join("assets/stale.js"));
}

#[cfg(unix)]
#[test]
fn stale_cleanup_preserves_non_regular_nodes() {
    use std::os::unix::net::UnixListener;

    let temp = tempfile::tempdir().expect("should create temp dir");
    let root = temp.path().to_path_buf();
    let socket_path = root.join("stale.sock");
    let listener = UnixListener::bind(&socket_path).expect("should create stale socket");
    let stale_path = PathBuf::from("stale.sock");

    let report = plan_stale_artifacts(
        &root.canonicalize().expect("canonical root"),
        &HashSet::new(),
        std::slice::from_ref(&stale_path),
    );

    // The socket must still exist — use symlink_metadata, not exists(),
    // so a metadata failure cannot look like absence.
    assert!(
        std::fs::symlink_metadata(&socket_path).is_ok(),
        "stale special nodes must not be unlinked"
    );
    assert!(report.removable.is_empty());
    assert_eq!(report.retained, vec![stale_path]);

    drop(listener);
}

#[test]
fn cleanup_preserves_parent_directories_when_non_managed_files_remain() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(output_root.join("docs/basics")).expect("should create docs output dir");
    fs::write(
        output_root.join("docs/basics/index.html"),
        "<html>stale nested route</html>",
    )
    .expect("should write stale html file");
    fs::write(output_root.join("docs/basics/notes.txt"), "keep me")
        .expect("should write preserved notes file");
    let manifest_paths: HashSet<PathBuf> = [PathBuf::from("docs/basics/index.html")]
        .into_iter()
        .collect();
    seed_manifest(
        &output_root,
        &manifest_paths,
        &html_owner(BuildProfile::Dev),
        &html_cleanup_policy(),
    );

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Home</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert!(
        output_root.join("docs/basics").exists(),
        "directories containing preserved files should not be pruned"
    );
    assert!(output_root.join("docs/basics/notes.txt").exists());
}

// Generic containment prose names both roots through portable display text, so this test uses
// ordinary directory names. On Windows the assertions exercise the native `\` to portable `/`
// rewrite.
#[test]
fn outside_project_output_root_names_both_roots_in_portable_text() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let project_dir = _temp.path().join("project");
    let output_root = _temp.path().join("elsewhere").join("out");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    fs::create_dir_all(&output_root).expect("should create outside output dir");

    let failure = validate_directory_output_root_safety(&output_root, &project_dir)
        .expect_err("an output root outside the project must be rejected");

    assert_eq!(
        failure.host_path.as_deref(),
        Some(output_root.as_path()),
        "the native output root stays authoritative"
    );
    let portable_output_root = portable_path_text(&output_root);
    let portable_project_root = portable_path_text(&project_dir);
    assert!(
        failure
            .message
            .contains(&format!("'{portable_output_root}'")),
        "failure text should name the portable output root, got: {}",
        failure.message
    );
    assert!(
        failure
            .message
            .contains(&format!("'{portable_project_root}'")),
        "failure text must keep the distinct project root, got: {}",
        failure.message
    );
}

#[test]
fn cleanup_unreadable_manifest_enters_recoverable_mode_and_preserves_existing_files() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(output_root.join("docs")).expect("should create docs output dir");
    fs::create_dir_all(output_root.join("custom")).expect("should create custom output dir");

    fs::write(
        output_root.join(BUILD_MANIFEST_FILENAME),
        b"\0\0\x01\x02 binary garbage \xFF\xFE",
    )
    .expect("should write garbage manifest");
    fs::write(
        output_root.join("docs/basics.html"),
        "<html>stale alias</html>",
    )
    .expect("should write stale alias");
    fs::write(
        output_root.join("custom/landing.html"),
        "<html>preserve me</html>",
    )
    .expect("should write unrelated html file");

    assert_eq!(
        read_html_manifest(&output_root),
        ManifestReadResult::Recoverable {
            reason: ManifestRecoveryReason::Unreadable,
        }
    );

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("docs/basics/index.html"),
            FileKind::Html(String::from("<html>Docs</html>")),
        )],
        vec![PathBuf::from("docs/basics/index.html")],
    );
    let summary = successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));
    let warnings = summary.into_warning_messages();
    assert_eq!(
        warnings.len(),
        1,
        "recoverable cleanup should report one warning"
    );
    assert!(
        warnings[0].contains("build manifest is unreadable"),
        "recoverable cleanup warning should identify the unreadable manifest: {warnings:?}"
    );
    assert!(
        warnings[0].contains("stale artifacts were preserved intentionally"),
        "recoverable cleanup warning should explain the preserved stale artifacts: {warnings:?}"
    );

    assert!(
        output_root.join("docs/basics.html").exists(),
        "unreadable manifests must preserve stale aliases until a valid manifest is available"
    );
    assert!(
        output_root.join("custom/landing.html").exists(),
        "unknown managed-looking files should be preserved when full manifest cleanup is unavailable"
    );
}

#[test]
fn cleanup_disabled_skips_manifest_cleanup() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    fs::create_dir_all(root.join("docs")).expect("should create temp root");
    fs::write(root.join("docs/basics.html"), "<html>stale alias</html>")
        .expect("should write stale alias");

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("docs/basics/index.html"),
            FileKind::Html(String::from("<html></html>")),
        )],
        vec![PathBuf::from("docs/basics/index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(root.clone(), None),
    ));

    assert!(root.join("docs/basics/index.html").exists());
    assert!(
        root.join("docs/basics.html").exists(),
        "cleanup-disabled builds should not remove stale files"
    );
    assert!(
        !root.join(BUILD_MANIFEST_FILENAME).exists(),
        "manifest should not be written when cleanup is disabled"
    );
}

#[test]
fn unsupported_manifest_preserves_existing_files_until_next_cleanup() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(output_root.join("about")).expect("should create about output dir");
    fs::create_dir_all(output_root.join("scripts")).expect("should create scripts output dir");

    fs::write(
        output_root.join("about/index.html"),
        "<html>stale about</html>",
    )
    .expect("should write stale html file");
    fs::write(output_root.join("scripts/page.js"), "console.log('stale');")
        .expect("should write stale js file");
    fs::write(output_root.join("notes.txt"), "keep me").expect("should write notes file");
    fs::write(
        output_root.join(BUILD_MANIFEST_FILENAME),
        "about/index.html\nscripts/page.js\nnotes.txt\n",
    )
    .expect("should write unsupported manifest");

    assert_eq!(
        read_html_manifest(&output_root),
        ManifestReadResult::Recoverable {
            reason: ManifestRecoveryReason::UnsupportedVersion,
        },
    );

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Home</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert!(
        output_root.join("about/index.html").exists(),
        "unsupported manifests must not drive stale html cleanup"
    );
    assert!(
        output_root.join("scripts/page.js").exists(),
        "unsupported manifests must not drive stale js cleanup"
    );
    assert!(
        output_root.join("notes.txt").exists(),
        "recoverable mode must preserve non-managed file types"
    );
}

/// Write a v4 manifest directly so extension-mismatch cases can vary metadata without reusing the
/// active policy's writer.
fn write_v4_manifest_text(
    root: &Path,
    builder: &str,
    profile: &str,
    extensions_csv: &str,
    paths: &[&str],
) {
    let mut lines = vec![
        String::from("# moth-manifest v4"),
        format!("# builder: {builder}"),
        format!("# profile: {profile}"),
        format!("# managed_extensions: {extensions_csv}"),
    ];
    for path in paths {
        lines.push((*path).to_string());
    }
    fs::write(root.join(BUILD_MANIFEST_FILENAME), lines.join("\n"))
        .expect("should write v4 manifest");
}

fn html_active_extensions() -> BTreeSet<String> {
    [".html", ".js", ".wasm"]
        .iter()
        .map(|extension| (*extension).to_string())
        .collect()
}

#[test]
fn read_build_manifest_accepts_equivalent_managed_extensions_in_different_order() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    write_v4_manifest_text(&root, "html", "dev", ".wasm,.html,.js", &["index.html"]);

    assert_eq!(
        read_html_manifest(&root),
        valid_manifest(vec![PathBuf::from("index.html")], BuildProfile::Dev)
    );
}

#[test]
fn read_build_manifest_normalizes_managed_extension_case_and_leading_dot() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    // Uppercase and dotless forms must normalize to the active lowercased dotted set.
    write_v4_manifest_text(&root, "html", "dev", "HTML,js,.WASM", &["index.html"]);

    assert_eq!(
        read_html_manifest(&root),
        valid_manifest(vec![PathBuf::from("index.html")], BuildProfile::Dev)
    );
}

#[test]
fn read_build_manifest_rejects_missing_managed_extension() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let manifest_extensions: BTreeSet<String> = [".html", ".js"]
        .iter()
        .map(|ext| (*ext).to_string())
        .collect();

    write_v4_manifest_text(&root, "html", "dev", ".html,.js", &["index.html"]);

    assert_eq!(
        read_html_manifest(&root),
        ManifestReadResult::RecoverableWithOwner {
            reason: ManifestRecoveryReason::ManagedExtensionsMismatch {
                manifest_extensions,
                active_extensions: html_active_extensions(),
            },
            owner: html_owner(BuildProfile::Dev),
        }
    );
}

#[test]
fn read_build_manifest_rejects_extra_managed_extension() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let manifest_extensions: BTreeSet<String> = [".css", ".html", ".js", ".wasm"]
        .iter()
        .map(|ext| (*ext).to_string())
        .collect();

    write_v4_manifest_text(
        &root,
        "html",
        "dev",
        ".html,.js,.wasm,.css",
        &["index.html"],
    );

    assert_eq!(
        read_html_manifest(&root),
        ManifestReadResult::RecoverableWithOwner {
            reason: ManifestRecoveryReason::ManagedExtensionsMismatch {
                manifest_extensions,
                active_extensions: html_active_extensions(),
            },
            owner: html_owner(BuildProfile::Dev),
        }
    );
}

#[test]
fn read_v4_recovery_retains_known_owner_after_extension_metadata_damage() {
    let cases = [
        (
            "missing",
            "# moth-manifest v4\n# builder: html\n# profile: release\nindex.html\n",
            ManifestRecoveryReason::InvalidMetadata,
        ),
        (
            "malformed",
            "# moth-manifest v4\n# builder: html\n# profile: release\n# managed_extensions: .html,,.js\nindex.html\n",
            ManifestRecoveryReason::InvalidMetadata,
        ),
        (
            "blank",
            "# moth-manifest v4\n# builder: html\n# profile: release\n# managed_extensions:\nindex.html\n",
            ManifestRecoveryReason::InvalidMetadata,
        ),
    ];

    for (_case_name, manifest_text, reason) in cases {
        let _temp1 = tempfile::tempdir().expect("should create temp dir");
        let root = _temp1.path().to_path_buf();
        fs::create_dir_all(&root).expect("should create temp root");
        fs::write(root.join(BUILD_MANIFEST_FILENAME), manifest_text)
            .expect("should write damaged v4 manifest");

        assert_eq!(
            read_html_manifest(&root),
            ManifestReadResult::RecoverableWithOwner {
                reason,
                owner: html_owner(BuildProfile::Release),
            },
            "known builder/profile ownership must survive recoverable metadata damage"
        );

        fs::remove_dir_all(&root).expect("should remove temp dir");
    }
}

#[cfg(unix)]
#[test]
fn stale_cleanup_retains_paths_with_dangling_symlink_components() {
    use std::os::unix::fs::symlink;

    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    symlink(root.join("real"), root.join("alias")).expect("should create dangling alias");

    let stale_path = PathBuf::from("alias/stale.html");
    let report = plan_stale_artifacts(
        &root.canonicalize().expect("canonical root"),
        &HashSet::new(),
        std::slice::from_ref(&stale_path),
    );

    assert!(report.removable.is_empty());
    assert!(report.retained.is_empty());
    assert!(
        fs::symlink_metadata(root.join("alias"))
            .expect("dangling alias should remain")
            .file_type()
            .is_symlink()
    );
    assert_path_missing(&root.join("real"));
}

#[test]
fn foreign_profile_in_recoverable_v4_manifest_fails_without_mutation() {
    let manifest_variants = [
        (
            "missing",
            "# moth-manifest v4\n# builder: html\n# profile: release\nindex.html\n",
        ),
        (
            "malformed",
            "# moth-manifest v4\n# builder: html\n# profile: release\n# managed_extensions: .html,,.js\nindex.html\n",
        ),
        (
            "blank",
            "# moth-manifest v4\n# builder: html\n# profile: release\n# managed_extensions:\nindex.html\n",
        ),
    ];

    for (_case_name, manifest_text) in manifest_variants {
        let _tmp_root = tempfile::tempdir().expect("should create temp dir");
        let root = _tmp_root.path().to_path_buf();
        let project_dir = root.join("project");
        let output_root = project_dir.join("dev");
        fs::create_dir_all(&output_root).expect("should create output root");
        fs::write(output_root.join("index.html"), "existing")
            .expect("should write existing output");
        fs::write(output_root.join(BUILD_MANIFEST_FILENAME), manifest_text)
            .expect("should write damaged v4 manifest");
        let previous_output = fs::read(output_root.join("index.html")).expect("output exists");
        let previous_manifest =
            fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest exists");

        let project = html_project(
            vec![OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>dev</html>")),
            )],
            vec![PathBuf::from("index.html")],
        );
        let failure = write_project_outputs(
            &project,
            &always_write_options(output_root.clone(), Some(project_dir.clone())),
        );
        assert_output_owner_conflict(&failure, &output_root);
        assert_eq!(
            fs::read(output_root.join("index.html")).expect("output should remain"),
            previous_output
        );
        assert_eq!(
            fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest should remain"),
            previous_manifest
        );
    }
}

#[test]
fn foreign_profile_with_invalid_utf8_path_record_fails_without_mutation() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let project_dir = root.join("project");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(&output_root).expect("should create output root");
    fs::write(output_root.join("index.html"), "existing").expect("should write existing output");
    let manifest_bytes = b"# moth-manifest v4\n# builder: html\n# profile: release\n# managed_extensions: .html,.js,.wasm\nindex.html\ninvalid-\xFF-path.js\n";
    fs::write(output_root.join(BUILD_MANIFEST_FILENAME), manifest_bytes)
        .expect("should write invalid-utf8 manifest");
    let previous_output = fs::read(output_root.join("index.html")).expect("output exists");
    let previous_manifest =
        fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest exists");

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>dev</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    let failure = write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    );
    assert_output_owner_conflict(&failure, &output_root);
    assert_eq!(
        fs::read(output_root.join("index.html")).expect("output should remain"),
        previous_output
    );
    assert_eq!(
        fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest should remain"),
        previous_manifest
    );
}

#[test]
fn damaged_path_table_does_not_authorise_retiring_other_records() {
    let temp = tempfile::tempdir().expect("project");
    let root = temp.path().join("dev");
    fs::create_dir(&root).expect("root");
    fs::write(root.join("old.html"), "unverified").expect("previous file");
    write_v4_manifest_text(
        &root,
        "html",
        "dev",
        ".html,.js,.wasm",
        &["old.html", "../unknown.html"],
    );
    let summary = successful_compilation_value(write_project_outputs(
        &html_project(Vec::new(), Vec::new()),
        &always_write_options(root.clone(), Some(temp.path().to_path_buf())),
    ));
    assert_eq!(
        fs::read(root.join("old.html")).expect("unverified file"),
        b"unverified"
    );
    assert_eq!(summary.into_warning_messages().len(), 1);
    assert_eq!(
        read_html_manifest(&root),
        valid_manifest(Vec::new(), BuildProfile::Dev)
    );
}

#[test]
fn case_variant_manifest_paths_enter_recoverable_mode_with_owner() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    write_v4_manifest_text(
        &root,
        "html",
        "dev",
        ".html,.js,.wasm",
        &["Pages/app.js", "pages/app.js"],
    );

    assert_eq!(
        read_html_manifest(&root),
        ManifestReadResult::RecoverableWithOwner {
            reason: ManifestRecoveryReason::InvalidMetadata,
            owner: html_owner(BuildProfile::Dev),
        }
    );
}

#[test]
fn matching_owner_with_case_variant_manifest_paths_preserves_stale_files() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let project_dir = root.join("project");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(output_root.join("Pages")).expect("should create output directory");
    fs::write(output_root.join("Pages/app.js"), "keep me").expect("should write stale output");
    write_v4_manifest_text(
        &output_root,
        "html",
        "dev",
        ".html,.js,.wasm",
        &["Pages/app.js", "pages/app.js"],
    );

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Home</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert_eq!(
        fs::read(output_root.join("Pages/app.js")).expect("ambiguous stale output should remain"),
        b"keep me"
    );
    assert_eq!(
        read_html_manifest(&output_root),
        valid_manifest(vec![PathBuf::from("index.html")], BuildProfile::Dev)
    );
}

#[test]
fn foreign_owner_with_case_variant_manifest_paths_fails_without_mutation() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let project_dir = root.join("project");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(output_root.join("Pages")).expect("should create output directory");
    fs::write(output_root.join("Pages/app.js"), "keep me").expect("should write stale output");
    write_v4_manifest_text(
        &output_root,
        "html",
        "release",
        ".html,.js,.wasm",
        &["Pages/app.js", "pages/app.js"],
    );
    let previous_output = fs::read(output_root.join("Pages/app.js")).expect("output should exist");
    let previous_manifest =
        fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest should exist");

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Home</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    let failure = write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    );
    assert_output_owner_conflict(&failure, &output_root);
    assert_eq!(
        fs::read(output_root.join("Pages/app.js")).expect("output should remain"),
        previous_output
    );
    assert_eq!(
        fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest should remain"),
        previous_manifest
    );
}

#[test]
fn read_build_manifest_rejects_malformed_v4_metadata() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    // An explicit v4 owner whose builder is not a valid identity is foreign ownership, not
    // ownerless recovery.
    write_v4_manifest_text(
        &root,
        "not a builder",
        "dev",
        ".html,.js,.wasm",
        &["index.html"],
    );

    assert_eq!(
        read_html_manifest(&root),
        ManifestReadResult::ForeignOwner {
            reason: ManifestRecoveryReason::InvalidMetadata,
            builder: "not a builder".to_string(),
            profile: "dev".to_string(),
        }
    );
}

#[test]
fn truncated_manifest_recovers_only_for_its_own_builder() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let project_dir = root.join("project");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(&output_root).expect("should create output root");
    fs::write(output_root.join("index.html"), "foreign output")
        .expect("should write existing output");
    let write_without_profile = |builder: &str| {
        fs::write(
            output_root.join(BUILD_MANIFEST_FILENAME),
            format!("# moth-manifest v4\n# builder: {builder}\n"),
        )
        .expect("should write truncated manifest");
    };

    // Another builder's truncated manifest stays foreign, so the active builder never adopts it.
    write_without_profile("game");
    let ManifestReadResult::ForeignOwner {
        reason, builder, ..
    } = read_html_manifest(&output_root)
    else {
        panic!("a truncated manifest owned by another builder must remain foreign");
    };
    assert_eq!(reason, ManifestRecoveryReason::InvalidMetadata);
    assert_eq!(builder, "game");

    let previous_output = fs::read(output_root.join("index.html")).expect("output should exist");
    let previous_manifest =
        fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest should exist");
    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Replacement</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    let failure = write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    );
    assert_output_owner_conflict(&failure, &output_root);
    assert_eq!(
        fs::read(output_root.join("index.html")).expect("output should remain"),
        previous_output
    );
    assert_eq!(
        fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest should remain"),
        previous_manifest
    );

    write_without_profile("html");
    assert_eq!(
        read_html_manifest(&output_root),
        ManifestReadResult::Recoverable {
            reason: ManifestRecoveryReason::InvalidMetadata,
        }
    );
}

#[test]
fn read_build_manifest_keeps_another_builders_declared_identity() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    // Custom builders declare their own identity, so a well-formed owner reads as that builder's
    // manifest. Cleanup preparation then rejects it as a different owner before any write.
    write_v4_manifest_text(&root, "game", "dev", ".html,.js,.wasm", &["index.html"]);

    let ManifestReadResult::Valid(manifest) = read_html_manifest(&root) else {
        panic!("a well-formed custom builder owner should read as a valid manifest");
    };
    assert_eq!(manifest.owner.builder.as_str(), "game");
}

fn assert_foreign_manifest_owner_fails_without_mutation(builder: &str, profile: &str) {
    let _temp = tempfile::tempdir().expect("should create foreign manifest temp dir");
    let root = _temp.path().to_path_buf();
    let project_dir = root.join("project");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(&output_root).expect("should create output root");
    fs::write(output_root.join("index.html"), "foreign index")
        .expect("should write foreign output");
    fs::write(output_root.join("foreign.js"), "foreign script")
        .expect("should write foreign managed output");
    write_v4_manifest_text(
        &output_root,
        builder,
        profile,
        ".html,.js,.wasm",
        &["foreign.js", "index.html"],
    );

    let previous_index = fs::read(output_root.join("index.html")).expect("index should exist");
    let previous_script = fs::read(output_root.join("foreign.js")).expect("script should exist");
    let previous_manifest =
        fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest should exist");

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Home</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    let failure = write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    );
    assert_output_owner_conflict(&failure, &output_root);
    assert_eq!(
        fs::read(output_root.join("index.html")).expect("index should remain"),
        previous_index
    );
    assert_eq!(
        fs::read(output_root.join("foreign.js")).expect("script should remain"),
        previous_script
    );
    assert_eq!(
        fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest should remain"),
        previous_manifest
    );
}

#[test]
fn unknown_v4_builder_fails_without_mutation() {
    assert_foreign_manifest_owner_fails_without_mutation("foreign-builder", "dev");
}

#[test]
fn unknown_v4_profile_fails_without_mutation() {
    assert_foreign_manifest_owner_fails_without_mutation("html", "future-profile");
}

#[test]
fn cleanup_extension_mismatch_preserves_stale_files_and_rewrites_manifest() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(output_root.join("about")).expect("should create about output dir");
    fs::create_dir_all(output_root.join("scripts")).expect("should create scripts output dir");

    fs::write(
        output_root.join("about/index.html"),
        "<html>stale about</html>",
    )
    .expect("should write stale html file");
    fs::write(output_root.join("scripts/page.js"), "console.log('stale');")
        .expect("should write stale js file");
    fs::write(output_root.join("notes.txt"), "keep me").expect("should write notes file");

    // The manifest claims a different managed-extension set, so cleanup must enter recoverable
    // mode rather than delete files under a mismatched ownership contract.
    write_v4_manifest_text(
        &output_root,
        "html",
        "dev",
        ".html,.js",
        &[
            "about/index.html",
            "scripts/page.js",
            "notes.txt",
            "index.html",
        ],
    );

    assert_eq!(
        read_html_manifest(&output_root),
        ManifestReadResult::RecoverableWithOwner {
            reason: ManifestRecoveryReason::ManagedExtensionsMismatch {
                manifest_extensions: [".html", ".js"]
                    .iter()
                    .map(|ext| (*ext).to_string())
                    .collect(),
                active_extensions: html_active_extensions(),
            },
            owner: html_owner(BuildProfile::Dev),
        }
    );

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Home</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    // Recoverable mode preserves stale files while the extension ownership differs.
    assert!(
        output_root.join("about/index.html").exists(),
        "extension mismatch must preserve stale html files"
    );
    assert!(
        output_root.join("scripts/page.js").exists(),
        "extension mismatch must preserve stale js files"
    );
    assert!(
        output_root.join("notes.txt").exists(),
        "recoverable mode must preserve non-managed file types"
    );

    // The finalize path rewrites the manifest using the active policy, so the next read is valid.
    assert_eq!(
        read_html_manifest(&output_root),
        valid_manifest(vec![PathBuf::from("index.html")], BuildProfile::Dev)
    );
}

#[test]
fn write_build_manifest_produces_sorted_output() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let paths: HashSet<PathBuf> = [
        PathBuf::from("z/page.js"),
        PathBuf::from("index.html"),
        PathBuf::from("about/index.html"),
    ]
    .into_iter()
    .collect();

    seed_manifest(
        &root,
        &paths,
        &html_owner(BuildProfile::Dev),
        &html_cleanup_policy(),
    );

    let content =
        fs::read_to_string(root.join(BUILD_MANIFEST_FILENAME)).expect("should read manifest file");
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(
        lines,
        vec![
            "# moth-manifest v4",
            "# builder: html",
            "# profile: dev",
            "# managed_extensions: .html,.js,.wasm",
            "about/index.html",
            "index.html",
            "z/page.js",
        ]
    );
}

#[test]
fn manifest_paths_round_trip_leading_and_interior_spaces() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let paths: HashSet<PathBuf> = [
        PathBuf::from(" leading.html"),
        PathBuf::from("interior name.html"),
    ]
    .into_iter()
    .collect();
    seed_manifest(
        &root,
        &paths,
        &html_owner(BuildProfile::Dev),
        &html_cleanup_policy(),
    );

    assert_eq!(
        read_html_manifest(&root),
        valid_manifest(
            vec![
                PathBuf::from(" leading.html"),
                PathBuf::from("interior name.html"),
            ],
            BuildProfile::Dev,
        )
    );

    fs::write(root.join(" leading.html"), "leading").expect("should write leading-space file");
    fs::write(root.join("interior name.html"), "interior")
        .expect("should write interior-space file");
    successful_compilation_value(write_project_outputs(
        &html_project(Vec::new(), Vec::new()),
        &always_write_options(root.clone(), Some(root.clone())),
    ));
    assert_path_missing(&root.join(" leading.html"));
    assert_path_missing(&root.join("interior name.html"));
}

#[test]
fn stale_cleanup_ignores_reserved_manifest_paths() {
    let cases = [
        (
            "exact",
            PathBuf::from(".moth_manifest"),
            PathBuf::from(".moth_manifest"),
        ),
        (
            "descendant",
            PathBuf::from(".moth_manifest/child.js"),
            PathBuf::from(".moth_manifest/child.js"),
        ),
        (
            "case_separator",
            PathBuf::from(r".MOTH_MANIFEST\child.js"),
            PathBuf::from(".MOTH_MANIFEST/child.js"),
        ),
    ];

    for (_case_name, stale_path, filesystem_path) in cases {
        let _temp2 = tempfile::tempdir().expect("should create temp dir");
        let root = _temp2.path().to_path_buf();
        fs::create_dir_all(&root).expect("should create temp root");
        if let Some(parent) = filesystem_path.parent()
            && parent != Path::new("")
        {
            fs::create_dir_all(root.join(parent)).expect("should create reserved parent");
        }
        fs::write(root.join(&filesystem_path), "must remain")
            .expect("should create reserved stale path");

        let report = plan_stale_artifacts(
            &root.canonicalize().expect("canonical root"),
            &HashSet::new(),
            std::slice::from_ref(&stale_path),
        );
        assert!(report.removable.is_empty());
        assert!(report.retained.is_empty());
        assert_eq!(
            fs::read(root.join(filesystem_path)).expect("reserved path should remain"),
            b"must remain"
        );

        fs::remove_dir_all(&root).expect("should remove temp root");
    }
}

// -------------------------
//  Output ownership and preflight tests
// -------------------------

#[test]
fn matching_v4_owner_performs_stale_cleanup() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");

    let project_a = html_project(
        vec![
            OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>Home</html>")),
            ),
            OutputFile::new(
                PathBuf::from("about/index.html"),
                FileKind::Html(String::from("<html>About</html>")),
            ),
        ],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project_a,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert!(output_root.join("about/index.html").exists());

    let project_b = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Home v2</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project_b,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert!(
        !output_root.join("about/index.html").exists(),
        "matching v4 owner should remove stale files"
    );
}

#[cfg(unix)]
#[test]
fn stale_cleanup_tracks_canonical_final_file_symlink_destination() {
    use std::os::unix::fs::symlink;

    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let project_dir = root.join("project");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(&output_root).expect("should create output root");
    fs::write(output_root.join("real.html"), "old target").expect("should create real file target");
    symlink(
        output_root.join("real.html"),
        output_root.join("alias.html"),
    )
    .expect("should create final-file alias");

    let first_project = html_project(
        vec![OutputFile::new(
            PathBuf::from("alias.html"),
            FileKind::Html(String::from("<html>first</html>")),
        )],
        vec![PathBuf::from("alias.html")],
    );
    successful_compilation_value(write_project_outputs(
        &first_project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    let second_project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>second</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &second_project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert_path_missing(&output_root.join("real.html"));
    assert!(
        fs::symlink_metadata(output_root.join("alias.html"))
            .expect("alias should remain as a symlink")
            .file_type()
            .is_symlink()
    );
    assert!(output_root.join("index.html").exists());
}

#[cfg(unix)]
#[test]
fn stale_cleanup_does_not_follow_retargeted_directory_aliases() {
    use std::os::unix::fs::symlink;

    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let project_dir = root.join("project");
    let output_root = project_dir.join("dev");
    let old_target = output_root.join("old_target");
    let new_target = output_root.join("new_target");
    fs::create_dir_all(&old_target).expect("should create old target");
    fs::create_dir_all(&new_target).expect("should create new target");
    symlink(&old_target, output_root.join("alias")).expect("should create directory alias");

    let first_project = html_project(
        vec![OutputFile::new(
            PathBuf::from("alias/old.html"),
            FileKind::Html(String::from("<html>first</html>")),
        )],
        vec![PathBuf::from("alias/old.html")],
    );
    successful_compilation_value(write_project_outputs(
        &first_project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    fs::remove_file(output_root.join("alias")).expect("should remove old directory alias");
    symlink(&new_target, output_root.join("alias")).expect("should retarget directory alias");
    fs::write(new_target.join("old.html"), "new target").expect("should create new target file");

    let second_project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>second</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &second_project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert_path_missing(&old_target.join("old.html"));
    assert_eq!(
        fs::read(new_target.join("old.html")).expect("new target should remain"),
        b"new target"
    );
}

#[test]
fn dev_then_release_against_same_v4_root_fails_without_mutation() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Dev</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));
    let previous_output = fs::read(output_root.join("index.html")).expect("output should exist");
    let previous_manifest =
        fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest should exist");

    let release_project = Project {
        output_files: vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Release</html>")),
        )],
        entry_pages: vec![PathBuf::from("index.html")],
        cleanup_policy: CleanupPolicy::html(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };
    let result = write_project_outputs(
        &release_project,
        &always_write_options_for_profile(
            output_root.clone(),
            Some(project_dir.clone()),
            BuildProfile::Release,
        ),
    );

    let reports = diagnosed_reports(&result);
    assert_eq!(reports.counts().errors, 1);
    assert_output_owner_conflict(&result, &output_root);
    assert_eq!(
        fs::read(output_root.join("index.html"))
            .expect("output should remain")
            .as_slice(),
        previous_output.as_slice()
    );
    assert_eq!(
        fs::read(output_root.join(BUILD_MANIFEST_FILENAME))
            .expect("manifest should remain")
            .as_slice(),
        previous_manifest.as_slice()
    );
}

#[test]
fn builder_owner_conflict_fails_without_mutation() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");

    let mut project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>HTML</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));
    let previous_output = fs::read(output_root.join("index.html")).expect("output should exist");
    let previous_manifest =
        fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest should exist");

    let mut string_table = StringTable::new();
    let conflicting_options = WriteOptions {
        output_plan: OutputPlan::SingleFile(SingleFileOutputPlan {
            output_root: output_root.clone(),
            project_root: Some(project_dir.clone()),
            owner: OutputOwner {
                builder: BuilderIdentity::test(),
                profile: BuildProfile::Dev,
            },
        }),
        write_mode: WriteMode::AlwaysWrite,
    };
    let prepared_failure =
        write_project_outputs_with_table(&mut project, &conflicting_options, &mut string_table)
            .expect_err("a foreign builder must not claim the output root");
    let failure =
        freeze_prepared_failure::<()>(prepared_failure, std::mem::take(&mut string_table));
    assert_output_owner_conflict(&failure, &output_root);
    let (_, diagnostic) = diagnosed_reports(&failure)
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("owner conflict diagnostic should exist");
    assert!(matches!(
        diagnostic.primary_site(),
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Absent
    ));
    assert!(
        format_terse_compilation_result(&failure)
            .iter()
            .any(|line| line.contains("already owned")),
        "owner-conflict diagnostics should retain their reason text"
    );
    assert_eq!(
        fs::read(output_root.join("index.html")).expect("output should remain"),
        previous_output
    );
    assert_eq!(
        fs::read(output_root.join(BUILD_MANIFEST_FILENAME)).expect("manifest should remain"),
        previous_manifest
    );
}

#[test]
fn manifest_reader_returns_manifest_owner_without_comparing_active_owner() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let generic_policy = CleanupPolicy::generic([".html"]);
    let paths: HashSet<PathBuf> = [PathBuf::from("index.html")].into_iter().collect();
    seed_manifest(
        &root,
        &paths,
        &OutputOwner {
            builder: BuilderIdentity::test(),
            profile: BuildProfile::Dev,
        },
        &generic_policy,
    );

    let manifest = read_build_manifest(&root, &BuilderIdentity::test(), &generic_policy);
    assert_eq!(
        manifest,
        ManifestReadResult::Valid(BuildManifest {
            owner: OutputOwner {
                builder: BuilderIdentity::test(),
                profile: BuildProfile::Dev,
            },
            paths: vec![PathBuf::from("index.html")],
        })
    );
}

#[test]
fn v3_manifest_enters_recoverable_mode() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    fs::write(
        root.join(BUILD_MANIFEST_FILENAME),
        "# moth-manifest v3\n# builder: html\n# managed_extensions: .html,.js,.wasm\nindex.html\n",
    )
    .expect("should write v3 manifest");

    let html_policy = CleanupPolicy::html();
    assert_eq!(
        read_build_manifest(&root, &BuilderIdentity::html(), &html_policy),
        ManifestReadResult::Recoverable {
            reason: ManifestRecoveryReason::UnsupportedVersion,
        },
        "v3 manifests enter recoverable mode because they lack profile identity"
    );
}

#[test]
fn managed_extension_drift_preserves_old_files() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(&output_root).expect("should create output root");

    write_v4_manifest_text(
        &output_root,
        "html",
        "dev",
        ".html,.js",
        &["about/index.html", "index.html"],
    );
    fs::create_dir_all(output_root.join("about")).expect("should create about dir");
    fs::write(output_root.join("about/index.html"), "<html>stale</html>")
        .expect("should write stale file");

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Home</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert!(
        output_root.join("about/index.html").exists(),
        "extension drift must preserve stale files"
    );

    assert_eq!(
        read_html_manifest(&output_root),
        valid_manifest(vec![PathBuf::from("index.html")], BuildProfile::Dev)
    );
}

#[test]
fn native_name_aliases_never_overwrite_an_earlier_install_or_retain_a_phantom_owner() {
    let temp = tempfile::tempdir().expect("project");
    let root = temp.path().join("_dev");
    let options = always_write_options(root.clone(), Some(temp.path().to_path_buf()));
    let site = |paths: &[&str], text: &str| {
        html_project(
            paths
                .iter()
                .map(|name| OutputFile::new(PathBuf::from(name), FileKind::Html(text.into())))
                .collect(),
            Vec::new(),
        )
    };
    let names = ["é.html", "e\u{301}.html"];
    let probe = temp.path().join(names[0]);
    fs::write(&probe, "probe").expect("probe");
    if !temp.path().join(names[1]).exists() {
        return;
    }
    successful_compilation_value(write_project_outputs(
        &site(&["index.html"], "old"),
        &options,
    ));
    let previous = fs::read(root.join(BUILD_MANIFEST_FILENAME)).expect("manifest");
    let collision = site(&["index.html", names[0], names[1]], "new");
    let error = write_project_outputs(&collision, &options).expect_err("native collision");
    assert_output_rejection(&Err(error), "file-write-failed");
    assert_eq!(fs::read(root.join("index.html")).expect("restored"), b"old");
    assert_path_missing(&root.join(names[0]));
    assert_eq!(
        fs::read(root.join(BUILD_MANIFEST_FILENAME)).expect("manifest"),
        previous
    );

    successful_compilation_value(write_project_outputs(
        &site(&["index.html", names[0]], "old"),
        &options,
    ));
    let previous = fs::read(root.join(BUILD_MANIFEST_FILENAME)).unwrap();
    let skip = skip_unchanged_options(root.clone(), Some(temp.path().to_path_buf()));
    for mode in [&options, &skip] {
        let mut claims = site(&["index.html", names[0]], "old");
        claims.output_files.push(OutputFile::new(
            names[1].into(),
            FileKind::Html("new".into()),
        ));
        let error =
            write_project_outputs(&claims, mode).expect_err("two claims on one existing file");
        assert_output_rejection(&Err(error), "canonical-destination-collision");
        assert_eq!(fs::read(root.join(names[0])).unwrap(), b"old");
        assert_eq!(fs::read(root.join("index.html")).unwrap(), b"old");
        assert_eq!(
            fs::read(root.join(BUILD_MANIFEST_FILENAME)).unwrap(),
            previous
        );
    }

    fs::write(root.join(names[0]), "stale").expect("one old entry");
    write_v4_manifest_text(&root, "html", "dev", ".html,.js,.wasm", &names);
    successful_compilation_value(write_project_outputs(&site(&[], ""), &options));
    assert_path_missing(&root.join(names[0]));
    assert_eq!(
        read_html_manifest(&root),
        valid_manifest(Vec::new(), BuildProfile::Dev)
    );
}

#[test]
fn spelling_change_keeps_an_explicit_directory_after_its_last_child_retires() {
    let temp = tempfile::tempdir().expect("project");
    let root = temp.path().join("_dev");
    let options = always_write_options(root.clone(), Some(temp.path().to_path_buf()));
    let initial = html_project(
        vec![OutputFile::new(
            "assets/old.js".into(),
            FileKind::Js("old".into()),
        )],
        Vec::new(),
    );
    successful_compilation_value(write_project_outputs(&initial, &options));
    let current = html_project(
        vec![OutputFile::new("ASSETS".into(), FileKind::Directory)],
        Vec::new(),
    );
    successful_compilation_value(write_project_outputs(&current, &options));
    assert_directory(&root.join("ASSETS"));
    assert_path_missing(&root.join("ASSETS/old.js"));
    assert!(
        fs::read_dir(&root)
            .expect("listed")
            .any(|entry| entry.expect("entry").file_name() == "ASSETS")
    );
}

#[test]
fn formerly_managed_path_still_written_by_the_builder_is_not_stale() {
    let temp = tempfile::tempdir().expect("project");
    let root = temp.path().join("dev");
    let options = always_write_options(root.clone(), Some(temp.path().to_path_buf()));
    let path = PathBuf::from("report.txt");
    let publish = |kind| {
        let project = html_project(vec![OutputFile::new(path.clone(), kind)], Vec::new());
        successful_compilation_value(write_project_outputs(&project, &options));
    };
    publish(FileKind::Bytes(b"managed".to_vec()));
    assert_eq!(
        read_html_manifest(&root),
        valid_manifest(vec![path.clone()], BuildProfile::Dev)
    );
    publish(FileKind::Html("still live".into()));
    assert_eq!(
        fs::read(root.join(&path)).expect("new output"),
        b"still live"
    );
    assert_eq!(
        read_html_manifest(&root),
        valid_manifest(Vec::new(), BuildProfile::Dev)
    );
}

#[cfg(unix)]
#[test]
fn publication_checks_write_access_and_preserves_modes_on_replacement() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().expect("project");
    let root = temp.path().join("dev");
    let options = always_write_options(root.clone(), Some(temp.path().to_path_buf()));
    let site = |parent: &str, child: &str| {
        html_project(
            vec![
                OutputFile::new("index.html".into(), FileKind::Html(parent.into())),
                OutputFile::new(child.into(), FileKind::Html(parent.into())),
            ],
            Vec::new(),
        )
    };
    let before = site("old", "news.html");
    successful_compilation_value(write_project_outputs(&before, &options));
    let manifest = root.join(BUILD_MANIFEST_FILENAME);
    let previous = fs::read(&manifest).expect("manifest");
    let news = root.join("news.html");
    let parent = root.join("index.html");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o604)).expect("distinct mode");
    for (blocked, next) in [(&news, "news.html"), (&manifest, "extra.html")] {
        fs::set_permissions(blocked, fs::Permissions::from_mode(0o444)).expect("read-only");
        let error = write_project_outputs(&site("new", next), &options).expect_err("read-only");
        assert!(
            format!("{error:?}").contains(blocked.file_name().unwrap().to_str().unwrap()),
            "{error:?}"
        );
        assert_output_rejection(&Err(error), "file-write-failed");
        assert_eq!(fs::read(&parent).expect("parent"), b"old");
        assert_eq!(fs::read(&news).expect("child"), b"old");
        assert_eq!(fs::read(&manifest).expect("manifest"), previous);
        assert_path_missing(&root.join("extra.html"));
        fs::set_permissions(blocked, fs::Permissions::from_mode(0o640)).expect("writable");
    }
    successful_compilation_value(write_project_outputs(&site("new", "extra.html"), &options));
    for (path, mode) in [(parent, 0o604), (manifest, 0o640)] {
        assert_eq!(
            fs::metadata(path).expect("installed").permissions().mode() & 0o777,
            mode
        );
    }
    assert_path_missing(&news);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn retaining_an_unmovable_stale_file_does_not_require_a_manifest_write() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    // SAFETY: querying effective identity has no side effects.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let temp = tempfile::tempdir().expect("project");
    let root = temp.path().join("_dev");
    let options = skip_unchanged_options(root.clone(), Some(temp.path().to_path_buf()));
    let page = |text: &str| OutputFile::new("index.html".into(), FileKind::Html(text.into()));
    let initial = html_project(
        vec![
            page("old"),
            OutputFile::new("fixed/stale.js".into(), FileKind::Js("old script".into())),
        ],
        Vec::new(),
    );
    successful_compilation_value(write_project_outputs(&initial, &options));
    let manifest = root.join(BUILD_MANIFEST_FILENAME);
    let old = fs::metadata(&manifest).unwrap();
    let bytes = fs::read(&manifest).unwrap();
    let fixed = root.join("fixed");
    fs::set_permissions(&fixed, fs::Permissions::from_mode(0o555)).unwrap();
    fs::set_permissions(&manifest, fs::Permissions::from_mode(0o444)).unwrap();
    let result = write_project_outputs(&html_project(vec![page("new")], Vec::new()), &options);
    fs::set_permissions(&fixed, fs::Permissions::from_mode(0o755)).unwrap();
    let warnings = successful_compilation_value(result).into_warning_messages();
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("fixed/stale.js")),
        "{warnings:?}"
    );
    assert_eq!(fs::read(root.join("index.html")).unwrap(), b"new");
    assert_eq!(fs::read(fixed.join("stale.js")).unwrap(), b"old script");
    assert_eq!(fs::metadata(&manifest).unwrap().ino(), old.ino());
    assert_eq!(fs::read(manifest).unwrap(), bytes);
}

#[test]
fn failed_stale_deletion_remains_owned_in_next_manifest() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let project_dir = root.join("project");
    let output_root = project_dir.join("dev");
    fs::create_dir_all(output_root.join("stale.html")).expect("should create stale directory");
    write_v4_manifest_text(
        &output_root,
        "html",
        "dev",
        ".html,.js,.wasm",
        &["stale.html"],
    );

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>Home</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(output_root.clone(), Some(project_dir.clone())),
    ));

    let manifest = read_html_manifest(&output_root);
    assert!(matches!(
        manifest,
        ManifestReadResult::Valid(BuildManifest { paths, .. })
            if paths.contains(&PathBuf::from("stale.html"))
                && paths.contains(&PathBuf::from("index.html"))
    ));
    assert_directory(&output_root.join("stale.html"));
}

#[test]
fn retained_stale_case_variant_rejects_batch_before_writing() {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_dir = temp.path().join("project");
    fs::create_dir(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");
    let options = always_write_options(output_root.clone(), Some(project_dir));
    let initial = html_project(
        vec![
            OutputFile::new(PathBuf::from("page.html"), FileKind::Html("old".into())),
            OutputFile::new(
                PathBuf::from("removed.html"),
                FileKind::Html("to be removed".into()),
            ),
        ],
        Vec::new(),
    );
    successful_compilation_value(write_project_outputs(&initial, &options));

    let retained = output_root.join("page.html");
    let case_variant = output_root.join("PAGE.html");
    if case_variant.exists() {
        // This regression requires both spellings to name distinct native destinations.
        return;
    }
    fs::remove_file(&retained).expect("should remove old generated page");
    fs::create_dir(&retained).expect("should replace the old page with a directory");
    fs::write(retained.join("manual.txt"), "keep").expect("should populate the directory");

    let replacement = html_project(
        vec![
            OutputFile::new(PathBuf::from("first.html"), FileKind::Html("first".into())),
            OutputFile::new(PathBuf::from("PAGE.html"), FileKind::Html("new".into())),
        ],
        Vec::new(),
    );
    let Err(failure) = write_project_outputs(&replacement, &options) else {
        panic!(
            "retained path must reject the batch before writing, observed {:?}",
            read_html_manifest(&output_root)
        );
    };
    assert_output_rejection(&Err(failure), "retained-manifest-path-conflict");
    assert_path_missing(&output_root.join("first.html"));
    assert_path_missing(&case_variant);
    assert_eq!(
        fs::read(retained.join("manual.txt")).expect("directory contents should remain"),
        b"keep"
    );
    assert_eq!(
        read_html_manifest(&output_root),
        valid_manifest(
            vec![PathBuf::from("page.html"), PathBuf::from("removed.html")],
            BuildProfile::Dev,
        )
    );

    let next = html_project(Vec::new(), Vec::new());
    successful_compilation_value(write_project_outputs(&next, &options));
    assert_path_missing(&output_root.join("removed.html"));
    assert_eq!(
        read_html_manifest(&output_root),
        valid_manifest(vec![PathBuf::from("page.html")], BuildProfile::Dev)
    );
}

#[test]
fn stale_regular_page_can_change_case() {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_dir = temp.path().join("project");
    fs::create_dir(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");
    let options = always_write_options(output_root.clone(), Some(project_dir));
    let original = html_project(
        vec![OutputFile::new(
            PathBuf::from("page.html"),
            FileKind::Html("old".into()),
        )],
        Vec::new(),
    );
    successful_compilation_value(write_project_outputs(&original, &options));

    let replacement_path = output_root.join("PAGE.html");
    if replacement_path.exists() {
        // This checks a rename between distinct native destinations.
        return;
    }
    let replacement = html_project(
        vec![OutputFile::new(
            PathBuf::from("PAGE.html"),
            FileKind::Html("new".into()),
        )],
        Vec::new(),
    );
    successful_compilation_value(write_project_outputs(&replacement, &options));
    assert_path_missing(&output_root.join("page.html"));
    assert_eq!(
        fs::read(replacement_path).expect("the new page should exist"),
        b"new"
    );
    assert_eq!(
        read_html_manifest(&output_root),
        valid_manifest(vec![PathBuf::from("PAGE.html")], BuildProfile::Dev)
    );
}

#[test]
fn manifest_writer_rejects_duplicate_portable_paths_before_replacing_valid_manifest() {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let output_root = temp.path();
    let manifest_path = output_root.join(BUILD_MANIFEST_FILENAME);
    write_v4_manifest_text(
        output_root,
        "html",
        "dev",
        ".html,.js,.wasm",
        &["page.html"],
    );

    // A post-cleanup path set can contain both spellings if removal failed.
    let paths = HashSet::from([PathBuf::from("PAGE.html"), PathBuf::from("page.html")]);
    let error = serialize_build_manifest(
        &manifest_path,
        &paths,
        &html_owner(BuildProfile::Dev),
        &html_cleanup_policy(),
    )
    .expect_err("portable duplicates must never be persisted");
    assert_output_rejection(&Err(error.into()), "manifest-path-conflict");
    assert_eq!(
        read_html_manifest(output_root),
        valid_manifest(vec![PathBuf::from("page.html")], BuildProfile::Dev)
    );
}

#[test]
fn case_only_directory_rename_preserves_unmanaged_files_and_skips_unchanged() {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_dir = temp.path().join("project");
    fs::create_dir(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("_dev");
    let options = skip_unchanged_options(output_root.clone(), Some(project_dir));

    let original = html_project(
        vec![OutputFile::new(
            PathBuf::from("blog/fourth/index.html"),
            FileKind::Html("<html>fourth</html>".into()),
        )],
        Vec::new(),
    );
    successful_compilation_value(write_project_outputs(&original, &options));

    let unmanaged_path = output_root.join("blog/fourth/keep.txt");
    fs::write(&unmanaged_path, b"mine").expect("should write unmanaged file");
    let case_insensitive = output_root.join("Blog/Fourth").exists();

    let renamed = html_project(
        vec![OutputFile::new(
            PathBuf::from("Blog/Fourth/index.html"),
            FileKind::Html("<html>fourth</html>".into()),
        )],
        Vec::new(),
    );
    successful_compilation_value(write_project_outputs(&renamed, &options));

    let child_names = |dir: &Path| {
        let mut names: Vec<String> = fs::read_dir(dir)
            .expect("should read directory")
            .map(|entry| {
                entry
                    .expect("should read entry")
                    .file_name()
                    .into_string()
                    .expect("UTF-8 name")
            })
            .collect();
        names.sort();
        names
    };
    let root_entries = child_names(&output_root);
    assert!(root_entries.iter().any(|name| name == "Blog"));
    let blog_entries = child_names(&output_root.join("Blog"));
    assert!(blog_entries.iter().any(|name| name == "Fourth"));
    assert!(!blog_entries.iter().any(|name| name == "fourth"));
    let kept_path = if case_insensitive {
        assert!(!root_entries.iter().any(|name| name == "blog"));
        output_root.join("Blog/Fourth/keep.txt")
    } else {
        // The two directories are distinct. Cleanup owns only the old managed page.
        assert_path_missing(&output_root.join("blog/fourth/index.html"));
        unmanaged_path
    };
    assert_eq!(
        fs::read(&kept_path).expect("unmanaged file should remain"),
        b"mine"
    );
    assert_eq!(
        read_html_manifest(&output_root),
        valid_manifest(
            vec![PathBuf::from("Blog/Fourth/index.html")],
            BuildProfile::Dev
        )
    );

    let unchanged = successful_compilation_value(write_project_outputs(&renamed, &options));
    assert_eq!(
        unchanged.outcome_for(Path::new("Blog/Fourth/index.html")),
        Some(OutputWriteOutcome::SkippedUnchanged)
    );
    assert_eq!(unchanged.emitted_count(), 0);
}

#[cfg(unix)]
#[test]
fn symlinked_directory_with_different_case_is_not_renamed() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_dir = temp.path().join("project");
    let output_root = project_dir.join("_dev");
    let real_dir = output_root.join("real_dir");
    fs::create_dir_all(&real_dir).expect("should create real target dir");
    symlink(&real_dir, output_root.join("blog")).expect("should create symlink");
    if !output_root.join("Blog").exists() {
        // This check requires a case-insensitive filesystem where `Blog` resolves to `blog`.
        return;
    }

    let options = always_write_options(output_root.clone(), Some(project_dir));
    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("Blog/index.html"),
            FileKind::Html("<html>via-symlink</html>".into()),
        )],
        Vec::new(),
    );
    successful_compilation_value(write_project_outputs(&project, &options));

    let names: Vec<String> = fs::read_dir(&output_root)
        .expect("should read output root")
        .map(|entry| {
            entry
                .expect("should read entry")
                .file_name()
                .into_string()
                .expect("UTF-8 name")
        })
        .collect();
    assert!(names.iter().any(|name| name == "blog"));
    assert!(!names.iter().any(|name| name == "Blog"));
    assert!(
        fs::symlink_metadata(output_root.join("blog"))
            .expect("symlink should remain")
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read(real_dir.join("index.html")).expect("target file should be written"),
        b"<html>via-symlink</html>"
    );
}

#[test]
fn foreign_manifest_owner_performs_no_case_only_rename() {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_dir = temp.path().join("project");
    let output_root = project_dir.join("_dev");
    fs::create_dir_all(output_root.join("notes")).expect("should create notes dir");
    fs::write(output_root.join("notes/index.html"), "<html>old</html>")
        .expect("should write existing page");
    write_v4_manifest_text(
        &output_root,
        "html",
        "release",
        ".html,.js,.wasm",
        &["notes/index.html"],
    );

    let options = always_write_options(output_root.clone(), Some(project_dir));
    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("Notes/index.html"),
            FileKind::Html("<html>new</html>".into()),
        )],
        Vec::new(),
    );
    let failure = write_project_outputs(&project, &options);
    assert_output_owner_conflict(&failure, &output_root);

    let names: Vec<String> = fs::read_dir(&output_root)
        .expect("should read output root")
        .map(|entry| {
            entry
                .expect("should read entry")
                .file_name()
                .into_string()
                .expect("UTF-8 name")
        })
        .collect();
    assert!(names.iter().any(|name| name == "notes"));
    assert!(!names.iter().any(|name| name == "Notes"));
}
