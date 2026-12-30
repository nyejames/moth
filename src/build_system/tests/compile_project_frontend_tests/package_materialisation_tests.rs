//! Exercises project and package discovery through frontend compilation,
//! including which roots run and which source owns a package diagnostic.

use super::*;
use crate::build_system::BuildProfile;
use crate::build_system::backend_build_context::BackendBuildContext;
use crate::build_system::build::{BuildResult, FileKind};
use crate::build_system::create_project_modules::compiled_boundary::ProjectFrontendCompilation;
use crate::build_system::create_project_modules::create_project_modules_tests::successful_compilation_value;
use crate::builder_surface::definition::CORE_SOURCE_PACKAGE_PREFIXES;
use crate::compiler_frontend::analysis::numeric_proofs::analyse_numeric_proofs;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_messages::CompileTimeEvaluationErrorReason;
use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
use crate::compiler_frontend::compiler_messages::DiagnosticSeverity;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::CompileTimeEvaluationErrorView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::MalformedCssTemplateView;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReport;
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::folded_value::OwnedFoldedString;
use crate::compiler_frontend::hir::failure_facts::{
    HirBuiltinFailureBoundary, HirBuiltinFailureSource,
};
use crate::compiler_frontend::hir::ids::HirNodeId;
use crate::compiler_frontend::hir::numeric::NumericFailureMode;
use crate::compiler_frontend::hir::reachability::{
    HirReachability, collect_reachability_from_function_link_facts,
};
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::public_interface::{
    PublicCallableReturnContract, PublicDeclarationSemantics, PublicFunctionCategory,
    PublicSemanticInterface,
};
use crate::compiler_frontend::semantic_identity::{ModuleRootRole, OriginDeclarationId};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::compiler_tests::integration_test_runner::assertions::{
    execute_html_harness_for_test, validate_success_result,
};
use crate::compiler_tests::integration_test_runner::{
    BackendId, ExpectedOutcome, SuccessExpectation, TestCaseSpec, WarningExpectation,
};
use moth_lexical::numeric::fixed_scalar::FixedScalar;

fn check_only_oversized_selected_source(package: bool) {
    use crate::compiler_frontend::source::ForcedSourceSnapshotLimitGuard;

    let _limit = ForcedSourceSnapshotLimitGuard::new(64 * 1024);
    let packages: &[RegisteredPackageFixture<'_>] = if package {
        &[(
            "builder/test/audit_test",
            PackageOrigin::Builder,
            &[("@package.moth", "$export\nvalue #= 1\n")],
        )]
    } else {
        &[]
    };
    let entry = if package {
        "@builder/test/audit_test value\n$runtime\n[:[value]]\n"
    } else {
        "[:entry]\n"
    };
    let (temporary, roots) =
        write_registered_packages_project(packages, entry, "src/@entry.moth", &[]);
    let owner = if package {
        &roots[0]
    } else {
        &temporary.path().join("src")
    };
    fs::write(
        owner.join("orphan.moth"),
        "first #= @small.mtf::Content\nbody #= @large.mtf::Content\n",
    )
    .expect("write check-only source");
    fs::write(owner.join("small.mtf"), "[:small]\n").expect("write valid selected sibling");
    fs::write(owner.join("large.mtf"), "\n".repeat(128 * 1024))
        .expect("write oversized selected content");

    let mut surface = BuilderSurface::with_mandatory_core();
    if package {
        surface
            .source_packages
            .register_filesystem_root(
                "builder/test/audit_test",
                roots[0].clone(),
                PackageOrigin::Builder,
            )
            .expect("register package");
    }
    let mut config = Config::new(temporary.path().join("src"));
    config.project_name = "docs".to_owned();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let mut source_files = None;
    let mut source_builder = None;
    let result = compile_project_frontend_with_inputs(
        &mut config,
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut surface,
        &mut warning_owner,
        &mut source_files,
        &mut source_builder,
        Default::default(),
        &BuildConfigInputSet::new(),
        FrontendCompilationMode::Check,
    );
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    let rendered = reports
        .iter()
        .map(|(report, diagnostic)| {
            (
                diagnostic.descriptor().code,
                terse::format_terse_diagnostic_view(
                    diagnostic,
                    DiagnosticRenderContext::for_report(report),
                ),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rendered.len(),
        1,
        "expected only the capacity diagnosis: {rendered:?}"
    );
    assert_eq!(rendered[0].0, "MOTH-SYNTAX-0036");
    assert!(rendered[0].1.contains("large.mtf"), "{rendered:?}");
}

#[test]
fn project_check_only_oversized_selected_source_is_diagnosed() {
    check_only_oversized_selected_source(false);
}

#[test]
fn package_check_only_oversized_selected_source_is_diagnosed() {
    check_only_oversized_selected_source(true);
}

#[test]
fn project_discovery_oversized_selected_source_is_diagnosed() {
    use crate::compiler_frontend::source::ForcedSourceSnapshotLimitGuard;

    let _limit = ForcedSourceSnapshotLimitGuard::new(64 * 1024);
    let oversized = "\n".repeat(128 * 1024);
    let result = compile_fixture_result(
        &[
            (
                "@entry.moth",
                "first #= @small.mtf::Content\nbody #= @large.mtf::Content\n$runtime\n[:entry]\n",
            ),
            ("small.mtf", "[:small]\n"),
            ("large.mtf", &oversized),
        ],
        false,
    );
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    let rendered = reports
        .iter()
        .map(|(report, diagnostic)| {
            (
                diagnostic.descriptor().code,
                terse::format_terse_diagnostic_view(
                    diagnostic,
                    DiagnosticRenderContext::for_report(report),
                ),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rendered.len(),
        1,
        "expected only the capacity diagnosis: {rendered:?}"
    );
    assert_eq!(rendered[0].0, "MOTH-SYNTAX-0036");
    assert!(rendered[0].1.contains("large.mtf"), "{rendered:?}");
}

#[test]
fn source_package_invalid_numeric_default_retains_its_source_for_directory_and_single_file() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let default_line = "limit #I32 = 2147483648";
    let package_source = format!(
        "$config\n{default_line}\n@builder/test/warnpkg value\n$export\nrun {{  -> I32:\n    return 1\n}}\n"
    );
    let warning_package_source = "value ~= \"hello\"\nresult ~= \"unset\"\n\nif value {\n    case \"one\": ~result = \"one\"\n    case \"one\": ~result = \"one\"\n    else: ~result = \"other\"\n}\n";
    let consumer_source = "@builder/test/broken run\nvalue = run()\n";

    for (entry_mode, direct_file) in [("ordinary direct file", true), ("directory", false)] {
        let temporary_directory = tempfile::tempdir().expect("should create temporary project");
        let project_root = temporary_directory.path().to_path_buf();
        let source_root = project_root.join("src");
        let package_root = project_root.join("packages/builder/test/broken");
        fs::create_dir_all(&source_root).expect("should create project source root");
        let warning_package_root = project_root.join("packages/builder/test/warnpkg");
        fs::create_dir_all(&warning_package_root)
            .expect("should create earlier warning source package root");
        fs::write(
            warning_package_root.join("@package.moth"),
            warning_package_source,
        )
        .expect("should write earlier warning source package");
        fs::create_dir_all(&package_root).expect("should create source package root");
        fs::write(
            project_root.join("@config.moth"),
            "[in project_name:docs]\n",
        )
        .expect("should write project config");
        fs::write(package_root.join("@package.moth"), &package_source)
            .expect("should write invalid source-package config default");

        let entry = if direct_file {
            let entry = source_root.join("page.moth");
            fs::write(&entry, consumer_source).expect("should write ordinary selected page");
            entry
        } else {
            fs::write(source_root.join("@entry.moth"), consumer_source)
                .expect("should write directory entry page");
            source_root.clone()
        };

        let mut config = Config::new(entry);
        config.project_name = "docs".to_owned();
        let style_directives = StyleDirectiveRegistry::built_ins();
        let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
        let mut frontend_surface = BuilderSurface::with_mandatory_core();
        frontend_surface
            .source_packages
            .register_filesystem_root("builder/test/broken", package_root, PackageOrigin::Builder)
            .expect("broken test source root should register");
        frontend_surface
            .source_packages
            .register_filesystem_root(
                "builder/test/warnpkg",
                warning_package_root,
                PackageOrigin::Builder,
            )
            .expect("warning test source root should register");

        let result = compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut frontend_surface,
            &mut warning_owner,
        );
        let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
        let warning_codes = reports
            .iter_severity(DiagnosticSeverity::Warning)
            .map(|(_, view)| view.descriptor().code.to_owned())
            .collect::<Vec<_>>();
        assert!(
            warning_codes.is_empty(),
            "{entry_mode}: diagnosed results must not carry prior successful-package warnings: {warning_codes:?}"
        );
        let errors = reports
            .iter_severity(DiagnosticSeverity::Error)
            .collect::<Vec<_>>();
        assert_eq!(errors.len(), 1, "{entry_mode}");
        let (report, view) = errors[0];
        assert_eq!(view.descriptor().code, "MOTH-SYNTAX-0008", "{entry_mode}");

        let rendered = render_compilation_result_html(&result, &project_root);
        assert!(
            default_line.lines().all(|line| rendered.contains(line)),
            "{entry_mode}: the diagnostic must render its package-owned source excerpt: {rendered}"
        );
        let position = DiagnosticRenderContext::for_report(report)
            .site_position(view.primary_site())
            .expect("invalid package default should retain its authored source position");
        assert_eq!(
            portable_path_text(&position.path),
            "@package.moth",
            "{entry_mode}: diagnostic paths are relative to their owning package boundary"
        );
        assert_eq!(position.line, default_line, "{entry_mode}");
        assert_eq!(position.start.line, 1, "{entry_mode}");
        assert_eq!(position.start.column, 13, "{entry_mode}");
        assert_eq!(position.end.line, 1, "{entry_mode}");
        assert_eq!(position.end.column, 23, "{entry_mode}");
    }
}

#[test]
fn source_package_config_inputs_are_isolated_from_project_inputs() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temporary project");
    let dir = _temp.path().to_path_buf();
    let package = dir.join("packages/builder/test/config_input");
    let src = dir.join("src");
    fs::create_dir_all(&package).expect("should create source package root");
    fs::create_dir_all(&src).expect("should create project entry root");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        src.join("@entry.moth"),
        "@builder/test/config_input helper\nproject_snapshot = 1\n$config\nenabled #Bool\nvalue = helper()\n",
    )
    .expect("should write project source contract");
    fs::write(
        package.join("@package.moth"),
        "$config\nenabled #Bool\n$export\nhelper {  -> I32:\n    return 2\n}\n",
    )
    .expect("should write source-package contract");

    let mut build_config_inputs = BuildConfigInputSet::new();
    build_config_inputs
        .insert(BuildConfigInputEntry::new(
            BuildInputName::new("enabled").expect("test input name should be valid"),
            PrimitiveBuildValue::Bool(true),
            BuildConfigValueLocation::Command(BuildCommandLocation::new(0)),
        ))
        .expect("project input should be unique");

    let mut config = Config::new(src.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let _path_fork = PathInternerFork::empty();
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root("builder/test/config_input", package, PackageOrigin::Builder)
        .expect("test source root should register");

    let result = compile_project_frontend_with_inputs(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
        &mut None,
        &mut None,
        Default::default(),
        &build_config_inputs,
        FrontendCompilationMode::Canonical,
    );
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);

    let matching = reports
        .iter_severity(DiagnosticSeverity::Error)
        .filter(|(_, view)| {
            view.descriptor().code == "MOTH-CONFIG-0001"
                && view.reason_key() == Some("invalid_config.missing_config_input")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        matching.len(),
        1,
        "exactly one missing-input diagnostic expected"
    );
    let (report, view) = matching[0];
    assert!(
        view.string_ids()
            .iter()
            .any(|key| report.context().strings().resolve(*key) == "enabled"),
        "the missing-input diagnostic should name the enabled contract"
    );
    let span = match view.primary_site() {
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Local(span)
        | crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Foreign {
            span,
            ..
        } => span,
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Absent => {
            panic!("source-package config diagnostic should retain its authored span")
        }
    };
    assert_ne!(
        span.source(),
        crate::compiler_frontend::source::SourceId::COMPILATION_ROOT,
        "source-package diagnostics must not use the synthetic compilation-root span",
    );
    let position = DiagnosticRenderContext::for_report(report)
        .site_position(view.primary_site())
        .expect("source-package diagnostics should retain source context");
    assert_eq!(position.source, span.source());
    assert_eq!(
        position.start.line + 1,
        1,
        "the missing-input frame should use the package snapshot's own line 1, not the project entry's line 3"
    );
    assert_eq!(
        position.line, "$config",
        "the package snapshot's line 1 is the package's own `$config` marker"
    );
    let rendered = render_compilation_result_html(&result, &dir);
    assert!(
        !rendered.contains("project_snapshot = 1"),
        "the package diagnostic must not use the colliding project snapshot: {rendered}"
    );
}

/// One registered package fixture: prefix, origin, and authored files.
pub(super) type RegisteredPackageFixture<'a> = (&'a str, PackageOrigin, &'a [(&'a str, &'a str)]);
/// Rendered authored diagnostic site: path, zero-based line, zero-based column.
type DiagnosticSite = (String, u32, u32);

/// Compile one project with a registered source-backed package through the real builder frontend.
///
/// WHY: registered packages enter the lane only through the builder surface, so both package
///      facade-role regressions need the same real-root registration and project entry shape.
pub(super) fn compile_registered_package_project(
    package_prefix: &str,
    package_files: &[(&str, &str)],
    project_entry: &str,
) -> CompilationResult<ProjectFrontendCompilation> {
    compile_registered_packages_project(
        &[(
            package_prefix,
            crate::builder_surface::PackageOrigin::Builder,
            package_files,
        )],
        project_entry,
    )
}

/// Compile one project with any number of registered source-backed packages.
///
/// WHY: cross-boundary route collisions need two registered packages in one ordinary build. One
///      setup owner keeps both boundaries on the same real registration and project-entry shape
///      the single-package helper already uses.
pub(super) fn compile_registered_packages_project(
    packages: &[RegisteredPackageFixture<'_>],
    project_entry: &str,
) -> CompilationResult<ProjectFrontendCompilation> {
    compile_registered_packages_project_retained(packages, project_entry).1
}

/// Keep the temporary project alive when the test also renders host-relative diagnostic paths.
pub(super) fn compile_registered_packages_project_retained(
    packages: &[RegisteredPackageFixture<'_>],
    project_entry: &str,
) -> (
    tempfile::TempDir,
    CompilationResult<ProjectFrontendCompilation>,
) {
    compile_registered_packages_project_with_damaged_sources(packages, project_entry, &[])
}

pub(super) fn compile_registered_packages_project_with_damaged_sources(
    packages: &[RegisteredPackageFixture<'_>],
    project_entry: &str,
    damaged_sources: &[(&str, &str, &[u8])],
) -> (
    tempfile::TempDir,
    CompilationResult<ProjectFrontendCompilation>,
) {
    let (temp, package_roots) = write_registered_packages_project(
        packages,
        project_entry,
        "src/@entry.moth",
        damaged_sources,
    );
    let dir = temp.path().to_path_buf();

    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    for (&(package_prefix, origin, _), package_root) in packages.iter().zip(package_roots) {
        frontend_surface
            .source_packages
            .register_filesystem_root(package_prefix, package_root, origin)
            .expect("the test package root should register");
    }

    let mut config = Config::new(dir.join("src"));
    config.project_name = "docs".to_owned();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let result = compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    );
    (temp, result)
}

/// Write one project fixture with registered source-backed package roots on disk.
///
/// Returns the retained temporary directory and each package root in fixture order.
fn write_registered_packages_project(
    packages: &[RegisteredPackageFixture<'_>],
    project_entry: &str,
    entry_relative_path: &str,
    damaged_sources: &[(&str, &str, &[u8])],
) -> (tempfile::TempDir, Vec<PathBuf>) {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let dir = temp.path().to_path_buf();
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    let entry_path = dir.join(entry_relative_path);
    fs::create_dir_all(entry_path.parent().expect("the entry has a parent"))
        .expect("should create the entry directory");
    fs::write(entry_path, project_entry).expect("should write project entry");

    let mut package_roots = Vec::with_capacity(packages.len());
    for &(package_prefix, _, package_files) in packages {
        let package_root = dir.join("packages").join(package_prefix);
        fs::create_dir_all(&package_root).expect("should create package root");
        for &(relative_path, contents) in package_files {
            let path = package_root.join(relative_path);
            fs::create_dir_all(path.parent().expect("package files have a parent"))
                .expect("should create package source directory");
            fs::write(&path, contents).expect("should write package source");
        }
        for &(damaged_prefix, relative_path, bytes) in damaged_sources {
            if damaged_prefix == package_prefix {
                fs::write(package_root.join(relative_path), bytes)
                    .expect("should write damaged package source");
            }
        }
        package_roots.push(package_root);
    }
    (temp, package_roots)
}

/// Compile and execute one project with registered source packages through the HTML builder.
///
/// WHY: a consumer folding a package const function is only proven by the value the production
///      runtime receives, not by frontend success alone.
fn render_registered_packages_html(
    packages: &[RegisteredPackageFixture<'_>],
    project_entry: &str,
) -> String {
    render_registered_packages_html_with_flags(packages, project_entry, &[])
}

/// Execute one registered-package project under an explicit build profile.
fn render_registered_packages_html_with_flags(
    packages: &[RegisteredPackageFixture<'_>],
    project_entry: &str,
    flags: &[crate::compiler_frontend::Flag],
) -> String {
    let (_temp, result) = build_registered_packages_html(packages, project_entry, false, flags);
    let mut built = successful_compilation_value(result);
    let rendered =
        crate::compiler_tests::integration_test_runner::assertions::execute_html_harness_for_test(
            &mut built,
        )
        .expect("the registered package const fold should execute");
    assert_eq!(
        rendered.runtime_error_message(),
        None,
        "the executed project must not raise a runtime error: {:?}",
        rendered.events()
    );
    rendered.combined_output()
}

/// Use the same registered package roots for directory and explicitly selected entry builds.
fn build_registered_packages_html(
    packages: &[RegisteredPackageFixture<'_>],
    project_entry: &str,
    direct_entry: bool,
    flags: &[crate::compiler_frontend::Flag],
) -> (tempfile::TempDir, CompilationResult<BuildResult>) {
    let (temp, package_roots) =
        write_registered_packages_project(packages, project_entry, "@entry.moth", &[]);
    let builder = RegisteredPackagesHtmlBuilder {
        packages: packages
            .iter()
            .zip(package_roots)
            .map(|((package_prefix, _, _), package_root)| {
                ((*package_prefix).to_owned(), package_root)
            })
            .collect(),
    };
    let entry_file = temp.path().join("@entry.moth");
    let entry = if direct_entry {
        entry_file.as_path()
    } else {
        temp.path()
    };
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let result = build_project(
        &builder,
        entry
            .to_str()
            .expect("temporary project path should be UTF-8"),
        flags,
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});
    (temp, result)
}

#[test]
fn linked_source_package_wat_rejection_points_to_the_wrapper_call() {
    let package_prefix = "builder/test/probes";
    let package_files = [
        (
            "@package.moth",
            r#"@probe.wat read_probe

Item = {}
read_private {
    value I32 -> I32
:
    return read_probe(value)
}

$export
probe_value {
    witness Item -> I32
:
    return read_private(5)
}
"#,
        ),
        (
            "probe.wat",
            include_str!(
                "../../../../tests/cases/external_wat_direct_wasm_rejected/input/probe.wat"
            ),
        ),
    ];
    let packages = [(
        package_prefix,
        PackageOrigin::Builder,
        package_files.as_slice(),
    )];
    // An ordinary cross-module call is rejected in the entry before linked validation.
    // A generated wrapper selects its package-private callee before that final gate.
    let entry = "@builder/test/probes probe_value\n\nreading = probe_value(5)\n$runtime\n[:reading=[reading]]\n";
    assert_eq!(
        render_registered_packages_html(&packages, entry),
        "reading=6"
    );
    let (temp, result) = build_registered_packages_html(
        &packages,
        entry,
        false,
        &[crate::compiler_frontend::Flag::HtmlWasm],
    );

    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    let (report, diagnostic) = reports
        .iter()
        .find(|(_, diagnostic)| diagnostic.descriptor().code == "MOTH-RULE-0058")
        .unwrap_or_else(|| panic!("expected a WAT capability diagnostic: {}", crate::compiler_frontend::compiler_messages::render::terse::format_terse_diagnostic_reports(reports).join("\n")));
    let primary = DiagnosticRenderContext::for_report(report)
        .site_position(diagnostic.primary_site())
        .expect("the linked WAT call must resolve to an authored source");
    let package_facade = temp
        .path()
        .join("packages")
        .join(package_prefix)
        .join("@package.moth")
        .canonicalize()
        .expect("the package facade should exist");
    assert_eq!(primary.host_path, Some(package_facade.as_path()));
    assert_eq!((primary.start.line, primary.start.column), (6, 11));
    assert_eq!((primary.end.line, primary.end.column), (6, 21));
}

const COUNTER_PACKAGE: &str = "builder/test/counterpkg";
const COUNTER_MODEL: &str = include_str!(
    "../../../../tests/cases/receiver_facade_private_counter_runtime/input/relay/counters/model.moth"
);
const COUNTER_PACKAGE_FILES: &[(&str, &str)] = &[
    (
        "@package.moth",
        include_str!(
            "../../../../tests/cases/receiver_facade_private_counter_runtime/input/relay/@mod.moth"
        ),
    ),
    (
        "counters/@mod.moth",
        include_str!(
            "../../../../tests/cases/receiver_facade_private_counter_runtime/input/relay/counters/@mod.moth"
        ),
    ),
    ("counters/model.moth", COUNTER_MODEL),
    (
        "counters/operations.moth",
        include_str!(
            "../../../../tests/cases/receiver_facade_private_counter_runtime/input/relay/counters/operations.moth"
        ),
    ),
    (
        "counters/disconnected.moth",
        "@model Counter\n\nparked_count {this Counter -> I32: return this._state.value}\n",
    ),
];
const COUNTER_PACKAGES: &[RegisteredPackageFixture<'_>] = &[(
    COUNTER_PACKAGE,
    PackageOrigin::Builder,
    COUNTER_PACKAGE_FILES,
)];

const COUNTER_ENTRY: &str = include_str!(
    "../../../../tests/cases/receiver_facade_private_counter_runtime/input/@entry.moth"
);

#[test]
fn scoped_support_private_counter_renders_selected_methods_through_reexport() {
    let project = write_project_fixture(&[("@entry.moth", COUNTER_ENTRY)]);
    let relay = project.path().join("relay");
    fs::create_dir_all(relay.join("counters")).unwrap();
    for (file, text) in COUNTER_PACKAGE_FILES {
        fs::write(relay.join(file), text).unwrap();
    }
    assert_html_output(project.path(), "Visits initial=4 reset=0");
}

#[test]
fn registered_private_counter_renders_selected_methods_through_reexport() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let runtime_entry = COUNTER_ENTRY.replacen("@relay ", &format!("@{COUNTER_PACKAGE} "), 1);
    // Wasm cannot execute mutable receivers, cross-module calls or live Custom Type storage.
    // Fold the private state update and selected getter before emitting the same runtime fragment.
    let folded_entry = format!(
        "@{COUNTER_PACKAGE} snapshot_counter\n\
         \n\
         before #= snapshot_counter(\"Visits\")\n\
         after #= snapshot_counter(\"Visits\", cleared = true)\n\
         label #= after.label\n\
         initial #= before.snapshot_count()\n\
         total #= after.snapshot_count()\n\
         \n\
         $runtime\n\
         [:[label] initial=[initial] reset=[total]]\n"
    );
    let mut expectation = SuccessExpectation {
        warnings: WarningExpectation::Forbid,
        success_contract: None,
        artifact_assertions: Vec::new(),
        golden: Default::default(),
        rendered_output: Default::default(),
        artifacts_must_not_exist: Vec::new(),
    };
    expectation.rendered_output.exact = Some("Visits initial=4 reset=0".to_owned());

    for (backend, source) in [
        (BackendId::Html, runtime_entry.as_str()),
        (BackendId::HtmlWasm, folded_entry.as_str()),
    ] {
        for direct_entry in [false, true] {
            let flags = backend.default_flags();
            let (temp, result) =
                build_registered_packages_html(COUNTER_PACKAGES, source, direct_entry, &flags);
            let built = successful_compilation_value(result);
            let (built, warnings) = match built.finish_output(Ok(())) {
                Ok(CompilationOutcome::Success { value, warnings }) => (value, warnings),
                _ => panic!("counter build should finalise its diagnostics"),
            };
            let case = TestCaseSpec {
                display_name: "registered private counter".to_owned(),
                case_id: "registered_private_counter".to_owned(),
                manifest_relative_path: String::new(),
                fixture_root: temp.path().to_owned(),
                tags: Vec::new(),
                contract: None,
                role: None,
                backend_id: backend,
                entry_path: temp.path().join("@entry.moth"),
                flags,
                expected: ExpectedOutcome::Success(expectation.clone()),
            };
            let rendered = validate_success_result(&case, built, warnings, &expectation);
            assert!(
                rendered.passed,
                "{backend:?} {direct_entry:?}: {:?}",
                rendered.failure_reason
            );
        }
    }
}

#[test]
fn private_member_labels_distinguish_same_named_package_facades() {
    use crate::compiler_frontend::compiler_messages::render::terminal::format_terminal_locations_for_test;
    let provider = "$export\nMeter = (_active Bool)\nsecret {this Meter -> Bool:\n    return this._active\n}\n\
        $export\nmake_meter { -> Meter:\n    return Meter(true)\n}\n";
    for (access, reason, declaration) in [
        ("secret()", "invalid_field_access.unselected_method", "3:1"),
        ("_active", "invalid_field_access.private_field", "2:10"),
    ] {
        let caller = format!(
            "@builder/test/meters make_meter\n$export\nread {{ -> Bool:\n    meter = make_meter()\n    return meter.{access}\n}}\n"
        );
        let (project, result) = compile_registered_packages_project_retained(
            &[
                (
                    "builder/test/meters",
                    PackageOrigin::Builder,
                    &[("@package.moth", provider)],
                ),
                (
                    "builder/test/readers",
                    PackageOrigin::Builder,
                    &[("@package.moth", &caller)],
                ),
            ],
            "@builder/test/readers read\n[:unused]\n",
        );
        let root = project.path().canonicalize().unwrap();
        let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
        let (report, view) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .unwrap();
        let html = render_compilation_result_html(&result, &root);
        assert_eq!(
            view.reason_key(),
            Some(reason),
            "{}: {html}",
            view.descriptor().code
        );
        let context = DiagnosticRenderContext::for_report(report);
        let terminal = format_terminal_locations_for_test(view, context, &root);
        let location = format!("info: packages/builder/test/meters/@package.moth:{declaration}");
        assert_eq!(terminal[1], location);
        assert!(html.contains(&location), "{html}");
        let donor_root = root.join("packages/builder/test/meters");
        let terminal = format_terminal_locations_for_test(view, context, &donor_root);
        let absolute = portable_path_text(donor_root.join("@package.moth"));
        assert_eq!(terminal[1], format!("info: {absolute}:{declaration}"));
    }
}

#[test]
fn registered_private_counter_rejects_each_external_access_before_target_validation() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    const FIELD_ACCESS: &str = "MOTH-RULE-0048";
    let rejections = [
        (
            "make_counter",
            "value = counter._state",
            "_state",
            FIELD_ACCESS,
            Some("invalid_field_access.private_field"),
            Some("_state"),
        ),
        (
            "make_counter",
            "~counter._state.value = 0",
            "_state",
            FIELD_ACCESS,
            Some("invalid_field_access.private_field"),
            Some("_state"),
        ),
        (
            "make_counter",
            "~counter.set_count(2)",
            "set_count",
            FIELD_ACCESS,
            Some("invalid_field_access.unselected_method"),
            Some("set_count"),
        ),
        (
            "make_counter",
            "value = counter.misspelled_count()",
            "misspelled_count",
            FIELD_ACCESS,
            Some("invalid_field_access.unknown_member"),
            None,
        ),
        (
            "make_counter",
            "value = counter.parked_count()",
            "parked_count",
            FIELD_ACCESS,
            Some("invalid_field_access.unknown_member"),
            None,
        ),
        ("State", "", "State", "MOTH-IMPORT-0011", None, None),
        (
            "Counter",
            "replacement = Counter(\"Bypass\")",
            "Counter",
            FIELD_ACCESS,
            Some("invalid_field_access.private_constructor"),
            Some("_state"),
        ),
    ];

    for (selection, action, token, code, reason, declaration) in rejections {
        let setup = if selection == "make_counter" {
            "counter ~= make_counter(\"Visits\")\n"
        } else {
            ""
        };
        let source = format!("@{COUNTER_PACKAGE} {selection}\n\n{setup}{action}\n");

        for backend in [BackendId::Html, BackendId::HtmlWasm] {
            for direct_entry in [false, true] {
                let (temp, result) = build_registered_packages_html(
                    COUNTER_PACKAGES,
                    &source,
                    direct_entry,
                    &backend.default_flags(),
                );
                let case = (selection, action, backend, direct_entry);
                let reports =
                    super::super::create_project_modules_tests::diagnosed_reports(&result);
                let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
                let (report, diagnostic) = errors.next().expect("expected an access diagnostic");
                assert!(errors.next().is_none(), "{case:?}");
                assert_eq!(
                    (diagnostic.descriptor().code, diagnostic.reason_key()),
                    (code, reason),
                    "{case:?}"
                );
                if code == FIELD_ACCESS {
                    assert!(
                        diagnostic.string_ids().iter().all(|candidate| !matches!(
                            report.context().strings().resolve(*candidate),
                            "_state" | "set_count" | "parked_count"
                        )),
                        "{case:?}: suggestions must not expose private members"
                    );
                }

                let context = DiagnosticRenderContext::for_report(report);
                let primary = context
                    .site_position(diagnostic.primary_site())
                    .expect("expected the consumer's offending token");
                let root = temp
                    .path()
                    .canonicalize()
                    .expect("canonical temporary project");
                let entry = root.join("@entry.moth");
                assert_eq!(primary.host_path, Some(entry.as_path()), "{case:?}");
                let range = primary.byte_range.start as usize..primary.byte_range.end as usize;
                let start = source.rfind(token).expect("offending use after any import");
                assert_eq!(range, start..start + token.len(), "{case:?}");
                let mut related = diagnostic
                    .durable_labels()
                    .filter_map(|label| context.site_position(label.site));
                if let Some(declaration) = declaration {
                    let model = root
                        .join("packages")
                        .join(COUNTER_PACKAGE)
                        .join("counters/model.moth");
                    let site = related
                        .next()
                        .expect("expected the package declaration label");
                    assert_eq!(site.host_path, Some(model.as_path()), "{case:?}");
                    let range = site.byte_range.start as usize..site.byte_range.end as usize;
                    let start = COUNTER_MODEL
                        .find(declaration)
                        .expect("declaration before uses");
                    assert_eq!(range, start..start + declaration.len(), "{case:?}");
                } else {
                    assert!(related.next().is_none(), "{case:?}");
                }
            }
        }
    }
}

#[test]
fn canonical_mode_compiles_facade_only_project_as_package_assembly() {
    let frontend = compile_fixture(&[(
        "@package.moth",
        "$export @forms\nlabel #= \"facade\"\n$export @forms/deep\nvalue #= 1\n$export\nroot_label #= \"root\"\n",
    )]);
    assert!(
        frontend.project.structure.entry_modules().is_empty(),
        "a project with no @entry.moth must select no entries"
    );
    let facade = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .next()
        .expect("the project package facade must still compile");
    assert!(
        facade.module.executable.hir.start_function.is_none(),
        "an API-only facade with nested routes must own no executable entry"
    );
    assert!(
        facade.module.metadata.entry.is_none(),
        "an API-only facade with nested routes must not publish entry metadata"
    );

    let compilation = crate::build_system::build::ProjectCompilation::from_frontend(frontend)
        .expect("an entryless facade project should assemble without an entry");

    assert_eq!(compilation.entry_count(), 0);
    let assembly = compilation
        .package_assembly()
        .expect("the project package surface should be exposed as ProjectPackageAssembly");
    let mut exported_bindings = assembly
        .facade_interface(&compilation)
        .export_bindings
        .iter()
        .map(|binding| {
            (
                binding.route().as_str().to_owned(),
                binding.public_name().to_owned(),
            )
        })
        .collect::<Vec<_>>();
    exported_bindings.sort();
    assert_eq!(
        exported_bindings,
        [
            (String::new(), "root_label".to_owned()),
            ("forms".to_owned(), "label".to_owned()),
            ("forms/deep".to_owned(), "value".to_owned()),
        ],
        "the package surface must publish the root and nested route bindings exactly"
    );
}

#[test]
fn registered_support_only_package_compiles_its_external_surface() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let frontend = successful_compilation_value(compile_registered_package_project(
        "builder/test/supportpkg",
        &[("@package.moth", "$export\nsupport_label #= \"support\"\n")],
        "@builder/test/supportpkg support_label\n$runtime\n[:[support_label]]\n",
    ));
    assert_eq!(
        frontend.source_packages.len(),
        1 + CORE_SOURCE_PACKAGE_PREFIXES.len(),
        "directory compilation publishes the imported package plus the mandatory Core roots"
    );
    let package = frontend
        .source_packages
        .iter()
        .find(|package| package.package_identity.name() == "builder/test/supportpkg")
        .expect("the imported package boundary should be retained");
    let artifact = package
        .boundary
        .modules
        .artifact(package.root_module_id)
        .expect("the package root slot should resolve")
        .expect("the support-only package root should compile");
    assert!(
        artifact.normal_interface.is_none(),
        "a support-only package never fabricates a normal interface"
    );
    let support = artifact
        .support_interface
        .as_ref()
        .expect("a support-only package publishes its support surface");
    assert_eq!(
        support.module_origin.role(),
        crate::compiler_frontend::semantic_identity::ModuleRootRole::Support
    );
    assert_eq!(
        frontend
            .project
            .successful_artefacts_in_module_id_order()
            .count(),
        1,
        "the importing project compiles against the package surface"
    );
}

#[test]
fn registered_triple_root_package_keeps_its_entry_dormant() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let frontend = successful_compilation_value(compile_registered_package_project(
        "builder/test/triplepkg",
        &[
            ("@mod.moth", "$export\nnormal_label #= \"normal\"\n"),
            (
                "@package.moth",
                "$export @widgets\nsupport_value #= \"support\"\n$export\nsupport_label #= \"support\"\n",
            ),
            ("@entry.moth", "package_runtime ~= 1\n"),
        ],
        "@builder/test/triplepkg support_label\n@builder/test/triplepkg/widgets support_value\n\n$runtime\n[:[support_label] [support_value]]\n",
    ));
    assert_eq!(
        frontend.source_packages.len(),
        1 + CORE_SOURCE_PACKAGE_PREFIXES.len()
    );
    let package = frontend
        .source_packages
        .iter()
        .find(|package| package.package_identity.name() == "builder/test/triplepkg")
        .expect("the imported package boundary should be retained");
    let artifact = package
        .boundary
        .modules
        .artifact(package.root_module_id)
        .expect("the package root slot should resolve")
        .expect("the triple-root package root should compile");
    assert!(
        artifact.normal_interface.is_some(),
        "the triple-root package keeps its normal facade"
    );
    assert!(
        artifact
            .support_interface
            .as_ref()
            .is_some_and(|interface| interface.export_bindings.iter().any(|binding| {
                binding.route().as_str() == "widgets" && binding.public_name() == "support_value"
            })),
        "the package support facade must publish its nested route beside the dormant entry"
    );
    assert!(
        artifact.support_interface.is_some(),
        "the triple-root package publishes its support facade as the external surface"
    );
    let package_entry = artifact
        .module
        .metadata
        .entry
        .as_ref()
        .expect("the triple-root package compiles its own entry");
    assert!(
        package_entry.entry_point.ends_with("@entry.moth"),
        "the package entry stays package-owned"
    );

    let compilation = ProjectCompilation::from_frontend(frontend)
        .expect("the successful package and project boundaries should assemble");
    let entries = compilation.entries();
    assert_eq!(
        entries.len(),
        1,
        "importing a package never activates its package entry"
    );
    assert!(
        entries[0]
            .module
            .metadata
            .entry
            .as_ref()
            .is_some_and(|entry| entry.entry_point.ends_with("src/@entry.moth")),
        "the only active project entry is the project's own @entry.moth"
    );
}

/// Retains the production HTML backend while registering source package roots.
///
/// WHY: a runtime assertion needs the package faces registered before the real frontend and
///      backend run, while still exercising the ordinary `@builder/...` consumer route.
pub(super) struct RegisteredPackagesHtmlBuilder {
    pub(super) packages: Vec<(String, PathBuf)>,
}

impl BackendBuilder for RegisteredPackagesHtmlBuilder {
    type Error = std::convert::Infallible;

    fn frontend_surface(&self) -> BuilderSurface {
        let mut surface = HtmlProjectBuilder::new().frontend_surface();
        for (package_prefix, package_root) in &self.packages {
            surface
                .source_packages
                .register_filesystem_root(
                    package_prefix.clone(),
                    package_root.clone(),
                    PackageOrigin::Builder,
                )
                .expect("the test package root should register");
        }
        surface
    }

    fn validate_project_config(
        &self,
        config: &Config,
        strings: &mut DiagnosticStringBuilder<'_>,
    ) -> Result<(), ProjectConfigError> {
        HtmlProjectBuilder::new().validate_project_config(config, strings)
    }

    fn build_backend(
        &self,
        compilation: ProjectCompilation,
        config: &Config,
        build_profile: BuildProfile,
        flags: &[crate::compiler_frontend::Flag],
        context: &mut BackendBuildContext<'_>,
    ) -> Result<Project, crate::build_system::build::BackendInvocationFailure<Self::Error>> {
        HtmlProjectBuilder::new().build_backend(compilation, config, build_profile, flags, context)
    }
}

/// Which resolved path a diagnostic site assertion names.
#[derive(Clone, Copy)]
enum DiagnosticSitePath {
    Logical,
    CanonicalHost,
}

/// Render one diagnostic's primary site and, when present, its related authored site.
pub(super) fn diagnostic_sites<T>(
    result: &CompilationResult<T>,
    code: &str,
) -> (DiagnosticSite, Option<DiagnosticSite>) {
    diagnostic_sites_with_path(result, code, DiagnosticSitePath::Logical)
}

/// Render one diagnostic's primary and related sites as canonical host paths.
///
/// WHY: a foreign package label resolves its own boundary-relative logical path, so two
///      boundaries can both render `@package.moth`. Canonical paths prove which authored file
///      owns each site; the report's site resolution still supplies the exact position.
pub(super) fn diagnostic_canonical_sites<T>(
    result: &CompilationResult<T>,
    code: &str,
) -> (DiagnosticSite, Option<DiagnosticSite>) {
    diagnostic_sites_with_path(result, code, DiagnosticSitePath::CanonicalHost)
}

fn diagnostic_sites_with_path<T>(
    result: &CompilationResult<T>,
    code: &str,
    path_display: DiagnosticSitePath,
) -> (DiagnosticSite, Option<DiagnosticSite>) {
    let reports = super::super::create_project_modules_tests::diagnosed_reports(result);
    let (report, diagnostic) = reports
        .iter()
        .find(|(_, diagnostic)| diagnostic.descriptor().code == code)
        .unwrap_or_else(|| panic!("expected diagnostic {code}"));
    let context = DiagnosticRenderContext::for_report(report);
    let site =
        |site: crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef<'_>| {
            let position = context
                .site_position(site)
                .unwrap_or_else(|| panic!("{code} site must resolve to authored source"));
            let path = match path_display {
                DiagnosticSitePath::Logical => portable_path_text(&position.path),
                DiagnosticSitePath::CanonicalHost => portable_path_text(
                    position
                        .host_path
                        .unwrap_or_else(|| panic!("{code} site must resolve to a physical source")),
                ),
            };
            (path, position.start.line, position.start.column)
        };
    let related = diagnostic.durable_labels().find_map(|label| {
        (!matches!(
            label.site,
            crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Absent
        ))
        .then_some(label.site)
    });
    (site(diagnostic.primary_site()), related.map(site))
}

