//! Tests for the core build orchestration and output writer APIs.
// NOTE: temp file creation processes have to be explicitly dropped
// Or these tests will fail on Windows due to attempts to delete non-empty temp directories while files are still open.

use super::*;
use crate::build_system::BuildProfile;
use crate::build_system::build::{
    BuildResult, DeferredResourceOutput, FileKind, OutputFile, Project, PublishedBuildOutput,
    WrittenBuildOutputs, build_project, publish_build_outputs,
};
use crate::build_system::create_project_modules::resource_inputs::ResourceContentState;
#[cfg(unix)]
use crate::build_system::output::ValidatedOutputPlan;
use crate::build_system::output::manifest::BUILD_MANIFEST_FILENAME;
use crate::build_system::output::{
    BuilderIdentity, OutputDestinationOutcome, OutputOwner, OutputPlan, OutputWriteOutcome,
};
use crate::builder_surface::PackageOrigin;
use crate::compiler_frontend::Flag;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    InvalidConfigCode, InvalidConfigView, ProjectContextEscapeView, decode_invalid_config,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::render::terse;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticCategory, DiagnosticSeverity, InvalidConfigReason,
};
use crate::compiler_frontend::semantic_identity::{ExactPackageBuild, StablePackageIdentity};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, FrozenIdentityHandle, LocalSpan, SourceDatabase, SourceSpan,
};
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::compiler_tests::test_diagnostics::assert_output_rejection;
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use crate::projects::settings::Config;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn rendered_error_messages<T>(messages: &CompilationResult<T>) -> Vec<String> {
    diagnosed_reports(messages)
        .iter_severity(DiagnosticSeverity::Error)
        .map(|(report, view)| {
            terse::format_terse_diagnostic_view(view, DiagnosticRenderContext::for_report(report))
        })
        .collect()
}

fn assert_has_config_error<T>(messages: &CompilationResult<T>) {
    assert!(
        diagnosed_reports(messages)
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, view)| view.category() == DiagnosticCategory::Config),
        "expected config-classified diagnostic"
    );
}

/// Asserts one exact invalid-config code reached the build boundary.
///
/// WHY: these cases compile a real `@config.moth` and propagate its diagnostics through
///      `build_project`, so the build boundary keeps its own rejection coverage.
fn assert_has_invalid_config_code<T>(messages: &CompilationResult<T>, expected: InvalidConfigCode) {
    assert!(
        diagnosed_reports(messages)
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, view)| view
                .family_view::<InvalidConfigView>()
                .is_some_and(|facts| facts.reason == expected)),
        "expected invalid-config code {expected:?}, got: {:?}",
        rendered_error_messages(messages)
    );
}

/// Asserts the shared no-entry diagnostic names the source root the frontend compiled.
///
/// The typed reason and its root payload are the contract, so a backend that re-resolves the
/// command spelling cannot pass by reporting the same code with a different tree.
fn assert_no_entry_diagnostic<T>(result: CompilationResult<T>, expected_root: &Path) {
    let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
        panic!("the build should report the user no-entry diagnostic");
    };
    assert_eq!(
        reports.counts().errors,
        1,
        "exactly one no-entry diagnostic"
    );
    let (report, diagnostic) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("the no-entry diagnostic should be an error");
    assert_eq!(diagnostic.descriptor().code, "MOTH-CONFIG-0001");
    let facts = diagnostic
        .family_view::<InvalidConfigView>()
        .expect("the no-entry diagnostic carries invalid-config facts");
    let (key, reason) =
        decode_invalid_config(&facts, diagnostic.string_ids()).expect("the no-entry facts decode");
    assert!(
        key.is_none(),
        "a missing entry is a project-structure fact, not an authored config key"
    );
    let InvalidConfigReason::NoRootModuleEntries { entry_root } = reason else {
        panic!("expected the no-entry config reason, got {reason:?}");
    };
    let context = DiagnosticRenderContext::for_report(report);
    assert_eq!(
        context.string_table.resolve(entry_root),
        portable_path_text(expected_root),
        "the diagnostic must name the source root the frontend compiled"
    );
}

fn prepared_warning_accumulator(
    diagnostic: DiagnosticDraft,
    root_string_table: crate::compiler_frontend::symbols::string_interning::StringTable,
    source_database: Arc<SourceDatabase>,
    domain: StablePackageIdentity,
    project_source_database: Arc<SourceDatabase>,
) -> BoundaryAccumulator {
    let batch = PreparedDiagnosticBatch::capture_from_root_string_table(
        DiagnosticBag::from(diagnostic),
        &root_string_table,
        None,
        || None,
    )
    .expect("fixture warning should capture in the build root string domain");
    let donor_batch = PreparedDiagnosticBatch::capture_from_root_string_table(
        DiagnosticBag::new(),
        &root_string_table,
        None,
        || None,
    )
    .expect("empty donor batch should capture in the build root string domain");
    let mut accumulator = BoundaryAccumulator::with_root_string_table(root_string_table);
    accumulator.append_prepared(batch, None);
    accumulator.append_prepared(donor_batch, Some((source_database, Some(domain))));
    accumulator.set_project_source_database(project_source_database);
    accumulator
}
fn successful_warning_compilation(warning_owner: BoundaryAccumulator) -> CompilationResult<()> {
    warning_owner
        .finish(InstallMode::Frozen)
        .map(|warnings| CompilationOutcome::Success {
            value: (),
            warnings: Some(warnings),
        })
}

#[test]
fn build_project_returns_staged_result_before_writing_files() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let entry_file = root.join("main.moth");
    fs::write(&entry_file, "value = 1\n").expect("should write source file");

    let builder = HtmlProjectBuilder::new();
    let result = build_project(
        &builder,
        entry_file
            .to_str()
            .expect("temp file path should be valid UTF-8 for this test"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});
    let Ok(CompilationOutcome::Success {
        value: result,
        warnings,
    }) = result
    else {
        panic!("clean build should succeed without diagnostics");
    };

    assert!(!result.project.output_files.is_empty());
    assert_path_missing(&root.join("index.html"));
    assert!(
        warnings.is_none(),
        "the core build boundary should leave warning publication to its command owner"
    );
    assert!(
        result.source_database.is_some(),
        "the output owner needs source context until its final diagnostic boundary"
    );
    let Ok(CompilationOutcome::Success {
        value: final_result,
        warnings: final_warnings,
    }) = result.finish_output(Ok(()))
    else {
        panic!("clean output finalization should succeed without diagnostics");
    };
    assert!(final_result.source_database.is_none());
    assert!(final_warnings.is_none());
}
#[test]
fn build_output_owner_preserves_frontend_warnings_in_success_outcome() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let entry_file = root.join("main.moth");
    fs::write(
        &entry_file,
        "value ~= \"hello\"\nresult ~= \"unset\"\n\nif value {\n    case \"one\": ~result = \"one\"\n    case \"one\": ~result = \"one\"\n    else: ~result = \"other\"\n}\n",
    )
    .expect("should write source with a frontend warning");

    let builder = HtmlProjectBuilder::new();
    let result = build_project(
        &builder,
        entry_file
            .to_str()
            .expect("temp file path should be valid UTF-8 for this test"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});
    let Ok(CompilationOutcome::Success {
        value: build_result,
        warnings: None,
    }) = result
    else {
        panic!("core build should stage frontend warnings without freezing them");
    };
    let Ok(CompilationOutcome::Success {
        value: build_result,
        warnings: Some(warnings),
    }) = build_result.finish_output(Ok(()))
    else {
        panic!("output owner should freeze the successful frontend warning");
    };

    assert_eq!(warnings.counts().warnings, 1);
    assert!(build_result.source_database.is_none());
    let warning_codes = warnings
        .iter_severity(DiagnosticSeverity::Warning)
        .map(|(_, view)| view.descriptor().code.to_owned())
        .collect::<Vec<_>>();
    assert_eq!(warning_codes, vec!["MOTH-RULE-0022".to_owned()]);
}

#[test]
fn html_build_reports_no_entry_for_an_empty_project_directory() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    fs::write(root.join("@config.moth"), "[in project_name:empty]\n")
        .expect("should write project config");
    let expected_root = fs::canonicalize(&root).expect("project root should resolve");

    let builder = HtmlProjectBuilder::new();
    let result = build_project(
        &builder,
        root.to_str()
            .expect("temp directory path should be valid UTF-8 for this test"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});

    assert_no_entry_diagnostic(result, &expected_root);
}

#[cfg(unix)]
#[test]
fn html_build_no_entry_diagnostic_names_a_symlinked_facade_target_root() {
    use std::os::unix::fs::symlink;

    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let selected_dir = _temp.path().join("selected");
    let target_dir = _temp.path().join("target");
    fs::create_dir_all(&selected_dir).expect("should create selected directory");
    fs::create_dir_all(&target_dir).expect("should create target directory");
    fs::write(
        target_dir.join("@package.moth"),
        "$export\nlabel #= \"facade\"\n",
    )
    .expect("should write package facade");
    let selected = selected_dir.join("@package.moth");
    symlink(target_dir.join("@package.moth"), &selected).expect("should create facade symlink");
    let expected_root = fs::canonicalize(&target_dir).expect("symlink target should resolve");

    let builder = HtmlProjectBuilder::new();
    let result = build_project(
        &builder,
        selected
            .to_str()
            .expect("temp file path should be valid UTF-8 for this test"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});

    assert_no_entry_diagnostic(result, &expected_root);
}

#[test]
fn successful_compilation_warning_resolves_generated_donor_source_context() {
    let project_temp = tempfile::tempdir().expect("should create project temp dir");
    let package_temp = tempfile::tempdir().expect("should create package temp dir");
    let project_root = project_temp.path().join("src");
    let package_root = package_temp.path().join("src");
    fs::create_dir_all(&project_root).expect("should create project source root");
    fs::create_dir_all(&package_root).expect("should create package source root");

    let project_path = project_root.join("@mod.moth");
    let package_path = package_root.join("@mod.moth");
    let project_text = "project_snapshot = 1\n";
    let package_text = "package_snapshot = 1\n";
    fs::write(&project_path, project_text).expect("should write project source");
    fs::write(&package_path, package_text).expect("should write package source");

    let mut string_table = StringTable::new();
    let mut project_database = SourceDatabase::build(
        std::iter::once(project_path.as_path()),
        &project_root,
        None,
        &mut string_table,
    )
    .expect("project source identity should build");
    let project_source_id = project_database
        .get_by_canonical_path(&project_path)
        .expect("project source should be registered")
        .id;
    project_database
        .retain_text(project_source_id, project_text.to_owned())
        .expect("project snapshot should be retained");

    let mut package_database = SourceDatabase::build(
        std::iter::once(package_path.as_path()),
        &package_root,
        None,
        &mut string_table,
    )
    .expect("package source identity should build");
    let package_source_id = package_database
        .get_by_canonical_path(&package_path)
        .expect("package source should be registered")
        .id;
    package_database
        .retain_text(package_source_id, package_text.to_owned())
        .expect("package snapshot should be retained");
    assert_eq!(
        project_source_id, package_source_id,
        "independent source databases should have colliding SourceId values"
    );

    let package_identity = StablePackageIdentity::source_package(PackageOrigin::Builder, "pkg");
    let package_database = Arc::new(package_database);
    let project_database = Arc::new(project_database);
    let mut span_builder = ExtendedSpanBuilder::new();
    let local_span =
        LocalSpan::exact(0, 1, &mut span_builder).expect("warning span should fit inline");
    let warning = choices_control_flow::unreachable_match_arm(Some(SourceSpan::new(
        package_source_id,
        local_span,
    )))
    .with_primary_frozen_identity_handle(FrozenIdentityHandle::for_domain(
        package_identity.clone(),
    ));

    let warning_owner = prepared_warning_accumulator(
        warning,
        string_table,
        Arc::clone(&package_database),
        package_identity,
        Arc::clone(&project_database),
    );
    drop(package_database);
    drop(project_database);
    let result = successful_warning_compilation(warning_owner);

    let Ok(CompilationOutcome::Success {
        warnings: Some(reports),
        ..
    }) = &result
    else {
        panic!("warning handoff should remain a successful compilation: {result:?}");
    };
    let (report, view) = reports
        .iter()
        .next()
        .expect("warning report should retain its diagnostic");
    let position = DiagnosticRenderContext::for_report(report)
        .site_position(view.primary_site())
        .expect("donor warning should resolve through its package identity");
    assert_eq!(position.host_path, Some(package_path.as_path()));
    assert!(
        position.line.contains("package_snapshot"),
        "donor warning should render the package snapshot: {}",
        position.line
    );
    assert!(
        !position.line.contains("project_snapshot"),
        "donor warning must not render the project snapshot: {}",
        position.line
    );
}

