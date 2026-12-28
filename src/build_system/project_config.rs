//! Stage 0 config loading and settings application for Moth projects.
//!
//! WHAT: owns the public entry points for loading `@config.moth` before compilation starts: locating
//! the file, reading it, calling the compiler's config compilation service and applying the folded
//! values it returns.
//! WHY: which file is the project's config, what its keys mean and how accepted values reach
//! [`Config`] is build policy. The stage sequence that turns config source into folded values is
//! compiler-owned, so this module composes no frontend stage itself.
mod validation;

use validation::ConfigApplyError;
pub(crate) use validation::validate_directory_output_settings;

use crate::build_system::create_project_modules::extract_source_code;
use crate::build_system::create_project_modules::source_loading::{
    SourceReadError, registered_source_read_error, retained_source_error,
};
use crate::build_system::output::{OutputRootSettings, ValidatedDirectoryOutputSettings};
use crate::build_system::path_validation::exact_entry_exists;
use crate::builder_surface::{BuilderSurface, SourceFileKind};
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_errors::{InfrastructureErrors, InfrastructureFailure};
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    project_config, token_lexical,
};
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, DiagnosticBag, InvalidConfigReason, PreparedFailure,
};
use crate::compiler_frontend::headers::ExternalPackageDeclaration;
use crate::compiler_frontend::module_compilation::{
    ConstExecutionLimits, DEFAULT_MAX_ERRORS_PER_MODULE, DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS,
};
use crate::compiler_frontend::semantic_identity::ExactPackageBuild;
use crate::compiler_frontend::single_source_compilation::{
    CompiledConfigSource, ConfigCompilationOutcome, ConfigCompilationRequest, compile_config_source,
};
use crate::compiler_frontend::source::{
    LocalSpan, SourceDatabase, SourceDatabaseBuilder, SourceDatabaseError, SourceKind, SourceSpan,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::settings::{
    BuilderSettings, CONFIG_FILE_NAME, Config, DEFAULT_MAX_ERRORS_PER_PROJECT,
};

use moth_lexical::identifier::is_identifier;
use std::path::Path;
use std::sync::Arc;

/// Folded build controls and direct package requests, separate from published project fields.
#[derive(Default)]
pub(crate) struct LoadedProjectConfig {
    pub(crate) outputs: Option<ValidatedDirectoryOutputSettings>,
    pub(crate) declarations: Vec<ExternalPackageDeclaration>,
    pub(crate) authored_libraries: Option<Vec<String>>,
}

#[derive(Clone, Copy)]
enum ProjectConfigMode<'a> {
    Project,
    SelectedPackage {
        name: &'a str,
        build: &'a ExactPackageBuild,
        project_root: &'a Path,
    },
}

pub(crate) enum ProjectConfigFailure {
    Prepared(PreparedFailure),
    Diagnosed(DiagnosticReportSet),
    Infrastructure(InfrastructureErrors),
}

impl From<PreparedFailure> for ProjectConfigFailure {
    fn from(failure: PreparedFailure) -> Self {
        Self::Prepared(failure)
    }
}

fn append_config_source_finalization_failure(
    failure: PreparedFailure,
    finish_error: InfrastructureFailure,
) -> PreparedFailure {
    match failure {
        PreparedFailure::Diagnosed(_) => PreparedFailure::Infrastructure(finish_error.into()),
        PreparedFailure::Infrastructure(mut errors) => {
            errors.push(finish_error);
            PreparedFailure::Infrastructure(errors)
        }
    }
}

fn capture_root_diagnostics(
    diagnostics: Vec<DiagnosticDraft>,
    root_string_table: &StringTable,
) -> PreparedFailure {
    match PreparedDiagnosticBatch::capture_from_root_string_table(
        DiagnosticBag::from_diagnostics(diagnostics),
        root_string_table,
        None,
        || None,
    ) {
        Ok(batch) => PreparedFailure::Diagnosed(batch),
        Err(error) => PreparedFailure::from(error),
    }
}