#[test]
fn directory_graph_retains_diagnostics_from_later_independent_source_packages() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _tmp_dir = tempfile::tempdir().expect("should create temp dir");
    let dir = _tmp_dir.path().to_path_buf();
    let first_package = dir.join("packages/builder/test/first");
    let second_package = dir.join("packages/builder/test/second");
    fs::create_dir_all(&first_package).expect("should create first package");
    fs::create_dir_all(&second_package).expect("should create second package");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(dir.join("@entry.moth"), "value = 1\n").expect("should write project root");
    fs::write(
        first_package.join("@package.moth"),
        "$export\nfirst {  -> I32:\n    return missing_first_package_value\n}\n",
    )
    .expect("should write first diagnosed package");
    fs::write(
        second_package.join("@package.moth"),
        "$export\nsecond {  -> I32:\n    return missing_second_package_value\n}\n",
    )
    .expect("should write second diagnosed package");

    let expected_paths = [&first_package, &second_package].map(|root| {
        fs::canonicalize(root.join("@package.moth")).expect("should resolve package source")
    });
    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let _path_fork = PathInternerFork::empty();
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root("builder/test/first", first_package, PackageOrigin::Builder)
        .expect("test source root should register");
    frontend_surface
        .source_packages
        .register_filesystem_root(
            "builder/test/second",
            second_package,
            PackageOrigin::Builder,
        )
        .expect("test source root should register");

    let result = compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    );
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);

    let mut diagnosed_paths = reports
        .iter_severity(DiagnosticSeverity::Error)
        .map(|(report, view)| {
            let position = DiagnosticRenderContext::for_report(report)
                .site_position(view.primary_site())
                .expect("package diagnostic should retain its source location");
            assert_eq!(position.path, PathBuf::from("@package.moth"));
            position
                .host_path
                .expect("package diagnostic should retain its physical source")
                .to_path_buf()
        })
        .collect::<Vec<_>>();
    diagnosed_paths.sort_unstable();
    assert_eq!(diagnosed_paths, expected_paths);
}

#[test]
fn project_consumers_blocked_by_diagnosed_source_package_are_not_infrastructure_errors() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _tmp_dir = tempfile::tempdir().expect("should create temp dir");
    let dir = _tmp_dir.path().to_path_buf();
    let src = dir.join("src");
    let package = dir.join("packages/builder/test/broken");
    let warning_package = dir.join("packages/builder/test/warning");
    fs::create_dir_all(&package).expect("should create package root");
    fs::create_dir_all(&warning_package).expect("should create warning package root");
    fs::create_dir_all(&src).expect("should create entry root");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        src.join("@entry.moth"),
        "@builder/test/broken run\nvalue = run()\n",
    )
    .expect("should write blocked project consumer");
    fs::write(
        package.join("@package.moth"),
        "$export\nrun {  -> I32:\n    return missing_package_value\n}\n",
    )
    .expect("should write diagnosed source package");
    fs::write(
        warning_package.join("@package.moth"),
        "$export\nwarn {  -> String:\n    value ~= \"hello\"\n    result ~= \"unset\"\n    if value {\n        case \"one\": ~result = \"one\"\n        case \"one\": ~result = \"one\"\n        else: ~result = \"other\"\n    }\n    return result\n}\n",
    )
    .expect("should write successful warning package");

    for entry in [src.clone(), src.join("@entry.moth")] {
        let mut config = Config::new(entry);
        let style_directives = StyleDirectiveRegistry::built_ins();
        let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
        let _path_fork = PathInternerFork::empty();
        let mut frontend_surface = BuilderSurface::with_mandatory_core();
        frontend_surface
            .source_packages
            .register_filesystem_root(
                "builder/test/broken",
                package.clone(),
                PackageOrigin::Builder,
            )
            .expect("broken test source root should register");
        frontend_surface
            .source_packages
            .register_filesystem_root(
                "builder/test/warning",
                warning_package.clone(),
                PackageOrigin::Builder,
            )
            .expect("warning test source root should register");

        let result = compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut frontend_surface,
            &mut warning_owner,
        );
        let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
        let warnings = reports
            .iter_severity(DiagnosticSeverity::Warning)
            .collect::<Vec<_>>();
        assert!(
            warnings.is_empty(),
            "diagnosed package outcomes must not carry independent successful-package warnings"
        );
        let errors = reports
            .iter_severity(DiagnosticSeverity::Error)
            .collect::<Vec<_>>();
        assert_eq!(errors.len(), 1, "package diagnostic should render once");
        let (report, view) = errors[0];
        assert_eq!(view.descriptor().code, "MOTH-RULE-0034");
        let position = DiagnosticRenderContext::for_report(report)
            .site_position(view.primary_site())
            .expect("package diagnostic should retain its authored source position");
        assert!(position.path.ends_with("@package.moth"));
        assert!(position.line.contains("return missing_package_value"));
        let rendered = render_compilation_result_html(&result, &dir);
        assert!(
            rendered.contains("return missing_package_value"),
            "the diagnosed package must retain its own source snapshot: {rendered}"
        );
    }

    #[cfg(feature = "boracle")]
    {
        let config = Config::new(src.join("@entry.moth"));
        let mut string_table = StringTable::new();
        let mut frontend_surface = BuilderSurface::with_mandatory_core();
        frontend_surface
            .source_packages
            .register_filesystem_root("builder/test/broken", package, PackageOrigin::Builder)
            .expect("the broken package should register once");
        frontend_surface
            .source_packages
            .register_filesystem_root(
                "builder/test/warning",
                warning_package,
                PackageOrigin::Builder,
            )
            .expect("the warning package should register once");
        let result = crate::build_system::create_project_modules::compile_single_file_boracle(
            &config,
            &StyleDirectiveRegistry::built_ins(),
            &mut frontend_surface,
            &mut string_table,
        );
        let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
        let warning_count = reports.iter_severity(DiagnosticSeverity::Warning).count();
        assert_eq!(
            warning_count, 0,
            "Boracle diagnosed results must not carry prior successful-package warnings",
        );
        let errors = reports
            .iter_severity(DiagnosticSeverity::Error)
            .collect::<Vec<_>>();
        assert_eq!(
            errors.len(),
            1,
            "Boracle should report exactly one diagnosed source-package error"
        );
        let (report, view) = errors[0];
        assert_eq!(view.descriptor().code, "MOTH-RULE-0034");
        let position = DiagnosticRenderContext::for_report(report)
            .site_position(view.primary_site())
            .expect("Boracle must retain the failed package's authored source span");
        assert!(position.line.contains("return missing_package_value"));
        let rendered = render_compilation_result_html(&result, &dir);
        assert!(rendered.contains("return missing_package_value"));
    }
}

#[test]
fn dormant_imported_fast_guarantee_checks_only_live_typed_catch_boundaries() {
    let provider = "\
$export
READER = {
    read {This -> I32},
}

A = {}
B = READER
$export
read_second {
    first A, second B -> I32
:
    return second.read()
}
";
    for (guarantee, enclosing_constraint, addition, rejects) in [
        ("must NOT_FAIL, ", false, "", false),
        ("", false, "", true),
        ("must NOT_FAIL, ", false, " + amount", true),
        ("must NOT_FAIL, ", true, "", true),
    ] {
        let (outer_prefix, handler_prefix) = if enclosing_constraint {
            ("    must NOT_USE_FAST_MATH\n", "")
        } else {
            ("", "        must NOT_USE_FAST_MATH\n")
        };
        let entry = format!(
            "\
@provider READER, read_second

GATE = {{
    capped {{must NOT_USE_FAST_MATH, {guarantee}This -> I32, Error!}},
}}

T = READER
G = GATE
probe {{
    item T, gate G, amount I32 -> I32
:
{outer_prefix}    return gate.capped(){addition} catch {{
{handler_prefix}        fallback = read_second(true, item)
        then fallback
    }}
}}
"
        );
        let result = compile_fixture_result(
            &[("@entry.moth", &entry), ("provider/@mod.moth", provider)],
            false,
        );
        if rejects {
            let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
            let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
            let (report, diagnostic) = errors
                .next()
                .expect("the selected reader lacks a guarantee");
            assert!(errors.next().is_none());
            assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0096");
            let witness = DiagnosticRenderContext::for_report(report)
                .site_position(diagnostic.primary_site())
                .expect("the diagnostic must retain the provider's call site");
            assert_eq!(witness.path, PathBuf::from("provider/@mod.moth"));
            assert!(witness.line.contains("second.read()"));
        } else {
            let frontend = successful_compilation_value(result);
            assert!(frontend.project.generated.sidecars().next().is_none());
        }
    }
}

#[test]
fn same_module_generated_sidecars_rebuild_const_templates_in_their_fresh_store() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("@entry.moth"),
        r#"shell #= [:<span>[from]</span>]
unused_insert #= [in unused: unused]

T = {}
wrap {value T  -> String:
    return [shell: generated]
}

result = wrap(42)
io.line(result)
"#,
    )
    .expect("should write entry");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let _path_fork = PathInternerFork::empty();
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut frontend_surface,
            &mut warning_owner,
        ),
    );
    let sidecars = frontend
        .project
        .generated
        .sidecars()
        .chain(
            frontend
                .source_packages
                .iter()
                .flat_map(|package| package.boundary.generated.sidecars()),
        )
        .collect::<Vec<_>>();

    assert_eq!(
        sidecars.len(),
        1,
        "the concrete wrap request needs one sidecar"
    );
}

#[test]
fn generated_sidecar_refreshes_active_base_public_summary() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("impl.moth"),
        r#"T = {}
seed_helper {value ~I32, marker T  -> I32:
    ~value = 2
    return value
}

public_helper {value ~I32  -> I32:
    return seed_helper(~value, "seed")
}

mutating_helper {value ~I32, marker T  -> I32:
    return public_helper(~value)
}

caller {value ~I32, marker T  -> I32:
    return mutating_helper(~value, marker)
}

independent {value T  -> T:
    return value
}
"#,
    )
    .expect("should write shared generic declarations");
    fs::write(
        dir.join("@mod.moth"),
        "@impl public_helper\n\n$export\n@impl public_helper\n",
    )
    .expect("should write the API facade");
    fs::write(
        dir.join("@entry.moth"),
        r#"@impl caller, independent

counter ~I32 = 1
result I32 = caller(~counter, "seed")
independent_result I32 = independent(42)
"#,
    )
    .expect("should write active-base public fixture");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let _path_fork = PathInternerFork::empty();
    #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
    let _counter_capture = crate::compiler_frontend::instrumentation::capture_counters_for_test();
    #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
    let _counter_guard = {
        crate::compiler_frontend::instrumentation::reset_frontend_counters();
        Some(crate::timing::start_benchmark_collection(true).expect("timing session should start"))
    };
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut BuilderSurface::with_mandatory_core(),
            &mut warning_owner,
        ),
    );
    #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
    let convergence_observations = {
        crate::compiler_frontend::instrumentation::log_frontend_counters();
        _counter_guard
            .expect("counter timing session should exist")
            .finish()
    };
    #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
    {
        let counter_value = |name: &str| {
            convergence_observations
                .counters
                .iter()
                .find(|counter| counter.name == name)
                .map(|counter| counter.value)
                .unwrap_or(-1.0)
        };
        // One initial pass per compiled module: the project and each single-module Core root.
        assert_eq!(
            counter_value("convergence_initial_base_borrow_passes"),
            1.0 + CORE_SOURCE_PACKAGE_PREFIXES.len() as f64
        );
        assert_eq!(counter_value("convergence_base_borrow_passes"), 2.0);
        // Four final diagnostic transfers, plus the two allocation refreshes with newly
        // reachable lanes: `mutating_helper` receives `public_helper`, then `caller` receives
        // `mutating_helper`. Installing a proved unreachable callee in place of Pending
        // does not change allocation transfer; later mutation-only refreshes do not count.
        assert_eq!(
            counter_value("convergence_generated_sidecar_borrow_passes"),
            6.0
        );
    }

    let base_module = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .map(|artifact| &artifact.module)
        .next()
        .expect("project should retain a base module");
    let (active_origin, active_function_id) = base_module
        .executable
        .hir
        .function_ids_by_origin
        .iter()
        .find(|(origin, _)| origin.defining_name() == "public_helper")
        .map(|(origin, function_id)| (origin.clone(), *function_id))
        .expect("public helper should retain its stable origin");
    assert_eq!(
        frontend.project.generated.sidecars().count(),
        4,
        "the base-to-generated chain and independent request should materialise once each"
    );
    let sidecar = frontend
        .project
        .generated
        .sidecars()
        .find(|sidecar| {
            sidecar.module.executable.hir.blocks.iter().any(|block| {
                block.statements.iter().any(|statement| {
                    matches!(
                        &statement.kind,
                        HirStatementKind::Call {
                            target: CallTarget::CrossModule(origin),
                            ..
                        } if origin == &active_origin
                    )
                })
            })
        })
        .expect("the generated caller should retain the active-base CrossModule call");
    let exact_summary = base_module
        .executable
        .borrow_analysis
        .analysis
        .public_call_summaries
        .get(&active_function_id)
        .expect("base report should retain the public helper summary");
    assert_eq!(
        exact_summary.parameters[0].mutation,
        PublicCallMutationEffect::Writes,
        "the helper summary should be widened through its generated callee"
    );
    assert!(
        sidecar.module.executable.hir.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    &statement.kind,
                    HirStatementKind::Call {
                        target: CallTarget::CrossModule(origin),
                        ..
                    } if origin == &active_origin
                )
            })
        }),
        "the generated sidecar should retain the active-base CrossModule call"
    );
    assert_eq!(
        sidecar
            .module
            .executable
            .hir
            .imported_call_summaries
            .get(&active_origin),
        Some(exact_summary),
        "the sidecar should receive the exact active-base public summary"
    );
}

/// Assert a published module's link facts select exactly its final HIR CFG.
///
/// WHY: link facts are collected before convergence and refreshed only when private failure
/// lane installation rewrites the HIR, so a stale collection would select pre-install blocks.
#[track_caller]
fn assert_link_facts_match_final_cfg(
    module: &crate::compiler_frontend::module_compilation::Module,
) {
    let hir = &module.executable.hir;
    let all_functions = hir
        .functions
        .iter()
        .map(|function| function.id)
        .collect::<Vec<_>>();
    let reachability =
        collect_reachability_from_function_link_facts(&module.link_facts.functions, &all_functions)
            .expect("published link facts should cover every HIR function");
    reachability
        .backend_selection()
        .validate_for_hir(hir)
        .expect("published link facts should describe the final CFG");
}

/// Published proof dispositions sampled from one module's numeric operations in HIR order.
#[derive(Debug, PartialEq, Eq)]
struct PublishedNumericProofs {
    operations: Vec<bool>,
    narrowings: Vec<bool>,
}

/// Checks each published proof against a fresh analysis of the executable's final HIR and returns
/// the published dispositions of its numeric operations and narrowings in HIR order.
#[track_caller]
fn assert_published_numeric_proofs_match_final_hir(
    module: &crate::compiler_frontend::module_compilation::Module,
) -> PublishedNumericProofs {
    let executable = &module.executable;
    let fresh = analyse_numeric_proofs(&executable.hir, &executable.type_environment);
    let mut operations = Vec::new();
    let mut narrowings = Vec::new();
    for block in &executable.hir.blocks {
        let statement_operations = block.statements.iter().filter_map(|statement| {
            matches!(statement.kind, HirStatementKind::NumericOp { .. }).then_some(statement.id)
        });
        let invoked = match &block.terminator {
            HirTerminator::Invoke {
                id,
                operation: HirFallibleOperation::NumericOp { .. },
                ..
            } => Some((*id, false)),
            HirTerminator::Invoke {
                id,
                operation: HirFallibleOperation::CastOp { .. },
                ..
            } => Some((*id, true)),
            _ => None,
        };
        for id in statement_operations {
            let published = executable.numeric_proofs.integer_operation_is_safe(id);
            assert_eq!(
                published,
                fresh.integer_operation_is_safe(id),
                "published operation proof must match the final HIR"
            );
            operations.push(published);
        }
        if let Some((id, is_narrowing)) = invoked {
            if is_narrowing {
                let published = executable.numeric_proofs.integer_narrowing_is_safe(id);
                assert_eq!(
                    published,
                    fresh.integer_narrowing_is_safe(id),
                    "published narrowing proof must match the final HIR"
                );
                narrowings.push(published);
            } else {
                let published = executable.numeric_proofs.integer_operation_is_safe(id);
                assert_eq!(
                    published,
                    fresh.integer_operation_is_safe(id),
                    "published operation proof must match the final HIR"
                );
                operations.push(published);
            }
        }
    }
    PublishedNumericProofs {
        operations,
        narrowings,
    }
}

