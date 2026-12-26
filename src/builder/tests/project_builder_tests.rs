//! Check and build share definition, compilation and validation. Only a successful build
//! may enter emission. Record each callback against real projects to distinguish these stages.

use crate::builder::{
    BuildArtifacts, BuildContext, BuildRequest, BuilderDefinition, CompiledProject, Error,
    ErrorKind, ProjectBuilder, build_project, check_project,
};
use crate::compiler_frontend::compiler_errors::{InfrastructureErrors, InfrastructureFailure};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
use std::cell::Cell;
#[cfg(unix)]
use std::ffi::OsString;
use std::fs;
#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;
use std::path::Path;

/// Supplies only the mandatory `project_name` setting because the test builder registers no others.
const CONFIG_SOURCE: &str = "[in project_name:docs]\n";

/// The smallest page that compiles without diagnostics.
const PAGE_SOURCE: &str = "[:<h1>About</h1>]\n";

/// Config that limits diagnostic discovery to one retained error per module.
const MODULE_LIMIT_CONFIG_SOURCE: &str = "[in project_name:docs]\n[in max_errors_per_module, 1]\n";

/// Two independent ordinary bodies, so the first retained error ends discovery early.
const TWO_FAILING_BODIES_PAGE_SOURCE: &str = "\
first {  -> I32:
    return missing_one
}

second {  -> I32:
    return missing_two
}
";

/// A record literal that is never closed, so the frontend rejects the project before any builder
/// runs.
const UNTERMINATED_RECORD_PAGE_SOURCE: &str = "stats #= (a = 1\n";

/// Repeated literal patterns that make later arms unreachable. The frontend reports three warnings
/// and the project still builds.
const DUPLICATE_LITERAL_PAGE_SOURCE: &str = r#"value ~= "hello"
result ~= "unset"

if value {
    case "hello": ~result = "one"
    case "hello": ~result = "two"
    case "hello": ~result = "three"
    case "hello": ~result = "four"
    else: ~result = "other"
}

$runtime
[:pattern_unreachable_after_duplicate_literal_warning result=[result]]
"#;

const INVALID_DEFINITION_MESSAGE: &str = "The test definition is invalid.";
const BUILD_FAILURE_MESSAGE: &str = "The test builder failed.";

/// What the recording builder's `build` does once the driver reaches it.
enum BuildBehaviour {
    /// Returns empty artifacts.
    Succeed,
    /// Returns a builder-authored error that the driver must hand back unchanged.
    Fail,
}

/// Test builder that counts how often the driver calls each trait method.
struct RecordingBuilder {
    definition_failure: Option<&'static str>,
    build_behaviour: BuildBehaviour,
    definition_calls: Cell<usize>,
    validation_calls: Cell<usize>,
    build_calls: Cell<usize>,
}

impl RecordingBuilder {
    fn new(build_behaviour: BuildBehaviour) -> Self {
        Self {
            definition_failure: None,
            build_behaviour,
            definition_calls: Cell::new(0),
            validation_calls: Cell::new(0),
            build_calls: Cell::new(0),
        }
    }
}

impl ProjectBuilder for RecordingBuilder {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        self.definition_calls.set(self.definition_calls.get() + 1);
        match self.definition_failure {
            Some(message) => Err(Error::invalid_definition(message)),
            None => BuilderDefinition::new("game").finish(),
        }
    }

    fn validate(&self, _: &CompiledProject) -> Result<(), Error> {
        self.validation_calls.set(self.validation_calls.get() + 1);
        Ok(())
    }

    fn build(
        &self,
        _project: &CompiledProject,
        (): Self::Validated,
        _context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        self.build_calls.set(self.build_calls.get() + 1);
        match self.build_behaviour {
            BuildBehaviour::Succeed => Ok(BuildArtifacts::new()),
            BuildBehaviour::Fail => Err(Error::build(BUILD_FAILURE_MESSAGE)),
        }
    }
}

fn project_temp_dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("should create project directory")
}

/// Writes a project whose `src/@entry.moth` holds `page_source`.
fn write_project(project_root: &Path, page_source: &str) {
    let src = project_root.to_path_buf();
    fs::create_dir_all(&src).expect("should create src");
    fs::write(project_root.join("@config.moth"), CONFIG_SOURCE).expect("should write config");
    fs::write(src.join("@entry.moth"), page_source).expect("should write @entry.moth source");
}

#[test]
fn definition_error_is_returned_without_building() {
    let temp_dir = project_temp_dir();
    write_project(temp_dir.path(), PAGE_SOURCE);
    let builder = RecordingBuilder {
        definition_failure: Some(INVALID_DEFINITION_MESSAGE),
        ..RecordingBuilder::new(BuildBehaviour::Succeed)
    };

    let request = BuildRequest::new(temp_dir.path());
    let checked = check_project(&builder, request.clone()).expect_err("invalid definition");
    assert_eq!(builder.definition_calls.get(), 1);
    let error = build_project(&builder, request).expect_err("invalid definition");

    assert_eq!(error, Error::invalid_definition(INVALID_DEFINITION_MESSAGE));
    assert_eq!(checked, error);
    assert_eq!(builder.definition_calls.get(), 2);
    assert_eq!(builder.validation_calls.get(), 0);
    assert_eq!(builder.build_calls.get(), 0);
}