// -------------------------
//  Config Parse Services
// -------------------------

/// Focused frontend services passed into config parsing so `@config.moth` can use the selected
/// compiler and builder capability metadata.
///
/// WHAT: bundles the style directives and the complete builder surface (external packages,
/// source-backed packages, and config keys) that config parsing needs.
/// WHY: `bootstrap_project_build` already computes `BuilderSurface` before config loading. Threading
/// it through config parsing keeps selected capability metadata available before provider discovery.
pub(crate) struct ProjectConfigParseServices<'a> {
    pub style_directives: &'a StyleDirectiveRegistry,
    pub frontend_surface: &'a BuilderSurface,
    /// Typed explicit inputs supplied by the command or programmatic build caller.
    pub build_config_inputs: &'a BuildConfigInputSet,
}

// -------------------------
//  Public API
// -------------------------

/// Load and validate the project config from `@config.moth` before compilation begins (Stage 0).
///
/// Directory projects treat `@config.moth` as optional. Single-file compilation keeps its separate
/// no-config policy because `entry_dir` is not a directory.
pub(crate) fn load_project_config(
    config: &mut Config,
    services: &ProjectConfigParseServices<'_>,
    project_source_builder: &mut Option<SourceDatabaseBuilder>,
    string_table: &mut StringTable,
) -> Result<LoadedProjectConfig, ProjectConfigFailure> {
    if let Some(source_builder) = project_source_builder.as_mut() {
        source_builder.clear_config_source_id();
    }
    let config_path = config.config_file_path();

    // Single-file compilation uses its separate synthetic path and must not probe a
    // `<file>/@config.moth` path. Directory projects alone select an authored config.
    if !config.entry_dir.is_dir() {
        reset_project_config_state(config);
        return Ok(LoadedProjectConfig::default());
    }

    let config_exists = match std::fs::symlink_metadata(&config_path) {
        Ok(metadata) => {
            // The reserved filename does not apply to a directory or a directory symlink.
            if metadata.is_dir() || (metadata.is_symlink() && config_path.is_dir()) {
                false
            } else {
                // The reserved spelling is exact even on case-insensitive filesystems.
                exact_entry_exists(&config.entry_dir, CONFIG_FILE_NAME.as_ref())
                    .map_err(PreparedFailure::from)?
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(PreparedFailure::from(InfrastructureFailure::filesystem(
                CompilerStage::ProjectBuildAssembly,
                &config_path,
                format!("Failed to inspect config path: {error}"),
            ))
            .into());
        }
    };

    if !config_exists {
        reset_project_config_state(config);

        if config.entry_dir.is_dir() {
            let defaults_result = {
                let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
                validation::apply_config_settings(
                    config,
                    &[],
                    &services.frontend_surface.config_schemas,
                    false,
                    None,
                    &mut diagnostic_strings,
                )
            };
            if let Err(ConfigApplyError::Diagnostics(errors)) = defaults_result {
                return Err(ProjectConfigFailure::Prepared(capture_root_diagnostics(
                    errors,
                    string_table,
                )));
            }
            if let Err(ConfigApplyError::Compiler(error)) = defaults_result {
                return Err(ProjectConfigFailure::Prepared(PreparedFailure::from(error)));
            }
            apply_directory_name_default(config, string_table)
                .map_err(ProjectConfigFailure::Prepared)?;
        }

        let outputs = validate_directory_output_settings_if_needed(config, string_table)?;
        return Ok(LoadedProjectConfig {
            outputs,
            ..LoadedProjectConfig::default()
        });
    }

    if project_source_builder.is_none() {
        return Err(PreparedFailure::from(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "@config.moth exists but the project source database is absent",
        ))
        .into());
    }

    let loaded = compile_project_config_file(
        config,
        &config_path,
        services,
        project_source_builder,
        string_table,
    )?;
    if config.entry_dir.is_dir() {
        apply_directory_name_default(config, string_table)
            .map_err(ProjectConfigFailure::Prepared)?;
    }
    Ok(loaded)
}

