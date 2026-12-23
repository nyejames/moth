//! Project config compilation service tests.
//!
//! The service compiles a standalone source to owned folded values and package requests with
//! authored spans. Unlike the build integration tests, these tests can inspect that handoff
//! without constructing a project or resolving any packages.

use super::{
    CompiledConfigSource, ConfigCompilationOutcome, ConfigCompilationRequest,
    SuppliedConfigSetting, compile_config_source,
};
use crate::build_system::build::BackendBuilder;
use crate::builder_surface::{BuilderSurface, SourceFileKind};
use crate::compiler_frontend::build_config::PrimitiveBuildValue;
use crate::compiler_frontend::compiler_errors::{CompilationOutcome, CompilationResult};
use crate::compiler_frontend::compiler_messages::DiagnosticSeverity;
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::UnknownValueNameView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    InvalidConfigView, InvalidDependencyClauseView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    InvalidNumberLiteralView, NumberLiteralCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::folded_value::{OwnedFoldedString, PublicFoldedValue};
use crate::compiler_frontend::source::ExtendedSpanBuilder;
use crate::compiler_frontend::source::{SourceDatabase, SourceId, SourceKind};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::{TokenIndex, TokenTag, TokenizerEntryMode};
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use moth_lexical::numeric::parse::NumberLiteralErrorReason;
use std::path::Path;

fn text(text: &str) -> PublicFoldedValue {
    PublicFoldedValue::String(OwnedFoldedString::Text(text.to_owned()))
}

/// The value an optional receiver publishes for authored text.
fn present(value: &str) -> PublicFoldedValue {
    PublicFoldedValue::OptionSome(Box::new(text(value)))
}

fn setting<'a>(compiled: &'a CompiledConfigSource, name: &str) -> &'a SuppliedConfigSetting {
    compiled
        .settings
        .iter()
        .find(|setting| setting.name.as_str() == name)
        .unwrap_or_else(|| panic!("setting '{name}' should be supplied"))
}

fn input_names(setting: &SuppliedConfigSetting) -> Vec<&str> {
    setting
        .input_names
        .iter()
        .map(|name| name.as_str())
        .collect()
}

fn compile_project_source(
    source_code: &str,
    inputs: &crate::compiler_frontend::build_config::BuildConfigInputSet,
    globals: &crate::compiler_frontend::build_config::BuilderConfigGlobalSet,
) -> Result<(CompiledConfigSource, StringTable), PreparedFailure> {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let surface = BuilderSurface::with_mandatory_core();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let outcome = compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code,
            style_directives: &style_directives,
            destinations: surface.config_schemas.destinations(),
            reserved_record_names: &["project"],
            binding_packages: &surface.binding_packages,
            build_config_inputs: inputs,
            builder_config_globals: globals,
        },
        &mut string_table,
    );
    Ok((outcome.result?, string_table))
}

fn config_failure_boundary(failure: PreparedFailure) -> CompilationResult<()> {
    let mut accumulator = BoundaryAccumulator::new();
    match failure {
        PreparedFailure::Diagnosed(batch) => accumulator.append_prepared(batch, None),
        PreparedFailure::Infrastructure(errors) => accumulator.append_infrastructure(errors),
    }
    accumulator
        .finish(InstallMode::Unfrozen)
        .map(CompilationOutcome::Diagnosed)
}

fn config_failure_reports(
    result: &CompilationResult<()>,
) -> &crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet {
    match result {
        Ok(CompilationOutcome::Diagnosed(reports)) => reports,
        Err(_) => panic!("expected diagnosed config result, got infrastructure errors"),
        Ok(CompilationOutcome::Success { .. }) => {
            panic!("expected diagnosed config result, got successful compilation")
        }
    }
}

fn assert_config_failure_identity(
    failure: PreparedFailure,
    expected_code: &str,
    expected_reason_key: Option<&str>,
) {
    let boundary = config_failure_boundary(failure);
    assert_config_failure_identity_in_boundary(&boundary, expected_code, expected_reason_key);
}

fn assert_config_failure_identity_in_boundary(
    result: &CompilationResult<()>,
    expected_code: &str,
    expected_reason_key: Option<&str>,
) {
    let reports = config_failure_reports(result);
    assert!(
        reports
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, view)| {
                view.descriptor().code == expected_code && view.reason_key() == expected_reason_key
            }),
        "expected {expected_code} ({expected_reason_key:?}), got {result:?}",
    );
}

#[test]
fn config_projects_text_completed_through_a_typed_helper() {
    let (compiled, strings) = compile_project_source(
        "frame #[8 Char] = [:[from]]\n\n[in project_name, [:[frame:typed]]]\n",
        &Default::default(),
        &Default::default(),
    )
    .expect("a typed helper projects like any other private constant");
    let [setting] = compiled.settings.as_slice() else {
        panic!("only the insert supplies a setting; the helper stays private");
    };
    assert_eq!(setting.name.as_str(), "project_name");
    assert_eq!(setting.value, text("typed"));
    assert!(setting.input_names.is_empty());
    let _ = strings;
}

#[test]
fn compiles_one_authored_source_to_settings_with_key_and_value_spans() {
    let mut string_table = StringTable::new();
    let surface = BuilderSurface::with_mandatory_core();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let source_code = "[in project_name:docs]\n[in author, \"Docs\"]\n[in license:]\n";

    let outcome = compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code,
            style_directives: &style_directives,
            destinations: surface.config_schemas.destinations(),
            reserved_record_names: &["project"],
            binding_packages: &surface.binding_packages,
            build_config_inputs: &Default::default(),
            builder_config_globals: &Default::default(),
        },
        &mut string_table,
    );
    let compiled = outcome
        .result
        .expect("an authored config source should compile to supplied settings");
    let resolver = outcome.span_builder.resolver_for(outcome.file_id);
    let spelled = |span: crate::compiler_frontend::source::SourceSpan| {
        let range = span.resolve_with(resolver);
        &source_code[range.start() as usize..range.end() as usize]
    };

    assert_eq!(
        compiled
            .settings
            .iter()
            .map(|setting| (
                setting.name.as_str(),
                &setting.value,
                spelled(setting.key_span),
                spelled(setting.value_span.expect("authored value span")),
            ))
            .collect::<Vec<_>>(),
        [
            ("project_name", &text("docs"), "project_name", "docs"),
            ("author", &present("Docs"), "author", "\"Docs\""),
            // An empty body has no value to point at.
            ("license", &present(""), "license", "license"),
        ]
    );
}

