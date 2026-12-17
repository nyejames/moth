//! Config value validation and application helpers for Stage 0 project config loading.
//!
//! WHAT: validates the compiler config service's folded declarations against the recursive
//! project schema and named builder/tooling section schemas, then applies accepted results
//! to [`Config`]. Private helper constants of any shape stay folded without becoming settings.
//! WHY: the compiler service owns tokenization through folding; this module walks those owned
//! values against the builder surface's schema nodes without inspecting compiler AST internals.

use crate::build_system::output::{
    DEFAULT_DEV_OUTPUT, DEFAULT_RELEASE_OUTPUT, DEV_OUTPUT_FIELD, RELEASE_OUTPUT_FIELD,
    ValidatedDirectoryOutputSettings, ValidatedOutputFolder, canonical_output_root_for_identity,
    classify_output_folder, ensure_single_output_root_owner, output_path_identity,
    validate_output_folder_containment,
};
use crate::compiler_frontend::single_source_compilation::{
    CompiledConfigSource, FoldedConfigDeclaration,
};

use crate::builder_surface::config_schema::{
    ConfigFieldShape, ConfigSchema, ConfigSchemaField, ConfigSchemaFieldId, ConfigSchemaNodeId,
    ConfigSchemas, NamedConfigSectionSchema, ProjectFieldConfigPolicy, UnknownFieldPolicy,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::invalid_config_reason;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidConfigReason, InvalidOutputFolderReason,
};
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, OwnedFoldedStringPiece, PublicConstTemplate, PublicConstTemplateKind,
    PublicConstTemplatePiece, PublicFoldedValue,
};
use crate::compiler_frontend::module_compilation::{
    ConstExecutionLimits, DEFAULT_CONST_EXECUTION_MEMORY_LIMIT_BYTES,
    DEFAULT_CONST_EXECUTION_WORK_LIMIT, DEFAULT_MAX_ERRORS_PER_MODULE,
    MAX_CONST_EXECUTION_MEMORY_LIMIT_BYTES, MAX_CONST_EXECUTION_WORK_LIMIT,
};
use crate::compiler_frontend::semantic_identity::ExactPackageBuild;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::projects::settings::{
    Config, DEFAULT_MAX_ERRORS_PER_PROJECT, MAX_TEMPLATE_CONST_LOOP_ITERATIONS,
    TEMPLATE_CONST_LOOP_ITERATION_LIMIT_KEY,
};
use moth_lexical::identifier::is_identifier;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::path::Path;

// -------------------------
//  Validation Entry Point
// -------------------------

#[derive(Debug)]
pub(super) enum ConfigApplyError {
    Diagnostics {
        errors: Vec<DiagnosticDraft>,
        rejected_output_roots: RejectedOutputRoots,
    },
    /// Portable config fails its input contract before any settings are applied.
    FixedOnlyInput(DiagnosticDraft),
    Compiler(InfrastructureFailure),
}

/// Rejected authored paths are unavailable, not eligible for output defaults.
#[derive(Debug, Default)]
pub(super) struct RejectedOutputRoots {
    dev: bool,
    release: bool,
}

impl RejectedOutputRoots {
    fn reject(&mut self, field: &str) {
        match field {
            DEV_OUTPUT_FIELD => self.dev = true,
            RELEASE_OUTPUT_FIELD => self.release = true,
            _ => {}
        }
    }
}