/// Clear authored project/config state so one reload cannot retain another config's facts.
fn reset_project_config_state(config: &mut Config) {
    config.project_name.clear();
    config.version = None;
    config.author = None;
    config.license = None;
    config.config_resolution_records.clear();
    config.project_field_config_dependencies.clear();
    config.setting_spans.clear();
    config.output_roots = OutputRootSettings::default();
    config.validated_package_libraries.clear();
    config.builder_settings = BuilderSettings::default();
    config.max_errors_per_module = Some(DEFAULT_MAX_ERRORS_PER_MODULE);
    config.max_errors_per_project = Some(DEFAULT_MAX_ERRORS_PER_PROJECT);
    config.const_execution_limits = ConstExecutionLimits::default();
    config.template_const_loop_iteration_limit = DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS;
}

const PROJECT_NAME_FALLBACK_EXPECTATION: &str =
    "a valid Moth project identifier, supplied as `[in project_name:my_project]`";

/// Apply the selected directory name as the default project identity.
///
/// WHAT: when no `project_name` was supplied, use the exact final component of the selected
/// directory without rewriting its spelling. An invalid identifier is a user diagnostic rather
/// than a silently sanitised name.
/// WHY: directory compilation is valid without `@config.moth`, while stable project identity still
/// needs one canonical name. Scaffolding writes an explicit valid name so this fallback is mostly
/// invisible.
fn apply_directory_name_default(
    config: &mut Config,
    string_table: &mut StringTable,
) -> Result<(), PreparedFailure> {
    if !config.project_name.is_empty() {
        return Ok(());
    }

    // The selected directory may be spelled `.` or relatively; canonicalize only to read its
    // final component. The name never derives from an absolute path spelling.
    let selected_directory =
        std::fs::canonicalize(&config.entry_dir).unwrap_or_else(|_| config.entry_dir.clone());
    let directory_name = selected_directory
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty());

    let Some(directory_name) = directory_name else {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
        return Err(capture_root_diagnostics(
            vec![project_config::invalid_config_reason(
                Some(diagnostic_strings.intern("project_name")),
                InvalidConfigReason::InvalidProjectSettingValue {
                    value: diagnostic_strings.intern("<selected directory>"),
                    expected: diagnostic_strings.intern(PROJECT_NAME_FALLBACK_EXPECTATION),
                },
                None,
            )],
            diagnostic_strings.strings(),
        ));
    };

    if !is_identifier(directory_name) {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
        return Err(capture_root_diagnostics(
            vec![project_config::invalid_config_reason(
                Some(diagnostic_strings.intern("project_name")),
                InvalidConfigReason::InvalidProjectSettingValue {
                    value: diagnostic_strings.intern(directory_name),
                    expected: diagnostic_strings.intern(PROJECT_NAME_FALLBACK_EXPECTATION),
                },
                None,
            )],
            diagnostic_strings.strings(),
        ));
    }

    config.project_name = directory_name.to_owned();
    Ok(())
}

// -------------------------
//  Internal Orchestration
// -------------------------

/// Compile `@config.moth` and apply its supplied settings to the `Config` struct.
///
/// WHY: config uses normal Moth syntax, so Stage 0 hands the source to the compiler's config
/// compilation service and then applies the typed settings it returns.
pub(crate) fn compile_project_config_file(
    config: &mut Config,
    config_path: &Path,
    services: &ProjectConfigParseServices<'_>,
    project_source_builder: &mut Option<SourceDatabaseBuilder>,
    string_table: &mut StringTable,
) -> Result<LoadedProjectConfig, ProjectConfigFailure> {
    compile_config_file(
        config,
        config_path,
        services,
        project_source_builder,
        string_table,
        ProjectConfigMode::Project,
    )
}