/// Asserts one generated sidecar carries the late-seeded narrowing shape.
///
/// WHAT: the authored `cast small + 1` lowers to an Add Invoke whose success block performs the
///       cast Invoke. The lane split moves the Add Invoke after that success block, so the Add
///       keeps its own narrow operand proof while the cast's source is no longer seeded.
/// WHY: this is the shape whose pre-split analysis proved the narrowing and whose final analysis
///      cannot. Without it the published-versus-fresh comparison would not distinguish a stale
///      pre-split table, and the sidecar operations would not be shown to have become Invokes.
#[track_caller]
fn assert_late_seeded_narrowing_sidecar(
    module: &crate::compiler_frontend::module_compilation::Module,
) {
    let hir = &module.executable.hir;
    let (add_id, add_block, cast_id) = hir
        .blocks
        .iter()
        .find_map(|block| {
            let HirTerminator::Invoke {
                id: add_id,
                operation: HirFallibleOperation::NumericOp { .. },
                success,
                ..
            } = &block.terminator
            else {
                return None;
            };
            let HirTerminator::Invoke {
                id: cast_id,
                operation: HirFallibleOperation::CastOp { .. },
                ..
            } = &hir.block(*success)?.terminator
            else {
                return None;
            };
            Some((*add_id, block.id, *cast_id))
        })
        .expect("the sidecar must retain an Add Invoke feeding a cast Invoke");
    assert!(
        module
            .executable
            .numeric_proofs
            .integer_operation_is_safe(add_id),
        "the Add Invoke proves from the narrow source local written before it"
    );
    assert!(
        !module
            .executable
            .numeric_proofs
            .integer_narrowing_is_safe(cast_id),
        "the late-seeded cast source cannot prove the narrowing in the final HIR"
    );
    let add_success = match &hir
        .block(add_block)
        .expect("the Add block exists")
        .terminator
    {
        HirTerminator::Invoke { success, .. } => *success,
        _ => unreachable!("the Add block was selected by its Invoke terminator"),
    };
    assert!(
        add_success.0 < add_block.0,
        "the lane split must move the Add Invoke after its own success block: success {add_success:?}, Invoke {add_block:?}"
    );
    let numeric_invokes = hir
        .blocks
        .iter()
        .filter(|block| {
            matches!(
                &block.terminator,
                HirTerminator::Invoke {
                    operation: HirFallibleOperation::NumericOp { .. },
                    ..
                }
            )
        })
        .count();
    assert!(
        numeric_invokes >= 2,
        "the lane split must convert the trapping arithmetic into numeric Invokes"
    );
    assert!(
        !hir.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    &statement.kind,
                    HirStatementKind::NumericOp {
                        failure_mode: NumericFailureMode::Trap,
                        ..
                    }
                )
            })
        }),
        "every trapping statement in the lane function must have become an Invoke"
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LaneFixture {
    InstallsLane,
    PrunesHandler,
    Unchanged,
    RewritesSidecarProofs,
}

#[test]
fn published_link_facts_follow_private_failure_lane_rewrites() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let generic_identity = "T = {}\nidentity {value T  -> T:\n    return value\n}\n\n";
    for (fixture, page, support) in [
        // A fallible private chain gets a builtin-Error lane.
        (
            LaneFixture::InstallsLane,
            "multiply {left I32, right I32  -> I32:\n    return left * right\n}\n\n\
             safe_product {left I32, right I32  -> I32, Error!:\n    return multiply(left, right)\n}\n\n\
             product = safe_product(6, 7) catch then 0\n\
             same I32 = identity(product)\n\
             $runtime\n[: product=[same]]\n",
            None,
        ),
        // I8 + U8 into I16 has a full-domain contained result range, so it is proven safe without
        // a value-range proof. Only the generic call keeps the catch. That call's failure stays
        // provisional until materialisation proves `identity` infallible, which leaves the handler
        // without an error edge for the installer to prune. Post-install HIR validation rejects an
        // unpruned handler, and pruning compacts block ids, so stale link facts would no longer
        // match. A non-generic callee is proven before HIR lowering and never reaches pruning.
        (
            LaneFixture::PrunesHandler,
            "left I8 = -128\n\
             right U8 = 255\n\
             same I16 = identity(left) + right catch then 0\n\
             $runtime\n[: same=[same]]\n",
            None,
        ),
        // Every page has an entry whose provisional error carrier is narrowed, so only an
        // API-only support module can leave installation unchanged: it has no entry to narrow,
        // no catch to record and no fallible private function to give a lane.
        (
            LaneFixture::Unchanged,
            "@utils pass_through\nsame I32 = pass_through(42)\n$runtime\n[: same=[same]]\n",
            Some("$export\npass_through {value I32  -> I32:\n    return identity(value)\n}\n"),
        ),
        // The sidecar's failure lane splits at the trapping `seed + 1`, moving the authored
        // `small + 1` Add Invoke into an appended success block. That Add still proves from the
        // narrow `small` local written immediately before it, but its own success block now
        // precedes it: the cast Invoke there no longer receives the Add result's interval. The
        // pre-split analysis proved that narrowing; the final HIR cannot. The published table
        // must match a fresh analysis of the final HIR, not the pre-split table, and the sidecar
        // operations must actually have become Invokes.
        (
            LaneFixture::RewritesSidecarProofs,
            "compute {value T, seed I32  -> I32:\n    a I32 = seed + 1\n    small U16 = 5\n    incremented I16 = cast small + 1 catch then 0\n    return cast incremented\n}\n\n\
             marker I32 = 1\n\
             result I32 = compute(marker, 1) catch then 0\n\
             $runtime\n[: result=[result]]\n",
            None,
        ),
    ] {
        let _temp = tempfile::tempdir().expect("should create temp dir");
        let dir = _temp.path().to_path_buf();
        fs::create_dir_all(dir.join("src")).expect("should create source root");
        fs::write(dir.join("@config.moth"), "[in project_name:docs]\n")
            .expect("should write config");
        let page = match support {
            Some(support) => {
                fs::create_dir_all(dir.join("src/utils")).expect("should create support root");
                fs::write(
                    dir.join("src/utils/@package.moth"),
                    format!("{generic_identity}{support}"),
                )
                .expect("should write support package");
                page.to_owned()
            }
            None => format!("{generic_identity}{page}"),
        };
        fs::write(dir.join("src/@entry.moth"), page).expect("should write page");

        let mut config = Config::new(dir.clone());
        let style_directives = StyleDirectiveRegistry::built_ins();
        let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
        let frontend = super::super::create_project_modules_tests::successful_compilation_value(
            compile_project_frontend(
                &mut config,
                None,
                &style_directives,
                &mut BuilderSurface::with_mandatory_core(),
                &mut warning_owner,
            ),
        );

        let mut has_api_only_module = false;
        for artefact in frontend.project.successful_artefacts_in_module_id_order() {
            let hir = &artefact.module.executable.hir;
            let has_failure_lane = hir.blocks.iter().any(|block| {
                matches!(
                    &block.terminator,
                    HirTerminator::Invoke {
                        operation: HirFallibleOperation::NumericOp { .. },
                        ..
                    }
                )
            });
            assert_eq!(
                has_failure_lane,
                fixture == LaneFixture::InstallsLane,
                "{fixture:?}"
            );
            assert_link_facts_match_final_cfg(&artefact.module);
            assert_published_numeric_proofs_match_final_hir(&artefact.module);
            if fixture == LaneFixture::PrunesHandler {
                assert!(
                    hir.catch_handlers.is_empty(),
                    "the converged infallible generic call must leave no published handler",
                );
            }
            has_api_only_module |= hir.start_function.is_none();
        }
        assert_eq!(has_api_only_module, fixture == LaneFixture::Unchanged);

        let mut sidecar_count = 0;
        let mut sidecar_proofs = Vec::new();
        for sidecar in frontend.project.generated.sidecars() {
            assert_link_facts_match_final_cfg(&sidecar.module);
            sidecar_proofs.push(assert_published_numeric_proofs_match_final_hir(
                &sidecar.module,
            ));
            if fixture == LaneFixture::RewritesSidecarProofs {
                assert_late_seeded_narrowing_sidecar(&sidecar.module);
            }
            sidecar_count += 1;
        }
        assert_eq!(
            sidecar_count, 1,
            "{fixture:?}: each fixture requests exactly one generated sidecar"
        );
        if fixture == LaneFixture::RewritesSidecarProofs {
            assert_eq!(
                sidecar_proofs,
                [PublishedNumericProofs {
                    operations: vec![false, true],
                    narrowings: vec![false],
                }],
                "{fixture:?}: the Add keeps its own proof, while the late-seeded cast narrowing loses its fact"
            );
        }
    }
}

/// Compiles one single-facade project and returns its three-lane frontend outcome.
fn compile_single_api_facade_project(
    facade: &str,
) -> CompilationResult<ProjectFrontendCompilation> {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    fs::create_dir_all(dir.join("src")).expect("should create source root");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(dir.join("src/@mod.moth"), facade).expect("should write facade");
    fs::write(dir.join("src/@entry.moth"), "[:ok]\n").expect("should write entry");
    fs::write(
        dir.join("src/impl.moth"),
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/cases/cast_wasm_unreachable_cast_ignored/input/impl.moth"
        )),
    )
    .expect("should write the fixture's shared helper");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut BuilderSurface::with_mandatory_core(),
        &mut warning_owner,
    )
}

/// Compiles one single-page project and returns its three-lane frontend outcome.
fn compile_single_page_project(page: &str) -> CompilationResult<ProjectFrontendCompilation> {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    fs::create_dir_all(dir.join("src")).expect("should create source root");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(dir.join("src/@entry.moth"), page).expect("should write page");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut BuilderSurface::with_mandatory_core(),
        &mut warning_owner,
    )
}

/// Returns the runtime demand that a module's published link facts imply for its final HIR.
fn published_runtime_demand(
    module: &crate::compiler_frontend::module_compilation::Module,
) -> HirReachability {
    let all_functions = module
        .executable
        .hir
        .functions
        .iter()
        .map(|function| function.id)
        .collect::<Vec<_>>();
    collect_reachability_from_function_link_facts(&module.link_facts.functions, &all_functions)
        .expect("published link facts should cover every HIR function")
}

#[test]
fn pruned_fallback_map_leaves_no_runtime_map_demand() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    // `1 + 2` cannot fail, so the catch fallback is unreachable and is removed before
    // publication. Its map literal and `.length()` must leave no map demand in the link facts.
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_single_page_project(
            "value = 1 + 2 catch {\n    fallback_map = [1 -> 2]\n    then fallback_map.length()\n}\n$runtime\n[: value=[value]]\n",
        ),
    );

    let mut entry_count = 0;
    for artefact in frontend.project.successful_artefacts_in_module_id_order() {
        let reachability = published_runtime_demand(&artefact.module);
        assert!(
            reachability.reachable_map_uses.is_empty(),
            "a pruned fallback must leave no map demand in the published link facts"
        );
        assert_link_facts_match_final_cfg(&artefact.module);
        entry_count += usize::from(artefact.module.executable.hir.start_function.is_some());
    }
    assert_eq!(
        entry_count, 1,
        "the page should publish exactly one entry artefact"
    );
}

#[test]
fn live_fallback_map_demand_is_visible_to_the_published_probe() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    // `risky` declares `Error!`, so its catch keeps a live error edge. The same map demand must
    // reach the probe, which shows that the pruned absence above is not an empty probe.
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_single_page_project(
            "risky {value I32  -> I32, Error!:\n    return value\n}\n\n\
         value = risky(1) catch {\n    fallback_map = [1 -> 2]\n    then fallback_map.length()\n}\n\
         $runtime\n[: value=[value]]\n",
        ),
    );

    let mut saw_map_demand = false;
    for artefact in frontend.project.successful_artefacts_in_module_id_order() {
        let reachability = published_runtime_demand(&artefact.module);
        saw_map_demand |= !reachability.reachable_map_uses.is_empty();
        assert_link_facts_match_final_cfg(&artefact.module);
    }
    assert!(
        saw_map_demand,
        "a live fallback map must stay visible to the published probe"
    );
}

#[test]
fn folded_join_links_the_generated_identity_to_its_runtime_sidecar() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/cases/const_runtime_generated_identity_disjoint_success/input/@entry.moth"
    ));
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_single_page_project(source),
    );
    assert!(frontend.project.diagnosed.is_empty());
    assert!(frontend.project.blocked.is_empty());
    let target = frontend
        .project
        .successful_module_views()
        .flat_map(|module| module.link_facts.functions.direct_call_targets())
        .find_map(|target| match target {
            CallTarget::Generated(identity)
                if identity.declaration().defining_name() == "identity" =>
            {
                Some(identity)
            }
            _ => None,
        })
        .expect("the runtime consumer must link its generated identity");
    let sidecar = frontend
        .project
        .generated
        .sidecars()
        .find(|sidecar| &sidecar.identity == target.as_ref())
        .expect("the generated consumer target must have a compiled sidecar");
    assert!(
        sidecar
            .module
            .executable
            .hir
            .function_ids_by_generated
            .contains_key(target.as_ref()),
        "the linked sidecar must supply the exact generated runtime target"
    );
}

#[test]
fn pruned_catch_handler_publishes_no_materialisation_request_or_sidecar() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    // Reuse the integration scenario, but inspect publication: emitted helper absence alone
    // cannot prove that the dead handler never requested a concrete generic instance.
    let facade = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/cases/cast_wasm_unreachable_cast_ignored/input/@mod.moth"
    ));
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_single_api_facade_project(facade),
    );

    assert!(frontend.project.diagnosed.is_empty());
    assert!(frontend.project.blocked.is_empty());
    assert_eq!(frontend.project.generated.sidecars().count(), 0);
    assert!(
        !frontend
            .project
            .successful_module_views()
            .flat_map(|module| module.link_facts.functions.direct_call_targets())
            .any(|target| matches!(
                target,
                CallTarget::Generated(identity)
                    if identity.declaration().defining_name() == "pruned_materialisation"
            )),
        "the pruned handler must leave no published materialisation demand"
    );
}

#[test]
fn late_catch_pruning_publishes_only_live_nested_generic_instances() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    // The pruned U8 handler and the live I32 handler call the same generic declarations.
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/cases/generic_handoff_late_handler_target_pruning/input/@entry.moth"
    ));
    let frontend = successful_compilation_value(compile_single_page_project(source));
    let project = &frontend.project;
    assert!(project.diagnosed.is_empty());
    assert!(project.blocked.is_empty());

    let i32_arguments = [CanonicalTypeIdentity::Builtin(
        CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
    )];
    for helper in ["select_code", "fallback_code"] {
        let mut sidecars = project
            .generated
            .sidecars()
            .filter(|sidecar| sidecar.identity.declaration().defining_name() == helper);
        let sidecar = sidecars
            .next()
            .unwrap_or_else(|| panic!("the live {helper}<I32> instance should publish a sidecar"));
        assert_eq!(
            sidecar.identity.type_arguments(),
            i32_arguments.as_slice(),
            "the published {helper} sidecar must use I32"
        );
        assert!(
            sidecars.next().is_none(),
            "only the live {helper}<I32> instance should publish a sidecar"
        );

        let mut requests = project
            .successful_module_views()
            .flat_map(|module| module.link_facts.functions.direct_call_targets())
            .filter_map(|target| match target {
                CallTarget::Generated(identity) => Some(identity),
                _ => None,
            })
            .filter(|identity| identity.declaration().defining_name() == helper)
            .peekable();
        assert!(requests.peek().is_some(), "missing live {helper} request");
        for request in requests {
            assert_eq!(
                request.as_ref(),
                &sidecar.identity,
                "every published {helper} request must select the live I32 sidecar"
            );
        }
    }
}

#[test]
fn late_math_handler_pruning_drops_requests_facts_and_artifacts() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let page = r#"@core/math clamp

Whole = INTEGER

attempt {
    value Whole -> Whole
:
    return value
}

fallback_seed {
    -> Whole
:
    return 42
}

bound {
    candidate Whole -> Whole
:
    return clamp(candidate, 0, 7)
}

reading I32 = 2_147_483_647
recovered ~I32 = 0
verified = attempt(reading) is attempt(reading) catch {
    left I8 = -128
    right U8 = 255
    sum I16 = left + right
    hosted U32 = bound(fallback_seed())
    narrow I8 = bound(fallback_seed())
    io.line([:hosted=[hosted] narrow=[narrow] sum=[sum]])
    ~recovered = 1
    then false
}

passed ~I32 = 0
if verified {
    ~passed = 1
}
$runtime
[:verified=[passed]; recovered=[recovered]]
"#;
    // Only the protected instance's body changes. Its implicit failure is provisional until
    // materialisation; the live overflow must route to the same fully typed handler.
    let live_page = page.replacen("return value", "return value + 1", 1);
    use crate::compiler_tests::integration_test_runner::assertions::RuntimeEvent;
    let assert_live = |events: &[RuntimeEvent], expected: &str| {
        assert!(
            matches!(events, [
            RuntimeEvent::Console { text },
            RuntimeEvent::FragmentInsert { html, .. }
        ] if text == expected && html == "verified=0; recovered=1"),
            "{events:?}"
        );
    };
    for (live, source) in [(false, page), (true, live_page.as_str())] {
        let root = write_project_fixture(&[("src/@entry.moth", source)]);
        let mut warnings = BoundaryAccumulator::with_root_string_table(StringTable::new());
        let frontend = successful_compilation_value(compile_project_frontend(
            &mut Config::new(root.path().to_path_buf()),
            None,
            &StyleDirectiveRegistry::built_ins(),
            &mut HtmlProjectBuilder::new().frontend_surface(),
            &mut warnings,
        ));
        let module = &entry_artifact(&frontend).module;
        let executable = &module.executable;
        let hir = &executable.hir;
        assert_eq!(
            hir.blocks.iter().any(|block| matches!(
                &block.terminator,
                HirTerminator::Invoke {
                    operation: HirFallibleOperation::Call {
                        target: CallTarget::Generated(identity),
                        ..
                    },
                    ..
                } if identity.declaration().defining_name() == "attempt"
            )),
            live,
            "only the fallible attempt instance should retain an error edge"
        );
        assert_link_facts_match_final_cfg(module);

        let sidecars = &frontend.project.generated;
        let mut expected_instances = vec![("attempt", FixedScalar::I32)];
        if live {
            expected_instances.extend([
                ("fallback_seed", FixedScalar::U32),
                ("fallback_seed", FixedScalar::I8),
                ("bound", FixedScalar::U32),
                ("bound", FixedScalar::I8),
            ]);
        }
        let entry_demand = published_runtime_demand(module);
        use crate::compiler_frontend::external_packages::ExternalFunctionId;
        assert_eq!(!entry_demand.reachable_external_calls.is_empty(), live);
        assert!(
            entry_demand
                .reachable_external_calls
                .iter()
                .all(|call| call.function_id == ExternalFunctionId::IoLine),
            "only the rendered output is external to the entry; Math belongs to bound"
        );
        let mut published_requests = entry_demand.reachable_generated_functions;
        assert_eq!(sidecars.sidecars().count(), expected_instances.len());
        for (name, scalar) in expected_instances {
            let arguments = [CanonicalTypeIdentity::Builtin(
                CanonicalBuiltinType::FixedScalar(scalar),
            )];
            let sidecar = sidecars
                .sidecars()
                .find(|sidecar| {
                    sidecar.identity.declaration().defining_name() == name
                        && sidecar.identity.type_arguments() == arguments.as_slice()
                })
                .unwrap_or_else(|| panic!("missing {name}<{scalar:?}> sidecar"));
            assert!(
                published_requests.remove(&sidecar.identity),
                "{name}<{scalar:?}> must be linked by the entry"
            );
            let demand = published_runtime_demand(&sidecar.module);
            if name == "bound" {
                let [call] = demand.reachable_external_calls.as_slice() else {
                    panic!("bound<{scalar:?}> must call exactly one concrete Math binding");
                };
                let environment = &sidecar.module.executable.type_environment;
                let registry = &sidecar.module.link_facts.external_package_registry;
                let function = registry
                    .resolved_function(call.function_id, environment)
                    .expect("published call must resolve in the sidecar");
                assert_eq!(function.name, "clamp");
                assert_eq!(
                    call.first_operand_type
                        .and_then(|id| environment.fixed_scalar(id)),
                    Some(scalar)
                );
            } else {
                assert!(demand.reachable_external_calls.is_empty());
            }
        }
        assert!(
            published_requests.is_empty(),
            "unexpected generated request"
        );

        let proofs = assert_published_numeric_proofs_match_final_hir(module);
        assert_eq!(
            proofs.operations.as_slice(),
            if live { &[true][..] } else { &[] }
        );
        let statements = hir.blocks.iter().flat_map(|block| &block.statements);
        let last_id = statements
            .clone()
            .map(|statement| statement.id.0)
            .max()
            .expect("the entry must have statements");
        let borrow = executable.borrow_analysis.borrow_facts();
        // Removing blocks preserves statement IDs. Look into the gaps too: comparing only
        // surviving operations could miss an old proof or borrow fact keyed to the handler.
        let proof_count = (0..=last_id)
            .filter(|&id| {
                executable
                    .numeric_proofs
                    .integer_operation_is_safe(HirNodeId(id))
            })
            .count();
        assert_eq!(proof_count, usize::from(live));
        // Compaction can reuse a removed handler's block ID for the merge. Check the
        // facts themselves against a cold pass, not just membership of the surviving IDs.
        let table = &executable.path_table;
        let mut paths = PathInternerFork::empty();
        for index in 1..table.len() {
            let path = PathId::try_from_index(index).unwrap();
            assert_eq!(
                paths.try_intern_child(table.parent(path).unwrap(), table.component(path).unwrap()),
                Some(path)
            );
        }
        let cold =
            crate::compiler_frontend::tests::borrow_fixture_support::run_borrow_checker_with_types(
                hir,
                &executable.type_environment,
                &module.link_facts.external_package_registry,
                &paths,
                warnings.string_table(),
            )
            .expect("the published entry must independently pass borrow validation");
        assert_eq!(borrow.statement_facts, cold.borrow_facts().statement_facts);
        assert_eq!(borrow.value_facts, cold.borrow_facts().value_facts);
        assert_eq!(
            borrow.terminator_facts,
            cold.borrow_facts().terminator_facts
        );
        if live {
            let sum = statements
                .clone()
                .find(|statement| matches!(statement.kind, HirStatementKind::NumericOp { .. }))
                .expect("the live handler must compute the sum");
            assert!(borrow.statement_facts.contains_key(&sum.id));
        }

        let (_root, result) = build_registered_packages_html(&[], source, false, &[]);
        let mut built = successful_compilation_value(result);
        assert_eq!(
            built.project.output_files.iter().any(|file| {
                file.relative_output_path() == Path::new("_moth/wasm-helpers/math/u32.wasm")
                    && matches!(file.file_kind(), FileKind::Wasm(_))
            }),
            live,
            "only the live U32 instance should deliver a hosted Wasm asset"
        );
        for helper in [
            "function __moth_math_clamp(",
            "function __moth_math_min(",
            "function __moth_math_max(",
            "__moth_math_wasm_clamp_u32",
        ] {
            let emitted = built
                .project
                .output_files
                .iter()
                .any(|file| match file.file_kind() {
                    FileKind::Html(text) | FileKind::Js(text) => text.contains(helper),
                    _ => false,
                });
            assert_eq!(
                emitted, live,
                "unexpected reachability for Math helper {helper}"
            );
        }
        let rendered = execute_html_harness_for_test(&mut built).unwrap();
        if live {
            assert_live(rendered.events(), "hosted=7 narrow=7 sum=127");
            // The narrow call already demands JS clamp. Replacing the hosted bytes
            // must change only the U32 result, independently of the I8 sidecar.
            let file = built
                .project
                .output_files
                .iter_mut()
                .find(|file| {
                    file.relative_output_path() == Path::new("_moth/wasm-helpers/math/u32.wasm")
                })
                .unwrap();
            let source = wast::parser::ParseBuffer::new(
                r#"(module (func (export "clamp") (param i32 i32 i32) (result i32) i32.const 6))"#,
            )
            .unwrap();
            let mut replacement = wast::parser::parse::<wast::Wat>(&source).unwrap();
            *file = crate::build_system::build::OutputFile::new(
                file.relative_output_path().to_owned(),
                FileKind::Wasm(replacement.encode().unwrap()),
            );
            let rendered = execute_html_harness_for_test(&mut built).unwrap();
            assert_live(rendered.events(), "hosted=6 narrow=7 sum=127");
        } else {
            assert!(
                matches!(rendered.events(), [RuntimeEvent::FragmentInsert { html, .. }]
                if html == "verified=1; recovered=0"),
                "{:?}",
                rendered.events()
            );
        }
    }

    // Native Wasm still cannot call attempt<I32>. It must see that surviving
    // limitation, not a capability requirement from the discarded Math calls.
    let (_root, result) =
        build_registered_packages_html(&[], page, false, &BackendId::HtmlWasm.default_flags());
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    use crate::compiler_frontend::compiler_messages::UnsupportedBackendFeatureReason;
    use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::UnsupportedBackendFeatureView;
    let reasons = reports
        .iter()
        .map(|(_, view)| {
            view.family_view::<UnsupportedBackendFeatureView>()
                .unwrap()
                .reason
        })
        .collect::<Vec<_>>();
    assert_eq!(
        reasons,
        [UnsupportedBackendFeatureReason::LinkedFunctionTargets]
    );
}

#[test]
fn waiting_template_validation_publishes_no_executable_requests() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let page = r#"Item = {}
empty { -> [Item]: return [] }
choose {candidate Item, witness Item -> Item: return candidate}
uncalled {input [Item] -> [Item]: return choose(empty(), input)}
$runtime
[:no executable calls]
"#;
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_single_page_project(page),
    );
    assert!(frontend.project.diagnosed.is_empty());
    assert!(frontend.project.blocked.is_empty());
    assert_eq!(frontend.project.generated.sidecars().count(), 0);
    assert!(
        !frontend
            .project
            .successful_module_views()
            .flat_map(|module| module.link_facts.functions.direct_call_targets())
            .any(|target| matches!(target, CallTarget::Generated(_)))
    );
}

