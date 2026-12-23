//! Config setting application tests.
//!
//! WHAT: compiles authored `@config.moth` source against real and hand-registered builder
//! surfaces, then applies the supplied settings through the production entry point. Covers
//! defaults, required settings, domain checks, output roots, builder settings and the rule that
//! fixed compiler settings can't depend on `$config` inputs.
//! WHY: the application invariants belong to the build-owned config boundary.

use super::{
    ConfigApplyError, apply_config_settings,
    validate_directory_output_settings as validate_directory_output_settings_with_builder,
};
use crate::build_system::build::BackendBuilder;
use crate::build_system::output::output_root_settings;
use crate::builder_surface::BuilderSurface;
use crate::builder_surface::config_schema::{ConfigSchemaField, NamedConfigSectionSchema};
use crate::compiler_frontend::builder_root_slots::RootSlotType;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    InvalidConfigCode, InvalidConfigView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::{
    CompactDiagnosticBagForTest, compact_bag_for_test,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticDraft, InvalidConfigReason, PreparedFailure,
};
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::module_compilation::ConstExecutionLimits;
use crate::compiler_frontend::single_source_compilation::{
    ConfigCompilationOutcome, ConfigCompilationRequest, compile_config_source,
};
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use crate::projects::routing::{PageUrlStyle, parse_html_site_config};
use crate::projects::settings::Config;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

// -------------------------
//  Test Support
// -------------------------