#[test]
fn successful_build_returns_project_without_warnings() {
    let temp_dir = project_temp_dir();
    write_project(temp_dir.path(), PAGE_SOURCE);
    let builder = RecordingBuilder::new(BuildBehaviour::Succeed);

    let built = build_project(&builder, BuildRequest::new(temp_dir.path()))
        .expect("valid project should build");

    assert!(
        built
            .into_warnings()
            .expect("warning finalisation")
            .is_empty()
    );
    assert_eq!(builder.definition_calls.get(), 1);
    assert_eq!(builder.validation_calls.get(), 1);
    assert_eq!(builder.build_calls.get(), 1);
}

#[test]
fn missing_project_root_returns_infrastructure_error_without_building() {
    let temp_dir = project_temp_dir();
    let project_root = temp_dir.path().join("missing-project");
    let builder = RecordingBuilder::new(BuildBehaviour::Succeed);

    let request = BuildRequest::new(&project_root);
    let checked = check_project(&builder, request.clone()).expect_err("missing project root");
    let error = build_project(&builder, request).expect_err("missing project root");

    assert_eq!(checked.kind(), ErrorKind::Infrastructure);
    assert_eq!(error.kind(), ErrorKind::Infrastructure);
    assert_eq!(builder.validation_calls.get(), 0);
    assert_eq!(builder.build_calls.get(), 0);
}

#[test]
fn source_diagnostics_return_compilation_error_without_building() {
    let temp_dir = project_temp_dir();
    write_project(temp_dir.path(), UNTERMINATED_RECORD_PAGE_SOURCE);
    let builder = RecordingBuilder::new(BuildBehaviour::Succeed);

    let request = BuildRequest::new(temp_dir.path());
    let checked = check_project(&builder, request.clone()).expect_err("invalid entry");
    let error = build_project(&builder, request).expect_err("invalid entry");

    assert_eq!(builder.validation_calls.get(), 0);
    assert_eq!(checked, error);
    assert_eq!(error.kind(), ErrorKind::Compilation);
    assert!(
        error
            .messages()
            .iter()
            .any(|message| { message.split('|').nth(2) == Some("@entry.moth") }),
        "diagnosed source must retain its authored path"
    );
    assert!(
        error.discovery_stops.is_empty(),
        "an ordinary fail-fast diagnostic must not claim shortened discovery"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "The project failed to compile.\n{}",
            error.messages().join("\n")
        ),
        "complete checking must render only the summary and diagnostics"
    );
    assert_eq!(builder.build_calls.get(), 0);
}

#[test]
fn check_diagnoses_an_orphan_without_adding_it_to_the_build() {
    let root = project_temp_dir();
    write_project(root.path(), PAGE_SOURCE);
    fs::write(
        root.path().join("orphan.moth"),
        UNTERMINATED_RECORD_PAGE_SOURCE,
    )
    .expect("write unreferenced source");
    let builder = RecordingBuilder::new(BuildBehaviour::Succeed);
    let request = BuildRequest::new(root.path());

    let error = check_project(&builder, request.clone()).expect_err("invalid check-only source");
    assert_eq!(error.kind(), ErrorKind::Compilation);
    assert!(
        error
            .messages()
            .iter()
            .any(|line| line.split('|').nth(2) == Some("orphan.moth")),
        "{error}"
    );
    assert_eq!(builder.validation_calls.get(), 0);
    assert_eq!(builder.build_calls.get(), 0);

    build_project(&builder, request).expect("only the canonical entry should build");
    assert_eq!(builder.validation_calls.get(), 1);
    assert_eq!(builder.build_calls.get(), 1);
}

#[test]
fn diagnosed_build_exposes_module_allowance_stop_through_public_sdk() {
    let temp_dir = project_temp_dir();
    let src = temp_dir.path().to_path_buf();
    fs::create_dir_all(&src).expect("should create src");
    fs::write(
        temp_dir.path().join("@config.moth"),
        MODULE_LIMIT_CONFIG_SOURCE,
    )
    .expect("should write config");
    fs::write(src.join("@entry.moth"), TWO_FAILING_BODIES_PAGE_SOURCE)
        .expect("should write @entry.moth source");
    let builder = RecordingBuilder::new(BuildBehaviour::Succeed);

    let error = build_project(&builder, BuildRequest::new(temp_dir.path()))
        .expect_err("a module at its error allowance should fail the build");

    assert_eq!(error.kind(), ErrorKind::Compilation);
    assert_eq!(
        error.messages().len(),
        1,
        "module allowance one retains exactly one primary error"
    );
    assert_eq!(error.messages()[0].split('|').nth(2), Some("@entry.moth"));
    assert!(
        error
            .discovery_stops
            .contains(DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE),
        "SDK callers must receive the module allowance stop from the public driver"
    );
    let stop_line = error
        .discovery_stops
        .stop_line()
        .expect("module allowance must provide a stop line");
    assert_eq!(
        stop_line,
        "Diagnostic discovery stopped early (module error limit): later code was not checked."
    );
    assert!(
        !error
            .messages()
            .iter()
            .any(|message| message.contains(stop_line.as_str())),
        "the stop explanation must stay out of the diagnostic-only messages"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "The project failed to compile.\n{}\n{stop_line}",
            error.messages().join("\n")
        ),
        "SDK Display must append one stop line after the ordinary diagnostic lines"
    );
    assert_eq!(builder.build_calls.get(), 0);
}

