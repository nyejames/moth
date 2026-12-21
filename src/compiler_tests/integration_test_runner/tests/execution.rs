//! Integration execution regressions over real source and the existing build/runtime harness.
//!
//! Owns panic bookkeeping and the synthetic-start contract across frontend, target validation
//! and emitted projects. Backend-local bootstrap shape tests remain with the HTML builder.

use super::super::assertions::{
    RuntimeEvent, execute_html_harness_for_test, validate_success_result,
};
use super::super::execution::{
    execute_test_case, execute_test_case_with_completion_hook, panic_case_result,
};
use super::super::types::{GoldenExpectation, RenderedOutputExpectation};
use super::super::{
    BackendId, CaseExecutionResult, FailureKind, SuccessExpectation, TestCaseSpec,
    WarningExpectation,
};
use super::synthetic_build_results::success_test_case;
use crate::backends::js::ENTRY_FAILURE_NOTICE;
use crate::build_system::BuildProfile;
use crate::build_system::backend_build_context::BackendBuildContext;
use crate::build_system::build::{
    BackendBuilder, BackendInvocationFailure, BuildResult, BuilderSelection, FileKind, Project,
    ProjectCompilation, build_project,
};
use crate::build_system::create_project_modules::{
    ProjectFrontendCompilation, compile_project_frontend,
};
use crate::builder_surface::{BuilderSurface, PackageOrigin};
use crate::compiler_frontend::Flag;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_errors::{CompilationOutcome, CompilationResult};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
use crate::compiler_frontend::compiler_messages::DiagnosticSeverity;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet;
use crate::compiler_frontend::compiler_messages::render::{
    DiagnosticRenderContext,
    dev_server::render_compilation_result_html,
    terse::{self, format_terse_diagnostic_reports},
};
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionOrigin};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::hir::utils::terminator_targets;
use crate::compiler_frontend::module_compilation::Module;
use crate::compiler_frontend::source::line_index::LinePosition;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::compiler_tests::test_support::frontend_test_style_directives;
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use crate::projects::html_project::js_path::RELEASE_ENTRY_FAILURE_NOTICE;
use crate::projects::settings::{Config, ProjectConfigError};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tempfile::TempDir;

fn expect_success_with_warnings<T>(
    result: CompilationResult<T>,
) -> (T, Option<DiagnosticReportSet>) {
    match result {
        Ok(CompilationOutcome::Success { value, warnings }) => (value, warnings),
        Ok(CompilationOutcome::Diagnosed(reports)) => {
            panic!(
                "expected successful compilation:\n{}",
                format_terse_diagnostic_reports(&reports).join("\n")
            )
        }
        Err(errors) => panic!("compilation infrastructure failed: {errors:?}"),
    }
}

fn expect_diagnosed<T>(result: CompilationResult<T>) -> DiagnosticReportSet {
    match result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { .. }) => panic!("expected diagnosed compilation"),
        Err(errors) => panic!("compilation infrastructure failed: {errors:?}"),
    }
}

#[test]
fn panic_execution_results_use_generic_compiler_bug_text_for_unknown_payloads() {
    let result = panic_case_result(Box::new("boom".to_string()));
    assert!(!result.passed);
    let panic_message = result
        .panic_message
        .expect("panic result should include a message");
    assert!(panic_message.contains("Compiler bug"), "{panic_message}");
    assert!(!panic_message.contains("boom"), "{panic_message}");
    assert!(result.failure_reason.is_some());
}

#[test]
fn panic_execution_result_has_harness_failed_kind() {
    let result = panic_case_result(Box::new("boom".to_string()));
    assert!(!result.passed);
    assert_eq!(result.failure_kind, Some(FailureKind::HarnessFailed));
}

#[derive(Clone, Copy)]
enum BuilderPanic {
    CompilerBug,
    Plain,
}

struct PanickingBackendBuilder {
    panic: BuilderPanic,
    surface_reached: Arc<AtomicBool>,
    dropped: Arc<AtomicBool>,
}

impl Drop for PanickingBackendBuilder {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::Release);
    }
}

impl BackendBuilder for PanickingBackendBuilder {
    type Error = std::convert::Infallible;
    fn build_backend(
        &self,
        _project_compilation: ProjectCompilation,
        _config: &Config,
        _build_profile: BuildProfile,
        _flags: &[Flag],
        _context: &mut BackendBuildContext<'_>,
    ) -> Result<Project, BackendInvocationFailure<Self::Error>> {
        unreachable!("frontend_surface panics before backend construction")
    }

    fn validate_project_config(
        &self,
        _config: &Config,
        _strings: &mut DiagnosticStringBuilder<'_>,
    ) -> Result<(), ProjectConfigError> {
        unreachable!("frontend_surface panics before project-config validation")
    }

    fn frontend_surface(&self) -> BuilderSurface {
        self.surface_reached.store(true, Ordering::Release);
        match self.panic {
            BuilderPanic::CompilerBug => crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "integration test backend builder panic marker"
            ),
            BuilderPanic::Plain => panic!("plain integration test backend builder panic"),
        }
    }
}

struct PanickingBuilderObservations {
    surface_reached: Arc<AtomicBool>,
    builder_dropped: Arc<AtomicBool>,
    after_drop_hook_observed_drop: Arc<AtomicBool>,
}

fn execute_with_panicking_builder(
    case: &TestCaseSpec,
    panic: BuilderPanic,
) -> (CaseExecutionResult, PanickingBuilderObservations) {
    let surface_reached = Arc::new(AtomicBool::new(false));
    let builder_dropped = Arc::new(AtomicBool::new(false));
    let after_drop_hook_observed_drop = Arc::new(AtomicBool::new(false));
    let builder_selection = BuilderSelection::new(PanickingBackendBuilder {
        panic,
        surface_reached: Arc::clone(&surface_reached),
        dropped: Arc::clone(&builder_dropped),
    });
    let result = execute_test_case_with_completion_hook(case, builder_selection, {
        let builder_dropped = Arc::clone(&builder_dropped);
        let after_drop_hook_observed_drop = Arc::clone(&after_drop_hook_observed_drop);
        move || {
            after_drop_hook_observed_drop
                .store(builder_dropped.load(Ordering::Acquire), Ordering::Release);
        }
    });

    (
        result,
        PanickingBuilderObservations {
            surface_reached,
            builder_dropped,
            after_drop_hook_observed_drop,
        },
    )
}

#[test]
fn backend_builder_panics_become_harness_failures_after_worker_drop() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let fixture = EntryFixture::new("[:static-entry]\n", true);
    let mut case = success_test_case(BackendId::Html, output_expectation("unused"));
    case.entry_path = fixture.entry.clone();
    case.fixture_root = fixture.directory.path().to_path_buf();

    let (compiler_bug_result, compiler_bug_observations) =
        execute_with_panicking_builder(&case, BuilderPanic::CompilerBug);
    assert!(!compiler_bug_result.passed);
    assert_eq!(
        compiler_bug_result.failure_kind,
        Some(FailureKind::HarnessFailed)
    );
    let compiler_bug_message = compiler_bug_result
        .panic_message
        .as_deref()
        .expect("compiler-bug panic should have a structured rendering");
    assert!(compiler_bug_message.contains("Stage: Backend lowering"));
    assert!(
        compiler_bug_message.contains("integration test backend builder panic marker"),
        "{compiler_bug_message}"
    );
    assert_eq!(
        compiler_bug_result.failure_reason.as_deref(),
        Some("The compiler panicked while running this case.")
    );
    assert!(
        compiler_bug_observations
            .surface_reached
            .load(Ordering::Acquire),
        "the test backend's earliest builder method must be reached"
    );
    assert!(
        compiler_bug_observations
            .builder_dropped
            .load(Ordering::Acquire),
        "the worker-owned backend builder must be dropped before returning"
    );
    assert!(
        compiler_bug_observations
            .after_drop_hook_observed_drop
            .load(Ordering::Acquire),
        "the completion hook must observe the dropped builder"
    );

    let (plain_panic_result, plain_panic_observations) =
        execute_with_panicking_builder(&case, BuilderPanic::Plain);
    assert!(!plain_panic_result.passed);
    assert_eq!(
        plain_panic_result.failure_kind,
        Some(FailureKind::HarnessFailed)
    );
    assert_eq!(
        plain_panic_result.panic_message.as_deref(),
        Some("Compiler bug while running this case; details were emitted by the panic hook.")
    );
    assert_eq!(
        plain_panic_result.failure_reason.as_deref(),
        Some("The compiler panicked while running this case.")
    );
    assert!(
        plain_panic_observations
            .surface_reached
            .load(Ordering::Acquire)
    );
    assert!(
        plain_panic_observations
            .builder_dropped
            .load(Ordering::Acquire)
    );
    assert!(
        plain_panic_observations
            .after_drop_hook_observed_drop
            .load(Ordering::Acquire)
    );
}

/// The same root body is compiled as a directory module or an explicitly selected single file.
struct EntryFixture {
    directory: TempDir,
    entry: PathBuf,
    root_source: PathBuf,
}

impl EntryFixture {
    fn new(source: &str, directory_entry: bool) -> Self {
        let directory = tempfile::tempdir().expect("should create entry fixture");
        let source_root = directory.path().join("src");
        fs::create_dir(&source_root).expect("should create source directory");
        fs::write(
            source_root.join("@config.moth"),
            "project #= (name = \"entry_contract\")\nhtml #= ()\n",
        )
        .expect("should write directory config");
        // The existing runtime harness owns index.html plus root page.js/page.wasm.
        // @entry.moth is the authored root spelling; selection still dispatches by file path.
        let root_source = source_root.join("@entry.moth");
        fs::write(&root_source, source).expect("should write authored root");
        let entry = if directory_entry {
            source_root
        } else {
            root_source.clone()
        };
        Self {
            directory,
            entry,
            root_source,
        }
    }

    fn select_ordinary_page_file(&mut self) {
        let ordinary_page = self.root_source.with_file_name("page.moth");
        fs::copy(&self.root_source, &ordinary_page).expect("should copy root into ordinary page");
        self.entry = ordinary_page;
    }