/// Validate folded config declarations and apply accepted values to the runtime config.
///
/// WHY: this keeps required-structure checks and value semantics in one place over the compiler
/// service's folded declaration boundary. Duplicate authored names are a compiler-service
/// invariant, not a second user-facing validation pass.
pub(super) fn validate_and_apply_config_declarations(
    config: &mut Config,
    compiled_config: &CompiledConfigSource,
    config_schemas: &ConfigSchemas,
    package_version_fixed: bool,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<Option<Vec<String>>, ConfigApplyError> {
    debug_assert!(
        {
            let mut names = HashSet::new();
            compiled_config
                .declarations
                .iter()
                .all(|declaration| names.insert(declaration.name))
        },
        "compiled config declarations must have unique names"
    );

    let project = config_schemas.project();
    let project_field_indexes = SchemaFieldIndexes::build(project);
    // Preserve the bootstrap failure for wholly portable settings. Mixed
    // settings instead report provenance in place with their unavailable values.
    if !compiled_config.has_nonportable_settings
        && let Some(dependency) =
            compiled_config
                .project_field_dependencies
                .iter()
                .find(|dependency| {
                    let name = diagnostic_strings.strings().resolve(dependency.field_name);
                    project_field_indexes
                        .lookup(project.root(), name)
                        .is_some_and(|id| {
                            project_field_is_fixed(project.field(id), package_version_fixed)
                        })
                })
    {
        return Err(ConfigApplyError::FixedOnlyInput(invalid_config_reason(
            Some(dependency.field_name),
            InvalidConfigReason::ConfigQualifierFixedField,
            dependency.span,
        )));
    }

    let mut errors = Vec::new();
    let mut authored_libraries = None;
    let mut rejected_output_roots = RejectedOutputRoots::default();
    // WHY: the output roots have one value and one authored span for the whole project, so two
    // sections that own them would replace each other instead of failing.
    ensure_single_output_root_owner(config_schemas.project_sections())
        .map_err(ConfigApplyError::Compiler)?;
    let authored_sections: HashSet<&str> = config_schemas
        .project_sections()
        .iter()
        .map(|section| section.name.as_ref())
        .filter(|section_name| {
            compiled_config.declarations.iter().any(|declaration| {
                diagnostic_strings.strings().resolve(declaration.name) == *section_name
            })
        })
        .collect();

    let mut section_indexes = Vec::with_capacity(config_schemas.project_sections().len());
    for section in config_schemas.project_sections() {
        section_indexes.push(SchemaFieldIndexes::build(&section.schema));
    }

    for (section_index, section) in config_schemas.project_sections().iter().enumerate() {
        if section.required || authored_sections.contains(section.name.as_ref()) {
            continue;
        }

        if let Err(error) = apply_omitted_section_defaults(
            config,
            section,
            &section_indexes[section_index],
            diagnostic_strings,
            &mut errors,
        ) {
            return Err(ConfigApplyError::Compiler(error));
        }
    }

    for section in config_schemas.project_sections() {
        if section.required && !authored_sections.contains(section.name.as_ref()) {
            errors.push(invalid_config_reason(
                None,
                InvalidConfigReason::MissingActiveBuilderSection {
                    section: diagnostic_strings.intern(section.name.as_ref()),
                },
                None,
            ));
        }
    }

    for declaration in &compiled_config.declarations {
        let name = diagnostic_strings.strings().resolve(declaration.name);
        let section = if name == "project" {
            None
        } else {
            let Some((index, section)) = config_schemas
                .project_sections()
                .iter()
                .enumerate()
                .find(|(_, section)| section.name == name)
            else {
                // Unregistered constants are private folding helpers.
                continue;
            };
            Some((index, section))
        };
        let (schema, field_indexes) = section
            .map_or((project, &project_field_indexes), |(index, section)| {
                (&section.schema, &section_indexes[index])
            });
        let mixed_project = compiled_config.has_nonportable_settings && section.is_none();
        let mut fields = Vec::with_capacity(if mixed_project {
            0
        } else {
            declaration.fields.as_ref().map_or(0, Vec::len)
        });
        let mut project_application = ProjectRecordApplication::default();
        let previous_errors = errors.len();
        let mut diagnostics = ValueDiagnosticContext {
            span: declaration.span,
            string_table: diagnostic_strings,
            errors: &mut errors,
        };
        let record_valid = validate_declaration_record(
            &ConfigSchemaView {
                schema,
                field_indexes,
            },
            &mut diagnostics,
            declaration,
            section.is_none() && package_version_fixed,
            |field, diagnostics| {
                if mixed_project {
                    // Check a valid sibling at its authored position even if another
                    // field cannot supply a value. A diagnosed config is never published.
                    project_application.apply_field(
                        config,
                        field,
                        diagnostics.string_table,
                        diagnostics.errors,
                    );
                } else {
                    fields.push(field);
                }
            },
            |field| {
                if compiled_config.has_nonportable_settings && section.is_some() {
                    rejected_output_roots.reject(field);
                }
            },
        );
        if !record_valid && !compiled_config.has_nonportable_settings {
            continue;
        }
        if let Some((_, section)) = section {
            apply_builder_section_fields(config, section.name.as_ref(), fields)
                .map_err(ConfigApplyError::Compiler)?;
        } else {
            // Portable configs retain the original schema-before-application precedence.
            for field in fields {
                project_application.apply_field(config, field, diagnostic_strings, &mut errors);
            }
            if previous_errors == errors.len() {
                authored_libraries = project_application.finish(config);
            }
        }
    }

    // Valid sections still apply, including output paths checked by the caller.
    if errors.is_empty() {
        Ok(authored_libraries)
    } else {
        Err(ConfigApplyError::Diagnostics {
            errors,
            rejected_output_roots,
        })
    }
}

pub(super) fn validate_selected_package_metadata(
    config: &Config,
    compiled_config: &CompiledConfigSource,
    has_authored_libraries: bool,
    expected_name: &str,
    expected_build: &ExactPackageBuild,
    config_start: SourceSpan,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Vec<DiagnosticDraft> {
    let mut errors = Vec::new();
    let expected_version = expected_build.as_str();
    // Exact equality to the canonical request also rejects any noncanonical metadata spelling.
    for (field, value, expected) in [
        (
            "name",
            (!config.project_name.is_empty()).then_some(config.project_name.as_str()),
            expected_name,
        ),
        ("version", config.version.as_deref(), expected_version),
    ] {
        if value == Some(expected) {
            continue;
        }
        let field_key = diagnostic_strings.intern(field);
        let field_span = config.setting_span(field);
        let reason = match (value, field_span) {
            (None, None) => InvalidConfigReason::MissingRequiredRecordField {
                record: diagnostic_strings.intern("selected package project record"),
                field: field_key,
            },
            _ => InvalidConfigReason::InvalidProjectSettingValue {
                value: diagnostic_strings.intern(value.unwrap_or("none")),
                expected: diagnostic_strings.intern(expected),
            },
        };
        let span = field_span
            .or_else(|| project_record_span(compiled_config, diagnostic_strings))
            .unwrap_or(config_start);
        errors.push(invalid_config_reason(Some(field_key), reason, Some(span)));
    }

    if has_authored_libraries {
        let field = diagnostic_strings.intern("package_libraries");
        let span = config
            .setting_span("package_libraries")
            .or_else(|| project_record_span(compiled_config, diagnostic_strings))
            .unwrap_or(config_start);
        errors.push(invalid_config_reason(
            None,
            InvalidConfigReason::UnknownRecordField {
                record: diagnostic_strings.intern("selected package project record"),
                field,
            },
            Some(span),
        ));
    }
    errors
}

fn project_record_span(
    compiled_config: &CompiledConfigSource,
    diagnostic_strings: &DiagnosticStringBuilder<'_>,
) -> Option<SourceSpan> {
    let declaration = compiled_config
        .declarations
        .iter()
        .find(|declaration| diagnostic_strings.strings().resolve(declaration.name) == "project")?;
    declaration.name_span.or(declaration.span)
}

// -------------------------
//  Schema Field Index
// -------------------------

/// Transient field-name index over every node of one schema.
///
/// WHAT: maps each node's declared field names to their dense schema field IDs.
/// WHY: the recursive walk resolves field names by dense ID lookup without scanning the schema
///      vectors per field; the index is rebuilt once per validation operation.
struct SchemaFieldIndexes<'a> {
    by_node: Vec<HashMap<&'a str, ConfigSchemaFieldId>>,
}

impl<'a> SchemaFieldIndexes<'a> {
    fn build(schema: &'a ConfigSchema) -> Self {
        let mut by_node = Vec::with_capacity(schema.nodes().len());

        for node in schema.nodes() {
            let mut index = HashMap::with_capacity(node.field_ids().len());
            for field_id in node.field_ids() {
                index
                    .entry(schema.field(*field_id).name.as_ref())
                    .or_insert(*field_id);
            }
            by_node.push(index);
        }

        Self { by_node }
    }

    fn lookup(&self, node: ConfigSchemaNodeId, name: &str) -> Option<ConfigSchemaFieldId> {
        self.by_node[node.0].get(name).copied()
    }
}

// -------------------------
//  Grouped Project Record Validation
// -------------------------

struct ProjectRecordApplication {
    authored_libraries: Option<Vec<String>>,
    module_error_limit: Option<NonZeroU32>,
    project_error_limit: Option<NonZeroU32>,
    const_work_limit: usize,
    const_memory_limit_bytes: usize,
}

impl Default for ProjectRecordApplication {
    fn default() -> Self {
        Self {
            authored_libraries: None,
            module_error_limit: Some(DEFAULT_MAX_ERRORS_PER_MODULE),
            project_error_limit: Some(DEFAULT_MAX_ERRORS_PER_PROJECT),
            const_work_limit: DEFAULT_CONST_EXECUTION_WORK_LIMIT,
            const_memory_limit_bytes: DEFAULT_CONST_EXECUTION_MEMORY_LIMIT_BYTES,
        }
    }
}

impl ProjectRecordApplication {
    fn apply_field(
        &mut self,
        config: &mut Config,
        field: ValidatedRecordField,
        diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
        errors: &mut Vec<DiagnosticDraft>,
    ) {
        if matches!(
            field.name.as_str(),
            "name"
                | "version"
                | "author"
                | "license"
                | "template_const_loop_iteration_limit"
                | "package_libraries"
        ) {
            if let Some(span) = field.span {
                config.setting_spans.insert(field.name.clone(), span);
            } else {
                config.setting_spans.remove(&field.name);
            }
        }

        match (field.name.as_str(), field.value) {
            ("name", ValidatedConfigValue::String(value)) => {
                if let Err(diagnostic) =
                    assign_project_name(config, value, field.span, diagnostic_strings)
                {
                    errors.push(diagnostic);
                }
            }

            ("version", ValidatedConfigValue::String(value)) => config.version = Some(value),

            ("version", ValidatedConfigValue::OptionNone) => config.version = None,

            ("package_libraries", ValidatedConfigValue::Collection(values)) => {
                // The compiler-owned collection schema already checked every element as String.
                let roots = values
                    .into_iter()
                    .map(|value| match value {
                        ValidatedConfigValue::String(value) => value,
                        _ => crate::compiler_bug!(
                            CompilerStage::ProjectBuildAssembly,
                            "validated package_libraries element is not a String"
                        ),
                    })
                    .collect();
                self.authored_libraries = Some(roots);
            }

            ("author", ValidatedConfigValue::String(value)) => config.author = Some(value),

            ("author", ValidatedConfigValue::OptionNone) => config.author = None,

            ("license", ValidatedConfigValue::String(value)) => config.license = Some(value),

            ("license", ValidatedConfigValue::OptionNone) => config.license = None,

            ("template_const_loop_iteration_limit", ValidatedConfigValue::FixedScalar(value)) => {
                match validate_template_const_loop_iteration_limit(
                    value,
                    field.span,
                    diagnostic_strings,
                ) {
                    Ok(limit) => config.template_const_loop_iteration_limit = limit,
                    Err(mut limit_errors) => errors.append(&mut limit_errors),
                }
            }

            ("const_work_limit", ValidatedConfigValue::FixedScalar(value)) => {
                match validate_positive_const_limit(
                    "const_work_limit",
                    value,
                    MAX_CONST_EXECUTION_WORK_LIMIT as i64,
                    field.span,
                    diagnostic_strings,
                ) {
                    Ok(limit) => self.const_work_limit = limit as usize,
                    Err(diagnostic) => errors.push(diagnostic),
                }
            }

            ("const_memory_limit_mb", ValidatedConfigValue::FixedScalar(value)) => {
                match validate_positive_const_limit(
                    "const_memory_limit_mb",
                    value,
                    (MAX_CONST_EXECUTION_MEMORY_LIMIT_BYTES / (1024 * 1024)) as i64,
                    field.span,
                    diagnostic_strings,
                ) {
                    Ok(limit) => self.const_memory_limit_bytes = (limit as usize) * 1024 * 1024,
                    Err(diagnostic) => errors.push(diagnostic),
                }
            }

            ("max_errors_per_module", ValidatedConfigValue::FixedScalar(value)) => {
                match validate_diagnostic_error_limit(
                    "max_errors_per_module",
                    value,
                    field.span,
                    diagnostic_strings,
                ) {
                    Ok(limit) => self.module_error_limit = Some(limit),
                    Err(diagnostic) => errors.push(diagnostic),
                }
            }

            ("max_errors_per_module", ValidatedConfigValue::OptionNone) => {
                self.module_error_limit = None;
            }

            ("max_errors_per_project", ValidatedConfigValue::FixedScalar(value)) => {
                match validate_diagnostic_error_limit(
                    "max_errors_per_project",
                    value,
                    field.span,
                    diagnostic_strings,
                ) {
                    Ok(limit) => self.project_error_limit = Some(limit),
                    Err(diagnostic) => errors.push(diagnostic),
                }
            }

            ("max_errors_per_project", ValidatedConfigValue::OptionNone) => {
                self.project_error_limit = None;
            }

            _ => {}
        }
    }

    fn finish(self, config: &mut Config) -> Option<Vec<String>> {
        // The coupled limits are installed only when the whole record succeeds.
        config.max_errors_per_module = self.module_error_limit;
        config.max_errors_per_project = self.project_error_limit;
        config.const_execution_limits = ConstExecutionLimits::from_configured(
            self.const_work_limit,
            self.const_memory_limit_bytes,
        );
        self.authored_libraries
    }
}

fn assign_project_name(
    config: &mut Config,
    value: String,
    span: Option<SourceSpan>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<(), DiagnosticDraft> {
    if value.is_empty() || !is_identifier(&value) {
        return Err(invalid_config_reason(
            Some(diagnostic_strings.intern("name")),
            InvalidConfigReason::InvalidProjectSettingValue {
                value: diagnostic_strings.intern(&value),
                expected: diagnostic_strings.intern("a valid Moth project identifier"),
            },
            span,
        ));
    }

    config.project_name = value;
    Ok(())
}

// -------------------------
//  Named Builder Section Validation
// -------------------------

/// Apply the schema defaults of one optional builder section that the project did not author.
///
/// WHAT: validates the section's defaulted root fields and applies them only when every one of
///       them is valid. A required section never reaches this path, because its absence is an
///       error and its defaults are never applied.
/// WHY: an absent optional section still gives its builder the defaults its schema declares, so
///      output roots resolve for every builder that registers them.
fn apply_omitted_section_defaults(
    config: &mut Config,
    section: &NamedConfigSectionSchema,
    field_indexes: &SchemaFieldIndexes<'_>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
    errors: &mut Vec<DiagnosticDraft>,
) -> Result<(), InfrastructureFailure> {
    let view = ConfigSchemaView {
        schema: &section.schema,
        field_indexes,
    };
    let mut diagnostics = ValueDiagnosticContext {
        span: None,
        string_table: diagnostic_strings,
        errors,
    };
    let root = section.schema.node(section.schema.root());
    let mut defaults = Vec::new();
    let mut failed = false;

    for field_id in root.field_ids() {
        let field = section.schema.field(*field_id);

        if let Some(default) = &field.default {
            match validate_field_default(&view, &mut diagnostics, field, default) {
                Some(validated_default) => defaults.push(validated_default),
                None => failed = true,
            }
        }
    }

    if failed {
        return Ok(());
    }

    apply_builder_section_fields(config, section.name.as_ref(), defaults)
}

/// Apply the validated fields of one builder section record in field order.
///
/// WHAT: routes each field through the builder section path, so the last authored spelling of a
///       field owns the stored value.
/// WHY: every builder section stores its values through the same rules, whichever builder
///      registered it.
fn apply_builder_section_fields(
    config: &mut Config,
    section_name: &str,
    fields: Vec<ValidatedRecordField>,
) -> Result<(), InfrastructureFailure> {
    for field in fields {
        apply_builder_section_field(config, section_name, field)?;
    }
    Ok(())
}

/// Apply one validated builder field to its shared settings owner.
///
/// Output roots stay in their project-wide owner. Other string and bool fields, including HTML
/// fields, use the same schema-driven value store.
fn apply_builder_section_field(
    config: &mut Config,
    section_name: &str,
    field: ValidatedRecordField,
) -> Result<(), InfrastructureFailure> {
    let ValidatedRecordField { name, value, span } = field;

    if name == DEV_OUTPUT_FIELD {
        return match value {
            ValidatedConfigValue::String(text) => {
                config.output_roots.dev_output = Some(text);
                apply_output_root_span(config, name, span);
                Ok(())
            }
            other => apply_generic_builder_value(config, section_name, name, other, span),
        };
    }
    if name == RELEASE_OUTPUT_FIELD {
        return match value {
            ValidatedConfigValue::String(text) => {
                config.output_roots.release_output = Some(text);
                apply_output_root_span(config, name, span);
                Ok(())
            }
            other => apply_generic_builder_value(config, section_name, name, other, span),
        };
    }

    apply_generic_builder_value(config, section_name, name, value, span)
}

fn apply_output_root_span(config: &mut Config, name: String, span: Option<SourceSpan>) {
    if let Some(span) = span {
        config.setting_spans.insert(name, span);
    } else {
        config.setting_spans.remove(&name);
    }
}

/// Store one validated non-output-root field under its section and registered name.
fn apply_generic_builder_value(
    config: &mut Config,
    section_name: &str,
    name: String,
    value: ValidatedConfigValue,
    span: Option<SourceSpan>,
) -> Result<(), InfrastructureFailure> {
    match value {
        ValidatedConfigValue::String(text) => {
            config
                .builder_settings
                .set_string(section_name, name, text, span)
        }
        ValidatedConfigValue::Bool(enabled) => {
            config
                .builder_settings
                .set_bool(section_name, name, enabled, span)
        }
        ValidatedConfigValue::OptionNone => config.builder_settings.clear(section_name, &name),
        _ => {
            return Err(InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                format!(
                    "builder section '{section_name}' field '{name}' has an unstorable value shape"
                ),
            ));
        }
    }
    Ok(())
}

// -------------------------
//  Recursive Value Validation
// -------------------------

/// Shared schema state for one recursive value-validation walk.
///
/// WHAT: bundles the schema and its transient field-name index.
/// WHY: the recursive helpers read schema state through one shared view while the diagnostic
/// lane stays separately mutable.
struct ConfigSchemaView<'schema, 'indexes> {
    schema: &'schema ConfigSchema,
    field_indexes: &'indexes SchemaFieldIndexes<'schema>,
}

/// Mutable diagnostic lane for one recursive value-validation walk.
///
/// WHAT: the value span plus the error lane with the string table.
/// WHY: nested diagnostics keep underlining the declaration's authored value span without
/// threading the span and error lane through every helper as bare parameters.
struct ValueDiagnosticContext<'borrow, 'strings> {
    span: Option<SourceSpan>,
    string_table: &'borrow mut DiagnosticStringBuilder<'strings>,
    errors: &'borrow mut Vec<DiagnosticDraft>,
}

/// A config value that has been validated against its schema field.
///
/// WHY: carrying the validated shape lets `apply_validated_config_value` dispatch cleanly
/// without re-inspecting the folded value.
#[derive(Debug, PartialEq, Eq)]
enum ValidatedConfigValue {
    String(String),
    FixedScalar(FixedScalarValue),
    Bool(bool),
    Char(char),
    OptionNone,
    Record(Vec<ValidatedRecordField>),
    Collection(Vec<ValidatedConfigValue>),
}

/// One validated field of a record value, in authored field order.
#[derive(Debug, PartialEq, Eq)]
struct ValidatedRecordField {
    name: String,
    value: ValidatedConfigValue,
    span: Option<SourceSpan>,
}

/// The outcome of checking one folded value against its field shape.
enum ValueCheck {
    /// The value matched and produced its validated form.
    Valid(ValidatedConfigValue),
    /// The value's own shape or domain is wrong; the caller reports the field's reason.
    Mismatch,
    /// Nested record contents failed and their diagnostics are already pushed.
    Reported,
}

/// Report a shape failure at the authored field, falling back to the enclosing declaration.
fn push_shape_failure(
    diagnostics: &mut ValueDiagnosticContext<'_, '_>,
    key: Option<StringId>,
    shape: &ConfigFieldShape,
    field: &ConfigSchemaField,
    field_span: Option<SourceSpan>,
) {
    diagnostics.errors.push(invalid_config_reason(
        key,
        shape_failure_reason(shape, field, diagnostics.string_table),
        field_span.or(diagnostics.span),
    ));
}

/// Validate one folded value against one field shape and extract its validated value.
///
/// Shape mismatches and closed-domain violations return [`ValueCheck::Mismatch`] so the caller
/// reports the owning field's reason. Nested record policy failures report their diagnostics
/// directly and return [`ValueCheck::Reported`]. Defaults and nested collection elements have
/// no separate authored span.
fn validate_value(
    view: &ConfigSchemaView<'_, '_>,
    diagnostics: &mut ValueDiagnosticContext<'_, '_>,
    key: Option<StringId>,
    shape: &ConfigFieldShape,
    field: &ConfigSchemaField,
    value: &PublicFoldedValue,
    field_span: Option<SourceSpan>,
) -> ValueCheck {
    match shape {
        ConfigFieldShape::String => match extract_string_value(value) {
            Some(text) if string_in_closed_domain(&text, field.allowed_strings) => {
                ValueCheck::Valid(ValidatedConfigValue::String(text))
            }

            _ => ValueCheck::Mismatch,
        },

        ConfigFieldShape::FixedScalar(expected) => match value {
            PublicFoldedValue::FixedScalar(scalar) if scalar.scalar() == *expected => {
                ValueCheck::Valid(ValidatedConfigValue::FixedScalar(*scalar))
            }
            _ => ValueCheck::Mismatch,
        },

        ConfigFieldShape::Bool => match extract_bool_value(value) {
            Some(bool_value) => ValueCheck::Valid(ValidatedConfigValue::Bool(bool_value)),

            None => ValueCheck::Mismatch,
        },

        ConfigFieldShape::Char => match extract_char_value(value) {
            Some(char_value) => ValueCheck::Valid(ValidatedConfigValue::Char(char_value)),

            None => ValueCheck::Mismatch,
        },

        ConfigFieldShape::Record(node_id) => {
            validate_nested_record(view, diagnostics, *node_id, value)
        }

        ConfigFieldShape::Collection(element) => {
            validate_collection(view, diagnostics, key, element, field, value, field_span)
        }

        ConfigFieldShape::Optional(inner) => match value {
            PublicFoldedValue::OptionNone => ValueCheck::Valid(ValidatedConfigValue::OptionNone),

            PublicFoldedValue::OptionSome(present) => {
                validate_value(view, diagnostics, key, inner, field, present, field_span)
            }

            // A bare value is accepted as a present optional.
            _ => validate_value(view, diagnostics, key, inner, field, value, field_span),
        },
    }
}

/// Check the authored type of an empty value when its schema names scalar contents.
///
/// Empty values carry no element payload, so a scalar element's authored type is the only
/// evidence that `none` or `{}` matches the receiving schema. Capacity and record shapes
/// remain independent of this check: a schema describes the contained values, not their storage.
fn authored_empty_value_matches_field_type(
    shape: &ConfigFieldShape,
    value: &PublicFoldedValue,
    authored_type: &CanonicalTypeIdentity,
) -> bool {
    match (shape, value) {
        (ConfigFieldShape::Optional(inner), PublicFoldedValue::OptionNone) => {
            let Some(expected) = canonical_identity_for_shape(inner) else {
                return true;
            };
            matches!(authored_type, CanonicalTypeIdentity::Option(inner) if **inner == expected)
        }
        (ConfigFieldShape::Collection(inner), PublicFoldedValue::Collection(values))
            if values.is_empty() =>
        {
            let Some(expected) = canonical_identity_for_shape(inner) else {
                return true;
            };
            matches!(
                authored_type,
                CanonicalTypeIdentity::Collection { element, .. } if **element == expected
            )
        }
        _ => true,
    }
}

/// Project a schema leaf shape onto the folded-value type identity that owns it.
fn canonical_identity_for_shape(shape: &ConfigFieldShape) -> Option<CanonicalTypeIdentity> {
    let builtin = match shape {
        ConfigFieldShape::String => return Some(CanonicalTypeIdentity::string()),
        ConfigFieldShape::FixedScalar(scalar) => CanonicalBuiltinType::FixedScalar(*scalar),
        ConfigFieldShape::Bool => CanonicalBuiltinType::Bool,
        ConfigFieldShape::Char => CanonicalBuiltinType::Char,
        ConfigFieldShape::Record(_)
        | ConfigFieldShape::Collection(_)
        | ConfigFieldShape::Optional(_) => {
            return None;
        }
    };

    Some(CanonicalTypeIdentity::Builtin(builtin))
}

/// Collections report the element shape, or keep nested diagnostics already pushed by
/// record-valued elements. A scalar is not promoted to a one-element collection.
fn validate_collection(
    view: &ConfigSchemaView<'_, '_>,
    diagnostics: &mut ValueDiagnosticContext<'_, '_>,
    key: Option<StringId>,
    element_shape: &ConfigFieldShape,
    field: &ConfigSchemaField,
    value: &PublicFoldedValue,
    field_span: Option<SourceSpan>,
) -> ValueCheck {
    let PublicFoldedValue::Collection(elements) = value else {
        return ValueCheck::Mismatch;
    };

    let mut values = Vec::with_capacity(elements.len());
    for element_value in elements {
        match validate_value(
            view,
            diagnostics,
            key,
            element_shape,
            field,
            element_value,
            None,
        ) {
            ValueCheck::Valid(validated) => values.push(validated),
            ValueCheck::Mismatch => {
                push_shape_failure(diagnostics, key, element_shape, field, field_span);
                return ValueCheck::Reported;
            }

            ValueCheck::Reported => return ValueCheck::Reported,
        }
    }

    ValueCheck::Valid(ValidatedConfigValue::Collection(values))
}

struct ConfigRecordMember<'a> {
    name: &'a str,
    span: Option<SourceSpan>,
    value: Option<(&'a PublicFoldedValue, &'a CanonicalTypeIdentity)>,
    uses_config_input: bool,
}