fn validate_directory_output_settings(
    config: &Config,
    string_table: &mut StringTable,
) -> Result<super::ValidatedDirectoryOutputSettings, Vec<DiagnosticDraft>> {
    let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
    validate_directory_output_settings_with_builder(config, &mut diagnostic_strings)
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

/// The HTML builder surface, which registers the `html` section's settings.
fn html_builder_surface() -> BuilderSurface {
    HtmlProjectBuilder::new().frontend_surface()
}

/// Compile one authored config source through the compiler's config service.
fn compile_authored_config_source(
    source_code: &str,
    surface: &BuilderSurface,
    string_table: &mut StringTable,
) -> ConfigCompilationOutcome {
    let reserved_record_names = surface
        .config_schemas
        .reserved_record_names()
        .collect::<Vec<_>>();
    compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code,
            style_directives: &StyleDirectiveRegistry::built_ins(),
            destinations: surface.config_schemas.destinations(),
            reserved_record_names: &reserved_record_names,
            binding_packages: &surface.binding_packages,
            build_config_inputs: &Default::default(),
            builder_config_globals: &Default::default(),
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
        .unwrap_or_else(|_| panic!("authored config should compile: {source_code}"));

    let mut config = Config::new(PathBuf::from("project"));
    let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
    let errors = match apply_config_settings(
        &mut config,
        &compiled.settings,
        &surface.config_schemas,
        false,
        None,
        &mut diagnostic_strings,
    ) {
        Ok(_) => Vec::new(),
        Err(ConfigApplyError::Diagnostics(errors)) => errors,
        Err(ConfigApplyError::Compiler(error)) => panic!("{}", error.message),
    };
    (config, test_diagnostics(errors))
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

/// Apply an absent config, which supplies nothing.
fn apply_without_config(surface: &BuilderSurface) -> (Config, TestDiagnostics) {
    let mut config = Config::new(PathBuf::from("project"));
    let mut string_table = StringTable::new();
    let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
    let errors = match apply_config_settings(
        &mut config,
        &[],
        &surface.config_schemas,
        false,
        None,
        &mut diagnostic_strings,
    ) {
        Ok(_) => Vec::new(),
        Err(ConfigApplyError::Diagnostics(errors)) => errors,
        Err(ConfigApplyError::Compiler(error)) => panic!("{}", error.message),
    };
    (config, test_diagnostics(errors))
}

// -------------------------
//  Project Settings
// -------------------------

#[test]
fn applies_supplied_project_settings_to_config_fields() {
    let mut string_table = StringTable::new();
    let config = apply_authored_config(
        "[in project_name:docs]\n[in version:1.2.3]\n[in author:Ada]\n[in license:MIT]\n\
         [in template_const_loop_iteration_limit, 500]\n",
        &html_builder_surface(),
        &mut string_table,
    );

    assert_eq!(config.project_name, "docs");
    assert_eq!(config.version.as_deref(), Some("1.2.3"));
    assert_eq!(config.author.as_deref(), Some("Ada"));
    assert_eq!(config.license.as_deref(), Some("MIT"));
    assert_eq!(config.template_const_loop_iteration_limit, 500);
}

#[test]
fn omitted_project_settings_stay_absent_or_take_their_defaults() {
    let (config, errors) = apply_without_config(&BuilderSurface::with_mandatory_core());

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    assert_eq!(config.project_name, "");
    assert_eq!(config.version, None);
    assert_eq!(config.author, None);
    assert_eq!(config.license, None);
    assert_eq!(
        config.const_execution_limits,
        ConstExecutionLimits::default()
    );
    assert_eq!(config.max_errors_per_module, NonZeroU32::new(5));
    assert_eq!(config.max_errors_per_project, NonZeroU32::new(30));
    for name in [
        "project_name",
        "version",
        "author",
        "license",
        "template_const_loop_iteration_limit",
    ] {
        assert!(config.setting_span(name).is_none(), "{name}");
    }
}

#[test]
fn a_value_read_more_than_once_reaches_each_setting_as_a_plain_value() {
    let surface = BuilderSurface::with_mandatory_core();
    let mut string_table = StringTable::new();
    let compiled = compile_authored_config_source(
        "a #= \"vendor\"\nlist #= [a, a]\nowner #String? = \"Ada\"\n\n\
         [in package_libraries, list]\n[in author, owner]\n[in license, owner]\n",
        &surface,
        &mut string_table,
    )
    .result
    .expect("repeated helper values should compile");
    let mut config = Config::new(PathBuf::from("project"));
    let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);

    let libraries = apply_config_settings(
        &mut config,
        &compiled.settings,
        &surface.config_schemas,
        false,
        None,
        &mut diagnostic_strings,
    )
    .expect("repeated helper values should apply");

    assert_eq!(
        libraries,
        Some(vec!["vendor".to_owned(), "vendor".to_owned()])
    );
    assert_eq!(config.author.as_deref(), Some("Ada"));
    assert_eq!(config.license.as_deref(), Some("Ada"));
}

#[test]
fn an_empty_library_list_is_a_supplied_list() {
    let surface = BuilderSurface::with_mandatory_core();
    let mut string_table = StringTable::new();
    let compiled = compile_authored_config_source(
        "nothing #[String] = []\n\n[in package_libraries, nothing]\n",
        &surface,
        &mut string_table,
    )
    .result
    .expect("an empty library list should compile");
    let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);

    let libraries = apply_config_settings(
        &mut Config::new(PathBuf::from("project")),
        &compiled.settings,
        &surface.config_schemas,
        false,
        None,
        &mut diagnostic_strings,
    )
    .expect("an empty library list should apply");

    assert_eq!(libraries, Some(Vec::new()));
}

#[test]
fn helpers_named_after_settings_stay_private() {
    let mut string_table = StringTable::new();
    let surface = html_builder_surface();
    let config = apply_authored_config(
        r#"
dev_output #= "private-preview"
package_libraries #= "lib"
project_name #= "Private helper"

[in project_name:docs]
[in author, project_name]
"#,
        &surface,
        &mut string_table,
    );

    assert_eq!(config.project_name, "docs");
    assert_eq!(config.author.as_deref(), Some("Private helper"));
    assert_eq!(config.output_roots.dev_output.as_deref(), Some("_dev"));
}

