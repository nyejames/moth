//! Stage 0 application of supplied config settings.
//!
//! WHAT: applies each setting `@config.moth` supplied, then each default the file left out, to
//! [`Config`], and checks the domains, requirements and dependency policy the build system owns.
//! WHY: the config service types every value through its receiving slot, so this module never
//! re-checks a value's shape. Each setting is independent, so one bad setting doesn't stop another
//! from being checked.

use crate::build_system::output::{
    DEFAULT_DEV_OUTPUT, DEFAULT_RELEASE_OUTPUT, DEV_OUTPUT_FIELD, RELEASE_OUTPUT_FIELD,
    ValidatedDirectoryOutputSettings, ValidatedOutputFolder, canonical_output_root_for_identity,
    classify_output_folder, output_path_identity, validate_output_folder_containment,
};
use crate::builder_surface::config_schema::{ConfigSchemaField, ConfigSchemas};
use crate::compiler_frontend::build_config::FoldedConfigProjectFieldDependency;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::invalid_config_reason;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidConfigReason, InvalidOutputFolderReason,
};
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::module_compilation::{
    ConstExecutionLimits, DEFAULT_CONST_EXECUTION_MEMORY_LIMIT_BYTES,
    DEFAULT_CONST_EXECUTION_WORK_LIMIT, MAX_CONST_EXECUTION_MEMORY_LIMIT_BYTES,
    MAX_CONST_EXECUTION_WORK_LIMIT,
};
use crate::compiler_frontend::semantic_identity::ExactPackageBuild;
use crate::compiler_frontend::single_source_compilation::SuppliedConfigSetting;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::projects::settings::{
    Config, MAX_TEMPLATE_CONST_LOOP_ITERATIONS, TEMPLATE_CONST_LOOP_ITERATION_LIMIT_KEY,
};
use moth_lexical::identifier::is_identifier;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

use std::num::NonZeroU32;
use std::path::Path;

// -------------------------
//  Setting Application
// -------------------------

#[derive(Debug)]
pub(super) enum ConfigApplyError {
    Diagnostics(Vec<DiagnosticDraft>),
    Compiler(InfrastructureFailure),
}

/// Apply the supplied settings and the omitted defaults once each.
///
/// An absent config supplies nothing, so it reads the same defaults and requirements as an empty
/// one. `config_start` locates a missing setting in the file which omits it. Returns the authored `package_libraries` list, if any.
pub(super) fn apply_config_settings(
    config: &mut Config,
    supplied: &[SuppliedConfigSetting],
    schemas: &ConfigSchemas,
    package_version_fixed: bool,
    config_start: Option<SourceSpan>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<Option<Vec<String>>, ConfigApplyError> {
    let mut application = SettingApplication {
        config,
        diagnostic_strings,
        authored_libraries: None,
        const_work_limit: DEFAULT_CONST_EXECUTION_WORK_LIMIT,
        const_memory_limit_bytes: DEFAULT_CONST_EXECUTION_MEMORY_LIMIT_BYTES,
        errors: Vec::new(),
    };

    for setting in supplied {
        let name = setting.name.as_str();
        let Some((section, field)) = schemas.setting(name) else {
            return Err(ConfigApplyError::Compiler(InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                format!("config supplied the unregistered setting '{name}'"),
            )));
        };
        // Builder settings may depend on inputs.
        if section.is_none() && !setting.input_names.is_empty() {
            application.record_input_dependency(field, setting, package_version_fixed);
        }
        application
            .apply(section, name, &setting.value, setting.value_span)
            .map_err(ConfigApplyError::Compiler)?;
    }

    for (section, field) in schemas.settings() {
        if supplied
            .iter()
            .any(|setting| setting.name.as_str() == field.name)
        {
            continue;
        }
        if field.required {
            let setting = application.diagnostic_strings.intern(&field.name);
            application.errors.push(invalid_config_reason(
                None,
                InvalidConfigReason::MissingRequiredSetting { setting },
                config_start,
            ));
        } else if let Some(default) = &field.default {
            application
                .apply(section, &field.name, default, None)
                .map_err(ConfigApplyError::Compiler)?;
        }
    }

    application.config.const_execution_limits = ConstExecutionLimits::from_configured(
        application.const_work_limit,
        application.const_memory_limit_bytes,
    );

    // Valid settings stay applied, including output paths checked by the caller.
    if application.errors.is_empty() {
        Ok(application.authored_libraries)
    } else {
        Err(ConfigApplyError::Diagnostics(application.errors))
    }
}