fn validate_declaration_record(
    view: &ConfigSchemaView<'_, '_>,
    diagnostics: &mut ValueDiagnosticContext<'_, '_>,
    declaration: &FoldedConfigDeclaration,
    package_version_fixed: bool,
    accept_field: impl FnMut(ValidatedRecordField, &mut ValueDiagnosticContext<'_, '_>),
    reject_field: impl FnMut(&str),
) -> bool {
    let Some(fields) = &declaration.fields else {
        diagnostics.errors.push(invalid_config_reason(
            Some(declaration.name),
            InvalidConfigReason::InvalidConfigValueShape {
                expected: diagnostics.string_table.intern("a record value"),
            },
            declaration.span.or(declaration.name_span),
        ));
        return false;
    };
    validate_record_members(
        view,
        diagnostics,
        view.schema.root(),
        fields.iter().map(|field| ConfigRecordMember {
            name: &field.name,
            span: field.span,
            value: field
                .value
                .as_ref()
                .map(|(value, type_identity)| (value, type_identity)),
            uses_config_input: field.uses_config_input,
        }),
        package_version_fixed,
        accept_field,
        reject_field,
    )
}

fn validate_nested_record(
    view: &ConfigSchemaView<'_, '_>,
    diagnostics: &mut ValueDiagnosticContext<'_, '_>,
    node_id: ConfigSchemaNodeId,
    value: &PublicFoldedValue,
) -> ValueCheck {
    let PublicFoldedValue::Record(fields) = value else {
        return ValueCheck::Mismatch;
    };
    let mut validated_fields = Vec::with_capacity(fields.len());
    let valid = validate_record_members(
        view,
        diagnostics,
        node_id,
        fields.iter().map(|field| ConfigRecordMember {
            name: &field.name,
            span: None,
            value: Some((&field.value, &field.type_identity)),
            uses_config_input: false,
        }),
        false,
        |field, _| validated_fields.push(field),
        |_| {},
    );
    if valid {
        ValueCheck::Valid(ValidatedConfigValue::Record(validated_fields))
    } else {
        ValueCheck::Reported
    }
}