    fn frontend(&self) -> ProjectFrontendCompilation {
        let mut builder_surface = BuilderSurface::with_mandatory_core();
        match self.try_frontend_with_surface(&mut builder_surface) {
            Ok(CompilationOutcome::Success { value, .. }) => value,
            Ok(CompilationOutcome::Diagnosed(reports)) => {
                let rendered = terse::format_terse_diagnostic_reports(&reports);
                let source =
                    fs::read_to_string(&self.root_source).expect("fixture source must exist");
                panic!(
                    "entry source must compile: {}\nsource:\n{source}\ndiagnostics:\n{}",
                    self.entry.display(),
                    rendered.join("\n"),
                );
            }
            Err(errors) => panic!("entry frontend infrastructure failure: {errors:?}"),
        }
    }

    fn try_frontend_with_surface(
        &self,
        builder_surface: &mut BuilderSurface,
    ) -> CompilationResult<ProjectFrontendCompilation> {
        let mut config = Config::new(self.entry.clone());
        // This config-free compiler seam consumes settings rather than loading `@config.moth`.
        config.project_name = "entry_contract".to_owned();

        let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
        compile_project_frontend(
            &mut config,
            None,
            &frontend_test_style_directives(),
            builder_surface,
            &mut warning_owner,
        )
    }

    fn html_frontend(&self) -> ProjectFrontendCompilation {
        let mut config = Config::new(self.entry.clone());
        config.project_name = "entry_contract".to_owned();

        let builder = HtmlProjectBuilder::new();
        let style_directives = StyleDirectiveRegistry::built_ins();
        let mut builder_surface = builder.frontend_surface();
        let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
        let result = compile_project_frontend(
            &mut config,
            None,
            &style_directives,
            &mut builder_surface,
            &mut warning_owner,
        );
        match result {
            Ok(CompilationOutcome::Success { value, .. }) => value,
            Ok(CompilationOutcome::Diagnosed(reports)) => {
                let rendered = terse::format_terse_diagnostic_reports(&reports);
                panic!(
                    "HTML entry source must compile: {}\ndiagnostics:\n{}",
                    self.entry.display(),
                    rendered.join("\n"),
                );
            }
            Err(errors) => panic!("HTML entry frontend infrastructure failure: {errors:?}"),
        }
    }

    fn build_result(&self, flags: &[Flag]) -> CompilationResult<BuildResult> {
        let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
        let builder_selection = BuilderSelection::new(HtmlProjectBuilder::new());
        match build_project(
            builder_selection.backend.as_ref(),
            self.entry.to_str().expect("fixture entry should be UTF-8"),
            flags,
            &BuildConfigInputSet::new(),
            &mut discovery_stops,
        )
        .unwrap_or_else(|never| match never {})
        {
            Ok(CompilationOutcome::Success { value, .. }) => value.finish_output(Ok(())),
            result => result,
        }
    }

    fn build_with_warnings(&self, flags: &[Flag]) -> (BuildResult, Option<DiagnosticReportSet>) {
        expect_success_with_warnings(self.build_result(flags))
    }

    fn build(&self, flags: &[Flag]) -> BuildResult {
        self.build_with_warnings(flags).0
    }
}

fn start_function(module: &Module) -> Option<&HirFunction> {
    let hir = &module.executable.hir;
    hir.functions.iter().find(|function| {
        hir.function_origins.get(&function.id) == Some(&HirFunctionOrigin::EntryStart)
    })
}
#[track_caller]
fn assert_start_result(module: &Module, fallible: bool) {
    let start = start_function(module).expect("successful frontend should contain entry start");
    let types = &module.executable.type_environment;
    assert_eq!(
        start
            .return_contract
            .ordinary()
            .expect("start fixture is ordinary")
            .error()
            .is_some(),
        fallible
    );
    assert_eq!(
        start
            .return_contract
            .ordinary()
            .expect("start fixture is ordinary")
            .success()
            .len(),
        1
    );
    let success_type = start
        .return_contract
        .ordinary()
        .expect("start fixture is ordinary")
        .success()[0];
    assert_eq!(
        types.collection_element_type(success_type),
        Some(builtin_type_ids::STRING)
    );
    let hir = &module.executable.hir;
    let mut pending = vec![start.entry];
    let mut visited = Vec::new();
    let mut reaches_error = false;
    let mut reaches_success = false;
    while let Some(block_id) = pending.pop() {
        if visited.contains(&block_id) {
            continue;
        }
        visited.push(block_id);
        let terminator = &hir.blocks[block_id.0 as usize].terminator;
        match terminator {
            HirTerminator::ReturnError(_) => reaches_error = true,
            HirTerminator::Return(values) => {
                assert_eq!(
                    hir.expressions.values(*values).len(),
                    1,
                    "start must return its fragment collection"
                );
                reaches_success = true;
            }
            _ => {}
        }
        pending.extend(terminator_targets(terminator));
    }
    assert_eq!(reaches_error, fallible);
    assert!(
        reaches_success,
        "start must retain the fragment-collection success return"
    );
}

fn output_expectation(text: &str) -> SuccessExpectation {
    SuccessExpectation {
        warnings: WarningExpectation::Forbid,
        success_contract: None,
        artifact_assertions: Vec::new(),
        golden: GoldenExpectation::default(),
        rendered_output: RenderedOutputExpectation {
            contains_exactly_once: vec![text.to_owned()],
            ..Default::default()
        },
        artifacts_must_not_exist: Vec::new(),
    }
}

#[test]
fn synthetic_single_file_registered_html_package_matches_directory_build() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for (entry_mode, directory_entry, ordinary_page_entry) in [
        ("directory", true, false),
        ("selected @entry.moth", false, false),
        ("selected page.moth", false, true),
    ] {
        let mut fixture = EntryFixture::new(
            "@core/html p, canvas\n\
             @core/css center\n\
             @wrappers draw\n\
             [p, center: source-package-wrapper]\n\
             [canvas:\n\
                 [in id:game_canvas]\n\
             ]\n\
             result = draw(\"game_canvas\")!\n\
             $runtime\n[:[result]]\n",
            directory_entry,
        );
        if ordinary_page_entry {
            fixture.select_ordinary_page_file();
        }
        fs::write(
            fixture.directory.path().join("src/wrappers.moth"),
            "@builder/web/canvas get_canvas, context_2d, Canvas2d, set_fill_style, fill_rect\n\
             @labels marker\n\
             paint {drawing ~Canvas2d :\n\
                 set_fill_style(~drawing, \"#202020\")\n\
                 fill_rect(~drawing, 0.0, 0.0, 10.0, 10.0)\n\
             }\n\
             draw {id String  -> String, Error!:\n\
                 element = get_canvas(id)!\n\
                 drawing ~= context_2d(element)!\n\
                 paint(~drawing)\n\
                 return marker\n\
             }\n",
        )
        .expect("should write canvas helper module");
        fs::write(
            fixture.directory.path().join("src/labels.moth"),
            "marker #String = \"remapped-label\"\n",
        )
        .expect("should write source dependency");
        fs::write(
            fixture.directory.path().join("src/unused.moth"),
            "@missing/unreferenced Missing\n",
        )
        .expect("should write unreferenced source with a missing dependency");

        let frontend = fixture.html_frontend();
        assert!(!frontend.has_diagnosed_or_blocked());
        assert_eq!(
            frontend.project.structure.nodes().len(),
            1,
            "{entry_mode}: the selected page and its ordinary source dependencies belong to one consumer module"
        );
        assert_eq!(
            frontend.project.successful_module_views().count(),
            1,
            "the consumer graph must not absorb the source-backed @core/html package"
        );
        let html_package = frontend
            .source_packages
            .iter()
            .find(|package| package.package_prefix() == "core/html")
            .expect("the registered HTML source package should publish separately");
        assert!(
            html_package
                .boundary
                .successful_artefacts_in_module_id_order()
                .any(|artefact| {
                    artefact.module.metadata.entry.is_none() && artefact.support_interface.is_some()
                }),
            "the HTML package facade must remain in its own compilation boundary"
        );
        let source_root = fs::canonicalize(fixture.directory.path().join("src"))
            .expect("source root should canonicalize");
        let project_sources = frontend
            .project_source_database
            .as_ref()
            .expect("project consumer should retain its source inventory");
        assert!(
            project_sources.iter().all(|slot| slot
                .canonical_os_path
                .as_deref()
                .is_some_and(|path| path.starts_with(&source_root))),
            "the synthetic consumer source inventory must stay below the selected source root"
        );
        assert_eq!(
            project_sources.iter().any(|slot| slot
                .canonical_os_path
                .as_deref()
                .is_some_and(|path| path.ends_with("unused.moth"))),
            directory_entry,
            "directory inventory sees the orphan, while bounded single-file discovery excludes it"
        );
        assert_eq!(
            project_sources
                .iter()
                .any(
                    |slot| slot.canonical_os_path.as_deref().is_some_and(|path| {
                        path.file_name().and_then(|name| name.to_str()) == Some("page.moth")
                    })
                ),
            ordinary_page_entry,
            "{entry_mode}: bounded single-file inventory includes only its selected ordinary page"
        );
        assert_eq!(
            project_sources.iter().any(|slot| slot
                .canonical_os_path
                .as_deref()
                .is_some_and(|path| path.ends_with("@entry.moth"))),
            !ordinary_page_entry || directory_entry,
            "{entry_mode}: an unselected @entry.moth stays outside ordinary-file discovery"
        );

        let built = fixture.build(&[]);
        let html = built
            .project
            .output_files
            .iter()
            .find_map(|output| {
                if let FileKind::Html(html) = output.file_kind() {
                    Some(html)
                } else {
                    None
                }
            })
            .expect("registered HTML package should emit a page");
        assert!(html.contains("source-package-wrapper"));
        assert!(html.contains("text-align: center"));
        assert!(html.contains("<canvas id=\"game_canvas\""));
        assert!(html.contains("<script type=\"importmap\">"));
        let canvas_glue_is_emitted = built.project.output_files.iter().any(|output| {
            if let FileKind::Js(script) = output.file_kind() {
                script.contains("getCanvas as __moth_external_fn")
                    && script.contains("context2d as __moth_external_fn")
                    && script.contains("setFillStyle as __moth_external_fn")
                    && script.contains("fillRect as __moth_external_fn")
            } else {
                false
            }
        });
        assert!(
            canvas_glue_is_emitted,
            "the reachable canvas helper functions must select their browser runtime bindings"
        );
    }
}

