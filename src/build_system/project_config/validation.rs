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
    ConfigSchemas, NamedConfigSectionSchema, UnknownFieldPolicy,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::{InvalidConfigReason, InvalidOutputFolderReason};
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, PublicConstTemplate, PublicConstTemplateKind, PublicConstTemplatePiece,
    PublicFoldedField, PublicFoldedValue,
};
use crate::compiler_frontend::module_compilation::{
    ConstExecutionLimits, DEFAULT_CONST_EXECUTION_MEMORY_LIMIT_BYTES,
    DEFAULT_CONST_EXECUTION_WORK_LIMIT, DEFAULT_MAX_ERRORS_PER_MODULE,
    MAX_CONST_EXECUTION_MEMORY_LIMIT_BYTES, MAX_CONST_EXECUTION_WORK_LIMIT,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::projects::settings::{
    Config, DEFAULT_MAX_ERRORS_PER_PROJECT, MAX_TEMPLATE_CONST_LOOP_ITERATIONS,
    ProjectMetadataField, TEMPLATE_CONST_LOOP_ITERATION_LIMIT_KEY,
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
    Diagnostics(Vec<DiagnosticDraft>),
    Compiler(InfrastructureFailure),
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
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<(), ConfigApplyError> {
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

    let mut errors = Vec::new();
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

    let project_field_indexes = SchemaFieldIndexes::build(config_schemas.project());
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
            errors.push(config_diagnostic(
                None,
                InvalidConfigReason::MissingActiveBuilderSection {
                    section: diagnostic_strings.intern(section.name.as_ref()),
                },
                None,
            ));
        }
    }

    for declaration in &compiled_config.declarations {
        if diagnostic_strings.strings().resolve(declaration.name) == "project" {
            if matches!(declaration.value, PublicFoldedValue::Record(_)) {
                validate_and_apply_project_record(
                    config,
                    declaration,
                    config_schemas.project(),
                    &project_field_indexes,
                    diagnostic_strings,
                    &mut errors,
                );
            } else {
                errors.push(config_diagnostic(
                    Some(declaration.name),
                    InvalidConfigReason::InvalidConfigValueShape {
                        expected: diagnostic_strings.intern("a record value"),
                    },
                    declaration.span,
                ));
            }
            continue;
        }

        if let Some((section_index, section)) = config_schemas
            .project_sections()
            .iter()
            .enumerate()
            .find(|(_, section)| {
                section.name.as_ref() == diagnostic_strings.strings().resolve(declaration.name)
            })
        {
            if matches!(declaration.value, PublicFoldedValue::Record(_)) {
                if let Err(error) = validate_and_apply_named_section(
                    config,
                    declaration,
                    section,
                    &section_indexes[section_index],
                    diagnostic_strings,
                    &mut errors,
                ) {
                    return Err(ConfigApplyError::Compiler(error));
                }
            } else {
                errors.push(config_diagnostic(
                    Some(declaration.name),
                    InvalidConfigReason::InvalidConfigValueShape {
                        expected: diagnostic_strings.intern("a record value"),
                    },
                    declaration.span,
                ));
            }
            continue;
        }

        if is_retired_flat_config_key(diagnostic_strings.strings().resolve(declaration.name)) {
            errors.push(config_diagnostic(
                Some(declaration.name),
                InvalidConfigReason::UnknownKey {
                    key: declaration.name,
                },
                declaration.name_span,
            ));
        }

        // Unregistered top-level constants are private folding helpers of any value shape.
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(ConfigApplyError::Diagnostics(errors))
    }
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

/// Validate a grouped `project #= (...)` record against the project schema root and apply it.
fn validate_and_apply_project_record(
    config: &mut Config,
    declaration: &FoldedConfigDeclaration,
    project_schema: &ConfigSchema,
    field_indexes: &SchemaFieldIndexes<'_>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
    errors: &mut Vec<DiagnosticDraft>,
) {
    let span = declaration.span;
    let view = ConfigSchemaView {
        schema: project_schema,
        field_indexes,
    };
    let mut diagnostics = ValueDiagnosticContext {
        span,
        string_table: diagnostic_strings,
        errors,
    };

    if let ValueCheck::Valid(ValidatedConfigValue::Record(fields)) = validate_record_fields(
        &view,
        &mut diagnostics,
        project_schema.root(),
        &declaration.value,
        Some(&declaration.direct_field_spans),
    ) && let Err(apply_errors) = apply_project_record_fields(config, fields, diagnostic_strings)
    {
        errors.extend(apply_errors);
    }
}

fn apply_project_record_fields(
    config: &mut Config,
    fields: Vec<ValidatedRecordField>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<(), Vec<DiagnosticDraft>> {
    let mut errors = Vec::new();
    config.extra_project_fields.clear();

    // Diagnostic limits start from their defaults for every record, so an omitted setting cannot
    // inherit a value from an earlier load. They are installed only after the whole record applies:
    // a rejected record must not leave one limit changed while the other fails.
    let mut module_error_limit = Some(DEFAULT_MAX_ERRORS_PER_MODULE);
    let mut project_error_limit = Some(DEFAULT_MAX_ERRORS_PER_PROJECT);
    let mut const_work_limit = DEFAULT_CONST_EXECUTION_WORK_LIMIT;
    let mut const_memory_limit_bytes = DEFAULT_CONST_EXECUTION_MEMORY_LIMIT_BYTES;

    for field in fields {
        if matches!(
            field.name.as_str(),
            "name" | "version" | "author" | "license" | "template_const_loop_iteration_limit"
        ) {
            if let Some(span) = field.span {
                config.setting_spans.insert(field.name.clone(), span);
            } else {
                config.setting_spans.remove(&field.name);
            }
        }

        if field.name == "entry_root" {
            errors.push(config_diagnostic(
                Some(diagnostic_strings.intern("entry_root")),
                InvalidConfigReason::InvalidProjectSettingValue {
                    value: diagnostic_strings.intern("entry_root"),
                    expected: diagnostic_strings.intern(
                        "remove entry_root: the selected project directory is now the source root",
                    ),
                },
                field.span,
            ));
            continue;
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
                    Ok(limit) => const_work_limit = limit as usize,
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
                    Ok(limit) => const_memory_limit_bytes = (limit as usize) * 1024 * 1024,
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
                    Ok(limit) => module_error_limit = Some(limit),
                    Err(diagnostic) => errors.push(diagnostic),
                }
            }

            ("max_errors_per_module", ValidatedConfigValue::OptionNone) => {
                module_error_limit = None;
            }

            ("max_errors_per_project", ValidatedConfigValue::FixedScalar(value)) => {
                match validate_diagnostic_error_limit(
                    "max_errors_per_project",
                    value,
                    field.span,
                    diagnostic_strings,
                ) {
                    Ok(limit) => project_error_limit = Some(limit),
                    Err(diagnostic) => errors.push(diagnostic),
                }
            }

            ("max_errors_per_project", ValidatedConfigValue::OptionNone) => {
                project_error_limit = None;
            }

            (_, ValidatedConfigValue::Preserved(preserved)) => {
                let preserved = *preserved;
                config.extra_project_fields.push(ProjectMetadataField {
                    name: field.name,
                    type_identity: preserved.type_identity,
                    value: preserved.value,
                    span: preserved.span.or(field.span),
                });
            }

            _ => {}
        }
    }

    if errors.is_empty() {
        config.max_errors_per_module = module_error_limit;
        config.max_errors_per_project = project_error_limit;
        config.const_execution_limits =
            ConstExecutionLimits::from_configured(const_work_limit, const_memory_limit_bytes);
        Ok(())
    } else {
        Err(errors)
    }
}