struct SettingApplication<'borrow, 'strings> {
    config: &'borrow mut Config,
    diagnostic_strings: &'borrow mut DiagnosticStringBuilder<'strings>,
    authored_libraries: Option<Vec<String>>,
    const_work_limit: usize,
    const_memory_limit_bytes: usize,
    errors: Vec<DiagnosticDraft>,
}

impl SettingApplication<'_, '_> {
    /// Reject an input dependency on a fixed compiler setting, even when the value equals a
    /// literal. Keep the others for their `@project` provenance.
    fn record_input_dependency(
        &mut self,
        field: &ConfigSchemaField,
        setting: &SuppliedConfigSetting,
        package_version_fixed: bool,
    ) {
        let field_name = self.diagnostic_strings.intern(&field.name);
        if !field.configurable || package_version_fixed && field.name == "version" {
            self.errors.push(invalid_config_reason(
                Some(field_name),
                InvalidConfigReason::ConfigQualifierFixedField,
                setting.value_span,
            ));
            return;
        }
        self.config
            .project_field_config_dependencies
            .push(FoldedConfigProjectFieldDependency {
                field_name,
                input_names: setting.input_names.clone(),
                span: setting.value_span,
            });
    }

    fn apply(
        &mut self,
        section: Option<&str>,
        name: &str,
        value: &PublicFoldedValue,
        span: Option<SourceSpan>,
    ) -> Result<(), InfrastructureFailure> {
        let value = match value {
            PublicFoldedValue::OptionSome(present) => present,
            value => value,
        };
        match section {
            Some(section) => self.apply_builder_setting(section, name, value, span),
            None => self.apply_project_setting(name, value, span),
        }
    }

    /// Output roots stay in their project-wide owner. Every other builder setting is stored under
    /// its section and name, and `none` stores nothing.
    fn apply_builder_setting(
        &mut self,
        section: &str,
        name: &str,
        value: &PublicFoldedValue,
        span: Option<SourceSpan>,
    ) -> Result<(), InfrastructureFailure> {
        let output_root = match name {
            DEV_OUTPUT_FIELD => Some(&mut self.config.output_roots.dev_output),
            RELEASE_OUTPUT_FIELD => Some(&mut self.config.output_roots.release_output),
            _ => None,
        };
        if let Some(output_root) = output_root {
            *output_root = Some(text_value(name, value)?);
            if let Some(span) = span {
                self.config.setting_spans.insert(name.to_owned(), span);
            }
            return Ok(());
        }

        match value {
            PublicFoldedValue::OptionNone => {}
            PublicFoldedValue::Bool(enabled) => self
                .config
                .builder_settings
                .set_bool(section, name, *enabled, span),
            value => {
                let text = text_value(name, value)?;
                self.config
                    .builder_settings
                    .set_string(section, name, text, span);
            }
        }
        Ok(())
    }