#[test]
fn synthetic_single_file_moth_template_uses_implicit_html_package() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for (entry_mode, ordinary_page_entry) in [
        ("selected @entry.moth", false),
        ("selected page.moth", true),
    ] {
        let mut fixture = EntryFixture::new(
            "intro #= @docs/intro.mtf\n\
             [$html: [intro]]\n",
            false,
        );
        if ordinary_page_entry {
            fixture.select_ordinary_page_file();
        }
        let docs = fixture.directory.path().join("src/docs");
        fs::create_dir_all(&docs).expect("should create Moth template directory");
        fs::write(
            docs.join("intro.mtf"),
            "[p, $raw:implicit HTML package from MTF]\n",
        )
        .expect("should write Moth template using the implicit HTML helper");

        let frontend = fixture.html_frontend();
        assert!(
            frontend
                .source_packages
                .iter()
                .any(|package| package.package_prefix() == "core/html"),
            "{entry_mode}: the Moth template's helper provider publishes as a separate package"
        );

        let built = fixture.build(&[]);
        let html = built
            .project
            .output_files
            .iter()
            .find_map(|output| {
                if let FileKind::Html(html) = output.file_kind() {
                    Some(html)
                } else {
                    None
                }
            })
            .expect("the selected source should emit an HTML page");
        assert!(
            html.contains("<p style=\"\">implicit HTML package from MTF</p>"),
            "{entry_mode}: the implicitly bound Moth template should fold into the page: {html}"
        );
    }
}

fn assert_reserved_package_root_claim(
    fixture: &EntryFixture,
    local_file: &str,
    expected_root: &str,
    scenario: &str,
) {
    assert_reserved_package_claim_reports(
        expect_diagnosed(fixture.build_result(&[])),
        local_file,
        expected_root,
        scenario,
    );
}

fn assert_reserved_package_claim_reports(
    messages: DiagnosticReportSet,
    local_file: &str,
    expected_root: &str,
    scenario: &str,
) {
    let diagnostics = messages
        .iter_severity(DiagnosticSeverity::Error)
        .collect::<Vec<_>>();
    assert_eq!(diagnostics.len(), 1, "{scenario}: {messages:?}");
    let (report, view) = diagnostics[0];
    assert_eq!(
        view.descriptor().code,
        "MOTH-CONFIG-0001",
        "{scenario}: {messages:?}"
    );
    assert_eq!(
        view.reason_key(),
        Some("invalid_config.reserved_package_namespace_root_claim"),
        "{scenario}: {messages:?}"
    );
    let strings = report.context().strings();
    assert_eq!(
        strings.resolve(view.string_ids()[0]),
        expected_root,
        "{scenario}: the diagnostic must name the claimed reserved root as authored"
    );
    assert!(
        strings.resolve(view.string_ids()[1]).ends_with(local_file),
        "{scenario}: the diagnostic must name the local source claim"
    );
}

fn assert_entry_root_package_prefix_collision(
    fixture: &EntryFixture,
    expected_prefix: &str,
    local_folder: &str,
    scenario: &str,
) {
    let messages = expect_diagnosed(fixture.build_result(&[]));
    let diagnostics = messages
        .iter_severity(DiagnosticSeverity::Error)
        .collect::<Vec<_>>();
    assert_eq!(diagnostics.len(), 1, "{scenario}: {messages:?}");
    let (report, view) = diagnostics[0];
    assert_eq!(
        view.descriptor().code,
        "MOTH-CONFIG-0001",
        "{scenario}: {messages:?}"
    );
    assert_eq!(
        view.reason_key(),
        Some("invalid_config.entry_root_package_prefix_collision"),
        "{scenario}: {messages:?}"
    );
    let strings = report.context().strings();
    assert_eq!(
        strings.resolve(view.string_ids()[0]),
        expected_prefix,
        "{scenario}: the diagnostic must name the registered package prefix"
    );
    let authored_folder = Path::new("src").join(local_folder);
    assert!(
        strings
            .resolve(view.string_ids()[1])
            .ends_with(&portable_path_text(&authored_folder)),
        "{scenario}: the diagnostic must name the authored colliding folder: {}",
        strings.resolve(view.string_ids()[1])
    );
}

#[test]
fn synthetic_entry_modes_reject_local_claims_below_reserved_package_roots() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let html_clause = "@core/html p";
    let html_collisions = [
        ("core.moth", "p #String = \"local core\"\n"),
        ("core.mtf", "[:local core content]\n"),
        ("core.md", "Local core content\n"),
        ("Core.moth", "p #String = \"case-only local core\"\n"),
    ];

    // A direct @entry.moth selection and an ordinary selected filename both use bounded
    // synthetic discovery.
    for (entry_mode, directory_entry, ordinary_page_entry) in [
        ("selected @entry.moth", false, false),
        ("selected page.moth", false, true),
        ("directory", true, false),
    ] {
        for (local_file, local_source) in html_collisions {
            let mut fixture = EntryFixture::new(
                &format!("{html_clause}\n$runtime\n[:collision reproduction]\n"),
                directory_entry,
            );
            if ordinary_page_entry {
                fixture.select_ordinary_page_file();
            }
            fs::write(
                fixture.directory.path().join("src").join(local_file),
                local_source,
            )
            .expect("should write local Core HTML namespace collision");

            assert_reserved_package_root_claim(
                &fixture,
                local_file,
                local_file
                    .strip_suffix(".mtf")
                    .or_else(|| local_file.strip_suffix(".moth"))
                    .or_else(|| local_file.strip_suffix(".md"))
                    .expect("collision fixture should carry a recognized source extension"),
                &format!("{entry_mode} with {local_file}"),
            );
        }
    }

    let binding_clause = "@core/math pi";
    for (entry_mode, directory_entry, ordinary_page_entry) in [
        ("selected @entry.moth", false, false),
        ("selected page.moth", false, true),
        ("directory", true, false),
    ] {
        let mut fixture = EntryFixture::new(
            &format!("{binding_clause}\n$runtime\n[:binding collision reproduction]\n"),
            directory_entry,
        );
        if ordinary_page_entry {
            fixture.select_ordinary_page_file();
        }
        fs::write(
            fixture.directory.path().join("src/core.moth"),
            "placeholder #String = \"local core\"\n",
        )
        .expect("should write local Core namespace collision");

        assert_reserved_package_root_claim(
            &fixture,
            "core.moth",
            "core",
            &format!("{entry_mode} with core.moth"),
        );
    }
}

#[test]
fn synthetic_selected_entries_reject_importable_reserved_directory_claims() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();

    // A selected @entry.moth owns the bounded module topology, so a child normal facade at
    // `core/@mod.moth` is importable as `@core`.
    let fixture = EntryFixture::new("@core value\n[:[value]]\n", false);
    let core = fixture.directory.path().join("src/core");
    fs::create_dir(&core).expect("should create core directory");
    fs::write(core.join("@mod.moth"), "$export\nvalue #= 1\n")
        .expect("should write local core facade");
    assert_reserved_package_root_claim(&fixture, "core", "core", "selected @entry.moth facade");

    // Ordinary selected files resolve local sources by path, so a helper below `core/` is
    // importable even without a module facade.
    for (case, local_source, claim_path) in [
        (
            "ordinary page helper",
            "core/helper.moth",
            "core/helper.moth",
        ),
        (
            "ordinary page nested helper",
            "core/nested/helper.moth",
            "core/nested/helper.moth",
        ),
        (
            "ordinary page case-variant helper",
            "Core/helper.moth",
            "Core/helper.moth",
        ),
    ] {
        let mut fixture = EntryFixture::new("@core/helper value\n[:[value]]\n", false);
        fixture.select_ordinary_page_file();
        let source_root = fixture.directory.path().join("src");
        let path = source_root.join(local_source);
        fs::create_dir_all(path.parent().expect("claim source has a parent"))
            .expect("should create claim directory");
        fs::write(path, "value #= 1\n").expect("should write claim helper");
        let expected_root = if claim_path.starts_with("Core/") {
            "Core"
        } else {
            "core"
        };
        assert_reserved_package_root_claim(&fixture, claim_path, expected_root, case);
    }

    // Legal shapes: an entry-only `core/` publishes no importable `@core`, and a plain asset
    // directory owns no namespace entry.
    let fixture = EntryFixture::new("[:entry]\n", false);
    let core = fixture.directory.path().join("src/core");
    fs::create_dir(&core).expect("should create core directory");
    fs::write(core.join("@entry.moth"), "[:core entry]\n").expect("should write core entry");
    fs::write(core.join("helper.moth"), "value #= 1\n").expect("should write private helper");
    fixture.build(&[]);

    let mut fixture = EntryFixture::new("[:page]\n", false);
    fixture.select_ordinary_page_file();
    let source_root = fixture.directory.path().join("src");
    fs::create_dir(source_root.join("core")).expect("should create core directory");
    fs::write(source_root.join("core/@entry.moth"), "[:core entry]\n")
        .expect("should write entry-only core root");
    fs::write(source_root.join("core/helper.moth"), "value #= 1\n")
        .expect("should write private entry-only helper");
    fs::write(source_root.join("core/logo.png"), "not source").expect("should write core asset");
    fixture.build(&[]);

    // Only the file spelling stays inert. The same name used for a directory must not hide a
    // reserved namespace claim.
    let mut fixture = EntryFixture::new("[:page]\n", false);
    fixture.select_ordinary_page_file();
    let core = fixture.directory.path().join("src/core");
    let config_path = core.join("@config.moth");
    fs::create_dir_all(&core).expect("should create core directory");
    fs::write(&config_path, "not authored module source").expect("should write nested config");
    fixture.build(&[]);

    fs::remove_file(&config_path).expect("should remove nested config file");
    fs::create_dir(&config_path).expect("should create config-named directory");
    fs::write(config_path.join("helper.moth"), "value #= 1\n").expect("should write helper");
    assert_reserved_package_root_claim(
        &fixture,
        "core/@config.moth/helper.moth",
        "core",
        "ordinary page helper in a config-named directory",
    );
}