#[test]
fn config_constant_above_the_i32_width_reports_out_of_range() {
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    // One past the `I32` maximum: an untyped config literal materialises at the exact default
    // width, so this authored constant never folds.
    let source = "limit #= 3_000_000_000\n";

    let messages = compile_project_source(source, &inputs, &globals)
        .err()
        .expect("a config constant above the I32 width must not fold");
    let boundary = config_failure_boundary(messages);
    assert_config_failure_identity_in_boundary(
        &boundary,
        "MOTH-SYNTAX-0008",
        Some("invalid_number_literal.outside_fixed_scalar_range"),
    );
    let (_, diagnostic) = config_failure_reports(&boundary)
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("config overflow should produce an error diagnostic");
    let facts = diagnostic
        .family_view::<InvalidNumberLiteralView>()
        .expect("number-literal diagnostic should retain typed facts");
    let expected_reason = NumberLiteralErrorReason::OutsideFixedScalarRange(FixedScalar::I32);
    let (expected_code, expected_scalar, expected_scale) =
        NumberLiteralCode::split(&expected_reason);
    assert_eq!(facts.code, expected_code);
    assert_eq!(facts.scalar, expected_scalar);
    assert_eq!(facts.scale, expected_scale);
}

#[test]
fn diagnosed_late_config_stage_retains_tokenizer_span_builder() {
    let long_value = "x".repeat(1500);
    let source_code = format!("value #= \"{long_value}\"\nentry_root = \"src\"\n");
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let surface = BuilderSurface::with_mandatory_core();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let authored_path = Path::new("project/@config.moth");
    let canonical_path = Path::new("/project/@config.moth");
    let mut source_files = SourceDatabase::empty();
    let file_id = source_files
        .insert(
            canonical_path.to_path_buf(),
            SourceKind::Compiler(SourceFileKind::Moth),
            canonical_path,
            None,
            &mut string_table,
        )
        .expect("the config source should register");
    source_files
        .retain_text(file_id, source_code)
        .expect("the snapshot should load");
    let source_code = source_files
        .retained_text(file_id)
        .expect("the snapshot should remain owned");
    let authored_scope = path_fork
        .try_intern_filesystem_path(authored_path, &mut string_table)
        .expect("the authored path should be UTF-8");
    // A reference lexer pass captures the literal's local span; the span rows land in a
    // throwaway reference builder, so the service's independent builder must re-encode the
    // same bytes for the retained-span assertion below.
    let mut reference_builder = ExtendedSpanBuilder::new();
    let reference_tokens = tokenize(
        source_code,
        authored_scope,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        file_id,
        &mut reference_builder,
    )
    .expect("the config should tokenize before its later dialect rejection");
    let literal_span = (0..reference_tokens.tokens.len())
        .filter_map(|index| {
            let token_index =
                TokenIndex::try_from_index(index).expect("the reference token index should fit");
            let token = reference_tokens
                .tokens
                .token(token_index)
                .expect("the reference token index should resolve");
            if token.tag() != TokenTag::STRING_SLICE_LITERAL {
                return None;
            }
            assert_eq!(
                token
                    .string_spelling(&string_table)
                    .expect("the string literal payload should resolve"),
                Some(long_value.as_str())
            );
            Some(token.span())
        })
        .next()
        .expect("the reference lexer should produce the long literal");
    drop(reference_tokens);
    drop(reference_builder);

    let outcome = compile_config_source(
        ConfigCompilationRequest {
            authored_path,
            file_id,
            source_code,
            style_directives: &style_directives,
            destinations: surface.config_schemas.destinations(),
            reserved_record_names: &["project"],
            binding_packages: &surface.binding_packages,
            build_config_inputs: &crate::compiler_frontend::build_config::BuildConfigInputSet::new(
            ),
            builder_config_globals:
                &crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new(),
        },
        &mut string_table,
    );
    let failure = outcome
        .result
        .err()
        .expect("a later config dialect rejection should produce diagnostics");
    assert_config_failure_identity(
        failure,
        "MOTH-CONFIG-0001",
        Some("invalid_config.plain_binding_unsupported"),
    );

    assert_eq!(outcome.file_id, file_id);
    let builder = &outcome.span_builder;
    let literal_range = literal_span.resolve_with(builder.resolver());
    assert_eq!(
        source_code.get(literal_range.start() as usize..literal_range.end() as usize),
        Some(format!("\"{long_value}\"").as_str())
    );
}

#[test]
fn rejects_config_local_nominal_values_with_structured_diagnostics() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let surface = BuilderSurface::with_mandatory_core();
    let style_directives = StyleDirectiveRegistry::built_ins();

    let messages = compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code: "Inner = (\n    x I32,\n)\nOuter = (\n    inner Inner,\n)\nouter #= Outer(Inner(1))\n",
            style_directives: &style_directives,
            destinations: surface.config_schemas.destinations(),
            reserved_record_names: &["project"],
            binding_packages: &surface.binding_packages,
            build_config_inputs: &crate::compiler_frontend::build_config::BuildConfigInputSet::new(),
            builder_config_globals: &crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new(),
        },
        &mut string_table,
    )
    .result
    .err()
    .expect("config-local nominal values should not become InfrastructureFailure");

    assert_config_failure_identity(
        messages,
        "MOTH-CONFIG-0001",
        Some("invalid_config.named_type_unsupported"),
    );
}

#[test]
fn rejects_authored_plain_bindings_inside_the_service() {
    // `entry_root = "src"` is a plain runtime binding: the service rejects the start-body
    // statement itself instead of handing an AST node to build-side validation.
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let surface = BuilderSurface::with_mandatory_core();
    let style_directives = StyleDirectiveRegistry::built_ins();

    let messages = compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code: "entry_root = \"src\"\n",
            style_directives: &style_directives,
            destinations: surface.config_schemas.destinations(),
            reserved_record_names: &["project"],
            binding_packages: &surface.binding_packages,
            build_config_inputs: &crate::compiler_frontend::build_config::BuildConfigInputSet::new(
            ),
            builder_config_globals:
                &crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new(),
        },
        &mut string_table,
    )
    .result
    .err()
    .expect("a plain config binding should be rejected by the compiler service");

    assert_config_failure_identity(
        messages,
        "MOTH-CONFIG-0001",
        Some("invalid_config.plain_binding_unsupported"),
    );
}

