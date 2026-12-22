//! Unit tests for `HeaderStats` aggregation.

use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceResolutions;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::SourceTokenOwner;
use crate::compiler_frontend::headers::parse_file_headers::parse_file_headers_tests::parse_single_file_headers;
use crate::compiler_frontend::headers::parse_file_headers::{
    HeaderParseOptions, bind_module_headers, prepare_file_from_tokens, prepare_header_syntax,
};
use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceDatabase};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;

use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode;
use std::path::PathBuf;

#[test]
fn single_function_header_counts_function() {
    let headers = parse_single_file_headers("identity {value I32  -> I32:\n    return value\n}\n");

    assert_eq!(headers.header_stats.functions, 1);
    assert_eq!(headers.header_stats.structs, 0);
    assert_eq!(headers.header_stats.choices, 0);
}

#[test]
fn struct_and_choice_count_members() {
    let source = r#"
Point = (x I32, on_move {position I32 -> I32}, state = (: Ready, On = (number I32 = 1)))
Color = (: Red, Green = (on_select {configure {value I32}}), Blue)
"#;
    let headers = parse_single_file_headers(source);

    assert_eq!(headers.header_stats.structs, 1);
    assert_eq!(headers.header_stats.signature_members, 9);
    assert_eq!(headers.header_stats.choices, 1);
    assert_eq!(headers.header_stats.choice_variants, 5);
}

#[test]
fn trait_requirements_count_signature_members() {
    let source = r#"
DISPLAYABLE = {
    display {This, format {prefix String -> This} -> String},
    reset {~This}
}
"#;
    let headers = parse_single_file_headers(source);

    assert_eq!(headers.header_stats.traits, 1);
    assert_eq!(headers.header_stats.signature_members, 6);
}

#[test]
fn multi_file_declarations_are_aggregated() {
    let mut string_table = StringTable::new();
    let entry_path = PathBuf::from("src/@entry.moth");
    let helper_path = PathBuf::from("src/helper.moth");

    let source_files = SourceDatabase::build(
        [&entry_path, &helper_path],
        &entry_path,
        None,
        &mut string_table,
    )
    .expect("fixture source identities should build");
    let mut path_fork = source_files.fork_path_interner();
    let entry_id = source_files
        .get_by_canonical_path(&entry_path)
        .expect("entry source identity")
        .id;
    let helper_id = source_files
        .get_by_canonical_path(&helper_path)
        .expect("helper source identity")
        .id;
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut prepare_file = |source: &str, path: &PathBuf, source_id| {
        let interned_path = path_fork
            .try_intern_filesystem_path(path, &mut string_table)
            .expect("test path should be UTF-8");
        let mut span_builder = ExtendedSpanBuilder::new();
        let lexed = tokenize(
            source,
            interned_path,
            TokenizerEntryMode::SourceFile,
            &style_directives,
            &mut string_table,
            &mut path_fork,
            source_id,
            &mut span_builder,
        )
        .expect("source should tokenize");
        let owner = SourceTokenOwner::new(lexed.tokens);
        let options = if source_id == entry_id {
            crate::compiler_frontend::tests::parse_support::synthetic_entry_options(source_id)
        } else {
            HeaderParseOptions::default()
        };
        prepare_file_from_tokens(
            owner,
            lexed.logical_path,
            lexed.path_syntax,
            &options,
            &mut string_table,
            0,
            0,
            &mut span_builder,
            &mut path_fork,
        )
        .expect("source should prepare")
    };
    let entry_output = prepare_file("[runtime1]\n", &entry_path, entry_id);
    let helper_output = prepare_file(
        "helper_func {  -> I32:\n    return 1\n}\n",
        &helper_path,
        helper_id,
    );

    let prepared_syntax = prepare_header_syntax(
        &mut [entry_output, helper_output],
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .expect("header syntax should prepare");
    let headers = bind_module_headers(
        prepared_syntax,
        &ExternalPackageRegistry::new(),
        ExternalImportSourceResolutions::default(),
        &crate::compiler_frontend::public_interface::SourceProviderDependencySet::default(),
        None,
        &source_files,
        &mut string_table,
        &mut path_fork,
    )
    .expect("headers should bind");

    assert_eq!(headers.header_stats.functions, 1);
    assert_eq!(headers.header_stats.start_functions, 1);
}