#[test]
fn synthetic_ordinary_page_rejects_support_facade_below_reserved_root() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let mut fixture = EntryFixture::new("@core value\n[:[value]]\n", false);
    fixture.select_ordinary_page_file();
    let core = fixture.directory.path().join("src/core");
    fs::create_dir(&core).expect("should create core directory");
    fs::write(core.join("@package.moth"), "$export\nvalue #= 1\n")
        .expect("should write local core support facade");
    assert_reserved_package_root_claim(&fixture, "core", "core", "ordinary page support facade");
}

#[test]
fn synthetic_ordinary_page_keeps_asset_only_reserved_directory_inert_for_package_imports() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let mut fixture = EntryFixture::new("@core/html p\n$runtime\n[:asset-only core]\n", false);
    fixture.select_ordinary_page_file();
    let core = fixture.directory.path().join("src/core");
    fs::create_dir(&core).expect("should create core directory");
    fs::write(core.join("logo.png"), "not source").expect("should write core asset");
    fixture.build(&[]);

    // Binding packages own no project-local filesystem path, so an asset-only folder matching a
    // binding prefix stays legal exactly as it does in directory compilation. Only registered
    // source-package prefixes form exact-prefix collisions.
    let mut fixture =
        EntryFixture::new("@core/math pi\n$runtime\n[:binding beside assets]\n", false);
    fixture.select_ordinary_page_file();
    let math = fixture.directory.path().join("src/core/math");
    fs::create_dir_all(&math).expect("should create asset-only binding path");
    fs::write(math.join("logo.png"), "not source").expect("should write binding path asset");
    fixture.build(&[]);
}

#[test]
fn synthetic_ordinary_page_rejects_imports_of_private_entry_subtree_sources() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();

    // An entry-only subtree publishes no importable surface, so its private helper stays legal on
    // disk. Importing that helper through the reserved root must still fail: indexed namespaces
    // never publish a local `core`/`builder` key, so only registered packages may resolve there.
    for (case, import, reserved_directory, expected_root, expected_source) in [
        (
            "ordinary page entry-only core helper",
            "@core/helper value",
            "core",
            "core",
            "core/helper.moth",
        ),
        (
            "ordinary page entry-only builder helper",
            "@builder/helper value",
            "builder",
            "builder",
            "builder/helper.moth",
        ),
        (
            "ordinary page case-variant core subtree",
            "@Core/helper value",
            "Core",
            "Core",
            "Core/helper.moth",
        ),
    ] {
        let mut fixture = EntryFixture::new(&format!("{import}\n[:[value]]\n"), false);
        fixture.select_ordinary_page_file();
        let reserved_directory = fixture
            .directory
            .path()
            .join("src")
            .join(reserved_directory);
        fs::create_dir(&reserved_directory).expect("should create reserved subtree");
        fs::write(reserved_directory.join("@entry.moth"), "[:private entry]\n")
            .expect("should write private entry root");
        fs::write(reserved_directory.join("helper.moth"), "value #= 1\n")
            .expect("should write private helper");
        assert_reserved_package_root_claim(&fixture, expected_source, expected_root, case);
    }

    // A nested support facade claims only its own basename, so the enclosing reserved root stays
    // unclaimed during the bounded walk. The import below the reserved root is still refused.
    let mut fixture = EntryFixture::new("@core/util/x value\n[:[value]]\n", false);
    fixture.select_ordinary_page_file();
    let nested_support = fixture.directory.path().join("src/core/util");
    fs::create_dir_all(&nested_support).expect("should create nested support module");
    fs::write(
        nested_support.join("@package.moth"),
        "$export\nvalue #= 1\n",
    )
    .expect("should write nested support facade");
    fs::write(nested_support.join("x.moth"), "value #= 1\n")
        .expect("should write nested private helper");
    assert_reserved_package_root_claim(
        &fixture,
        "core/util/x.moth",
        "core",
        "ordinary page nested support facade",
    );

    // A selected @entry.moth owns the bounded module topology, but the synthetic fallback is the
    // same one, so an entry-only child module's helper is not importable through its reserved
    // root there either.
    let fixture = EntryFixture::new("@core/helper value\n[:[value]]\n", false);
    let child_entry = fixture.directory.path().join("src/core");
    fs::create_dir(&child_entry).expect("should create child module directory");
    fs::write(child_entry.join("@entry.moth"), "[:private child entry]\n")
        .expect("should write child entry root");
    fs::write(child_entry.join("helper.moth"), "value #= 1\n")
        .expect("should write private child helper");
    assert_reserved_package_root_claim(
        &fixture,
        "core/helper.moth",
        "core",
        "selected @entry.moth child entry module",
    );

    // The same trees publish nothing without an import, so they stay buildable, and a registered
    // package import beside them keeps resolving to that package.
    let mut fixture = EntryFixture::new("[:private reserved subtrees]\n", false);
    fixture.select_ordinary_page_file();
    let source_root = fixture.directory.path().join("src");
    fs::create_dir(source_root.join("builder")).expect("should create builder subtree");
    fs::write(
        source_root.join("builder/@entry.moth"),
        "[:private entry]\n",
    )
    .expect("should write builder entry root");
    fs::write(source_root.join("builder/helper.moth"), "value #= 1\n")
        .expect("should write builder private helper");
    fs::create_dir_all(source_root.join("core/util")).expect("should create nested support folder");
    fs::write(
        source_root.join("core/util/@package.moth"),
        "$export\nvalue #= 1\n",
    )
    .expect("should write nested support facade");
    fs::write(source_root.join("core/util/x.moth"), "value #= 1\n")
        .expect("should write nested support helper");
    fixture.build(&[]);

    let mut fixture = EntryFixture::new(
        "@core/html p\n$runtime\n[:registered package beside private core]\n",
        false,
    );
    fixture.select_ordinary_page_file();
    let source_root = fixture.directory.path().join("src");
    fs::create_dir(source_root.join("core")).expect("should create core subtree");
    fs::write(source_root.join("core/@entry.moth"), "[:private entry]\n")
        .expect("should write core entry root");
    fs::write(source_root.join("core/helper.moth"), "value #= 1\n")
        .expect("should write core private helper");
    fixture.build(&[]);
}

#[test]
fn synthetic_ordinary_page_rejects_exact_registered_package_prefix_directory() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    // A local path claiming a complete registered package prefix stays a collision whether or not
    // the page imports the package, because the directory claims the same registered identity.
    for (source, imports_package) in [
        ("[:asset-only prefix]\n", false),
        ("@core/html p\n$runtime\n[:prefix collision]\n", true),
    ] {
        let mut fixture = EntryFixture::new(source, false);
        fixture.select_ordinary_page_file();
        let colliding_folder = fixture.directory.path().join("src/core/html");
        fs::create_dir_all(&colliding_folder).expect("should create colliding folder");
        fs::write(colliding_folder.join("logo.png"), "not source")
            .expect("should write colliding asset");
        assert_entry_root_package_prefix_collision(
            &fixture,
            "core/html",
            "core/html",
            if imports_package {
                "ordinary page importing @core/html"
            } else {
                "ordinary page beside an inert core/html folder"
            },
        );
    }

    // Package identities reject ASCII case-only overlaps on every host, so a case-variant path
    // claims the same registered package identity as directory compilation reports.
    let mut fixture = EntryFixture::new("[:case-variant prefix]\n", false);
    fixture.select_ordinary_page_file();
    let case_variant_folder = fixture.directory.path().join("src/Core/HTML");
    fs::create_dir_all(&case_variant_folder).expect("should create case-variant colliding folder");
    fs::write(case_variant_folder.join("logo.png"), "not source")
        .expect("should write case-variant asset");
    assert_entry_root_package_prefix_collision(
        &fixture,
        "core/html",
        "Core/HTML",
        "ordinary page beside a case-variant prefix folder",
    );
}