#[test]
fn start_is_an_ordinary_config_constant_name() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let surface = BuilderSurface::with_mandatory_core();
    let style_directives = StyleDirectiveRegistry::built_ins();

    let compiled = compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code: "start #= \"ordinary\"\n\n[in project_name, start]\n",
            style_directives: &style_directives,
            destinations: surface.config_schemas.destinations(),
            reserved_record_names: &["project"],
            binding_packages: &surface.binding_packages,
            build_config_inputs: &crate::compiler_frontend::build_config::BuildConfigInputSet::new(
            ),
            builder_config_globals:
                &crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new(),
        },
        &mut string_table,
    )
    .result
    .expect("a compile-time constant named start is ordinary config source");

    assert_eq!(compiled.settings[0].value, text("ordinary"));
}

#[test]
fn authored_start_function_in_config_uses_the_ordinary_rejection() {
    // Config is compile-time-only, so an authored function is rejected like any other. The
    // rejection must not depend on the declaration's spelling.
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let surface = BuilderSurface::with_mandatory_core();
    let style_directives = StyleDirectiveRegistry::built_ins();

    for function_name in ["start", "helper"] {
        let source =
            format!("{function_name} {{  -> I32:\n    return 1\n}}\n\nentry_root = \"src\"\n");
        let failure = compile_config_source(
            ConfigCompilationRequest {
                authored_path: Path::new("project/@config.moth"),
                file_id: SourceId::COMPILATION_ROOT,
                source_code: &source,
                style_directives: &style_directives,
                destinations: surface.config_schemas.destinations(),
                reserved_record_names: &["project"],
                binding_packages: &surface.binding_packages,
                build_config_inputs:
                    &crate::compiler_frontend::build_config::BuildConfigInputSet::new(),
                builder_config_globals:
                    &crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new(),
            },
            &mut string_table,
        )
        .result
        .err()
        .expect("config rejects authored functions");

        let result = config_failure_boundary(failure);
        let errors: Vec<_> = config_failure_reports(&result)
            .iter_severity(DiagnosticSeverity::Error)
            .map(|(_, view)| (view.descriptor().code, view.reason_key()))
            .collect();
        assert_eq!(
            errors,
            vec![(
                "MOTH-CONFIG-0001",
                Some("invalid_config.function_unsupported")
            )],
            "function named {function_name}"
        );
    }
}

#[test]
fn rejects_implicit_sibling_field_reference_inside_a_record() {
    // Record fields resolve through the enclosing constant scope only: a sibling field name
    // is not a constant, so reusing it must be rejected instead of resolving implicitly.
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let surface = BuilderSurface::with_mandatory_core();
    let style_directives = StyleDirectiveRegistry::built_ins();

    let messages = compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code: "labels #= (\n    name = \"docs\",\n    alias = name,\n)\n",
            style_directives: &style_directives,
            destinations: surface.config_schemas.destinations(),
            reserved_record_names: &["project"],
            binding_packages: &surface.binding_packages,
            build_config_inputs: &crate::compiler_frontend::build_config::BuildConfigInputSet::new(
            ),
            builder_config_globals:
                &crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new(),
        },
        &mut string_table,
    )
    .result
    .err()
    .expect("an implicit sibling field reference should be rejected by the compiler service");

    let boundary = config_failure_boundary(messages);
    assert_config_failure_identity_in_boundary(&boundary, "MOTH-RULE-0034", None);
    let (report, diagnostic) = config_failure_reports(&boundary)
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| view.descriptor().code == "MOTH-RULE-0034")
        .expect("unknown sibling field should produce an unknown-value diagnostic");
    let facts = diagnostic
        .family_view::<UnknownValueNameView>()
        .expect("unknown-value diagnostic should retain its authored name");
    assert_eq!(
        DiagnosticRenderContext::for_report(report)
            .string_table
            .resolve(facts.name),
        "name"
    );
}

#[test]
fn top_level_config_contract_can_be_referenced_from_a_builder_setting() {
    // Only top-level compile-time declarations carry `$config` contracts. A builder setting may
    // still depend on one of those contracts.
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let surface = HtmlProjectBuilder::new().frontend_surface();
    let style_directives = StyleDirectiveRegistry::built_ins();

    let compiled = compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code: "$config\norigin #String = \"/docs\"\n\n[in origin, origin]\n",
            style_directives: &style_directives,
            destinations: surface.config_schemas.destinations(),
            reserved_record_names: &["project", "html"],
            binding_packages: &surface.binding_packages,
            build_config_inputs: &crate::compiler_frontend::build_config::BuildConfigInputSet::new(
            ),
            builder_config_globals:
                &crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new(),
        },
        &mut string_table,
    )
    .result
    .expect("a top-level contract referenced by a builder section field should fold");

    let setting = setting(&compiled, "origin");
    assert_eq!(setting.value, text("/docs"));
    assert_eq!(input_names(setting), ["origin"]);
}

#[test]
fn declaration_config_bootstrap_resolves_explicit_input_before_project_fold() {
    let mut inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    inputs
        .insert(
            crate::compiler_frontend::build_config::BuildConfigInputEntry::new(
                crate::compiler_frontend::build_config::BuildInputName::new("release_version")
                    .expect("release_version is valid"),
                PrimitiveBuildValue::String("2.0".to_owned()),
                crate::compiler_frontend::build_config::BuildConfigValueLocation::Command(
                    crate::compiler_frontend::build_config::BuildCommandLocation::new(0),
                ),
            ),
        )
        .expect("the explicit input name is unique");
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let (compiled, _) = compile_project_source(
        "$config\n\
         release_version #String = \"authored\"\n\n\
         [in project_name:docs]\n\
         [in version, release_version]\n",
        &inputs,
        &globals,
    )
    .expect("the declaration-owned input should fold before the project field");
    assert_eq!(setting(&compiled, "version").value, present("2.0"));
    let input_record = compiled
        .resolution_records
        .iter()
        .find(|record| record.input_name.as_str() == "release_version")
        .expect("the declaration-owned input record should be retained");
    assert_eq!(
        input_record.origin,
        crate::compiler_frontend::build_config::BuildConfigValueOrigin::ExplicitInput
    );
}