#[test]
fn successful_compilation_warning_keeps_related_package_label_out_of_default_context() {
    let project_temp = tempfile::tempdir().expect("should create project temp dir");
    let package_temp = tempfile::tempdir().expect("should create package temp dir");
    let project_root = project_temp.path().join("src");
    let package_root = package_temp.path().join("src");
    fs::create_dir_all(&project_root).expect("should create project source root");
    fs::create_dir_all(&package_root).expect("should create package source root");

    let project_path = project_root.join("@mod.moth");
    let package_path = package_root.join("@mod.moth");
    let project_text = "project_snapshot = 1\n";
    let package_text = "package_snapshot = 1\n";
    fs::write(&project_path, project_text).expect("should write project source");
    fs::write(&package_path, package_text).expect("should write package source");

    let mut string_table = StringTable::new();
    let mut project_database = SourceDatabase::build(
        std::iter::once(project_path.as_path()),
        &project_root,
        None,
        &mut string_table,
    )
    .expect("project source identity should build");
    let project_source_id = project_database
        .get_by_canonical_path(&project_path)
        .expect("project source should be registered")
        .id;
    project_database
        .retain_text(project_source_id, project_text.to_owned())
        .expect("project snapshot should be retained");

    let mut package_database = SourceDatabase::build(
        std::iter::once(package_path.as_path()),
        &package_root,
        None,
        &mut string_table,
    )
    .expect("package source identity should build");
    let package_source_id = package_database
        .get_by_canonical_path(&package_path)
        .expect("package source should be registered")
        .id;
    package_database
        .retain_text(package_source_id, package_text.to_owned())
        .expect("package snapshot should be retained");
    assert_eq!(
        project_source_id, package_source_id,
        "independent source databases should have colliding SourceId values"
    );

    let package_identity = StablePackageIdentity::source_package(PackageOrigin::Builder, "pkg");
    let package_database = Arc::new(package_database);
    let project_database = Arc::new(project_database);
    let mut span_builder = ExtendedSpanBuilder::new();
    let local_span =
        LocalSpan::exact(0, 1, &mut span_builder).expect("diagnostic span should fit inline");
    let package_handle = FrozenIdentityHandle::for_domain(package_identity.clone());
    let diagnostic = choices_control_flow::unreachable_match_arm(Some(SourceSpan::new(
        project_source_id,
        local_span,
    )))
    .with_label(
        Some(SourceSpan::new(package_source_id, local_span)),
        Some(LabelDraftMessage::GenericInstantiationBodySite),
    )
    .with_label_frozen_identity_handle(0, package_handle);

    let warning_owner = prepared_warning_accumulator(
        diagnostic,
        string_table,
        Arc::clone(&package_database),
        package_identity,
        Arc::clone(&project_database),
    );
    drop(package_database);
    drop(project_database);
    let result = successful_warning_compilation(warning_owner);

    let Ok(CompilationOutcome::Success {
        warnings: Some(reports),
        ..
    }) = &result
    else {
        panic!("warning handoff should remain a successful compilation: {result:?}");
    };
    let (report, view) = reports
        .iter()
        .next()
        .expect("warning report should retain its diagnostic");
    let context = DiagnosticRenderContext::for_report(report);
    let primary = context
        .site_position(view.primary_site())
        .expect("ownerless primary should use the project default context");
    assert_eq!(primary.host_path, Some(project_path.as_path()));
    assert!(
        primary.line.contains("project_snapshot"),
        "ownerless primary should render the project snapshot: {}",
        primary.line
    );
    let label = view
        .durable_labels()
        .next()
        .expect("package-owned secondary label should remain");
    let label = context
        .site_position(label.site)
        .expect("package-owned secondary label should resolve through its explicit owner");
    assert_eq!(label.host_path, Some(package_path.as_path()));
    assert!(
        label.line.contains("package_snapshot"),
        "package-owned secondary label should render the package snapshot: {}",
        label.line
    );
}

#[test]
fn build_project_late_backend_infrastructure_discards_frontend_warnings() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _temp = tempfile::tempdir().expect("should create temporary project");
    let root = _temp.path().to_path_buf();
    let package = root.join("packages/builder/test/warnpkg");
    let src = root.join("src");
    fs::create_dir_all(&package).expect("should create package root");
    fs::create_dir_all(&src).expect("should create project source root");
    fs::write(
        root.join("@config.moth"),
        "[in project_name:late_failure]\n",
    )
    .expect("should write project config");
    fs::write(src.join("@entry.moth"), "value = 1\n").expect("should write project root");
    fs::write(
        package.join("@package.moth"),
        "$export\nwarn {  -> String:\n    value ~= \"hello\"\n    result ~= \"unset\"\n    if value {\n        case \"one\": ~result = \"one\"\n        case \"one\": ~result = \"one\"\n        else: ~result = \"other\"\n    }\n    return result\n}\n",
    )
    .expect("should write warning package root");

    let builder = LateFailureBuilder {
        package_root: package,
    };
    let Err(errors) = build_project(
        &builder,
        root.to_str().expect("project path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {}) else {
        panic!("late backend infrastructure failure should use the outer error lane");
    };

    // Infrastructure owns the outer result lane, so staged frontend warnings do not escape.
    let causes = errors.iter().collect::<Vec<_>>();
    assert_eq!(causes.len(), 1);
    assert_eq!(causes[0].stage, CompilerStage::BackendLowering);
    assert_eq!(causes[0].message.as_ref(), "injected late backend failure");
}

#[test]
fn build_project_calls_validate_project_config() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    fs::write(root.join("main.moth"), "value = 1\n").expect("should write source file");
    {
        let _cwd_guard = CurrentDirGuard::set_to(&root);

        let validated = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let built = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

        let builder = ValidationTrackingBuilder {
            validated: validated.clone(),
            built: built.clone(),
        };

        successful_compilation_value(
            build_project(
                &builder,
                "main.moth",
                &[],
                &BuildConfigInputSet::new(),
                &mut discovery_stops,
            )
            .unwrap_or_else(|never| match never {}),
        );

        assert!(
            validated.load(std::sync::atomic::Ordering::SeqCst),
            "build_project should call validate_project_config"
        );
        assert!(
            built.load(std::sync::atomic::Ordering::SeqCst),
            "build_project should call build_backend"
        );
    }
}

#[test]
fn project_compilation_selects_only_modules_with_entry_roots_as_entries() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let temp = tempfile::tempdir().expect("should create temp dir");
    let root = temp.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(src.join("api")).expect("should create module directories");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(src.join("@entry.moth"), "value = 1\n").expect("should write active root");
    fs::write(src.join("api/@mod.moth"), "value #= 1\n").expect("should write API-only root");

    let module_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let entry_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let builder = EntryTrackingBuilder {
        module_count: module_count.clone(),
        entry_count: entry_count.clone(),
    };

    successful_compilation_value(
        build_project(
            &builder,
            root.to_str().expect("root path should be valid UTF-8"),
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {}),
    );

    // Both project modules reach the backend beside the always-published Core source facades.
    assert_eq!(
        module_count.load(std::sync::atomic::Ordering::SeqCst),
        2 + crate::builder_surface::definition::CORE_SOURCE_PACKAGE_PREFIXES.len()
    );
    assert_eq!(entry_count.load(std::sync::atomic::Ordering::SeqCst), 1);

    let _ = temp;
}

#[test]
fn diagnosed_module_prevents_project_compilation_from_reaching_backend() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let temp = tempfile::tempdir().expect("should create temp dir");
    let root = temp.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(src.join("broken")).expect("should create module directories");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    fs::write(src.join("@entry.moth"), "value = 1\n").expect("should write valid root");
    fs::write(src.join("broken/@entry.moth"), "value = missing_name\n")
        .expect("should write diagnosed root");

    let validated = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let built = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let builder = ValidationTrackingBuilder {
        validated: validated.clone(),
        built: built.clone(),
    };

    let result = build_project(
        &builder,
        root.to_str().expect("root path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});

    let reports = diagnosed_reports(&result);
    assert_eq!(reports.counts().errors, 1);
    assert!(validated.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        !built.load(std::sync::atomic::Ordering::SeqCst),
        "backend must not receive a partial project compilation"
    );
    assert!(
        discovery_stops.is_empty(),
        "a diagnosis that skipped no discovery work must not report a stop"
    );

    // A project cutoff stops admission after a returned module error. The stopped graph must not
    // become a project compilation or reach the backend.
    let cutoff_temp = tempfile::tempdir().expect("should create cutoff temp dir");
    let cutoff_root = cutoff_temp.path().to_path_buf();
    let cutoff_src = cutoff_root.join("src");
    fs::create_dir_all(cutoff_src.join("first")).expect("should create first module directory");
    fs::create_dir_all(cutoff_src.join("second")).expect("should create second module directory");
    fs::write(
        cutoff_root.join("@config.moth"),
        "[in project_name:docs]\n[in max_errors_per_project, 1]\n",
    )
    .expect("should write cutoff config");
    fs::write(
        cutoff_src.join("first/@entry.moth"),
        "first {  -> I32:\n    return missing_one\n}\n",
    )
    .expect("should write first failing module root");
    fs::write(
        cutoff_src.join("second/@entry.moth"),
        "second {  -> I32:\n    return missing_two\n}\n",
    )
    .expect("should write second failing module root");

    let cutoff_validated = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cutoff_built = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cutoff_builder = ValidationTrackingBuilder {
        validated: cutoff_validated.clone(),
        built: cutoff_built.clone(),
    };
    let mut cutoff_stops = DiagnosticDiscoveryStops::NONE;
    let cutoff_result = build_project(
        &cutoff_builder,
        cutoff_root
            .to_str()
            .expect("cutoff root path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut cutoff_stops,
    )
    .unwrap_or_else(|never| match never {});

    let cutoff_reports = diagnosed_reports(&cutoff_result);
    assert_eq!(
        cutoff_reports.counts().errors,
        1,
        "the admitted module keeps its returned diagnostic batch"
    );
    assert!(cutoff_validated.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        !cutoff_built.load(std::sync::atomic::Ordering::SeqCst),
        "a budget-stopped graph must not reach the backend"
    );
    assert!(
        cutoff_stops.contains(DiagnosticDiscoveryStops::PROJECT_SCHEDULING_CUTOFF),
        "the project threshold must reach the build driver as scheduling-cutoff metadata"
    );
    assert_eq!(
        cutoff_stops.stop_line().as_deref(),
        Some(
            "Diagnostic discovery stopped early (project scheduling cutoff): later code was not checked."
        )
    );
    let _ = temp;
    let _ = cutoff_temp;
}

#[test]
fn write_project_outputs_writes_all_supported_artifacts_and_skips_not_built() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project = Project {
        output_files: vec![
            OutputFile::new(PathBuf::from("assets"), FileKind::Directory),
            OutputFile::new(
                PathBuf::from("scripts/app.js"),
                FileKind::Js(String::from("console.log('hi');")),
            ),
            OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html></html>")),
            ),
            OutputFile::new(
                PathBuf::from("assets/logo.png"),
                FileKind::Bytes(vec![9, 8, 7, 6]),
            ),
            OutputFile::new(PathBuf::from("bin/app.wasm"), FileKind::Wasm(vec![0, 1, 2])),
            OutputFile::new(PathBuf::new(), FileKind::NotBuilt),
        ],
        entry_pages: vec![PathBuf::from("index.html")],
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let summary = successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(root.clone(), None),
    ));

    // The reported destinations are the writer's own account of what it emitted, in preparation
    // order. The `NotBuilt` entry is deliberately absent rather than reported as an empty write.
    let emitted = |path: &str, outcome: OutputWriteOutcome| OutputDestinationOutcome {
        relative_path: PathBuf::from(path),
        outcome,
    };
    assert_eq!(
        summary.destinations(),
        &[
            emitted("assets", OutputWriteOutcome::DirectoryCreated),
            emitted("scripts/app.js", OutputWriteOutcome::Written),
            emitted("index.html", OutputWriteOutcome::Written),
            emitted("assets/logo.png", OutputWriteOutcome::Written),
            emitted("bin/app.wasm", OutputWriteOutcome::Written),
        ]
    );
    assert_eq!(summary.emitted_count(), 5);

    assert_directory(&root.join("assets"));
    assert_eq!(
        fs::read_to_string(root.join("scripts/app.js")).expect("should read JS file"),
        "console.log('hi');"
    );
    assert_eq!(
        fs::read_to_string(root.join("index.html")).expect("should read HTML file"),
        "<html></html>"
    );
    assert_eq!(
        fs::read(root.join("assets/logo.png")).expect("should read binary file"),
        vec![9, 8, 7, 6]
    );
    assert_eq!(
        fs::read(root.join("bin/app.wasm")).expect("should read wasm file"),
        vec![0, 1, 2]
    );
}

