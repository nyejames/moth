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
fn dependency_namespace_used_as_value_message_names_member_access() {
    let mut string_table = StringTable::new();
    let record_name = string_table.intern("intro");
    let message = dependency_namespace_used_as_value_message(record_name, &string_table);

    assert!(
        message.contains("`intro`"),
        "message should contain the record name: {message}"
    );
    assert!(message.contains("`intro.member`"), "{message}");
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
        "Unknown setting 'custom_key'. `@config.moth` accepts the compiler's project settings and the settings of the active builder.",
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
    assert!(message.contains("direct named inserts"));
}

#[test]
fn output_path_conflicts_explain_how_the_paths_overlap() {
    let mut string_table = StringTable::new();
    let mut message = |output_path: &str, existing_path: &str| {
        let reason = InvalidConfigReason::OutputPathConflict {
            output_path: string_table.intern(output_path),
            producer: string_table.intern("generated route 'a'"),
            existing_path: string_table.intern(existing_path),
            existing_producer: string_table.intern("an entry page"),
        };
        invalid_config_message(None, &reason, &string_table)
    };

    assert_eq!(
        message("a/index.html", "a/index.html"),
        "Output path 'a/index.html' is claimed by generated route 'a' and by an entry page. Give each output its own path.",
    );
    assert!(message("a/Index.html", "a/index.html").contains("differs only by letter case"));
    assert!(message("A/index.html", "a/b.svg").contains("with different letter case"));
    for (output_path, existing_path) in [("a", "a/index.html"), ("a/index.html", "A")] {
        assert!(
            message(output_path, existing_path)
                .contains("one is a file where the other needs a directory")
        );
    }
}

#[test]
fn explicit_source_extension_suggests_the_content_value() {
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
        "`@notes.mtf` is a content file, so it declares no names to depend on.\nUse its content as a value: `@notes.mtf::Content`.",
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
        "`@+notes.mtf` is a content file, so it declares no names to depend on.\nUse its content as a value: `@+notes.mtf::Content`.",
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