#[test]
fn declaration_config_bootstrap_validates_default_before_explicit_provider() {
    let mut inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    inputs
        .insert(
            crate::compiler_frontend::build_config::BuildConfigInputEntry::new(
                crate::compiler_frontend::build_config::BuildInputName::new("release_version")
                    .expect("release_version is valid"),
                PrimitiveBuildValue::String("provided".to_owned()),
                crate::compiler_frontend::build_config::BuildConfigValueLocation::Command(
                    crate::compiler_frontend::build_config::BuildCommandLocation::new(0),
                ),
            ),
        )
        .expect("the explicit input name is unique");
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let Err(messages) = compile_project_source(
        "$config\n\
         release_version #String = 1\n\n\
         [in project_name:docs]\n\
         [in version, release_version]\n",
        &inputs,
        &globals,
    ) else {
        panic!("an invalid authored fallback must fail before an explicit provider is applied");
    };
    assert_config_failure_identity(
        messages,
        "MOTH-CONFIG-0001",
        Some("invalid_config.config_input_type_mismatch"),
    );
}

#[test]
fn declaration_config_bootstrap_uses_builder_global_and_validates_default() {
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let mut globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    globals
        .insert(
            crate::compiler_frontend::build_config::BuildInputName::new("release_version")
                .expect("release_version is valid"),
            PrimitiveBuildValue::String("builder".to_owned()),
        )
        .expect("the builder global name is unique");
    let (compiled, _) = compile_project_source(
        "$config\n\
         release_version #String = \"authored\"\n\n\
         [in project_name:docs]\n\
         [in version, release_version]\n",
        &inputs,
        &globals,
    )
    .expect("the builder global should override a valid authored default");
    assert_eq!(setting(&compiled, "version").value, present("builder"));

    let Err(messages) = compile_project_source(
        "$config\n\
         release_version #String = 1\n\n\
         [in project_name:docs]\n\
         [in version, release_version]\n",
        &inputs,
        &globals,
    ) else {
        panic!("an invalid authored fallback must fail even when a builder global exists");
    };
    assert_config_failure_identity(
        messages,
        "MOTH-CONFIG-0001",
        Some("invalid_config.config_input_type_mismatch"),
    );
}

#[test]
fn declaration_config_bootstrap_supports_required_omission_and_optional_absence() {
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let (compiled, _) = compile_project_source(
        "$config\n\
         release_version #String = \"authored\"\n\
         $config\n\
         optional_author #String?\n\n\
         [in project_name:docs]\n\
         [in version, release_version]\n\
         [in author, optional_author]\n",
        &inputs,
        &globals,
    )
    .expect("a defaulted required input and optional absence should fold");
    assert_eq!(
        setting(&compiled, "author").value,
        PublicFoldedValue::OptionNone
    );
}

#[test]
fn declaration_config_bootstrap_resolves_required_omission_and_rejects_missing_input() {
    let mut inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    inputs
        .insert(
            crate::compiler_frontend::build_config::BuildConfigInputEntry::new(
                crate::compiler_frontend::build_config::BuildInputName::new("release_version")
                    .expect("release_version is valid"),
                PrimitiveBuildValue::String("2.0".to_owned()),
                crate::compiler_frontend::build_config::BuildConfigValueLocation::Command(
                    crate::compiler_frontend::build_config::BuildCommandLocation::new(0),
                ),
            ),
        )
        .expect("the explicit input name is unique");
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let (compiled, _) = compile_project_source(
        "$config\n\
         release_version #String\n\n\
         [in project_name:docs]\n\
         [in version, release_version]\n",
        &inputs,
        &globals,
    )
    .expect("an explicit input should satisfy an omitted required declaration");
    assert_eq!(setting(&compiled, "version").value, present("2.0"));
}

#[test]
fn declaration_config_bootstrap_preserves_multiple_folded_input_dependencies() {
    let (compiled, _) = compile_project_source(
        "$config\n\
         first_value #I32 = 1\n\
         $config\n\
         second_value #I32 = 2\n\n\
         [in max_errors_per_module, first_value + second_value]\n",
        &Default::default(),
        &Default::default(),
    )
    .expect("a folded setting should retain every declaration-owned dependency");

    assert_eq!(
        input_names(setting(&compiled, "max_errors_per_module")),
        ["first_value", "second_value"]
    );
}
#[test]
fn declaration_config_bootstrap_tracks_template_fold_provenance() {
    let (compiled, _) = compile_project_source(
        "$config\n\
         release_version #String = \"1.2\"\n\n\
         [in version, [: v-[release_version]]]\n",
        &Default::default(),
        &Default::default(),
    )
    .expect("a template-folded setting should retain declaration-owned provenance");

    let version = setting(&compiled, "version");
    assert_eq!(version.value, present(" v-1.2"));
    assert_eq!(input_names(version), ["release_version"]);
}

#[test]
fn an_insert_may_read_a_constant_declared_later() {
    // Inserts are const templates, which fold after every constant in the file.
    let (compiled, _) = compile_project_source(
        "[in project_name:docs]\n\
         [in version, release_version]\n\n\
         $config\n\
         release_version #String = \"authored\"\n",
        &Default::default(),
        &Default::default(),
    )
    .expect("an insert may name a later constant");

    assert_eq!(setting(&compiled, "version").value, present("authored"));
}

#[test]
fn declaration_config_uses_explicit_typed_input() {
    let mut inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    inputs
        .insert(
            crate::compiler_frontend::build_config::BuildConfigInputEntry::new(
                crate::compiler_frontend::build_config::BuildInputName::new("version")
                    .expect("version is a valid build input name"),
                PrimitiveBuildValue::String("2.0".to_owned()),
                crate::compiler_frontend::build_config::BuildConfigValueLocation::Command(
                    crate::compiler_frontend::build_config::BuildCommandLocation::new(0),
                ),
            ),
        )
        .expect("the explicit input name is unique");
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let (compiled, _) = compile_project_source(
        "$config\n\
         version #String\n\n\
         [in project_name:docs]\n\
         [in version, version]\n",
        &inputs,
        &globals,
    )
    .expect("an explicit typed input should satisfy the project contract");
    assert_eq!(setting(&compiled, "version").value, present("2.0"));
}

