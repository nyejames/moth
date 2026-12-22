//! Recursive config schema validation tests.
//!
//! WHAT: exercises the recursive validator against hand-built schemas and folded values:
//! nested records, required fields, schema defaults, closed string domains, collection
//! handling and the unknown-field policies of record nodes. The grouped `project #= (...)`
//! record path runs through the production entry point against the real builder surface
//! schemas, covering application to `Config`. Unregistered top-level names stay private
//! helpers; a missing grouped `project` or required builder section is rejected. The grouped
//! `html #= (...)` section path covers the same production dispatch against the HTML builder's
//! closed section schema, section-keyed values consumed by its readers, the shared output
//! roots that drive directory output resolution, and inactive-section behaviour.
//! WHY: the schema walk and application invariants belong to the build-owned config boundary.

use super::{
    ConfigApplyError, ConfigSchemaView, SchemaFieldIndexes, ValidatedConfigValue, ValueCheck,
    validate_and_apply_config_declarations as validate_and_apply_config_declarations_with_builder,
    validate_directory_output_settings as validate_directory_output_settings_with_builder,
    validate_value,
};
use crate::build_system::build::BackendBuilder;
use crate::build_system::output::register_output_root_fields;
use crate::builder_surface::BuilderSurface;
use crate::builder_surface::config_schema::{
    ConfigFieldShape, ConfigSchema, ConfigSchemaField, NamedConfigSectionSchema, UnknownFieldPolicy,
};
use crate::compiler_frontend::build_config::{
    BuildConfigInputSet, BuildInputName, BuilderConfigGlobalSet, PrimitiveBuildValue,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    InvalidConfigCode, InvalidConfigView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::{
    CompactDiagnosticBagForTest, compact_bag_for_test,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticDraft, InvalidConfigReason,
};
use crate::compiler_frontend::folded_template::{SlotReceiver, TemplateOutput};
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, OwnedFoldedStringPiece, PublicConstTemplate, PublicConstTemplateKind,
    PublicConstTemplatePiece, PublicConstTemplateSlot, PublicFoldedField, PublicFoldedValue,
    PublicTemplateSlotKey,
};
use crate::compiler_frontend::module_compilation::ConstExecutionLimits;
use crate::compiler_frontend::single_source_compilation::{
    CompiledConfigSource, ConfigCompilationOutcome, ConfigCompilationRequest,
    FoldedConfigDeclaration, FoldedConfigField, compile_config_source,
};
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use crate::projects::routing::{PageUrlStyle, parse_html_site_config};
use crate::projects::settings::Config;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

// -------------------------
//  Test Support
// -------------------------
fn validate_and_apply_config_declarations(
    config: &mut Config,
    compiled_config: &CompiledConfigSource,
    config_schemas: &crate::builder_surface::config_schema::ConfigSchemas,
    string_table: &mut StringTable,
) -> Result<(), ConfigApplyError> {
    let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
    validate_and_apply_config_declarations_with_builder(
        config,
        compiled_config,
        config_schemas,
        false,
        &mut diagnostic_strings,
    )
    .map(|_| ())
}

fn validate_directory_output_settings(
    config: &Config,
    string_table: &mut StringTable,
) -> Result<super::ValidatedDirectoryOutputSettings, Vec<DiagnosticDraft>> {
    let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
    validate_directory_output_settings_with_builder(config, &mut diagnostic_strings)
}

fn text(text: &str) -> PublicFoldedValue {
    PublicFoldedValue::String(OwnedFoldedString::Text(text.to_owned()))
}

/// One exact `I32` folded integer.
fn int(value: i32) -> PublicFoldedValue {
    PublicFoldedValue::FixedScalar(
        FixedScalarValue::signed(FixedScalar::I32, i64::from(value))
            .expect("a test-provided i32 fits its own scalar"),
    )
}

fn record(fields: Vec<(&str, PublicFoldedValue)>) -> PublicFoldedValue {
    PublicFoldedValue::Record(
        fields
            .into_iter()
            .map(|(name, value)| PublicFoldedField {
                name: name.to_owned(),
                type_identity: CanonicalTypeIdentity::string(),
                value,
            })
            .collect(),
    )
}

/// One folded record whose fields carry explicit authored type identities.
fn record_with_types(
    fields: Vec<(&str, PublicFoldedValue, CanonicalTypeIdentity)>,
) -> PublicFoldedValue {
    PublicFoldedValue::Record(
        fields
            .into_iter()
            .map(|(name, value, type_identity)| PublicFoldedField {
                name: name.to_owned(),
                type_identity,
                value,
            })
            .collect(),
    )
}

/// The folded identity a typed `#I32?` constant carries.
fn optional_i32_type() -> CanonicalTypeIdentity {
    CanonicalTypeIdentity::Option(Box::new(CanonicalTypeIdentity::Builtin(
        CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
    )))
}

/// A grouped project record that explicitly disables one diagnostic limit.
fn project_with_disabled_limit(field: &str) -> PublicFoldedValue {
    record_with_types(vec![
        ("name", text("docs"), CanonicalTypeIdentity::string()),
        (field, PublicFoldedValue::OptionNone, optional_i32_type()),
    ])
}

fn grouped_project() -> (&'static str, PublicFoldedValue) {
    ("project", record(vec![("name", text("docs"))]))
}

fn with_required_project(rest: Vec<(&str, PublicFoldedValue)>) -> Vec<(&str, PublicFoldedValue)> {
    let mut declarations = vec![grouped_project()];
    declarations.extend(rest);
    declarations
}

/// Validate one folded value against one schema field through the production recursion.
fn validate_field(
    schema: &ConfigSchema,
    field: &ConfigSchemaField,
    value: &PublicFoldedValue,
    string_table: &mut StringTable,
) -> (Option<ValidatedConfigValue>, TestDiagnostics) {
    let field_indexes = SchemaFieldIndexes::build(schema);
    let view = ConfigSchemaView {
        schema,
        field_indexes: &field_indexes,
    };
    let mut errors = Vec::new();
    let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
    let mut diagnostics = super::ValueDiagnosticContext {
        span: None,
        string_table: &mut diagnostic_strings,
        errors: &mut errors,
    };

    let validated = match validate_value(
        &view,
        &mut diagnostics,
        None,
        &field.shape,
        field,
        value,
        None,
    ) {
        ValueCheck::Valid(validated) => Some(validated),

        ValueCheck::Mismatch => {
            super::push_shape_failure(&mut diagnostics, None, &field.shape, field, None);
            None
        }

        ValueCheck::Reported => None,
    };

    (validated, test_diagnostics(errors))
}

fn validated_string(validated: &ValidatedConfigValue) -> &str {
    match validated {
        ValidatedConfigValue::String(text) => text,
        other => panic!("expected a validated string value, got {other:?}"),
    }
}

fn validated_record(validated: &ValidatedConfigValue) -> Vec<(&str, &ValidatedConfigValue)> {
    match validated {
        ValidatedConfigValue::Record(fields) => fields
            .iter()
            .map(|field| (field.name.as_str(), &field.value))
            .collect(),
        other => panic!("expected a validated record value, got {other:?}"),
    }
}

#[derive(Debug)]
struct InvalidConfigFacts {
    reason: InvalidConfigCode,
    string_ids: Vec<StringId>,
}

struct TestDiagnostics(CompactDiagnosticBagForTest);

impl std::fmt::Debug for TestDiagnostics {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let codes = self
            .0
            .views()
            .map(|diagnostic| diagnostic.descriptor().code)
            .collect::<Vec<_>>();
        formatter.debug_list().entries(codes).finish()
    }
}

impl std::ops::Deref for TestDiagnostics {
    type Target = CompactDiagnosticBagForTest;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

fn test_diagnostics(diagnostics: Vec<DiagnosticDraft>) -> TestDiagnostics {
    TestDiagnostics(compact_bag_for_test(
        DiagnosticBag::from_diagnostics(diagnostics),
        None,
    ))
}

fn first_invalid_facts(diagnostics: &TestDiagnostics) -> InvalidConfigFacts {
    let diagnostic = diagnostics
        .first()
        .expect("expected at least one diagnostic");
    let facts = diagnostic
        .family_view::<InvalidConfigView>()
        .expect("expected an InvalidConfig family view");
    InvalidConfigFacts {
        reason: facts.reason,
        string_ids: diagnostic.string_ids().to_vec(),
    }
}

/// Resolve the diagnostic's ordered string facts so tests can compare them to literal text.
fn resolved_fact_strings<'a>(
    facts: &InvalidConfigFacts,
    string_table: &'a StringTable,
) -> Vec<&'a str> {
    facts
        .string_ids
        .iter()
        .map(|id| string_table.resolve(*id))
        .collect()
}

/// A schema with one record field `site` whose node declares `title` and a closed `channel`.
///
/// Each test rebuilds the schema so the case controls the node's unknown-field policy itself.
fn site_record_schema(unknown_fields: UnknownFieldPolicy) -> ConfigSchema {
    let mut schema = ConfigSchema::new("test record", UnknownFieldPolicy::Reject);
    let site_node = schema
        .add_node("site record", unknown_fields)
        .expect("schema is unfrozen");
    let root = schema.root();

    schema
        .register_field(root, ConfigSchemaField::record("site", site_node))
        .expect("schema is unfrozen");
    schema
        .register_field(site_node, ConfigSchemaField::string("title"))
        .expect("schema is unfrozen");
    schema
        .register_field(
            site_node,
            ConfigSchemaField::closed_string("channel", &["alpha", "beta"]),
        )
        .expect("schema is unfrozen");

    schema
}

fn site_field(schema: &ConfigSchema) -> &ConfigSchemaField {
    root_field(schema, 0)
}

fn root_field(schema: &ConfigSchema, index: usize) -> &ConfigSchemaField {
    schema.field(schema.node(schema.root()).field_ids()[index])
}

// -------------------------
//  Nested Record Validation
// -------------------------