fn project_field_is_fixed(field: &ConfigSchemaField, package_version_fixed: bool) -> bool {
    field.config_policy == ProjectFieldConfigPolicy::FixedOnly
        || package_version_fixed && field.name == "version"
}

fn validate_record_members<'a>(
    view: &ConfigSchemaView<'_, '_>,
    diagnostics: &mut ValueDiagnosticContext<'_, '_>,
    node_id: ConfigSchemaNodeId,
    authored_fields: impl ExactSizeIterator<Item = ConfigRecordMember<'a>> + Clone,
    package_version_fixed: bool,
    mut accept_field: impl FnMut(ValidatedRecordField, &mut ValueDiagnosticContext<'_, '_>),
    mut reject_field: impl FnMut(&str),
) -> bool {
    let node = view.schema.node(node_id);
    let record_name = diagnostics.string_table.intern(node.name.as_ref());
    let mut failed = false;

    for authored_field in authored_fields.clone() {
        let field_span = authored_field.span;
        match view.field_indexes.lookup(node_id, authored_field.name) {
            Some(field_id) => {
                let field = view.schema.field(field_id);
                let field_key = diagnostics.string_table.intern(authored_field.name);
                if authored_field.uses_config_input
                    && project_field_is_fixed(field, package_version_fixed)
                {
                    failed = true;
                    diagnostics.errors.push(invalid_config_reason(
                        Some(field_key),
                        InvalidConfigReason::ConfigQualifierFixedField,
                        field_span.or(diagnostics.span),
                    ));
                    reject_field(authored_field.name);
                    continue;
                }

                let check = if let Some((value, type_identity)) = authored_field.value
                    && authored_empty_value_matches_field_type(&field.shape, value, type_identity)
                {
                    validate_value(
                        view,
                        diagnostics,
                        Some(field_key),
                        &field.shape,
                        field,
                        value,
                        field_span,
                    )
                } else {
                    ValueCheck::Mismatch
                };

                match check {
                    ValueCheck::Valid(validated) => {
                        accept_field(
                            ValidatedRecordField {
                                name: authored_field.name.to_owned(),
                                value: validated,
                                span: field_span,
                            },
                            diagnostics,
                        );
                    }

                    ValueCheck::Mismatch => {
                        failed = true;
                        push_shape_failure(
                            diagnostics,
                            Some(field_key),
                            &field.shape,
                            field,
                            field_span,
                        );
                        reject_field(authored_field.name);
                    }

                    ValueCheck::Reported => {
                        failed = true;
                        reject_field(authored_field.name);
                    }
                }
            }

            None => match node.unknown_fields {
                UnknownFieldPolicy::Preserve => {
                    // Undeclared fields stay in the authored record. Only declared fields
                    // have a schema-backed destination for application.
                    if !authored_field
                        .value
                        .is_some_and(|(value, _)| is_supported_open_field(value))
                    {
                        failed = true;
                        diagnostics.errors.push(invalid_config_reason(
                            None,
                            InvalidConfigReason::InvalidConfigValueShape {
                                expected: diagnostics.string_table.intern(
                                    "a folded scalar, optional, nested record, collection or template string",
                                ),
                            },
                            field_span.or(diagnostics.span),
                        ));
                    }
                }

                UnknownFieldPolicy::Reject => {
                    failed = true;
                    diagnostics.errors.push(invalid_config_reason(
                        None,
                        InvalidConfigReason::UnknownRecordField {
                            record: record_name,
                            field: diagnostics.string_table.intern(authored_field.name),
                        },
                        field_span.or(diagnostics.span),
                    ));
                }
            },
        }
    }

    for field_id in node.field_ids() {
        let field = view.schema.field(*field_id);

        if authored_fields
            .clone()
            .any(|authored| authored.name == field.name)
        {
            continue;
        }

        if field.required {
            failed = true;
            diagnostics.errors.push(invalid_config_reason(
                None,
                InvalidConfigReason::MissingRequiredRecordField {
                    record: record_name,
                    field: diagnostics.string_table.intern(field.name.as_ref()),
                },
                diagnostics.span,
            ));
            continue;
        }

        if let Some(default) = &field.default {
            match validate_field_default(view, diagnostics, field, default) {
                Some(validated_default) => accept_field(validated_default, diagnostics),
                None => failed = true,
            }
        }
    }

    !failed
}