#[test]
fn declaration_config_uses_builder_global_before_default() {
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let mut globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    globals
        .insert(
            crate::compiler_frontend::build_config::BuildInputName::new("version")
                .expect("version is a valid build input name"),
            PrimitiveBuildValue::String("builder".to_owned()),
        )
        .expect("builder global name should be platform-neutral");
    let (compiled, _) = compile_project_source(
        "$config\n\
         version #String = \"authored\"\n\n\
         [in project_name:docs]\n\
         [in version, version]\n",
        &inputs,
        &globals,
    )
    .expect("a builder global should satisfy the project contract");
    assert_eq!(setting(&compiled, "version").value, present("builder"));
}

#[test]
fn declaration_config_uses_authored_default() {
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let (compiled, _) = compile_project_source(
        "$config\n\
         version #String = \"authored\"\n\n\
         [in project_name:docs]\n\
         [in version, version]\n",
        &inputs,
        &globals,
    )
    .expect("an authored default should satisfy the project contract");
    assert_eq!(setting(&compiled, "version").value, present("authored"));
}

#[test]
fn declaration_config_optional_absence_folds_to_option_none() {
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let (compiled, _) = compile_project_source(
        "$config\n\
         author #String?\n\n\
         [in project_name:docs]\n\
         [in author, author]\n",
        &inputs,
        &globals,
    )
    .expect("optional config input may be absent");
    assert_eq!(
        setting(&compiled, "author").value,
        PublicFoldedValue::OptionNone
    );
}
#[test]
fn declaration_config_keeps_private_input_contract_types() {
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let (compiled, _) = compile_project_source(
        "$config\nlabel #String = \"text\"\n\
         $config\ncount #I32 = 7\n\
         $config\nratio #F64 = 1.25\n\
         $config\nready #Bool = true\n\
         $config\nmarker #Char = 'c'\n\
         $config\noptional_label #String? = none\n\
         $config\noptional_count #I32? = 9\n\
         [in project_name:docs]\n",
        &inputs,
        &globals,
    )
    .expect("private inputs accept primitive and optional contracts");

    let input_value = |name: &str| {
        compiled
            .resolution_records
            .iter()
            .find(|record| record.input_name.as_str() == name)
            .unwrap_or_else(|| panic!("input '{name}' should be present"))
            .value
            .clone()
    };

    assert_eq!(
        input_value("label"),
        Some(PrimitiveBuildValue::String("text".to_owned()))
    );
    assert_eq!(
        input_value("count"),
        Some(PrimitiveBuildValue::Fixed(
            FixedScalarValue::signed(FixedScalar::I32, 7).expect("I32 literal in range")
        ))
    );
    assert_eq!(
        input_value("ratio"),
        Some(PrimitiveBuildValue::Fixed(
            FixedScalarValue::binary_float(FixedScalar::F64, 1.25).expect("1.25 is exact at F64")
        ))
    );
    assert_eq!(input_value("ready"), Some(PrimitiveBuildValue::Bool(true)));
    assert_eq!(input_value("marker"), Some(PrimitiveBuildValue::Char('c')));
    assert_eq!(input_value("optional_label"), None);
    assert_eq!(
        input_value("optional_count"),
        Some(PrimitiveBuildValue::Fixed(
            FixedScalarValue::signed(FixedScalar::I32, 9).expect("I32 literal in range")
        ))
    );
}

#[test]
fn declaration_config_required_reports_missing_input() {
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let Err(messages) = compile_project_source(
        "$config\n\
         version #String\n\n\
         [in project_name:docs]\n\
         [in version, version]\n",
        &inputs,
        &globals,
    ) else {
        panic!("a required config contract without input or default must fail");
    };
    assert_config_failure_identity(
        messages,
        "MOTH-CONFIG-0001",
        Some("invalid_config.missing_config_input"),
    );
}

#[test]
fn declaration_config_rejects_indirect_and_non_text_collection_contract_types() {
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    for spelling in [
        "Version",
        "provider.String",
        "[3 Char]",
        "[I32]",
        "[String]",
    ] {
        let Err(messages) = compile_project_source(
            &format!(
                "$config\n\
                 version #{spelling} = \"1.0\"\n\n\
                 [in project_name:docs]\n\
                 [in version, version]\n"
            ),
            &inputs,
            &globals,
        ) else {
            panic!("{spelling} must not enter config resolution");
        };
        assert_config_failure_identity(
            messages,
            "MOTH-CONFIG-0001",
            Some("invalid_config.config_qualifier_unsupported_type"),
        );
    }
}

#[test]
fn declaration_config_rejects_mismatched_typed_input() {
    let mut inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    inputs
        .insert(
            crate::compiler_frontend::build_config::BuildConfigInputEntry::new(
                crate::compiler_frontend::build_config::BuildInputName::new("version")
                    .expect("version is a valid build input name"),
                PrimitiveBuildValue::Fixed(
                    FixedScalarValue::signed(FixedScalar::I32, 7).expect("7 fits I32"),
                ),
                crate::compiler_frontend::build_config::BuildConfigValueLocation::Command(
                    crate::compiler_frontend::build_config::BuildCommandLocation::new(0),
                ),
            ),
        )
        .expect("the explicit input name is unique");
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let Err(messages) = compile_project_source(
        "$config\n\
         version #String\n\n\
         [in project_name:docs]\n\
         [in version, version]\n",
        &inputs,
        &globals,
    ) else {
        panic!("an I32 input must not satisfy a String contract");
    };
    let boundary = config_failure_boundary(messages);
    assert_config_failure_identity_in_boundary(
        &boundary,
        "MOTH-CONFIG-0001",
        Some("invalid_config.config_input_type_mismatch"),
    );
    let (_, diagnostic) = config_failure_reports(&boundary)
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| {
            view.descriptor().code == "MOTH-CONFIG-0001"
                && view.reason_key() == Some("invalid_config.config_input_type_mismatch")
        })
        .expect("an input type mismatch diagnostic should be present");
    let facts = diagnostic
        .family_view::<InvalidConfigView>()
        .expect("config input mismatch should retain typed facts");
    assert_eq!(facts.provided_argument_index, Some(0));
}
#[test]
fn declaration_config_validates_authored_default_before_provider() {
    let mut inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    inputs
        .insert(
            crate::compiler_frontend::build_config::BuildConfigInputEntry::new(
                crate::compiler_frontend::build_config::BuildInputName::new("version")
                    .expect("version is a valid build input name"),
                PrimitiveBuildValue::String("provided".to_owned()),
                crate::compiler_frontend::build_config::BuildConfigValueLocation::Command(
                    crate::compiler_frontend::build_config::BuildCommandLocation::new(2),
                ),
            ),
        )
        .expect("the explicit input name is unique");
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let Err(messages) = compile_project_source(
        "$config\n\
         version #String = 7\n\n\
         [in project_name:docs]\n\
         [in version, version]\n",
        &inputs,
        &globals,
    ) else {
        panic!("an invalid authored default must not be masked by a compatible input");
    };
    assert_config_failure_identity(
        messages,
        "MOTH-CONFIG-0001",
        Some("invalid_config.config_input_type_mismatch"),
    );
}