#[test]
fn validates_nested_record_fields_recursively() {
    let schema = site_record_schema(UnknownFieldPolicy::Reject);
    let mut string_table = StringTable::new();

    let (validated, errors) = validate_field(
        &schema,
        site_field(&schema),
        &record(vec![
            ("title", text("Moth docs")),
            ("channel", text("alpha")),
        ]),
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    let site_fields = validated_record(validated.as_ref().expect("the record should validate"));
    assert_eq!(site_fields[0].0, "title");
    assert_eq!(validated_string(site_fields[0].1), "Moth docs");
    assert_eq!(site_fields[1].0, "channel");
    assert_eq!(validated_string(site_fields[1].1), "alpha");
}

#[test]
fn rejects_wrong_record_shape_on_record_field() {
    let schema = site_record_schema(UnknownFieldPolicy::Reject);
    let mut string_table = StringTable::new();

    let (validated, errors) =
        validate_field(&schema, site_field(&schema), &int(3), &mut string_table);

    assert!(
        validated.is_none(),
        "a non-record value must not validate as a record"
    );
    assert_eq!(
        first_invalid_facts(&errors).reason,
        InvalidConfigCode::InvalidConfigValueShape,
        "unexpected diagnostics: {errors:?}"
    );
}

#[test]
fn rejects_shape_failure_inside_nested_record() {
    let schema = site_record_schema(UnknownFieldPolicy::Preserve);
    let mut string_table = StringTable::new();

    let (validated, errors) = validate_field(
        &schema,
        site_field(&schema),
        &record(vec![("title", int(7))]),
        &mut string_table,
    );

    assert!(
        validated.is_none(),
        "a nested string field must reject an int"
    );
    assert_eq!(
        first_invalid_facts(&errors).reason,
        InvalidConfigCode::InvalidConfigValueShape,
        "unexpected diagnostics: {errors:?}"
    );
}

// -------------------------
//  Unknown-Field Policy
// -------------------------

#[test]
fn rejects_unknown_field_in_closed_record() {
    let schema = site_record_schema(UnknownFieldPolicy::Reject);
    let mut string_table = StringTable::new();

    let (validated, errors) = validate_field(
        &schema,
        site_field(&schema),
        &record(vec![("title", text("Moth docs")), ("mystery", text("?"))]),
        &mut string_table,
    );

    assert!(
        validated.is_none(),
        "a closed record must reject unknown fields"
    );
    assert_eq!(
        first_invalid_facts(&errors).reason,
        InvalidConfigCode::UnknownRecordField,
        "unexpected diagnostics: {errors:?}"
    );
}

#[test]
fn allows_undeclared_data_in_an_open_record() {
    let schema = site_record_schema(UnknownFieldPolicy::Preserve);
    let mut string_table = StringTable::new();

    let (validated, errors) = validate_field(
        &schema,
        site_field(&schema),
        &record(vec![
            ("title", text("Moth docs")),
            ("mystery", text("kept")),
        ]),
        &mut string_table,
    );

    assert!(
        errors.is_empty(),
        "the open record should accept the undeclared field: {errors:?}"
    );
    let site_fields =
        validated_record(validated.as_ref().expect("the open record should validate"));
    assert_eq!(site_fields.len(), 1);
    assert_eq!(site_fields[0].0, "title");
}

#[test]
fn converts_concrete_templates_to_declared_string_fields() {
    let schema = site_record_schema(UnknownFieldPolicy::Preserve);
    let mut string_table = StringTable::new();
    for piece in [
        OwnedFoldedString::Text("hello world".to_owned()),
        OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Text("hello ".to_owned()),
            OwnedFoldedStringPiece::Text("world".to_owned()),
        ]),
    ] {
        let template = PublicFoldedValue::ConstTemplate {
            template: Box::new(PublicConstTemplate {
                kind: PublicConstTemplateKind::Wrapper,
                output: TemplateOutput::Text,
                receivers: Vec::new(),
                pieces: vec![PublicConstTemplatePiece::Text(piece)],
                folded_provenance: Default::default(),
            }),
            folded: None,
        };

        let (validated, errors) = validate_field(
            &schema,
            site_field(&schema),
            &record(vec![("title", template.clone()), ("greeting", template)]),
            &mut string_table,
        );

        assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
        let fields = validated_record(validated.as_ref().expect("the open record should validate"));
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].0, "title");
        assert_eq!(validated_string(fields[0].1), "hello world");
    }
}

#[test]
fn rejects_unresolved_templates_in_open_schema_nodes() {
    let schema = site_record_schema(UnknownFieldPolicy::Preserve);
    let mut string_table = StringTable::new();
    let template = PublicFoldedValue::ConstTemplate {
        template: Box::new(PublicConstTemplate {
            kind: PublicConstTemplateKind::Wrapper,
            output: TemplateOutput::Text,
            receivers: vec![SlotReceiver {
                key: PublicTemplateSlotKey::Named("title".to_owned()),
                output: TemplateOutput::Text,
                consumes_value: true,
                replay_condition: None,
            }],
            pieces: vec![PublicConstTemplatePiece::Slot(PublicConstTemplateSlot {
                key: PublicTemplateSlotKey::Named("title".to_owned()),
                default: None,
            })],
            folded_provenance: Default::default(),
        }),
        folded: None,
    };

    let (validated, errors) = validate_field(
        &schema,
        site_field(&schema),
        &record(vec![("card", template)]),
        &mut string_table,
    );

    assert!(validated.is_none());
    assert_eq!(
        first_invalid_facts(&errors).reason,
        InvalidConfigCode::InvalidConfigValueShape
    );
}

// -------------------------
//  Required Fields and Defaults
// -------------------------

#[test]
fn rejects_missing_required_record_field() {
    let mut schema = ConfigSchema::new("test record", UnknownFieldPolicy::Reject);
    let project_node = schema
        .add_node("project record", UnknownFieldPolicy::Preserve)
        .expect("schema is unfrozen");

    schema
        .register_field(
            schema.root(),
            ConfigSchemaField::record("project", project_node),
        )
        .expect("schema is unfrozen");
    schema
        .register_field(project_node, ConfigSchemaField::string("name").required())
        .expect("schema is unfrozen");

    let mut string_table = StringTable::new();

    let (validated, errors) = validate_field(
        &schema,
        root_field(&schema, 0),
        &record(vec![("version", text("1.0"))]),
        &mut string_table,
    );

    assert!(
        validated.is_none(),
        "a record without its required field must fail"
    );
    assert_eq!(
        first_invalid_facts(&errors).reason,
        InvalidConfigCode::MissingRequiredRecordField,
        "unexpected diagnostics: {errors:?}"
    );
}