    fn apply_project_setting(
        &mut self,
        name: &str,
        value: &PublicFoldedValue,
        span: Option<SourceSpan>,
    ) -> Result<(), InfrastructureFailure> {
        if let Some(span) = span {
            self.config.setting_spans.insert(name.to_owned(), span);
        }

        match (name, value) {
            ("project_name", value) => self.apply_project_name(text_value(name, value)?, span),
            ("version", value) => self.config.version = optional_text(name, value)?,
            ("author", value) => self.config.author = optional_text(name, value)?,
            ("license", value) => self.config.license = optional_text(name, value)?,
            ("package_libraries", PublicFoldedValue::Collection(roots)) => {
                self.authored_libraries = Some(
                    roots
                        .iter()
                        .map(|root| text_value(name, root))
                        .collect::<Result<_, _>>()?,
                );
            }
            (TEMPLATE_CONST_LOOP_ITERATION_LIMIT_KEY, PublicFoldedValue::FixedScalar(value)) => {
                if let Some(limit) = self.bounded_limit(
                    name,
                    *value,
                    MAX_TEMPLATE_CONST_LOOP_ITERATIONS as i64,
                    span,
                ) {
                    self.config.template_const_loop_iteration_limit = limit as usize;
                }
            }
            ("const_work_limit", PublicFoldedValue::FixedScalar(value)) => {
                let maximum = MAX_CONST_EXECUTION_WORK_LIMIT as i64;
                if let Some(limit) = self.bounded_limit(name, *value, maximum, span) {
                    self.const_work_limit = limit as usize;
                }
            }
            ("const_memory_limit_mb", PublicFoldedValue::FixedScalar(value)) => {
                let maximum = (MAX_CONST_EXECUTION_MEMORY_LIMIT_BYTES / (1024 * 1024)) as i64;
                if let Some(limit) = self.bounded_limit(name, *value, maximum, span) {
                    self.const_memory_limit_bytes = limit as usize * 1024 * 1024;
                }
            }
            // An explicit `none` disables one diagnostic limit. Omission keeps the default.
            ("max_errors_per_module", PublicFoldedValue::OptionNone) => {
                self.config.max_errors_per_module = None;
            }
            ("max_errors_per_project", PublicFoldedValue::OptionNone) => {
                self.config.max_errors_per_project = None;
            }
            ("max_errors_per_module", PublicFoldedValue::FixedScalar(value)) => {
                if let Some(limit) = self.error_limit(name, *value, span) {
                    self.config.max_errors_per_module = Some(limit);
                }
            }
            ("max_errors_per_project", PublicFoldedValue::FixedScalar(value)) => {
                if let Some(limit) = self.error_limit(name, *value, span) {
                    self.config.max_errors_per_project = Some(limit);
                }
            }
            _ => return Err(unexpected_value(name)),
        }
        Ok(())
    }

    fn apply_project_name(&mut self, value: String, span: Option<SourceSpan>) {
        if is_identifier(&value) {
            self.config.project_name = value;
        } else {
            self.invalid_value(
                "project_name",
                &value,
                "a valid Moth project identifier",
                span,
            );
        }
    }

    fn bounded_limit(
        &mut self,
        name: &str,
        value: FixedScalarValue,
        maximum: i64,
        span: Option<SourceSpan>,
    ) -> Option<i64> {
        let value = config_i32_scalar(value);
        if value <= 0 || value > maximum {
            let expected = format!("a positive integer no greater than {maximum}");
            self.invalid_value(name, &value.to_string(), &expected, span);
            return None;
        }
        Some(value)
    }

    /// An `I32` can't exceed the largest count, so only the sign remains to check.
    fn error_limit(
        &mut self,
        name: &str,
        value: FixedScalarValue,
        span: Option<SourceSpan>,
    ) -> Option<NonZeroU32> {
        let value = config_i32_scalar(value);
        let limit = u32::try_from(value).ok().and_then(NonZeroU32::new);
        if limit.is_none() {
            self.invalid_value(name, &value.to_string(), "a positive integer", span);
        }
        limit
    }

    fn invalid_value(&mut self, name: &str, value: &str, expected: &str, span: Option<SourceSpan>) {
        let strings = &mut *self.diagnostic_strings;
        let diagnostic = invalid_config_reason(
            Some(strings.intern(name)),
            InvalidConfigReason::InvalidProjectSettingValue {
                value: strings.intern(value),
                expected: strings.intern(expected),
            },
            span,
        );
        self.errors.push(diagnostic);
    }
}

/// Read the text a `String` receiver already proved.
fn text_value(name: &str, value: &PublicFoldedValue) -> Result<String, InfrastructureFailure> {
    match value {
        PublicFoldedValue::String(text) => text
            .clone()
            .into_text()
            .ok_or_else(|| unexpected_value(name)),
        _ => Err(unexpected_value(name)),
    }
}

fn optional_text(
    name: &str,
    value: &PublicFoldedValue,
) -> Result<Option<String>, InfrastructureFailure> {
    match value {
        PublicFoldedValue::OptionNone => Ok(None),
        value => text_value(name, value).map(Some),
    }
}

fn unexpected_value(name: &str) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::ProjectBuildAssembly,
        format!("config setting '{name}' received a value outside its declared type"),
    )
}