#[test]
fn config_source_contract_is_accepted_in_project_config_file() {
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let (compiled, _) = compile_project_source(
        "$config\n\
         version #String = \"source\"\n\n\
         [in project_name:docs]\n",
        &inputs,
        &globals,
    )
    .expect("top-level config declarations are valid bootstrap inputs");
    let version = compiled
        .resolution_records
        .iter()
        .find(|record| record.input_name.as_str() == "version")
        .expect("the top-level input contract should survive bootstrap");
    assert!(matches!(
        &version.value,
        Some(PrimitiveBuildValue::String(value))
            if value == "source"
    ));
}

#[test]
fn declaration_config_accepts_folded_optional_default() {
    let inputs = crate::compiler_frontend::build_config::BuildConfigInputSet::new();
    let globals = crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new();
    let (compiled, _) = compile_project_source(
        "fallback #String? = \"fallback\"\n\
         $config\n\
         version #String? = fallback\n\n\
         [in project_name:docs]\n\
         [in version, version]\n",
        &inputs,
        &globals,
    )
    .expect("a folded optional helper should satisfy the direct project contract");
    assert_eq!(
        setting(&compiled, "version").value,
        PublicFoldedValue::OptionSome(Box::new(text("fallback")))
    );
}

#[test]
fn preparation_config_diagnostics_retain_their_original_source_spans() {
    let cases = [
        (
            "value #= 1\nvalue #= 2\n",
            "invalid_config.duplicate_key",
            "value",
        ),
        (
            "@core/math sin\n",
            "invalid_dependency_clause.dependency_clause_not_allowed",
            "@core/math",
        ),
        (
            "logo #= @assets/logo.svg\n",
            "invalid_config.file_value_path_unsupported",
            "@assets/logo.svg",
        ),
        (
            "helper { :\n}\n",
            "invalid_config.function_unsupported",
            "helper",
        ),
    ];
    let long_value = "🦋".repeat(600);
    for (suffix, expected_reason, expected_text) in cases {
        let source = format!("padding #= \"{long_value}\"\n{suffix}");
        let mut strings = StringTable::new();
        let _path_fork = PathInternerFork::empty();
        let surface = BuilderSurface::with_mandatory_core();
        let directives = StyleDirectiveRegistry::built_ins();
        let authored_path = Path::new("project/@config.moth");
        let canonical_path = Path::new("/project/@config.moth");
        let sources = SourceDatabase::build([canonical_path], canonical_path, None, &mut strings)
            .expect("the config source registers before compilation");
        let file_id = sources.get_by_canonical_path(canonical_path).unwrap().id;
        let outcome = compile_config_source(
            ConfigCompilationRequest {
                authored_path,
                file_id,
                source_code: &source,
                style_directives: &directives,
                destinations: surface.config_schemas.destinations(),
                reserved_record_names: &["project"],
                binding_packages: &surface.binding_packages,
                build_config_inputs:
                    &crate::compiler_frontend::build_config::BuildConfigInputSet::new(),
                builder_config_globals:
                    &crate::compiler_frontend::build_config::BuilderConfigGlobalSet::new(),
            },
            &mut strings,
        );
        let messages = outcome
            .result
            .err()
            .expect("preparation must reject this config surface");
        let boundary = config_failure_boundary(messages);
        let diagnostics = config_failure_reports(&boundary)
            .iter_severity(DiagnosticSeverity::Error)
            .collect::<Vec<_>>();
        assert_eq!(diagnostics.len(), 1, "fixture {suffix:?}");
        let (_, diagnostic) = diagnostics[0];
        assert_eq!(
            diagnostic.reason_key(),
            Some(expected_reason),
            "fixture {suffix:?}"
        );
        let span = match diagnostic.primary_site() {
            crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Local(
                span,
            ) => span,
            _ => panic!("preparation must retain the primary source span"),
        };
        assert_eq!(span.source(), file_id);
        let range = span.resolve_with(outcome.span_builder.resolver_for(file_id));
        let expected_start = source.rfind(expected_text).unwrap() as u32;
        assert_eq!(
            (range.start(), range.end()),
            (expected_start, expected_start + expected_text.len() as u32),
            "fixture {suffix:?}"
        );
        assert!(
            diagnostic.durable_labels().next().is_none(),
            "config retains its labelless primary presentation"
        );
        assert!(
            !outcome.span_builder.is_empty(),
            "the original table must retain the long token"
        );
    }
}

fn compile_config_dependency_source(
    source: &str,
    strings: &mut StringTable,
) -> ConfigCompilationOutcome {
    let surface = BuilderSurface::with_mandatory_core();
    compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code: source,
            style_directives: &StyleDirectiveRegistry::built_ins(),
            destinations: surface.config_schemas.destinations(),
            reserved_record_names: &["project"],
            binding_packages: &surface.binding_packages,
            build_config_inputs: &Default::default(),
            builder_config_globals: &Default::default(),
        },
        strings,
    )
}