#[test]
fn static_if_duplicate_identity_request_publishes_one_canonical_sidecar() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    fs::create_dir_all(dir.join("src")).expect("should create source root");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    // Static-if prunes the inactive `identity(1)` request before deduplication, so the two
    // active requests must share one canonical `identity<U64>` sidecar.
    fs::write(
        dir.join("src/@entry.moth"),
        "enabled #= false\n\
         T = {}\nidentity {value T  -> T:\n    return value\n}\n\n\
         read_u64 {value U64  -> U64:\n    return value\n}\n\n\
         result ~U64 = 0\n\
         if enabled {\n    inactive = identity(1)\n    ~result = read_u64(inactive)\n\
         else:\n    first = identity(2)\n    second = identity(3)\n    ~result = read_u64(first)\n    ~result = read_u64(second)\n}\n\
         $runtime\n[: result=[result]]\n",
    )
    .expect("should write page");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut BuilderSurface::with_mandatory_core(),
            &mut warning_owner,
        ),
    );

    assert!(
        frontend.project.diagnosed.is_empty(),
        "the active duplicate request should compile without diagnosed modules"
    );
    assert!(
        frontend.project.blocked.is_empty(),
        "the active duplicate request should not block any module"
    );

    let artefacts: Vec<_> = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .collect();
    assert_eq!(
        artefacts.len(),
        1,
        "the entry module should publish one successful artefact"
    );
    let requester_hir = &artefacts[0].module.executable.hir;

    let sidecars: Vec<_> = frontend.project.generated.sidecars().collect();
    assert_eq!(
        sidecars.len(),
        1,
        "the pruned inactive request must not add a second identity sidecar"
    );
    let sidecar = sidecars[0];
    let identity = &sidecar.identity;
    assert_eq!(
        identity.declaration().defining_name(),
        "identity",
        "the sidecar should publish the identity template, not another generic"
    );
    let [argument] = identity.type_arguments() else {
        panic!(
            "identity<U64> should carry exactly one type argument: {:?}",
            identity.type_arguments()
        );
    };
    assert_eq!(
        argument,
        &CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(FixedScalar::U64)),
        "both active requests should canonicalise their argument to fixed U64"
    );
    assert!(
        sidecar
            .module
            .executable
            .hir
            .function_ids_by_generated
            .contains_key(identity),
        "the sidecar should resolve its canonical root under the generated identity"
    );

    let linked_calls = requester_hir
        .blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .filter(|statement| {
            matches!(
                &statement.kind,
                HirStatementKind::Call {
                    target: CallTarget::Generated(target),
                    ..
                } if target.as_ref() == identity
            )
        })
        .count();
    assert_eq!(
        linked_calls, 2,
        "the entry module should keep exactly the two active calls linked to the one identity sidecar"
    );
}

#[test]
fn inactive_static_if_retained_method_on_concrete_field_publishes_no_request() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    fs::create_dir_all(dir.join("src")).expect("should create source root");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    // The inactive `peek` call completes after its static-if range closed. Only the active
    // `get` call may publish a request, so the pruned `peek` request must not survive.
    fs::write(
        dir.join("src/@entry.moth"),
        "enabled #= false\n\
         T = {}\nPacket of T = ( value T )\n\
         Outer of T = ( value T, packet Packet of I32 )\n\n\
         get {this Packet of T  -> T:\n    return this.value\n}\n\n\
         peek {this Packet of T  -> T:\n    return this.value\n}\n\n\
         make_outer {value T  -> Outer of T:\n    packet Packet of I32 = Packet(7)\n    return Outer(value, packet)\n}\n\n\
         active ~I32 = 0\n\
         if enabled {\n    ~active = make_outer(1).packet.peek()\n\
         else:\n    ~active = make_outer(2).packet.get()\n}\n\
         $runtime\n[: value=[active]]\n",
    )
    .expect("should write page");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut BuilderSurface::with_mandatory_core(),
            &mut warning_owner,
        ),
    );

    assert!(
        frontend.project.diagnosed.is_empty(),
        "the inactive retained method fixture should compile without diagnosed modules"
    );
    assert!(
        frontend.project.blocked.is_empty(),
        "the inactive retained method fixture should not block any module"
    );

    let sidecars: Vec<_> = frontend.project.generated.sidecars().collect();
    assert!(
        sidecars
            .iter()
            .all(|sidecar| sidecar.identity.declaration().defining_name() != "peek"),
        "the pruned inactive peek request must not publish a sidecar"
    );
    let get_sidecars: Vec<_> = sidecars
        .iter()
        .filter(|sidecar| sidecar.identity.declaration().defining_name() == "get")
        .collect();
    let [get_sidecar] = get_sidecars.as_slice() else {
        panic!(
            "the active get call should publish exactly one sidecar, found {}",
            get_sidecars.len()
        );
    };
    let [argument] = get_sidecar.identity.type_arguments() else {
        panic!(
            "get<I32> should carry exactly one type argument: {:?}",
            get_sidecar.identity.type_arguments()
        );
    };
    assert_eq!(
        argument,
        &CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(FixedScalar::I32)),
        "the active get request should keep its I32 argument"
    );
    assert!(
        get_sidecar
            .module
            .executable
            .hir
            .function_ids_by_generated
            .contains_key(&get_sidecar.identity),
        "the get sidecar should resolve its canonical root under the generated identity"
    );
}

#[test]
fn valid_identity_request_before_failed_concrete_body_publishes_nothing() {
    use super::scheduling_budget_tests::{
        finish_diagnosed, run_shared_package_lane, write_project,
    };
    use crate::build_system::create_project_modules::module_artifact_store::ProviderSlot;
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("temporary project");
    // The prerequisite publishes one earlier request. The entry's identity<U64>
    // precedes outer<U64>, whose concrete donor body fails after substitution.
    write_project(
        temp.path(),
        "[in project_name:docs]\n",
        &[
            (
                "packages/shared_source/@package.moth",
                r"T = {}
U = {}
$export
identity {value T -> T: return value}
inner {text String, result U -> U: return result}
$export
outer {value T -> T: return inner(value, value)}
",
            ),
            (
                "src/prior/@mod.moth",
                r"@shared identity
$export
seed {value I32 -> I32: return identity(value)}
",
            ),
            (
                "src/@entry.moth",
                r"@shared identity, outer
@prior seed
initial I32 = seed(7)
ready U64 = identity(4294967296)
bad U64 = outer(4294967297)
$runtime
[:[initial]/[ready]/[bad]]
",
            ),
        ],
    );
    let (frontend, mut warnings, sources) =
        run_shared_package_lane(temp.path(), FrontendCompilationMode::Canonical);
    let project = &frontend.project;
    let [failed] = project.diagnosed.as_slice() else {
        panic!("only the requester fails")
    };
    assert_eq!(
        project.modules.slot(failed.module_id).unwrap(),
        ProviderSlot::Diagnosed
    );
    assert_eq!(project.successful_artefacts_in_module_id_order().count(), 1);
    let mut published = project.generated.sidecars();
    let prior = published.next().expect("prior request stays published");
    assert_eq!(prior.identity.declaration().defining_name(), "identity");
    assert_eq!(
        prior.identity.type_arguments(),
        &[CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32)
        )]
    );
    assert!(
        published.next().is_none(),
        "no generated partial publication"
    );
    drop(published);
    let reports = finish_diagnosed(frontend, &mut warnings, sources);
    let rendered_messages = terse::format_terse_diagnostic_reports(&reports);
    assert!(
        rendered_messages
            .iter()
            .any(|message| message.contains("String") && message.contains("U64")),
        "the diagnosed module should retain concrete type names after its environment is dropped: {rendered_messages:?}",
    );
    assert!(
        rendered_messages
            .iter()
            .all(|message| !message.contains("TypeId(")),
        "a diagnosed module with a live environment must not render unresolved type IDs: {rendered_messages:?}",
    );
    let type_mismatches = reports
        .iter_severity(DiagnosticSeverity::Error)
        .filter(|(_, view)| view.descriptor().code == "MOTH-TYPE-0001")
        .collect::<Vec<_>>();
    assert_eq!(
        type_mismatches.len(),
        1,
        "the concrete outer<U64> body should report exactly one type mismatch"
    );
    let (report, mismatch) = type_mismatches[0];
    let identity = compact_diagnostic_identity(report, mismatch);
    assert_eq!(identity.0, "MOTH-TYPE-0001");
    let (_, spanned, location) = identity
        .2
        .iter()
        .find(|(role, _, _)| *role == "generic-body")
        .expect("the mismatch should keep the concrete generic body site label");
    assert!(*spanned, "generic body label should retain its source span");
    assert!(
        location.is_some(),
        "generic body label should resolve through the frozen source owner"
    );
}

#[test]
fn generated_materialisation_preserves_exact_request_span_in_recursive_diagnostic() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    let function_name = "l".repeat(1024);
    fs::create_dir_all(dir.join("src")).expect("should create source root");

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("src/helpers.moth"),
        format!(
            "T = {{}}\n{function_name} {{value T  -> T:\n    return {function_name}(value)\n}}\n"
        ),
    )
    .expect("should write generic helper");
    let entry_source =
        format!("prefix String = \"é\"\n@helpers {function_name}\nvalue = {function_name}(1)\n");
    fs::write(dir.join("src/@entry.moth"), &entry_source).expect("should write entry source");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let _path_fork = PathInternerFork::empty();
    let result = compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut BuilderSurface::with_mandatory_core(),
        &mut warning_owner,
    );
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    let (report, view) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("recursive materialisation should retain one error diagnostic");
    assert_eq!(
        view.reason_key(),
        Some("invalid_generic_instantiation.recursive_function_instantiation")
    );
    let (span, span_context) = match view.primary_site() {
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Local(span) => {
            (span, report.context())
        }
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Foreign {
            span,
            context,
            ..
        } => (
            span,
            context.expect("the donor identity should be installed for the generated diagnostic"),
        ),
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Absent => {
            panic!("recursive generated diagnostic should retain its request span")
        }
    };
    let context = DiagnosticRenderContext::for_report(report);
    let position = context
        .site_position(view.primary_site())
        .expect("the retained request span should resolve in its report");
    let entry_path = fs::canonicalize(dir.join("src/@entry.moth"))
        .expect("entry source path should canonicalize");
    assert_eq!(position.host_path, Some(entry_path.as_path()));
    let range = span.byte_range(span_context);
    let final_call = format!("{function_name}(1)");
    let expected_start = entry_source
        .rfind(&final_call)
        .expect("the final generic call should be present") as u32;
    assert_eq!(range.start(), expected_start);
    assert_eq!(range.end(), expected_start + function_name.len() as u32);
}

#[test]
fn imported_generic_materialisation_preserves_donor_identity_with_colliding_sources_and_extended_label()
 {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    let package_temp = tempfile::tempdir().expect("should create package temp dir");
    let package_root = package_temp.path().to_path_buf();
    let function_name = String::from("outer");
    let inner_name = String::from("inner");
    let parameter_name = "p".repeat(1024);
    let project_path = dir.join("src/@entry.moth");
    let package_path = package_root.join("@package.moth");
    fs::create_dir_all(dir.join("src")).expect("should create project source root");

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    let package_source = format!(
        "T = {{}}\nU = {{}}\n{inner_name} {{text String, result U  -> U:\n    return result\n}}\n\n$export\n{function_name} {{{parameter_name} T  -> I32:\n    if \"one\" {{\n        case \"one\": return 1\n        case \"one\": return 1\n        else: return 1\n    }}\n    return {inner_name}({parameter_name}, 1)\n}}\n",
    );
    let project_source =
        format!("@builder/test/pkg {function_name}\nvalue I32 = {function_name}(1)\n");
    fs::write(&package_path, &package_source).expect("should write package source");
    fs::write(&project_path, &project_source).expect("should write project source");

    let mut config = Config::new(dir.join("src"));
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let _path_fork = PathInternerFork::empty();
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root("builder/test/pkg", package_root, PackageOrigin::Builder)
        .expect("test source root should register");
    let result = compile_project_frontend_with_inputs(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
        &mut None,
        &mut None,
        Default::default(),
        &BuildConfigInputSet::new(),
        FrontendCompilationMode::Canonical,
    );
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    assert!(
        reports
            .iter_severity(DiagnosticSeverity::Warning)
            .next()
            .is_none(),
        "warnings must not accompany a diagnosed compilation"
    );
    let (report, view) = reports
        .iter()
        .find(|(_, view)| view.descriptor().code == "MOTH-TYPE-0001")
        .expect("type mismatch should remain in the diagnostic report");
    let context = DiagnosticRenderContext::for_report(report);
    let primary = context
        .site_position(view.primary_site())
        .expect("request primary span should resolve through the project snapshot");
    let project_path = fs::canonicalize(project_path).expect("project path should canonicalize");
    let package_path = fs::canonicalize(package_path).expect("package path should canonicalize");
    assert_eq!(primary.host_path, Some(project_path.as_path()));
    assert!(
        primary.path.ends_with("@entry.moth"),
        "request primary path should be the project snapshot: {}",
        primary.path.display()
    );
    let primary_span = match view.primary_site() {
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Local(span)
        | crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Foreign {
            span,
            ..
        } => span,
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Absent => {
            panic!("materialised diagnostic should retain the project request span")
        }
    };
    let colliding_source_id = primary_span.source();

    let labels = view.durable_labels().collect::<Vec<_>>();
    let body_label = labels
        .iter()
        .find(|label| {
            matches!(
                label.message,
                crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage::GenericInstantiationBodySite
            )
        })
        .expect("generic diagnostic should retain a donor body label");
    let declaration_label = labels
        .iter()
        .find(|label| {
            matches!(
                label.message,
                crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage::GenericInstantiationDeclarationSite
            )
        })
        .expect("generic diagnostic should retain a donor declaration label");
    for label in [body_label, declaration_label] {
        let position = context
            .site_position(label.site)
            .expect("donor label should resolve through its frozen identity handle");
        assert_eq!(position.host_path, Some(package_path.as_path()));
        assert!(
            position.path.ends_with("@package.moth"),
            "donor label should use the package snapshot: {}",
            position.path.display()
        );
        assert!(
            !position.line.is_empty(),
            "donor label should retain its package source line"
        );
        let label_source = match label.site {
            crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Local(
                span,
            )
            | crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Foreign {
                span,
                ..
            } => span.source(),
            crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Absent => {
                panic!("donor label should retain a source span")
            }
        };
        assert_eq!(
            label_source, colliding_source_id,
            "donor label should preserve the colliding source ID while resolving through its own identity"
        );
    }

    let (extended_label, extended_span) = [*body_label, *declaration_label]
        .into_iter()
        .find_map(|label| {
            let crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Foreign {
                span,
                context,
                ..
            } = label.site
            else {
                return None;
            };
            let identity =
                context.expect("donor label should resolve through its frozen identity handle");
            let range = span.byte_range(identity);
            (range.end() - range.start() > 1023).then_some((label, span))
        })
        .expect("at least one donor label should resolve an extended span-table row");
    let extended_position = context
        .site_position(extended_label.site)
        .expect("extended donor label should resolve through package identity");
    assert_eq!(extended_position.host_path, Some(package_path.as_path()));
    let project_slot = report
        .context()
        .get(extended_span.source())
        .expect("the colliding source ID should resolve in the project identity");
    assert_eq!(
        project_slot.canonical_os_path.as_deref(),
        Some(project_path.as_path()),
        "a package span must not be resolved through the project identity context"
    );
}

#[test]
fn imported_nested_generic_materialisation_preserves_call_site_identity_with_colliding_sources() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    let package_temp = tempfile::tempdir().expect("should create package temp dir");
    let package_root = package_temp.path().to_path_buf();
    let project_path = dir.join("src/@entry.moth");
    let package_path = package_root.join("@package.moth");
    fs::create_dir_all(dir.join("src")).expect("should create project source root");

    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        &package_path,
        r#"U = {}
T = {}
inner {text String, value U  -> U:
    return text
}

$export
outer {value T  -> T:
    return inner("prefix", value)
}
"#,
    )
    .expect("should write nested generic package source");
    fs::write(
        &project_path,
        "@builder/test/pkg outer\nvalue I32 = outer(1)\n",
    )
    .expect("should write project source");

    let mut config = Config::new(dir.join("src"));
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let _path_fork = PathInternerFork::empty();
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root("builder/test/pkg", package_root, PackageOrigin::Builder)
        .expect("test source root should register");
    let result = compile_project_frontend_with_inputs(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
        &mut None,
        &mut None,
        Default::default(),
        &BuildConfigInputSet::new(),
        FrontendCompilationMode::Canonical,
    );
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    let project_path = fs::canonicalize(project_path).expect("project path should canonicalize");
    let package_path = fs::canonicalize(package_path).expect("package path should canonicalize");
    let (report, view) = reports
        .iter()
        .find(|(report, view)| {
            DiagnosticRenderContext::for_report(report)
                .site_position(view.primary_site())
                .is_some_and(|position| position.host_path == Some(package_path.as_path()))
        })
        .expect("nested generic failure should retain its package-owned call-site span");
    let package_source_id = match view.primary_site() {
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Foreign {
            span,
            ..
        } => span.source(),
        other => panic!("package call site must retain its explicit identity handle: {other:?}"),
    };
    let project_slot = report
        .context()
        .get(package_source_id)
        .expect("the package source ID should collide with a retained project source");
    assert_eq!(
        project_slot.canonical_os_path.as_deref(),
        Some(project_path.as_path()),
        "the colliding source ID should map to the project snapshot outside its package identity handle"
    );
    let primary = DiagnosticRenderContext::for_report(report)
        .site_position(view.primary_site())
        .expect("nested generic call-site span should resolve");
    assert_eq!(primary.host_path, Some(package_path.as_path()));
    assert!(
        primary.path.ends_with("@package.moth"),
        "nested generic call site should use package source identity: {}",
        primary.path.display()
    );
    assert_ne!(
        primary.host_path,
        Some(project_path.as_path()),
        "nested generic call site must not use the colliding project snapshot"
    );
}

#[test]
fn nested_generic_budget_refusal_uses_requester_identity_with_colliding_sources() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let project = tempfile::tempdir().expect("create project");
    let package = tempfile::tempdir().expect("create package");
    let project_path = project.path().join("src/@entry.moth");
    let package_path = package.path().join("@package.moth");
    fs::create_dir_all(project.path().join("src")).expect("create source directory");
    fs::write(
        project.path().join("@config.moth"),
        "[in project_name:docs]\n",
    )
    .expect("write config");
    fs::write(
        &package_path,
        "row #[I32] = [1, 2, 3, 4]\nitems #[I32] = [loop 0 to 64 |i|:[row]]\nT = {}\nU = {}\ninner {value U -> U:\n    count = items.length()\n    return value\n}\n$export\nouter {value T -> T:\n    return inner(value)\n}\n$export\nmarker #I32 = 1\n",
    ).expect("write package");
    let compile = |entry: &str| {
        fs::write(&project_path, entry).expect("write requester");
        let mut config = Config::new(project.path().join("src"));
        config.const_execution_limits.max_attempt_memory_bytes = 16 << 10;
        let mut surface = BuilderSurface::with_mandatory_core();
        surface
            .source_packages
            .register_filesystem_root(
                "builder/test/pkg",
                package.path().to_path_buf(),
                PackageOrigin::Builder,
            )
            .expect("register package");
        let mut warnings = BoundaryAccumulator::with_root_string_table(StringTable::new());
        compile_project_frontend_with_inputs(
            &mut config,
            None,
            &StyleDirectiveRegistry::built_ins(),
            &mut surface,
            &mut warnings,
            &mut None,
            &mut None,
            Default::default(),
            &BuildConfigInputSet::new(),
            FrontendCompilationMode::Canonical,
        )
    };
    successful_compilation_value(compile("@builder/test/pkg marker\n"));
    let result = compile("@builder/test/pkg outer\nvalue I32 = outer(1)\n");
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    let project_path = fs::canonicalize(project_path).expect("canonical project");
    let package_path = fs::canonicalize(package_path).expect("canonical package");
    let (report, view) = reports
        .iter()
        .find(|(report, view)| {
            view.descriptor().code == "MOTH-RULE-0053"
                && DiagnosticRenderContext::for_report(report)
                    .site_position(view.primary_site())
                    .is_some_and(|position| position.host_path == Some(package_path.as_path()))
        })
        .expect("nested budget refusal must name the package-owned inner call");
    let crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Foreign {
        span,
        ..
    } = view.primary_site()
    else {
        panic!("nested requester must carry its frozen source identity");
    };
    let colliding = report
        .context()
        .get(span.source())
        .expect("colliding project source");
    assert_eq!(
        colliding.canonical_os_path.as_deref(),
        Some(project_path.as_path())
    );
}

#[test]
fn generated_sidecars_reconstruct_complete_generic_nominal_members() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    fs::create_dir_all(dir.join("provider")).expect("should create provider module");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("provider/@mod.moth"),
        r#"T = {}
identity {value T  -> T:
    return value
}

$export
forward {value T  -> T:
    return identity(value)
}
"#,
    )
    .expect("should write provider");
    fs::write(
        dir.join("types.moth"),
        r#"T = {}
Box of T = (
    value T,
)

Maybe of T = (:
    Some = ( value T ),
    Empty,
)

PrivateBox of T = (
    value T,
)
"#,
    )
    .expect("should write shared nominal declarations");
    fs::write(
        dir.join("@mod.moth"),
        "@types Box, Maybe, PrivateBox\n\n$export\n@types Box, Maybe\n",
    )
    .expect("should write the API facade");
    fs::write(
        dir.join("@entry.moth"),
        r#"@provider forward
@types Box, Maybe, PrivateBox

box Box of I32 = Box(42)
same_box Box of I32 = forward(box)
maybe Maybe of String = Maybe::Some("stable")
same_maybe Maybe of String = forward(maybe)
private_box PrivateBox of Bool = PrivateBox(true)
same_private_box PrivateBox of Bool = forward(private_box)
"#,
    )
    .expect("should write entry");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let _path_fork = PathInternerFork::empty();
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut frontend_surface,
            &mut warning_owner,
        ),
    );
    let sidecars = frontend
        .project
        .generated
        .sidecars()
        .chain(
            frontend
                .source_packages
                .iter()
                .flat_map(|package| package.boundary.generated.sidecars()),
        )
        .collect::<Vec<_>>();

    assert_eq!(
        sidecars.len(),
        6,
        "each outer request and nested private identity request needs one sidecar"
    );
    let mut saw_box = false;
    let mut saw_maybe = false;
    let mut saw_private_box = false;
    for sidecar in sidecars {
        let argument = sidecar
            .identity
            .type_arguments()
            .first()
            .expect("generated request should have one type argument");
        let base_name = match argument {
            crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity::GenericInstance {
                base,
                ..
            } => base.defining_name(),
            crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity::ModulePrivateGenericInstance {
                base,
                ..
            } => base.defining_path(),
            _ => panic!("request argument should retain generic-instance identity"),
        };
        let environment = &sidecar.module.executable.type_environment;
        let instance_type_id = environment
            .type_id_for_canonical_identity(argument)
            .expect("generated environment should intern the request type");

        match base_name {
            "Box" => {
                saw_box = true;
                let fields = environment
                    .fields_for(instance_type_id)
                    .expect("generated Box instance should expose substituted fields");
                assert_eq!(fields.len(), 1);
                assert_eq!(
                    sidecar
                        .module
                        .executable
                        .path_table
                        .component(fields[0].name)
                        .map(|id| warning_owner.string_table().resolve(id)),
                    Some("value")
                );
                assert_eq!(
                    fields[0].type_id,
                    builtin_type_ids::fixed_scalar(FixedScalar::I32)
                );
            }
            "Maybe" => {
                saw_maybe = true;
                let variants = environment
                    .variants_for(instance_type_id)
                    .expect("generated Maybe instance should expose substituted variants");
                assert_eq!(variants.len(), 2);
                assert_eq!(
                    warning_owner.string_table().resolve(variants[0].name),
                    "Some"
                );
                assert_eq!(
                    warning_owner.string_table().resolve(variants[1].name),
                    "Empty"
                );
                let fields = &variants[0].payload;
                assert_eq!(fields.len(), 1);
                assert_eq!(
                    sidecar
                        .module
                        .executable
                        .path_table
                        .component(fields[0].name)
                        .map(|id| warning_owner.string_table().resolve(id)),
                    Some("value")
                );
                assert_eq!(fields[0].type_id, builtin_type_ids::STRING);
                assert!(variants[1].payload.is_empty());
            }
            name if name.ends_with("PrivateBox") => {
                saw_private_box = true;
                let fields = environment
                    .fields_for(instance_type_id)
                    .expect("generated private Box instance should expose substituted fields");
                assert_eq!(fields.len(), 1);
                assert_eq!(
                    sidecar
                        .module
                        .executable
                        .path_table
                        .component(fields[0].name)
                        .map(|id| warning_owner.string_table().resolve(id)),
                    Some("value")
                );
                assert_eq!(fields[0].type_id, builtin_type_ids::BOOL);
            }
            other => panic!("unexpected generic nominal request base {other}"),
        }
    }
    assert!(saw_box && saw_maybe && saw_private_box);
}

#[test]
fn requester_public_receiver_evidence_preserves_aligned_slots_and_distinct_methods() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temporary_directory = tempfile::tempdir().expect("should create temporary project");
    let root = temporary_directory.path();
    let source_root = root.to_path_buf();
    fs::create_dir_all(source_root.join("provider")).expect("should create generic provider");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        source_root.join("provider/@mod.moth"),
        r#"$export
LABEL_TEXT = {
    left_text {This -> String},
    right_text {This -> String},
}
$export
LEFT_TEXT = {left_text {This -> String}}
$export
RIGHT_TEXT = {right_text {This -> String}}
$export
BOTH_TEXT = {
    first_text {This -> String},
    second_text {This -> String},
}

$export
combine {value BOTH_TEXT -> String:
    return [:[value.first_text()]/[value.second_text()]]
}
"#,
    )
    .expect("should write the aggregate trait provider");
    fs::write(
        source_root.join("impl.moth"),
        r#"@provider LABEL_TEXT, LEFT_TEXT, RIGHT_TEXT

Label = (text String)
Item = LABEL_TEXT
Box of Item = (value Item)

left_text {this Label  -> String:
    return [:left=[this.text]]
}
right_text {this Label  -> String:
    return [:right=[this.text]]
}


read_left {value LEFT_TEXT -> String: return value.left_text()}
read_right {value RIGHT_TEXT -> String: return value.right_text()}

first_text {this Box of Item -> String:
    return read_left(this.value)
}
second_text {this Box of Item -> String:
    return read_right(this.value)
}

"#,
    )
    .expect("should write requester-owned public generic declarations");
    fs::write(
        source_root.join("@mod.moth"),
        "@impl Label, Box\n\n$export\n@impl Label, Box\n\n$export\nLabel.left_text, Label.right_text, Box.first_text, Box.second_text\n",
    )
    .expect("should write the API facade");
    fs::write(
        source_root.join("@entry.moth"),
        r#"@provider combine
@impl Label, Box

box Box of Label = Box(Label("payload"))
result = combine(box)
$runtime
[:result=[result]]
"#,
    )
    .expect("should write requester-owned public generic evidence");

    let mut config = Config::new(source_root.clone());
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_project_frontend(
            &mut config,
            None,
            &StyleDirectiveRegistry::built_ins(),
            &mut BuilderSurface::with_mandatory_core(),
            &mut warning_owner,
        ),
    );
    assert!(!frontend.has_diagnosed_or_blocked());
    let sidecars = frontend.project.generated.sidecars().collect::<Vec<_>>();
    assert_eq!(
        sidecars.len(),
        5,
        "combine, both evidence methods and their distinct helper requests must materialise"
    );
    let combine = sidecars
        .iter()
        .find(|sidecar| sidecar.identity.declaration().defining_name() == "combine")
        .expect("the cross-module generic must materialise");
    assert_eq!(combine.identity.evidence().len(), 1);
    let [box_identity] = combine.identity.type_arguments() else {
        panic!("combine must have one real requester-owned Box type argument");
    };
    let CanonicalTypeIdentity::GenericInstance { base, arguments } = box_identity else {
        panic!("the public Box must retain its canonical generic-instance identity");
    };
    assert_eq!(base.defining_name(), "Box");
    for evidence in combine.identity.evidence() {
        assert_eq!(
            evidence.target_type_identity(),
            box_identity,
            "each selection must retain the applied Box of Label, not its bare constructor"
        );
    }
    for (method_name, helper_name, required_trait) in [
        ("first_text", "read_left", "LEFT_TEXT"),
        ("second_text", "read_right", "RIGHT_TEXT"),
    ] {
        let method = sidecars
            .iter()
            .find(|sidecar| sidecar.identity.declaration().defining_name() == method_name)
            .expect("each selected source evidence method must materialise");
        assert_eq!(method.identity.type_arguments(), arguments.as_ref());
        let [evidence] = method.identity.evidence() else {
            panic!("{method_name} must request exactly its own declaration-site bound");
        };
        assert_eq!(evidence.target_type_identity(), &arguments[0]);
        let crate::compiler_frontend::canonical_type_identity::CanonicalTraitIdentity::Source(
            trait_origin,
        ) = evidence.trait_identity()
        else {
            panic!("{method_name} must request real source trait evidence");
        };
        assert_eq!(trait_origin.defining_name(), "LABEL_TEXT");
        let helper = sidecars
            .iter()
            .find(|sidecar| sidecar.identity.declaration().defining_name() == helper_name)
            .expect("bounded helper materialises");
        assert_eq!(helper.identity.type_arguments(), arguments.as_ref());
        let [selection] = helper.identity.evidence() else {
            panic!("one helper bound")
        };
        assert_eq!(selection.target_type_identity(), &arguments[0]);
        let crate::compiler_frontend::canonical_type_identity::CanonicalTraitIdentity::Source(
            origin,
        ) = selection.trait_identity()
        else {
            panic!("source helper bound")
        };
        assert_eq!(origin.defining_name(), required_trait);
        assert!(method.module.executable.hir.blocks.iter().flat_map(|block| &block.statements).any(|statement| matches!(
            &statement.kind,
            HirStatementKind::Call { target: CallTarget::Generated(identity), .. } if identity.as_ref() == &helper.identity
        )), "{method_name} must select {helper_name}");
        assert!(
            combine
                .module
                .executable
                .hir
                .blocks
                .iter()
                .flat_map(|block| &block.statements)
                .any(|statement| matches!(
                    &statement.kind,
                    HirStatementKind::Call { target: CallTarget::Generated(identity), .. }
                        if identity.as_ref() == &method.identity
                )),
            "combine must call the correctly bounded {method_name} sidecar"
        );
    }

    // Use the existing rendered-output owner rather than inspecting generated JS text.
    let builder = crate::projects::html_project::html_project_builder::HtmlProjectBuilder::new();
    let mut built = successful_compilation_value(
        build_project(
            &builder,
            root.to_str()
                .expect("temporary project path should be UTF-8"),
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {}),
    );
    let rendered =
        crate::compiler_tests::integration_test_runner::assertions::execute_html_harness_for_test(
            &mut built,
        )
        .expect("the generated evidence calls must execute");
    assert_eq!(rendered.runtime_error_message(), None);
    assert!(
        rendered
            .combined_output()
            .contains("result=left=payload/right=payload"),
        "each aligned method must select its own operation: {:?}",
        rendered.events()
    );
}