/// Read a config scalar its receiving slot already typed as `I32`.
fn config_i32_scalar(value: FixedScalarValue) -> i64 {
    debug_assert_eq!(value.scalar(), FixedScalar::I32);
    value.as_i64().expect("an I32 config scalar fits an i64")
}

// -------------------------
//  Selected Package Metadata
// -------------------------

/// An installed dependency names its own identity exactly and can't choose package libraries.
pub(super) fn validate_selected_package_metadata(
    config: &Config,
    supplied: &[SuppliedConfigSetting],
    expected_name: &str,
    expected_build: &ExactPackageBuild,
    config_start: SourceSpan,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Vec<DiagnosticDraft> {
    let mut errors = Vec::new();
    // Exact equality to the canonical request also rejects any noncanonical metadata spelling.
    for (name, value, expected) in [
        (
            "project_name",
            (!config.project_name.is_empty()).then_some(config.project_name.as_str()),
            expected_name,
        ),
        (
            "version",
            config.version.as_deref(),
            expected_build.as_str(),
        ),
    ] {
        if value == Some(expected) {
            continue;
        }
        let key = diagnostic_strings.intern(name);
        let span = config.setting_span(name);
        let reason = match (value, span) {
            (None, None) => InvalidConfigReason::MissingRequiredSetting { setting: key },
            _ => InvalidConfigReason::InvalidProjectSettingValue {
                value: diagnostic_strings.intern(value.unwrap_or("none")),
                expected: diagnostic_strings.intern(expected),
            },
        };
        errors.push(invalid_config_reason(
            Some(key),
            reason,
            Some(span.unwrap_or(config_start)),
        ));
    }

    if let Some(libraries) = supplied
        .iter()
        .find(|setting| setting.name.as_str() == "package_libraries")
    {
        errors.push(invalid_config_reason(
            Some(diagnostic_strings.intern("package_libraries")),
            InvalidConfigReason::DependencySettingUnsupported,
            Some(libraries.key_span),
        ));
    }
    errors
}

// -------------------------
//  Directory Output Setting Validation
// -------------------------

/// Validate directory output settings after config values are applied.
///
/// WHAT: rejects the effective development and release output folders that are empty,
/// absolute, parent-traversing, current-directory, visible to source discovery, outside the
/// project root, or equal to each other.
/// WHY: directory output roots must be safe and distinct before any output writing or
/// cleanup runs. Single-file output stays separate because it writes to the command
/// working directory.
pub(crate) fn validate_directory_output_settings(
    config: &Config,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<ValidatedDirectoryOutputSettings, Vec<DiagnosticDraft>> {
    let mut errors = Vec::new();
    validate_available_directory_output_settings(config, diagnostic_strings, &mut errors)
        .ok_or(errors)
}

pub(super) fn validate_available_directory_output_settings(
    config: &Config,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
    errors: &mut Vec<DiagnosticDraft>,
) -> Option<ValidatedDirectoryOutputSettings> {
    let previous_errors = errors.len();

    let project_root = &config.entry_dir;

    let (dev_setting, release_setting) = effective_output_settings(config);

    let dev = validate_one_output_folder(
        &dev_setting,
        project_root,
        config,
        diagnostic_strings,
        errors,
    );
    let release = validate_one_output_folder(
        &release_setting,
        project_root,
        config,
        diagnostic_strings,
        errors,
    );

    // Compare only if both roots are available and classify as paths.
    if let (Some(dev), Some(release)) = (&dev, &release) {
        validate_output_folders_distinct(
            dev,
            release,
            &dev_setting,
            &release_setting,
            config,
            diagnostic_strings,
            errors,
        );
    }

    if errors.len() != previous_errors {
        return None;
    }
    Some(ValidatedDirectoryOutputSettings {
        dev: dev?,
        release: release?,
    })
}

/// One effective output root with the diagnostic key and authored spelling that own it.
struct EffectiveOutputSetting<'a> {
    key: &'static str,
    /// The authored value, or the builder default, exactly as the config resolved it.
    ///
    /// WHY: diagnostics name the folder text the author configured, or the default that replaced
    ///      it, so this stays lossless config text rather than a host-rendered path.
    folder_spelling: &'a str,
}

/// Resolve the development and release output roots this config will actually use.
///
/// WHAT: each root is the value a builder section authored, or the output-root default when no
///       section authored it. A builder without a section therefore resolves the same defaults.
/// WHY: dual-mode output resolution must validate the roots that will actually be written and
///      point diagnostics at the authoring shape that provided each value.
fn effective_output_settings(
    config: &Config,
) -> (EffectiveOutputSetting<'_>, EffectiveOutputSetting<'_>) {
    let dev = EffectiveOutputSetting {
        key: DEV_OUTPUT_FIELD,
        folder_spelling: config
            .output_roots
            .dev_output
            .as_deref()
            .unwrap_or(DEFAULT_DEV_OUTPUT),
    };

    let release = EffectiveOutputSetting {
        key: RELEASE_OUTPUT_FIELD,
        folder_spelling: config
            .output_roots
            .release_output
            .as_deref()
            .unwrap_or(DEFAULT_RELEASE_OUTPUT),
    };

    (dev, release)
}

/// Validate one output folder, returning the validated folder when it is valid.
fn validate_one_output_folder(
    setting: &EffectiveOutputSetting<'_>,
    project_root: &Path,
    config: &Config,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
    errors: &mut Vec<DiagnosticDraft>,
) -> Option<ValidatedOutputFolder> {
    let key = setting.key;
    let folder = Path::new(setting.folder_spelling);
    let span = config.setting_span(key);

    match classify_output_folder(folder, project_root) {
        Ok(mut valid) => {
            if let Err(reason) = validate_output_folder_containment(&valid, project_root) {
                let folder_id = Some(diagnostic_strings.intern(setting.folder_spelling));
                errors.push(output_folder_diagnostic(
                    key,
                    folder_id,
                    reason,
                    span,
                    diagnostic_strings,
                ));
            }

            valid.span = span;
            Some(valid)
        }
        Err(reason) => {
            let folder_id = (!matches!(reason, InvalidOutputFolderReason::Empty))
                .then(|| diagnostic_strings.intern(setting.folder_spelling));
            errors.push(output_folder_diagnostic(
                key,
                folder_id,
                reason,
                span,
                diagnostic_strings,
            ));
            None
        }
    }
}

/// Reject development and release output roots that share one output identity.
fn validate_output_folders_distinct(
    dev: &ValidatedOutputFolder,
    release: &ValidatedOutputFolder,
    dev_setting: &EffectiveOutputSetting,
    release_setting: &EffectiveOutputSetting,
    config: &Config,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
    errors: &mut Vec<DiagnosticDraft>,
) {
    // Both folders passed classification, so their relative paths are guaranteed valid.
    let dev_identity = output_path_identity(&dev.relative_path)
        .expect("dev folder was already validated as a relative output path");
    let release_identity = output_path_identity(&release.relative_path)
        .expect("release folder was already validated as a relative output path");

    let canonical_roots_match = canonical_output_root_for_identity(&dev.resolved_path)
        .ok()
        .zip(canonical_output_root_for_identity(&release.resolved_path).ok())
        .is_some_and(|(dev_root, release_root)| dev_root == release_root);

    if dev_identity == release_identity || canonical_roots_match {
        let mut diagnostic = invalid_config_reason(
            Some(diagnostic_strings.intern(dev_setting.key)),
            InvalidConfigReason::OutputFoldersNotDistinct {
                dev_folder: diagnostic_strings.intern(dev_setting.folder_spelling),
                release_folder: diagnostic_strings.intern(release_setting.folder_spelling),
            },
            config.setting_span(dev_setting.key),
        );
        if let Some(release_span) = config.setting_span(release_setting.key) {
            diagnostic = diagnostic.with_label(Some(release_span), None);
        }
        errors.push(diagnostic);
    }
}

fn output_folder_diagnostic(
    key: &str,
    folder: Option<StringId>,
    reason: InvalidOutputFolderReason,
    span: Option<SourceSpan>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> DiagnosticDraft {
    invalid_config_reason(
        Some(diagnostic_strings.intern(key)),
        InvalidConfigReason::InvalidOutputFolder { folder, reason },
        span,
    )
}

#[cfg(test)]
#[path = "tests/validation_tests.rs"]
mod tests;