fn with_config_dependency_error(
    source: &str,
    check: impl FnOnce(
        DiagnosticRenderContext<'_>,
        crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView<'_>,
        &ExtendedSpanBuilder,
    ),
) {
    let mut strings = StringTable::new();
    let outcome = compile_config_dependency_source(source, &mut strings);
    let failure = match outcome.result {
        Err(failure) => failure,
        Ok(_) => panic!("expected a dependency diagnostic for {source:?}"),
    };
    let boundary = config_failure_boundary(failure);
    let mut diagnostics =
        config_failure_reports(&boundary).iter_severity(DiagnosticSeverity::Error);
    let (report, diagnostic) = diagnostics
        .next()
        .expect("expected a dependency diagnostic");
    assert!(diagnostics.next().is_none(), "{source}");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0019", "{source}");
    check(
        DiagnosticRenderContext::for_report(report),
        diagnostic,
        &outcome.span_builder,
    );
}

fn authored_dependency_text<'source>(
    source: &'source str,
    site: SiteRef,
    spans: &ExtendedSpanBuilder,
) -> &'source str {
    let SiteRef::Local(span) = site else {
        panic!("the diagnostic must point into the config source");
    };
    assert_eq!(span.source(), SourceId::COMPILATION_ROOT);
    let range = span.resolve_with(spans.resolver_for(span.source()));
    &source[range.start() as usize..range.end() as usize]
}

fn assert_config_dependency_error(source: &str, reason: &str, text: &str) {
    let expected_reason = format!("invalid_dependency_clause.{reason}");
    with_config_dependency_error(source, |_, diagnostic, spans| {
        assert_eq!(
            diagnostic.reason_key(),
            Some(expected_reason.as_str()),
            "{source}"
        );
        assert_eq!(
            authored_dependency_text(source, diagnostic.primary_site(), spans),
            text,
            "{source}"
        );
    });
}

#[test]
fn hands_off_exact_package_builds_in_authored_order_with_separate_spans() {
    let source = "\
@zeta::2027.2-debug as alpha\n\
@config::2027.2.0-debug as settings\n\
@alpha::2027.2 as zeta\n\
@bare::2026.32.0-nightly-- chosen build\n\
alpha #= \"draft\"\n\n\
[in version, alpha]\n";
    let mut strings = StringTable::new();
    let outcome = compile_config_dependency_source(source, &mut strings);
    let compiled_config = outcome
        .result
        .expect("exact package requests must not affect config folding");
    let declarations = &compiled_config.external_package_declarations;
    let authored_text =
        |span| authored_dependency_text(source, SiteRef::Local(span), &outcome.span_builder);

    assert_eq!(
        declarations
            .iter()
            .map(|declaration| {
                (
                    declaration.package_name.as_str(),
                    declaration.build.as_str(),
                    authored_text(declaration.path_span),
                    authored_text(declaration.qualifier_span),
                    declaration
                        .alias
                        .as_ref()
                        .map(|alias| (alias.name.as_str(), authored_text(alias.span))),
                )
            })
            .collect::<Vec<_>>(),
        [
            (
                "zeta",
                "2027.2-debug",
                "@zeta",
                "2027.2-debug",
                Some(("alpha", "alpha")),
            ),
            (
                "config",
                "2027.2-debug",
                "@config",
                "2027.2.0-debug",
                Some(("settings", "settings")),
            ),
            (
                "alpha",
                "2027.2",
                "@alpha",
                "2027.2",
                Some(("zeta", "zeta")),
            ),
            (
                "bare",
                "2026.32-nightly",
                "@bare",
                "2026.32.0-nightly",
                None
            ),
        ]
    );
    assert_eq!(declarations[0].build, declarations[1].build);
    assert_ne!(declarations[0].build, declarations[2].build);

    assert_eq!(setting(&compiled_config, "version").value, present("draft"));
}

#[test]
fn external_package_alias_does_not_create_a_config_namespace() {
    let mut strings = StringTable::new();
    let outcome = compile_config_dependency_source(
        "@renderer::2027.2 as graphics\nvalue #= graphics.member\n",
        &mut strings,
    );
    let failure = outcome
        .result
        .err()
        .expect("graphics is not a config binding");
    let boundary = config_failure_boundary(failure);
    let (report, diagnostic) = config_failure_reports(&boundary)
        .iter_severity(DiagnosticSeverity::Error)
        .find(|(_, view)| view.descriptor().code == "MOTH-RULE-0034")
        .expect("the undeclared alias should produce an unknown-value diagnostic");
    let facts = diagnostic
        .family_view::<UnknownValueNameView>()
        .expect("the diagnostic should retain the missing name");
    assert_eq!(
        DiagnosticRenderContext::for_report(report)
            .string_table
            .resolve(facts.name),
        "graphics"
    );
}

#[test]
fn unqualified_config_dependency_preserves_its_diagnostic_and_path_span() {
    assert_config_dependency_error(
        "@lib module_member\n",
        "dependency_clause_not_allowed",
        "@lib",
    );
}

#[test]
fn invalid_obver_reports_the_authored_qualifier() {
    for (qualifier, reason) in [
        ("0000.2", "invalid_build_year"),
        ("2027-13.2", "invalid_build_month"),
        ("2027-02-29.2", "invalid_build_day"),
        ("2027.02", "build_counter_leading_zero"),
        ("2027.2.01", "build_counter_leading_zero"),
        ("2027.1000000", "build_counter_out_of_range"),
        ("2027.2.1000000", "build_counter_out_of_range"),
        ("2027.2-1debug", "invalid_build_label_start"),
        ("2027.2-deBug", "invalid_build_label_character"),
        ("2027.2-débug", "invalid_build_label_character"),
        ("2027.2-debug🦋", "invalid_build_label_character"),
        ("2027.2-de__bug", "invalid_build_label_underscore"),
    ] {
        assert_config_dependency_error(&format!("@renderer::{qualifier}\n"), reason, qualifier);
    }
}