#[test]
fn scalar_binding_facade_and_specialised_wrapper_share_the_provider_instance() {
    use super::entry_api_stability_tests::reachable_external_functions;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::create_dir(dir.join("provider")).unwrap();
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").unwrap();
    fs::write(
        dir.join("provider/@mod.moth"),
        r#"$export
@core/scalars second as latest

Reading = INTEGER

$export
forward {
    a Reading, b Reading -> Reading
:
    return @core/scalars second(a, b)
}

$export
unused {
    a Reading, b Reading -> Reading
:
    return latest(a, b)
}

$export
local {a I32, b I32 -> I32:
    return latest(a, b)
}
"#,
    )
    .unwrap();
    fs::write(
        dir.join("@entry.moth"),
        r#"@provider latest as choose, forward, local
@core/scalars second

Reading = INT_32_PLUS
client {a Reading, b Reading -> Reading:
    return forward(a, b)
}

first I32 = local(1, 2)
result I32 = second(choose(first, 3), client(first, 4))

if false {
    inactive I64 = forward(5, 6)
}
"#,
    )
    .unwrap();
    let mut config = Config::new(dir.to_owned());
    let mut warnings = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let frontend = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut HtmlProjectBuilder::for_integration_tests().frontend_surface(),
        &mut warnings,
    ));
    let mut owners = Vec::new();
    for artifact in frontend.project.successful_artefacts_in_module_id_order() {
        let registry = &artifact.module.link_facts.external_package_registry;
        let mut instances = reachable_external_functions(artifact)
            .into_iter()
            .filter_map(|id| registry.canonical_scalar_instance_identity(id));
        if let Some(identity) = instances.next() {
            assert!(
                instances.next().is_none(),
                "one registry entry across repeated aliases"
            );
            owners.push(identity);
        }
    }
    assert_eq!(
        owners.len(),
        2,
        "provider and consumer must both emit concrete calls"
    );
    assert_eq!(owners[0], owners[1]);

    let mut sidecars: Vec<_> = frontend.project.generated.sidecars().collect();
    assert_eq!(
        sidecars.len(),
        2,
        "the unused wrapper and the inactive I64 call must not publish sidecars",
    );
    sidecars.sort_unstable_by_key(|sidecar| sidecar.identity.declaration().defining_name());
    let i32_arguments = [CanonicalTypeIdentity::Builtin(
        CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
    )];
    for (sidecar, name) in sidecars.iter().zip(["client", "forward"]) {
        assert_eq!(sidecar.identity.declaration().defining_name(), name);
        assert_eq!(sidecar.identity.type_arguments(), i32_arguments.as_slice());
    }

    let forward = sidecars[1];
    let registry = &forward.module.link_facts.external_package_registry;
    let mut calls = forward
        .module
        .executable
        .hir
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter_map(|statement| match statement.kind {
            HirStatementKind::Call {
                target: CallTarget::External(id),
                ..
            } => Some(id),
            _ => None,
        });
    let target = calls
        .next()
        .expect("the generated wrapper calls the binding");
    assert_eq!(
        registry.canonical_scalar_instance_identity(target),
        Some(owners[0]),
        "the generated qualified call must target the instance used through the facade",
    );
    assert_eq!(calls.next(), None);
}

#[test]
fn generated_sidecars_remap_inherited_nominals_after_multi_module_publication() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    fs::create_dir_all(dir.join("provider")).expect("should create provider module");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("provider/@mod.moth"),
        r#"$export
RemoteMarker = (
    value I32,
)

$export
seed {  -> I32:
    return 1
}
"#,
    )
    .expect("should write provider");
    fs::write(
        dir.join("@entry.moth"),
        r#"@provider seed, RemoteMarker as LocalMarker

T = {}
inner {marker LocalMarker, value T  -> T:
    unused I32 = seed()
    marker_value I32 = marker.value
    return value
}

outer {marker LocalMarker, value T  -> T:
    return inner(marker, value)
}

result String = outer(LocalMarker(1), "trigger")
"#,
    )
    .expect("should write entry");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut string_table = StringTable::new();
    string_table.intern("preexisting-global-name");
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(string_table);
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut BuilderSurface::with_mandatory_core(),
            &mut warning_owner,
        ),
    );

    let imported_marker_path = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .find_map(|artifact| {
            let path_table = &artifact.module.executable.path_table;
            let environment = &artifact.module.executable.type_environment;
            (0..path_table.len())
                .filter_map(PathId::try_from_index)
                .find(|path| {
                    let Some(nominal_id) = environment.nominal_id_for_path(path) else {
                        return false;
                    };
                    let Some(type_id) = environment.type_id_for_nominal_id(nominal_id) else {
                        return false;
                    };
                    display_type(
                        type_id,
                        environment,
                        warning_owner.string_table(),
                        path_table,
                    ) == "RemoteMarker"
                })
        })
        .expect("requester path table should contain the imported marker path");
    let published_alias_owners = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .filter(|artifact| {
            artifact
                .module
                .executable
                .type_environment
                .nominal_id_for_path(&imported_marker_path)
                .is_some()
        })
        .count();
    assert_eq!(
        published_alias_owners, 1,
        "only the requesting module should publish its local nominal alias"
    );

    let sidecars = frontend.project.generated.sidecars().collect::<Vec<_>>();
    assert_eq!(
        sidecars.len(),
        2,
        "outer and nested inner should materialise"
    );
    let boundary_path_table = &frontend
        .project
        .successful_artefacts_in_module_id_order()
        .next()
        .expect("the project boundary should publish its requesting module")
        .module
        .executable
        .path_table;
    assert!(
        sidecars.iter().all(|sidecar| std::sync::Arc::ptr_eq(
            &sidecar.module.executable.path_table,
            boundary_path_table
        )),
        "generated sidecars must share their boundary's one path-table allocation"
    );

    for sidecar in sidecars {
        let environment = &sidecar.module.executable.type_environment;
        let marker_nominal_id = environment
            .nominal_id_for_path(&imported_marker_path)
            .expect("sidecar should resolve the inherited import path in the global string domain");
        let marker_type_id = environment
            .type_id_for_nominal_id(marker_nominal_id)
            .expect("sidecar should retain the inherited Marker type");
        assert_eq!(
            display_type(
                marker_type_id,
                environment,
                warning_owner.string_table(),
                &sidecar.module.executable.path_table,
            ),
            "RemoteMarker"
        );

        let fields = environment
            .fields_for(marker_type_id)
            .expect("sidecar should retain inherited Marker fields");
        assert_eq!(fields.len(), 1);
        assert_eq!(
            sidecar
                .module
                .executable
                .path_table
                .component(fields[0].name)
                .map(|id| warning_owner.string_table().resolve(id)),
            Some("value")
        );
    }
}

#[test]
fn generated_sidecars_reconstruct_hidden_facade_nominal_closure() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let dir = _temp.path().to_path_buf();
    fs::create_dir_all(dir.join("facade/provider")).expect("should create provider module");
    fs::create_dir_all(dir.join("generics")).expect("should create generic provider module");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(
        dir.join("facade/provider/@mod.moth"),
        r#"$export
Hidden = (
    value I32,
)

$export
Wrapper = (
    hidden Hidden,
)

$export
make {  -> Wrapper:
    return Wrapper(Hidden(42))
}
"#,
    )
    .expect("should write provider");
    fs::write(
        dir.join("facade/@mod.moth"),
        r#"$export
@provider Wrapper, make
"#,
    )
    .expect("should write facade");
    fs::write(
        dir.join("generics/@mod.moth"),
        r#"T = {}
$export
identity {value T  -> T:
    return value
}
"#,
    )
    .expect("should write generic provider");
    fs::write(
        dir.join("@entry.moth"),
        r#"@facade Wrapper, make
@generics identity

wrapped Wrapper = identity(make())
"#,
    )
    .expect("should write entry");

    let mut config = Config::new(dir.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let _path_fork = PathInternerFork::empty();
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut frontend_surface,
            &mut warning_owner,
        ),
    );
    let sidecars = frontend
        .project
        .generated
        .sidecars()
        .chain(
            frontend
                .source_packages
                .iter()
                .flat_map(|package| package.boundary.generated.sidecars()),
        )
        .collect::<Vec<_>>();
    assert_eq!(sidecars.len(), 1);
    let sidecar = &sidecars[0];
    let wrapper_identity = sidecar
        .identity
        .type_arguments()
        .first()
        .expect("identity request should retain Wrapper");
    let environment = &sidecar.module.executable.type_environment;
    let wrapper_type_id = environment
        .type_id_for_canonical_identity(wrapper_identity)
        .expect("generated environment should intern Wrapper");
    let wrapper_fields = environment
        .fields_for(wrapper_type_id)
        .expect("generated Wrapper should retain its field");
    assert_eq!(wrapper_fields.len(), 1);

    let hidden_fields = environment
        .fields_for(wrapper_fields[0].type_id)
        .expect("facade-hidden provider nominal should retain its fields");
    assert_eq!(hidden_fields.len(), 1);
    assert_eq!(
        hidden_fields[0].type_id,
        builtin_type_ids::fixed_scalar(FixedScalar::I32)
    );
}

#[test]
fn implicit_failure_generated_private_helper_facts_survive_materialisation_and_convergence() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp_dir = tempfile::tempdir().expect("should create temporary project");
    let dir = temp_dir.path().to_path_buf();
    let src = dir.join("src");
    fs::create_dir_all(&src).expect("should create project entry root");
    fs::write(
        dir.join("@config.moth"),
        "[in project_name:implicit-failure]\n",
    )
    .expect("should write config");
    fs::write(
        src.join("@entry.moth"),
        "T = {}\n\
         multiply {left I32, right I32  -> I32:\n    return left * right\n}\n\
         product {marker T, left I32, right I32  -> I32:\n\
             return multiply(left, right)\n}\n\
         safe_product {marker T, left I32, right I32  -> I32, Error!:\n\
             return multiply(left, right)\n}\n\
         use_product {left I32, right I32  -> I32:\n    return product(0, left, right)\n}\n\
         use_safe_product {left I32, right I32  -> I32, Error!:\n\
             return safe_product(0, left, right)!\n}\n\
         result = use_product(2, 3)\n",
    )
    .expect("should write private generic helper source");

    let mut config = Config::new(dir);
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut frontend_surface,
            &mut warning_owner,
        ),
    );

    let sidecars = frontend.project.generated.sidecars().collect::<Vec<_>>();
    assert_eq!(
        sidecars.len(),
        2,
        "both authored concrete requests must materialise"
    );
    let mut inferred_roots = 0;
    let mut error_slot_roots = 0;
    for sidecar in sidecars {
        let executable = &sidecar.module.executable;
        let hir = &executable.hir;
        let root = *hir
            .function_ids_by_generated
            .get(&sidecar.identity)
            .expect("sidecar identity must resolve to its exact generated root");
        let facts = &hir.function_failure_facts[&root];
        assert_eq!(facts.contributors.len(), 1);
        let contributor = &facts.contributors[0];
        let HirBuiltinFailureSource::Call(CallTarget::ModulePrivate(helper)) = &contributor.source
        else {
            panic!(
                "materialised donor-private call must retain its failure contributor: {contributor:?}"
            );
        };
        assert!(contributor.span.is_some());
        assert!(
            hir.module_private_call_summaries[helper].escapes_builtin_failure,
            "the real multiply body, not an injected summary, must establish helper failure",
        );
        let summary = &executable.borrow_analysis.analysis.public_call_summaries[&root];
        match facts.boundary {
            HirBuiltinFailureBoundary::InferPrivate => {
                inferred_roots += 1;
                assert!(summary.escapes_builtin_failure);
            }
            HirBuiltinFailureBoundary::BuiltinErrorSlot => {
                error_slot_roots += 1;
                assert!(!summary.escapes_builtin_failure);
            }
            boundary => panic!("unexpected generated failure contract: {boundary:?}"),
        }
    }
    assert_eq!((inferred_roots, error_slot_roots), (1, 1));
}

#[test]
fn implicit_failure_later_generated_request_reuses_converged_private_helper_summary() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp_dir = tempfile::tempdir().expect("should create temporary project");
    let dir = temp_dir.path().to_path_buf();
    let src = dir.join("src");
    let helper = src.join("helper");
    fs::create_dir_all(&helper).expect("should create declaring module");
    fs::write(
        dir.join("@config.moth"),
        "[in project_name:implicit-failure]\n",
    )
    .expect("should write config");
    fs::write(
        helper.join("@mod.moth"),
        r#"T = {}
multiply {left I32, right I32  -> I32:
    return left * right
}

$export
product {marker T, left I32, right I32  -> I32, Error!:
    return multiply(left, right)
}
"#,
    )
    .expect("should write uninstantiated public generic and private helper");
    fs::write(
        src.join("@entry.moth"),
        "@helper product\n\
         use_product {  -> I32, Error!:\n    return product(0, 2, 3)!\n}\n\
         result = use_product() catch then 0\n",
    )
    .expect("should write later generated requester");

    let mut config = Config::new(dir.join("src"));
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    let frontend = super::super::create_project_modules_tests::successful_compilation_value(
        compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut frontend_surface,
            &mut warning_owner,
        ),
    );
    assert!(
        !frontend.has_diagnosed_or_blocked(),
        "both declaring module and later requester must compile without source diagnoses",
    );

    let declaring_artefact = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .find(|artefact| {
            artefact.normal_interface.as_ref().is_some_and(|interface| {
                interface.declarations.iter().any(|declaration| {
                    matches!(
                        &declaration.origin,
                        OriginDeclarationId::Function(origin) if origin.defining_name() == "product"
                    )
                })
            })
        })
        .expect("declaring module should publish product");
    assert_eq!(
        declaring_artefact
            .normal_interface
            .as_ref()
            .expect("the artefact publishes its normal facade")
            .declarations
            .len(),
        1,
        "multiply must remain private to the declaring module",
    );
    let declaration = &declaring_artefact
        .normal_interface
        .as_ref()
        .expect("the artefact publishes its normal facade")
        .declarations[0];
    let PublicDeclarationSemantics::Function(product) = &declaration.semantics else {
        panic!("product must retain its public function contract");
    };
    assert!(matches!(
        product.category,
        PublicFunctionCategory::GenericTemplate(_),
    ));
    let PublicCallableReturnContract::Returns { error, .. } = &product.return_contract else {
        panic!("product must not project a Never return contract");
    };
    assert_eq!(
        error,
        &Some(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error)),
        "product must keep its public Error! slot",
    );

    let context = declaring_artefact
        .module
        .metadata
        .materialisation_context
        .as_ref()
        .expect("uninstantiated product must publish its declaring materialisation context");
    let declaring_hir = &declaring_artefact.module.executable.hir;
    assert!(
        declaring_hir.function_ids_by_generated.is_empty(),
        "the declaring module must not instantiate product",
    );
    let multiply = declaring_hir
        .function_ids_by_private_origin
        .keys()
        .find(|identity| identity.defining_name() == "multiply")
        .expect("declaring module must retain multiply's private identity");
    assert!(
        context
            .private_callable_summary(multiply)
            .expect("declaring context must retain multiply's exact summary")
            .escapes_builtin_failure,
        "the published declaring context must replace multiply's signature-only bootstrap false",
    );
    let mut sidecars = frontend.project.generated.sidecars();
    let sidecar = sidecars
        .next()
        .expect("the page request should materialise product");
    assert!(
        sidecars.next().is_none(),
        "only product should be generated"
    );
    let executable = &sidecar.module.executable;
    let hir = &executable.hir;
    let root = *hir
        .function_ids_by_generated
        .get(&sidecar.identity)
        .expect("product sidecar must resolve to its exact generated root");
    let facts = &hir.function_failure_facts[&root];
    assert_eq!(facts.contributors.len(), 1);
    let contributor = &facts.contributors[0];
    let HirBuiltinFailureSource::Call(CallTarget::ModulePrivate(helper)) = &contributor.source
    else {
        panic!("later product request must retain its private-call contributor: {contributor:?}");
    };
    assert_eq!(
        helper, multiply,
        "the sidecar must call the declaring private multiply"
    );
    assert!(
        hir.module_private_call_summaries[multiply].escapes_builtin_failure,
        "the later page request must consume the converged private summary, not bootstrap false",
    );
    assert_eq!(facts.boundary, HirBuiltinFailureBoundary::BuiltinErrorSlot);
    assert!(
        !executable.borrow_analysis.analysis.public_call_summaries[&root].escapes_builtin_failure,
        "product must consume private failure through Error! without widening its public effect",
    );
}

#[test]
fn later_materialisation_admits_frozen_private_ordered_authority() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let project = tempfile::tempdir().unwrap();
    let src = project.path().join("src");
    let helper = src.join("helper");
    fs::create_dir_all(&helper).unwrap();
    fs::write(
        project.path().join("@config.moth"),
        "[in project_name:ordered-private-reuse]\n",
    )
    .unwrap();
    fs::write(
        helper.join("@mod.moth"),
        r#"
$export
Leaf = (n I32)
$export
Pair = (left Leaf, right Leaf)
writer {pair ~Pair  -> I32:
    ~pair.right.n = 17
    ~pair.left.n = 23
    return 1
}
T = {}
$export
later {marker T, pair ~Pair  -> I32:
    return writer(~pair)
}
"#,
    )
    .unwrap();
    fs::write(
        src.join("@entry.moth"),
        r#"
@helper Leaf, Pair, later
pair ~= Pair(Leaf(0), Leaf(0))
result = later(0, ~pair)
"#,
    )
    .unwrap();
    let frontend = successful_compilation_value(compile_later_request_rejection(project.path()));
    assert!(!frontend.has_diagnosed_or_blocked());
    let (module, identity, writer) = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .find_map(|artefact| {
            artefact
                .module
                .executable
                .hir
                .function_ids_by_private_origin
                .iter()
                .find(|(identity, _)| identity.defining_name() == "writer")
                .map(|(identity, id)| (&artefact.module, identity, *id))
        })
        .expect("the private writer is retained from the declaring module");
    let expected = module
        .executable
        .borrow_analysis
        .metadata
        .ordered_descriptor(writer)
        .expect("the writer qualified independently of later materialisation");
    let frozen = module.metadata.materialisation_context.as_ref().unwrap();
    assert!(std::sync::Arc::ptr_eq(
        frozen.private_callable_descriptor(identity).unwrap(),
        expected
    ));
    let target = CallTarget::ModulePrivate(identity.clone());
    let mut generated = frontend.project.generated.sidecars();
    let hir = &generated
        .next()
        .expect("later is instantiated by the entry module")
        .module
        .executable
        .hir;
    assert!(generated.next().is_none());
    assert!(std::sync::Arc::ptr_eq(
        &hir.ordered_call_descriptors[&target],
        expected
    ));
    assert_eq!(
        &hir.module_private_call_summaries[identity],
        frozen.private_callable_summary(identity).unwrap(),
    );
}

// A later generated request cannot leak escaping implicit failure through a missing or custom
// error slot. Dormant validation of the declaring template rejects it before publication, so the
// requesting transaction never materialises the instantiation.
fn compile_later_request_rejection(
    project_dir: &std::path::Path,
) -> CompilationResult<ProjectFrontendCompilation> {
    let mut config = Config::new(project_dir.join("src"));
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    )
}

// Source positions stay native: lossy display text can collapse distinct host paths, so it cannot
// serve as a diagnostic identity.
type ResolvedDiagnosticLocation = (PathBuf, Option<PathBuf>, u32, u32, u32, u32);
type CompactLabelIdentity = (&'static str, bool, Option<ResolvedDiagnosticLocation>);
type CompactDiagnosticIdentity = (String, Option<String>, Vec<CompactLabelIdentity>);

fn compact_diagnostic_identity(
    report: &DiagnosticReport,
    view: DiagnosticView<'_>,
) -> CompactDiagnosticIdentity {
    let context = DiagnosticRenderContext::for_report(report);
    let labels = view
        .durable_labels()
        .map(|label| {
            let role = match label.message {
                DurableLabelMessage::BuiltinFailureCall => "call",
                DurableLabelMessage::BuiltinFailureOrigin => "origin",
                DurableLabelMessage::GenericInstantiationBodySite => "generic-body",
                _ => "other",
            };
            let location = context.site_position(label.site).map(|position| {
                (
                    position.path,
                    position.host_path.map(Path::to_path_buf),
                    position.start.line,
                    position.start.column,
                    position.end.line,
                    position.end.column,
                )
            });
            (role, label.spanned, location)
        })
        .collect();
    (
        view.descriptor().code.to_owned(),
        view.reason_key().map(str::to_owned),
        labels,
    )
}

fn assert_spanned_call_origin_labels(identity: &CompactDiagnosticIdentity, call_count: usize) {
    let mut expected_roles = vec!["call"; call_count];
    expected_roles.push("origin");
    let actual_roles = identity
        .2
        .iter()
        .map(|(role, spanned, location)| {
            assert!(*spanned, "{role} label must retain a source span");
            assert!(location.is_some(), "{role} source span must resolve");
            *role
        })
        .collect::<Vec<_>>();
    assert_eq!(actual_roles, expected_roles);
}

fn assert_later_request_rejected(declaring_source: &str, requester_source: &str, reason_key: &str) {
    let temp_dir = tempfile::tempdir().expect("should create temporary project");
    let src = temp_dir.path().join("src");
    fs::create_dir_all(src.join("helper")).expect("should create declaring module");
    fs::write(
        temp_dir.path().join("@config.moth"),
        "[in project_name:implicit-failure]\n",
    )
    .expect("should write config");
    fs::write(src.join("helper").join("@mod.moth"), declaring_source)
        .expect("should write declaring module");
    fs::write(src.join("@entry.moth"), requester_source).expect("should write requester");

    let result = compile_later_request_rejection(temp_dir.path());
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    assert!(
        reports
            .iter_severity(DiagnosticSeverity::Warning)
            .next()
            .is_none(),
        "a diagnosed compilation must not carry unrelated successful warnings"
    );
    let diagnostics = reports
        .iter_severity(DiagnosticSeverity::Error)
        .collect::<Vec<_>>();
    assert_eq!(
        diagnostics.len(),
        1,
        "one escaping failure is reported once"
    );
    let identity = compact_diagnostic_identity(diagnostics[0].0, diagnostics[0].1);
    assert_eq!(identity.0, "MOTH-RULE-0051");
    assert_eq!(identity.1, Some(reason_key.to_owned()));
    assert_spanned_call_origin_labels(&identity, 1);

    // Recompiling the same project preserves the compact code, reason key, labels, and their
    // report-resolved source positions.
    let repeated_result = compile_later_request_rejection(temp_dir.path());
    let repeated = super::super::create_project_modules_tests::diagnosed_reports(&repeated_result)
        .iter_severity(DiagnosticSeverity::Error)
        .map(|(report, view)| compact_diagnostic_identity(report, view))
        .collect::<Vec<_>>();
    assert_eq!(repeated, vec![identity]);
}

#[test]
fn implicit_failure_later_generated_request_rejects_exported_function_without_error_slot() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    assert_later_request_rejected(
        "T = {}\nmultiply {left I32, right I32  -> I32:\n    return left * right\n}\n\n$export\nproduct {marker T, left I32, right I32  -> I32:\n    return multiply(left, right)\n}\n",
        "@helper product\nresult = product(0, 2, 3)\n",
        "invalid_fallible_handling.unhandled_builtin_failure_in_exported_function",
    );
}

#[test]
fn implicit_failure_later_generated_request_rejects_custom_error_function() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    assert_later_request_rejected(
        "T = {}\nmultiply {left I32, right I32  -> I32:\n    return left * right\n}\n\n$export\nFailure = (\n    message String,\n)\n\n$export\nproduct {marker T, left I32, right I32  -> I32, Failure!:\n    return multiply(left, right)\n}\n",
        "@helper product\nresult = product(0, 2, 3) catch then 0\n",
        "invalid_fallible_handling.unhandled_builtin_failure_in_custom_error_function",
    );
}