#[test]
fn publication_stages_only_selected_bytes_and_keeps_unchanged_files_in_place() {
    use crate::build_system::output::probe::{Step, observe};
    use std::cell::RefCell;
    use std::rc::Rc;

    const FILES: usize = 32;
    const BYTES: usize = 4096;
    let site = |changed: usize| {
        html_project(
            (0..FILES)
                .map(|index| {
                    let byte = if index < changed { b'b' } else { b'a' };
                    OutputFile::new(
                        format!("{index}.bin").into(),
                        FileKind::Bytes(vec![byte; BYTES]),
                    )
                })
                .collect(),
            Vec::new(),
        )
    };
    for always in [false, true] {
        for changed in [0, 1, FILES] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("_dev");
            let project = Some(temp.path().to_owned());
            let options = if always {
                always_write_options(root.clone(), project)
            } else {
                skip_unchanged_options(root.clone(), project)
            };
            successful_compilation_value(write_project_outputs(&site(0), &options));
            let manifest = root.join(BUILD_MANIFEST_FILENAME);
            let record = fs::read(&manifest).unwrap();
            #[cfg(unix)]
            let inode = |path: &Path| {
                use std::os::unix::fs::MetadataExt;
                fs::metadata(path).unwrap().ino()
            };
            #[cfg(unix)]
            let prior = (inode(&manifest), inode(&root.join("31.bin")));

            let mut batch = site(changed);
            let mut strings = StringTable::default();
            let events = Rc::new(RefCell::new(Vec::with_capacity((FILES + 1) * 3 + 2)));
            let log = Rc::clone(&events);
            observe(
                move |step, path| {
                    log.borrow_mut()
                        .push((step, path.ends_with(BUILD_MANIFEST_FILENAME)));
                    Ok(())
                },
                || write_project_outputs_with_table(&mut batch, &options, &mut strings).unwrap(),
            );
            let steps = events.borrow();
            let count = |kind| steps.iter().filter(|&&(step, _)| step == kind).count();
            let selected = if always { FILES + 1 } else { changed };
            // Old and new files in this fixture have equal lengths. Each install
            // frees a private slot before the next original is held.
            let (mut staged, mut retained, mut private, mut peak) = (0, 0, 0, 0);
            for &(step, is_manifest) in steps.iter() {
                let size = if is_manifest { record.len() } else { BYTES };
                match step {
                    Step::Stage(bytes) => {
                        staged += bytes;
                        private += bytes;
                    }
                    Step::Hold => {
                        retained += size;
                        private += size;
                    }
                    Step::Install => private -= size,
                    _ => {}
                }
                peak = peak.max(private);
            }
            assert_eq!(
                staged,
                if always {
                    FILES * BYTES + record.len()
                } else {
                    changed * BYTES
                }
            );
            assert_eq!(staged, retained);
            assert_eq!(peak, if selected == 0 { 0 } else { staged + BYTES });
            assert_eq!(count(Step::Hold), selected);
            assert_eq!(count(Step::Install), selected);
            assert_eq!(count(Step::Private), usize::from(selected != 0));
            assert_eq!(fs::read(&manifest).unwrap(), record);
            #[cfg(unix)]
            if !always {
                assert_eq!(inode(&manifest), prior.0);
                if changed < FILES {
                    assert_eq!(inode(&root.join("31.bin")), prior.1);
                }
            }
            for index in 0..FILES {
                let byte = if index < changed { b'b' } else { b'a' };
                assert_eq!(
                    fs::read(root.join(format!("{index}.bin"))).unwrap(),
                    [byte; BYTES]
                );
            }
        }
    }
}

#[test]
fn write_project_outputs_accepts_an_empty_project() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let project = Project {
        output_files: Vec::new(),
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let summary = successful_compilation_value(write_project_outputs(
        &project,
        &always_write_options(root.clone(), Some(root.join("project"))),
    ));

    assert_eq!(summary.destinations(), &[]);
    assert_eq!(summary.emitted_count(), 0);
    assert_directory(&root);
    assert!(
        root.join(BUILD_MANIFEST_FILENAME).is_file(),
        "an empty successful build still owns its output root and manifest"
    );
}

#[test]
fn write_project_outputs_rejects_invalid_paths() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let invalid_projects = vec![
        Project {
            output_files: vec![OutputFile::new(
                PathBuf::from("/var/absolute.js"),
                FileKind::Js(String::from("x")),
            )],
            entry_pages: Vec::new(),
            cleanup_policy: generic_cleanup_policy(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        },
        Project {
            output_files: vec![OutputFile::new(
                PathBuf::from("../escape.js"),
                FileKind::Js(String::from("x")),
            )],
            entry_pages: Vec::new(),
            cleanup_policy: generic_cleanup_policy(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        },
        Project {
            output_files: vec![OutputFile::new(
                PathBuf::new(),
                FileKind::Js(String::from("x")),
            )],
            entry_pages: Vec::new(),
            cleanup_policy: generic_cleanup_policy(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        },
        Project {
            output_files: vec![OutputFile::new(
                PathBuf::from("line\nbreak.js"),
                FileKind::Js(String::from("x")),
            )],
            entry_pages: Vec::new(),
            cleanup_policy: generic_cleanup_policy(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        },
    ];

    for project in invalid_projects {
        let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
        let Err(messages) = result else {
            panic!("invalid output path should be rejected");
        };
        assert_output_rejection(&Err(messages), "invalid-relative-output-path");
    }
}

#[test]
fn reserved_manifest_destination_is_rejected_before_emission() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let collision_root = _temp.path().to_path_buf();

    let collision_project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from(".moth_manifest"),
                FileKind::Js(String::from("not a manifest")),
            ),
            OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>home</html>")),
            ),
        ],
        entry_pages: vec![PathBuf::from("index.html")],
        cleanup_policy: html_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };
    let result = write_project_outputs(
        &collision_project,
        &always_write_options(collision_root.clone(), None),
    );
    let Err(messages) = result else {
        panic!("reserved manifest destination should be rejected");
    };
    assert_output_rejection(&Err(messages), "reserved-manifest-destination");
    assert_path_missing(&collision_root.join("index.html"));
    assert_path_missing(&collision_root.join(".moth_manifest"));

    for reserved_descendant in [
        PathBuf::from(".moth_manifest/child.js"),
        PathBuf::from(".MOTH_MANIFEST").join("child.js"),
    ]
    .into_iter()
    {
        let _descendant_temp = tempfile::tempdir().expect("should create descendant temp dir");
        let descendant_root = _descendant_temp.path().to_path_buf();
        fs::create_dir_all(&descendant_root).expect("should create descendant root");
        let descendant_project = Project {
            output_files: vec![
                OutputFile::new(
                    PathBuf::from("index.html"),
                    FileKind::Html(String::from("<html>home</html>")),
                ),
                OutputFile::new(reserved_descendant, FileKind::Js(String::from("child"))),
            ],
            entry_pages: vec![PathBuf::from("index.html")],
            cleanup_policy: html_cleanup_policy(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        };
        let result = write_project_outputs(
            &descendant_project,
            &always_write_options(descendant_root.clone(), None),
        );
        let Err(messages) = result else {
            panic!("reserved manifest descendant should be rejected");
        };
        assert_output_rejection(&Err(messages), "reserved-manifest-destination");
        assert_path_missing(&descendant_root.join("index.html"));
        assert_path_missing(&descendant_root.join(".moth_manifest"));

        let _ = _descendant_temp;
    }

    let _temp = tempfile::tempdir().expect("should create temp dir");
    let directory_root = _temp.path().to_path_buf();
    fs::create_dir_all(directory_root.join(".moth_manifest"))
        .expect("should create manifest directory");
    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>home</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    let result = write_project_outputs(
        &project,
        &always_write_options(directory_root.clone(), None),
    );
    let Err(messages) = result else {
        panic!("reserved manifest directory should be rejected");
    };
    assert_output_rejection(&Err(messages), "manifest-not-regular-file");
    assert_path_missing(&directory_root.join("index.html"));
    assert_directory(&directory_root.join(".moth_manifest"));
}

#[cfg(unix)]
#[test]
fn manifest_symlink_destinations_are_rejected_before_emission() {
    use std::os::unix::fs::symlink;

    for (_case_name, target_kind) in ["inside", "outside", "dangling"]
        .into_iter()
        .map(|case_name| (case_name, case_name))
    {
        let _temp1 = tempfile::tempdir().expect("should create temp dir");
        let root = _temp1.path().to_path_buf();
        fs::create_dir_all(&root).expect("should create symlink test root");
        let _temp2 = tempfile::tempdir().expect("should create temp dir");
        let outside = _temp2.path().to_path_buf();
        if target_kind == "outside" {
            fs::create_dir_all(&outside).expect("should create outside symlink target root");
        }
        let target = match target_kind {
            "inside" => root.join("manifest_target"),
            "outside" => outside.join("manifest_target"),
            "dangling" => root.join("missing_manifest_target"),
            _ => unreachable!("test case names are fixed"),
        };
        if target_kind != "dangling" {
            fs::write(&target, "unchanged").expect("should create symlink target");
        }
        symlink(&target, root.join(".moth_manifest")).expect("should create manifest symlink");

        let project = html_project(
            vec![OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>home</html>")),
            )],
            vec![PathBuf::from("index.html")],
        );
        let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
        let Err(messages) = result else {
            panic!("manifest symlink destination should be rejected");
        };
        assert_output_rejection(&Err(messages), "manifest-not-regular-file");
        assert_path_missing(&root.join("index.html"));
        assert!(
            fs::symlink_metadata(root.join(".moth_manifest"))
                .expect("manifest symlink should remain")
                .file_type()
                .is_symlink()
        );
        if target_kind != "dangling" {
            assert_eq!(
                fs::read(&target).expect("symlink target should remain"),
                b"unchanged"
            );
        }

        fs::remove_dir_all(&root).expect("should remove symlink test root");
        if target_kind == "outside" {
            fs::remove_dir_all(&outside).expect("should remove outside target root");
        }
    }
}

#[cfg(unix)]
#[test]
fn output_alias_to_manifest_destination_is_rejected_before_emission() {
    use std::os::unix::fs::symlink;

    for (case_name, target_path, target_contents) in [
        (
            "exact_case_variant",
            PathBuf::from(".MOTH_MANIFEST"),
            String::from("existing case-variant manifest"),
        ),
        (
            "descendant_case_variant",
            PathBuf::from(".MOTH_MANIFEST/child.js"),
            String::from("existing case-variant child"),
        ),
        (
            "descendant_literal_backslash",
            PathBuf::from(r".MOTH_MANIFEST\child.js"),
            String::from("existing literal-backslash child"),
        ),
    ] {
        let _temp3 = tempfile::tempdir().expect("should create temp dir");
        let root = _temp3.path().to_path_buf();
        fs::create_dir_all(&root).expect("should create output root");
        let target = root.join(&target_path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("should create case-variant target parent");
        }
        fs::write(&target, target_contents.as_bytes()).expect("should create case-variant target");
        symlink(&target, root.join("manifest_alias.js"))
            .expect("should create output alias to case-variant manifest path");

        let project = Project {
            output_files: vec![
                OutputFile::new(
                    PathBuf::from("index.html"),
                    FileKind::Html(String::from("<html>home</html>")),
                ),
                OutputFile::new(
                    PathBuf::from("manifest_alias.js"),
                    FileKind::Js(String::from("not a manifest")),
                ),
            ],
            entry_pages: vec![PathBuf::from("index.html")],
            cleanup_policy: html_cleanup_policy(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        };
        let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
        let Err(messages) = result else {
            panic!("case-variant manifest aliases must be rejected before emission: {case_name}");
        };
        let expected_reason = match case_name {
            "exact_case_variant" | "descendant_case_variant" => {
                "reserved-manifest-destination-canonical"
            }
            "descendant_literal_backslash" => "non-lossless-canonical-path",
            _ => unreachable!("unexpected case: {case_name}"),
        };
        assert_output_rejection(&Err(messages), expected_reason);
        assert_path_missing(&root.join("index.html"));
        assert_eq!(
            fs::read(&target).expect("case-variant target should remain unchanged"),
            target_contents.as_bytes()
        );
        assert!(
            fs::symlink_metadata(root.join("manifest_alias.js"))
                .expect("output alias should remain")
                .file_type()
                .is_symlink()
        );

        fs::remove_dir_all(&root).expect("should remove temp root");
    }
}

#[cfg(unix)]
#[test]
fn non_portable_canonical_aliases_are_rejected_before_emission() {
    use std::os::unix::fs::symlink;

    for (case_name, target_path, unrelated_paths) in [
        (
            "literal_backslash",
            PathBuf::from(r"safe\literal.js"),
            vec![(
                PathBuf::from("safe/literal.js"),
                String::from("unrelated slash"),
            )],
        ),
        (
            "line_break",
            PathBuf::from("safe\nliteral.js"),
            vec![
                (
                    PathBuf::from("safe"),
                    String::from("unrelated first record"),
                ),
                (
                    PathBuf::from("literal.js"),
                    String::from("unrelated second record"),
                ),
            ],
        ),
    ] {
        let _temp4 = tempfile::tempdir().expect("should create temp dir");
        let root = _temp4.path().to_path_buf();
        fs::create_dir_all(&root).expect("should create output root");
        let target = root.join(&target_path);
        fs::write(&target, "target unchanged").expect("should create non-portable target");
        for (unrelated_path, contents) in &unrelated_paths {
            let absolute_path = root.join(unrelated_path);
            if let Some(parent) = absolute_path.parent() {
                fs::create_dir_all(parent).expect("should create unrelated parent");
            }
            fs::write(absolute_path, contents).expect("should create unrelated path");
        }
        symlink(&target, root.join("alias.js")).expect("should create non-portable output alias");

        let project = Project {
            output_files: vec![
                OutputFile::new(
                    PathBuf::from("index.html"),
                    FileKind::Html(String::from("<html>home</html>")),
                ),
                OutputFile::new(
                    PathBuf::from("alias.js"),
                    FileKind::Js(String::from("not portable")),
                ),
            ],
            entry_pages: vec![PathBuf::from("index.html")],
            cleanup_policy: html_cleanup_policy(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        };
        let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
        let Err(messages) = result else {
            panic!("non-portable canonical aliases must be rejected before emission: {case_name}");
        };
        assert_output_rejection(&Err(messages), "non-lossless-canonical-path");
        assert_path_missing(&root.join("index.html"));
        assert_eq!(
            fs::read(&target).expect("non-portable target should remain unchanged"),
            b"target unchanged"
        );
        for (unrelated_path, contents) in &unrelated_paths {
            assert_eq!(
                fs::read(root.join(unrelated_path)).expect("unrelated path should remain"),
                contents.as_bytes()
            );
        }

        fs::remove_dir_all(&root).expect("should remove temp root");
    }
}

#[cfg(unix)]
#[test]
fn invalid_utf8_authored_output_path_is_rejected_before_emission() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let invalid_path = PathBuf::from(OsString::from_vec(b"safe-\xFF-file.js".to_vec()));
    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>home</html>")),
            ),
            OutputFile::new(invalid_path.clone(), FileKind::Js(String::from("invalid"))),
        ],
        entry_pages: vec![PathBuf::from("index.html")],
        cleanup_policy: html_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("invalid UTF-8 output paths must be rejected before emission");
    };
    assert_eq!(
        messages.primary.host_path.as_deref(),
        Some(invalid_path.as_path()),
        "the rejected host path must retain its non-UTF-8 bytes"
    );
    assert!(
        !messages.primary.message.contains('\u{FFFD}'),
        "failure text must not expose a lossy replacement spelling, got: {}",
        messages.primary.message
    );
    assert_output_rejection(&Err(messages), "invalid-relative-output-path");
    assert_path_missing(&root.join("index.html"));
    assert_path_missing(&root.join(&invalid_path));
    assert_path_missing(&root.join(BUILD_MANIFEST_FILENAME));
}

