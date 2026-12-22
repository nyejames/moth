//! Config import diagnostic prose tests.
//!
//! WHAT: verifies config and import diagnostic messages render correctly.
//! WHY: these messages share path/string-table formatting concerns.

use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::render::import_config::{
    dependency_namespace_used_as_value_message, explicit_source_extension_message,
    invalid_config_message, invalid_dependency_clause_message,
};
use crate::compiler_frontend::compiler_messages::{
    InvalidConfigReason, InvalidDependencyClauseReason,
};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;

#[test]
fn dependency_namespace_used_as_value_message_contains_name_and_content_hint() {
    let mut string_table = StringTable::new();
    let record_name = string_table.intern("intro");
    let message = dependency_namespace_used_as_value_message(record_name, &string_table);

    assert!(
        message.contains("`intro`"),
        "message should contain the record name: {message}"
    );
    assert!(
        message.contains("intro.content"),
        "message should mention `intro.content`: {message}"
    );
    assert!(
        message.contains("content as intro"),
        "message should mention the `content as ...` dependency selection: {message}"
    );
}

#[test]
fn empty_project_setting_renders_authored_key_without_marker() {
    let mut string_table = StringTable::new();
    let key = string_table.intern("html_lang");
    let message = invalid_config_message(
        Some(key),
        &InvalidConfigReason::EmptyProjectSetting,
        &string_table,
    );

    assert_eq!(
        message, "Config setting 'html_lang' cannot be empty.",
        "EmptyProjectSetting should render the exact authored key name"
    );
}

#[test]
fn invalid_project_setting_value_renders_authored_key_without_marker() {
    let mut string_table = StringTable::new();
    let key = string_table.intern("page_url_style");
    let value = string_table.intern("slashy");
    let expected = string_table.intern("'trailing_slash', 'no_trailing_slash', or 'ignore'");
    let reason = InvalidConfigReason::InvalidProjectSettingValue { value, expected };
    let message = invalid_config_message(Some(key), &reason, &string_table);

    assert_eq!(
        message,
        "Invalid value 'slashy' for config setting 'page_url_style'. Expected 'trailing_slash', 'no_trailing_slash', or 'ignore'.",
        "InvalidProjectSettingValue should render exact authored key and value facts"
    );
}

#[test]
fn unknown_key_renders_authored_key() {
    let mut string_table = StringTable::new();
    let key = string_table.intern("custom_key");
    let reason = InvalidConfigReason::UnknownKey { key };
    let message = invalid_config_message(Some(key), &reason, &string_table);

    assert_eq!(
        message,
        "Unknown config key 'custom_key'. Top-level names must be `project`, a registered builder or tooling section, or a private helper constant.",
        "UnknownKey should render the exact authored key name"
    );
}
#[test]
fn config_input_string_mismatch_suggests_quoting() {
    let mut string_table = StringTable::new();
    let key = string_table.intern("version");
    let provided = string_table.intern("I32");
    let expected = string_table.intern("String");
    let message = invalid_config_message(
        Some(key),
        &InvalidConfigReason::ConfigInputTypeMismatch {
            provided,
            expected,
            provided_argument_index: Some(1),
        },
        &string_table,
    );

    assert!(
        message.contains("Quote the value"),
        "String mismatches should explain how to force String interpretation: {message}"
    );
    assert!(
        message.contains("--input argument position 1"),
        "the command argument position should remain visible: {message}"
    );
}

#[test]
fn unsupported_statement_message_has_no_retired_import_spelling() {
    let string_table = StringTable::new();
    let message = invalid_config_message(
        None,
        &InvalidConfigReason::UnsupportedStatement,
        &string_table,
    );

    assert!(!message.contains("#Import"));
    assert!(message.contains("grouped project"));
}

#[test]
fn resource_output_conflicts_render_typed_facts() {
    let mut string_table = StringTable::new();
    let output_path = string_table.intern("assets/logo.svg");
    let existing_origin = string_table.intern("module origin one/assets/logo.svg");
    let conflicting_origin = string_table.intern("module origin two/assets/logo.svg");
    let collision_message = invalid_config_message(
        None,
        &InvalidConfigReason::ResourceOutputPathCollision {
            output_path,
            existing_origin,
            conflicting_origin,
        },
        &string_table,
    );
    assert_eq!(
        collision_message,
        "HTML resource output path 'assets/logo.svg' is claimed by distinct origins 'module origin one/assets/logo.svg' and 'module origin two/assets/logo.svg'. Ensure each resource origin maps to a unique output path.",
    );

    let origin = string_table.intern("module origin/assets/index.html");
    let artefact_kind = string_table.intern("HTML page");
    let reserved_message = invalid_config_message(
        None,
        &InvalidConfigReason::ResourceOutputPathReserved {
            output_path,
            origin,
            artefact_kind,
        },
        &string_table,
    );
    assert_eq!(
        reserved_message,
        "HTML resource origin 'module origin/assets/index.html' conflicts with HTML page output path 'assets/logo.svg'. Choose a different resource path or builder output destination.",
    );
}

#[test]
fn explicit_source_extension_suggests_the_extensionless_binding() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("notes.mtf", &mut string_table)
        .expect("portable path fits");
    let extension = string_table.intern("mtf");
    let path_table = path_fork.snapshot_table();
    let message = explicit_source_extension_message(
        path,
        extension,
        DiagnosticRenderContext::new(&string_table).with_path_table(&path_table),
    );

    assert_eq!(
        message,
        "Dependency paths must not include the `.mtf` source-file extension: `@notes.mtf`.\nUse `@notes` instead.",
    );
}

#[test]
fn invalid_module_root_filename_names_the_closed_vocabulary_without_a_replacement() {
    let mut string_table = StringTable::new();
    let file_name = string_table.intern("@page.moth");
    let directory = string_table.intern("src/pages");
    let message = invalid_config_message(
        None,
        &InvalidConfigReason::InvalidModuleRootFileName {
            file_name,
            directory,
        },
        &string_table,
    );

    assert!(message.contains("'@page.moth'"), "{message}");
    assert!(message.contains("'@mod.moth'"), "{message}");
    assert!(message.contains("'@package.moth'"), "{message}");
    assert!(message.contains("'@entry.moth'"), "{message}");
    assert!(message.contains("'@config.moth'"), "{message}");
    assert!(!message.contains("Rename"), "{message}");
    assert!(!message.contains("instead"), "{message}");
}

#[test]
fn plus_prefixed_source_extension_uses_the_ordinary_extensionless_binding() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("+notes.mtf", &mut string_table)
        .expect("portable path fits");
    let extension = string_table.intern("mtf");
    let path_table = path_fork.snapshot_table();
    let message = explicit_source_extension_message(
        path,
        extension,
        DiagnosticRenderContext::new(&string_table).with_path_table(&path_table),
    );

    assert_eq!(
        message,
        "Dependency paths must not include the `.mtf` source-file extension: `@+notes.mtf`.\nUse `@+notes` instead.",
    );
}

#[test]
fn reserved_package_binding_name_suggests_a_replacement_alias() {
    let message = invalid_dependency_clause_message(
        InvalidDependencyClauseReason::ReservedExternalPackageBindingName,
    );
    assert!(message.contains("reserved by Moth"));
    assert!(message.contains("alias with `as`"));
}