#[test]
fn builder_error_is_returned_unchanged() {
    let temp_dir = project_temp_dir();
    write_project(temp_dir.path(), PAGE_SOURCE);
    let builder = RecordingBuilder::new(BuildBehaviour::Fail);

    let error = build_project(&builder, BuildRequest::new(temp_dir.path()))
        .expect_err("builder failure should fail the build");

    assert_eq!(error, Error::build(BUILD_FAILURE_MESSAGE));
    assert_eq!(builder.build_calls.get(), 1);
}

#[test]
fn warnings_are_returned_as_rendered_lines() {
    let temp_dir = project_temp_dir();
    write_project(temp_dir.path(), DUPLICATE_LITERAL_PAGE_SOURCE);
    let builder = RecordingBuilder::new(BuildBehaviour::Succeed);

    let request = BuildRequest::new(temp_dir.path());
    let checked = check_project(&builder, request.clone()).expect("warning-only check");
    assert_eq!(builder.definition_calls.get(), 1);
    assert_eq!(builder.validation_calls.get(), 1);
    assert_eq!(builder.build_calls.get(), 0);

    let built = build_project(&builder, request).expect("warning-only project should build");

    let warnings = built
        .into_warnings()
        .expect("warning finalisation should succeed");

    assert_eq!(checked, warnings);
    assert_eq!(builder.validation_calls.get(), 2);
    assert_eq!(
        warnings.len(),
        3,
        "each warning should render as one terse line at finalisation"
    );
    assert!(
        warnings.iter().all(|warning| {
            warning.starts_with("W|MOTH-RULE-0022|")
                && warning.split('|').nth(2) == Some("@entry.moth")
        }),
        "frozen warnings must retain their stable code and authored source path"
    );
    assert_eq!(builder.build_calls.get(), 1);
}

#[cfg(unix)]
#[test]
fn non_utf8_project_root_returns_infrastructure_error_without_building() {
    let project_root = OsString::from_vec(b"safe-\xFF-root".to_vec());
    let expected_path_debug = format!("{:?}", Path::new(&project_root));
    let builder = RecordingBuilder::new(BuildBehaviour::Succeed);

    let error = build_project(&builder, BuildRequest::new(project_root))
        .expect_err("non-UTF-8 project root should fail the build");

    assert_eq!(error.kind(), ErrorKind::Infrastructure);
    let rendered_error = error.to_string();
    assert!(
        rendered_error.contains(&expected_path_debug),
        "error should expose the unrepresentable root bytes: {rendered_error}"
    );
    assert!(
        !rendered_error.contains('\u{FFFD}'),
        "a non-UTF-8 rejection must not hide offending bytes behind lossy text: {rendered_error}"
    );
    assert_eq!(builder.build_calls.get(), 0);
}

#[test]
fn infrastructure_error_kind_uses_modern_failure_classification() {
    let compiler_detail = "typed internal failure detail";
    let compiler_error = Error::from_infrastructure_errors(
        InfrastructureFailure::internal(CompilerStage::ProjectBuildAssembly, compiler_detail)
            .into(),
    );
    assert_eq!(compiler_error.kind(), ErrorKind::CompilerBug);
    assert!(
        compiler_error.messages()[0].contains(compiler_detail),
        "terse compiler-bug reporting should retain the infrastructure cause"
    );

    let operational_detail = "typed filesystem failure detail";
    let operational_error = Error::from_infrastructure_errors(
        InfrastructureFailure::filesystem(
            CompilerStage::ProjectBuildAssembly,
            Path::new("project"),
            operational_detail,
        )
        .into(),
    );
    assert_eq!(operational_error.kind(), ErrorKind::Infrastructure);
    assert!(
        operational_error.messages()[0].contains(operational_detail),
        "terse operational reporting should retain the infrastructure cause"
    );

    let mut mixed_errors = InfrastructureErrors::new(InfrastructureFailure::filesystem(
        CompilerStage::ProjectBuildAssembly,
        Path::new("project"),
        operational_detail,
    ));
    mixed_errors.push(InfrastructureFailure::internal(
        CompilerStage::ProjectBuildAssembly,
        compiler_detail,
    ));
    let mixed_error = Error::from_infrastructure_errors(mixed_errors);
    assert_eq!(mixed_error.kind(), ErrorKind::CompilerBug);
    assert_eq!(mixed_error.messages().len(), 1);
    let record = &mixed_error.messages()[0];
    let operational_position = record
        .find(operational_detail)
        .expect("the operational primary cause must survive SDK conversion");
    let compiler_position = record
        .find(compiler_detail)
        .expect("the additional compiler cause must survive SDK conversion");
    assert!(operational_position < compiler_position);
}