#[cfg(unix)]
#[test]
fn canonical_case_collisions_are_rejected_before_emission() {
    use std::os::unix::fs::symlink;

    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let lower_target = root.join("pages");
    let upper_target = root.join("PAGES");
    fs::write(&lower_target, "lower unchanged").expect("should create lower target");
    fs::write(&upper_target, "upper unchanged").expect("should create upper target");
    let lower_contents_before = fs::read(&lower_target).expect("should read lower target");
    let upper_contents_before = fs::read(&upper_target).expect("should read upper target");
    symlink(&lower_target, root.join("lower_alias.js")).expect("should create lower alias");
    symlink(&upper_target, root.join("upper_alias.js")).expect("should create upper alias");

    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>home</html>")),
            ),
            OutputFile::new(
                PathBuf::from("lower_alias.js"),
                FileKind::Js(String::from("lower output")),
            ),
            OutputFile::new(
                PathBuf::from("upper_alias.js"),
                FileKind::Js(String::from("upper output")),
            ),
        ],
        entry_pages: vec![PathBuf::from("index.html")],
        cleanup_policy: html_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("canonical case-only aliases must be rejected before emission");
    };
    assert_output_rejection(&Err(messages), "canonical-destination-collision");
    assert_path_missing(&root.join("index.html"));
    assert_eq!(
        fs::read(&lower_target).expect("lower target should remain unchanged"),
        lower_contents_before
    );
    assert_eq!(
        fs::read(&upper_target).expect("upper target should remain unchanged"),
        upper_contents_before
    );
}

#[cfg(any(unix, windows))]
#[test]
fn hard_linked_outputs_are_rejected_before_emission() {
    use std::fs::hard_link;

    for case_name in [
        "output_to_manifest",
        "manifest_to_outside",
        "output_to_outside",
        "directory_to_outside",
    ] {
        let _temp5 = tempfile::tempdir().expect("should create temp dir");
        let root = _temp5.path().to_path_buf();
        let _temp6 = tempfile::tempdir().expect("should create temp dir");
        let outside = _temp6.path().to_path_buf();
        fs::create_dir_all(&root).expect("should create output root");
        fs::create_dir_all(&outside).expect("should create outside root");
        let manifest_path = root.join(".moth_manifest");
        let linked_output = root.join("linked.js");
        let outside_target = outside.join("outside.txt");

        match case_name {
            "output_to_manifest" => {
                fs::write(&manifest_path, "unchanged").expect("should create manifest");
                hard_link(&manifest_path, &linked_output)
                    .expect("should hard-link output to manifest");
            }
            "manifest_to_outside" => {
                fs::write(&outside_target, "unchanged").expect("should create outside target");
                hard_link(&outside_target, &manifest_path)
                    .expect("should hard-link manifest outside the output root");
            }
            "output_to_outside" | "directory_to_outside" => {
                fs::write(&outside_target, "unchanged").expect("should create outside target");
                hard_link(&outside_target, &linked_output)
                    .expect("should hard-link output outside the output root");
            }
            _ => unreachable!("hard-link cases are fixed"),
        }

        let mut output_files = vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>home</html>")),
        )];
        if case_name != "manifest_to_outside" {
            let linked_kind = if case_name == "directory_to_outside" {
                FileKind::Directory
            } else {
                FileKind::Js(String::from("not a manifest"))
            };
            output_files.push(OutputFile::new(PathBuf::from("linked.js"), linked_kind));
        }
        let project = Project {
            output_files,
            entry_pages: vec![PathBuf::from("index.html")],
            cleanup_policy: html_cleanup_policy(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        };

        let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
        let Err(messages) = result else {
            panic!("hard-linked destinations must be rejected before emission: {case_name}");
        };
        let expected_reason = match case_name {
            "manifest_to_outside" => "manifest-hard-linked",
            "directory_to_outside" => "directory-destination-exists-as-non-directory",
            "output_to_manifest" | "output_to_outside" => "hard-linked-destination",
            _ => unreachable!("unexpected case: {case_name}"),
        };
        assert_output_rejection(&Err(messages), expected_reason);
        assert_path_missing(&root.join("index.html"));
        match case_name {
            "output_to_manifest" => {
                assert_eq!(
                    fs::read(&manifest_path).expect("manifest should remain unchanged"),
                    b"unchanged"
                );
                assert_eq!(
                    fs::read(&linked_output).expect("hard-linked output should remain unchanged"),
                    b"unchanged"
                );
            }
            "manifest_to_outside" => {
                assert_eq!(
                    fs::read(&manifest_path).expect("manifest should remain unchanged"),
                    b"unchanged"
                );
                assert_eq!(
                    fs::read(&outside_target).expect("outside target should remain unchanged"),
                    b"unchanged"
                );
            }
            "output_to_outside" | "directory_to_outside" => {
                assert_eq!(
                    fs::read(&linked_output).expect("hard-linked output should remain unchanged"),
                    b"unchanged"
                );
                assert_eq!(
                    fs::read(&outside_target).expect("outside target should remain unchanged"),
                    b"unchanged"
                );
                assert_path_missing(&manifest_path);
            }
            _ => unreachable!("hard-link cases are fixed"),
        }

        fs::remove_dir_all(&root).expect("should remove output root");
        fs::remove_dir_all(&outside).expect("should remove outside root");
    }
}

#[test]
fn file_output_to_existing_directory_is_rejected_before_emission() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    fs::create_dir_all(root.join("occupied")).expect("should create existing directory");

    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>home</html>")),
            ),
            OutputFile::new(
                PathBuf::from("occupied"),
                FileKind::Js(String::from("not a directory")),
            ),
        ],
        entry_pages: vec![PathBuf::from("index.html")],
        cleanup_policy: html_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("file outputs must reject existing directories before emission");
    };
    assert_output_rejection(&Err(messages), "file-destination-exists-as-non-file");
    assert_path_missing(&root.join("index.html"));
    assert_directory(&root.join("occupied"));
    assert_path_missing(&root.join(BUILD_MANIFEST_FILENAME));
}

/// Skip-unchanged mode must leave an identical destination untouched.
///
/// The evidence is the writer's own outcome, not a modification time: filesystems with
/// second-granularity timestamps report the same value after a rewrite, so an mtime comparison
/// passes whether or not the file was skipped.
#[test]
fn skip_unchanged_mode_reports_an_identical_destination_as_skipped() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>same</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    let options = skip_unchanged_options(root.clone(), None);

    let first = successful_compilation_value(write_project_outputs(&project, &options));
    assert_eq!(
        first.outcome_for(Path::new("index.html")),
        Some(OutputWriteOutcome::Written),
        "the first write has nothing to compare against and must emit the file"
    );

    let second = successful_compilation_value(write_project_outputs(&project, &options));
    assert_eq!(
        second.outcome_for(Path::new("index.html")),
        Some(OutputWriteOutcome::SkippedUnchanged),
        "identical content must be skipped rather than rewritten"
    );
    assert_eq!(
        second.emitted_count(),
        0,
        "an unchanged project emits no artifact; the manifest is cleanup's own concern"
    );
}

#[test]
fn skip_unchanged_mode_still_cleans_stale_manifest_tracked_outputs() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project_dir = root.join("project");
    fs::create_dir_all(&project_dir).expect("should create project dir");
    let output_root = project_dir.join("dev");

    let initial_project = html_project(
        vec![
            OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>home</html>")),
            ),
            OutputFile::new(
                PathBuf::from("about/index.html"),
                FileKind::Html(String::from("<html>about</html>")),
            ),
        ],
        vec![PathBuf::from("index.html")],
    );
    successful_compilation_value(write_project_outputs(
        &initial_project,
        &skip_unchanged_options(output_root.clone(), Some(project_dir.clone())),
    ));

    let follow_up_project = html_project(
        vec![OutputFile::new(
            PathBuf::from("index.html"),
            FileKind::Html(String::from("<html>home</html>")),
        )],
        vec![PathBuf::from("index.html")],
    );
    let follow_up = successful_compilation_value(write_project_outputs(
        &follow_up_project,
        &skip_unchanged_options(output_root.clone(), Some(project_dir.clone())),
    ));

    assert_eq!(
        follow_up.outcome_for(Path::new("index.html")),
        Some(OutputWriteOutcome::SkippedUnchanged),
        "the retained page keeps its existing content"
    );
    assert_path_missing(&output_root.join("about/index.html"));
}

#[test]
fn build_project_preserves_frontend_signature_diagnostic_source_position() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    fs::write(
        root.join("main.moth"),
        "use_missing {value Missing :\n    return value\n}\n",
    )
    .expect("should write source file");

    {
        let _cwd_guard = CurrentDirGuard::set_to(&root);
        let builder = HtmlProjectBuilder::new();
        let result = build_project(
            &builder,
            "main.moth",
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {});
        let (report, view) = diagnosed_reports(&result)
            .iter()
            .find(|(_, view)| view.descriptor().code == "MOTH-RULE-0035")
            .expect("named-type diagnostic should be retained");
        let position = DiagnosticRenderContext::for_report(report)
            .site_position(view.primary_site())
            .expect("frontend diagnostic should retain its authored source position");
        let canonical_path =
            fs::canonicalize(root.join("main.moth")).expect("main file should canonicalize");
        assert_eq!(
            position.host_path,
            Some(canonical_path.as_path()),
            "frontend diagnostic should retain its source path"
        );
    }
}

#[test]
fn resource_root_exact_package_exports_preserve_placement_without_granting_file_access() {
    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path().canonicalize().expect("project root");
    let packages = [
        (
            "renderer",
            r#"<svg xmlns="http://www.w3.org/2000/svg" id="render"/>"#,
        ),
        (
            "designer",
            r#"<svg xmlns="http://www.w3.org/2000/svg" id="design"/>"#,
        ),
    ];
    let resource_path = "examples/icons/badge.svg";
    for (name, svg) in packages {
        let package = root.join("packages").join(name).join("2027.2");
        fs::create_dir_all(package.join("examples/icons")).expect("installed resource root");
        fs::create_dir_all(package.join("downloads/icons")).expect("private route namesake");
        fs::write(package.join("downloads/icons/badge.svg"), "private").unwrap();
        fs::create_dir_all(package.join("preview")).expect("installed normal module");
        fs::write(
            package.join("@config.moth"),
            format!("[in project_name:{name}]\n[in version:2027.2]\n"),
        )
        .expect("package config");
        fs::write(package.join("@mod.moth"), "").expect("normal scope owner");
        fs::write(package.join("examples/@resources.moth"), "").expect("resource marker");
        fs::write(package.join(resource_path), svg).expect("package SVG");
        // The normal child has scoped access. The support facade re-exports its result,
        // rather than trying to read the file in the same scope as the resource root.
        fs::write(
            package.join("preview/@mod.moth"),
            "$export\nbadge #= @examples/icons/badge.svg::File(Url)\n",
        )
        .expect("normal facade");
        fs::write(
            package.join("@package.moth"),
            "$export @downloads\n@preview badge as icon\n",
        )
        .expect("routed package re-export");
    }
    let output_paths = packages.map(|(name, _)| {
        let identity = StablePackageIdentity::external_package(
            name.to_owned(),
            ExactPackageBuild::parse("2027.2").expect("valid ObVer build"),
        );
        Path::new("_moth/packages")
            .join(identity.portable_mount_path())
            .join(resource_path)
    });

    let entry = root.join("@entry.moth");
    let builder = HtmlProjectBuilder::new();
    let build = || {
        let mut stops = DiagnosticDiscoveryStops::NONE;
        build_project(
            &builder,
            root.to_str().expect("UTF-8 project path"),
            &[],
            &BuildConfigInputSet::new(),
            &mut stops,
        )
        .unwrap_or_else(|never| match never {})
    };
    for (renderer_alias, designer_alias) in [("drawing", "graphics"), ("graphics", "drawing")] {
        fs::write(
            root.join("@config.moth"),
            format!(
                "@renderer::2027.2 as {renderer_alias}\n@designer::2027.2 as {designer_alias}\n\n[in project_name:game]\n",
            ),
        )
        .expect("consumer config");
        fs::write(
            &entry,
            format!(
                "@{renderer_alias}/downloads icon as renderer_icon\n\
                 @{designer_alias}/downloads icon as designer_icon\n\n\
                 [if renderer_icon.url is |url|:<a id=\"renderer\" href=\"[url]\">[renderer_icon.metadata.path]</a>]\n\
                 [if designer_icon.url is |url|:<a id=\"designer\" href=\"[url]\">[designer_icon.metadata.path]</a>]\n",
            ),
        )
        .expect("app entry");
        let outputs = publish_directory_build(successful_compilation_value(build()));
        let html =
            fs::read_to_string(outputs.output_root.join("index.html")).expect("emitted HTML");
        let mut inventory = crate::compiler_tests::test_fs::directory_files(&outputs.output_root);
        inventory.remove(Path::new(BUILD_MANIFEST_FILENAME));
        assert_eq!(
            inventory.remove(Path::new("index.html")).unwrap(),
            html.as_bytes()
        );
        for ((name, svg), output_path) in packages.iter().zip(&output_paths) {
            assert_eq!(
                inventory.remove(output_path).expect("emitted package SVG"),
                svg.as_bytes(),
                "wrong bytes for {name}",
            );
            let url = portable_path_text(output_path);
            assert!(
                html.contains(&format!(
                    r#"<a id="{name}" href="./{url}">icons/badge.svg</a>"#
                )),
                "{name} must link to its package mount but display the producer's owner-relative path: {html}",
            );
        }
        assert!(
            inventory.is_empty(),
            "unexpected package copies: {:?}",
            inventory.keys()
        );
    }

    for (path, reason) in [
        (
            "graphics/examples/icons/badge.svg",
            "invalid_compile_time_path.missing_target",
        ),
        (
            "graphics/downloads/icons/badge.svg",
            "invalid_compile_time_path.missing_target",
        ),
        (
            "examples/icons/badge.svg",
            "invalid_compile_time_path.missing_target",
        ),
        (
            "packages/renderer/2027.2/examples/icons/badge.svg",
            "invalid_compile_time_path.package_library_path",
        ),
    ] {
        fs::write(
            &entry,
            format!("@graphics/downloads icon\nasset #= @{path}\n[:[icon.metadata.path]]\n"),
        )
        .expect("prohibited file lookup in consumer entry");
        let result = build();
        let reports = diagnosed_reports(&result);
        let (report, diagnostic) = reports
            .iter()
            .find(|(_, view)| view.reason_key() == Some(reason))
            .unwrap_or_else(|| panic!("expected {reason} for {path}: {reports:?}"));
        assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0063");
        let position = DiagnosticRenderContext::for_report(report)
            .site_position(diagnostic.primary_site())
            .expect("file reference");
        assert_eq!(position.host_path, Some(entry.as_path()));
        assert_eq!(position.line, format!("asset #= @{path}"));
    }
}