// A private helper that changes from infallible to fallible changes the
// exported caller's verdict even though every public signature text stays
// identical. The first compilation publishes a success-only export whose helper
// cannot fail; rewriting the helper body to a possibly overflowing op rejects
// the same exported caller. Each compilation here is fresh (there is no cross-build
// artefact reuse), so this proves the verdict follows the helper's
// current semantic failure summary rather than the unchanged public text — not
// cache invalidation.
#[test]
fn implicit_failure_private_helper_infallible_to_fallible_changes_exported_caller_verdict() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp_dir = tempfile::tempdir().expect("should create temporary project");
    let src = temp_dir.path().join("src");
    fs::create_dir_all(src.join("helper")).expect("should create declaring module");
    fs::write(
        temp_dir.path().join("@config.moth"),
        "[in project_name:implicit-failure]\n",
    )
    .expect("should write config");
    // The `$export` declarations are byte-identical in both versions: only the private helper
    // body changes. Every public signature text stays the same; only the private
    // helper's semantic failure summary widens from infallible to fallible.
    const EXPORT_BLOCK: &str = "T = {}\n$export\nproduct {marker T, left I32, right I32  -> I32:\n    return double(left)\n}\n";
    let infallible_source =
        format!("double {{value I32  -> I32:\n    return value\n}}\n\n{EXPORT_BLOCK}");
    let fallible_source =
        format!("double {{value I32  -> I32:\n    return value * value\n}}\n\n{EXPORT_BLOCK}");
    assert_ne!(infallible_source, fallible_source);
    assert_eq!(
        infallible_source.len() + " * value".len(),
        fallible_source.len(),
        "only the helper body gains the overflowing op"
    );
    fs::write(src.join("helper").join("@mod.moth"), &infallible_source)
        .expect("should write infallible declaring module");
    fs::write(
        src.join("@entry.moth"),
        "@helper product\n\
         use_product {  -> I32:\n    return product(0, 2, 3)\n}\n\
         result = use_product()\n",
    )
    .expect("should write requester");

    let first = super::super::create_project_modules_tests::successful_compilation_value(
        compile_later_request_rejection(temp_dir.path()),
    );
    assert!(
        first.project.generated.sidecars().next().is_some(),
        "the infallible helper version must materialise the later request"
    );
    assert!(
        first.project.diagnosed.is_empty(),
        "the infallible helper version must publish without rejection"
    );
    let declaring_artefact = first
        .project
        .successful_artefacts_in_module_id_order()
        .find(|artefact| {
            artefact.normal_interface.as_ref().is_some_and(|interface| {
                interface.declarations.iter().any(|declaration| {
                    matches!(
                        &declaration.origin,
                        OriginDeclarationId::Function(origin) if origin.defining_name() == "product"
                    )
                })
            })
        })
        .expect("declaring module should publish product");
    let context = declaring_artefact
        .module
        .metadata
        .materialisation_context
        .as_ref()
        .expect("uninstantiated product must publish its declaring materialisation context");
    let helper_identity = declaring_artefact
        .module
        .executable
        .hir
        .function_ids_by_private_origin
        .keys()
        .find(|identity| identity.defining_name() == "double")
        .expect("declaring module must retain the helper private identity")
        .clone();
    assert!(
        !context
            .private_callable_summary(&helper_identity)
            .expect("declaring context must retain the helper summary")
            .escapes_builtin_failure,
        "the published caller contract must record the helper as infallible"
    );

    // Version two: identical public signature text, but the private helper now
    // multiplies, gaining a possibly overflowing op.
    fs::write(src.join("helper").join("@mod.moth"), &fallible_source)
        .expect("should write fallible declaring module");

    let result = compile_later_request_rejection(temp_dir.path());
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    assert!(
        reports
            .iter_severity(DiagnosticSeverity::Warning)
            .next()
            .is_none(),
        "the rejected compilation must not carry unrelated successful warnings"
    );
    let diagnostics = reports
        .iter_severity(DiagnosticSeverity::Error)
        .collect::<Vec<_>>();
    assert_eq!(
        diagnostics.len(),
        1,
        "one escaping failure is reported once"
    );
    let identity = compact_diagnostic_identity(diagnostics[0].0, diagnostics[0].1);
    assert_eq!(identity.0, "MOTH-RULE-0051");
    assert_eq!(
        identity.1.as_deref(),
        Some("invalid_fallible_handling.unhandled_builtin_failure_in_exported_function")
    );
    assert_spanned_call_origin_labels(&identity, 1);

    // Recompiling the widened project preserves the identity, labels, and their report-resolved
    // source positions.
    let repeated_result = compile_later_request_rejection(temp_dir.path());
    let repeated = super::super::create_project_modules_tests::diagnosed_reports(&repeated_result)
        .iter_severity(DiagnosticSeverity::Error)
        .map(|(report, view)| compact_diagnostic_identity(report, view))
        .collect::<Vec<_>>();
    assert_eq!(repeated, vec![identity]);
}

// The bounded-witness export source must render the identical terse diagnostic
// across repeated real-pipeline compilations, even when independent declarations
// sharing the helper module are textually permuted. The chain hops and the numeric
// origin stay byte-identical in place (their spans participate in the witness), so
// only the unrelated declarations move; their spans never enter the witness.
// There is no worker-count knob to vary: semantic module jobs stay serial (only
// file preparation parallelises inside a job), so repetition plus textual
// permutation is the available determinism probe.
#[test]
fn exported_private_chain_witness_rendering_is_stable_across_repeated_compilation() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp_dir = tempfile::tempdir().expect("should create temporary project");
    let src = temp_dir.path().join("src");
    fs::create_dir_all(&src).expect("should create entry root");
    fs::write(
        temp_dir.path().join("@config.moth"),
        "[in project_name:implicit-failure]\n",
    )
    .expect("should write config");
    const CHAIN_TAIL: &str = "multiply {left I32, right I32  -> I32:\n    return left * right\n}\n\
         first {left I32, right I32  -> I32:\n    return multiply(left, right)\n}\n\
         second {left I32, right I32  -> I32:\n    return first(left, right)\n}\n\
         third {left I32, right I32  -> I32:\n    return second(left, right)\n}\n\
         fourth {left I32, right I32  -> I32:\n    return third(left, right)\n}\n";
    const UNRELATED_A: &str = "unrelated_a {  -> I32:\n    return 1\n}\n";
    const UNRELATED_B: &str = "unrelated_b {  -> I32:\n    return 2\n}\n";
    const PRODUCT: &str =
        "product {left I32, right I32  -> I32:\n    return fourth(left, right)\n}\n";
    fn write_chain(src: &std::path::Path, unrelated_first: &str, unrelated_second: &str) {
        fs::write(
            src.join("chain.moth"),
            format!("{unrelated_first}\n{unrelated_second}\n{CHAIN_TAIL}{PRODUCT}"),
        )
        .expect("should write chain helpers");
    }
    write_chain(&src, UNRELATED_A, UNRELATED_B);
    fs::write(
        src.join("@mod.moth"),
        "@chain product\n\n$export\n@chain product\n",
    )
    .expect("should write the API facade");
    fs::write(
        src.join("@entry.moth"),
        "@chain product\nresult = product(2, 3)\n",
    )
    .expect("should write entry");
    fn terse_error_lines(project_dir: &std::path::Path) -> Vec<String> {
        let result = compile_later_request_rejection(project_dir);
        super::super::create_project_modules_tests::diagnosed_reports(&result);
        terse::format_terse_compilation_result(&result)
    }
    let first = terse_error_lines(temp_dir.path());
    assert_eq!(
        first.len(),
        1,
        "the bounded chain must report exactly one error"
    );
    assert!(
        first[0].starts_with("E|MOTH-RULE-0051|chain.moth|"),
        "the witness rejection must render its code and signature position: {}",
        first[0]
    );
    assert!(
        first[0].ends_with("Witness omits 2 additional private call hop(s)."),
        "the bounded witness must render its elided-hop count: {}",
        first[0]
    );
    assert_eq!(
        terse_error_lines(temp_dir.path()),
        first,
        "recompiling the same source must render byte-identical diagnostics"
    );
    write_chain(&src, UNRELATED_B, UNRELATED_A);
    let permuted = terse_error_lines(temp_dir.path());
    assert_eq!(
        permuted, first,
        "permuting unrelated declarations must not move the rendered witness"
    );
    assert_eq!(
        terse_error_lines(temp_dir.path()),
        first,
        "the permuted source must itself render deterministically"
    );
    // The compact report keeps the stable identity and durable call/origin labels; the
    // rendered assertion above pins the elided-hop wording.
    let result = compile_later_request_rejection(temp_dir.path());
    let diagnostics = super::super::create_project_modules_tests::diagnosed_reports(&result)
        .iter_severity(DiagnosticSeverity::Error)
        .collect::<Vec<_>>();
    assert_eq!(diagnostics.len(), 1);
    let identity = compact_diagnostic_identity(diagnostics[0].0, diagnostics[0].1);
    assert_eq!(identity.0, "MOTH-RULE-0051");
    assert_eq!(
        identity.1.as_deref(),
        Some("invalid_fallible_handling.unhandled_builtin_failure_in_exported_function")
    );
    assert_spanned_call_origin_labels(&identity, 3);
}

#[test]
fn source_package_warning_staged_by_frontend_outcome() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _tmp_dir = tempfile::tempdir().expect("should create temp dir");
    let dir = _tmp_dir.path().to_path_buf();
    let package = dir.join("packages/builder/test/warnpkg");
    let src = dir.join("src");
    fs::create_dir_all(&package).expect("should create package root");
    fs::create_dir_all(&src).expect("should create entry root");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(src.join("@entry.moth"), "value = 1\n").expect("should write project root");
    fs::write(
        package.join("@package.moth"),
        "$export\nwarn {  -> String:\n    value ~= \"hello\"\n    result ~= \"unset\"\n    if value {\n        case \"one\": ~result = \"one\"\n        case \"one\": ~result = \"one\"\n        else: ~result = \"other\"\n    }\n    return result\n}\n",
    )
    .expect("should write warning package facade");

    let mut config = Config::new(dir.join("src"));
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let _path_fork = PathInternerFork::empty();
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root("builder/test/warnpkg", package, PackageOrigin::Builder)
        .expect("test source root should register");
    let result = compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    );
    let mut frontend = match result.expect("warning source package should compile") {
        CompilationOutcome::Success {
            value,
            warnings: None,
        } => value,
        CompilationOutcome::Success {
            warnings: Some(warnings),
            ..
        } => panic!("inner frontend should not freeze warnings: {warnings:?}"),
        CompilationOutcome::Diagnosed(reports) => {
            panic!("warning-only source package should compile: {reports:?}")
        }
    };
    let project_source_database = frontend.project_source_database.take();
    drop(frontend);
    let warning_outcome = crate::build_system::build::finish_successful_project_warnings(
        &mut warning_owner,
        project_source_database,
        (),
    )
    .expect("successful frontend warnings should freeze");
    let warnings = match warning_outcome {
        CompilationOutcome::Success {
            warnings: Some(warnings),
            ..
        } => warnings,
        other => panic!("warning source package should retain its warning: {other:?}"),
    };
    let warning_codes = warnings
        .iter_severity(DiagnosticSeverity::Warning)
        .map(|(_, view)| view.descriptor().code.to_owned())
        .collect::<Vec<_>>();
    assert!(
        warning_codes.iter().any(|code| code == "MOTH-RULE-0022"),
        "source-package warning should be retained: {warning_codes:?}"
    );
    assert!(
        !warning_codes.is_empty(),
        "successful compilation should retain source-package warnings"
    );
}

struct SuccessfulPackageWarningBuilder {
    package_root: PathBuf,
}

impl BackendBuilder for SuccessfulPackageWarningBuilder {
    type Error = std::convert::Infallible;
    fn build_backend(
        &self,
        _project_compilation: ProjectCompilation,
        _config: &Config,
        _build_profile: BuildProfile,
        _flags: &[crate::compiler_frontend::Flag],
        _context: &mut BackendBuildContext<'_>,
    ) -> Result<Project, crate::build_system::build::BackendInvocationFailure<Self::Error>> {
        Ok(Project {
            output_files: Vec::new(),
            entry_pages: Vec::new(),
            cleanup_policy: CleanupPolicy::generic(Vec::<&str>::new()),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        })
    }

    fn validate_project_config(
        &self,
        _config: &Config,
        _strings: &mut DiagnosticStringBuilder<'_>,
    ) -> Result<(), ProjectConfigError> {
        Ok(())
    }

    fn frontend_surface(&self) -> BuilderSurface {
        let mut surface = BuilderSurface::with_mandatory_core();
        surface
            .source_packages
            .register_filesystem_root(
                "builder/test/pkg",
                self.package_root.clone(),
                PackageOrigin::Builder,
            )
            .expect("test source root should register");
        surface
    }
}

#[test]
fn successful_source_package_warning_uses_package_snapshot_for_colliding_logical_path() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let project_root = temporary_directory.path().to_path_buf();
    let project_source_root = project_root.clone();
    let package_root = project_root.join("packages/builder/test/pkg");
    fs::create_dir_all(&project_source_root).expect("should create project source root");
    fs::create_dir_all(&package_root).expect("should create source package root");
    fs::write(
        project_root.join("@config.moth"),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    let project_text = "project_snapshot = 1\n";
    let package_text = "$export\nwarn {  -> String:\n    value ~= \"hello\"\n    result ~= \"unset\"\n    if value {\n        case \"one\": ~result = \"one\"\n        case \"one\": ~result = \"one\"\n        else: ~result = \"other\"\n    }\n    return result\n}\n";
    fs::write(project_source_root.join("@entry.moth"), project_text)
        .expect("should write project entry module");
    fs::write(package_root.join("@package.moth"), package_text)
        .expect("should write package module");

    let builder = SuccessfulPackageWarningBuilder { package_root };
    let result = build_project(
        &builder,
        project_root
            .to_str()
            .expect("temporary project path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});
    let result = match result {
        Ok(CompilationOutcome::Success {
            value,
            warnings: None,
        }) => value.finish_output(Ok(())),
        Ok(CompilationOutcome::Success {
            warnings: Some(warnings),
            ..
        }) => panic!("build_project should not freeze warnings: {warnings:?}"),
        Ok(CompilationOutcome::Diagnosed(reports)) => {
            panic!("warning-only build should succeed: {reports:?}")
        }
        Err(failures) => panic!("warning-only build should not fail: {failures:?}"),
    };
    let warnings = match &result {
        Ok(CompilationOutcome::Success {
            warnings: Some(warnings),
            ..
        }) => warnings,
        Ok(CompilationOutcome::Success { warnings: None, .. }) => {
            panic!("successful source-package warning should be reported")
        }
        Ok(CompilationOutcome::Diagnosed(reports)) => {
            panic!("warning-only build should succeed: {reports:?}")
        }
        Err(failures) => panic!("warning-only build should not fail: {failures:?}"),
    };
    assert!(
        warnings
            .iter()
            .any(|(_, view)| { view.family().descriptor().code == "MOTH-RULE-0022" }),
        "successful build should retain the source-package warning"
    );
    let rendered = render_compilation_result_html(&result, &project_root);

    assert!(
        rendered.contains("case &quot;one&quot;: ~result = &quot;one&quot;"),
        "the package warning should render the package snapshot: {rendered}"
    );
    assert!(
        !rendered.contains(project_text.trim_end()),
        "the package warning must not render the colliding project snapshot: {rendered}"
    );
}

#[test]
fn source_package_diagnostic_uses_package_snapshot_for_colliding_logical_path() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let project_root = temporary_directory.path().to_path_buf();
    let project_source_root = project_root.clone();
    let package_root = project_root.join("packages/builder/test/pkg");
    fs::create_dir_all(&project_source_root).expect("should create project source root");
    fs::create_dir_all(&package_root).expect("should create source package root");
    fs::write(
        project_root.join("@config.moth"),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    let project_text = "project_snapshot = 1\n";
    let package_text = "package_snapshot I32 = undefined_thing\n";
    fs::write(project_source_root.join("@mod.moth"), project_text)
        .expect("should write project module");
    fs::write(package_root.join("@package.moth"), package_text)
        .expect("should write package module");

    let mut config = Config::new(project_source_root.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let _path_fork = PathInternerFork::empty();
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root("builder/test/pkg", package_root, PackageOrigin::Builder)
        .expect("test source root should register");

    let result = compile_project_frontend_with_inputs(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
        &mut None,
        &mut None,
        Default::default(),
        &BuildConfigInputSet::new(),
        FrontendCompilationMode::Canonical,
    );
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    let code = reports
        .iter()
        .next()
        .map(|(_, diagnostic)| diagnostic.descriptor().code)
        .expect("the invalid package root must report");
    let (primary, related) = diagnostic_sites(&result, code);
    assert_eq!(
        primary.0, "@package.moth",
        "an ordinary package-local error keeps its boundary-relative logical path"
    );
    assert_eq!((primary.1, primary.2), (0, 0), "{primary:?}");
    assert!(
        related.is_none(),
        "the package-local error has one authored site"
    );
    let rendered = render_compilation_result_html(&result, &project_root);

    assert!(
        rendered.contains("--> @package.moth:1:1"),
        "HTML must keep the logical package path: {rendered}"
    );
    assert!(
        !rendered.contains("packages/builder/test/pkg/@package.moth"),
        "an ordinary package error must not opt into canonical-host display: {rendered}"
    );
    assert!(
        rendered.contains(package_text.trim_end()),
        "the package diagnostic should render the package snapshot: {rendered}"
    );
    assert!(
        !rendered.contains(project_text.trim_end()),
        "the package diagnostic must not render the colliding project snapshot: {rendered}"
    );
}

/// Compile one integration paired-root fixture through the real builder frontend.
fn compile_paired_root_fixture(case: &str) -> ProjectFrontendCompilation {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let dir = temp.path().to_path_buf();
    fs::create_dir_all(dir.join("src")).expect("should create source root");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    let input = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/cases")
        .join(case)
        .join("input");
    for entry in fs::read_dir(&input).expect("should read paired fixture directory") {
        let entry = entry.expect("fixture entry should be readable");
        if entry.path().is_file() {
            fs::copy(entry.path(), dir.join("src").join(entry.file_name()))
                .expect("should copy paired fixture file");
        }
    }

    let mut config = Config::new(dir);
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut BuilderSurface::with_mandatory_core(),
        &mut warning_owner,
    ))
}

#[test]
fn paired_root_publishes_one_artifact_one_helper_body_and_two_interfaces() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let frontend = compile_paired_root_fixture("paired_root_shared_helper_success");
    let artifacts = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .collect::<Vec<_>>();
    assert_eq!(
        artifacts.len(),
        1,
        "the paired directory must publish one structural module artifact"
    );
    let artifact = &artifacts[0];
    assert_eq!(
        artifact.module.executable.hir.functions.len(),
        2,
        "one page entry plus one shared receiver body must be the only HIR functions"
    );

    let support = artifact
        .support_interface
        .as_ref()
        .expect("the paired module must publish its support interface");
    assert_eq!(
        artifact
            .normal_interface
            .as_ref()
            .expect("the artefact publishes its normal facade")
            .module_origin
            .role(),
        ModuleRootRole::Normal
    );
    assert_eq!(support.module_origin.role(), ModuleRootRole::Support);
    let normal = artifact
        .normal_interface
        .as_ref()
        .expect("the paired module must publish its normal interface");
    assert_eq!(
        normal.module_origin.package(),
        support.module_origin.package(),
        "both interfaces must belong to the same package"
    );
    assert_eq!(
        normal.module_origin.logical_module_path(),
        support.module_origin.logical_module_path(),
        "both interfaces must belong to the same structural directory"
    );

    let shared_origins = |interface: &PublicSemanticInterface| {
        interface
            .declarations
            .iter()
            .filter(|declaration| {
                declaration.origin.module_origin().role() == ModuleRootRole::Shared
            })
            .map(|declaration| declaration.origin.clone())
            .collect::<Vec<_>>()
    };
    let normal_shared = shared_origins(normal);
    let support_shared = shared_origins(support);
    assert_eq!(
        normal_shared, support_shared,
        "both interfaces must project the same shared helper identities"
    );
    assert_eq!(
        normal_shared
            .iter()
            .map(|origin| origin.defining_name())
            .collect::<Vec<_>>(),
        ["Message", "value"],
        "the shared helper declarations must not be duplicated per surface"
    );

    // An entry root co-located with a support facade must not add a surface or leak its
    // same-named declaration into that facade.
    assert_exact_facade_surfaces(
        &compile_inline_root_fixture(&[
            (
                "@entry.moth",
                "@shared label\n\nsupport_label #= \"entry-local\"\n\n$runtime\n[: [label()]]\n",
            ),
            (
                "@package.moth",
                "@shared label\n\n$export\nsupport_label {  -> String:\n    return label()\n}\n",
            ),
            (
                "shared.moth",
                "label {  -> String:\n    return \"entry-support\"\n}\n",
            ),
        ]),
        &[(ModuleRootRole::Support, &["support_label"])],
    );

    // A triple-root module publishes both facades without admitting either entry-local
    // same-named declaration.
    assert_exact_facade_surfaces(
        &compile_inline_root_fixture(&[
            (
                "@entry.moth",
                "@shared label\n\nnormal_label #= \"entry-normal\"\nsupport_label #= \"entry-support\"\n\n$runtime\n[: [label()]]\n",
            ),
            (
                "@mod.moth",
                "@shared label\n\n$export\nnormal_label {  -> String:\n    return label()\n}\n",
            ),
            (
                "@package.moth",
                "@shared label\n\n$export\nsupport_label {  -> String:\n    return label()\n}\n",
            ),
            (
                "shared.moth",
                "label {  -> String:\n    return \"triple\"\n}\n",
            ),
        ]),
        &[
            (ModuleRootRole::Normal, &["normal_label"]),
            (ModuleRootRole::Support, &["support_label"]),
        ],
    );
}

/// Compile one in-memory directory module fixture through the real builder frontend.
///
/// Each entry pairs a `src`-relative path with its source text, so entry-plus-facade root
/// combinations can be compiled without adding integration cases.
fn compile_inline_root_fixture(files: &[(&str, &str)]) -> ProjectFrontendCompilation {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let dir = temp.path().to_path_buf();
    fs::create_dir_all(dir.join("src")).expect("should create source root");
    fs::write(dir.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    for (relative_path, source) in files {
        let path = dir.join("src").join(relative_path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("should create fixture source directory");
        }
        fs::write(path, source).expect("should write fixture source");
    }

    let mut config = Config::new(dir);
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut BuilderSurface::with_mandatory_core(),
        &mut warning_owner,
    ))
}

/// Assert the exact optional facade surfaces and their origins for one compiled directory module.
///
/// `expected` pairs each present surface role with the facade exports that surface must own.
/// Entry-root declarations must never enter a public surface, even when their names match a
/// facade export.
fn assert_exact_facade_surfaces(
    frontend: &ProjectFrontendCompilation,
    expected: &[(ModuleRootRole, &[&str])],
) {
    let artifacts = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .collect::<Vec<_>>();
    assert_eq!(
        artifacts.len(),
        1,
        "the directory must publish one structural module artifact"
    );
    let artifact = &artifacts[0];
    for (interface, role) in [
        (&artifact.normal_interface, ModuleRootRole::Normal),
        (&artifact.support_interface, ModuleRootRole::Support),
    ] {
        let Some((_, facade_exports)) = expected
            .iter()
            .find(|(expected_role, _)| *expected_role == role)
        else {
            assert!(
                interface.is_none(),
                "the {role:?} role has no root, so it must have no surface"
            );
            continue;
        };
        let interface = interface
            .as_ref()
            .unwrap_or_else(|| panic!("the {role:?} facade root must publish a surface"));
        assert_eq!(
            interface.module_origin.role(),
            role,
            "the {role:?} surface must carry its own role origin"
        );
        for export in *facade_exports {
            let declarations = interface
                .declarations
                .iter()
                .filter(|declaration| declaration.origin.defining_name() == *export)
                .collect::<Vec<_>>();
            assert_eq!(
                declarations.len(),
                1,
                "the {role:?} surface must publish exactly one facade `{export}` declaration"
            );
            assert!(
                matches!(
                    &declarations[0].semantics,
                    crate::compiler_frontend::public_interface::PublicDeclarationSemantics::Function(_)
                ),
                "the {role:?} surface must publish the facade function `{export}`, not an entry-local constant of the same name"
            );
            assert_eq!(
                declarations[0].origin.module_origin().role(),
                role,
                "the `{export}` declaration must originate on its own facade root"
            );
        }
        assert!(
            interface.declarations.iter().all(|declaration| {
                declaration.origin.module_origin().role() != ModuleRootRole::Entry
            }),
            "entry-root declarations must never enter the {role:?} public surface"
        );
    }
    if let (Some(normal), Some(support)) = (&artifact.normal_interface, &artifact.support_interface)
    {
        assert_eq!(
            normal.module_origin.package(),
            support.module_origin.package(),
            "both facade surfaces must belong to the same package"
        );
        assert_eq!(
            normal.module_origin.logical_module_path(),
            support.module_origin.logical_module_path(),
            "both facade surfaces must belong to the same structural directory"
        );
        assert_ne!(
            normal.module_origin, support.module_origin,
            "each facade surface must carry its own role origin"
        );
    }
}

#[test]
fn paired_root_private_declarations_keep_their_surface_origins() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let frontend = compile_paired_root_fixture("paired_root_direct_exports_isolated");
    let artifacts = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .collect::<Vec<_>>();
    assert_eq!(artifacts.len(), 1);
    let artifact = &artifacts[0];
    let support = artifact
        .support_interface
        .as_ref()
        .expect("the paired module must publish its support interface");

    for (interface, role) in [
        (
            artifact
                .normal_interface
                .as_ref()
                .expect("the artefact publishes its normal facade"),
            ModuleRootRole::Normal,
        ),
        (support, ModuleRootRole::Support),
    ] {
        let declarations = interface
            .declarations
            .iter()
            .filter(|declaration| declaration.origin.defining_name() == "value")
            .collect::<Vec<_>>();
        assert_eq!(
            declarations.len(),
            1,
            "each surface owns one `value` declaration"
        );
        assert_eq!(
            declarations[0].origin.module_origin().role(),
            role,
            "a root-private constant must stay scoped to its declaring surface"
        );
    }

    let mut private_roles = artifact
        .module
        .executable
        .hir
        .function_ids_by_private_origin
        .keys()
        .filter(|identity| identity.defining_name() == "private_label")
        .map(|identity| identity.module_origin().role())
        .collect::<Vec<_>>();
    private_roles.sort_by_key(|role| format!("{role:?}"));
    assert_eq!(
        private_roles,
        [ModuleRootRole::Normal, ModuleRootRole::Support],
        "same-named root-private functions must retain distinct surface identities"
    );
}

#[test]
fn paired_root_facade_warning_retains_its_source_and_string_facts() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temporary_directory = tempfile::tempdir().expect("should create temporary directory");
    let project_root = temporary_directory.path().to_path_buf();
    let source_root = project_root.join("src");
    fs::create_dir_all(&source_root).expect("should create source root");
    fs::write(
        project_root.join("@config.moth"),
        "[in project_name:docs]\n",
    )
    .expect("should write config");
    fs::write(source_root.join("@entry.moth"), "[:entry]\n").expect("should write entry");
    // A CSS warning in the support facade retains its own property-name fact after the normal
    // facade has populated the shared string domain.
    fs::write(source_root.join("@mod.moth"), "normal_only #= 1\n")
        .expect("should write normal facade");
    fs::write(
        source_root.join("@package.moth"),
        "style #= [$css: .a { 123: red; }]\n",
    )
    .expect("should write support facade");

    let mut config = Config::new(project_root.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    let result = compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    );
    let mut frontend = match result.expect("paired facade warning should compile") {
        CompilationOutcome::Success {
            value,
            warnings: None,
        } => value,
        CompilationOutcome::Success {
            warnings: Some(warnings),
            ..
        } => panic!("inner frontend should not freeze warnings: {warnings:?}"),
        CompilationOutcome::Diagnosed(reports) => {
            panic!("warning-only paired facade should compile: {reports:?}")
        }
    };
    let project_source_database = frontend.project_source_database.take();
    drop(frontend);
    let warning_outcome = crate::build_system::build::finish_successful_project_warnings(
        &mut warning_owner,
        project_source_database,
        (),
    )
    .expect("successful paired facade warnings should freeze");
    let warning_names = match &warning_outcome {
        CompilationOutcome::Success {
            warnings: Some(warnings),
            ..
        } => warnings
            .iter_severity(DiagnosticSeverity::Warning)
            .filter_map(|(report, view)| {
                let facts = view.family_view::<MalformedCssTemplateView>()?;
                let property = facts.property_name?;
                let position = DiagnosticRenderContext::for_report(report)
                    .site_position(view.primary_site())
                    .expect("CSS warning must retain its authored position");
                assert!(
                    position.path.ends_with("@package.moth"),
                    "CSS warning should belong to the support facade"
                );
                Some(report.context().strings().resolve(property).to_owned())
            })
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    assert!(
        warning_names.iter().any(|name| name == "123"),
        "the warning should resolve the support facade property name: {warning_names:?}"
    );
    assert!(
        !warning_names.iter().any(|name| name == "normal_only"),
        "the warning must not resolve through the normal facade string delta: {warning_names:?}"
    );
    let rendered_result: crate::projects::CompilationResult<()> = Ok(warning_outcome);
    let rendered = render_compilation_result_html(&rendered_result, &project_root);
    assert!(
        rendered.contains("Invalid property name &#39;123&#39;"),
        "the rendered warning should show the quoted support facade property name: {rendered}"
    );
}