#[test]
fn registered_source_package_rejects_importable_reserved_root_claims() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();

    // A registered source package owns an independent Stage 0 boundary and its own module
    // namespaces, so an importable helper or nested facade below a reserved root must fail there
    // even though the project namespace is clean.
    for (entry_mode, directory_entry) in [("directory", true), ("selected @entry.moth", false)] {
        for (case, claim_path, claim_source, expected_root, expected_source_suffix) in [
            (
                "package-root helper",
                "core.moth",
                "value #= 1\n",
                "core",
                "core.moth",
            ),
            (
                "nested normal facade",
                "Builder/@mod.moth",
                "$export\nvalue #= 1\n",
                "Builder",
                "Builder",
            ),
        ] {
            let fixture = EntryFixture::new("[:page]\n", directory_entry);
            let scenario = format!("{entry_mode} with {case}");
            let package_root = fixture.directory.path().join("packages/local/widgets");
            fs::create_dir_all(&package_root).expect("should create registered package root");
            fs::write(package_root.join("@package.moth"), "$export\nvalue #= 1\n")
                .expect("should write package facade");
            let claim = package_root.join(claim_path);
            fs::create_dir_all(claim.parent().expect("claim has a parent"))
                .expect("should create claim parent");
            fs::write(&claim, claim_source).expect("should write claim source");

            let mut builder_surface = BuilderSurface::with_mandatory_core();
            builder_surface
                .source_packages
                .register_filesystem_root("widgets", package_root, PackageOrigin::ProjectLocal)
                .expect("test source root should register");

            let messages = match fixture.try_frontend_with_surface(&mut builder_surface) {
                Ok(outcome) => expect_diagnosed(Ok(outcome)),
                Err(error) => {
                    panic!("{scenario}: unexpected infrastructure failure: {error:?}")
                }
            };
            assert_reserved_package_claim_reports(
                messages,
                expected_source_suffix,
                expected_root,
                &scenario,
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn directory_symlinked_reserved_root_is_not_an_importable_namespace_alias() {
    use std::os::unix::fs::symlink;

    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let fixture = EntryFixture::new("@core value\n[:[value]]\n", true);
    let source_root = fixture.directory.path().join("src");
    let tools = source_root.join("tools");
    fs::create_dir(&tools).expect("should create alias target module");
    fs::write(
        tools.join("@mod.moth"),
        "$export\nvalue #= registered_core_is_not_this_alias\n",
    )
    .expect("should write alias target facade");
    symlink(&tools, source_root.join("core")).expect("should create reserved root alias");

    let diagnostics = expect_diagnosed(fixture.build_result(&[]));
    assert!(
        diagnostics
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, diagnostic)| diagnostic.descriptor().code == "MOTH-IMPORT-0005"),
        "the canonical tools module must not be importable through its reserved-name alias: \
         {diagnostics:?}"
    );

    // The registered Core package remains resolvable; the alias is only a filesystem name.
    let fixture = EntryFixture::new("@core/html p\n$runtime\n[:alias core]\n", true);
    let source_root = fixture.directory.path().join("src");
    let tools = source_root.join("tools");
    fs::create_dir(&tools).expect("should create alias target module");
    fs::write(tools.join("@mod.moth"), "$export\nvalue #= 1\n")
        .expect("should write alias target facade");
    symlink(&tools, source_root.join("core")).expect("should create reserved root alias");
    fixture.build(&[]);
}

#[test]
fn synthetic_entry_modes_reject_child_local_claims_below_reserved_package_roots() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let child_clause = "@core/html p";
    for (entry_mode, directory_entry) in [("selected @entry.moth", false), ("directory", true)] {
        let fixture = EntryFixture::new("@child label\n$runtime\n[:[label]]\n", directory_entry);
        let child_directory = fixture.directory.path().join("src/child");
        fs::create_dir(&child_directory).expect("should create child module directory");
        fs::write(
            child_directory.join("@mod.moth"),
            format!("{child_clause}\n$export\nlabel #String = \"child\"\n"),
        )
        .expect("should write child module dependency");
        fs::write(
            child_directory.join("core.moth"),
            "p #String = \"child-local core\"\n",
        )
        .expect("should write child-local Core namespace collision");

        assert_reserved_package_root_claim(
            &fixture,
            "core.moth",
            "core",
            &format!("{entry_mode} child module with core.moth"),
        );
    }
}

#[test]
fn synthetic_single_file_missing_package_keeps_its_authored_diagnostic_span() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let import_clause = "@missing/graphics Canvas";
    let dependency_path = "@missing/graphics";
    for directory_entry in [true, false] {
        let fixture = EntryFixture::new(
            &format!("{import_clause}\n$runtime\n[:missing dependency reproduction]\n"),
            directory_entry,
        );
        let failure = expect_diagnosed(fixture.build_result(&[]));
        let diagnostics = failure
            .iter_severity(DiagnosticSeverity::Error)
            .collect::<Vec<_>>();
        let (report, diagnostic) = diagnostics[0];
        assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0005");

        let position = DiagnosticRenderContext::for_report(report)
            .site_position(diagnostic.primary_site())
            .expect("missing package diagnostic should retain its authored span");
        assert_eq!(position.line, import_clause);
        assert_eq!(position.start, LinePosition { line: 0, column: 0 });
        assert_eq!(
            position.end,
            LinePosition {
                line: 0,
                column: dependency_path.chars().count() as u32,
            }
        );

        let render_result: CompilationResult<BuildResult> =
            Ok(CompilationOutcome::Diagnosed(failure));
        let rendered = render_compilation_result_html(&render_result, fixture.directory.path());
        assert!(rendered.contains("data-diagnostic-code=\"MOTH-IMPORT-0005\""));
        assert!(rendered.contains(&format!(
            "<span class=\"source-line\">{import_clause}</span>"
        )));
        assert!(rendered.contains(&format!(
            "<span class=\"source-caret\">{}</span>",
            "^".repeat(dependency_path.chars().count())
        )));
    }
}

#[test]
fn synthetic_single_file_distinguishes_anonymous_constants_in_private_helpers() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let fixture = EntryFixture::new(
        "@first first_count\n@second second_count\n@left settings as left_settings\n@right settings as right_settings\n$runtime\n[:[first_count()],[second_count()],[left_settings.count],[right_settings.count]]\n",
        false,
    );
    for (name, count) in [("first", 1), ("second", 2)] {
        fs::write(fixture.directory.path().join(format!("src/{name}.moth")),
            format!("settings #= (count = {count})\n{name}_count {{ -> I32:\n    return settings.count\n}}\n")).unwrap();
    }
    for (name, count) in [("left", 3), ("right", 4)] {
        let directory = fixture.directory.path().join(format!("src/{name}"));
        fs::create_dir(&directory).expect("should create facade directory");
        fs::write(
            directory.join("@mod.moth"),
            format!("$export\nsettings #= (count = {count})\n"),
        )
        .expect("should write facade");
    }
    let mut case = success_test_case(BackendId::Html, output_expectation("1,2,3,4"));
    case.entry_path = fixture.entry.clone();
    case.fixture_root = fixture.directory.path().to_path_buf();
    let result = execute_test_case(&case);
    assert!(
        result.passed,
        "{:?} {:?}",
        result.failure_reason, result.messages
    );
}

#[test]
fn imported_choice_patterns_compare_nominal_identity_and_render_authored_names() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let project = |source: &str| {
        let fixture = EntryFixture::new(source, true);
        let root = fixture.directory.path().join("src");
        fs::create_dir_all(root.join("facade/provider")).expect("create facade and provider");
        fs::write(
            root.join("facade/provider/@mod.moth"),
            "$export\nStatus = (: Empty, Ready = (count I32))\n",
        )
        .expect("write provider");
        fs::write(root.join("facade/@mod.moth"), "$export\n@provider Status\n")
            .expect("write re-export");
        fs::create_dir(root.join("provider")).expect("create direct provider");
        fs::write(root.join("provider/@mod.moth"),
        "$export\nStatus = (: Empty, Ready = (count I32))\n$export\nBox type T = (: Full = (value T))\n").expect("write direct provider");
        fixture
    };
    let fixture = project(
        "@provider Status as Direct\n@facade Status as Renamed\n@provider Box as Crate\n\
         direct = Direct::Ready(7)\nrenamed = Renamed::Empty\n\
         if direct is Direct::Ready |count| { assert(count is 7) }\n\
         if renamed is Renamed::Empty { assert(true) }\n\
         if direct {\n    case Direct::Ready |count|: assert(count is 7)\n    else: assert(false)\n}\n\
         if renamed {\n    case Renamed::Empty: assert(true)\n    else: assert(false)\n}\n\
         generic = Crate::Full(7)\n\
         if generic is Crate::Full |value| { assert(value is 7) }\n\
         if generic {\n    case Crate::Full |value|: assert(value is 7)\n}\n",
    );
    let mut surface = BuilderSurface::with_mandatory_core();
    expect_success_with_warnings(fixture.try_frontend_with_surface(&mut surface));

    // Both providers define Status::Ready. Only nominal identity distinguishes them.
    let wrong = project(
        "@provider Status as Direct\n@facade Status as Renamed\n\
        direct = Direct::Ready(7)\nif direct {\n    case Renamed::Ready: assert(false)\n    else: assert(true)\n}\n",
    );
    let reports = expect_diagnosed(
        wrong.try_frontend_with_surface(&mut BuilderSurface::with_mandatory_core()),
    );
    let (report, diagnostic) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| {
            view.reason_key() == Some("invalid_match_pattern.qualifier_does_not_match_scrutinee")
        })
        .expect("a qualifier from another provider is not the subject type");
    let position = DiagnosticRenderContext::for_report(report)
        .site_position(diagnostic.primary_site())
        .unwrap();
    assert_eq!(position.start, LinePosition { line: 4, column: 9 });
    assert_eq!(
        position.end,
        LinePosition {
            line: 4,
            column: 16
        }
    );

    for (source, reason, spelling) in [
        (
            "v = Renamed::Empty()\n",
            "invalid_choice_variant.unit_variant_with_parentheses",
            "Renamed::Empty",
        ),
        (
            "v = Renamed::Ready\n",
            "invalid_choice_variant.variant_missing_parentheses",
            "Renamed::Ready",
        ),
        (
            "v = Renamed::Ready()\n",
            "invalid_call_shape.missing_argument",
            "Renamed::Ready",
        ),
        (
            "v = Renamed::Empty\nif v {\n    case Readi: assert(false)\n    else:\n}\n",
            "invalid_match_pattern.unknown_variant",
            "Renamed::Readi",
        ),
    ] {
        let fixture = project(&format!("@facade Status as Renamed\n{source}"));
        let mut surface = BuilderSurface::with_mandatory_core();
        let reports = expect_diagnosed(fixture.try_frontend_with_surface(&mut surface));
        assert!(
            reports
                .iter_severity(DiagnosticSeverity::Error)
                .any(|(_, diagnostic)| diagnostic.reason_key() == Some(reason)),
            "{source}"
        );
        let rendered = format_terse_diagnostic_reports(&reports).join("\n");
        assert!(rendered.contains(spelling), "{source}: {rendered}");
        assert!(!rendered.contains("<imported>"), "{source}: {rendered}");
    }
}