fn assign_project_name(
    config: &mut Config,
    value: String,
    span: Option<SourceSpan>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> Result<(), DiagnosticDraft> {
    if value.is_empty() || !is_identifier(&value) {
        return Err(config_diagnostic(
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

fn validate_and_apply_named_section(
    config: &mut Config,
    declaration: &FoldedConfigDeclaration,
    section: &NamedConfigSectionSchema,
    field_indexes: &SchemaFieldIndexes<'_>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
    errors: &mut Vec<DiagnosticDraft>,
) -> Result<(), InfrastructureFailure> {
    let span = declaration.span;
    let view = ConfigSchemaView {
        schema: &section.schema,
        field_indexes,
    };
    let mut diagnostics = ValueDiagnosticContext {
        span,
        string_table: diagnostic_strings,
        errors,
    };

    if let ValueCheck::Valid(ValidatedConfigValue::Record(fields)) = validate_record_fields(
        &view,
        &mut diagnostics,
        section.schema.root(),
        &declaration.value,
        Some(&declaration.direct_field_spans),
    ) {
        apply_builder_section_fields(config, section.name.as_ref(), fields)?;
    }

    Ok(())
}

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
    /// An open-record field retained without a compiler-owned schema leaf.
    Preserved(Box<PreservedConfigField>),
}
#[derive(Debug, PartialEq, Eq)]
struct PreservedConfigField {
    type_identity: CanonicalTypeIdentity,
    value: PublicFoldedValue,
    span: Option<SourceSpan>,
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

/// Push one shape-failure diagnostic underlining the authored field's exact span.
///
/// The span-aware twin of [`push_shape_failure`]: the recursive record walk calls it with the
/// authored field's retained span so mismatch and domain diagnostics underline the authored
/// field instead of falling back to the declaration span. Schema defaults keep the plain
/// helper because they own no authored span.
fn push_spanned_shape_failure(
    diagnostics: &mut ValueDiagnosticContext<'_, '_>,
    key: Option<StringId>,
    shape: &ConfigFieldShape,
    field: &ConfigSchemaField,
    field_span: Option<SourceSpan>,
) {
    diagnostics.errors.push(config_diagnostic(
        key,
        shape_failure_reason(shape, field, diagnostics.string_table),
        field_span.or(diagnostics.span),
    ));
}

/// Validate one folded value against one field shape and extract its validated value.
///
/// Shape mismatches and closed-domain violations return [`ValueCheck::Mismatch`] so the caller
/// reports the owning field's reason; nested record policy failures push their diagnostics
/// directly and return [`ValueCheck::Reported`]. Schema defaults and generated values have no
/// authored span.
fn validate_value(
    view: &ConfigSchemaView<'_, '_>,
    diagnostics: &mut ValueDiagnosticContext<'_, '_>,
    key: Option<StringId>,
    shape: &ConfigFieldShape,
    field: &ConfigSchemaField,
    value: &PublicFoldedValue,
) -> ValueCheck {
    validate_value_with_span(view, diagnostics, key, shape, field, value, None)
}

/// Span-aware core of [`validate_value`].
///
/// `field_span` is the authored field's retained span when the caller owns one; schema
/// defaults and nested collection elements pass `None` so no diagnostic gains fake provenance.
fn validate_value_with_span(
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
            validate_record_fields(view, diagnostics, *node_id, value, None)
        }

        ConfigFieldShape::Collection(element) => {
            validate_collection(view, diagnostics, key, element, field, value, field_span)
        }

        ConfigFieldShape::Optional(inner) => match value {
            PublicFoldedValue::OptionNone => ValueCheck::Valid(ValidatedConfigValue::OptionNone),

            PublicFoldedValue::OptionSome(present) => {
                validate_value_with_span(view, diagnostics, key, inner, field, present, field_span)
            }

            // A bare value is accepted as a present optional.
            _ => validate_value_with_span(view, diagnostics, key, inner, field, value, field_span),
        },
    }
}

/// Check that an authored `none` carries the optional type its schema field expects.
///
/// A `none` literal carries no payload, so the authored field's type identity is the only evidence
/// of its optional type. A wrong-typed `none` such as `Bool?` for an `I32?` setting must not
/// silently mean "disabled". Only leaf shapes have one canonical identity that a schema field can
/// name exactly. Record, collection and nested-optional shapes keep their previous acceptance
/// because the authored identity may add a nominal origin, a fixed capacity or another optional
/// layer that the schema shape does not record.
fn authored_none_matches_field_type(
    shape: &ConfigFieldShape,
    value: &PublicFoldedValue,
    authored_type: &CanonicalTypeIdentity,
) -> bool {
    let (ConfigFieldShape::Optional(inner), PublicFoldedValue::OptionNone) = (shape, value) else {
        return true;
    };
    let Some(inner_identity) = canonical_identity_for_shape(inner) else {
        return true;
    };

    *authored_type == CanonicalTypeIdentity::Option(Box::new(inner_identity))
}

/// Project a schema leaf shape onto the folded-value type identity that owns it.
fn canonical_identity_for_shape(shape: &ConfigFieldShape) -> Option<CanonicalTypeIdentity> {
    let builtin = match shape {
        ConfigFieldShape::String => CanonicalBuiltinType::String,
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
        match validate_value_with_span(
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
                push_spanned_shape_failure(diagnostics, key, element_shape, field, field_span);
                return ValueCheck::Reported;
            }

            ValueCheck::Reported => return ValueCheck::Reported,
        }
    }

    ValueCheck::Valid(ValidatedConfigValue::Collection(values))
}

/// Validate one record value against one schema node, field by field.
fn validate_record_fields(
    view: &ConfigSchemaView<'_, '_>,
    diagnostics: &mut ValueDiagnosticContext<'_, '_>,
    node_id: ConfigSchemaNodeId,
    value: &PublicFoldedValue,
    field_spans: Option<&[Option<SourceSpan>]>,
) -> ValueCheck {
    let PublicFoldedValue::Record(authored_fields) = value else {
        return ValueCheck::Mismatch;
    };
    let field_spans = field_spans.filter(|spans| !spans.is_empty());
    debug_assert!(
        field_spans
            .map(|spans| spans.len() == authored_fields.len())
            .unwrap_or(true),
        "direct field spans must align with folded record fields"
    );

    let node = view.schema.node(node_id);
    let record_name = diagnostics.string_table.intern(node.name.as_ref());
    let mut validated_fields = Vec::with_capacity(authored_fields.len());
    let mut failed = false;

    for (index, authored_field) in authored_fields.iter().enumerate() {
        let field_span = field_spans
            .and_then(|spans| spans.get(index))
            .copied()
            .flatten();
        match view.field_indexes.lookup(node_id, &authored_field.name) {
            Some(field_id) => {
                let field = view.schema.field(field_id);
                let field_key = diagnostics.string_table.intern(&authored_field.name);

                let check = if authored_none_matches_field_type(
                    &field.shape,
                    &authored_field.value,
                    &authored_field.type_identity,
                ) {
                    validate_value_with_span(
                        view,
                        diagnostics,
                        Some(field_key),
                        &field.shape,
                        field,
                        &authored_field.value,
                        field_span,
                    )
                } else {
                    ValueCheck::Mismatch
                };

                match check {
                    ValueCheck::Valid(validated) => {
                        validated_fields.push(ValidatedRecordField {
                            name: authored_field.name.clone(),
                            value: validated,
                            span: field_span,
                        });
                    }

                    ValueCheck::Mismatch => {
                        failed = true;
                        push_spanned_shape_failure(
                            diagnostics,
                            Some(field_key),
                            &field.shape,
                            field,
                            field_span,
                        );
                    }

                    ValueCheck::Reported => failed = true,
                }
            }

            None => match node.unknown_fields {
                UnknownFieldPolicy::Preserve => {
                    match project_supported_metadata(&authored_field.value) {
                        Some(value) => {
                            validated_fields.push(ValidatedRecordField {
                                name: authored_field.name.clone(),
                                value: ValidatedConfigValue::Preserved(Box::new(
                                    PreservedConfigField {
                                        type_identity: authored_field.type_identity.clone(),
                                        value,
                                        span: field_span,
                                    },
                                )),
                                span: field_span,
                            });
                        }

                        None => {
                            failed = true;
                            diagnostics.errors.push(config_diagnostic(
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
                }

                UnknownFieldPolicy::Reject => {
                    failed = true;
                    diagnostics.errors.push(config_diagnostic(
                        None,
                        InvalidConfigReason::UnknownRecordField {
                            record: record_name,
                            field: diagnostics.string_table.intern(&authored_field.name),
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
            .iter()
            .any(|authored| authored.name == field.name)
        {
            continue;
        }

        if field.required {
            failed = true;
            diagnostics.errors.push(config_diagnostic(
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
                Some(validated_default) => validated_fields.push(validated_default),
                None => failed = true,
            }
        }
    }

    if failed {
        return ValueCheck::Reported;
    }

    ValueCheck::Valid(ValidatedConfigValue::Record(validated_fields))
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
    ) {
        ValueCheck::Valid(value) => Some(ValidatedRecordField {
            name: field.name.to_string(),
            value,
            span: None,
        }),

        ValueCheck::Mismatch => {
            push_shape_failure(diagnostics, Some(field_key), &field.shape, field);
            None
        }

        ValueCheck::Reported => None,
    }
}

fn push_shape_failure(
    diagnostics: &mut ValueDiagnosticContext<'_, '_>,
    key: Option<StringId>,
    shape: &ConfigFieldShape,
    field: &ConfigSchemaField,
) {
    diagnostics.errors.push(config_diagnostic(
        key,
        shape_failure_reason(shape, field, diagnostics.string_table),
        diagnostics.span,
    ));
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

/// Convert a supported open-project field into ordinary folded data.
///
/// Concrete template wrappers become strings. Unresolved slots, structural children and
/// other non-concrete composition are rejected so `@project` never exports a template
/// transducer.
fn project_supported_metadata(value: &PublicFoldedValue) -> Option<PublicFoldedValue> {
    match value {
        // Folded numeric metadata carries its exact scalar width and precision, so every
        // fixed scalar projects through unchanged.
        PublicFoldedValue::FixedScalar(value) => Some(PublicFoldedValue::FixedScalar(*value)),
        PublicFoldedValue::Bool(value) => Some(PublicFoldedValue::Bool(*value)),
        PublicFoldedValue::Char(value) => Some(PublicFoldedValue::Char(*value)),
        PublicFoldedValue::String(value) => Some(PublicFoldedValue::String(value.clone())),
        PublicFoldedValue::OptionNone => Some(PublicFoldedValue::OptionNone),
        PublicFoldedValue::ConstTemplate { template, .. } => concrete_template_string(template)
            .map(|text| PublicFoldedValue::String(OwnedFoldedString::Text(text))),
        PublicFoldedValue::OptionSome(inner) => project_supported_metadata(inner)
            .map(|value| PublicFoldedValue::OptionSome(Box::new(value))),
        PublicFoldedValue::Collection(items) => {
            let mut converted = Vec::with_capacity(items.len());
            for item in items {
                converted.push(project_supported_metadata(item)?);
            }
            Some(PublicFoldedValue::Collection(converted))
        }
        PublicFoldedValue::Record(fields) => {
            let mut converted = Vec::with_capacity(fields.len());
            for field in fields {
                converted.push(PublicFoldedField {
                    name: field.name.clone(),
                    type_identity: field.type_identity.clone(),
                    value: project_supported_metadata(&field.value)?,
                });
            }
            Some(PublicFoldedValue::Record(converted))
        }
        PublicFoldedValue::Number(_)
        | PublicFoldedValue::Choice { .. }
        | PublicFoldedValue::AllocationDefinition { .. }
        | PublicFoldedValue::AllocationReference { .. }
        | PublicFoldedValue::AllocationCoercion { .. }
        | PublicFoldedValue::Range { .. } => None,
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
        PublicFoldedValue::ConstTemplate { template, .. } => concrete_template_string(template),
        _ => None,
    }
}

fn concrete_template_string(template: &PublicConstTemplate) -> Option<String> {
    if !matches!(template.kind, PublicConstTemplateKind::Wrapper)
        || !template.conditional_child_wrappers.is_empty()
    {
        return None;
    }

    let mut text = String::new();
    for piece in &template.pieces {
        match piece {
            PublicConstTemplatePiece::Text(owned) => text.push_str(&owned.clone().into_text()?),
            PublicConstTemplatePiece::Provenance(_) => {}
            _ => return None,
        }
    }

    Some(text)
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
        return Err(config_diagnostic(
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
        return Err(vec![config_diagnostic(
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
        return Err(vec![config_diagnostic(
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
        return Err(config_diagnostic(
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

fn config_diagnostic(
    key: Option<StringId>,
    reason: InvalidConfigReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    project_config::invalid_config_reason(key, reason, span)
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
            errors.push(config_diagnostic(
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
        Err(ConfigApplyError::Diagnostics(errors))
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

    let project_root = &config.entry_dir;

    let (dev_setting, release_setting) = effective_output_settings(config);

    let dev = validate_one_output_folder(
        &dev_setting,
        project_root,
        config,
        diagnostic_strings,
        &mut errors,
    );
    let release = validate_one_output_folder(
        &release_setting,
        project_root,
        config,
        diagnostic_strings,
        &mut errors,
    );

    // Only check distinctness when both folders individually passed validation.
    if let (Some(dev), Some(release)) = (&dev, &release) {
        validate_output_folders_distinct(
            dev,
            release,
            &dev_setting,
            &release_setting,
            config,
            diagnostic_strings,
            &mut errors,
        );
    }

    if errors.is_empty() {
        match (dev, release) {
            (Some(dev), Some(release)) => Ok(ValidatedDirectoryOutputSettings { dev, release }),
            _ => Err(errors),
        }
    } else {
        Err(errors)
    }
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
        let mut diagnostic = project_config::invalid_config_reason(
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

fn is_retired_flat_config_key(key: &str) -> bool {
    matches!(
        key,
        "dev_folder" | "output_folder" | "package_folders" | "project_name"
    )
}

fn output_folder_diagnostic(
    key: &str,
    folder: Option<StringId>,
    reason: InvalidOutputFolderReason,
    span: Option<SourceSpan>,
    diagnostic_strings: &mut DiagnosticStringBuilder<'_>,
) -> DiagnosticDraft {
    project_config::invalid_config_reason(
        Some(diagnostic_strings.intern(key)),
        InvalidConfigReason::InvalidOutputFolder { folder, reason },
        span,
    )
}

#[cfg(test)]
#[path = "tests/validation_tests.rs"]
mod tests;