#[test]
fn rejects_an_invalid_moth_project_identifier() {
    let mut string_table = StringTable::new();
    let (config, errors) = compile_and_apply_authored_config(
        "[in project_name:not a package]\n",
        &BuilderSurface::with_mandatory_core(),
        &mut string_table,
    );

    let facts = first_invalid_facts(&errors);
    assert_eq!(facts.reason, InvalidConfigCode::InvalidProjectSettingValue);
    assert_eq!(
        string_table.resolve(facts.string_ids[1]),
        "a valid Moth project identifier"
    );
    assert_eq!(config.project_name, "");
}

#[test]
fn a_bad_setting_does_not_stop_the_others_applying() {
    let mut string_table = StringTable::new();
    let (config, errors) = compile_and_apply_authored_config(
        "[in project_name:not a package]\n[in version:1.0]\n",
        &BuilderSurface::with_mandatory_core(),
        &mut string_table,
    );

    assert_eq!(errors.len(), 1);
    assert_eq!(config.version.as_deref(), Some("1.0"));
}

#[test]
fn wrong_setting_types_report_ordinary_value_diagnostics() {
    let surface = html_builder_surface();
    for (setting, value, code) in [
        ("project_name", "5", "MOTH-RULE-0052"),
        ("max_errors_per_module", "\"5\"", "MOTH-TYPE-0001"),
        ("max_errors_per_module", "1.5", "MOTH-TYPE-0001"),
        ("max_errors_per_project", "true", "MOTH-TYPE-0001"),
        (
            "template_const_loop_iteration_limit",
            "true",
            "MOTH-RULE-0052",
        ),
        ("package_libraries", "\"lib\"", "MOTH-TYPE-0001"),
        ("redirect_index_html", "\"yes\"", "MOTH-RULE-0052"),
    ] {
        let mut string_table = StringTable::new();
        let insert = format!("[in {setting}, {value}]");
        let source = format!("{insert}\n");
        let outcome = compile_authored_config_source(&source, &surface, &mut string_table);
        let Err(PreparedFailure::Diagnosed(batch)) = outcome.result else {
            panic!("{insert} should not type");
        };
        let mut accumulator = BoundaryAccumulator::new();
        accumulator.append_prepared(batch, None);
        let reports = accumulator
            .finish(InstallMode::Unfrozen)
            .expect("a type mismatch is a user diagnostic");
        let (_, diagnostic) = reports
            .iter()
            .next()
            .expect("a type mismatch should be reported");
        let SiteRef::Local(span) = diagnostic.primary_site() else {
            panic!("{insert} should keep a local primary site");
        };
        let range = span.resolve_with(outcome.span_builder.resolver_for(outcome.file_id));
        assert_eq!(diagnostic.descriptor().code, code, "{insert}");
        assert_eq!(
            &source[range.start() as usize..range.end() as usize],
            value,
            "{insert}"
        );
    }
}

#[test]
fn project_loop_limit_preserves_resource_bound_diagnostics() {
    let surface = BuilderSurface::with_mandatory_core();
    for (value, expected) in [
        (0, "a positive integer no greater than 1000000"),
        (-1, "a positive integer no greater than 1000000"),
        (1_000_001, "a positive integer no greater than 1000000"),
    ] {
        let mut string_table = StringTable::new();
        let (_, errors) = compile_and_apply_authored_config(
            &format!("[in template_const_loop_iteration_limit, {value}]\n"),
            &surface,
            &mut string_table,
        );
        let facts = first_invalid_facts(&errors);
        assert_eq!(facts.reason, InvalidConfigCode::InvalidProjectSettingValue);
        assert_eq!(string_table.resolve(facts.string_ids[1]), expected);
    }

    let mut string_table = StringTable::new();
    let config = apply_authored_config(
        "[in template_const_loop_iteration_limit, 1000000]\n",
        &surface,
        &mut string_table,
    );
    assert_eq!(config.template_const_loop_iteration_limit, 1_000_000);
}