#[test]
fn selected_package_facade_escape_retains_the_installed_source_excerpt() {
    let directory = tempfile::tempdir().expect("project directory");
    let root = directory
        .path()
        .canonicalize()
        .expect("canonical project directory");
    let installation = root.join("packages/renderer/2027.2-debug");
    let module = installation.join("view");
    fs::create_dir_all(&module).expect("renderer installation");
    fs::write(
        root.join("@config.moth"),
        "@renderer::2027.2-debug as graphics\n\n[in project_name:game]\n",
    )
    .expect("app config");
    fs::write(root.join("@entry.moth"), "[:app_source_only]\n").expect("app entry");
    fs::write(
        installation.join("@config.moth"),
        "[in project_name:renderer]\n[in version:2027.2-debug]\n",
    )
    .expect("package config");
    fs::write(
        installation.join("@package.moth"),
        "@view read_name\n$export\nshow {  -> String:\n    return read_name()\n}\n",
    )
    .expect("package facade");
    let declaration = "read_name {  -> String:";
    let module_source = module.join("@mod.moth");
    let build = |source: &str| {
        fs::write(&module_source, source).expect("package module");
        let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
        build_project(
            &HtmlProjectBuilder::new(),
            root.to_str().expect("UTF-8 test path"),
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {})
    };
    let assert_escape = |result, case, expected_line, reason| {
        let reports = diagnosed_reports(&result);
        let (report, diagnostic) = reports
            .iter()
            .find(|(_, view)| view.family_view::<ProjectContextEscapeView>().is_some())
            .unwrap_or_else(|| {
                panic!(
                    "{case}: expected facade rejection, got {:?}",
                    reports
                        .iter()
                        .map(|(_, view)| view.descriptor().code)
                        .collect::<Vec<_>>()
                )
            });
        assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0086", "{case}");
        assert_eq!(diagnostic.reason_key(), Some(reason), "{case}");
        if let Some(expected_line) = expected_line {
            let position = DiagnosticRenderContext::for_report(report)
                .site_position(diagnostic.primary_site())
                .expect("the package's retained source ID should resolve");
            assert_eq!(position.host_path, Some(module_source.as_path()), "{case}");
            assert_eq!(position.line, expected_line, "{case}");
        }
    };

    let reachable = "project_context_escape.reachable_executable";
    let static_body = "    if name is \"renderer\" { return \"yes\" }\n    return \"no\"";
    for (case, body, sibling) in [
        ("direct read", "    return name", ""),
        ("static-only selection", static_body, ""),
        (
            "selected value branch reads project context",
            "    return if true then name else \"no\"",
            "",
        ),
        (
            "static selection with an uncalled block-backed sibling",
            static_body,
            "other { -> String: return name }\n",
        ),
        (
            "value selection with an uncalled block-backed sibling",
            "    return if name is \"renderer\" then \"yes\" else \"no\"",
            "other { -> String: return name }\n",
        ),
    ] {
        let source = format!("@project name\n$export\n{declaration}\n{body}\n}}\n{sibling}");
        assert_escape(build(&source), case, Some(declaration), reachable);
    }

    let inactive = format!(
        r#"@project name
$export
{declaration}
    if false {{
        if name is "renderer" {{ return "yes" }}
    }}
    return "no"
}}
"#,
    );
    successful_compilation_value(build(&inactive));
    let inactive_value = format!(
        "@project name\n$export\n{declaration}\n    return if false then name else \"no\"\n}}\n",
    );
    successful_compilation_value(build(&inactive_value));

    // A skipped loop body lowers no block, so its erased conditions publish nothing.
    for selection in [
        "if name is \"renderer\" { return \"yes\" }",
        "chosen = if name is \"renderer\" then \"yes\" else \"no\"\n        return chosen",
    ] {
        for (arm, live) in [("false", false), ("true", true)] {
            let source = format!(
                "@project name\n$export\n{declaration}\n    loop {arm} {{\n        {selection}\n        break\n    }}\n    return \"no\"\n}}\n"
            );
            let result = build(&source);
            if live {
                assert_escape(result, selection, Some(declaration), reachable);
            } else {
                successful_compilation_value(result);
            }
        }
    }

    for arm in ["false", "true"] {
        let source = format!(
            r#"@project name
$export
{declaration}
    if {arm} {{
        return invoke({{:
            if name is "renderer" {{ return "yes" }}
            return "no"
        }}) catch then "failed"
    }}
    return "no"
}}
T = {{}}
invoke {{read {{-> T}} -> T: return read() }}
"#,
        );
        let result = build(&source);
        if arm == "true" {
            assert_escape(result, "formed generic callback", None, reachable);
        } else {
            successful_compilation_value(result);
        }
    }

    // The outer catch stays live while the nested route is settled by either an ordinary local
    // call or a generated call. Only the live inner route may keep the condition's provenance.
    let input = "    reading I32 = 2_147_483_647\n";
    for (protected, calm_body, setup, live) in [
        ("calm(1) < calm(2)", "value", "", false),
        ("calm(2_147_483_647) < calm(2)", "value + 1", "", true),
        (
            "pass_through(reading) is pass_through(reading)",
            "value",
            input,
            false,
        ),
        (
            "increment(reading) is increment(reading)",
            "value",
            input,
            true,
        ),
    ] {
        let source = format!(
            r#"@project name
$export
{declaration}
{setup}    flag = fail() catch {{
        recovered = {protected} catch {{
            if name is "renderer" {{ then true }}
            then false
        }}
        then recovered
    }}
    if flag {{ return "yes" }}
    return "no"
}}
fail {{ -> Bool, Error!: return! Error("test", 1) }}
calm {{value I32 -> I32: return {calm_body} }}
Item = {{}}
Whole = INTEGER
pass_through {{value Item -> Item: return value }}
increment {{value Whole -> Whole: return value + 1 }}
"#,
        );
        let result = build(&source);
        if live {
            assert_escape(result, protected, Some(declaration), reachable);
        } else {
            successful_compilation_value(result);
        }
    }

    // These declarations have no runtime HIR at the facade boundary. A static decision is
    // still a project dependency even when both surviving returns are the parameter.
    fs::write(
        installation.join("@package.moth"),
        "$export\n@view read_name\n",
    )
    .expect("re-export uninstantiated declaration");
    for (prefix, signature) in [
        ("Item = {}\n", "read_name {x Item -> Item:"),
        ("", "read_name #{x String -> String:"),
    ] {
        for condition in ["true", "name is \"renderer\""] {
            let source = format!(
                "@project name\n{prefix}$export\n{signature}\n    if {condition} {{ return x }}\n    return x\n}}\n"
            );
            let result = build(&source);
            if condition == "true" {
                successful_compilation_value(result);
            } else {
                assert_escape(
                    result,
                    signature,
                    Some(signature),
                    "project_context_escape.exported_declaration",
                );
            }
        }
    }
}