#[test]
fn duplicate_package_names_report_both_exact_builds_and_spans() {
    for (previous, current, previous_exact, current_exact, aliases) in [
        ("2026.32.0", "2026.32", "2026.32", "2026.32", ("", "")),
        (
            "2027.2",
            "2027.2-debug",
            "2027.2",
            "2027.2-debug",
            (" as one", " as two"),
        ),
    ] {
        let source = format!(
            "@renderer::{previous}{}\n@renderer::{current}{}\n",
            aliases.0, aliases.1
        );
        with_config_dependency_error(&source, |context, diagnostic, spans| {
            assert_eq!(
                diagnostic.reason_key(),
                Some("invalid_dependency_clause.duplicate_external_package_name")
            );
            let facts = diagnostic
                .family_view::<InvalidDependencyClauseView>()
                .unwrap();
            assert_eq!(
                context.string_table.resolve(facts.previous_build.unwrap()),
                previous_exact
            );
            assert_eq!(
                context.string_table.resolve(facts.duplicate_build.unwrap()),
                current_exact
            );
            assert_eq!(
                authored_dependency_text(&source, diagnostic.primary_site(), spans),
                current
            );
            let first = diagnostic.durable_labels().next().unwrap();
            assert_eq!(
                authored_dependency_text(&source, first.site, spans),
                previous
            );
        });
    }
}

#[test]
fn detects_import_root_collisions_after_alias_replacement() {
    assert_config_dependency_error(
        "@first::2027.2 as renderer\n@renderer::2027.2-debug\n",
        "duplicate_external_package_root",
        "@renderer",
    );
    assert_config_dependency_error(
        "@first::2027.2 as graphics\n@second::2027.2 as Graphics\n",
        "duplicate_external_package_root",
        "Graphics",
    );
}

#[test]
fn rejects_case_variants_of_reserved_package_names_and_aliases() {
    for root in ["CoRe", "BuILder", "ProJect"] {
        let path = format!("@{root}");
        assert_config_dependency_error(
            &format!("{path}::2027.2 as graphics\n"),
            "reserved_external_package_root",
            &path,
        );
        assert_config_dependency_error(
            &format!("@renderer::2027.2 as {root}\n"),
            "reserved_external_package_root",
            root,
        );
    }
}

#[test]
fn rejects_reserved_language_names_as_effective_import_roots() {
    assert_config_dependency_error(
        "@renderer::2027.2 as _none\n",
        "reserved_external_package_binding_name",
        "_none",
    );
    assert_config_dependency_error(
        "@config::2027.2\n",
        "reserved_external_package_binding_name",
        "@config",
    );
}

#[test]
fn rejects_unsupported_config_dependency_shapes() {
    for (source, reason, span) in [
        (
            "@renderer/forms::2027.2\n",
            "external_package_name_required",
            "@renderer/forms",
        ),
        (
            "@renderer.js::2027.2 as graphics\n",
            "external_package_name_required",
            "@renderer.js",
        ),
        (
            "@renderer::2027.2 draw\n",
            "external_package_selections_not_allowed",
            "draw",
        ),
        (
            "@renderer::2027.2 as graphics draw\n",
            "namespace_alias_with_selections",
            "draw",
        ),
        ("@renderer::latest\n", "expected_build_qualifier", "::"),
        ("@renderer :: latest\n", "expected_build_qualifier", "::"),
        ("@renderer ::2027.2\n", "expected_build_qualifier", "::"),
        ("@renderer ::🦋\n", "expected_build_qualifier", "::"),
        (
            "renderer #= @renderer::2027.2\n",
            "build_qualifier_not_allowed",
            "2027.2",
        ),
    ] {
        assert_config_dependency_error(source, reason, span);
    }
}

/// Compile against the HTML surface, so both reserved record names apply.
fn config_rejections(source: &str) -> Vec<(Option<&'static str>, String)> {
    let mut strings = StringTable::new();
    let surface = HtmlProjectBuilder::new().frontend_surface();
    let outcome = compile_config_source(
        ConfigCompilationRequest {
            authored_path: Path::new("project/@config.moth"),
            file_id: SourceId::COMPILATION_ROOT,
            source_code: source,
            style_directives: &StyleDirectiveRegistry::built_ins(),
            destinations: surface.config_schemas.destinations(),
            reserved_record_names: &["project", "html"],
            binding_packages: &surface.binding_packages,
            build_config_inputs: &Default::default(),
            builder_config_globals: &Default::default(),
        },
        &mut strings,
    );
    let span_builder = outcome.span_builder;
    let file_id = outcome.file_id;
    let Err(failure) = outcome.result else {
        return Vec::new();
    };
    let boundary = config_failure_boundary(failure);
    config_failure_reports(&boundary)
        .iter_severity(DiagnosticSeverity::Error)
        .map(|(_, view)| {
            let SiteRef::Local(span) = view.primary_site() else {
                panic!("a config rejection should keep its source site: {source}");
            };
            let range = span.resolve_with(span_builder.resolver_for(file_id));
            (
                view.reason_key(),
                source[range.start() as usize..range.end() as usize].to_owned(),
            )
        })
        .collect()
}

#[test]
fn unknown_and_repeated_insert_keys_are_rejected_at_the_key() {
    for (source, reason, key) in [
        (
            "[in entry_root:src]\n",
            "invalid_config.unknown_key",
            "entry_root",
        ),
        (
            "[in version:1]\n[in version:2]\n",
            "invalid_config.duplicate_key",
            "version",
        ),
    ] {
        assert_eq!(
            config_rejections(source),
            [(Some(reason), key.to_owned())],
            "{source}"
        );
    }
}

#[test]
fn records_under_reserved_names_are_rejected_directly_or_through_an_alias() {
    for (source, name) in [
        ("project #= (name = \"docs\",)\n", "project"),
        ("base #= (name = \"docs\",)\nproject #= base\n", "project"),
        ("html #= ()\n", "html"),
        ("base #= (origin = \"/a\",)\nhtml #= base\n", "html"),
    ] {
        assert_eq!(
            config_rejections(source),
            [(Some("invalid_config.legacy_config_record"), name.to_owned())],
            "{source}"
        );
    }
}

#[test]
fn helpers_keep_reserved_names_and_record_shapes_apart() {
    let source = "project #= \"docs\"\nsite #= (origin = \"/a\",)\n\n[in project_name, project]\n";
    assert_eq!(config_rejections(source), []);
}

#[test]
fn a_runtime_binding_names_the_insert_only_for_a_setting() {
    for (source, reason) in [
        (
            "version = \"1\"\n",
            "invalid_config.setting_binding_unsupported",
        ),
        (
            "entry_root = \"src\"\n",
            "invalid_config.plain_binding_unsupported",
        ),
    ] {
        let rejections = config_rejections(source);
        assert_eq!(rejections.len(), 1, "{source}");
        assert_eq!(rejections[0].0, Some(reason), "{source}");
    }
}