/// Validate one schema default for a field that an authored record or section omitted.
///
/// WHAT: returns the validated field when the default matches its shape, and `None` after
///       reporting the mismatch or the failure the validator already reported.
/// WHY: authored records and omitted optional sections share this check, so each schema default
///      is validated against its field shape in one place.
fn validate_field_default(
    view: &ConfigSchemaView<'_, '_>,
    diagnostics: &mut ValueDiagnosticContext<'_, '_>,
    field: &ConfigSchemaField,
    default: &PublicFoldedValue,
) -> Option<ValidatedRecordField> {
    let field_key = diagnostics.string_table.intern(field.name.as_ref());

    match validate_value(
        view,
        diagnostics,
        Some(field_key),
        &field.shape,
        field,
        default,
        None,
    ) {
        ValueCheck::Valid(value) => Some(ValidatedRecordField {
            name: field.name.to_string(),
            value,
            span: None,
        }),

        ValueCheck::Mismatch => {
            push_shape_failure(diagnostics, Some(field_key), &field.shape, field, None);
            None
        }

        ValueCheck::Reported => None,
    }
}

fn string_in_closed_domain(text: &str, allowed_strings: Option<&'static [&'static str]>) -> bool {
    match allowed_strings {
        Some(allowed) => allowed.contains(&text),
        None => true,
    }
}