#[test]
fn const_execution_limits_apply_bounds() {
    let surface = BuilderSurface::with_mandatory_core();
    let mut string_table = StringTable::new();
    let config = apply_authored_config(
        "[in const_work_limit, 10]\n[in const_memory_limit_mb, 2]\n",
        &surface,
        &mut string_table,
    );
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

    for (name, value) in [
        ("const_work_limit", 0),
        ("const_work_limit", 16_000_001),
        ("const_memory_limit_mb", 0),
        ("const_memory_limit_mb", 257),
    ] {
        let (_, errors) = compile_and_apply_authored_config(
            &format!("[in {name}, {value}]\n"),
            &surface,
            &mut string_table,
        );
        assert_eq!(
            first_invalid_facts(&errors).reason,
            InvalidConfigCode::InvalidProjectSettingValue,
            "{name}={value}"
        );
    }
}

#[test]
fn an_explicit_none_disables_one_diagnostic_limit_and_omission_keeps_it() {
    let surface = BuilderSurface::with_mandatory_core();
    let mut string_table = StringTable::new();
    let disabled = |name: &str| format!("limit #I32? = none\n\n[in {name}, limit]\n");

    let config = apply_authored_config(
        &disabled("max_errors_per_module"),
        &surface,
        &mut string_table,
    );
    assert_eq!(config.max_errors_per_module, None);
    assert_eq!(config.max_errors_per_project, NonZeroU32::new(30));

    let config = apply_authored_config(
        &disabled("max_errors_per_project"),
        &surface,
        &mut string_table,
    );
    assert_eq!(config.max_errors_per_module, NonZeroU32::new(5));
    assert_eq!(config.max_errors_per_project, None);

    for limit in [1, i32::MAX] {
        let config = apply_authored_config(
            &format!("[in max_errors_per_module, {limit}]\n[in max_errors_per_project, {limit}]\n"),
            &surface,
            &mut string_table,
        );
        assert_eq!(config.max_errors_per_module, NonZeroU32::new(limit as u32));
        assert_eq!(config.max_errors_per_project, NonZeroU32::new(limit as u32));
    }
}

#[test]
fn a_rejected_diagnostic_limit_underlines_its_value_and_keeps_the_default() {
    let surface = BuilderSurface::with_mandatory_core();
    let source = "[in max_errors_per_module, 0]\n";
    let mut string_table = StringTable::new();
    let outcome = compile_authored_config_source(source, &surface, &mut string_table);
    let compiled = outcome.result.expect("zero should fold before validation");
    let mut config = Config::new(PathBuf::from("project"));
    let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
    let Err(ConfigApplyError::Diagnostics(errors)) = apply_config_settings(
        &mut config,
        &compiled.settings,
        &surface.config_schemas,
        false,
        None,
        &mut diagnostic_strings,
    ) else {
        panic!("zero is outside the accepted range");
    };
    let errors = test_diagnostics(errors);
    let diagnostic = errors.first().expect("zero should be diagnosed");
    let SiteRef::Local(span) = diagnostic.primary_site() else {
        panic!("the range diagnostic should keep a local primary site");
    };
    let range = span.resolve_with(outcome.span_builder.resolver_for(outcome.file_id));
    assert_eq!(&source[range.start() as usize..range.end() as usize], "0");
    assert_eq!(config.max_errors_per_module, NonZeroU32::new(5));

    for insert in [
        "[in max_errors_per_module, -1]",
        "[in max_errors_per_project, 0]",
    ] {
        let (_, errors) =
            compile_and_apply_authored_config(&format!("{insert}\n"), &surface, &mut string_table);
        assert_eq!(
            first_invalid_facts(&errors).reason,
            InvalidConfigCode::InvalidProjectSettingValue,
            "{insert}"
        );
    }
}

// -------------------------
//  Input Dependencies
// -------------------------