#[test]
fn exact_package_mounts_distinguish_names_builds_and_origins_without_nesting() {
    let exact = |name: &str, build: &str| {
        StablePackageIdentity::external_package(
            name.to_owned(),
            ExactPackageBuild::parse(build).expect("valid ObVer build"),
        )
        .portable_mount_path()
    };
    let name = "a".repeat(255);
    // One complete version component is a prefix of the second build's version components.
    let short_build = format!("2027.2-{}", "x".repeat(119));
    let long_build = format!("{short_build}{}", "y".repeat(129));
    assert_eq!(
        exact(&name, &long_build),
        exact(&name, &long_build.replacen("2027.2-", "2027.2.0-", 1)),
        "mounts use the canonical ObVer version, including its label"
    );
    let mounts = [
        exact(&name, &short_build),
        exact(&name, &long_build),
        exact(&name, &long_build.replace("2027.2", "2027.3")),
        exact(&name, &long_build.replace('y', "z")),
        exact(&name.replace('a', "b"), &long_build),
        exact(&name.replacen('a', "A", 1), &long_build),
        exact(&format!("{}ABC", "Ä".repeat(126)), &long_build),
        exact(&format!("{}abc", "ä".repeat(126)), &long_build),
        StablePackageIdentity::source_package(PackageOrigin::Dependency, &name)
            .portable_mount_path(),
        StablePackageIdentity::source_package(PackageOrigin::Builder, &name).portable_mount_path(),
    ];
    for (index, mount) in mounts.iter().enumerate() {
        for other in &mounts[index + 1..] {
            assert!(
                !mount.starts_with(other) && !other.starts_with(mount),
                "{mount:?} and {other:?} must have disjoint mount subtrees"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn exact_package_mount_writes_max_size_package_resource_and_js_asset() {
    for name in ["a".repeat(255), format!("{}漢", "A".repeat(252))] {
        assert_max_size_exact_package_outputs(name);
    }
}

#[cfg(unix)]
fn assert_max_size_exact_package_outputs(name: String) {
    // Use a short fixture root so this tests package mounts rather than a long TMPDIR.
    let directory = tempfile::tempdir_in("/tmp").expect("project directory");
    let root = directory
        .path()
        .canonicalize()
        .expect("canonical project root");
    let output_name = format!("_{}", "o".repeat(64 - root.as_os_str().len() - 2));
    // The final ObVer fragment would be a Windows device name without its mount framing.
    let version = format!("2027.2-{}con", "x".repeat(245));
    let installation = root.join("packages").join(&name).join(&version);
    fs::create_dir_all(&installation).expect("max-component installation");
    fs::write(
        root.join("@config.moth"),
        format!(
            "@{name}::{version} as graphics\n\n[in project_name:game]\n[in dev_output, \"{output_name}\"]\n"
        ),
    )
    .expect("app config");
    fs::write(
        root.join("@entry.moth"),
        "@graphics stylesheet, draw\n[:<link rel=\"stylesheet\" href=\"[stylesheet]\">]\nvalue = draw()\n$runtime\n[: [value]]\n",
    )
    .expect("app entry");
    fs::write(
        installation.join("@config.moth"),
        format!("[in project_name, \"{name}\"]\n[in version, \"{version}\"]\n"),
    )
    .expect("package config");
    let stylesheet_name = format!("{}.css", "p".repeat(251));
    let script_name = format!("{}.js", "s".repeat(252));
    fs::write(
        installation.join("@package.moth"),
        format!(
            "@{script_name} shade\n$export\nstylesheet #= @{stylesheet_name}\n$export\ndraw {{  -> I32:\n    return shade(4)\n}}\n"
        ),
    )
    .expect("package facade");
    let stylesheet = b"main { color: red; }\n";
    let script = b"/** @moth.sig shade {value I32 -> I32} */\nexport function shade(value) { return value + 3; }\n";
    fs::write(installation.join(&stylesheet_name), stylesheet).expect("package stylesheet");
    fs::write(installation.join(&script_name), script).expect("package JavaScript");

    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let build = successful_compilation_value(
        build_project(
            &HtmlProjectBuilder::new(),
            root.to_str().expect("UTF-8 project directory"),
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {}),
    );
    let outputs = publish_directory_build(build);
    assert_eq!(outputs.output_root, root.join(output_name));
    let mount = StablePackageIdentity::external_package(
        name,
        ExactPackageBuild::parse(&version).expect("valid ObVer build"),
    )
    .portable_mount_path();
    let stylesheet_path = Path::new("_moth/packages")
        .join(&mount)
        .join(stylesheet_name);
    let script_path = Path::new("_moth/js/_moth-packages")
        .join(&mount)
        .join(script_name);
    for (path, bytes) in [
        (&stylesheet_path, &stylesheet[..]),
        (&script_path, &script[..]),
    ] {
        let destination = outputs.output_root.join(path);
        assert_eq!(fs::read(&destination).expect("emitted asset bytes"), bytes);
        // Keep the macOS regression meaningful even when run on a host with a larger PATH_MAX.
        assert!(destination.as_os_str().len() < 1024, "{destination:?}");
    }

    let html = fs::read_to_string(outputs.output_root.join("index.html")).expect("emitted HTML");
    assert!(
        html.contains(&format!(r#"href="./{}""#, stylesheet_path.display())),
        "page should link the emitted package stylesheet"
    );
    let glue = outputs
        .written_paths
        .iter()
        .find(|path| path.starts_with("_moth/js/glue"))
        .expect("emitted JavaScript glue module");
    assert!(
        html.contains(&format!(r#"from "./{}""#, glue.display())),
        "page should import the emitted glue"
    );
    let glue_source = fs::read_to_string(outputs.output_root.join(glue)).expect("emitted glue");
    let script_from_glue = script_path
        .strip_prefix("_moth/js")
        .expect("JS output path");
    assert!(
        glue_source.contains(&format!(r#"from "../{}""#, script_from_glue.display())),
        "glue should import the emitted package JavaScript"
    );
}

fn publish_directory_build(build: BuildResult) -> WrittenBuildOutputs {
    let publication = publish_build_outputs(build, |build| {
        Ok(OutputPlan::Directory(
            build
                .directory_output_plan
                .take()
                .expect("directory build plan"),
        ))
    })
    .expect("publication must not encounter infrastructure errors");
    match publication {
        PublishedBuildOutput::Written { outputs, .. } => outputs,
        PublishedBuildOutput::Failed { reports, .. }
        | PublishedBuildOutput::FinalisationFailed { reports } => {
            panic!("directory build outputs should be written: {reports:?}")
        }
    }
}

#[cfg(unix)]
#[test]
fn selected_package_resource_output_rejection_uses_the_package_source() {
    assert_package_resource_diagnostic_source("$export\ndraw {  -> String", "draw()");
    // The project graph owns this instantiation, but the invalid path is in its package donor.
    assert_package_resource_diagnostic_source(
        "T = {}\n$export\ndraw {name T  -> String",
        "draw(\"preview\")",
    );
}

#[cfg(unix)]
fn assert_package_resource_diagnostic_source(declaration: &str, call: &str) {
    let directory = tempfile::tempdir().expect("project directory");
    let root = directory
        .path()
        .canonicalize()
        .expect("canonical project directory");
    let installation = root.join("packages/renderer/2027.2-debug");
    fs::create_dir_all(&installation).expect("renderer installation");
    fs::write(
        root.join("@config.moth"),
        "@renderer::2027.2-debug\n\n[in project_name:game]\n",
    )
    .expect("app config");
    fs::write(
        root.join("@entry.moth"),
        format!("@renderer draw\nvalue = {call}\n$runtime\n[: [value]]\n"),
    )
    .expect("app entry");
    fs::write(
        installation.join("@config.moth"),
        "[in project_name:renderer]\n[in version:2027.2-debug]\n",
    )
    .expect("package config");
    let facade = installation.join("@package.moth");
    // A quoted folder may end in a space, which reaches output planning.
    let resource_line = "    return [: [@\"theme \"/main.css]]";
    fs::write(&facade, format!("{declaration}:\n{resource_line}\n}}\n")).expect("package facade");
    fs::create_dir(installation.join("theme ")).expect("package CSS folder");
    fs::write(installation.join("theme /main.css"), "main {}").expect("package CSS");

    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let result = build_project(
        &HtmlProjectBuilder::new(),
        root.to_str().expect("UTF-8 test path"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});
    let reports = diagnosed_reports(&result);
    assert_eq!(reports.counts().errors, 1);
    assert_eq!(reports.counts().warnings, 0);
    let (report, diagnostic) = reports.iter().next().expect("resource output diagnostic");
    assert_eq!(diagnostic.descriptor().code, "MOTH-CONFIG-0001");
    assert_eq!(
        diagnostic
            .family_view::<InvalidConfigView>()
            .map(|facts| facts.reason),
        Some(InvalidConfigCode::InvalidArtefactOutputPathInvalidPathComponent),
    );
    let position = DiagnosticRenderContext::for_report(report)
        .site_position(diagnostic.primary_site())
        .expect("resource diagnostic should retain its named source");
    assert_eq!(position.host_path, Some(facade.as_path()));
    assert_eq!(position.line, resource_line);
}

#[test]
fn selected_package_cannot_shadow_its_private_project_provider() {
    for claim in ["project.moth", "project/@mod.moth"] {
        let directory = tempfile::tempdir().expect("project directory");
        let root = directory.path();
        let installation = root.join("packages/renderer/2027.2");
        let claimant = installation.join(claim);
        fs::create_dir_all(claimant.parent().expect("claim has a parent"))
            .expect("renderer installation");
        fs::write(claimant, "").expect("reserved source claim");
        fs::write(
            root.join("@config.moth"),
            "@renderer::2027.2\n\n[in project_name:game]\n",
        )
        .expect("app config");
        fs::write(root.join("@entry.moth"), "[: Entry]\n").expect("app entry");
        fs::write(
            installation.join("@config.moth"),
            "[in project_name:renderer]\n[in version:2027.2]\n",
        )
        .expect("package config");
        fs::write(installation.join("@package.moth"), "").expect("package facade");

        let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
        let result = build_project(
            &HtmlProjectBuilder::new(),
            root.to_str().expect("UTF-8 test path"),
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {});
        assert_has_invalid_config_code(&result, InvalidConfigCode::ProjectGlobalsNameReserved);
    }
}

#[test]
fn selected_package_alias_collisions_follow_config_declaration_order() {
    let directory = tempfile::tempdir().expect("project directory");
    let root = directory.path();
    let first_declaration = "@first::2027.2 as zeta";
    fs::write(
        root.join("@config.moth"),
        format!("{first_declaration}\n@second::2027.2 as alpha\n\n[in project_name:game]\n"),
    )
    .expect("app config");
    fs::write(root.join("@entry.moth"), "[: Entry]\n").expect("app entry");
    for (package, alias) in [("first", "zeta"), ("second", "alpha")] {
        fs::write(root.join(format!("{alias}.moth")), "").expect("local collision");
        let installation = root.join("packages").join(package).join("2027.2");
        fs::create_dir_all(&installation).expect("installation directory");
        fs::write(
            installation.join("@config.moth"),
            format!("[in project_name, \"{package}\"]\n[in version:2027.2]\n"),
        )
        .expect("package config");
        fs::write(installation.join("@package.moth"), "").expect("package facade");
    }

    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let result = build_project(
        &HtmlProjectBuilder::new(),
        root.to_str().expect("UTF-8 test path"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});
    let (report, diagnostic) = diagnosed_reports(&result)
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("selected root collision must be diagnosed");
    assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0006");
    let position = DiagnosticRenderContext::for_report(report)
        .site_position(diagnostic.primary_site())
        .expect("collision should point to the authored binding");
    assert_eq!(position.line, first_declaration);
}

#[test]
fn config_validation_failure_returns_config_error_before_compilation() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    // Invalid frontend syntax to prove it fails BEFORE frontend compilation
    fs::write(root.join("main.moth"), "invalid syntax;;").expect("should write source file");
    {
        let _cwd_guard = CurrentDirGuard::set_to(&root);

        let builder = FailingValidationBuilder;
        let result = build_project(
            &builder,
            "main.moth",
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {});

        assert_has_config_error(&result);
        assert!(
            rendered_error_messages(&result)
                .iter()
                .any(|message| message.contains("fake_config_error")),
            "expected fake config validation message"
        );
    }
}

#[test]
fn validated_output_settings_select_default_profile_roots() {
    let root = unused_temp_path("output_defaults");
    let config = Config::new(root.clone());
    let mut string_table = StringTable::new();
    let settings = {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
        crate::build_system::project_config::validate_directory_output_settings(
            &config,
            &mut diagnostic_strings,
        )
    }
    .expect("default output folders should validate");

    assert_eq!(settings.dev.resolved_path, root.join("_dev"));
    assert_eq!(settings.release.resolved_path, root.join("_release"));

    // The validated settings are selected by the build profile without re-resolving paths.
    assert_eq!(
        settings
            .select(
                root.clone(),
                OutputOwner {
                    builder: BuilderIdentity::html(),
                    profile: BuildProfile::Dev,
                }
            )
            .output_root,
        root.join("_dev")
    );
}

#[test]
fn validated_output_settings_normalize_configured_profile_roots() {
    let root = unused_temp_path("output_overrides");
    let mut config = Config::new(root.clone());
    config.output_roots.dev_output = Some("preview".to_owned());
    config.output_roots.release_output = Some("public".to_owned());
    let mut string_table = StringTable::new();
    let settings = {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
        crate::build_system::project_config::validate_directory_output_settings(
            &config,
            &mut diagnostic_strings,
        )
    }
    .expect("configured output folders should validate");

    assert_eq!(settings.dev.resolved_path, root.join("_preview"));
    assert_eq!(settings.release.resolved_path, root.join("_public"));
}

#[test]
fn directory_frontend_skips_separator_normalized_output_roots() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let normalized_dev_root = root.join("generated/_site");
    fs::create_dir_all(&normalized_dev_root).expect("should create normalized output root");
    fs::write(
        root.join("@config.moth"),
        r#"[in project_name:docs]
[in dev_output, "generated\\_site"]
[in release_output, "generated\\_release"]
"#,
    )
    .expect("should write config");
    fs::write(root.join("@entry.moth"), "value = 1\n").expect("should write entry module");
    fs::write(
        normalized_dev_root.join("stale.moth"),
        "value = missing_stale_value\n",
    )
    .expect("should write source-looking stale output");

    let builder = HtmlProjectBuilder::new();
    let result = build_project(
        &builder,
        root.to_str().expect("root path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});

    successful_compilation_value(result);
}

#[cfg(unix)]
#[test]
fn directory_frontend_skips_symlink_ancestor_output_aliases() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    use std::os::unix::fs::symlink;

    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let physical_output_root = root.join("generated/_site");
    fs::create_dir_all(&physical_output_root).expect("should create physical output root");
    symlink(root.join("generated"), root.join("preview"))
        .expect("should create output-root symlink alias");
    fs::write(
        root.join("@config.moth"),
        r#"[in project_name:docs]
[in dev_output, "generated\\_site"]
[in release_output, "generated\\_release"]
"#,
    )
    .expect("should write config");
    fs::write(root.join("@entry.moth"), "value = 1\n").expect("should write entry module");
    fs::write(
        physical_output_root.join("stale.moth"),
        "value = missing_stale_value\n",
    )
    .expect("should write source-looking stale output");

    let builder = HtmlProjectBuilder::new();
    let result = build_project(
        &builder,
        root.to_str().expect("root path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});

    successful_compilation_value(result);
}

#[cfg(unix)]
#[test]
fn directory_frontend_skips_symlink_aliases_to_output_descendants() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    use std::os::unix::fs::symlink;

    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let physical_output_root = root.join("generated/_site");
    let physical_output_descendant = physical_output_root.join("nested");
    fs::create_dir_all(&physical_output_descendant)
        .expect("should create physical output descendant");
    symlink(&physical_output_descendant, root.join("preview"))
        .expect("should create descendant output symlink alias");
    fs::write(
        root.join("@config.moth"),
        r#"[in project_name:docs]
[in dev_output, "generated\\_site"]
[in release_output, "generated\\_release"]
"#,
    )
    .expect("should write config");
    fs::write(root.join("@entry.moth"), "value = 1\n").expect("should write entry module");
    fs::write(
        physical_output_descendant.join("stale.moth"),
        "value = missing_stale_value\n",
    )
    .expect("should write source-looking stale output");

    let builder = HtmlProjectBuilder::new();
    let result = build_project(
        &builder,
        root.to_str().expect("root path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});

    successful_compilation_value(result);
}

#[cfg(unix)]
#[test]
fn validated_output_settings_reject_canonical_root_aliases() {
    use crate::compiler_frontend::compiler_messages::PreparedFailure;
    use std::os::unix::fs::symlink;

    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let shared_root = root.join("shared-output");
    fs::create_dir_all(&shared_root).expect("should create shared output root");
    symlink(&shared_root, root.join("_dev-alias")).expect("should create dev output alias");
    symlink(&shared_root, root.join("_release-alias")).expect("should create release output alias");

    let mut config = Config::new(root.clone());
    config.output_roots.dev_output = Some("dev-alias".to_owned());
    config.output_roots.release_output = Some("release-alias".to_owned());
    let mut string_table = StringTable::new();
    let errors = {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
        crate::build_system::project_config::validate_directory_output_settings(
            &config,
            &mut diagnostic_strings,
        )
    }
    .expect_err("canonical output-root aliases must be rejected");

    let batch = PreparedDiagnosticBatch::capture_from_root_string_table(
        DiagnosticBag::from_diagnostics(errors),
        &string_table,
        None,
        || None,
    )
    .expect("output settings should capture in the build root string domain");
    let failure = freeze_prepared_failure::<()>(PreparedFailure::Diagnosed(batch), string_table);
    let (report, view) = diagnosed_reports(&failure)
        .iter()
        .find(|(_, view)| {
            view.family_view::<InvalidConfigView>()
                .is_some_and(|facts| facts.reason == InvalidConfigCode::OutputFoldersNotDistinct)
        })
        .expect("output-folder collision should remain in the boundary report");
    let facts = view
        .family_view::<InvalidConfigView>()
        .expect("output-folder collision should retain typed config facts");
    assert_eq!(facts.reason, InvalidConfigCode::OutputFoldersNotDistinct);
    let strings = view.string_ids();
    assert_eq!(
        DiagnosticRenderContext::for_report(report)
            .string_table
            .resolve(*strings.first().expect("dev output fact should be retained")),
        "dev-alias",
    );
    assert_eq!(
        DiagnosticRenderContext::for_report(report)
            .string_table
            .resolve(
                *strings
                    .get(1)
                    .expect("release output fact should be retained")
            ),
        "release-alias",
    );
    assert!(matches!(
        view.primary_site(),
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Absent
    ));
    assert_eq!(
        view.reason_key(),
        Some("invalid_config.output_folders_not_distinct")
    );
    let rendered =
        terse::format_terse_diagnostic_view(view, DiagnosticRenderContext::for_report(report));
    assert!(
        rendered.contains("resolve to the same output root and must be distinct"),
        "canonical-alias rejection should explain the physical output-root conflict: {rendered}"
    );
}

#[test]
fn build_project_routes_invalid_page_url_style_through_typed_config_diagnostic() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create source folder");
    fs::write(
        root.join("@config.moth"),
        "[in project_name:docs]\n[in page_url_style:slashy]\n",
    )
    .expect("should write config");
    fs::write(src.join("@entry.moth"), "[:<h1>Home</h1>]\n").expect("should write home page");

    let builder = HtmlProjectBuilder::new();
    let result = build_project(
        &builder,
        root.to_str().expect("root path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});

    let (report, view) = diagnosed_reports(&result)
        .iter()
        .find(|(_, view)| {
            view.family_view::<InvalidConfigView>()
                .is_some_and(|facts| facts.reason == InvalidConfigCode::InvalidProjectSettingValue)
        })
        .expect("invalid page_url_style should remain a typed config diagnostic");
    let facts = view
        .family_view::<InvalidConfigView>()
        .expect("invalid page_url_style should retain typed config facts");
    assert_eq!(facts.reason, InvalidConfigCode::InvalidProjectSettingValue);
    let strings = view.string_ids();
    let context = DiagnosticRenderContext::for_report(report);
    assert_eq!(
        context.string_table.resolve(strings[0]),
        "slashy",
        "page_url_style rejection should report the exact invalid value",
    );
    assert_eq!(
        context.string_table.resolve(
            *strings
                .last()
                .expect("page_url_style key should be present")
        ),
        "page_url_style",
    );
}

// -------------------------
//  Output setting validation and preflight tests
// -------------------------

#[test]
fn duplicate_output_destination_causes_zero_files_written() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>A</html>")),
            ),
            OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>B</html>")),
            ),
        ],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("duplicate output path should be rejected");
    };
    assert_output_rejection(&Err(messages), "duplicate-destination");

    assert_path_missing(&root.join("index.html"));
}

#[test]
fn windows_ambiguous_output_aliases_fail_before_emission() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("page.js"),
                FileKind::Js(String::from("console.log('first');")),
            ),
            OutputFile::new(
                PathBuf::from("page.js."),
                FileKind::Js(String::from("console.log('second');")),
            ),
        ],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("Windows-normalized output aliases must fail during preflight");
    };
    assert_output_rejection(&Err(messages), "invalid-relative-output-path");
    assert_path_missing(&root.join("page.js"));
    assert_path_missing(&root.join("page.js."));
}

#[test]
fn file_ancestor_conflict_causes_zero_files_written() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("assets/app.js"),
                FileKind::Js(String::from("console.log('app');")),
            ),
            OutputFile::new(
                PathBuf::from("assets/app.js/chunk.js"),
                FileKind::Js(String::from("console.log('chunk');")),
            ),
        ],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("a file cannot contain a child output");
    };
    assert_output_rejection(&Err(messages), "file-ancestor-conflict");
    assert_path_missing(&root.join("assets"));
}