#[test]
fn exported_provider_alias_names_only_its_exact_generic_specialisation() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for (argument, should_succeed) in [("String", true), ("I32", false)] {
        let fixture = EntryFixture::new("", true);
        let root = fixture.directory.path().join("src");
        fs::create_dir(root.join("provider")).expect("should create provider");
        fs::write(
            root.join("provider/@mod.moth"),
            "$export\nBox type T = (value T)\n$export\nStringBox as Box of String\n",
        )
        .expect("should write provider");
        fs::write(
            root.join("@mod.moth"),
            format!(
                "@provider Box\n$export\n@provider StringBox as PublicBox\n$export\ninspect {{value Box of {argument} -> Box of {argument}:\n    return value\n}}\n"
            ),
        )
        .expect("should write consumer facade");
        let mut surface = BuilderSurface::with_mandatory_core();
        let result = fixture.try_frontend_with_surface(&mut surface);
        if should_succeed {
            expect_success_with_warnings(result);
        } else {
            let reports = expect_diagnosed(result);
            assert!(
                reports
                    .iter_severity(DiagnosticSeverity::Error)
                    .any(|(_, diagnostic)| diagnostic.descriptor().code == "MOTH-RULE-0082"),
                "a different generic instance must remain private"
            );
        }
    }
}

#[test]
fn synthetic_start_builtin_propagation_and_arithmetic_execute_directory_and_single_file() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for directory_entry in [true, false] {
        for (source, expected) in [
            (
                "load {  -> String, Error!:\n    return \"loaded\"\n}\n\
                 value = load()!\n$runtime\n[:[value]]\n",
                "loaded",
            ),
            (
                "left ~= 6\nright ~= 7\nvalue = left * right\n$runtime\n[:[value]]\n",
                "42",
            ),
            (
                "product {left I32, right I32  -> I32:\n    return left * right\n}\n\
                 value = product(6, 7)\n$runtime\n[:[value]]\n",
                "42",
            ),
        ] {
            let fixture = EntryFixture::new(source, directory_entry);
            let frontend = fixture.frontend();
            let module = frontend
                .successful_module_views()
                .next()
                .expect("entry must compile");
            assert_start_result(module, true);

            let expectation = output_expectation(expected);
            let mut case = success_test_case(BackendId::Html, expectation);
            case.entry_path = fixture.entry.clone();
            case.fixture_root = fixture.directory.path().to_path_buf();
            let result = execute_test_case(&case);
            assert!(
                result.passed,
                "{}: {:?} {:?}",
                source, result.failure_reason, result.messages
            );
        }
    }
}

#[test]
fn synthetic_start_local_catch_narrows_and_executes_directory_and_single_file() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for directory_entry in [true, false] {
        for (source, expected) in [
            (
                "load {  -> String, Error!:\n    return! Error(\"failed\", code = 0)\n}\n\
                 value = load() catch then \"recovered\"\n$runtime\n[:[value]]\n",
                "recovered",
            ),
            (
                "left ~= 1\nright ~= 0\nvalue = left // right catch then 17\n$runtime\n[:[value]]\n",
                "17",
            ),
        ] {
            let fixture = EntryFixture::new(source, directory_entry);
            let frontend = fixture.frontend();
            let module = frontend
                .successful_module_views()
                .next()
                .expect("entry must compile");
            assert_start_result(module, false);

            let (built, warnings) = fixture.build_with_warnings(&[]);
            let html = built
                .project
                .output_files
                .iter()
                .find_map(|output| {
                    if let FileKind::Html(html) = output.file_kind() {
                        Some(html)
                    } else {
                        None
                    }
                })
                .expect("entry must emit HTML");
            assert!(
                !html.contains("moth_entry_result"),
                "infallible entry needs no result branch"
            );
            assert!(
                !html.contains("if (moth_result.tag"),
                "narrowed entry needs no error branch"
            );
            let expectation = output_expectation(expected);
            let case = success_test_case(BackendId::Html, expectation.clone());
            let result = validate_success_result(&case, built, warnings, &expectation);
            assert!(result.passed, "{:?}", result.failure_reason);
        }
    }
}

/// Frozen diagnostic reports must remain renderable after the worker and build state are gone.
#[test]
fn synthetic_start_custom_error_diagnostics_render_after_worker_drop() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for directory_entry in [true, false] {
        let fixture = EntryFixture::new(
            "Failure = ( message String )\n\
             load {  -> String, Failure!:\n    return! Failure(\"custom\")\n}\n\
             value = load()!\n$runtime\n[:[value]]\n",
            directory_entry,
        );
        let mut case = success_test_case(BackendId::Html, output_expectation("unreachable"));
        case.entry_path = fixture.entry.clone();
        case.fixture_root = fixture.directory.path().to_path_buf();
        let result = execute_test_case(&case);
        assert!(!result.passed);
        assert_eq!(result.failure_kind, Some(FailureKind::ExpectationViolation));
        let failure = match result.messages.as_ref() {
            Some(Ok(CompilationOutcome::Diagnosed(reports))) => reports,
            _ => panic!("source rejection must retain compiler diagnostics"),
        };
        let diagnostics = failure
            .iter_severity(DiagnosticSeverity::Error)
            .collect::<Vec<_>>();
        assert_eq!(diagnostics.len(), 1);
        let (report, diagnostic) = diagnostics[0];
        assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0051");
        assert_eq!(
            diagnostic.reason_key(),
            Some("invalid_fallible_handling.entry_has_incompatible_error")
        );
        let context = DiagnosticRenderContext::for_report(report);
        assert!(context.site_position(diagnostic.primary_site()).is_some());

        let rendered = terse::format_terse_diagnostic_view(diagnostic, context);
        let (_, types) = rendered
            .split_once("produces `")
            .expect("incompatible-error rendering should name the produced type");
        let (produced_type, types) = types
            .split_once("!`, which is incompatible with the entry's built-in `start` `")
            .expect("incompatible-error rendering should name the entry boundary type");
        let (entry_type, _) = types
            .split_once("!` boundary")
            .expect("entry boundary type should be followed by the boundary explanation");
        assert_ne!(
            produced_type, entry_type,
            "custom error propagation should keep its type distinct from the entry error"
        );
        drop(diagnostics);
        let mut summary = super::super::SummaryCounts::default();
        summary.record(&case, &result);
        let output = super::super::reporting::format_terse_run_output(
            &[(case, result)],
            summary,
            std::time::Duration::from_secs(1),
            false,
        );
        assert!(
            output.iter().any(|line| line.contains("MOTH-RULE-0051")),
            "runner reporting should render frozen compiler diagnostics: {output:?}"
        );
    }
}

#[test]
fn synthetic_start_authored_return_stays_a_source_diagnostic() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for directory_entry in [true, false] {
        for source in [
            "return\n",
            "if true {\n    return\n}\n",
            "return! Error(\"root\")\n",
        ] {
            let fixture = EntryFixture::new(source, directory_entry);
            let result = build_project(
                &HtmlProjectBuilder::new(),
                fixture
                    .entry
                    .to_str()
                    .expect("fixture entry should be UTF-8"),
                &[],
                &BuildConfigInputSet::new(),
                &mut discovery_stops,
            )
            .unwrap_or_else(|never| match never {});
            let messages = expect_diagnosed(result);
            let diagnostics = messages
                .iter_severity(DiagnosticSeverity::Error)
                .collect::<Vec<_>>();
            assert_eq!(diagnostics[0].1.descriptor().code, "MOTH-RULE-0042");
            assert_eq!(
                diagnostics[0].1.reason_key(),
                Some("invalid_control_flow_statement.return_outside_function")
            );
        }
    }
}

#[test]
fn synthetic_start_preserves_nested_returns_inside_authored_functions() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let fixture = EntryFixture::new(
        "choose {  -> String, Error!:\n\
             if true {\n\
                 return \"nested\"\n\
             }\n\
             return! Error(\"unused\")\n\
         }\n\
         value = choose()!\n$runtime\n[:[value]]\n",
        true,
    );
    let frontend = fixture.frontend();
    assert!(
        !frontend.has_diagnosed_or_blocked(),
        "nested authored return must stay legal"
    );
    let expectation = output_expectation("nested");
    let mut case = success_test_case(BackendId::Html, expectation);
    case.entry_path = fixture.entry.clone();
    case.fixture_root = fixture.directory.path().to_path_buf();
    let result = execute_test_case(&case);
    assert!(
        result.passed,
        "{:?} {:?}",
        result.failure_reason, result.messages
    );
}
#[test]
fn synthetic_start_wasm_rejects_reachable_failure_before_lir() {
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for directory_entry in [true, false] {
        for (source, expected_reason_key) in [
            (
                "load {  -> String, Error!:\n    return! Error(\"failed\")\n}\n\
                 value = load()!\n$runtime\n[:[value]]\n",
                "unsupported_backend_feature.error_values",
            ),
            (
                "left ~= 6\nright ~= 7\nvalue = left * right\n$runtime\n[:[value]]\n",
                "unsupported_backend_feature.recoverable_numeric_failure",
            ),
        ] {
            let fixture = EntryFixture::new(source, directory_entry);
            let result = build_project(
                &HtmlProjectBuilder::new(),
                fixture
                    .entry
                    .to_str()
                    .expect("fixture entry should be UTF-8"),
                &[Flag::HtmlWasm],
                &BuildConfigInputSet::new(),
                &mut discovery_stops,
            )
            .unwrap_or_else(|never| match never {});
            let messages = expect_diagnosed(result);
            let diagnostics = messages
                .iter_severity(DiagnosticSeverity::Error)
                .collect::<Vec<_>>();
            assert_eq!(diagnostics.len(), 1);
            assert_eq!(diagnostics[0].1.descriptor().code, "MOTH-RULE-0064");
            assert_eq!(diagnostics[0].1.reason_key(), Some(expected_reason_key));
        }
    }
}