/// Every way a setting's value can depend on a `$config` input: the declarations, the value the
/// insert supplies, and the input it reads.
const DEPENDENCY_ROUTES: &[(&str, &str, &str)] = &[
    (
        "$config\nflag #String = \"docs\"\n",
        "[in KEY, flag]",
        "flag",
    ),
    (
        "$config\nflag #String = \"docs\"\nhelper #= flag\n",
        "[in KEY, helper]",
        "flag",
    ),
    (
        "$config\nflag #String = \"docs\"\nhelper #= (root = flag,)\n",
        "[in KEY, helper.root]",
        "flag",
    ),
    (
        "$config\nflag #String = \"docs\"\n",
        "[in KEY:a[flag]]",
        "flag",
    ),
    (
        "$config\nflag #String = \"docs\"\nframe #= [:a[flag]]\n",
        "[in KEY, frame]",
        "flag",
    ),
    (
        "$config\nflag #Bool = true\n",
        "[in KEY, [if flag:a]]",
        "flag",
    ),
    (
        "$config\nflag #Bool = true\n",
        "[in KEY:[if flag:a]]",
        "flag",
    ),
    (
        "$config\nflag #Bool = true\npicked #= if flag then \"a\" else \"a\"\n",
        "[in KEY, picked]",
        "flag",
    ),
    ("$config\nflag #String?\n", "[in KEY:a[flag]]", "flag"),
    (
        "$config\noff #Bool = false\n",
        "[in KEY:x[if not off:a]]",
        "off",
    ),
    (
        "$config\noff #Bool = false\n",
        "[in KEY, [:x[if not off:a]]]",
        "off",
    ),
    (
        "$config\noff #Bool = false\n",
        "[in KEY:x[if off and off:a]]",
        "off",
    ),
    (
        "$config\noff #Bool = false\n",
        "[in KEY:x[if off or off:a]]",
        "off",
    ),
    (
        "$config\noff #Bool = false\n",
        "[in KEY:x[if off is true:a]]",
        "off",
    ),
    (
        "$config\noff #Bool = false\nh #= not off\n",
        "[in KEY:x[if not h:a]]",
        "off",
    ),
    (
        "$config\noff #Bool = false\nh #= [if off and off:a]\n",
        "[in KEY:x[h]]",
        "off",
    ),
    (
        "$config\ncount #I32 = 1\nnegated #= -count\n",
        "[in KEY:x[if negated < 0:a]]",
        "count",
    ),
];

#[test]
fn every_dependency_route_is_rejected_for_a_fixed_setting_and_published_for_version() {
    let surface = BuilderSurface::with_mandatory_core();
    for (declarations, insert, input) in DEPENDENCY_ROUTES {
        let mut strings = StringTable::new();
        let (_, errors) = compile_and_apply_authored_config(
            &format!(
                "{declarations}\n{}\n",
                insert.replace("KEY", "project_name")
            ),
            &surface,
            &mut strings,
        );
        assert_eq!(errors.len(), 1, "{insert}");
        assert_eq!(
            first_invalid_facts(&errors).reason,
            InvalidConfigCode::ConfigQualifierFixedField,
            "{declarations}{insert}"
        );

        let config = apply_authored_config(
            &format!("{declarations}\n{}\n", insert.replace("KEY", "version")),
            &surface,
            &mut strings,
        );
        let [dependency] = config.project_field_config_dependencies.as_slice() else {
            panic!("{insert} should publish one dependency");
        };
        assert_eq!(strings.resolve(dependency.field_name), "version");
        assert_eq!(
            dependency
                .input_names
                .iter()
                .map(|name| name.as_str())
                .collect::<Vec<_>>(),
            [*input],
            "{insert}"
        );
    }
}

#[test]
fn a_dependency_free_value_publishes_no_dependency() {
    let mut strings = StringTable::new();
    let config = apply_authored_config(
        "$config\nflag #String = \"docs\"\n\n[in project_name:docs]\n[in version:1.0]\n",
        &BuilderSurface::with_mandatory_core(),
        &mut strings,
    );

    assert!(config.project_field_config_dependencies.is_empty());
}

#[test]
fn builder_settings_may_depend_on_inputs() {
    let mut strings = StringTable::new();
    let config = apply_authored_config(
        "$config\nsite_origin #String = \"/docs\"\n\n[in origin, site_origin]\n",
        &html_builder_surface(),
        &mut strings,
    );

    assert_eq!(
        config.builder_settings.string("html", "origin"),
        Some("/docs")
    );
    assert!(config.project_field_config_dependencies.is_empty());
}