#[test]
fn file_ancestor_conflict_uses_component_boundaries_before_emission() {
    let output_paths = ["assets", "assets-keep.js", "assets/chunk.js"];
    let input_orders = [[0, 1, 2], [1, 2, 0], [2, 0, 1]];

    for order in input_orders {
        let _temp7 = tempfile::tempdir().expect("should create temp dir");
        let root = _temp7.path().to_path_buf();
        fs::create_dir_all(&root).expect("should create temp root");
        let output_files = order
            .into_iter()
            .map(|index| {
                OutputFile::new(
                    PathBuf::from(output_paths[index]),
                    FileKind::Js(format!("console.log('{index}');")),
                )
            })
            .collect();
        let project = Project {
            output_files,
            entry_pages: Vec::new(),
            cleanup_policy: generic_cleanup_policy(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        };

        let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
        let Err(messages) = result else {
            panic!("a file ancestor must be rejected regardless of lexical sibling ordering");
        };
        assert_output_rejection(&Err(messages), "file-ancestor-conflict");
        assert!(
            fs::read_dir(&root)
                .expect("output root should remain readable")
                .next()
                .is_none(),
            "component-aware preflight must reject the complete batch before emission"
        );

        fs::remove_dir_all(&root).expect("should remove temp dir");
    }
}

#[test]
fn deferred_resource_file_ancestor_conflict_stays_unhashed() {
    let _temp = tempfile::tempdir().expect("should create deferred resource fixture");
    let root = _temp.path().to_path_buf();
    let output_root = root.join("out");
    let source_path = root.join("resource.bin");
    fs::write(&source_path, [1_u8, 2, 3]).expect("should write deferred resource");

    let mut resource_inputs = ResourceInputRegistry::new();
    let source_id = resource_inputs.register_source(
        fs::canonicalize(&source_path).expect("deferred resource should canonicalize"),
    );
    let mut project = Project {
        output_files: vec![OutputFile::new(
            PathBuf::from("assets/app.js"),
            FileKind::Js(String::from("console.log('app');")),
        )],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: vec![DeferredResourceOutput {
            relative_output_path: PathBuf::from("assets/app.js/logo.bin"),
            source_id,
        }],
        resource_inputs,
    };

    let mut string_table = StringTable::new();
    let result = write_project_outputs_with_table(
        &mut project,
        &always_write_options(output_root.clone(), None),
        &mut string_table,
    );
    let Err(messages) = result else {
        panic!("a deferred resource below a file output must be rejected");
    };

    let messages = freeze_prepared_failure(messages, string_table);
    assert_output_rejection(&messages, "file-ancestor-conflict");
    assert_eq!(
        project.resource_inputs.records()[0].content(),
        ResourceContentState::Unhashed,
        "file-ancestor conflicts must occur before deferred resource IO"
    );
    assert_path_missing(&output_root);
}

#[cfg(unix)]
#[test]
fn deferred_resource_symlink_destination_conflict_stays_unhashed() {
    use std::os::unix::fs::symlink;

    let _temp = tempfile::tempdir().expect("should create deferred symlink fixture");
    let root = _temp.path().to_path_buf();
    let output_root = root.join("out");
    let real_directory = output_root.join("real");
    fs::create_dir_all(&real_directory).expect("should create real output directory");
    symlink(&real_directory, output_root.join("alias")).expect("should create output symlink");

    let source_path = root.join("resource.bin");
    fs::write(&source_path, [4_u8, 5, 6]).expect("should write deferred resource");
    let mut resource_inputs = ResourceInputRegistry::new();
    let source_id = resource_inputs.register_source(
        fs::canonicalize(&source_path).expect("deferred resource should canonicalize"),
    );
    let mut project = Project {
        output_files: vec![OutputFile::new(
            PathBuf::from("real/logo.bin"),
            FileKind::Js(String::from("console.log('builder');")),
        )],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: vec![DeferredResourceOutput {
            relative_output_path: PathBuf::from("alias/logo.bin"),
            source_id,
        }],
        resource_inputs,
    };

    let mut string_table = StringTable::new();
    let result = write_project_outputs_with_table(
        &mut project,
        &always_write_options(output_root.clone(), None),
        &mut string_table,
    );
    let Err(messages) = result else {
        panic!("canonical aliases must reject a deferred resource before emission");
    };

    let messages = freeze_prepared_failure(messages, string_table);
    assert_output_rejection(&messages, "canonical-destination-collision");
    assert_eq!(
        project.resource_inputs.records()[0].content(),
        ResourceContentState::Unhashed,
        "canonical destination conflicts must occur before deferred resource IO"
    );
    assert_path_missing(&real_directory.join("logo.bin"));
}

#[test]
fn explicit_directory_output_may_contain_child_files() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project = Project {
        output_files: vec![
            OutputFile::new(PathBuf::from("assets"), FileKind::Directory),
            OutputFile::new(
                PathBuf::from("assets/logo.png"),
                FileKind::Bytes(vec![1, 2, 3]),
            ),
        ],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    write_project_outputs(&project, &always_write_options(root.clone(), None))
        .expect("an explicit directory output should contain child files");
    assert_directory(&root.join("assets"));
    assert_eq!(
        fs::read(root.join("assets/logo.png")).expect("child output should exist"),
        vec![1, 2, 3]
    );
}

#[test]
fn file_and_directory_same_destination_is_rejected_before_writing() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("assets"),
                FileKind::Js(String::from("console.log('file');")),
            ),
            OutputFile::new(PathBuf::from("assets"), FileKind::Directory),
        ],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("a file and directory cannot claim one destination");
    };
    assert_output_rejection(&Err(messages), "duplicate-destination");
    assert_path_missing(&root.join("assets"));
}

#[test]
fn case_only_output_collision_causes_zero_files_written() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("Pages/index.html"),
                FileKind::Html(String::from("<p>one</p>")),
            ),
            OutputFile::new(
                PathBuf::from("pages/index.html"),
                FileKind::Html(String::from("<p>two</p>")),
            ),
        ],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("case-only output collisions must be rejected");
    };
    assert_output_rejection(&Err(messages), "duplicate-destination");
    assert_path_missing(&root.join("Pages"));
    assert_path_missing(&root.join("pages"));
}

#[cfg(unix)]
#[test]
fn symlinked_output_ancestor_escape_causes_zero_files_written() {
    use std::os::unix::fs::symlink;

    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let outside = _temp.path().to_path_buf();

    symlink(&outside, root.join("link")).expect("should create output symlink");

    let project = Project {
        output_files: vec![OutputFile::new(
            PathBuf::from("link/escape.js"),
            FileKind::Js(String::from("console.log('escape');")),
        )],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("symlink escapes must be rejected before writes");
    };
    assert_output_rejection(&Err(messages), "escapes-output-root");
    assert_path_missing(&outside.join("escape.js"));
}

#[cfg(unix)]
#[test]
fn symlink_alias_destinations_are_rejected_before_writing() {
    use std::os::unix::fs::symlink;

    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let real = root.join("real");
    fs::create_dir_all(&real).expect("should create real output directory");
    symlink(&real, root.join("left")).expect("should create first alias");
    symlink(&real, root.join("right")).expect("should create second alias");

    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("left/app.js"),
                FileKind::Js(String::from("console.log('left');")),
            ),
            OutputFile::new(
                PathBuf::from("right/app.js"),
                FileKind::Js(String::from("console.log('right');")),
            ),
        ],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("distinct relative paths that alias one canonical file must be rejected");
    };
    assert_output_rejection(&Err(messages), "canonical-destination-collision");
    assert_path_missing(&real.join("app.js"));
}

#[test]
fn nested_explicit_directory_outputs_may_contain_child_files() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("assets/scripts/pages/app.js"),
                FileKind::Js(String::from("console.log('app');")),
            ),
            OutputFile::new(PathBuf::from("assets/scripts/pages"), FileKind::Directory),
            OutputFile::new(PathBuf::from("assets/scripts"), FileKind::Directory),
            OutputFile::new(PathBuf::from("assets"), FileKind::Directory),
        ],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    write_project_outputs(&project, &always_write_options(root.clone(), None))
        .expect("nested explicit directories should contain child files");
    assert_eq!(
        fs::read(root.join("assets/scripts/pages/app.js")).expect("child output should exist"),
        b"console.log('app');"
    );
}

#[cfg(unix)]
#[test]
fn symlink_alias_file_ancestor_conflict_is_rejected_before_writing() {
    use std::os::unix::fs::symlink;

    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let real_file = root.join("real");
    fs::write(&real_file, "existing").expect("should create existing file ancestor");
    symlink(&real_file, root.join("alias")).expect("should create file alias");

    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("real"),
                FileKind::Js(String::from("console.log('file');")),
            ),
            OutputFile::new(
                PathBuf::from("alias/chunk.js"),
                FileKind::Js(String::from("console.log('chunk');")),
            ),
        ],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("a symlinked path below a canonical file ancestor must fail preflight");
    };
    assert_output_rejection(&Err(messages), "dangling-symlink-in-destination");
    assert_eq!(
        fs::read(&real_file).expect("existing file should remain"),
        b"existing"
    );
}