/// Authored `@package.moth` rows for the registered const publication regressions.
///
/// WHAT: a parameterised entry, a nullary entry and an exported entry whose body calls a
///       non-exported const helper.
/// WHY: the nullary row proves arity is not the discriminator, and the helper row proves the
///      consumer receives the entry's reachable closure rather than only exported rows.
fn registered_const_package_source(route: Option<&str>) -> String {
    let export = match route {
        Some(route) => format!("$export @{route}\n"),
        None => "$export\n".to_owned(),
    };
    format!(
        "{export}decorate #{{label String  -> String:\n    return [:decorated:[label]]\n}}\n\n\
         {export}nullary #{{  -> I32:\n    return 7\n}}\n\n\
         {export}with_helper #{{value I32  -> I32:\n    return private_add(value)\n}}\n\n\
         private_add #{{value I32  -> I32:\n    return value + 1\n}}\n"
    )
}

#[test]
fn registered_package_const_functions_fold_through_every_selection_route() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let package_prefix = "builder/test/constpkg";
    let root_source = registered_const_package_source(None);
    let routed_source = registered_const_package_source(Some("forms"));
    let call_rows = "decorated #String = decorate(\"label\")\n\
                      null_value #I32 = nullary()\n\
                      helped #I32 = with_helper(4)\n\n\
                      $runtime\n[:decorated=[decorated] null_value=[null_value] helped=[helped]]\n";
    let expected = "decorated=decorated:label null_value=7 helped=5";

    // Direct selection: root facade names bind without an alias.
    let direct_entry = format!(
        "@{package_prefix} decorate\n@{package_prefix} nullary\n@{package_prefix} with_helper\n\n{call_rows}"
    );
    let direct = render_registered_packages_html(
        &[(
            package_prefix,
            PackageOrigin::Builder,
            &[("@package.moth", root_source.as_str())],
        )],
        &direct_entry,
    );
    assert_eq!(
        direct, expected,
        "direct selection must fold the package const rows"
    );

    // Renamed selection: each import binds an ordinary local alias.
    let renamed_entry = format!(
        "@{package_prefix} decorate as f\n\
         @{package_prefix} nullary as zero\n\
         @{package_prefix} with_helper as plus_one\n\n\
         decorated #String = f(\"label\")\n\
         null_value #I32 = zero()\n\
         helped #I32 = plus_one(4)\n\n\
         $runtime\n[:decorated=[decorated] null_value=[null_value] helped=[helped]]\n"
    );
    let renamed = render_registered_packages_html(
        &[(
            package_prefix,
            PackageOrigin::Builder,
            &[("@package.moth", root_source.as_str())],
        )],
        &renamed_entry,
    );
    assert_eq!(
        renamed, expected,
        "renamed selection must fold the package const rows"
    );

    // Routed selection: the package publishes the same rows under `@forms`.
    let routed_entry = format!(
        "@{package_prefix}/forms decorate\n\
         @{package_prefix}/forms nullary\n\
         @{package_prefix}/forms with_helper\n\n{call_rows}"
    );
    let routed = render_registered_packages_html(
        &[(
            package_prefix,
            PackageOrigin::Builder,
            &[("@package.moth", routed_source.as_str())],
        )],
        &routed_entry,
    );
    assert_eq!(
        routed, expected,
        "routed selection must fold the package const rows"
    );
}

#[test]
fn registered_package_nullary_const_function_folds_its_published_body() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let output = render_registered_packages_html(
        &[(
            "builder/test/nullarypkg",
            PackageOrigin::Builder,
            &[(
                "@package.moth",
                "$export\nzero #{  -> I32:\n    return 7\n}\n",
            )],
        )],
        "@builder/test/nullarypkg zero\n\nvalue #I32 = zero()\n$runtime\n[:value=[value]]\n",
    );
    assert_eq!(
        output, "value=7",
        "a nullary package const function must publish the same provider body as a parameterised one"
    );
}

#[test]
fn two_registered_packages_publish_distinct_const_function_bodies() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    // Both packages spell their exported entry and private helper identically. Rebasing by
    // spelling alone would give both closures the same consumer paths and reuse one executable
    // for the other origin.
    let output = render_registered_packages_html(
        &[
            (
                "builder/test/leftpkg",
                PackageOrigin::Builder,
                &[(
                    "@package.moth",
                    "$export\ndecorate #{value I32  -> I32:\n    return private_offset(value)\n}\n\
                     private_offset #{value I32  -> I32:\n    return value + 10\n}\n",
                )],
            ),
            (
                "builder/test/rightpkg",
                PackageOrigin::Builder,
                &[(
                    "@package.moth",
                    "$export\ndecorate #{value I32  -> I32:\n    return private_offset(value)\n}\n\
                     private_offset #{value I32  -> I32:\n    return value * 2\n}\n",
                )],
            ),
        ],
        "@builder/test/leftpkg decorate as left_decorate\n\
         @builder/test/rightpkg decorate as right_decorate\n\n\
         left #I32 = left_decorate(2)\n\
         right #I32 = right_decorate(3)\n\n\
         $runtime\n[:left=[left] right=[right]]\n",
    );
    assert_eq!(
        output, "left=12 right=6",
        "each package origin must resolve to its own published const body and private closure"
    );
}

#[test]
fn imported_unrestricted_slots_preserve_named_parents_without_requesting_evidence() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let package = [(
        "@package.moth",
        r"Item = {}
Convertible = CASTABLE_TO_STRING
$export
keep {item Item -> Item: return item}
$export
show {item Item, value Convertible -> String: return cast value}
",
    )];
    let entry = r"@builder/test/slots keep, show
Holder = (child = (value I32))
Item = {}
local {item Item -> Item: return item}
number I32 = 3
items [I32] = [1, 2]
holder = Holder(child = (value = 5))
scalar I32 = local(keep(number))
sequence [I32] = keep(local(items))
parent Holder = local(keep(holder))
text String = show(parent, scalar)
$runtime
[:[parent.child.value]/[sequence.length()]/[text]]
";
    let frontend = successful_compilation_value(compile_registered_package_project(
        "builder/test/slots",
        &package,
        entry,
    ));
    use crate::compiler_frontend::builtins::casts::targets::{
        BuiltinCastFallibility, BuiltinCastTarget,
    };
    use crate::compiler_frontend::canonical_type_identity::{
        CanonicalCoreTraitIdentity, CanonicalTraitIdentity,
    };

    let scalar =
        CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(FixedScalar::I32));
    let mut kept = Vec::new();
    let mut shown = Vec::new();
    for sidecar in frontend.project.generated.sidecars() {
        let id = &sidecar.identity;
        match id.declaration().defining_name() {
            "keep" => {
                let [argument] = id.type_arguments() else {
                    panic!("one unrestricted slot")
                };
                assert!(id.evidence().is_empty());
                kept.push(argument);
            }
            "show" => shown.push(id),
            _ => {}
        }
    }
    let [show] = shown.as_slice() else {
        panic!("one show request")
    };
    let [
        holder @ CanonicalTypeIdentity::ModulePrivateNominal(origin),
        number,
    ] = show.type_arguments()
    else {
        panic!("ordered private parent and scalar")
    };
    let local = frontend
        .project
        .generated
        .sidecars()
        .find(|s| s.identity.declaration().defining_name() == "local")
        .expect("entry-owned key");
    assert_eq!(
        origin.module_origin(),
        local.identity.declaration().module_origin()
    );
    assert!(
        origin.defining_path().ends_with("@entry.moth/Holder"),
        "{origin:?}"
    );
    assert!(
        origin.member_route().is_empty(),
        "the named parent, not its hidden child"
    );
    assert_eq!(
        origin.category(),
        crate::compiler_frontend::semantic_identity::OriginTypeCategory::Custom
    );
    assert_eq!(number, &scalar);
    let [cast] = show.evidence() else {
        panic!("only the second slot demands a cast")
    };
    assert_eq!(cast.target_type_identity(), number);
    assert_eq!(
        cast.trait_identity(),
        &CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Castable {
            target: BuiltinCastTarget::String,
            fallibility: BuiltinCastFallibility::Infallible,
        })
    );
    assert_eq!(kept.len(), 3);
    for expected in [
        &scalar,
        holder,
        &CanonicalTypeIdentity::Collection {
            element: Box::new(scalar.clone()),
            fixed_capacity: None,
        },
    ] {
        assert!(kept.contains(&expected), "missing keep<{expected:?}>");
    }
    let invalid = entry.replace("show(parent, scalar)", "show(scalar, parent)");
    let failure = compile_registered_package_project("builder/test/slots", &package, &invalid);
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&failure);
    let reasons = reports
        .iter()
        .map(|(_, view)| (view.descriptor().code, view.reason_key()))
        .collect::<Vec<_>>();
    assert_eq!(
        reasons,
        [("MOTH-RULE-0098", Some("unavailable_conversion.missing"))]
    );
}

#[test]
fn two_registered_packages_materialise_distinct_generic_bodies() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    // The generic lane publishes two distinct declaration identities from package roots whose
    // authored function paths share a spelling. Their generated bodies must stay separate.
    let output = render_registered_packages_html(
        &[
            (
                "builder/test/genericleft",
                PackageOrigin::Builder,
                &[(
                    "@package.moth",
                    "marker #I32 = 10\n\n\
                     T = {}\n$export\nanswer {value T -> I32:\n    return marker\n}\n",
                )],
            ),
            (
                "builder/test/genericright",
                PackageOrigin::Builder,
                &[(
                    "@package.moth",
                    "marker #I32 = 2\n\n\
                     T = {}\n$export\nanswer {value T -> I32:\n    return marker\n}\n",
                )],
            ),
        ],
        "@builder/test/genericleft answer as left_answer\n\
         @builder/test/genericright answer as right_answer\n\n\
         $runtime\n[:left=[left_answer(\"x\")] right=[right_answer(\"x\")]]\n",
    );
    assert_eq!(
        output, "left=10 right=2",
        "each package generic declaration identity must materialise its own body"
    );
}

#[test]
fn private_same_named_const_sites_in_distinct_helpers_remain_distinct() {
    let output = render_registered_packages_html(
        &[(
            "builder/test/private_sites",
            PackageOrigin::Builder,
            &[
                (
                    "@package.moth",
                    "$export\n@first first_count\n$export\n@second second_count\n",
                ),
                (
                    "first.moth",
                    "settings #= (count = 1)\nfirst_count { -> I32:\n    return settings.count\n}\n",
                ),
                (
                    "second.moth",
                    "settings #= (count = 2)\nsecond_count { -> I32:\n    return settings.count\n}\n",
                ),
            ],
        )],
        "@builder/test/private_sites first_count, second_count\n$runtime\n[:[first_count()],[second_count()]]\n",
    );
    assert_eq!(output, "1,2");
}

#[test]
fn generated_generic_reconstructs_subset_of_imported_const_sites() {
    let output = render_registered_packages_html(
        &[
            (
                "builder/test/site_values",
                PackageOrigin::Builder,
                &[(
                    "@package.moth",
                    "$export\na #= (count = 1)\n$export\nb #= (count = 2)\n$export\nc #= (count = 3)\n",
                )][..],
            ),
            (
                "builder/test/site_generic",
                PackageOrigin::Builder,
                &[(
                    "@package.moth",
                    "@builder/test/site_values a, b, c\nT = {}\n$export\nsum {value T -> I32:\n    return b.count + c.count\n}\n",
                )][..],
            ),
        ],
        "@builder/test/site_generic sum\n$runtime\n[:[sum(\"x\")]]\n",
    );
    assert_eq!(output, "5");
}

#[test]
fn imported_generic_uses_its_private_free_const_helper() {
    let output = render_registered_packages_html(
        &[(
            "builder/test/private_generic_const",
            PackageOrigin::Builder,
            &[(
                "@package.moth",
                "Box = (value I32)\n\
                 shared #I32 = 6\n\
                 read_value #{box Box -> I32: return box.value + shared}\n\
                 Item = {}\n\
                 $export\n\
                 read {unused Item -> I32: return read_value(Box(shared))}\n",
            )],
        )],
        "@builder/test/private_generic_const read\n\
         read_value #{value I32 -> I32: return value}\n\
         $runtime\n\
         [:donor=[read(1)] consumer=[read_value(9)]]\n",
    );
    assert_eq!(output, "donor=12 consumer=9");
}

#[test]
fn imported_generic_uses_namespace_private_const_helper() {
    let output = render_registered_packages_html(
        &[(
            "builder/test/namespace_generic_const",
            PackageOrigin::Builder,
            &[
                (
                    "@package.moth",
                    "@helpers as util\n\
                     read_value #{value I32 -> I32: return value + 10}\n\
                     Item = {}\n\
                     $export\n\
                     read {unused Item -> I32: return util.read_value(6)}\n",
                ),
                (
                    "helpers.moth",
                    "read_value #{value I32 -> I32: return value + 1}\n",
                ),
            ],
        )],
        "@builder/test/namespace_generic_const read\n\
         $runtime\n\
         [:answer=[read(1)]]\n",
    );
    assert_eq!(output, "answer=7");
}

/// A public generic can fold a routed const import after cross-module materialisation.
#[test]
fn registered_package_generic_folds_a_routed_const_import_across_modules() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    const CONST_SOURCE: &str = "$export @forms\n\
         add_one #{value I32  -> I32:\n\
             return value + 1\n\
         }\n";
    const GENERIC_SOURCE: &str = "@builder/test/constleaf/forms add_one\n\n\
         T = {}\n\
         $export\n\
         describe {value T  -> I32:\n\
             return add_one(5)\n\
         }\n";
    let output = render_registered_packages_html(
        &[
            (
                "builder/test/constleaf",
                PackageOrigin::Builder,
                &[("@package.moth", CONST_SOURCE)][..],
            ),
            (
                "builder/test/genericconst",
                PackageOrigin::Builder,
                &[("@package.moth", GENERIC_SOURCE)][..],
            ),
        ],
        "@builder/test/genericconst describe\n\
         $runtime\n[:[describe(\"x\")]]\n",
    );
    assert_eq!(
        output, "6",
        "the instantiated package generic must receive the folded routed const value"
    );
}

#[test]
fn registered_package_const_reparse_does_not_reemit_authored_warnings() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let package_source = "$export\ndecorate #{label String  -> String:\n    value ~= \"hello\"\n    result ~= \"unset\"\n    if value {\n        case \"one\": ~result = \"one\"\n        case \"one\": ~result = \"one\"\n        else: ~result = \"other\"\n    }\n    return [:[label] [result]]\n}\n";
    let entry =
        "@builder/test/warnpkg decorate\nvalue #String = decorate(\"x\")\n$runtime\n[:[value]]\n";
    // The package root sits beside the project root, not below it. A package below the project
    // root is also discovered as a project-local support module, and that second authored copy
    // would report its own warning before the const reparse runs.
    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_root = temp.path().join("project");
    let package_root = temp.path().join("warnpkg");
    fs::create_dir_all(&project_root).expect("should create project root");
    fs::create_dir_all(&package_root).expect("should create package root");
    fs::write(
        project_root.join("@config.moth"),
        "[in project_name:docs]\n",
    )
    .expect("should write project config");
    fs::write(project_root.join("@entry.moth"), entry).expect("should write project entry");
    fs::write(package_root.join("@package.moth"), package_source)
        .expect("should write package source");
    let builder = RegisteredPackagesHtmlBuilder {
        packages: vec![("builder/test/warnpkg".to_owned(), package_root)],
    };
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let built = successful_compilation_value(
        build_project(
            &builder,
            project_root
                .to_str()
                .expect("temporary project path should be UTF-8"),
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {}),
    );
    let result = built
        .finish_output(Ok(()))
        .expect("the warning-only package build should succeed");
    let warnings = match &result {
        CompilationOutcome::Success {
            warnings: Some(warnings),
            ..
        } => warnings,
        CompilationOutcome::Success { warnings: None, .. } => {
            panic!("the authored package warning should be reported")
        }
        CompilationOutcome::Diagnosed(reports) => {
            panic!("the warning-only package import should compile: {reports:?}")
        }
    };
    let warning_sites = warnings
        .iter_severity(DiagnosticSeverity::Warning)
        .filter(|(_, view)| view.descriptor().code == "MOTH-RULE-0022")
        .map(|(report, view)| {
            let position = DiagnosticRenderContext::for_report(report)
                .site_position(view.primary_site())
                .expect("the unreachable arm warning must retain its authored site");
            (
                portable_path_text(&position.path),
                position.start.line,
                position.start.column,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        warning_sites.len(),
        1,
        "provider body reparsing must not duplicate the authored package warning: {warning_sites:?}"
    );
    assert!(
        warning_sites[0].0.ends_with("@package.moth"),
        "the warning must stay on the package source, not the consumer or a lost donor path: {:?}",
        warning_sites[0]
    );
    assert_eq!(
        warning_sites[0].1, 6,
        "the warning must retain the duplicate arm's package line"
    );
}

#[test]
fn registered_package_const_argument_mismatch_reports_an_ordinary_diagnostic() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let result = compile_registered_package_project(
        "builder/test/constpkg",
        &[(
            "@package.moth",
            "$export\ndecorate #{label String  -> String:\n    return label\n}\n",
        )],
        "@builder/test/constpkg decorate\nresult #String = decorate(1)\n$runtime\n[:[result]]\n",
    );
    let reports = match &result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { .. }) => {
            panic!("a wrong const argument type must be diagnosed, not accepted")
        }
        Err(failures) => panic!(
            "a wrong const argument must produce an ordinary diagnostic, not an infrastructure failure: {failures:?}"
        ),
    };
    let errors = reports
        .iter_severity(DiagnosticSeverity::Error)
        .collect::<Vec<_>>();
    assert!(
        errors
            .iter()
            .any(|(_, view)| view.descriptor().code == "MOTH-TYPE-0001"),
        "the wrong argument type must keep its ordinary type diagnostic: {:?}",
        errors
            .iter()
            .map(|(_, view)| view.descriptor().code)
            .collect::<Vec<_>>()
    );
    let rendered = render_compilation_result_html(&result, std::path::Path::new("."));
    assert!(
        !rendered.contains("no published provider body"),
        "a valid package const origin must never surface the missing-body internal error: {rendered}"
    );
}

/// WHAT: a registered ProjectLocal package and the project package cannot share a name.
/// WHY:  both package identities would use the same stable project-local name, so unrelated
///       declarations can collide even when no function is called or imported.
#[test]
fn project_and_project_local_package_sharing_a_name_are_rejected() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_root = temp.path().join("project");
    let package_root = temp.path().join("sharedpkg");
    fs::create_dir_all(&project_root).expect("should create project root");
    fs::create_dir_all(&package_root).expect("should create package root");
    let config_text = "[in project_name:tools]\n";
    fs::write(project_root.join("@config.moth"), config_text).expect("should write project config");
    fs::write(
        project_root.join("@package.moth"),
        "$export\ntweak #{value I32  -> I32:\n    return value + 1\n}\n",
    )
    .expect("should write project package facade");
    fs::write(project_root.join("@entry.moth"), "value = 1\n")
        .expect("should write project entry without imports");
    fs::write(
        package_root.join("@package.moth"),
        "$export\ntweak #{value I32  -> I32:\n    return value + 2\n}\n",
    )
    .expect("should write registered package facade");

    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root("tools", package_root, PackageOrigin::ProjectLocal)
        .expect("the test package root should register");
    let mut config = Config::new(project_root.clone());
    let style_directives = StyleDirectiveRegistry::built_ins();
    let build_config_inputs = BuildConfigInputSet::new();
    let services = ProjectConfigParseServices {
        style_directives: &style_directives,
        frontend_surface: &frontend_surface,
        build_config_inputs: &build_config_inputs,
    };
    let mut source_builder = Some(SourceDatabaseBuilder::new(SourceDatabase::empty()));
    let mut string_table = StringTable::new();
    let loaded = match load_project_config(
        &mut config,
        &services,
        &mut source_builder,
        &mut string_table,
    ) {
        Ok(loaded) => loaded,
        Err(_) => panic!("the real config bootstrap should parse the project name"),
    };
    assert_eq!(config.project_name, "tools");
    let setting_span = config
        .setting_span("project_name")
        .expect("the real config bootstrap must retain the authored name span");

    let mut warning_owner = BoundaryAccumulator::with_root_string_table(string_table);
    let mut project_source_files = None;
    let result = compile_project_frontend_with_inputs(
        &mut config,
        loaded.outputs.as_ref(),
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
        &mut project_source_files,
        &mut source_builder,
        Default::default(),
        &build_config_inputs,
        FrontendCompilationMode::Canonical,
    );
    let reports = match &result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { .. }) => {
            panic!("a project and package sharing a name must be rejected")
        }
        Err(failures) => panic!(
            "a project/package name clash must be an ordinary diagnostic, not an infrastructure failure: {failures:?}"
        ),
    };
    let (report, view) = reports
        .iter()
        .find(|(_, view)| {
            view.reason_key() == Some("invalid_config.project_package_prefix_collision")
        })
        .expect("the project/package name clash must use its typed config diagnostic");
    assert!(
        report
            .context()
            .try_source_record(setting_span.source())
            .is_some(),
        "the written config source must survive to the frozen report domain"
    );
    let position = DiagnosticRenderContext::for_report(report)
        .site_position(view.primary_site())
        .expect("the config name collision must retain a primary site");
    let name_value_start = config_text
        .find("tools")
        .expect("the config text contains the name value") as u32;
    assert_eq!(position.start.line, 0);
    assert_eq!(position.line, "[in project_name:tools]");
    assert_eq!(
        position.byte_range,
        name_value_start..name_value_start + "tools".len() as u32,
        "the diagnostic primary site must be the exact authored name value"
    );
    let rendered =
        crate::compiler_frontend::compiler_messages::render::terse::format_terse_diagnostic_view(
            view,
            DiagnosticRenderContext::for_report(report),
        );
    assert!(
        rendered.contains("tools"),
        "the diagnostic must name the shared project/package name: {rendered}"
    );
    assert!(
        rendered.contains("@package.moth") || rendered.contains("sharedpkg"),
        "the diagnostic must name the registered package root: {rendered}"
    );
    let full = render_compilation_result_html(&result, &project_root);
    assert!(
        !full.contains("no published provider body")
            && !full.contains("multiple declaring contexts"),
        "the clash must not surface as an internal publication failure: {full}"
    );
}

#[test]
fn registered_package_const_import_chain_folds_under_dev_and_release() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    const LEAF_SOURCE: &str = "$export\ninner #{value I32  -> I32:\n    return value * 3\n}\n";
    const MIDDLE_SOURCE: &str = "@builder/test/leafpkg inner as leaf\n\
         $export\nouter #{value I32  -> I32:\n    return leaf(value) + 2\n}\n";
    let packages = [
        (
            "builder/test/leafpkg",
            PackageOrigin::Builder,
            &[("@package.moth", LEAF_SOURCE)][..],
        ),
        (
            "builder/test/middlepkg",
            PackageOrigin::Builder,
            &[("@package.moth", MIDDLE_SOURCE)][..],
        ),
    ];
    let entry = "@builder/test/middlepkg outer\nresult #I32 = outer(4)\n$runtime\n[:[result]]\n";
    for flags in [&[][..], &[crate::compiler_frontend::Flag::Release][..]] {
        let rendered = render_registered_packages_html_with_flags(&packages, entry, flags);
        assert_eq!(
            rendered, "14",
            "a cross-package const call chain must fold the same value under {flags:?}"
        );
    }
}

#[test]
fn registered_package_const_reexport_folds_under_dev_and_release() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    const LEAF_SOURCE: &str = "$export\ninner #{value I32  -> I32:\n    return value * 3\n}\n";
    const RE_EXPORT_SOURCE: &str = "$export\n@builder/test/leafpkg inner as leaf\n";
    let packages = [
        (
            "builder/test/leafpkg",
            PackageOrigin::Builder,
            &[("@package.moth", LEAF_SOURCE)][..],
        ),
        (
            "builder/test/reexportpkg",
            PackageOrigin::Builder,
            &[("@package.moth", RE_EXPORT_SOURCE)][..],
        ),
    ];
    let entry = "@builder/test/reexportpkg leaf\nresult #I32 = leaf(4)\n$runtime\n[:[result]]\n";
    for flags in [&[][..], &[crate::compiler_frontend::Flag::Release][..]] {
        let rendered = render_registered_packages_html_with_flags(&packages, entry, flags);
        assert_eq!(
            rendered, "12",
            "a facade re-export of a registered const function must fold through both packages under {flags:?}"
        );
    }
}

#[test]
fn registered_package_const_reexport_preserves_hidden_mismatch_origins() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let packages = [
        (
            "builder/test/leafpkg",
            PackageOrigin::Builder,
            &[(
                "@package.moth",
                "$export\nleft #= (count = 1)\n$export\nright #= (count = 1)\n",
            )][..],
        ),
        (
            "builder/test/reexportpkg",
            PackageOrigin::Builder,
            &[(
                "@package.moth",
                "$export\n@builder/test/leafpkg left as first, right as second\n",
            )][..],
        ),
    ];
    let result = compile_registered_packages_project(
        &packages,
        "@builder/test/reexportpkg first, second\nvalue ~= first\n~value = second\n",
    );
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    assert!(
        reports
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, view)| view.descriptor().code == "MOTH-TYPE-0001")
    );
    let messages = terse::format_terse_compilation_result(&result);
    assert!(
        messages.iter().any(|message| message.contains("leafpkg")
            && message.contains("left")
            && message.contains("right")),
        "re-exported mismatches must retain both defining origins: {messages:?}"
    );

    let packages = [
        (
            "builder/test/leafpkg",
            PackageOrigin::Builder,
            &[(
                "@package.moth",
                "T = {}\n$export\nLeft of T = (child = (value T))\n$export\nRight of T = (child = (value T))\n",
            )][..],
        ),
        (
            "builder/test/reexportpkg",
            PackageOrigin::Builder,
            &[(
                "@package.moth",
                "$export\n@builder/test/leafpkg Left, Right\n",
            )][..],
        ),
    ];
    let result = compile_registered_packages_project(
        &packages,
        "@builder/test/reexportpkg Left, Right\nleft Left of I32 = Left(child = (value = 1))\nright Right of I32 = Right(child = (value = 1))\nvalue ~= left.child\n~value = right.child\n",
    );
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    assert!(
        reports
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, view)| view.descriptor().code == "MOTH-TYPE-0001")
    );
    let messages = terse::format_terse_compilation_result(&result);
    assert!(
        messages.iter().any(|message| message.contains("Left.child")
            && message.contains("Right.child")
            && message.contains("I32")),
        "substituted children retain their distinct canonical base routes: {messages:?}"
    );
}

// Keep this occurrence identical to the short service test's in-memory template.
const ROUTED_CONST_SITE_TEMPLATE: &str = "[@builder/test/routepkg/forms decorate(\"label\")]\n";
const ROUTED_CONST_SITE_PACKAGE: &str = r#"helper #{  -> I32:
    values ~= [1]
    view = copy values
    ~values.push(2)
    return view.length()
}

$export @forms
decorate #{label String  -> String:
    count = helper()
    return [:decorated:[label]:[count]]
}
"#;