#[test]
fn rejects_fixed_limits_computed_from_inputs() {
    for name in [
        "template_const_loop_iteration_limit",
        "const_work_limit",
        "const_memory_limit_mb",
        "max_errors_per_module",
        "max_errors_per_project",
    ] {
        assert_fixed_project_input(
            &format!(
                "$config\nfirst #I32 = 1\n$config\nsecond #I32 = 2\n\n[in {name}, first + second]\n"
            ),
            name,
        );
    }
    assert_fixed_project_input(
        "$config\nflag #Bool = true\nlibraries #= if flag then [\"packages\"] else [\"vendor\"]\n\n\
         [in package_libraries, libraries]\n",
        "package_libraries",
    );
}

fn assert_fixed_project_input(source: &str, name: &str) {
    let surface = BuilderSurface::with_mandatory_core();
    let mut strings = StringTable::new();
    let (_, errors) = compile_and_apply_authored_config(source, &surface, &mut strings);
    assert_eq!(errors.len(), 1, "{source}");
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
        name
    );
    assert!(matches!(diagnostic.primary_site(), SiteRef::Local(_)));
}

// -------------------------
//  HTML Builder Settings
// -------------------------

#[test]
fn applies_html_settings_to_generic_builder_settings() {
    let mut string_table = StringTable::new();
    let config = apply_authored_config(
        "[in origin:/docs]\n[in page_url_style:no_trailing_slash]\n\
         [in redirect_index_html, false]\n[in html_lang:en-GB]\n[in html_inject_core_css, false]\n",
        &html_builder_surface(),
        &mut string_table,
    );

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

    let site_config = {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
        parse_html_site_config(&config, &mut diagnostic_strings)
    }
    .expect("the builder settings should drive site config");
    assert_eq!(site_config.origin, "/docs");
    assert_eq!(site_config.page_url_style, PageUrlStyle::NoTrailingSlash);
    assert!(!site_config.redirect_index_html);
}

#[test]
fn custom_output_roots_drive_directory_output_settings() {
    let project_root = tempfile::tempdir().expect("should create project root");
    let project_root = project_root.path().to_path_buf();
    let mut string_table = StringTable::new();
    let mut config = apply_authored_config(
        "[in dev_output:_site/dev]\n[in release_output:_site/public]\n",
        &html_builder_surface(),
        &mut string_table,
    );
    config.entry_dir = project_root.clone();

    let settings = validate_directory_output_settings(&config, &mut string_table)
        .expect("custom output roots should validate");

    assert_eq!(settings.dev.relative_path, PathBuf::from("_site/dev"));
    assert_eq!(
        settings.release.resolved_path,
        project_root.join("_site/public")
    );
}

/// Apply authored output folders, then return the first output-folder rejection.
fn output_folder_rejection(source: &str, string_table: &mut StringTable) -> InvalidConfigFacts {
    let config = apply_authored_config(source, &html_builder_surface(), string_table);
    let errors = validate_directory_output_settings(&config, string_table)
        .expect_err("an unsafe output root must be rejected");
    first_invalid_facts(&test_diagnostics(errors))
}

#[test]
fn rejects_unsafe_output_roots_with_their_folder_facts() {
    // Output folders are config text, not host paths, so each rejection carries the exact
    // authored spelling.
    let cases = [
        (
            "../outside",
            InvalidConfigCode::InvalidOutputFolderParentDirectorySegmentWithFolder,
        ),
        (
            "/absolute/path",
            InvalidConfigCode::InvalidOutputFolderAbsolutePathWithFolder,
        ),
        (
            "generated\\site",
            InvalidConfigCode::InvalidOutputFolderVisiblePathWithFolder,
        ),
    ];

    for (folder, expected_code) in cases {
        let mut string_table = StringTable::new();
        let literal = folder.replace('\\', "\\\\");
        let facts = output_folder_rejection(
            &format!("[in dev_output, \"{literal}\"]\n"),
            &mut string_table,
        );
        assert_eq!(facts.reason, expected_code);
        assert_eq!(
            resolved_fact_strings(&facts, &string_table),
            vec![folder, "dev_output"],
            "{folder}"
        );
    }

    let mut string_table = StringTable::new();
    let facts = output_folder_rejection("[in dev_output, \"\"]\n", &mut string_table);
    assert_eq!(facts.reason, InvalidConfigCode::InvalidOutputFolderEmpty);
    assert_eq!(
        resolved_fact_strings(&facts, &string_table),
        vec!["dev_output"]
    );
}