/// The diagnostic reason for one shape or domain failure on a schema field.
///
/// String fields with a closed domain report the allowed set. Every other shape reports its own
/// description.
fn shape_failure_reason(
    shape: &ConfigFieldShape,
    field: &ConfigSchemaField,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> InvalidConfigReason {
    let expected = match (shape, field.allowed_strings) {
        (ConfigFieldShape::String, Some(allowed)) => format_closed_string_set_expected(allowed),
        _ => shape.describe(),
    };

    InvalidConfigReason::InvalidConfigValueShape {
        expected: diagnostic_strings.intern(&expected),
    }
}

/// Check whether an undeclared field can remain as folded data in an open schema node.
fn is_supported_open_field(value: &PublicFoldedValue) -> bool {
    match value {
        PublicFoldedValue::FixedScalar(_)
        | PublicFoldedValue::Bool(_)
        | PublicFoldedValue::Char(_)
        | PublicFoldedValue::String(_)
        | PublicFoldedValue::OptionNone => true,
        PublicFoldedValue::ConstTemplate { template, .. } => {
            visit_concrete_template_text(template, |_| {}).is_some()
        }
        PublicFoldedValue::OptionSome(inner) => is_supported_open_field(inner),
        PublicFoldedValue::Collection(items) => items.iter().all(is_supported_open_field),
        PublicFoldedValue::Record(fields) => fields
            .iter()
            .all(|field| is_supported_open_field(&field.value)),
        PublicFoldedValue::Number(_)
        | PublicFoldedValue::Map(_)
        | PublicFoldedValue::Choice { .. }
        | PublicFoldedValue::AllocationDefinition { .. }
        | PublicFoldedValue::AllocationReference { .. }
        | PublicFoldedValue::AllocationCoercion { .. }
        | PublicFoldedValue::Range { .. } => false,
    }
}

/// Extract a string from a folded config value.
///
/// WHY: core path/metadata keys and backend string keys must not accept bool/int/float/char
/// by accidental stringification. Concrete text, including text-only piece sequences, is owned
/// by [`OwnedFoldedString::into_text`]. Folded `[:text]` wrappers still apply as strings here.
fn extract_string_value(value: &PublicFoldedValue) -> Option<String> {
    match value {
        PublicFoldedValue::String(value) => value.clone().into_text(),
        PublicFoldedValue::ConstTemplate { template, .. } => {
            let mut text = String::new();
            visit_concrete_template_text(template, |part| text.push_str(part))?;
            Some(text)
        }
        _ => None,
    }
}

/// Use the same concreteness rule for open-record eligibility and schema String conversion.
fn visit_concrete_template_text(
    template: &PublicConstTemplate,
    mut visit_text: impl FnMut(&str),
) -> Option<()> {
    if !matches!(template.kind, PublicConstTemplateKind::Wrapper)
        || !template.conditional_child_wrappers.is_empty()
    {
        return None;
    }

    for piece in &template.pieces {
        match piece {
            PublicConstTemplatePiece::Text(OwnedFoldedString::Text(text)) => visit_text(text),
            PublicConstTemplatePiece::Text(OwnedFoldedString::Pieces(pieces)) => {
                for piece in pieces {
                    let OwnedFoldedStringPiece::Text(text) = piece else {
                        return None;
                    };
                    visit_text(text);
                }
            }
            PublicConstTemplatePiece::Provenance(_) => {}
            _ => return None,
        }
    }

    Some(())
}

/// Format the expected-value description for a closed string set declared by the config schema.
fn format_closed_string_set_expected(allowed: &[&str]) -> String {
    if allowed.len() == 1 {
        format!("\"{}\"", allowed[0])
    } else {
        let quoted: Vec<String> = allowed.iter().map(|s| format!("\"{}\"", s)).collect();
        format!("one of: {}", quoted.join(", "))
    }
}

/// Extract a character value without accepting string coercion.
fn extract_char_value(value: &PublicFoldedValue) -> Option<char> {
    match value {
        PublicFoldedValue::Char(value) => Some(*value),
        _ => None,
    }
}

/// Extract a boolean value.
///
/// WHY: backend bool keys require actual boolean literals, not string representations.
fn extract_bool_value(value: &PublicFoldedValue) -> Option<bool> {
    match value {
        PublicFoldedValue::Bool(value) => Some(*value),
        _ => None,
    }
}

/// Read a config scalar the project schema already proved to be an exact `I32`.
///
/// WHY: every bounded limit validator needs the same schema-owned type assertion; the schema owns
///      the exact type, so only the numeric range remains a per-setting question.
fn config_i32_scalar(value: FixedScalarValue) -> i64 {
    debug_assert_eq!(value.scalar(), FixedScalar::I32);
    value
        .as_i64()
        .expect("the project schema validated an I32 config scalar")
}

/// Validate one positive const-execution limit against its published bound.
///
/// The expected-value text is derived from `maximum` so the bound lives only in the schema-owned
/// constant rather than in a second hard-coded number.
fn validate_positive_const_limit(
    key: &str,
    value: FixedScalarValue,
    maximum: i64,
    span: Option<SourceSpan>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<i64, DiagnosticDraft> {
    let value = config_i32_scalar(value);
    if value <= 0 || value > maximum {
        let expected = format!("a positive integer no greater than {maximum}");
        return Err(invalid_config_reason(
            Some(diagnostic_strings.intern(key)),
            InvalidConfigReason::InvalidProjectSettingValue {
                value: diagnostic_strings.intern(&value.to_string()),
                expected: diagnostic_strings.intern(&expected),
            },
            span,
        ));
    }
    Ok(value)
}

fn validate_template_const_loop_iteration_limit(
    value: FixedScalarValue,
    span: Option<SourceSpan>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<usize, Vec<DiagnosticDraft>> {
    // The project schema guarantees an exact I32 before applying the resource bound.
    let value = config_i32_scalar(value);
    if value <= 0 {
        return Err(vec![invalid_config_reason(
            Some(diagnostic_strings.intern(TEMPLATE_CONST_LOOP_ITERATION_LIMIT_KEY)),
            InvalidConfigReason::InvalidProjectSettingValue {
                value: diagnostic_strings.intern(&value.to_string()),
                expected: diagnostic_strings.intern("a positive integer"),
            },
            span,
        )]);
    }

    // The positive I32 setting becomes a physical loop budget only after schema validation.
    let limit = usize::try_from(value).unwrap_or(usize::MAX);
    if limit > MAX_TEMPLATE_CONST_LOOP_ITERATIONS {
        return Err(vec![invalid_config_reason(
            Some(diagnostic_strings.intern(TEMPLATE_CONST_LOOP_ITERATION_LIMIT_KEY)),
            InvalidConfigReason::InvalidProjectSettingValue {
                value: diagnostic_strings.intern(&value.to_string()),
                expected: diagnostic_strings.intern("an integer no greater than 1000000"),
            },
            span,
        )]);
    }

    Ok(limit)
}

/// Validate one diagnostic error limit after the project schema accepted its exact `I32` shape.
///
/// The validated form is the disabled marker or a positive count, so later consumers never
/// reinterpret zero, a negative sentinel or a wider integer as a limit. The schema owns the exact
/// type and therefore the upper bound, because no `I32` value exceeds 2147483647.
fn validate_diagnostic_error_limit(
    key: &str,
    value: FixedScalarValue,
    span: Option<SourceSpan>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<NonZeroU32, DiagnosticDraft> {
    let value = config_i32_scalar(value);

    let Some(limit) = u32::try_from(value).ok().and_then(NonZeroU32::new) else {
        return Err(invalid_config_reason(
            Some(diagnostic_strings.intern(key)),
            InvalidConfigReason::InvalidProjectSettingValue {
                value: diagnostic_strings.intern(&value.to_string()),
                expected: diagnostic_strings.intern("a positive integer"),
            },
            span,
        ));
    };

    Ok(limit)
}

/// Apply builder schema defaults when no `@config.moth` source exists.
///
/// WHAT: validates and applies every optional builder section's declared defaults and diagnoses
/// each required section that has no authored record.
/// WHY: directory compilation accepts a missing config without manufacturing a source file, but
/// its effective settings must match an empty authored config. Required builder settings remain
/// explicit errors rather than invented values.
pub(super) fn apply_defaults_without_config(
    config: &mut Config,
    config_schemas: &ConfigSchemas,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<(), ConfigApplyError> {
    ensure_single_output_root_owner(config_schemas.project_sections())
        .map_err(ConfigApplyError::Compiler)?;
    let mut errors = Vec::new();

    for section in config_schemas.project_sections() {
        if section.required {
            errors.push(invalid_config_reason(
                None,
                InvalidConfigReason::MissingActiveBuilderSection {
                    section: diagnostic_strings.intern(section.name.as_ref()),
                },
                None,
            ));
            continue;
        }

        let field_indexes = SchemaFieldIndexes::build(&section.schema);
        apply_omitted_section_defaults(
            config,
            section,
            &field_indexes,
            diagnostic_strings,
            &mut errors,
        )
        .map_err(ConfigApplyError::Compiler)?;
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(ConfigApplyError::Diagnostics {
            errors,
            rejected_output_roots: RejectedOutputRoots::default(),
        })
    }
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
    validate_available_directory_output_settings(
        config,
        RejectedOutputRoots::default(),
        diagnostic_strings,
        &mut errors,
    )
    .ok_or(errors)
}

pub(super) fn validate_available_directory_output_settings(
    config: &Config,
    rejected: RejectedOutputRoots,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
    errors: &mut Vec<DiagnosticDraft>,
) -> Option<ValidatedDirectoryOutputSettings> {
    let previous_errors = errors.len();

    let project_root = &config.entry_dir;

    let (dev_setting, release_setting) = effective_output_settings(config);

    let dev = if rejected.dev {
        None
    } else {
        validate_one_output_folder(
            &dev_setting,
            project_root,
            config,
            diagnostic_strings,
            errors,
        )
    };
    let release = if rejected.release {
        None
    } else {
        validate_one_output_folder(
            &release_setting,
            project_root,
            config,
            diagnostic_strings,
            errors,
        )
    };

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