#[test]
fn contributes_schema_default_for_omitted_optional_field() {
    let mut schema = ConfigSchema::new("test record", UnknownFieldPolicy::Reject);
    let site_node = schema
        .add_node("site record", UnknownFieldPolicy::Reject)
        .expect("schema is unfrozen");

    schema
        .register_field(schema.root(), ConfigSchemaField::record("site", site_node))
        .expect("schema is unfrozen");
    schema
        .register_field(site_node, ConfigSchemaField::string("title"))
        .expect("schema is unfrozen");
    schema
        .register_field(
            site_node,
            ConfigSchemaField::string("channel").default(text("alpha")),
        )
        .expect("schema is unfrozen");

    let mut string_table = StringTable::new();

    let (validated, errors) = validate_field(
        &schema,
        root_field(&schema, 0),
        &record(vec![("title", text("Moth docs"))]),
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    let site_fields = validated_record(validated.as_ref().expect("the record should validate"));
    assert_eq!(
        site_fields.len(),
        2,
        "the schema default must join the record"
    );
    assert_eq!(site_fields[1].0, "channel");
    assert_eq!(validated_string(site_fields[1].1), "alpha");
}

// -------------------------
//  Closed Domains and Optionals
// -------------------------

#[test]
fn enforces_closed_string_domain_inside_record() {
    let schema = site_record_schema(UnknownFieldPolicy::Preserve);
    let mut string_table = StringTable::new();

    let (validated, errors) = validate_field(
        &schema,
        site_field(&schema),
        &record(vec![("channel", text("gamma"))]),
        &mut string_table,
    );

    assert!(
        validated.is_none(),
        "a value outside the closed domain must fail"
    );
    let facts = first_invalid_facts(&errors);
    assert_eq!(
        facts.reason,
        InvalidConfigCode::InvalidConfigValueShape,
        "expected a value-shape diagnostic: {errors:?}"
    );
    assert_eq!(
        string_table.resolve(facts.string_ids[0]),
        "one of: \"alpha\", \"beta\"",
        "closed-domain failures must report the allowed set"
    );
}

#[test]
fn accepts_optional_none_and_bare_values() {
    let mut schema = ConfigSchema::new("test record", UnknownFieldPolicy::Reject);
    let root = schema.root();

    schema
        .register_field(
            root,
            ConfigSchemaField::optional("origin", ConfigFieldShape::String),
        )
        .expect("schema is unfrozen");

    let mut string_table = StringTable::new();

    // An authored `none` stays absent.
    let (validated, errors) = validate_field(
        &schema,
        root_field(&schema, 0),
        &PublicFoldedValue::OptionNone,
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert!(
        matches!(validated, Some(ValidatedConfigValue::OptionNone)),
        "an authored none must validate as absent, got {validated:?}"
    );

    // A bare string is accepted as a present optional.
    let (validated, errors) = validate_field(
        &schema,
        root_field(&schema, 0),
        &text("https://moth.dev"),
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(
        validated_string(validated.as_ref().expect("the bare value should validate")),
        "https://moth.dev"
    );
}

#[test]
fn rejects_a_scalar_for_a_string_collection() {
    let mut schema = ConfigSchema::new("test record", UnknownFieldPolicy::Reject);
    let root = schema.root();

    schema
        .register_field(root, ConfigSchemaField::string_collection("folders"))
        .expect("schema is unfrozen");

    let mut string_table = StringTable::new();
    let folders_field = root_field(&schema, 0);

    let (validated, errors) =
        validate_field(&schema, folders_field, &text("lib"), &mut string_table);
    assert!(validated.is_none());
    assert_eq!(
        first_invalid_facts(&errors).reason,
        InvalidConfigCode::InvalidConfigValueShape,
        "unexpected diagnostics: {errors:?}"
    );

    let (validated, errors) = validate_field(
        &schema,
        folders_field,
        &PublicFoldedValue::Collection(vec![text("lib"), text("packages")]),
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    match validated {
        Some(ValidatedConfigValue::Collection(values)) => {
            assert_eq!(
                values.iter().map(validated_string).collect::<Vec<_>>(),
                vec!["lib", "packages"]
            )
        }
        other => panic!("expected a validated string collection, got {other:?}"),
    }
}

#[test]
fn rejects_int_element_in_string_collection_with_shape_reason() {
    let mut schema = ConfigSchema::new("test record", UnknownFieldPolicy::Reject);
    let root = schema.root();

    schema
        .register_field(root, ConfigSchemaField::string_collection("folders"))
        .expect("schema is unfrozen");

    let mut string_table = StringTable::new();

    let (validated, errors) = validate_field(
        &schema,
        root_field(&schema, 0),
        &PublicFoldedValue::Collection(vec![text("lib"), int(3)]),
        &mut string_table,
    );

    assert!(
        validated.is_none(),
        "an int element must fail the collection"
    );
    assert_eq!(
        first_invalid_facts(&errors).reason,
        InvalidConfigCode::InvalidConfigValueShape,
        "unexpected diagnostics: {errors:?}"
    );
    assert_eq!(
        errors.len(),
        1,
        "generic collection failures report one shape diagnostic"
    );
}

#[test]
fn accepts_int_collection_and_nested_optional_elements() {
    let mut schema = ConfigSchema::new("test record", UnknownFieldPolicy::Reject);
    let root = schema.root();

    schema
        .register_field(
            root,
            ConfigSchemaField::collection(
                "counts",
                ConfigFieldShape::FixedScalar(FixedScalar::I32),
            ),
        )
        .expect("schema is unfrozen");
    schema
        .register_field(
            root,
            ConfigSchemaField::collection(
                "maybe_titles",
                ConfigFieldShape::Optional(Box::new(ConfigFieldShape::String)),
            ),
        )
        .expect("schema is unfrozen");

    let mut string_table = StringTable::new();
    let counts_field = root_field(&schema, 0);
    let titles_field = root_field(&schema, 1);

    let (validated, errors) = validate_field(
        &schema,
        counts_field,
        &PublicFoldedValue::Collection(vec![int(1), int(2)]),
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    match validated {
        Some(ValidatedConfigValue::Collection(values)) => {
            assert_eq!(
                values,
                vec![
                    ValidatedConfigValue::FixedScalar(
                        FixedScalarValue::signed(FixedScalar::I32, 1).expect("one fits I32"),
                    ),
                    ValidatedConfigValue::FixedScalar(
                        FixedScalarValue::signed(FixedScalar::I32, 2).expect("two fits I32"),
                    ),
                ]
            )
        }
        other => panic!("expected a validated int collection, got {other:?}"),
    }

    let (validated, errors) = validate_field(
        &schema,
        titles_field,
        &PublicFoldedValue::Collection(vec![text("home"), PublicFoldedValue::OptionNone]),
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    match validated {
        Some(ValidatedConfigValue::Collection(values)) => {
            assert_eq!(validated_string(&values[0]), "home");
            assert!(matches!(values[1], ValidatedConfigValue::OptionNone));
        }
        other => panic!("expected optional string collection elements, got {other:?}"),
    }
}

// -------------------------
//  Grouped Project Record Application
// -------------------------
fn apply_result(result: Result<(), ConfigApplyError>) -> Result<(), Vec<DiagnosticDraft>> {
    match result {
        Ok(()) => Ok(()),
        Err(ConfigApplyError::Diagnostics(errors)) => Err(errors),
        Err(ConfigApplyError::FixedOnlyInput(error)) => Err(vec![error]),
        Err(ConfigApplyError::Compiler(error)) => panic!("{}", error.message),
    }
}

/// Run the production entry point over hand-built folded declarations against the real
/// mandatory-core schema surface.
///
/// Returns the applied config and the collected diagnostics so each case asserts both sides
/// of the grouped-record dispatch: what validates and what reaches `Config`.
fn validate_and_apply(
    declarations: Vec<(&str, PublicFoldedValue)>,
    string_table: &mut StringTable,
) -> (Config, TestDiagnostics) {
    let surface = BuilderSurface::with_mandatory_core();

    validate_and_apply_with_surface(declarations, &surface, string_table)
}

/// Fold hand-built declarations into the compiled source shape the production entry point reads.
fn folded_source(
    declarations: Vec<(&str, PublicFoldedValue)>,
    string_table: &mut StringTable,
) -> CompiledConfigSource {
    CompiledConfigSource {
        declarations: declarations
            .into_iter()
            .map(|(name, value)| FoldedConfigDeclaration {
                name: string_table.intern(name),
                fields: match value {
                    PublicFoldedValue::Record(fields) => Some(
                        fields
                            .into_iter()
                            .map(|field| FoldedConfigField {
                                name: field.name,
                                span: None,
                                value: field.value,
                                type_identity: field.type_identity,
                            })
                            .collect(),
                    ),
                    _ => None,
                },
                span: None,
                name_span: None,
            })
            .collect(),
        external_package_declarations: Vec::new(),
        resolution_records: Vec::new(),
        project_field_dependencies: Vec::new(),
    }
}

/// Run the production entry point over hand-built folded declarations against one builder
/// surface, so html-section cases can use the HTML builder's registered schemas.
fn validate_and_apply_with_surface(
    declarations: Vec<(&str, PublicFoldedValue)>,
    surface: &BuilderSurface,
    string_table: &mut StringTable,
) -> (Config, TestDiagnostics) {
    let source = folded_source(declarations, string_table);
    let mut config = Config::new(PathBuf::from("project"));

    match apply_result(validate_and_apply_config_declarations(
        &mut config,
        &source,
        &surface.config_schemas,
        string_table,
    )) {
        Ok(()) => (config, test_diagnostics(Vec::new())),

        Err(errors) => (config, test_diagnostics(errors)),
    }
}

#[test]
fn applies_grouped_project_record_to_config_fields() {
    let mut string_table = StringTable::new();

    let (config, errors) = validate_and_apply(
        vec![(
            "project",
            record(vec![
                ("name", text("docs")),
                ("version", text("1.2.3")),
                ("author", text("Ada")),
                ("license", text("MIT")),
                ("template_const_loop_iteration_limit", int(500)),
            ]),
        )],
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.project_name, "docs");
    assert_eq!(config.version, Some("1.2.3".to_owned()));
    assert_eq!(config.author, Some("Ada".to_owned()));
    assert_eq!(config.license, Some("MIT".to_owned()));
    assert_eq!(config.template_const_loop_iteration_limit, 500);

    // Synthetic declarations carry no authored spans, so validation must not fabricate them.
    for field_name in [
        "name",
        "version",
        "author",
        "license",
        "template_const_loop_iteration_limit",
    ] {
        assert!(
            config.setting_span(field_name).is_none(),
            "field '{field_name}' should not fabricate a setting span"
        );
    }
}

#[test]
fn omitted_optional_project_metadata_stays_absent() {
    let mut string_table = StringTable::new();

    let (config, errors) = validate_and_apply(
        vec![("project", record(vec![("name", text("docs"))]))],
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.project_name, "docs");
    assert_eq!(config.version, None);
    assert_eq!(config.author, None);
    assert_eq!(config.license, None);
    assert!(config.setting_span("version").is_none());
    assert!(config.setting_span("author").is_none());
    assert!(config.setting_span("license").is_none());
    assert!(
        config
            .setting_span("template_const_loop_iteration_limit")
            .is_none()
    );
}

#[test]
fn omitted_grouped_project_name_is_not_a_schema_error() {
    let mut string_table = StringTable::new();

    let (config, errors) = validate_and_apply(
        vec![("project", record(vec![("version", text("1.2.3"))]))],
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.project_name, "");
    assert_eq!(config.version, Some("1.2.3".to_owned()));
}

#[test]
fn rejects_wrong_shape_inside_grouped_project_record() {
    let mut string_table = StringTable::new();

    let (config, errors) = validate_and_apply(
        vec![("project", record(vec![("name", int(5))]))],
        &mut string_table,
    );

    let facts = first_invalid_facts(&errors);
    assert_eq!(facts.reason, InvalidConfigCode::InvalidConfigValueShape);
    assert_eq!(string_table.resolve(facts.string_ids[0]), "a string value");
    assert_eq!(
        config.project_name, "",
        "a rejected record field must not apply to the config"
    );
}

#[test]
fn rejects_legacy_flat_project_selector_on_file_root() {
    let mut string_table = StringTable::new();

    let (_, errors) = validate_and_apply(vec![("project", text("html"))], &mut string_table);
    let facts = first_invalid_facts(&errors);
    assert_eq!(facts.reason, InvalidConfigCode::InvalidConfigValueShape);
    assert_eq!(string_table.resolve(facts.string_ids[0]), "a record value");
}

#[test]
fn keeps_earlier_helper_records_private_from_project_settings() {
    let mut string_table = StringTable::new();

    let (config, errors) = validate_and_apply(
        vec![
            ("project_metadata", record(vec![("channel", text("alpha"))])),
            (
                "project",
                record(vec![("name", text("docs")), ("author", text("Ada"))]),
            ),
        ],
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.project_name, "docs");
    assert_eq!(config.author.as_deref(), Some("Ada"));
}

#[test]
fn formerly_flat_names_are_private_helpers() {
    let mut string_table = StringTable::new();
    let surface = html_builder_surface();
    let config = apply_authored_config(
        r#"
dev_folder #= "private-preview"
output_folder #= "private-release"
package_folders #= ["lib"]
project_name #= "Private helper"

project #= (
    name = "docs",
    author = project_name,
)
"#,
        &surface,
        &mut string_table,
    );

    assert_eq!(config.project_name, "docs");
    assert_eq!(config.author.as_deref(), Some("Private helper"));
    assert_eq!(config.output_roots.dev_output.as_deref(), Some("_dev"));
    assert_eq!(
        config.output_roots.release_output.as_deref(),
        Some("_release")
    );
}

// -------------------------
//  Grouped HTML Section Application
// -------------------------

/// The HTML builder surface whose closed section schema owns the grouped `html` record.
fn html_builder_surface() -> BuilderSurface {
    HtmlProjectBuilder::new().frontend_surface()
}

#[test]
fn applies_grouped_html_section_to_generic_builder_settings() {
    let mut string_table = StringTable::new();
    let surface = html_builder_surface();

    let (config, errors) = validate_and_apply_with_surface(
        with_required_project(vec![(
            "html",
            record(vec![
                ("origin", text("/docs")),
                ("page_url_style", text("no_trailing_slash")),
                ("redirect_index_html", PublicFoldedValue::Bool(false)),
                ("html_lang", text("en-GB")),
                ("html_inject_core_css", PublicFoldedValue::Bool(false)),
            ]),
        )]),
        &surface,
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");

    // Values are keyed by their section and registered field name.
    assert_eq!(
        config.builder_settings.string("html", "origin"),
        Some("/docs")
    );
    assert_eq!(
        config.builder_settings.string("html", "page_url_style"),
        Some("no_trailing_slash")
    );
    assert_eq!(
        config.builder_settings.bool("html", "redirect_index_html"),
        Some(false)
    );
    assert_eq!(
        config.builder_settings.string("html", "html_lang"),
        Some("en-GB")
    );
    assert_eq!(
        config.builder_settings.bool("html", "html_inject_core_css"),
        Some(false)
    );
    assert_eq!(
        config.builder_settings.string("html", "html_title_prefix"),
        None
    );

    // The HTML reader consumes only its own section of the generic settings store.
    let site_config = {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
        parse_html_site_config(&config, &mut diagnostic_strings)
    }
    .expect("section should drive site config");
    assert_eq!(site_config.origin, "/docs");
    assert_eq!(site_config.page_url_style, PageUrlStyle::NoTrailingSlash);
    assert!(!site_config.redirect_index_html);

    // Synthetic declarations carry no authored spans, so their builder diagnostics have no
    // primary source site.
    let diagnostic = {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
        config.builder_config_diagnostic(
            "html",
            "origin",
            InvalidConfigReason::EmptyProjectSetting,
            &mut diagnostic_strings,
        )
    };
    assert!(
        diagnostic.primary_span().is_none(),
        "synthetic builder settings must not fabricate a source location"
    );
}

#[test]
fn rejects_unknown_field_in_closed_grouped_html_section() {
    let mut string_table = StringTable::new();
    let surface = html_builder_surface();

    let (config, errors) = validate_and_apply_with_surface(
        with_required_project(vec![(
            "html",
            record(vec![("origin", text("/docs")), ("custom_key", text("no"))]),
        )]),
        &surface,
        &mut string_table,
    );

    let facts = first_invalid_facts(&errors);
    assert_eq!(facts.reason, InvalidConfigCode::UnknownRecordField);
    assert_eq!(string_table.resolve(facts.string_ids[0]), "html section");
    assert_eq!(string_table.resolve(facts.string_ids[1]), "custom_key");

    // The rejected section applies nothing.
    assert_eq!(config.builder_settings.string("html", "origin"), None);
}

#[test]
fn former_top_level_builder_names_are_private_helpers() {
    let mut string_table = StringTable::new();
    let surface = html_builder_surface();
    let (config, errors) = validate_and_apply_with_surface(
        with_required_project(vec![
            ("origin", text("/moth")),
            ("redirect_index_html", PublicFoldedValue::Bool(false)),
        ]),
        &surface,
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.builder_settings.string("html", "origin"), None);
}

#[test]
fn omitted_html_builder_section_applies_schema_defaults() {
    let mut string_table = StringTable::new();
    let surface = html_builder_surface();

    let (config, errors) =
        validate_and_apply_with_surface(with_required_project(vec![]), &surface, &mut string_table);

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.output_roots.dev_output.as_deref(), Some("_dev"));
    assert_eq!(
        config.output_roots.release_output.as_deref(),
        Some("_release")
    );
}

#[test]
fn skips_grouped_html_section_when_no_builder_registered_it() {
    let mut string_table = StringTable::new();

    let (config, errors) = validate_and_apply(
        with_required_project(vec![("html", record(vec![("origin", text("/docs"))]))]),
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.builder_settings.string("html", "origin"), None);
    assert_eq!(
        config.builder_settings.bool("html", "redirect_index_html"),
        None
    );
}

#[test]
fn applies_authored_grouped_html_section_from_compiled_config_source() {
    let mut string_table = StringTable::new();
    let surface = html_builder_surface();
    let config = apply_authored_config(
        "project #= (\n    name = \"docs\",\n)\n\nhtml #= (\n    origin = \"/docs\",\n    html_lang = \"en-GB\",\n    dev_output = \"site/dev\",\n)\n",
        &surface,
        &mut string_table,
    );

    assert_eq!(
        config.builder_settings.string("html", "origin"),
        Some("/docs")
    );
    assert_eq!(
        config.builder_settings.string("html", "html_lang"),
        Some("en-GB")
    );
    assert_eq!(config.output_roots.dev_output.as_deref(), Some("site/dev"));
}

#[test]
fn named_setting_shape_diagnostics_keep_an_authored_location() {
    let surface = html_builder_surface();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let inputs = BuildConfigInputSet::new();
    let mut globals = BuilderConfigGlobalSet::new();
    globals
        .insert(
            BuildInputName::new("setting").expect("valid input name"),
            PrimitiveBuildValue::String("configured".to_owned()),
        )
        .expect("valid builder global");

    for (source_code, configured) in [
        ("project #= \"docs\"\nhtml #= \"site\"\n", false),
        (
            "$config\nsetting #String\nproject #= setting\nhtml #= setting\n",
            true,
        ),
    ] {
        let mut string_table = StringTable::new();
        let compiled = compile_config_source(
            ConfigCompilationRequest {
                authored_path: Path::new("project/@config.moth"),
                file_id: SourceId::COMPILATION_ROOT,
                source_code,
                style_directives: &style_directives,
                binding_packages: &surface.binding_packages,
                build_config_inputs: &inputs,
                builder_config_globals: &globals,
            },
            &mut string_table,
        )
        .result
        .expect("non-record settings should reach schema validation");
        let expected_spans = ["project", "html"].map(|name| {
            let declaration = compiled
                .declarations
                .iter()
                .find(|declaration| string_table.resolve(declaration.name) == name)
                .expect("the named setting should retain its folded declaration");
            if configured {
                assert!(declaration.span.is_none());
                declaration.name_span.expect("authored setting name")
            } else {
                declaration.span.expect("authored folded value")
            }
        });

        let mut config = Config::new(PathBuf::from("project"));
        let errors = test_diagnostics(
            apply_result(validate_and_apply_config_declarations(
                &mut config,
                &compiled,
                &surface.config_schemas,
                &mut string_table,
            ))
            .expect_err("named settings must reject non-record values"),
        );
        assert_eq!(errors.len(), expected_spans.len());
        for (diagnostic, expected_span) in errors.views().zip(expected_spans) {
            let facts = diagnostic
                .family_view::<InvalidConfigView>()
                .expect("the shape diagnostic should retain typed config facts");
            assert_eq!(facts.reason, InvalidConfigCode::InvalidConfigValueShape);
            assert!(
                matches!(diagnostic.primary_site(), SiteRef::Local(span) if span == expected_span)
            );
        }
    }
}

#[test]
fn typed_template_config_settings_report_ordinary_value_diagnostics() {
    let surface = html_builder_surface();
    let style_directives = StyleDirectiveRegistry::built_ins();
    for (settings, reason) in [
        (
            "project #= (name = \"authored\", metadata = frame)",
            InvalidConfigCode::UnknownRecordField,
        ),
        (
            "project #= (name = frame)",
            InvalidConfigCode::InvalidConfigValueShape,
        ),
        (
            "html #= (html_lang = frame)",
            InvalidConfigCode::InvalidConfigValueShape,
        ),
    ] {
        let mut strings = StringTable::new();
        let source = format!("frame #[8 Char] = [:[from]]\n{settings}\n");
        let compiled = compile_config_source(
            ConfigCompilationRequest {
                authored_path: Path::new("project/@config.moth"),
                file_id: SourceId::COMPILATION_ROOT,
                source_code: &source,
                style_directives: &style_directives,
                binding_packages: &surface.binding_packages,
                build_config_inputs: &Default::default(),
                builder_config_globals: &Default::default(),
            },
            &mut strings,
        );
        let span_builder = compiled.span_builder;
        let file_id = compiled.file_id;
        let compiled = compiled
            .result
            .expect("typed template settings project like any other value");
        let errors = test_diagnostics(
            apply_result(validate_and_apply_config_declarations(
                &mut Config::new(PathBuf::from("project")),
                &compiled,
                &surface.config_schemas,
                &mut strings,
            ))
            .expect_err("authored settings must not fall back to defaults"),
        );
        assert_eq!(errors.len(), 1);
        let error = errors.views().next().expect("one diagnostic");
        assert_eq!(error.descriptor().code, "MOTH-CONFIG-0001");
        assert_eq!(
            error.family_view::<InvalidConfigView>().unwrap().reason,
            reason
        );
        let SiteRef::Local(span) = error.primary_site() else {
            panic!("diagnostic must point to the typed field value");
        };
        let span = span.resolve_with(span_builder.resolver_for(file_id));
        assert_eq!(&source[span.start() as usize..span.end() as usize], "frame");
    }
}

// -------------------------
//  Grouped HTML Output Roots
// -------------------------

#[test]
fn grouped_html_section_omitted_output_fields_take_schema_defaults() {
    let mut string_table = StringTable::new();
    let surface = html_builder_surface();

    let (config, errors) = validate_and_apply_with_surface(
        with_required_project(vec![("html", record(vec![("origin", text("/docs"))]))]),
        &surface,
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.output_roots.dev_output.as_deref(), Some("_dev"));
    assert_eq!(
        config.output_roots.release_output.as_deref(),
        Some("_release")
    );
}

#[test]
fn applies_custom_grouped_html_output_roots_to_output_roots() {
    let mut string_table = StringTable::new();
    let surface = html_builder_surface();

    let (config, errors) = validate_and_apply_with_surface(
        with_required_project(vec![(
            "html",
            record(vec![
                ("dev_output", text("site/dev")),
                ("release_output", text("site/public")),
            ]),
        )]),
        &surface,
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.output_roots.dev_output.as_deref(), Some("site/dev"));
    assert_eq!(
        config.output_roots.release_output.as_deref(),
        Some("site/public")
    );
}

#[test]
fn grouped_html_output_roots_drive_directory_output_settings() {
    let _project_root = tempfile::tempdir().expect("should create project root");
    let project_root = _project_root.path().to_path_buf();
    let mut string_table = StringTable::new();
    let surface = html_builder_surface();

    let (mut config, errors) = validate_and_apply_with_surface(
        with_required_project(vec![(
            "html",
            record(vec![
                ("dev_output", text("_site/dev")),
                ("release_output", text("_site/public")),
            ]),
        )]),
        &surface,
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");

    config.entry_dir = project_root.clone();

    let settings = validate_directory_output_settings(&config, &mut string_table)
        .expect("custom grouped output roots should validate");

    assert_eq!(settings.dev.relative_path, PathBuf::from("_site/dev"));
    assert_eq!(
        settings.release.resolved_path,
        project_root.join("_site/public")
    );
}

#[test]
fn rejects_parent_traversal_in_grouped_html_output_root() {
    let mut string_table = StringTable::new();
    let surface = html_builder_surface();

    let (config, errors) = validate_and_apply_with_surface(
        with_required_project(vec![(
            "html",
            record(vec![("dev_output", text("../outside"))]),
        )]),
        &surface,
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(
        config.output_roots.dev_output.as_deref(),
        Some("../outside")
    );

    let output_errors = validate_directory_output_settings(&config, &mut string_table)
        .expect_err("a parent-traversing output root must be rejected");

    let output_errors = test_diagnostics(output_errors);
    let facts = first_invalid_facts(&output_errors);
    assert_eq!(
        facts.reason,
        InvalidConfigCode::InvalidOutputFolderParentDirectorySegmentWithFolder
    );
    assert_eq!(string_table.resolve(facts.string_ids[0]), "../outside");
}

#[test]
fn rejects_empty_grouped_html_output_root() {
    let mut string_table = StringTable::new();
    let surface = html_builder_surface();

    let (config, errors) = validate_and_apply_with_surface(
        with_required_project(vec![("html", record(vec![("dev_output", text(""))]))]),
        &surface,
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.output_roots.dev_output.as_deref(), Some(""));

    let output_errors = validate_directory_output_settings(&config, &mut string_table)
        .expect_err("an empty output root must be rejected");
    let output_errors = test_diagnostics(output_errors);
    let facts = first_invalid_facts(&output_errors);
    assert_eq!(facts.reason, InvalidConfigCode::InvalidOutputFolderEmpty);
    assert_eq!(
        resolved_fact_strings(&facts, &string_table),
        vec!["dev_output"],
        "an empty folder reports its setting key but no folder fact"
    );
}

#[test]
fn rejects_absolute_and_visible_grouped_html_output_roots_with_their_folder_facts() {
    // WHAT: both lexical rejections carry the exact authored folder spelling.
    // WHY: output folders are config text, not host paths. A Windows-style authored separator must
    //      read back exactly, so the author can find the setting they wrote.
    let cases = [
        (
            "/absolute/path",
            InvalidConfigCode::InvalidOutputFolderAbsolutePathWithFolder,
        ),
        (
            "generated\\site",
            InvalidConfigCode::InvalidOutputFolderVisiblePathWithFolder,
        ),
    ];

    for (authored_folder, expected_code) in cases {
        let mut string_table = StringTable::new();
        let surface = html_builder_surface();
        let (config, errors) = validate_and_apply_with_surface(
            with_required_project(vec![(
                "html",
                record(vec![("dev_output", text(authored_folder))]),
            )]),
            &surface,
            &mut string_table,
        );
        assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");

        let output_errors = validate_directory_output_settings(&config, &mut string_table)
            .expect_err("an unsafe output root must be rejected");
        let output_errors = test_diagnostics(output_errors);
        let facts = first_invalid_facts(&output_errors);
        assert_eq!(facts.reason, expected_code);
        assert_eq!(
            resolved_fact_strings(&facts, &string_table),
            vec![authored_folder, "dev_output"],
            "an unsafe folder reports its authored spelling and its setting key"
        );
    }
}

#[test]
fn rejects_identical_dev_and_release_output_folders_with_both_facts() {
    // WHAT: both facts are the authored dev and release spellings, even when two different
    //       spellings parse to one output identity.
    // WHY: the author needs to see which two settings collide. Portable parsing treats `\` as a
    //       separator on every host, so `generated\_site` and `generated/_site` share an output
    //       identity while remaining distinct config text.
    let cases = [
        ("output", "output"),
        ("generated\\_site", "generated\\_site"),
        ("generated\\_site", "generated/_site"),
    ];

    for (dev_spelling, release_spelling) in cases {
        let mut string_table = StringTable::new();
        let surface = html_builder_surface();
        let (config, errors) = validate_and_apply_with_surface(
            with_required_project(vec![(
                "html",
                record(vec![
                    ("dev_output", text(dev_spelling)),
                    ("release_output", text(release_spelling)),
                ]),
            )]),
            &surface,
            &mut string_table,
        );
        assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");

        let output_errors = validate_directory_output_settings(&config, &mut string_table)
            .expect_err("development and release folders must be distinct");
        let output_errors = test_diagnostics(output_errors);
        let facts = first_invalid_facts(&output_errors);
        assert_eq!(facts.reason, InvalidConfigCode::OutputFoldersNotDistinct);
        assert_eq!(
            resolved_fact_strings(&facts, &string_table),
            vec![dev_spelling, release_spelling],
            "the reason names both authored folder spellings"
        );
    }
}

#[cfg(unix)]
#[test]
fn rejects_grouped_html_output_root_symlink_outside_the_project() {
    use std::os::unix::fs::symlink;

    let _temp = tempfile::tempdir().expect("should create temp dir");
    let project_root = _temp.path().join("project");
    let outside = _temp.path().join("outside");
    std::fs::create_dir_all(&project_root).expect("should create project dir");
    std::fs::create_dir_all(&outside).expect("should create outside dir");
    symlink(&outside, project_root.join("_linked-output"))
        .expect("should create output-root symlink");

    let mut string_table = StringTable::new();
    let surface = html_builder_surface();
    let (mut config, errors) = validate_and_apply_with_surface(
        with_required_project(vec![(
            "html",
            record(vec![("dev_output", text("linked-output"))]),
        )]),
        &surface,
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    config.entry_dir = project_root;

    let output_errors = validate_directory_output_settings(&config, &mut string_table)
        .expect_err("an output-root symlink outside the project must fail");
    let output_errors = test_diagnostics(output_errors);
    let facts = first_invalid_facts(&output_errors);
    assert_eq!(
        facts.reason,
        InvalidConfigCode::InvalidOutputFolderResolvesOutsideProjectRootWithFolder
    );
    assert_eq!(string_table.resolve(facts.string_ids[0]), "linked-output");
}

#[test]
fn accepts_scalar_helper_constants() {
    let mut string_table = StringTable::new();

    let (config, errors) = validate_and_apply(
        vec![("default_channel", text("alpha")), grouped_project()],
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.project_name, "docs");
}

#[test]
fn rejects_an_invalid_moth_project_identifier() {
    let mut string_table = StringTable::new();

    let (_, errors) = validate_and_apply(
        vec![("project", record(vec![("name", text("not a package"))]))],
        &mut string_table,
    );

    let facts = first_invalid_facts(&errors);
    assert_eq!(
        facts.reason,
        InvalidConfigCode::InvalidProjectSettingValue,
        "expected a project-identifier diagnostic, got {errors:?}"
    );
    assert_eq!(
        string_table.resolve(facts.string_ids[1]),
        "a valid Moth project identifier"
    );
}

#[test]
fn rejects_unknown_project_fields_in_authored_order_without_applying_the_record() {
    let mut string_table = StringTable::new();
    let surface = BuilderSurface::with_mandatory_core();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let compiled = compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code: "$config\nnote #String = \"open\"\nproject #= (\n    name = \"docs\",\n    custom_note = note,\n    version = \"2.0\",\n    entry_root = \"src\",\n)\n",
            style_directives: &style_directives,
            binding_packages: &surface.binding_packages,
            build_config_inputs: &crate::compiler_frontend::build_config::BuildConfigInputSet::new(
            ),
            builder_config_globals:
                &crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new(),
        },
        &mut string_table,
    )
    .result
    .expect("the build-owned schema validates folded config fields");

    let project = compiled
        .declarations
        .iter()
        .find(|declaration| string_table.resolve(declaration.name) == "project")
        .expect("the project record should be present");
    let mut config = Config::new(PathBuf::from("project"));
    let errors = test_diagnostics(
        apply_result(validate_and_apply_config_declarations(
            &mut config,
            &compiled,
            &surface.config_schemas,
            &mut string_table,
        ))
        .expect_err("unknown grouped project fields must be rejected"),
    );

    let diagnostics = errors.views().collect::<Vec<_>>();
    assert_eq!(diagnostics.len(), 2);
    for (diagnostic, (name, field_index)) in diagnostics
        .into_iter()
        .zip([("custom_note", 1), ("entry_root", 3)])
    {
        let facts = diagnostic
            .family_view::<InvalidConfigView>()
            .expect("the unknown field should retain typed config facts");
        assert_eq!(facts.reason, InvalidConfigCode::UnknownRecordField);
        let strings = diagnostic
            .string_ids()
            .iter()
            .copied()
            .map(|id| string_table.resolve(id))
            .collect::<Vec<_>>();
        assert_eq!(strings, ["project record", name]);
        let span = project.fields.as_ref().unwrap()[field_index]
            .span
            .expect("the field should retain its authored initializer span");
        assert!(matches!(diagnostic.primary_site(), SiteRef::Local(site) if site == span));
    }
    assert!(config.project_name.is_empty());
    assert_eq!(config.version, None);
    assert!(config.setting_spans.is_empty());
}

#[test]
fn applies_direct_project_config_global_through_validation() {
    let mut string_table = StringTable::new();
    let surface = BuilderSurface::with_mandatory_core();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let mut globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    globals
        .insert(
            crate::compiler_frontend::build_config::BuildInputName::new("version")
                .expect("version is a valid build input name"),
            crate::compiler_frontend::build_config::PrimitiveBuildValue::String(
                "builder".to_owned(),
            ),
        )
        .expect("builder global name should be platform-neutral");
    let compiled = compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code: "$config\nversion #String\nproject #= (\n    name = \"docs\",\n    version = version,\n)\n",
            style_directives: &style_directives,
            binding_packages: &surface.binding_packages,
            build_config_inputs: &inputs,
            builder_config_globals: &globals,
        },
        &mut string_table,
    )
    .result
    .expect("builder global should fold before validation");
    let mut config = Config::new(PathBuf::from("project"));
    apply_result(validate_and_apply_config_declarations(
        &mut config,
        &compiled,
        &surface.config_schemas,
        &mut string_table,
    ))
    .expect("the folded configurable field should apply through normal validation");
    assert_eq!(config.version, Some("builder".to_owned()));
}

#[test]
fn applies_optional_direct_project_config_absence_and_retains_resolution_provenance() {
    let mut string_table = StringTable::new();
    let surface = BuilderSurface::with_mandatory_core();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let compiled = compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code: "$config\nauthor #String?\nproject #= (\n    name = \"docs\",\n    author = author,\n)\n",
            style_directives: &style_directives,
            binding_packages: &surface.binding_packages,
            build_config_inputs: &inputs,
            builder_config_globals: &globals,
        },
        &mut string_table,
    )
    .result
    .expect("optional config absence should compile");

    let author_record = compiled
        .resolution_records
        .iter()
        .find(|record| string_table.resolve(record.field_name) == "author")
        .expect("optional author resolution should retain a record");
    assert_eq!(author_record.value, None);
    assert_eq!(
        author_record.origin,
        crate::compiler_frontend::build_config::BuildConfigValueOrigin::DeclarationDefault
    );
    assert_ne!(author_record.fingerprint.0, 0);

    let mut config = Config::new(PathBuf::from("project"));
    apply_result(validate_and_apply_config_declarations(
        &mut config,
        &compiled,
        &surface.config_schemas,
        &mut string_table,
    ))
    .expect("optional config absence should validate and apply");
    assert_eq!(config.author, None);
}

#[test]
fn scalar_leaves_preserve_exact_identity_and_payload() {
    for scalar in FixedScalar::ALL {
        let value = if scalar.signed_range().is_some() {
            FixedScalarValue::signed(scalar, -1)
        } else if let Some(maximum) = scalar.unsigned_max() {
            FixedScalarValue::unsigned(scalar, maximum)
        } else {
            FixedScalarValue::binary_float(scalar, -0.0)
        }
        .expect("each test value fits its declared scalar");
        let field = ConfigSchemaField::fixed_scalar("value", scalar);
        let schema = ConfigSchema::new("test record", UnknownFieldPolicy::Reject);
        let mut string_table = StringTable::new();
        let (validated, errors) = validate_field(
            &schema,
            &field,
            &PublicFoldedValue::FixedScalar(value),
            &mut string_table,
        );
        assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
        assert_eq!(
            validated,
            Some(ValidatedConfigValue::FixedScalar(value)),
            "validation must retain {scalar:?} and its exact bits"
        );

        let different_scalar = if scalar == FixedScalar::I32 {
            FixedScalar::I64
        } else {
            FixedScalar::I32
        };
        let different_value =
            FixedScalarValue::signed(different_scalar, 1).expect("one fits both signed test types");
        let (validated, errors) = validate_field(
            &schema,
            &field,
            &PublicFoldedValue::FixedScalar(different_value),
            &mut string_table,
        );
        assert!(
            validated.is_none(),
            "{scalar:?} must reject {different_scalar:?}"
        );
        assert_eq!(
            first_invalid_facts(&errors).reason,
            InvalidConfigCode::InvalidConfigValueShape
        );
    }
}

#[test]
fn project_loop_limit_rejects_another_integer_width() {
    let mut string_table = StringTable::new();
    let (_, errors) = validate_and_apply(
        vec![(
            "project",
            record(vec![
                ("name", text("docs")),
                (
                    "template_const_loop_iteration_limit",
                    PublicFoldedValue::FixedScalar(
                        FixedScalarValue::signed(FixedScalar::I64, 500)
                            .expect("the test loop limit fits I64"),
                    ),
                ),
            ]),
        )],
        &mut string_table,
    );
    assert_eq!(
        first_invalid_facts(&errors).reason,
        InvalidConfigCode::InvalidConfigValueShape
    );
}

#[test]
fn project_loop_limit_preserves_resource_bound_diagnostics() {
    for (value, expected) in [
        (0, "a positive integer"),
        (-1, "a positive integer"),
        (1_000_001, "an integer no greater than 1000000"),
    ] {
        let mut string_table = StringTable::new();
        let (_, errors) = validate_and_apply(
            vec![(
                "project",
                record(vec![
                    ("name", text("docs")),
                    ("template_const_loop_iteration_limit", int(value)),
                ]),
            )],
            &mut string_table,
        );
        let facts = first_invalid_facts(&errors);
        assert_eq!(
            facts.reason,
            InvalidConfigCode::InvalidProjectSettingValue,
            "expected a loop resource-bound diagnostic, got {errors:?}"
        );
        assert_eq!(string_table.resolve(facts.string_ids[1]), expected);
    }

    let mut string_table = StringTable::new();
    let (config, errors) = validate_and_apply(
        vec![(
            "project",
            record(vec![
                ("name", text("docs")),
                ("template_const_loop_iteration_limit", int(1_000_000)),
            ]),
        )],
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.template_const_loop_iteration_limit, 1_000_000);
}

#[test]
fn const_execution_limits_apply_defaults_and_bounds() {
    let mut string_table = StringTable::new();
    let (config, errors) = validate_and_apply(
        vec![("project", record(vec![("name", text("docs"))]))],
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(
        config.const_execution_limits,
        ConstExecutionLimits::default()
    );

    let mut string_table = StringTable::new();
    let (config, errors) = validate_and_apply(
        vec![(
            "project",
            record(vec![
                ("name", text("docs")),
                ("const_work_limit", int(10)),
                ("const_memory_limit_mb", int(2)),
            ]),
        )],
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    // Per-attempt allowances and the module-wide totals they derive are pinned to literal
    // values, so the aggregate multiplier and the clamped constructor cannot drift unnoticed.
    assert_eq!(config.const_execution_limits.max_attempt_steps, 10);
    assert_eq!(config.const_execution_limits.max_total_steps, 80);
    assert_eq!(
        config.const_execution_limits.max_attempt_memory_bytes,
        2 * 1024 * 1024
    );
    assert_eq!(
        config.const_execution_limits.max_total_memory_bytes,
        16 * 1024 * 1024
    );

    for (key, value) in [
        ("const_work_limit", 0),
        ("const_work_limit", 16_000_001),
        ("const_memory_limit_mb", 0),
        ("const_memory_limit_mb", 257),
    ] {
        let mut string_table = StringTable::new();
        let (_, errors) = validate_and_apply(
            vec![(
                "project",
                record(vec![("name", text("docs")), (key, int(value))]),
            )],
            &mut string_table,
        );
        assert_eq!(
            first_invalid_facts(&errors).reason,
            InvalidConfigCode::InvalidProjectSettingValue,
            "expected a bound diagnostic for {key}={value}, got {errors:?}"
        );
    }
}

#[test]
fn diagnostic_limits_defaults_and_none() {
    let mut string_table = StringTable::new();

    // Omitted settings take their documented defaults.
    let (config, errors) = validate_and_apply(
        vec![("project", record(vec![("name", text("docs"))]))],
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.max_errors_per_module, NonZeroU32::new(5));
    assert_eq!(config.max_errors_per_project, NonZeroU32::new(30));

    // An explicit `none` disables only its own setting.
    let (config, errors) = validate_and_apply(
        vec![(
            "project",
            project_with_disabled_limit("max_errors_per_module"),
        )],
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.max_errors_per_module, None);
    assert_eq!(config.max_errors_per_project, NonZeroU32::new(30));

    let (config, errors) = validate_and_apply(
        vec![(
            "project",
            project_with_disabled_limit("max_errors_per_project"),
        )],
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.max_errors_per_module, NonZeroU32::new(5));
    assert_eq!(config.max_errors_per_project, None);

    // Both ends of the accepted range are valid.
    for limit in [1, i32::MAX] {
        let (config, errors) = validate_and_apply(
            vec![(
                "project",
                record(vec![
                    ("name", text("docs")),
                    ("max_errors_per_module", int(limit)),
                    ("max_errors_per_project", int(limit)),
                ]),
            )],
            &mut string_table,
        );
        assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
        assert_eq!(config.max_errors_per_module, NonZeroU32::new(limit as u32));
        assert_eq!(config.max_errors_per_project, NonZeroU32::new(limit as u32));
    }
}

#[test]
fn diagnostic_limits_invalid_values() {
    let surface = BuilderSurface::with_mandatory_core();
    let mut string_table = StringTable::new();

    // A range failure underlines the authored initializer, not the record or declaration.
    let zero_source = "project #= (\n    name = \"docs\",\n    max_errors_per_module = 0,\n)\n";
    let compiled = compile_authored_config_source(zero_source, &surface, &mut string_table)
        .result
        .expect("the zero limit should fold before validation");
    let project = compiled
        .declarations
        .iter()
        .find(|declaration| string_table.resolve(declaration.name) == "project")
        .expect("the source declares a grouped project record");
    let expected_span = project.fields.as_ref().unwrap()[1].span;
    assert!(
        expected_span.is_some(),
        "the authored limit initializer should retain a span"
    );

    let mut config = Config::new(PathBuf::from("project"));
    let errors = test_diagnostics(
        apply_result(validate_and_apply_config_declarations(
            &mut config,
            &compiled,
            &surface.config_schemas,
            &mut string_table,
        ))
        .expect_err("zero is outside the accepted range"),
    );
    let diagnostic = errors.first().expect("zero should be diagnosed");
    let facts = diagnostic
        .family_view::<InvalidConfigView>()
        .expect("the range diagnostic should retain typed config facts");
    assert_eq!(facts.reason, InvalidConfigCode::InvalidProjectSettingValue);
    let primary_span = match diagnostic.primary_site() {
        SiteRef::Local(span) => Some(span),
        SiteRef::Absent => None,
        SiteRef::Foreign { .. } => {
            panic!("the range diagnostic should keep a local primary site")
        }
    };
    assert_eq!(primary_span, expected_span);
    assert_eq!(config.max_errors_per_module, NonZeroU32::new(5));
    assert_eq!(config.max_errors_per_project, NonZeroU32::new(30));

    // Each authored rejection keeps its stable reason.
    let direct_setting =
        |assignment: &str| format!("project #= (\n    name = \"docs\",\n    {assignment},\n)\n");
    // A typed constant is the current way to author an explicit absence. A wrong optional type
    // must not turn into a silently disabled limit.
    let typed_absence = |declaration: &str| {
        format!(
            "limit {declaration} = none\nproject #= (\n    name = \"docs\",\n    max_errors_per_module = limit,\n)\n"
        )
    };
    for (label, source, expected_reason) in [
        (
            "zero",
            direct_setting("max_errors_per_module = 0"),
            InvalidConfigCode::InvalidProjectSettingValue,
        ),
        (
            "negative",
            direct_setting("max_errors_per_module = -1"),
            InvalidConfigCode::InvalidProjectSettingValue,
        ),
        (
            "project zero",
            direct_setting("max_errors_per_project = 0"),
            InvalidConfigCode::InvalidProjectSettingValue,
        ),
        (
            "string",
            direct_setting("max_errors_per_module = \"5\""),
            InvalidConfigCode::InvalidConfigValueShape,
        ),
        (
            "float",
            direct_setting("max_errors_per_module = 1.5"),
            InvalidConfigCode::InvalidConfigValueShape,
        ),
        (
            "bool",
            direct_setting("max_errors_per_project = true"),
            InvalidConfigCode::InvalidConfigValueShape,
        ),
        (
            // An untyped `2147483648` literal defaults to `I32` and is rejected while folding, so
            // the authored out-of-range value reaches the schema through an exact `I64` constant.
            "above I32",
            "limit #I64 = 2147483648\nproject #= (\n    name = \"docs\",\n    max_errors_per_module = limit,\n)\n".to_owned(),
            InvalidConfigCode::InvalidConfigValueShape,
        ),
        (
            "bool typed none",
            typed_absence("#Bool?"),
            InvalidConfigCode::InvalidConfigValueShape,
        ),
        (
            "string typed none",
            typed_absence("#String?"),
            InvalidConfigCode::InvalidConfigValueShape,
        ),
    ] {
        let (_, errors) = compile_and_apply_authored_config(&source, &surface, &mut string_table);
        let facts = first_invalid_facts(&errors);
        assert_eq!(
            facts.reason, expected_reason,
            "{label} should be rejected with its own reason"
        );
    }

    // A wider integer is not an `I32?` value even when its numeric payload is in range.
    let (_, errors) = validate_and_apply(
        vec![(
            "project",
            record(vec![
                ("name", text("docs")),
                (
                    "max_errors_per_module",
                    PublicFoldedValue::FixedScalar(
                        FixedScalarValue::signed(FixedScalar::I64, 5).expect("five fits I64"),
                    ),
                ),
            ]),
        )],
        &mut string_table,
    );
    assert_eq!(
        first_invalid_facts(&errors).reason,
        InvalidConfigCode::InvalidConfigValueShape
    );

    // The fixed-field input precheck rejects input provenance even for a valid value.
    let (_, errors) = compile_and_apply_authored_config(
        "$config\nmodule_limit #I32? = 7\nproject #= (\n    name = \"docs\",\n    max_errors_per_module = module_limit,\n)\n",
        &surface,
        &mut string_table,
    );
    assert_eq!(
        first_invalid_facts(&errors).reason,
        InvalidConfigCode::ConfigQualifierFixedField
    );
}

#[test]
fn rejects_config_input_named_after_a_fixed_project_field() {
    assert_fixed_project_input(
        "$config\nname #String = \"override\"\nproject #= (name = name)\n",
        "name",
    );
}

#[test]
fn rejects_config_input_with_an_independent_binding_name() {
    assert_fixed_project_input(
        "$config\nfixed_name #String = \"docs\"\nproject #= (name = fixed_name)\n",
        "name",
    );
}

#[test]
fn rejects_fixed_project_dependence_through_multiple_inputs() {
    assert_fixed_project_input(
        "$config\nfirst_value #I32 = 1\n\
         $config\nsecond_value #I32 = 2\n\
         project #= (\n\
             name = \"docs\",\n\
             template_const_loop_iteration_limit = first_value + second_value,\n\
         )\n",
        "template_const_loop_iteration_limit",
    );
}

#[test]
fn rejects_fixed_project_dependence_through_nested_alias() {
    assert_fixed_project_input(
        "$config\nfixed_name #String = \"docs\"\n\
         helper #= (root = fixed_name,)\n\
         project #= (\n\
             name = helper.root,\n\
         )\n",
        "name",
    );
}

#[test]
fn rejects_fixed_project_dependence_through_if_selector() {
    for source in [
        "$config\nflag #Bool = true\n\
         libraries #= if flag then [\"packages\"] else [\"vendor\"]\n\
         project #= (name = \"app\", package_libraries = libraries)\n",
        "$config\nflag #Bool = true\n\
         libraries #= if flag then [\"packages\"] else [\"packages\"]\n\
         project #= (name = \"app\", package_libraries = libraries)\n",
    ] {
        assert_fixed_project_input(source, "package_libraries");
    }
    for (source, field) in [
        (
            "$config\nflag #Bool = true\n\
             picked #= if flag then \"app\" else \"other\"\n\
             project #= (name = picked)\n",
            "name",
        ),
        (
            "$config\nflag #Bool = true\n\
             picked #= if flag then 1 else 2\n\
             project #= (name = \"app\", template_const_loop_iteration_limit = picked)\n",
            "template_const_loop_iteration_limit",
        ),
        (
            "$config\nflag #Bool = true\n\
             picked #= if flag then 100 else 200\n\
             project #= (name = \"app\", const_work_limit = picked)\n",
            "const_work_limit",
        ),
        (
            "$config\nflag #Bool = true\n\
             picked #= if flag then 16 else 32\n\
             project #= (name = \"app\", const_memory_limit_mb = picked)\n",
            "const_memory_limit_mb",
        ),
        (
            "$config\nflag #Bool = true\n\
             picked #= if flag then 1 else 2\n\
             project #= (name = \"app\", max_errors_per_module = picked)\n",
            "max_errors_per_module",
        ),
        (
            "$config\nflag #Bool = true\n\
             picked #= if flag then 1 else 2\n\
             project #= (name = \"app\", max_errors_per_project = picked)\n",
            "max_errors_per_project",
        ),
    ] {
        assert_fixed_project_input(source, field);
    }

    // Configurable sibling in the same record stays accepted and does not taint `name`.
    let surface = BuilderSurface::with_mandatory_core();
    let mut strings = StringTable::new();
    let (config, errors) = compile_and_apply_authored_config(
        "$config\nflag #Bool = true\n\
         ver #= if flag then \"1.0\" else \"2.0\"\n\
         project #= (name = \"app\", version = ver)\n",
        &surface,
        &mut strings,
    );
    assert!(errors.is_empty(), "expected no errors: {:?}", errors);
    assert_eq!(config.project_name, "app");
    assert_eq!(config.version.as_deref(), Some("1.0"));
}

fn assert_fixed_project_input(source: &str, field: &str) {
    let surface = BuilderSurface::with_mandatory_core();
    let mut strings = StringTable::new();
    let (_, errors) = compile_and_apply_authored_config(source, &surface, &mut strings);
    assert_eq!(errors.len(), 1);
    let diagnostic = errors.views().next().unwrap();
    assert_eq!(diagnostic.descriptor().code, "MOTH-CONFIG-0001");
    assert_eq!(
        diagnostic
            .family_view::<InvalidConfigView>()
            .unwrap()
            .reason,
        InvalidConfigCode::ConfigQualifierFixedField
    );
    assert_eq!(
        strings.resolve(*diagnostic.string_ids().last().unwrap()),
        field
    );
    assert!(matches!(diagnostic.primary_site(), SiteRef::Local(_)));
}

// -------------------------
// Generic Builder Sections
// -------------------------

/// One folded boolean value.
fn flag(value: bool) -> PublicFoldedValue {
    PublicFoldedValue::Bool(value)
}

/// A surface with an optional `lappet` builder section that is not the HTML builder.
fn surface_with_lappet_section() -> BuilderSurface {
    let mut surface = BuilderSurface::with_mandatory_core();
    let mut schema = ConfigSchema::new("lappet section", UnknownFieldPolicy::Reject);
    let root = schema.root();
    for field in [
        ConfigSchemaField::string_with_default("name", "site"),
        ConfigSchemaField::string("version"),
        ConfigSchemaField::bool("draft").default(PublicFoldedValue::Bool(false)),
    ] {
        schema
            .register_field(root, field)
            .expect("the lappet section should accept its fields");
    }
    register_output_root_fields(&mut schema, root)
        .expect("the lappet section should accept the output roots");
    schema
        .validate_and_freeze()
        .expect("the lappet section schema should freeze");
    surface
        .config_schemas
        .register_project_section(NamedConfigSectionSchema {
            name: "lappet".into(),
            schema,
            required: false,
        });
    surface
}

/// Compile one authored config source through the compiler's config service.
fn compile_authored_config_source(
    source_code: &str,
    surface: &BuilderSurface,
    string_table: &mut StringTable,
) -> ConfigCompilationOutcome {
    let style_directives = StyleDirectiveRegistry::built_ins();
    compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code,
            style_directives: &style_directives,
            binding_packages: &surface.binding_packages,
            build_config_inputs: &crate::compiler_frontend::build_config::BuildConfigInputSet::new(
            ),
            builder_config_globals:
                &crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new(),
        },
        string_table,
    )
}

/// Compile authored config source and apply it through the production entry point.
fn compile_and_apply_authored_config(
    source_code: &str,
    surface: &BuilderSurface,
    string_table: &mut StringTable,
) -> (Config, TestDiagnostics) {
    let compiled = compile_authored_config_source(source_code, surface, string_table)
        .result
        .expect("authored config should compile to folded declarations");

    let mut config = Config::new(PathBuf::from("project"));
    match apply_result(validate_and_apply_config_declarations(
        &mut config,
        &compiled,
        &surface.config_schemas,
        string_table,
    )) {
        Ok(()) => (config, test_diagnostics(Vec::new())),
        Err(errors) => (config, test_diagnostics(errors)),
    }
}

fn apply_authored_config(
    source_code: &str,
    surface: &BuilderSurface,
    string_table: &mut StringTable,
) -> Config {
    let (config, errors) = compile_and_apply_authored_config(source_code, surface, string_table);
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    config
}

#[test]
fn builder_section_strings_and_bools_land_in_builder_settings() {
    let mut string_table = StringTable::new();
    let surface = surface_with_lappet_section();

    let (config, errors) = validate_and_apply_with_surface(
        with_required_project(vec![(
            "lappet",
            record(vec![("name", text("site")), ("draft", flag(true))]),
        )]),
        &surface,
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(
        config.builder_settings.string("lappet", "name"),
        Some("site")
    );
    assert_eq!(config.builder_settings.bool("lappet", "draft"), Some(true));
}

#[test]
fn builder_section_output_roots_land_in_output_roots_only() {
    let mut string_table = StringTable::new();
    let surface = surface_with_lappet_section();

    let (config, errors) = validate_and_apply_with_surface(
        with_required_project(vec![(
            "lappet",
            record(vec![("dev_output", text("site/dev"))]),
        )]),
        &surface,
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.output_roots.dev_output.as_deref(), Some("site/dev"));
    assert_eq!(config.builder_settings.string("lappet", "dev_output"), None);
}

#[test]
fn omitted_optional_builder_section_applies_its_schema_defaults() {
    let mut string_table = StringTable::new();
    let surface = surface_with_lappet_section();

    let (config, errors) =
        validate_and_apply_with_surface(with_required_project(vec![]), &surface, &mut string_table);

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(
        config.builder_settings.string("lappet", "name"),
        Some("site")
    );
    assert_eq!(config.output_roots.dev_output.as_deref(), Some("_dev"));
    assert_eq!(
        config.output_roots.release_output.as_deref(),
        Some("_release")
    );
}

#[test]
fn absent_config_applies_the_same_builder_defaults_as_an_empty_config() {
    let surface = surface_with_lappet_section();
    let mut config = Config::new(PathBuf::from("project"));
    let mut string_table = StringTable::new();
    let mut diagnostics = DiagnosticStringBuilder::new(&mut string_table);

    super::apply_defaults_without_config(&mut config, &surface.config_schemas, &mut diagnostics)
        .expect("optional builder defaults should apply without a config source");

    assert_eq!(
        config.builder_settings.string("lappet", "name"),
        Some("site")
    );
    assert_eq!(config.output_roots.dev_output.as_deref(), Some("_dev"));
    assert_eq!(
        config.output_roots.release_output.as_deref(),
        Some("_release")
    );
}

#[test]
fn absent_config_rejects_a_required_builder_section() {
    let mut surface = BuilderSurface::with_mandatory_core();
    let mut schema = ConfigSchema::new("required section", UnknownFieldPolicy::Reject);
    schema
        .register_field(
            schema.root(),
            ConfigSchemaField::string_with_default("name", "site"),
        )
        .expect("the required section should accept its field");
    schema
        .validate_and_freeze()
        .expect("the required section schema should freeze");
    surface
        .config_schemas
        .register_project_section(NamedConfigSectionSchema {
            name: "required".into(),
            schema,
            required: true,
        });
    let mut config = Config::new(PathBuf::from("project"));
    let mut string_table = StringTable::new();
    let mut diagnostics = DiagnosticStringBuilder::new(&mut string_table);

    let result = super::apply_defaults_without_config(
        &mut config,
        &surface.config_schemas,
        &mut diagnostics,
    );

    assert!(
        matches!(result, Err(ConfigApplyError::Diagnostics { .. })),
        "a required builder section without a config source must diagnose"
    );
}

#[test]
fn builder_section_shape_the_store_cannot_hold_is_a_compiler_error() {
    let mut string_table = StringTable::new();
    let mut surface = BuilderSurface::with_mandatory_core();
    let mut schema = ConfigSchema::new("retry section", UnknownFieldPolicy::Reject);
    let root = schema.root();
    schema
        .register_field(
            root,
            ConfigSchemaField::fixed_scalar("retries", FixedScalar::I32),
        )
        .expect("the retry section should accept its field");
    schema
        .validate_and_freeze()
        .expect("the retry section schema should freeze");
    surface
        .config_schemas
        .register_project_section(NamedConfigSectionSchema {
            name: "retry".into(),
            schema,
            required: false,
        });
    let source = folded_source(
        with_required_project(vec![("retry", record(vec![("retries", int(3))]))]),
        &mut string_table,
    );
    let mut config = Config::new(PathBuf::from("project"));

    let result = validate_and_apply_config_declarations(
        &mut config,
        &source,
        &surface.config_schemas,
        &mut string_table,
    );

    assert!(
        matches!(result, Err(ConfigApplyError::Compiler(_))),
        "a builder section field the generic store cannot hold should be a compiler error"
    );
}

#[test]
fn generic_builder_section_fields_leave_project_setting_spans_alone() {
    let mut string_table = StringTable::new();
    let surface = surface_with_lappet_section();
    let project = "project #= (\n    name = \"docs\",\n)\n";
    let baseline = apply_authored_config(project, &surface, &mut string_table);
    let project_name_span = baseline
        .setting_span("name")
        .expect("the project record should keep the authored span of its name");

    let config = apply_authored_config(
        &format!("{project}\nlappet #= (\n    name = \"site\",\n    version = \"1.2\",\n)\n"),
        &surface,
        &mut string_table,
    );

    assert_eq!(config.project_name, "docs");
    assert_eq!(config.version, None);
    assert_eq!(config.setting_span("name"), Some(project_name_span));
    assert_eq!(config.setting_span("version"), None);
    assert_eq!(
        config.builder_settings.string("lappet", "name"),
        Some("site")
    );
    assert_eq!(
        config.builder_settings.string("lappet", "version"),
        Some("1.2")
    );
    let builder_diagnostic = {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
        config.builder_config_diagnostic(
            "lappet",
            "name",
            InvalidConfigReason::EmptyProjectSetting,
            &mut diagnostic_strings,
        )
    };
    let builder_name_span = builder_diagnostic
        .primary_span()
        .expect("an authored builder field should retain its span");
    assert_ne!(
        builder_name_span, project_name_span,
        "a builder field named 'name' must not reuse the project field span"
    );
}

#[test]
fn generic_builder_section_defaults_leave_project_setting_spans_alone() {
    let mut string_table = StringTable::new();
    let surface = surface_with_lappet_section();
    let project = "project #= (\n    name = \"docs\",\n)\n";
    let baseline = apply_authored_config(project, &surface, &mut string_table);
    let project_name_span = baseline
        .setting_span("name")
        .expect("the project record should keep the authored span of its name");

    let config = apply_authored_config(
        &format!("{project}\nlappet #= (\n    version = \"1.2\",\n)\n"),
        &surface,
        &mut string_table,
    );

    assert_eq!(config.setting_span("name"), Some(project_name_span));
    assert_eq!(
        config.builder_settings.string("lappet", "name"),
        Some("site")
    );
}

#[test]
fn omitted_and_authored_empty_builder_sections_yield_the_same_values() {
    let mut string_table = StringTable::new();
    let surface = surface_with_lappet_section();

    let (omitted, errors) =
        validate_and_apply_with_surface(with_required_project(vec![]), &surface, &mut string_table);
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");

    let (authored, errors) = validate_and_apply_with_surface(
        with_required_project(vec![("lappet", record(vec![]))]),
        &surface,
        &mut string_table,
    );
    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");

    assert_eq!(
        omitted.builder_settings.string("lappet", "name"),
        Some("site")
    );
    assert_eq!(
        authored.builder_settings.string("lappet", "name"),
        Some("site")
    );
    assert_eq!(
        omitted.builder_settings.bool("lappet", "draft"),
        Some(false)
    );
    assert_eq!(
        authored.builder_settings.bool("lappet", "draft"),
        Some(false)
    );
    assert_eq!(omitted.builder_settings.string("lappet", "version"), None);
    assert_eq!(authored.builder_settings.string("lappet", "version"), None);
    assert_eq!(omitted.output_roots, authored.output_roots);
}

#[test]
fn two_sections_that_own_the_output_roots_are_a_compiler_error() {
    let mut string_table = StringTable::new();
    let mut surface = BuilderSurface::with_mandatory_core();
    for name in ["first", "second"] {
        let mut schema = ConfigSchema::new("owner section", UnknownFieldPolicy::Reject);
        let root = schema.root();
        register_output_root_fields(&mut schema, root)
            .expect("the section should accept the output roots");
        schema
            .validate_and_freeze()
            .expect("the section schema should freeze");
        surface
            .config_schemas
            .register_project_section(NamedConfigSectionSchema {
                name: name.into(),
                schema,
                required: false,
            });
    }

    let source = folded_source(with_required_project(vec![]), &mut string_table);
    let mut config = Config::new(PathBuf::from("project"));

    let result = validate_and_apply_config_declarations(
        &mut config,
        &source,
        &surface.config_schemas,
        &mut string_table,
    );

    assert!(
        matches!(result, Err(ConfigApplyError::Compiler(_))),
        "two sections that own the output roots should be a compiler error"
    );
    assert_eq!(config.output_roots.dev_output, None);
    assert_eq!(config.output_roots.release_output, None);
}

#[test]
fn several_builder_sections_with_one_output_root_owner_are_accepted() {
    let mut string_table = StringTable::new();
    let mut surface = BuilderSurface::with_mandatory_core();
    let runtime_section_name = format!("builder_{}", 17);
    let runtime_field_name = format!("setting_{}", 23);
    let runtime_default_field_name = format!("default_{}", 29);

    let mut owner = ConfigSchema::new("owner section", UnknownFieldPolicy::Reject);
    let owner_root = owner.root();
    owner
        .register_field(
            owner_root,
            ConfigSchemaField::string_with_default("alpha", "a"),
        )
        .expect("the owner section should accept its field");
    for field in [
        ConfigSchemaField::string("shared"),
        ConfigSchemaField::string_with_default("shared_default", "owner-default"),
        ConfigSchemaField::string("mixed"),
        ConfigSchemaField::string("optional"),
    ] {
        owner
            .register_field(owner_root, field)
            .expect("owner field");
    }
    register_output_root_fields(&mut owner, owner_root)
        .expect("the owner section should accept the output roots");
    owner
        .validate_and_freeze()
        .expect("the owner section schema should freeze");
    surface
        .config_schemas
        .register_project_section(NamedConfigSectionSchema {
            name: "owner".into(),
            schema: owner,
            required: false,
        });

    let mut plain = ConfigSchema::new("plain section", UnknownFieldPolicy::Reject);
    let plain_root = plain.root();
    plain
        .register_field(
            plain_root,
            ConfigSchemaField::string_with_default("beta", "b"),
        )
        .expect("the plain section should accept its field");
    for field in [
        ConfigSchemaField::string("shared"),
        ConfigSchemaField::string_with_default("shared_default", "plain-default"),
        ConfigSchemaField::bool("mixed"),
        ConfigSchemaField::optional("optional", ConfigFieldShape::String),
    ] {
        plain
            .register_field(plain_root, field)
            .expect("plain field");
    }
    plain
        .validate_and_freeze()
        .expect("the plain section schema should freeze");
    surface
        .config_schemas
        .register_project_section(NamedConfigSectionSchema {
            name: "plain".into(),
            schema: plain,
            required: false,
        });

    let mut runtime = ConfigSchema::new("runtime section", UnknownFieldPolicy::Reject);
    let runtime_root = runtime.root();
    runtime
        .register_field(
            runtime_root,
            ConfigSchemaField::string(runtime_field_name.clone()).required(),
        )
        .expect("runtime schema is under construction");
    runtime
        .register_field(
            runtime_root,
            ConfigSchemaField::string_with_default(
                runtime_default_field_name.clone(),
                "runtime-default",
            ),
        )
        .expect("runtime schema is under construction");
    runtime
        .validate_and_freeze()
        .expect("runtime section schema should freeze");
    surface
        .config_schemas
        .register_project_section(NamedConfigSectionSchema {
            name: runtime_section_name.clone().into(),
            schema: runtime,
            required: false,
        });

    let (config, errors) = validate_and_apply_with_surface(
        with_required_project(vec![
            ("owner", record(vec![("dev_output", text("site/dev"))])),
            (
                runtime_section_name.as_str(),
                record(vec![(
                    runtime_field_name.as_str(),
                    text("runtime-authored"),
                )]),
            ),
        ]),
        &surface,
        &mut string_table,
    );

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.output_roots.dev_output.as_deref(), Some("site/dev"));
    assert_eq!(config.builder_settings.string("owner", "alpha"), Some("a"));
    assert_eq!(config.builder_settings.string("plain", "beta"), Some("b"));
    assert_eq!(
        config
            .builder_settings
            .string(&runtime_section_name, &runtime_field_name),
        Some("runtime-authored")
    );
    assert_eq!(
        config
            .builder_settings
            .string(&runtime_section_name, &runtime_default_field_name),
        Some("runtime-default")
    );

    let source_code = format!(
        "missing #String? = none\n\
         project #= (name = \"docs\")\n\
         owner #= (shared = \"owner-value\", mixed = \"text\", optional = \"kept\")\n\
         plain #= (shared = \"plain-value\", mixed = true, optional = missing)\n\
         {runtime_section_name} #= ({runtime_field_name} = \"runtime-authored\")\n"
    );
    let style_directives = StyleDirectiveRegistry::built_ins();
    let compiled = compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code: &source_code,
            style_directives: &style_directives,
            binding_packages: &surface.binding_packages,
            build_config_inputs: &crate::compiler_frontend::build_config::BuildConfigInputSet::new(
            ),
            builder_config_globals:
                &crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new(),
        },
        &mut string_table,
    )
    .result
    .expect("authored sections should compile");
    let mut authored = Config::new(PathBuf::from("project"));
    apply_result(validate_and_apply_config_declarations(
        &mut authored,
        &compiled,
        &surface.config_schemas,
        &mut string_table,
    ))
    .expect("authored sections should apply");
    assert_eq!(
        authored.builder_settings.string("owner", "shared"),
        Some("owner-value")
    );
    assert_eq!(
        authored.builder_settings.string("plain", "shared"),
        Some("plain-value")
    );
    assert_eq!(
        authored.builder_settings.string("owner", "shared_default"),
        Some("owner-default")
    );
    assert_eq!(
        authored.builder_settings.string("plain", "shared_default"),
        Some("plain-default")
    );
    assert_eq!(
        authored.builder_settings.string("owner", "mixed"),
        Some("text")
    );
    assert_eq!(authored.builder_settings.bool("plain", "mixed"), Some(true));
    assert_eq!(
        authored.builder_settings.string("owner", "optional"),
        Some("kept")
    );
    assert_eq!(authored.builder_settings.string("plain", "optional"), None);
    for section in ["owner", "plain"] {
        let declaration = compiled
            .declarations
            .iter()
            .find(|declaration| string_table.resolve(declaration.name) == section)
            .expect("section declaration");
        let expected = declaration.fields.as_ref().unwrap()[0].span;
        assert!(expected.is_some(), "authored value has a span");
        let mut strings = DiagnosticStringBuilder::new(&mut string_table);
        let actual = authored
            .builder_config_diagnostic(
                section,
                "shared",
                InvalidConfigReason::EmptyProjectSetting,
                &mut strings,
            )
            .primary_span();
        assert_eq!(actual, expected);
        let default_span = authored
            .builder_config_diagnostic(
                section,
                "shared_default",
                InvalidConfigReason::EmptyProjectSetting,
                &mut strings,
            )
            .primary_span();
        assert_eq!(default_span, None);
    }
    authored.builder_settings.clear("plain", "mixed");
    assert_eq!(authored.builder_settings.bool("plain", "mixed"), None);
    assert_eq!(
        authored.builder_settings.string("owner", "mixed"),
        Some("text")
    );
}