#[test]
fn rejects_identical_dev_and_release_output_folders_with_both_facts() {
    // Portable parsing treats `\` as a separator on every host, so two spellings can share one
    // output identity while remaining distinct config text.
    let cases = [
        ("output", "output"),
        ("generated\\_site", "generated\\_site"),
        ("generated\\_site", "generated/_site"),
    ];

    for (dev, release) in cases {
        let mut string_table = StringTable::new();
        let source = format!(
            "[in dev_output, \"{}\"]\n[in release_output, \"{}\"]\n",
            dev.replace('\\', "\\\\"),
            release.replace('\\', "\\\\")
        );
        let facts = output_folder_rejection(&source, &mut string_table);
        assert_eq!(facts.reason, InvalidConfigCode::OutputFoldersNotDistinct);
        assert_eq!(
            resolved_fact_strings(&facts, &string_table),
            vec![dev, release]
        );
    }
}

#[cfg(unix)]
#[test]
fn rejects_an_output_root_symlink_outside_the_project() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("should create temp dir");
    let project_root = temp.path().join("project");
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(&project_root).expect("should create project dir");
    std::fs::create_dir_all(&outside).expect("should create outside dir");
    symlink(&outside, project_root.join("_linked-output"))
        .expect("should create output-root symlink");

    let mut string_table = StringTable::new();
    let mut config = apply_authored_config(
        "[in dev_output:linked-output]\n",
        &html_builder_surface(),
        &mut string_table,
    );
    config.entry_dir = project_root;

    let errors = validate_directory_output_settings(&config, &mut string_table)
        .expect_err("an output-root symlink outside the project must fail");
    let facts = first_invalid_facts(&test_diagnostics(errors));
    assert_eq!(
        facts.reason,
        InvalidConfigCode::InvalidOutputFolderResolvesOutsideProjectRootWithFolder
    );
    assert_eq!(string_table.resolve(facts.string_ids[0]), "linked-output");
}

// -------------------------
//  SDK Builder Sections
// -------------------------

/// A surface with a `lappet` builder section that is not the HTML builder.
fn surface_with_section(name: &'static str, fields: Vec<ConfigSchemaField>) -> BuilderSurface {
    let mut surface = BuilderSurface::with_mandatory_core();
    surface
        .config_schemas
        .register_project_section(NamedConfigSectionSchema {
            name: name.into(),
            fields,
        });
    surface
        .config_schemas
        .validate()
        .expect("the test section should be a valid schema");
    surface
}

fn string_field(name: impl Into<std::borrow::Cow<'static, str>>) -> ConfigSchemaField {
    ConfigSchemaField::new(name, RootSlotType::Text)
}

fn defaulted_field(
    name: impl Into<std::borrow::Cow<'static, str>>,
    default: &str,
) -> ConfigSchemaField {
    string_field(name).default(PublicFoldedValue::String(
        crate::compiler_frontend::folded_value::OwnedFoldedString::Text(default.to_owned()),
    ))
}

fn surface_with_lappet_section() -> BuilderSurface {
    let mut fields = vec![
        defaulted_field("lappet_name", "site"),
        string_field("lappet_version"),
        ConfigSchemaField::new("draft", RootSlotType::Bool).default(PublicFoldedValue::Bool(false)),
    ];
    fields.extend(output_root_settings());
    surface_with_section("lappet", fields)
}