/// Load an already selected package's required config using its own mutable compilation owners.
///
/// The selector checks the reserved file's presence before calling so a missing config is
/// diagnosed in the declaring boundary. Command/API inputs belong to the consumer, not this build.
#[allow(
    clippy::too_many_arguments,
    reason = "selected metadata and its diagnostic root are independent of the mutable package owners"
)]
pub(crate) fn compile_selected_package_config(
    config: &mut Config,
    config_path: &Path,
    services: &ProjectConfigParseServices<'_>,
    project_source_builder: &mut Option<SourceDatabaseBuilder>,
    string_table: &mut StringTable,
    expected_name: &str,
    expected_build: &ExactPackageBuild,
    project_root: &Path,
) -> Result<LoadedProjectConfig, ProjectConfigFailure> {
    compile_config_file(
        config,
        config_path,
        services,
        project_source_builder,
        string_table,
        ProjectConfigMode::SelectedPackage {
            name: expected_name,
            build: expected_build,
            project_root,
        },
    )
}

fn compile_config_file(
    config: &mut Config,
    config_path: &Path,
    services: &ProjectConfigParseServices<'_>,
    project_source_builder: &mut Option<SourceDatabaseBuilder>,
    string_table: &mut StringTable,
    mode: ProjectConfigMode<'_>,
) -> Result<LoadedProjectConfig, ProjectConfigFailure> {
    reset_project_config_state(config);
    let source_builder = project_source_builder.as_mut().ok_or_else(|| {
        PreparedFailure::from(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "project config source database is absent",
        ))
    })?;
    source_builder.clear_config_source_id();
    let canonical_config_path = std::fs::canonicalize(config_path).map_err(|error| {
        PreparedFailure::from(InfrastructureFailure::filesystem(
            CompilerStage::ProjectBuildAssembly,
            config_path,
            format!("Failed to canonicalize config path: {error}"),
        ))
    })?;
    let canonical_project_root = std::fs::canonicalize(&config.entry_dir).map_err(|error| {
        PreparedFailure::from(InfrastructureFailure::filesystem(
            CompilerStage::ProjectBuildAssembly,
            &config.entry_dir,
            format!("Failed to canonicalize selected project directory: {error}"),
        ))
    })?;
    if crate::build_system::output::is_publication_path(&canonical_config_path) {
        return Err(PreparedFailure::from(InfrastructureFailure::filesystem(
            CompilerStage::ProjectBuildAssembly,
            config_path,
            "@config.moth cannot select a private output recovery file",
        ))
        .into());
    }
    if !canonical_config_path.starts_with(&canonical_project_root) {
        return Err(PreparedFailure::from(InfrastructureFailure::filesystem(
            CompilerStage::ProjectBuildAssembly,
            &canonical_config_path,
            "@config.moth resolves outside the selected project directory; project config must not be linked from outside the build root",
        ))
        .into());
    }

    // Config ordinarily uses its own directory for logical paths. Selected package diagnostics
    // report the installed location relative to the invoking project, without sharing its owner.
    let project_config_path;
    let logical_anchor = match mode {
        ProjectConfigMode::Project => canonical_config_path.as_path(),
        ProjectConfigMode::SelectedPackage { project_root, .. } => {
            // Insert's fallback roots logical paths at the parent of its entry-file anchor.
            project_config_path = project_root.join(CONFIG_FILE_NAME);
            &project_config_path
        }
    };
    let config_file_id = source_builder
        .sources_mut()
        .insert(
            canonical_config_path.clone(),
            SourceKind::Compiler(SourceFileKind::Moth),
            logical_anchor,
            None,
            string_table,
        )
        .map_err(|error| match error {
            SourceDatabaseError::Capacity(capacity) => capture_root_diagnostics(
                vec![token_lexical::source_span_capacity(
                    0,
                    u32::MAX,
                    capacity.resource(),
                    None,
                )],
                string_table,
            ),
            SourceDatabaseError::Infrastructure(error) => PreparedFailure::from(error),
        })?;
    // Carry the bootstrap-registered config identity through Stage 0 construction. The canonical
    // path stays owned by this source slot; consumers borrow it through this ID.
    source_builder.set_config_source_id(config_file_id);

    let mut path_fork = PathInternerFork::empty();
    let source_code = match extract_source_code(&canonical_config_path) {
        Ok(source_code) => source_code,
        Err(SourceReadError::Infrastructure(infrastructure)) => {
            source_builder
                .sources_mut()
                .record_source_load_error(config_file_id, infrastructure.clone())
                .map_err(PreparedFailure::from)?;
            return Err(PreparedFailure::from(infrastructure).into());
        }
        Err(SourceReadError::NonUtf8) => {
            let failure = registered_source_read_error(
                SourceReadError::NonUtf8,
                config_file_id,
                source_builder.sources(),
                &mut path_fork,
            );
            return Err(failure
                .into_failure(string_table, Arc::new(path_fork.shared_table()))
                .into());
        }
    };
    if let Err(error) = source_builder
        .sources_mut()
        .retain_text(config_file_id, source_code)
    {
        let failure = retained_source_error(
            error,
            config_file_id,
            source_builder.sources(),
            &mut path_fork,
        );
        return Err(failure
            .into_failure(string_table, Arc::new(path_fork.shared_table()))
            .into());
    }
    let source_code = source_builder
        .sources()
        .retained_text(config_file_id)
        .ok_or_else(|| {
            PreparedFailure::from(InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                "registered config source lost its retained source text",
            ))
        })?;
    let empty_inputs = BuildConfigInputSet::new();
    let build_config_inputs = match mode {
        ProjectConfigMode::Project => services.build_config_inputs,
        ProjectConfigMode::SelectedPackage { .. } => &empty_inputs,
    };
    let config_schemas = &services.frontend_surface.config_schemas;
    let reserved_record_names = config_schemas.reserved_record_names().collect::<Vec<_>>();
    let ConfigCompilationOutcome {
        result,
        file_id: outcome_file_id,
        span_builder,
    } = compile_config_source(
        ConfigCompilationRequest {
            authored_path: config_path,
            file_id: config_file_id,
            source_code,
            style_directives: services.style_directives,
            binding_packages: &services.frontend_surface.binding_packages,
            build_config_inputs,
            builder_config_globals: services.frontend_surface.config_globals(),
            destinations: config_schemas.destinations(),
            reserved_record_names: &reserved_record_names,
        },
        string_table,
    );
    let mut compiler_failure = None;
    let validated_config = match result {
        Ok(compiled_config) => Some(
            validate_and_apply_compiled_config(
                config,
                &compiled_config,
                services,
                string_table,
                mode,
                SourceSpan::new(config_file_id, LocalSpan::source_start()),
            )
            .map(|settings| (compiled_config, settings))
            .map_err(ProjectConfigFailure::Prepared),
        ),
        Err(failure) => {
            compiler_failure = Some(failure);
            None
        }
    };

    // The config producer is done. Success keeps the owner live for later project sources; a
    // build-owned config failure returns it to bootstrap for terminal finalization. Compiler
    // diagnostics are terminal immediately and consume the owner below.
    source_builder.retain_span_builder(outcome_file_id, span_builder);
    if let Err(finish_error) = source_builder.finish_source(outcome_file_id) {
        if let Some(failure) = compiler_failure {
            return Err(ProjectConfigFailure::Prepared(
                append_config_source_finalization_failure(failure, finish_error),
            ));
        }
        return match validated_config {
            Some(Err(ProjectConfigFailure::Prepared(failure))) => {
                Err(ProjectConfigFailure::Prepared(
                    append_config_source_finalization_failure(failure, finish_error),
                ))
            }
            Some(Err(failure)) => Err(failure),
            Some(Ok(_)) | None => Err(PreparedFailure::from(finish_error).into()),
        };
    }

    if let Some(failure) = compiler_failure {
        if let Err(finish_error) = source_builder.assemble_finalized_tables() {
            return Err(ProjectConfigFailure::Prepared(
                append_config_source_finalization_failure(failure, finish_error),
            ));
        }
        let source_owner = project_source_builder
            .take()
            .expect("the config source owner remains available through span finalization");
        let source_database = match source_owner.finish() {
            Ok(source_database) => source_database,
            Err(finish_error) => {
                return Err(ProjectConfigFailure::Prepared(
                    append_config_source_finalization_failure(failure, finish_error),
                ));
            }
        };
        return match finalize_compiler_diagnostic_failure(
            failure,
            source_database,
            string_table.take_for_handoff(),
        ) {
            Ok(reports) => Err(ProjectConfigFailure::Diagnosed(reports)),
            Err(errors) => Err(ProjectConfigFailure::Infrastructure(errors)),
        };
    }

    let (compiled_config, (outputs, authored_libraries)) =
        validated_config.expect("a successful config compilation has a validation outcome")?;

    // Keep the compiler-owned input provenance for this boundary's own @project interface.
    config.config_resolution_records = compiled_config.resolution_records;
    Ok(LoadedProjectConfig {
        outputs,
        declarations: compiled_config.external_package_declarations,
        authored_libraries,
    })
}