#[test]
fn synthetic_start_infallible_wasm_retains_plain_vec_abi() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for directory_entry in [true, false] {
        let fixture = EntryFixture::new(
            "value = \"plain-vector\"\n$runtime\n[:[value]]\n",
            directory_entry,
        );
        let frontend = fixture.frontend();
        let module = frontend
            .successful_module_views()
            .next()
            .expect("entry must compile");
        assert_start_result(module, false);

        let (built, warnings) = fixture.build_with_warnings(&[Flag::HtmlWasm]);
        let mut saw_wasm = false;
        let mut saw_bootstrap = false;
        for output in &built.project.output_files {
            match output.file_kind() {
                FileKind::Wasm(bytes) => {
                    wasmparser::Validator::new()
                        .validate_all(bytes)
                        .expect("Wasm must validate");
                    saw_wasm = true;
                }
                FileKind::Js(script) if output.relative_output_path() == Path::new("page.js") => {
                    assert!(script.contains("instance.exports.moth_start()"));
                    assert!(script.contains("moth_vec_len"));
                    assert!(script.contains("moth_vec_get"));
                    assert!(!script.contains("moth_entry_result"));
                    saw_bootstrap = true;
                }
                _ => {}
            }
        }
        assert!(
            saw_wasm && saw_bootstrap,
            "must emit the existing Wasm/vector bootstrap"
        );
        let expectation = output_expectation("plain-vector");
        let case = success_test_case(BackendId::HtmlWasm, expectation.clone());
        let result = validate_success_result(&case, built, warnings, &expectation);
        assert!(result.passed, "{:?}", result.failure_reason);
    }
}

#[test]
fn synthetic_start_static_html_needs_no_runtime_error_branch() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let fixture = EntryFixture::new("[:static-entry]\n", true);
    let frontend = fixture.frontend();
    let module = frontend
        .successful_module_views()
        .next()
        .expect("static root must compile");
    assert_start_result(module, false);
    let built = fixture.build(&[]);
    let html = built
        .project
        .output_files
        .iter()
        .find_map(|output| {
            if let FileKind::Html(html) = output.file_kind() {
                Some(html)
            } else {
                None
            }
        })
        .expect("static root must emit a page");
    assert!(html.contains("static-entry"));
    assert!(
        html.contains("if (typeof "),
        "static entry keeps its existing plain start call"
    );
    assert!(
        !html.contains("if (moth_result.tag"),
        "static page must not acquire an error branch"
    );
    assert!(
        !html.contains("catch (__moth_err)"),
        "static start must not acquire a fallible wrapper"
    );
    assert!(
        !html.contains("var moth_result ="),
        "static start must not acquire a result carrier"
    );
}

#[test]
fn synthetic_start_api_support_and_package_facade_have_no_start() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let fixture = EntryFixture::new("@support label\n$runtime\n[:[label]]\n", true);
    fs::create_dir(fixture.directory.path().join("src/support")).expect("should create support");
    fs::create_dir(fixture.directory.path().join("src/api")).expect("should create API module");
    fs::create_dir(fixture.directory.path().join("src/triple"))
        .expect("should create triple-root module");
    for (path, source) in [
        (
            "src/support/@package.moth",
            "$export\nlabel #= \"support\"\n",
        ),
        ("src/api/@mod.moth", "$export\nlabel #= \"api\"\n"),
        ("@package.moth", "$export\nlabel #= \"facade\"\n"),
        (
            "src/triple/@mod.moth",
            "$export\nlabel #= \"triple normal\"\n",
        ),
        (
            "src/triple/@package.moth",
            "$export\nlabel #= \"triple support\"\n",
        ),
        (
            "src/triple/@entry.moth",
            "[in title: \"triple metadata\"]\n",
        ),
    ] {
        fs::write(fixture.directory.path().join(path), source).expect("should write API root");
    }
    let frontend = fixture.html_frontend();
    let artefacts = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .collect::<Vec<_>>();
    let support_roots = artefacts
        .iter()
        .filter(|artefact| {
            artefact.support_interface.is_some() && artefact.module.metadata.entry.is_none()
        })
        .collect::<Vec<_>>();
    assert!(
        !support_roots.is_empty(),
        "the authored support root must be compiled"
    );
    for artefact in support_roots {
        assert!(
            start_function(&artefact.module).is_none(),
            "an API-only support root must not synthesize start"
        );
        assert!(
            artefact.module.metadata.entry.is_none(),
            "an API-only support root must not carry entry metadata"
        );
    }

    // Declarations alone do not change a legacy combined Normal root's semantic role; the
    // Phase 3 bridge keeps its dormant start until the filename cutover.
    let normal_api = artefacts
        .iter()
        .find(|artefact| {
            artefact
                .normal_interface
                .as_ref()
                .is_some_and(|interface| interface.module_origin.logical_module_path() == "api")
        })
        .map(|artefact| &artefact.module)
        .expect("declaration-only Normal root must be compiled");
    assert!(
        start_function(normal_api).is_none(),
        "an API-only normal root must not synthesize start"
    );
    assert!(
        normal_api.metadata.entry.is_none(),
        "an API-only normal root must not carry entry metadata"
    );

    // A triple-root module keeps its metadata-only entry start and both API facades.
    let triple = artefacts
        .iter()
        .find(|artefact| {
            artefact
                .module
                .metadata
                .entry
                .as_ref()
                .is_some_and(|entry| entry.entry_point.ends_with("triple/@entry.moth"))
        })
        .expect("the triple-root module must compile its entry");
    assert!(
        start_function(&triple.module).is_some(),
        "the triple-root entry must own a compiler-owned start"
    );
    assert!(
        triple.normal_interface.is_some(),
        "the triple-root module must publish its normal facade"
    );
    assert!(
        triple.support_interface.is_some(),
        "the triple-root module must publish its support facade"
    );
    let triple_entry = triple
        .module
        .metadata
        .entry
        .as_ref()
        .expect("the triple-root module carries entry metadata");
    assert_eq!(
        triple_entry.const_top_level_fragments.len(),
        1,
        "the metadata-only entry carries exactly its const builder fragment"
    );
}

#[test]
fn synthetic_selected_api_facade_runtime_and_fragments_are_rejected() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let mut fixture = EntryFixture::new("@child value\n$runtime\n[: selected [value]]\n", false);
    // A selected API facade cannot carry runtime statements or fragments. Directory projects
    // reject an entryless facade directory before file selection; this covers explicit selection.
    let selected_root = fixture.root_source.with_file_name("@mod.moth");
    fs::rename(&fixture.root_source, &selected_root).expect("should rename the selected root");
    fixture.root_source = selected_root.clone();
    fixture.entry = selected_root;
    let child = fixture.directory.path().join("src/child");
    fs::create_dir(&child).expect("should create the reached child module");
    fs::write(
        child.join("@mod.moth"),
        "$export\nvalue #= \"child\"\nio.line(\"discarded runtime\")\n$runtime\n[: discarded fragment]\n",
    )
    .expect("should write the child facade");

    let result = fixture.build_result(&[]);
    let reports = match result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Ok(CompilationOutcome::Success { .. }) => {
            panic!("API facade runtime must be rejected in the final vocabulary")
        }
        Err(errors) => panic!("API facade runtime must not fail infrastructure: {errors:?}"),
    };
    assert!(
        reports
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, view)| {
                view.reason_key() == Some("invalid_template_directive.directive_not_allowed_here")
            }),
        "the facade must reject the runtime fragment directive"
    );
}

#[test]
fn synthetic_start_failing_imported_provider_remains_dormant() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let fixture = EntryFixture::new("@provider label\n$runtime\n[:[label]]\n", true);
    fs::create_dir(fixture.directory.path().join("src/provider")).expect("should create provider");
    fs::write(
        fixture.directory.path().join("src/provider/impl.moth"),
        "load {  -> String, Error!:\n    return! Error(\"provider-error\")\n}\n",
    )
    .expect("should write failing provider helper");
    fs::write(
        fixture.directory.path().join("src/provider/@mod.moth"),
        "@impl load\n\n$export\nlabel #= \"consumer-only\"\n",
    )
    .expect("should write provider facade");
    fs::write(
        fixture.directory.path().join("src/provider/@entry.moth"),
        "@impl load\nio.line(\"provider-ran\")\nvalue = load()!\n$runtime\n[:[value]]\n",
    )
    .expect("should write dormant provider entry");
    let frontend = fixture.frontend();
    let consumer = frontend
        .successful_module_views()
        .find(|module| {
            module.metadata.entry.as_ref().is_some_and(|entry| {
                entry.entry_point
                    == fs::canonicalize(&fixture.root_source).expect("root must exist")
            })
        })
        .expect("consumer must compile");
    assert_start_result(consumer, false);
    let provider = frontend
        .successful_module_views()
        .find(|module| {
            module
                .metadata
                .entry
                .as_ref()
                .is_some_and(|entry| entry.entry_point.ends_with("provider/@entry.moth"))
        })
        .expect("the provider entry must compile as its own page, not into the consumer start");
    assert_start_result(provider, true);

    let mut expectation = output_expectation("consumer-only");
    expectation.rendered_output.not_contains =
        vec!["provider-error".to_owned(), "provider-ran".to_owned()];
    let mut case = success_test_case(BackendId::Html, expectation);
    case.entry_path = fixture.entry.clone();
    case.fixture_root = fixture.directory.path().to_path_buf();
    let result = execute_test_case(&case);
    assert!(
        result.passed,
        "{:?} {:?}",
        result.failure_reason, result.messages
    );
}

#[test]
fn synthetic_start_expected_entry_code_from_linked_source_dependency_passes() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();

    // Project discovery links the support package; single-file entry coverage stays separate.
    for code in [0, u32::MAX] {
        let fixture = EntryFixture::new(
            "@support load\n\
             io.line(\"before-failure\")\n\
             $runtime\n[:staged-before-failure]\n\
             value = load()!\n\
             io.line(\"after-failure\")\n\
             $runtime\n[:after-failure-[value]]\n",
            true,
        );
        fs::create_dir(fixture.directory.path().join("src/support"))
            .expect("should create source dependency");
        fs::write(
            fixture.directory.path().join("src/support/@package.moth"),
            format!(
                "$export\n\
                     load {{  -> String, Error!:\n\
                         return! Error(message = \"application-secret\", code = {code})\n\
                     }}\n"
            ),
        )
        .expect("should write fallible source dependency");

        let mut expectation = output_expectation("before-failure");
        expectation.rendered_output.entry_error_code = Some(code);
        expectation.rendered_output.not_contains = vec![
            "staged-before-failure".to_owned(),
            "after-failure".to_owned(),
            "application-secret".to_owned(),
        ];
        let mut case = success_test_case(BackendId::Html, expectation);
        case.entry_path = fixture.entry.clone();
        case.fixture_root = fixture.directory.path().to_path_buf();
        let result = execute_test_case(&case);

        assert!(
            result.passed,
            "linked entry code {code}: {:?} {:?}",
            result.failure_reason, result.messages
        );
    }
}