#[test]
fn builder_settings_land_under_their_section_with_value_spans() {
    let mut string_table = StringTable::new();
    let surface = surface_with_lappet_section();
    let config = apply_authored_config(
        "[in project_name:docs]\n[in lappet_version:1.2]\n[in draft, true]\n[in dev_output:site/dev]\n",
        &surface,
        &mut string_table,
    );

    assert_eq!(
        config.builder_settings.string("lappet", "lappet_version"),
        Some("1.2")
    );
    assert_eq!(
        config.builder_settings.string("lappet", "lappet_name"),
        Some("site")
    );
    assert_eq!(config.builder_settings.bool("lappet", "draft"), Some(true));
    assert_eq!(config.version, None);
    assert_eq!(config.output_roots.dev_output.as_deref(), Some("site/dev"));
    assert_eq!(config.builder_settings.string("lappet", "dev_output"), None);
    assert_eq!(config.setting_span("lappet_version"), None);

    let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
    let mut span_of = |name: &str| {
        config
            .builder_config_diagnostic(
                "lappet",
                name,
                InvalidConfigReason::EmptyProjectSetting,
                &mut diagnostic_strings,
            )
            .primary_span()
    };
    assert!(span_of("lappet_version").is_some());
    assert_eq!(
        span_of("lappet_name"),
        None,
        "defaults have no authored span"
    );
}

#[test]
fn an_absent_config_applies_the_same_builder_defaults_as_an_empty_one() {
    let surface = surface_with_lappet_section();
    let mut string_table = StringTable::new();
    let empty = apply_authored_config("", &surface, &mut string_table);
    let (absent, errors) = apply_without_config(&surface);

    assert!(errors.is_empty(), "unexpected diagnostics: {errors:?}");
    for config in [empty, absent] {
        assert_eq!(
            config.builder_settings.string("lappet", "lappet_name"),
            Some("site")
        );
        assert_eq!(
            config.builder_settings.string("lappet", "lappet_version"),
            None
        );
        assert_eq!(config.builder_settings.bool("lappet", "draft"), Some(false));
        assert_eq!(config.output_roots.dev_output.as_deref(), Some("_dev"));
        assert_eq!(
            config.output_roots.release_output.as_deref(),
            Some("_release")
        );
    }
}

#[test]
fn an_omitted_required_setting_is_diagnosed_with_and_without_a_config_file() {
    let surface = surface_with_section("retry", vec![string_field("level").required()]);
    let mut string_table = StringTable::new();

    let (_, authored) =
        compile_and_apply_authored_config("[in version:1.0]\n", &surface, &mut string_table);
    let (_, absent) = apply_without_config(&surface);

    for errors in [authored, absent] {
        assert_eq!(errors.len(), 1);
        assert_eq!(
            first_invalid_facts(&errors).reason,
            InvalidConfigCode::MissingRequiredSetting
        );
    }
}

#[test]
fn several_sections_store_values_under_their_own_section() {
    let mut surface = BuilderSurface::with_mandatory_core();
    let runtime_section = format!("builder_{}", 17);
    let runtime_field = format!("setting_{}", 23);
    let mut owner = vec![defaulted_field("alpha", "a")];
    owner.extend(output_root_settings());
    for section in [
        NamedConfigSectionSchema {
            name: "owner".into(),
            fields: owner,
        },
        NamedConfigSectionSchema {
            name: runtime_section.clone().into(),
            fields: vec![string_field(runtime_field.clone()).required()],
        },
    ] {
        surface.config_schemas.register_project_section(section);
    }
    let mut string_table = StringTable::new();

    let config = apply_authored_config(
        &format!("[in {runtime_field}:runtime]\n"),
        &surface,
        &mut string_table,
    );

    assert_eq!(config.builder_settings.string("owner", "alpha"), Some("a"));
    assert_eq!(
        config
            .builder_settings
            .string(&runtime_section, &runtime_field),
        Some("runtime")
    );
}