#[test]
fn routed_registered_const_call_folds_from_nested_check_only_content() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_root = temp.path().join("project");
    let src = project_root.join("src");
    let package_root = temp.path().join("routepkg");
    fs::create_dir_all(&src).expect("should create project source root");
    fs::create_dir_all(&package_root).expect("should create package root");
    fs::write(
        project_root.join("@config.moth"),
        "[in project_name:docs]\n",
    )
    .expect("should write project config");
    fs::write(src.join("@entry.moth"), "value = 1\n")
        .expect("should write canonically reached entry");
    fs::write(
        src.join("orphan.moth"),
        "@builder/test/routepkg/forms decorate as decorate_alias\n\
         value #String = decorate_alias(\"orphan\")\n\
         body #= @intro.mtf::Content\n\
         warning_probe {:\n\
         value_for_warning ~= \"hello\"\n\
         result_for_warning ~= \"unset\"\n\
         if value_for_warning {\n\
             case \"one\": ~result_for_warning = \"one\"\n\
             case \"one\": ~result_for_warning = \"one\"\n\
             else: ~result_for_warning = \"other\"\n\
         }\n}\n",
    )
    .expect("should write check-only consumer");
    fs::write(src.join("intro.mtf"), ROUTED_CONST_SITE_TEMPLATE)
        .expect("should write routed package selection");
    fs::write(
        package_root.join("@package.moth"),
        ROUTED_CONST_SITE_PACKAGE,
    )
    .expect("should write routed package facade");

    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root(
            "builder/test/routepkg",
            package_root,
            PackageOrigin::Builder,
        )
        .expect("the test package root should register");
    let mut config = Config::new(src);
    config.project_name = "docs".to_owned();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let mut project_source_files = None;
    let mut project_source_builder = None;
    let build_config_inputs = BuildConfigInputSet::new();
    let frontend = successful_compilation_value(compile_project_frontend_with_inputs(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
        &mut project_source_files,
        &mut project_source_builder,
        Default::default(),
        &build_config_inputs,
        FrontendCompilationMode::Check,
    ));
    warning_owner.commit_successful_warnings(SuccessfulWarningBoundary::Project, None);
    let warnings = match warning_owner
        .finish_successful_warnings(frontend)
        .expect("check-only success warnings should freeze")
    {
        CompilationOutcome::Success { warnings, .. } => warnings
            .expect("the orphan's unreachable-arm warning must survive as a successful warning"),
        CompilationOutcome::Diagnosed(_) => {
            panic!("the check-only route const call must not diagnose a missing provider body")
        }
    };
    let warning_codes = warnings
        .iter()
        .map(|(_, view)| view.descriptor().code)
        .collect::<Vec<_>>();
    assert!(
        warning_codes.contains(&"MOTH-RULE-0022"),
        "Check mode must compile the orphan's warning-producing body: {warning_codes:?}"
    );
}

/// Check the production assembly before delegating to the ordinary HTML backend.
struct ConstSiteHtmlBuilder(RegisteredPackagesHtmlBuilder);

impl BackendBuilder for ConstSiteHtmlBuilder {
    type Error = std::convert::Infallible;

    fn frontend_surface(&self) -> BuilderSurface {
        self.0.frontend_surface()
    }

    fn validate_project_config(
        &self,
        config: &Config,
        strings: &mut DiagnosticStringBuilder<'_>,
    ) -> Result<(), ProjectConfigError> {
        self.0.validate_project_config(config, strings)
    }

    fn build_backend(
        &self,
        compilation: ProjectCompilation,
        config: &Config,
        build_profile: BuildProfile,
        flags: &[crate::compiler_frontend::Flag],
        context: &mut BackendBuildContext<'_>,
    ) -> Result<Project, crate::build_system::build::BackendInvocationFailure<Self::Error>> {
        let entries = compilation.entries();
        let [entry] = entries.as_slice() else {
            panic!("the const-site fixture should have one entry");
        };
        let fragments = &entry
            .module
            .metadata
            .entry
            .as_ref()
            .expect("the entry must retain its folded fragments")
            .const_top_level_fragments;
        let folded = fragments
            .iter()
            .map(
                |fragment| match fragment.value.require_text().expect("textual fragment") {
                    OwnedFoldedString::Text(text) => text.trim(),
                    other => panic!("expected a textual fragment, got {other:?}"),
                },
            )
            .collect::<Vec<_>>();
        assert_eq!(
            folded,
            [
                "fragment=decorated:fragment:1",
                "routed=<p>decorated:label:1</p>"
            ],
            "both sites must be folded before {flags:?} backend lowering"
        );
        assert!(
            entry.linked_modules.is_empty()
                && entry
                    .reachability
                    .reachable_cross_module_functions
                    .is_empty()
                && entry
                    .reachability
                    .reachable_module_private_functions
                    .is_empty()
                && entry.reachability.reachable_generated_functions.is_empty()
                && entry
                    .module
                    .link_facts
                    .functions
                    .local_call_edges()
                    .next()
                    .is_none(),
            "the const-only package calls must not become {flags:?} runtime links"
        );
        self.0
            .build_backend(compilation, config, build_profile, flags, context)
    }
}

fn build_const_site_project(
    root: &Path,
    package_root: &Path,
    flags: &[crate::compiler_frontend::Flag],
) -> CompilationResult<BuildResult> {
    let builder = ConstSiteHtmlBuilder(RegisteredPackagesHtmlBuilder {
        packages: vec![(
            "builder/test/routepkg".to_owned(),
            package_root.to_path_buf(),
        )],
    });
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    build_project(
        &builder,
        root.to_str()
            .expect("temporary project path should be UTF-8"),
        flags,
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {})
}

#[test]
fn registered_const_fragment_and_routed_template_fold_or_diagnose_in_both_profiles() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let valid = write_project_fixture(&[
        (
            "src/@entry.moth",
            "@builder/test/routepkg/forms decorate\n\
             body #= @intro.mtf::Content\n\
             [:fragment=[decorate(\"fragment\")]]\n\
             [:routed=[body]]\n",
        ),
        ("src/intro.mtf", ROUTED_CONST_SITE_TEMPLATE),
    ]);
    // Both consumers keep their source syntax; only the provider-private acquisition changes
    // from an independent copy to an alias invalidated by the subsequent write.
    let stale_package = ROUTED_CONST_SITE_PACKAGE.replace("copy values", "values");
    let [valid_package, stale_package] =
        [ROUTED_CONST_SITE_PACKAGE, &stale_package].map(|source| {
            let package = tempfile::tempdir().expect("should create a separate package root");
            fs::write(package.path().join("@package.moth"), source)
                .expect("should write the package facade");
            package
        });
    let donor = stale_package
        .path()
        .join("@package.moth")
        .canonicalize()
        .unwrap();
    let stale_fragment = write_project_fixture(&[(
        "src/@entry.moth",
        "@builder/test/routepkg/forms decorate\n[:fragment=[decorate(\"fragment\")]]\n",
    )]);
    let stale_template = write_project_fixture(&[
        (
            "src/@entry.moth",
            "body #= @intro.mtf::Content\n[:routed=[body]]\n",
        ),
        ("src/intro.mtf", ROUTED_CONST_SITE_TEMPLATE),
    ]);

    for flags in [&[][..], &[crate::compiler_frontend::Flag::Release][..]] {
        let built = successful_compilation_value(build_const_site_project(
            valid.path(),
            valid_package.path(),
            flags,
        ));
        let entry_page = built
            .project
            .entry_pages
            .first()
            .expect("the const-only build must have an entry page");
        let html = built
            .project
            .output_files
            .iter()
            .filter(|file| file.relative_output_path() == entry_page)
            .find_map(|file| match file.file_kind() {
                FileKind::Html(text) => Some(text),
                _ => None,
            })
            .expect("the const-only entry must emit an HTML page");
        assert_eq!(html.matches("fragment=decorated:fragment:1").count(), 1);
        assert_eq!(html.matches("routed=<p>decorated:label:1</p>").count(), 1);

        for (fixture, consumer) in [
            (&stale_fragment, ("src/@entry.moth", 1, 12, 20)),
            (&stale_template, ("src/intro.mtf", 0, 30, 38)),
        ] {
            let root = fixture
                .path()
                .canonicalize()
                .expect("canonical fixture root");
            let result = build_const_site_project(&root, stale_package.path(), flags);
            let reports = match result {
                Ok(CompilationOutcome::Diagnosed(reports)) => reports,
                Ok(CompilationOutcome::Success { .. }) => panic!("stale package call folded"),
                Err(failures) => panic!("stale package call failed infrastructure: {failures:?}"),
            };
            let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
            let (report, view) = errors.next().expect("the stale const call must diagnose");
            assert_eq!(view.descriptor().code, "MOTH-BORROW-0010");
            assert_eq!(
                view.reason_key(),
                Some("invalid_const_access.invalidated_reference")
            );
            assert!(errors.next().is_none(), "expected only the stale access");

            let context = DiagnosticRenderContext::for_report(report);
            let site = |site| {
                let position = context
                    .site_position(site)
                    .expect("authored diagnostic site");
                let path = position.host_path.expect("retained canonical file");
                assert_eq!(position.start.line, position.end.line);
                (
                    path,
                    position.start.line,
                    position.start.column,
                    position.end.column,
                )
            };
            let donor = donor.as_path();
            assert_eq!(site(view.primary_site()), (donor, 4, 11, 15));
            let labels = view
                .durable_labels()
                .map(|label| {
                    let kind = match label.message {
                        DurableLabelMessage::ConstReferenceAcquired => "acquisition",
                        DurableLabelMessage::ConstInvalidatingWrite => "write",
                        DurableLabelMessage::ConstCallSite => "call",
                        other => panic!("unexpected stale-access label: {other:?}"),
                    };
                    assert!(label.spanned);
                    (kind, site(label.site))
                })
                .collect::<Vec<_>>();
            let (file, line, start, end) = consumer;
            let consumer_path = root.join(file);
            assert_eq!(
                labels,
                [
                    ("acquisition", (donor, 2, 9, 10)),
                    ("write", (donor, 3, 12, 16)),
                    ("call", (donor, 9, 12, 18)),
                    ("call", (consumer_path.as_path(), line, start, end)),
                ],
                "stale access must keep its donor and consumer sites under {flags:?}"
            );
        }
    }
}

#[test]
fn single_file_const_functions_fold_local_and_registered_package_bodies() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("should create temp dir");
    let entry = temp.path().join("main.moth");
    let package_root = temp.path().join("singleconst");
    fs::create_dir_all(&package_root).expect("should create package root");
    fs::write(
        package_root.join("@package.moth"),
        "$export\nscale #{value I32  -> I32:\n    return value * 7\n}\n",
    )
    .expect("should write package const function");
    fs::write(
        &entry,
        "@builder/test/singleconst scale as package_scale\n\
         local_scale #{value I32  -> I32:\n\
             return value * 2\n\
         }\n\
         local_result #I32 = local_scale(21)\n\
         package_result #I32 = package_scale(6)\n\
         result #I32 = local_result + package_result\n\
         [: [result] ]\n",
    )
    .expect("should write single-file entry");
    let mut config = Config::new(entry);
    config.project_name = "docs".to_owned();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root(
            "builder/test/singleconst",
            package_root,
            PackageOrigin::Builder,
        )
        .expect("the single-file package root should register");
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let frontend = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));
    assert_eq!(
        entry_folded_output(&frontend).trim(),
        "84",
        "a single file must fold both its local const function and a registered package const function"
    );
}

#[test]
fn registered_package_const_chain_mounts_only_selected_closure_paths() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_root = temp.path().join("project");
    let src = project_root.join("src");
    fs::create_dir_all(&src).expect("should create project source root");
    fs::write(
        project_root.join("@config.moth"),
        "[in project_name:docs]\n",
    )
    .expect("should write project config");
    fs::write(
        src.join("@entry.moth"),
        "@builder/test/chain4 next as chain\nvalue #I32 = chain(0)\n$runtime\n[:[value]]\n",
    )
    .expect("should write project entry");

    const CHAIN_DEPTH: usize = 5;
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    for index in 0..CHAIN_DEPTH {
        let prefix = format!("builder/test/chain{index}");
        let package_root = temp.path().join(format!("chain{index}"));
        fs::create_dir_all(&package_root).expect("should create package root");
        let source = if index == 0 {
            "$export\nnext #{value I32  -> I32:\n    return value + 10\n}\n".to_owned()
        } else {
            format!(
                "@builder/test/chain{} next as previous\n\
                 $export\nnext #{{value I32  -> I32:\n    return previous(value) + 1\n}}\n",
                index - 1
            )
        };
        fs::write(package_root.join("@package.moth"), source).expect("should write package source");
        frontend_surface
            .source_packages
            .register_filesystem_root(&prefix, package_root, PackageOrigin::Builder)
            .expect("package root should register");
    }

    let mut config = Config::new(src);
    config.project_name = "docs".to_owned();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let frontend = successful_compilation_value(compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    ));
    let path_rows = frontend.total_module_path_node_rows();
    assert!(
        path_rows < 900,
        "a {CHAIN_DEPTH}-package const chain retained {path_rows} path rows; each import must mount only the selected closure"
    );
}

#[test]
fn registered_package_const_assertion_keeps_the_package_source_site() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let result = compile_registered_package_project(
        "builder/test/assertpkg",
        &[(
            "@package.moth",
            "$export\nfail #{value I32  -> I32:\n    assert(value > 0, \"package assertion\")\n    return value\n}\n",
        )],
        "@builder/test/assertpkg fail\nvalue #I32 = fail(0)\n$runtime\n[:[value]]\n",
    );
    let reports = match &result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { .. }) => {
            panic!("a failing package assertion must be diagnosed")
        }
        Err(failures) => {
            panic!("a package assertion failure must remain an ordinary diagnostic: {failures:?}")
        }
    };
    let (report, view) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| view.descriptor().code == "MOTH-RULE-0053")
        .expect("the assertion failure must keep its compile-time evaluation diagnostic");
    let context = DiagnosticRenderContext::for_report(report);
    let primary = context
        .site_position(view.primary_site())
        .expect("the failing assertion must retain its authored package site");
    assert!(
        portable_path_text(&primary.path).ends_with("@package.moth"),
        "the failing operation must resolve in the package source: {:?}",
        portable_path_text(&primary.path)
    );
    assert_eq!(
        (primary.start.line, primary.start.column),
        (2, 11),
        "the failing operation must point at the authored assert condition"
    );
    let call_site = view
        .durable_labels()
        .find(|label| matches!(label.message, DurableLabelMessage::ConstCallSite))
        .expect("the consumer call site must remain a call-chain label");
    let call_site = context
        .site_position(call_site.site)
        .expect("the consumer call site must resolve in the consumer source");
    assert!(
        portable_path_text(&call_site.path).ends_with("@entry.moth"),
        "the call-chain site must resolve in the consumer source: {:?}",
        portable_path_text(&call_site.path)
    );
}

#[test]
fn nested_registered_package_const_failure_keeps_each_call_site_owner() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let result = compile_registered_package_project(
        "builder/test/nestedpkg",
        &[(
            "@package.moth",
            "$export\nouter #{value I32  -> I32:\n    return helper(value)\n}\nhelper #{value I32  -> I32:\n    assert(value > 0, \"nested package assertion\")\n    return value\n}\n",
        )],
        "@builder/test/nestedpkg outer\nresult #I32 = outer(0)\n$runtime\n[:[result]]\n",
    );
    let reports = match &result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { .. }) => {
            panic!("a failing package assertion must be diagnosed")
        }
        Err(failures) => {
            panic!("a package assertion failure must remain an ordinary diagnostic: {failures:?}")
        }
    };
    let (report, view) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| view.descriptor().code == "MOTH-RULE-0053")
        .expect("the assertion failure must keep its compile-time evaluation diagnostic");
    let context = DiagnosticRenderContext::for_report(report);
    let primary = context
        .site_position(view.primary_site())
        .expect("the failing helper assertion must retain its package site");
    assert!(
        portable_path_text(&primary.path).ends_with("@package.moth"),
        "the failing operation must resolve in the package source: {:?}",
        portable_path_text(&primary.path)
    );
    assert_eq!(
        (primary.start.line, primary.start.column),
        (5, 11),
        "the failing operation must point at the authored helper assert condition"
    );

    let call_sites = view
        .durable_labels()
        .filter(|label| matches!(label.message, DurableLabelMessage::ConstCallSite))
        .map(|label| {
            context
                .site_position(label.site)
                .expect("every const call-site label must resolve in its own source domain")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        call_sites.len(),
        2,
        "the exported call and the private helper call must both keep a call-site label"
    );
    assert!(
        call_sites.iter().any(|site| {
            portable_path_text(&site.path).ends_with("@entry.moth")
                && site.line.contains("result #I32 = outer(0)")
        }),
        "the project call site must stay consumer-local: {call_sites:?}"
    );
    assert!(
        call_sites.iter().any(|site| {
            portable_path_text(&site.path).ends_with("@package.moth")
                && site.line.contains("return helper(value)")
        }),
        "the intermediate package call site must resolve in the package source: {call_sites:?}"
    );
}

#[test]
fn registered_package_const_work_limit_keeps_the_package_primary_and_project_call_site() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_root = temp.path().join("project");
    let src = project_root.join("src");
    let package_root = temp.path().join("spin");
    fs::create_dir_all(&src).expect("should create project source root");
    fs::create_dir_all(&package_root).expect("should create package root");
    fs::write(
        project_root.join("@config.moth"),
        "[in project_name:docs]\n[in const_work_limit, 100]\n",
    )
    .expect("should write project config");
    fs::write(
        src.join("@entry.moth"),
        "@builder/test/spinpkg spin\nresult #I32 = spin()\n$runtime\n[:[result]]\n",
    )
    .expect("should write project entry");
    fs::write(
        package_root.join("@package.moth"),
        "$export\nspin #{  -> I32:\n    loop true {\n    }\n    return 0\n}\n",
    )
    .expect("should write spinning package");

    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root("builder/test/spinpkg", package_root, PackageOrigin::Builder)
        .expect("package root should register");
    let mut config = Config::new(src);
    config.project_name = "docs".to_owned();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let result = compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    );
    let reports = match &result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { .. }) => {
            panic!("a spinning package const function must exhaust the work limit")
        }
        Err(failures) => {
            panic!("a work-limit refusal must remain an ordinary diagnostic: {failures:?}")
        }
    };
    let (report, view) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| view.descriptor().code == "MOTH-RULE-0053")
        .expect("the work-limit refusal must keep its compile-time evaluation diagnostic");
    let context = DiagnosticRenderContext::for_report(report);
    let primary = context
        .site_position(view.primary_site())
        .expect("the work-limit refusal must retain its package loop site");
    assert!(
        portable_path_text(&primary.path).ends_with("@package.moth"),
        "the refusal must resolve in the package source: {:?}",
        portable_path_text(&primary.path)
    );
    assert!(
        primary.line.contains("loop true"),
        "the refusal must point at the package loop: {primary:?}"
    );
    let call_site = view
        .durable_labels()
        .find(|label| matches!(label.message, DurableLabelMessage::ConstCallSite))
        .and_then(|label| context.site_position(label.site))
        .expect("the project call site must remain a resolvable call-chain label");
    assert!(
        portable_path_text(&call_site.path).ends_with("@entry.moth")
            && call_site.line.contains("result #I32 = spin()"),
        "the project call site must stay consumer-local: {call_site:?}"
    );
}

#[test]
fn imported_const_body_local_calls_share_the_consumer_work_limit() {
    use crate::compiler_frontend::module_compilation::{
        ConstExecutionLimits, DEFAULT_CONST_EXECUTION_MEMORY_LIMIT_BYTES,
    };

    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    const WORK_LIMIT: usize = 418;
    let temp = tempfile::tempdir().expect("should create temp dir");
    let src = temp.path().join("src");
    fs::create_dir_all(&src).expect("should create project source root");

    let mut surface = BuilderSurface::with_mandatory_core();
    let mut entry = String::new();
    for index in 0..9 {
        let package_name = format!("burn{index}");
        let package_root = temp.path().join(&package_name);
        fs::create_dir_all(&package_root).expect("should create package root");
        fs::write(
            package_root.join("@package.moth"),
            format!(
                "$export\n\
                 value{index} #{{ -> I32:\n\
                     local #I32 = burn()\n\
                     return local\n\
                 }}\n\
                 burn #{{ -> I32:\n\
                     total ~= 0\n\
                     loop 0 to 100 |item| {{\n\
                         ~total += item\n\
                     }}\n\
                     return total\n\
                 }}\n"
            ),
        )
        .expect("should write package source");
        surface
            .source_packages
            .register_filesystem_root(
                format!("builder/test/{package_name}"),
                package_root,
                PackageOrigin::Builder,
            )
            .expect("package root should register");
        entry.push_str(&format!("@builder/test/{package_name} value{index}\n"));
    }
    entry.push_str("$runtime\n[:ready]\n");
    fs::write(src.join("@entry.moth"), entry).expect("should write project entry");

    let mut config = Config::new(src);
    config.project_name = "docs".to_owned();
    config.const_execution_limits = ConstExecutionLimits::from_configured(
        WORK_LIMIT,
        DEFAULT_CONST_EXECUTION_MEMORY_LIMIT_BYTES,
    );
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let result = compile_project_frontend(
        &mut config,
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut surface,
        &mut warning_owner,
    );
    let reports = match &result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { .. }) => {
            panic!("replayed provider bodies must share the consumer's aggregate work limit")
        }
        Err(failures) => panic!("replay work exhaustion must be diagnosed: {failures:?}"),
    };
    let (report, view) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| view.descriptor().code == "MOTH-RULE-0053")
        .expect("the replay must report a compile-time evaluation refusal");
    let facts = view
        .family_view::<CompileTimeEvaluationErrorView>()
        .expect("the refusal must retain typed budget facts");
    assert_eq!(
        facts.reason,
        CompileTimeEvaluationErrorReason::ConstWorkLimitExceeded
    );
    assert_eq!(
        facts.limit,
        Some(config.const_execution_limits.max_total_steps)
    );
    let primary = DiagnosticRenderContext::for_report(report)
        .site_position(view.primary_site())
        .expect("the refusal must retain its consumer import site");
    assert!(
        portable_path_text(&primary.path).ends_with("@entry.moth")
            && primary.line.contains("@builder/test/burn"),
        "the work refusal must point to the requesting import: {primary:?}"
    );
}

#[test]
fn generated_sidecars_share_the_requester_aggregate_const_work_limit() {
    use crate::compiler_frontend::module_compilation::{
        ConstExecutionLimits, DEFAULT_CONST_EXECUTION_MEMORY_LIMIT_BYTES,
    };

    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    // Nine instances each stay under the per-attempt ceiling; together they exceed eight
    // attempts' worth, which is the documented module aggregate allowance.
    const WORK_LIMIT: usize = 418;
    const BURN_ITERATIONS: usize = 100;
    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_root = temp.path().join("project");
    let src = project_root.join("src");
    let const_root = temp.path().join("constburn");
    let generic_root = temp.path().join("genericburn");
    fs::create_dir_all(&src).expect("should create project source root");
    fs::create_dir_all(&const_root).expect("should create const package root");
    fs::create_dir_all(&generic_root).expect("should create generic package root");
    fs::write(
        project_root.join("@config.moth"),
        format!("[in project_name:docs]\n[in const_work_limit, {WORK_LIMIT}]\n"),
    )
    .expect("should write project config");
    let type_names = ["A", "B", "C", "D", "E", "F", "G", "H", "I"];
    let mut entry = String::from("@builder/test/genericburn describe\n\n");
    for name in type_names {
        entry.push_str(&format!("{name} = (value I32)\n"));
    }
    entry.push_str("\n$runtime\n[:");
    for (index, name) in type_names.iter().enumerate() {
        entry.push_str(&format!("[describe({name}({index}))]"));
    }
    entry.push_str("]\n");
    fs::write(src.join("@entry.moth"), entry).expect("should write project entry");
    fs::write(
        const_root.join("@package.moth"),
        format!(
            "$export @forms\n\
             burn #{{value I32  -> I32:\n\
                 total ~= 0\n\
                 loop 0 to {BURN_ITERATIONS} |index| {{\n\
                     ~total += index\n\
                 }}\n\
                 return total + value\n\
             }}\n"
        ),
    )
    .expect("should write const package");
    fs::write(
        generic_root.join("@package.moth"),
        "@builder/test/constburn/forms burn\n\n\
         T = {}\n\
         $export\n\
         describe {value T  -> I32:\n\
             return burn(1)\n\
         }\n",
    )
    .expect("should write generic package");

    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root("builder/test/constburn", const_root, PackageOrigin::Builder)
        .expect("const package root should register");
    frontend_surface
        .source_packages
        .register_filesystem_root(
            "builder/test/genericburn",
            generic_root,
            PackageOrigin::Builder,
        )
        .expect("generic package root should register");
    let mut config = Config::new(src);
    config.project_name = "docs".to_owned();
    // This harness supplies `Config` directly instead of loading `@config.moth`, so the typed
    // limits must enter the same field the config validator would populate.
    config.const_execution_limits = ConstExecutionLimits::from_configured(
        WORK_LIMIT,
        DEFAULT_CONST_EXECUTION_MEMORY_LIMIT_BYTES,
    );
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let result = compile_project_frontend(
        &mut config,
        None,
        &style_directives,
        &mut frontend_surface,
        &mut warning_owner,
    );
    let reports = match &result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { .. }) => {
            panic!("nine generated sidecars must not each reset the aggregate const-work meter")
        }
        Err(failures) => {
            panic!("an aggregate work refusal must remain an ordinary diagnostic: {failures:?}")
        }
    };
    let (report, view) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| view.descriptor().code == "MOTH-RULE-0053")
        .expect("the shared aggregate must refuse a later sidecar's const work");
    let facts = view
        .family_view::<CompileTimeEvaluationErrorView>()
        .expect("the aggregate refusal must keep typed budget facts");
    assert_eq!(
        facts.reason,
        CompileTimeEvaluationErrorReason::ConstWorkLimitExceeded
    );
    assert_eq!(
        facts.limit,
        Some(config.const_execution_limits.max_total_steps),
        "the refusal must charge the module aggregate, so every earlier attempt fit its own limit"
    );
    let context = DiagnosticRenderContext::for_report(report);
    let primary = context
        .site_position(view.primary_site())
        .expect("the aggregate refusal must retain the requesting call site");
    assert!(
        portable_path_text(&primary.path).ends_with("@entry.moth"),
        "the refusal must resolve at the instantiation that crossed the aggregate: {:?}",
        portable_path_text(&primary.path)
    );
    assert!(
        primary.line.contains("describe(I(8))"),
        "the refusal must name the ninth instantiation: {primary:?}"
    );
}

#[cfg(feature = "boracle")]
#[test]
fn boracle_single_file_reports_package_const_failure_through_its_donor_identity() {
    let _test_guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_root = temp.path().join("project");
    let src = project_root.join("src");
    let package_root = temp.path().join("boraclepkg");
    fs::create_dir_all(&src).expect("should create project source root");
    fs::create_dir_all(&package_root).expect("should create package root");
    fs::write(
        project_root.join("@config.moth"),
        "[in project_name:docs]\n",
    )
    .expect("should write project config");
    fs::write(
        src.join("@entry.moth"),
        "@builder/test/boraclepkg fail\nresult #I32 = fail(0)\n",
    )
    .expect("should write project entry");
    fs::write(
        package_root.join("@package.moth"),
        "$export\nfail #{value I32  -> I32:\n    assert(value > 0, \"boracle package assertion\")\n    return value\n}\n",
    )
    .expect("should write package source");

    let config = Config::new(src.join("@entry.moth"));
    let mut string_table = StringTable::new();
    let mut frontend_surface = BuilderSurface::with_mandatory_core();
    frontend_surface
        .source_packages
        .register_filesystem_root(
            "builder/test/boraclepkg",
            package_root,
            PackageOrigin::Builder,
        )
        .expect("package root should register");
    let result = crate::build_system::create_project_modules::compile_single_file_boracle(
        &config,
        &StyleDirectiveRegistry::built_ins(),
        &mut frontend_surface,
        &mut string_table,
    );
    let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
    let (report, view) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| view.descriptor().code == "MOTH-RULE-0053")
        .expect("the package assertion must keep its compile-time evaluation diagnostic");
    let context = DiagnosticRenderContext::for_report(report);
    let primary = context
        .site_position(view.primary_site())
        .expect("Boracle must retain the package assertion site through its donor identity");
    assert!(
        portable_path_text(&primary.path).ends_with("@package.moth"),
        "the failing operation must resolve in the package source: {:?}",
        portable_path_text(&primary.path)
    );
    assert!(
        primary.line.contains("assert(value > 0"),
        "the failing operation must point at the authored package assertion: {primary:?}"
    );
    let call_site = view
        .durable_labels()
        .find(|label| matches!(label.message, DurableLabelMessage::ConstCallSite))
        .and_then(|label| context.site_position(label.site))
        .expect("the project call site must remain a resolvable call-chain label");
    assert!(
        portable_path_text(&call_site.path).ends_with("@entry.moth")
            && call_site.line.contains("result #I32 = fail(0)"),
        "the project call site must stay consumer-local: {call_site:?}"
    );
}