#[cfg(unix)]
#[test]
fn dangling_symlink_aliases_are_rejected_before_emission() {
    use std::os::unix::fs::symlink;

    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    symlink(root.join("real"), root.join("alias")).expect("should create dangling alias");
    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("real/app.js"),
                FileKind::Js(String::from("console.log('real');")),
            ),
            OutputFile::new(
                PathBuf::from("alias/app.js"),
                FileKind::Js(String::from("console.log('alias');")),
            ),
        ],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };
    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("dangling symlink should be rejected");
    };
    assert_output_rejection(&Err(messages), "dangling-symlink-in-destination");
    assert_path_missing(&root.join("real/app.js"));

    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    symlink(root.join("real"), root.join("alias")).expect("should create dangling alias");
    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("real"),
                FileKind::Js(String::from("console.log('file');")),
            ),
            OutputFile::new(
                PathBuf::from("alias/chunk.js"),
                FileKind::Js(String::from("console.log('chunk');")),
            ),
        ],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };
    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("dangling symlink directory should be rejected");
    };
    assert_output_rejection(&Err(messages), "dangling-symlink-in-destination");
    assert_path_missing(&root.join("real"));
}

#[cfg(unix)]
#[test]
fn directory_output_root_symlink_escape_causes_zero_files_written() {
    use std::os::unix::fs::symlink;

    for (_case_name, target_name) in [("sibling", "outside"), ("entry", "src")] {
        let _tmp_root = tempfile::tempdir().expect("should create temp dir");
        let root = _tmp_root.path().to_path_buf();
        let _temp8 = tempfile::tempdir().expect("should create temp dir");
        let outside = _temp8.path().to_path_buf();
        let entry_root = root.join("src");
        let output_root = root.join("dev");
        fs::create_dir_all(&entry_root).expect("should create entry root");
        fs::create_dir_all(&outside).expect("should create outside root");
        if target_name == "src" {
            symlink(&entry_root, &output_root).expect("should create entry-root symlink");
        } else {
            symlink(&outside, &output_root).expect("should create sibling symlink");
        }

        let owner = OutputOwner {
            builder: BuilderIdentity::html(),
            profile: BuildProfile::Dev,
        };
        let project = Project {
            output_files: vec![OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>symlink</html>")),
            )],
            entry_pages: vec![PathBuf::from("index.html")],
            cleanup_policy: generic_cleanup_policy(),
            deferred_resources: Vec::new(),
            resource_inputs: ResourceInputRegistry::new(),
        };
        let options = WriteOptions {
            output_plan: OutputPlan::Directory(ValidatedOutputPlan {
                output_root: output_root.clone(),
                project_root: root.clone(),
                owner,
                setting_span: None,
            }),
            write_mode: WriteMode::AlwaysWrite,
        };

        let result = write_project_outputs(&project, &options);
        let Err(messages) = result else {
            panic!(
                "directory output roots must reject symlink targets outside their validated boundary"
            );
        };
        assert_output_rejection(&Err(messages), "output-root-not-inside-project");
        assert_path_missing(&outside.join("index.html"));
        assert_path_missing(&entry_root.join("index.html"));
        assert!(
            fs::symlink_metadata(&output_root)
                .expect("output symlink should remain")
                .file_type()
                .is_symlink()
        );

        fs::remove_dir_all(&outside).expect("should remove target root");
    }
}

#[test]
fn invalid_later_output_path_causes_zero_files_written() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();

    let project = Project {
        output_files: vec![
            OutputFile::new(
                PathBuf::from("index.html"),
                FileKind::Html(String::from("<html>Home</html>")),
            ),
            OutputFile::new(
                PathBuf::from("../escape.js"),
                FileKind::Js(String::from("x")),
            ),
        ],
        entry_pages: Vec::new(),
        cleanup_policy: generic_cleanup_policy(),
        deferred_resources: Vec::new(),
        resource_inputs: ResourceInputRegistry::new(),
    };

    let result = write_project_outputs(&project, &always_write_options(root.clone(), None));
    let Err(messages) = result else {
        panic!("invalid later path should be rejected");
    };
    assert_output_rejection(&Err(messages), "invalid-relative-output-path");

    assert_path_missing(&root.join("index.html"));
}

#[test]
fn empty_directory_output_setting_is_rejected() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create source folder");
    fs::write(
        root.join("@config.moth"),
        "[in project_name:docs]\n[in dev_output, \"\"]\n",
    )
    .expect("should write config");
    fs::write(src.join("@entry.moth"), "[:<h1>Home</h1>]\n").expect("should write home page");

    let builder = HtmlProjectBuilder::new();
    let result = build_project(
        &builder,
        root.to_str().expect("root path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});

    assert_has_invalid_config_code(&result, InvalidConfigCode::InvalidOutputFolderEmpty);
}

#[test]
fn absolute_output_setting_is_rejected() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create source folder");
    fs::write(
        root.join("@config.moth"),
        "[in project_name:docs]\n[in dev_output:/absolute/path]\n",
    )
    .expect("should write config");
    fs::write(src.join("@entry.moth"), "[:<h1>Home</h1>]\n").expect("should write home page");

    let builder = HtmlProjectBuilder::new();
    let result = build_project(
        &builder,
        root.to_str().expect("root path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});

    assert_has_invalid_config_code(
        &result,
        InvalidConfigCode::InvalidOutputFolderAbsolutePathWithFolder,
    );
}

#[test]
fn hidden_output_inside_source_root_is_accepted_and_visible_output_is_rejected() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    fs::write(root.join("@entry.moth"), "[:<h1>Home</h1>]\n").expect("should write home page");

    let write_config = |dev_output: &str| {
        fs::write(
            root.join("@config.moth"),
            format!("[in project_name:docs]\n[in dev_output, \"{dev_output}\"]\n"),
        )
        .expect("should write config");
    };

    write_config("generated/_site");
    let builder = HtmlProjectBuilder::new();
    let build = successful_compilation_value(
        build_project(
            &builder,
            root.to_str().expect("root path should be valid UTF-8"),
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {}),
    );
    assert_eq!(
        build
            .directory_output_plan
            .as_ref()
            .expect("directory build should carry an output plan")
            .output_root,
        root.join("generated/_site"),
        "a hidden output root inside the selected source root is allowed"
    );

    write_config("generated/site");
    let result = build_project(
        &builder,
        root.to_str().expect("root path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});
    assert_has_invalid_config_code(
        &result,
        InvalidConfigCode::InvalidOutputFolderVisiblePathWithFolder,
    );
}

#[test]
fn identical_dev_and_release_folders_are_rejected() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create source folder");
    fs::write(
        root.join("@config.moth"),
        "[in project_name:docs]\n[in dev_output:output]\n[in release_output:output]\n",
    )
    .expect("should write config");
    fs::write(src.join("@entry.moth"), "[:<h1>Home</h1>]\n").expect("should write home page");

    let builder = HtmlProjectBuilder::new();
    let result = build_project(
        &builder,
        root.to_str().expect("root path should be valid UTF-8"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});

    assert_has_invalid_config_code(&result, InvalidConfigCode::OutputFoldersNotDistinct);
}

#[test]
fn valid_distinct_output_folders_resolve_to_hidden_roots() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    fs::write(
        root.join("@config.moth"),
        "[in project_name:docs]\n[in dev_output:dev]\n[in release_output:release]\n",
    )
    .expect("should write config");
    fs::write(root.join("@entry.moth"), "[:<h1>Home</h1>]\n").expect("should write home page");

    let builder = HtmlProjectBuilder::new();
    let build_result = successful_compilation_value(
        build_project(
            &builder,
            root.to_str().expect("root path should be valid UTF-8"),
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {}),
    );

    assert_eq!(
        build_result
            .directory_output_plan
            .as_ref()
            .expect("directory build should carry an output plan")
            .output_root,
        root.join("_dev")
    );
}

#[cfg(unix)]
#[test]
fn late_output_failure_keeps_authored_setting_source_owner() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    fs::create_dir_all(&root).expect("should create source root");
    fs::write(
        root.join("@config.moth"),
        "[in project_name:docs]\n[in dev_output:dev]\n[in release_output:release]\n",
    )
    .expect("should write config");
    fs::write(
        root.join("@entry.moth"),
        "value ~= \"hello\"\n\
         result ~= \"unset\"\n\
         \n\
         if value {\n\
             case \"one\": ~result = \"one\"\n\
             case \"one\": ~result = \"one\"\n\
             else: ~result = \"other\"\n\
         }\n\
         [:<h1>Home</h1>]\n",
    )
    .expect("should write warning-producing home page");

    let builder = HtmlProjectBuilder::new();
    let first_build = successful_compilation_value(
        build_project(
            &builder,
            root.to_str().expect("project path should be valid UTF-8"),
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {}),
    );
    let first_plan = first_build
        .directory_output_plan
        .clone()
        .expect("directory build should carry an output plan");
    write_project_outputs(
        &first_build.project,
        &WriteOptions {
            output_plan: OutputPlan::Directory(first_plan),
            write_mode: WriteMode::AlwaysWrite,
        },
    )
    .expect("first build should create its manifest");
    let Ok(CompilationOutcome::Success {
        warnings: Some(warnings),
        ..
    }) = first_build.finish_output(Ok(()))
    else {
        panic!("the source should stage a warning before output finalization");
    };
    assert!(
        warnings.counts().warnings > 0,
        "the source fixture must produce a warning before output failure is tested"
    );

    let mut second_build = successful_compilation_value(
        build_project(
            &builder,
            root.to_str().expect("project path should be valid UTF-8"),
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {}),
    );
    let second_plan = second_build
        .directory_output_plan
        .clone()
        .expect("second build should carry an output plan");
    let setting_span = second_plan
        .setting_span
        .expect("validated output plan should retain its authored setting span");
    let mut output_string_table = StringTable::new();
    let late_messages = write_project_outputs_with_table(
        &mut second_build.project,
        &WriteOptions {
            output_plan: OutputPlan::Directory(ValidatedOutputPlan {
                output_root: second_plan.output_root.clone(),
                project_root: second_plan.project_root.clone(),
                owner: OutputOwner {
                    builder: BuilderIdentity::test(),
                    profile: BuildProfile::Dev,
                },
                setting_span: Some(setting_span),
            }),
            write_mode: WriteMode::AlwaysWrite,
        },
        &mut output_string_table,
    )
    .expect_err("a foreign output owner should produce a late diagnostic");

    let reports = match second_build.finish_output(Err(late_messages)) {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { .. }) => {
            panic!("late output diagnostic unexpectedly finalized successfully")
        }
        Err(errors) => panic!("late output diagnostic should not be infrastructure: {errors:?}"),
    };
    assert_eq!(
        reports.counts().warnings,
        0,
        "late output failure must discard staged frontend warnings"
    );
    let (report, view) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("late output diagnostic should remain");

    assert!(
        matches!(
            view.primary_site(),
            crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Local(span)
                if span == setting_span
        ),
        "late output diagnostic should retain the authored setting span"
    );
    let context = DiagnosticRenderContext::for_report(report);
    let position = context
        .site_position(view.primary_site())
        .expect("late output diagnostic should retain its project source owner");
    assert!(
        position.path.ends_with("@config.moth"),
        "late output diagnostic should render its authored config path: {:?}",
        position.path
    );
    let result: CompilationResult<()> = Ok(CompilationOutcome::Diagnosed(reports));
    let rendered = terse::format_terse_compilation_result(&result);
    assert!(
        rendered.iter().all(|line| !line.contains("MOTH-RULE-0022")),
        "late output failure must not render the staged warning: {rendered:?}"
    );
    assert!(
        rendered.iter().any(|line| line.contains("@config.moth")),
        "late output diagnostic should render its authored config path: {rendered:?}"
    );
}

#[test]
fn first_dev_and_release_builds_create_independent_owned_manifests() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    fs::write(
        root.join("@config.moth"),
        "[in project_name:docs]\n[in dev_output:dev]\n[in release_output:release]\n",
    )
    .expect("should write config");
    fs::write(root.join("@entry.moth"), "[:<h1>Home</h1>]\n").expect("should write home page");

    let builder = HtmlProjectBuilder::new();
    let dev_build = successful_compilation_value(
        build_project(
            &builder,
            root.to_str().expect("root path should be valid UTF-8"),
            &[],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {}),
    );
    let dev_plan = dev_build
        .directory_output_plan
        .clone()
        .expect("directory build should carry its output plan");
    write_project_outputs(
        &dev_build.project,
        &WriteOptions {
            output_plan: OutputPlan::Directory(dev_plan),
            write_mode: WriteMode::AlwaysWrite,
        },
    )
    .expect("first dev build should write its manifest");

    let dev_manifest = fs::read_to_string(root.join("_dev/.moth_manifest"))
        .expect("dev manifest should exist after the first build");
    assert!(dev_manifest.contains("# profile: dev"));
    assert_path_missing(&root.join("_release/.moth_manifest"));

    let release_build = successful_compilation_value(
        build_project(
            &builder,
            root.to_str().expect("root path should be valid UTF-8"),
            &[Flag::Release],
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {}),
    );
    let release_plan = release_build
        .directory_output_plan
        .clone()
        .expect("release build should carry its output plan");
    write_project_outputs(
        &release_build.project,
        &WriteOptions {
            output_plan: OutputPlan::Directory(release_plan),
            write_mode: WriteMode::AlwaysWrite,
        },
    )
    .expect("first release build should write its manifest");

    let release_manifest = fs::read_to_string(root.join("_release/.moth_manifest"))
        .expect("release manifest should exist after the first build");
    assert!(release_manifest.contains("# profile: release"));
}

use crate::compiler_tests::test_fs::{assert_directory, assert_path_missing};
use crate::compiler_tests::test_support::unused_temp_path;