#[test]
fn synthetic_start_canonical_postfix_case_executes() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let cases = super::super::fixture::load_canonical_case_specs(
        Path::new("tests/cases/result_postfix_in_start_code_success"),
        None,
    )
    .expect("canonical top-level propagation case must load");
    assert_eq!(cases.len(), 1);
    let result = execute_test_case(&cases[0]);
    assert!(
        result.passed,
        "{:?} {:?}",
        result.failure_reason, result.messages
    );
}

#[test]
fn synthetic_start_failure_publishes_no_staged_runtime_fragments() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for directory_entry in [true, false] {
        for (source, code) in [
            (
                "load {  -> String, Error!:\n    return! Error(message = \"application-secret\", code = 0)\n}\n\
             [:static-survives]\n\
             io.line(\"before-failure\")\n\
             $runtime\n[:staged-before-failure]\n\
             value = load()!\n\
             io.line(\"after-failure\")\n\
             $runtime\n[:after-failure-[value]]\n",
                0,
            ),
            (
                "left ~= 1\nright ~= 0\n\
             [:static-survives]\n\
             io.line(\"before-failure\")\n\
             $runtime\n[:staged-before-failure]\n\
             value = left // right\n\
             io.line(\"after-failure\")\n\
             $runtime\n[:after-failure-[value]]\n",
                300,
            ),
            (
                "left ~= 2147483647\nright ~= 1\n\
             [:static-survives]\n\
             io.line(\"before-failure\")\n\
             $runtime\n[:staged-before-failure]\n\
             value = left + right\n\
             io.line(\"after-failure\")\n\
             $runtime\n[:after-failure-[value]]\n",
                301,
            ),
        ] {
            let fixture = EntryFixture::new(source, directory_entry);
            let (mut built, warnings) = fixture.build_with_warnings(&[]);
            let html = built
                .project
                .output_files
                .iter()
                .find_map(|output| {
                    if let FileKind::Html(html) = output.file_kind() {
                        Some(html)
                    } else {
                        None
                    }
                })
                .expect("fallible entry must emit HTML");
            assert!(
                html.contains("static-survives"),
                "static fragment remains independently published"
            );

            let rendered = execute_html_harness_for_test(&mut built)
                .expect("failed start must still produce a valid harness summary");
            assert_eq!(
                rendered.events(),
                &[
                    RuntimeEvent::Console {
                        text: "before-failure".to_owned()
                    },
                    RuntimeEvent::EntryFailure { code },
                ],
                "{source}",
            );
            assert_eq!(rendered.combined_output(), "before-failure", "{source}");
            assert!(
                rendered.slot_outputs().is_empty(),
                "failed start must publish no staged fragments"
            );
            assert!(
                rendered.runtime_error_message().is_none(),
                "entry failure is not an uncaught Error"
            );
            for forbidden in [
                "after-failure",
                "staged-before-failure",
                "application-secret",
            ] {
                assert!(
                    !rendered.combined_output().contains(forbidden),
                    "{source}: {forbidden}"
                );
            }

            let expectation = output_expectation("before-failure");
            let case = success_test_case(BackendId::Html, expectation.clone());
            let result = validate_success_result(&case, built, warnings, &expectation);
            assert!(
                !result.passed,
                "a failed start must not satisfy a success expectation"
            );
            assert_eq!(
                result.failure_kind,
                Some(FailureKind::EntryFailed),
                "{source}"
            );
            let reason = result
                .failure_reason
                .expect("entry failure must report a generic notice");
            assert_eq!(
                reason,
                format!("rendered_output: {}", ENTRY_FAILURE_NOTICE.trim_end())
            );
            assert!(!reason.contains("application-secret"), "{reason}");
        }
    }
}

#[test]
fn synthetic_start_dynamic_zero_range_step_is_entry_failure_without_body_output() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for directory_entry in [true, false] {
        let fixture = EntryFixture::new(
            "step ~= 0\n\
             loop 0 to 3 by step |value| {\n\
                 io.line(\"range-body-ran\")\n\
             }\n",
            directory_entry,
        );
        let (mut built, warnings) = fixture.build_with_warnings(&[]);
        let rendered = execute_html_harness_for_test(&mut built)
            .expect("zero range step must produce a valid entry failure summary");
        assert_eq!(
            rendered.events(),
            &[RuntimeEvent::EntryFailure { code: 306 }]
        );
        assert_eq!(
            rendered.combined_output(),
            "",
            "zero step must fail before the loop body"
        );
        assert!(
            rendered.slot_outputs().is_empty(),
            "zero step must publish no loop-body fragments"
        );
        assert!(
            rendered.runtime_error_message().is_none(),
            "zero step is an entry failure, not an uncaught Error"
        );

        let expectation = output_expectation("range-body-ran");
        let case = success_test_case(BackendId::Html, expectation.clone());
        let result = validate_success_result(&case, built, warnings, &expectation);
        assert!(
            !result.passed,
            "a zero-step start must not satisfy a success expectation"
        );
        assert_eq!(result.failure_kind, Some(FailureKind::EntryFailed));
    }
}

#[test]
fn synthetic_start_release_fallback_is_fixed_text_and_preserves_earlier_io() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let source = "load {  -> String, Error!:\n\
         return! Error(message = \"application-secret\", code = 0)\n\
     }\n\
     [:static-survives]\n\
     io.line(\"before-failure\")\n\
     $runtime\n[:staged-before-failure]\n\
     value = load()!\n\
     io.line(\"after-failure\")\n";
    for release in [false, true] {
        let fixture = EntryFixture::new(source, true);
        let flags: &[Flag] = if release { &[Flag::Release] } else { &[] };
        let mut built = fixture.build(flags);
        let html = built
            .project
            .output_files
            .iter()
            .find_map(|output| {
                if let FileKind::Html(html) = output.file_kind() {
                    Some(html.clone())
                } else {
                    None
                }
            })
            .expect("fallible entry must emit HTML");
        assert!(
            html.contains("static-survives"),
            "static HTML remains in the release document"
        );
        let fallback_call = format!("document.createTextNode({RELEASE_ENTRY_FAILURE_NOTICE:?})");
        if release {
            assert!(
                html.contains(&fallback_call),
                "release profile must emit the fixed text node"
            );
            assert!(!html.contains("insertAdjacentHTML(\"beforeend\", moth_result"));
        } else {
            assert!(
                !html.contains(&fallback_call),
                "dev pages must not insert the release notice"
            );
            assert!(!html.contains(RELEASE_ENTRY_FAILURE_NOTICE));
        }
        let rendered = execute_html_harness_for_test(&mut built)
            .expect("release and dev failures must remain harness-observable");
        assert_eq!(
            rendered.events(),
            &[
                RuntimeEvent::Console {
                    text: "before-failure".to_owned()
                },
                RuntimeEvent::EntryFailure { code: 0 },
            ],
        );
        assert!(rendered.slot_outputs().is_empty());
        assert!(!rendered.combined_output().contains("application-secret"));
        assert!(!rendered.combined_output().contains("after-failure"));
    }
}

#[test]
fn synthetic_start_root_assertion_remains_an_unexpected_runtime_error() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for directory_entry in [true, false] {
        let fixture = EntryFixture::new(
            "io.line(\"before-assertion\")\n$runtime\n[:staged-before-assertion]\n\
             assert(false, \"root invariant failed\")\n",
            directory_entry,
        );
        let (mut built, warnings) = fixture.build_with_warnings(&[]);
        let rendered = execute_html_harness_for_test(&mut built)
            .expect("root assertion must retain the uncaught Error protocol");
        assert_eq!(rendered.combined_output(), "before-assertion");
        assert!(rendered.slot_outputs().is_empty());
        assert!(matches!(
            rendered.events().last(),
            Some(RuntimeEvent::RuntimeError { message }) if message.contains("root invariant failed")
        ));

        let expectation = output_expectation("unreachable");
        let case = success_test_case(BackendId::Html, expectation.clone());
        let result = validate_success_result(&case, built, warnings, &expectation);
        assert!(!result.passed);
        assert_eq!(result.failure_kind, Some(FailureKind::HarnessFailed));
        assert!(
            result
                .failure_reason
                .is_some_and(|reason| reason.contains("root invariant failed"))
        );
    }
}

#[test]
fn synthetic_start_stack_overflow_is_a_host_fault_not_a_caught_failure() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for directory_entry in [true, false] {
        let fixture = EntryFixture::new(
            "boom {depth I32  -> I32:\n\
             \x20   return boom(depth + 1)\n\
             }\n\
             io.line(\"before-overflow\")\n\
             result = boom(0) catch {\n\
             \x20   io.line(\"handler-ran\")\n\
             \x20   then 0 - 99\n\
             }\n",
            directory_entry,
        );
        let (mut built, warnings) = fixture.build_with_warnings(&[]);
        let harness_error = match execute_html_harness_for_test(&mut built) {
            Ok(rendered) => panic!(
                "stack exhaustion must not produce a classified render; events: {:?}",
                rendered.events()
            ),
            Err(error) => error,
        };
        assert!(
            harness_error
                .message
                .contains("Maximum call stack size exceeded"),
            "stack exhaustion must surface the host RangeError, got: {}",
            harness_error.message
        );

        let expectation = output_expectation("before-overflow");
        let case = success_test_case(BackendId::Html, expectation.clone());
        let result = validate_success_result(&case, built, warnings, &expectation);
        assert!(!result.passed);
        assert_eq!(result.failure_kind, Some(FailureKind::HarnessFailed));
        assert_ne!(result.failure_kind, Some(FailureKind::EntryFailed));
        assert!(
            result
                .failure_reason
                .is_some_and(|reason| !reason.contains("handler-ran")),
            "the catch handler must not observe stack exhaustion"
        );
    }
}