fn finalize_compiler_diagnostic_failure(
    failure: PreparedFailure,
    source_database: SourceDatabase,
    string_table: StringTable,
) -> Result<DiagnosticReportSet, InfrastructureErrors> {
    let source_database = Arc::new(source_database);
    let mut accumulator = BoundaryAccumulator::with_root_string_table(string_table);
    match failure {
        PreparedFailure::Diagnosed(batch) => {
            accumulator.append_prepared(batch, Some((source_database, None)));
        }
        PreparedFailure::Infrastructure(errors) => {
            accumulator.append_infrastructure(errors);
        }
    }
    accumulator.finish(InstallMode::Frozen)
}

fn validate_and_apply_compiled_config(
    config: &mut Config,
    compiled_config: &CompiledConfigSource,
    services: &ProjectConfigParseServices<'_>,
    string_table: &mut StringTable,
    mode: ProjectConfigMode<'_>,
    config_start: SourceSpan,
) -> Result<
    (
        Option<ValidatedDirectoryOutputSettings>,
        Option<Vec<String>>,
    ),
    PreparedFailure,
> {
    let mut errors = Vec::new();
    let validation_result = {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
        validation::apply_config_settings(
            config,
            &compiled_config.settings,
            &services.frontend_surface.config_schemas,
            matches!(mode, ProjectConfigMode::SelectedPackage { .. }),
            Some(config_start),
            &mut diagnostic_strings,
        )
    };
    let authored_libraries = match validation_result {
        Ok(libraries) => libraries,
        Err(ConfigApplyError::Diagnostics(validation_errors)) => {
            errors = validation_errors;
            None
        }
        Err(ConfigApplyError::Compiler(error)) => {
            return Err(PreparedFailure::from(error));
        }
    };

    if errors.is_empty()
        && let ProjectConfigMode::SelectedPackage { name, build, .. } = mode
    {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
        errors = validation::validate_selected_package_metadata(
            config,
            &compiled_config.settings,
            name,
            build,
            config_start,
            &mut diagnostic_strings,
        );
    }

    // Only the consuming project owns directory outputs. Keep selected package config private.
    let outputs = if matches!(mode, ProjectConfigMode::Project) && config.entry_dir.is_dir() {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
        validation::validate_available_directory_output_settings(
            config,
            &mut diagnostic_strings,
            &mut errors,
        )
    } else {
        None
    };

    if errors.is_empty() {
        Ok((outputs, authored_libraries))
    } else {
        Err(capture_root_diagnostics(errors, string_table))
    }
}

fn validate_directory_output_settings_if_needed(
    config: &Config,
    string_table: &mut StringTable,
) -> Result<Option<ValidatedDirectoryOutputSettings>, PreparedFailure> {
    if !config.entry_dir.is_dir() {
        return Ok(None);
    }

    let validation_result = {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
        validate_directory_output_settings(config, &mut diagnostic_strings)
    };
    validation_result
        .map(Some)
        .map_err(|diagnostics| capture_root_diagnostics(diagnostics, string_table))
}
