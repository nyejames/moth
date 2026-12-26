//! Classification tests for graph-active file references.

use super::{
    PreparedFileReferenceClass, ResolvedFileReference, ResolvedFileReferenceOutcome,
    ResolvedFileReferenceTable, classify_prepared_file_references,
};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxTable;
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::parse_support::URL_FILE;

fn classify_one(spelling: &str) -> PreparedFileReferenceClass {
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut table = PathSyntaxTable::new();
    table
        .try_push_for_source(
            if spelling.is_empty() {
                PathId::ROOT
            } else {
                path_fork
                    .try_intern_portable_path(spelling, &mut strings)
                    .expect("test path fits")
            },
            SourceId::COMPILATION_ROOT,
            LocalSpan::source_start(),
        )
        .expect("test path syntax row should fit");
    let classified = classify_prepared_file_references(
        &table,
        [],
        SourceId::COMPILATION_ROOT,
        &path_fork,
        &strings,
    );
    classified.references()[0].class
}

#[test]
fn empty_path_is_a_site_root() {
    assert_eq!(classify_one(""), PreparedFileReferenceClass::SiteRoot);
}

#[test]
fn paths_to_content_files_select_their_url_by_default() {
    assert_eq!(classify_one("docs/intro.mtf"), URL_FILE);
    assert_eq!(classify_one("legal/license.md"), URL_FILE);
}

#[test]
fn moth_is_retained_for_the_no_file_value_diagnostic() {
    assert_eq!(
        classify_one("helpers.moth"),
        PreparedFileReferenceClass::SourceKindNoFileValue
    );
}

#[test]
fn ordinary_extensions_select_a_url() {
    assert_eq!(classify_one("assets/logo.svg"), URL_FILE);
}

#[test]
fn extensionless_paths_are_left_for_ast() {
    assert_eq!(
        classify_one("docs/intro"),
        PreparedFileReferenceClass::Extensionless
    );
}

#[test]
fn dependency_clause_rows_are_not_reclassified_as_file_values() {
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut table = PathSyntaxTable::new();
    let authored_span = SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start());
    let clause = table
        .try_push_for_source(
            path_fork
                .try_intern_portable_path("core/math", &mut strings)
                .expect("test path fits"),
            authored_span.source(),
            authored_span.local(),
        )
        .expect("test path syntax row should fit");
    let value = table
        .try_push_for_source(
            path_fork
                .try_intern_portable_path("assets/logo.svg", &mut strings)
                .expect("test path fits"),
            authored_span.source(),
            authored_span.local(),
        )
        .expect("test path syntax row should fit");

    let classified = classify_prepared_file_references(
        &table,
        [clause],
        SourceId::COMPILATION_ROOT,
        &path_fork,
        &strings,
    );
    let references = classified.references();
    assert_eq!(references.len(), 1);
    assert_eq!(references[0].path_syntax, value);
    assert_eq!(references[0].class, URL_FILE);
}

#[test]
fn quoted_url_strings_are_not_path_rows() {
    let strings = StringTable::new();
    let path_fork = PathInternerFork::empty();
    let table = PathSyntaxTable::new();
    let classified = classify_prepared_file_references(
        &table,
        [],
        SourceId::COMPILATION_ROOT,
        &path_fork,
        &strings,
    );
    assert!(classified.references().is_empty());
}

#[test]
fn resolved_references_are_lookupable_by_file_and_path_handle() {
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut syntax = PathSyntaxTable::new();
    let path_syntax = syntax
        .try_push_for_source(
            path_fork
                .try_intern_portable_path("assets/logo.svg", &mut strings)
                .expect("test path fits"),
            SourceId::from_index(7),
            LocalSpan::source_start(),
        )
        .expect("test path syntax row should fit");
    let mut table: ResolvedFileReferenceTable = ResolvedFileReferenceTable::default();
    let reference = ResolvedFileReference {
        source_file: SourceId::from_index(7),
        path_syntax,
        class: PreparedFileReferenceClass::SourceKindNoFileValue,
        outcome: ResolvedFileReferenceOutcome::IdentifiedSourceKind,
    };

    table
        .push(reference)
        .expect("first composite key should be unique");

    assert_eq!(table.iter().count(), 1);
    assert!(table.get(SourceId::from_index(7), path_syntax).is_some());
    assert!(table.get(SourceId::from_index(8), path_syntax).is_none());
}

#[test]
fn resolved_reference_duplicate_composite_keys_are_rejected() {
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut syntax = PathSyntaxTable::new();
    let path_syntax = syntax
        .try_push_for_source(
            path_fork
                .try_intern_portable_path("assets/logo.svg", &mut strings)
                .expect("test path fits"),
            SourceId::from_index(7),
            LocalSpan::source_start(),
        )
        .expect("test path syntax row should fit");
    let mut table: ResolvedFileReferenceTable = ResolvedFileReferenceTable::default();
    let make_reference = || ResolvedFileReference {
        source_file: SourceId::from_index(7),
        path_syntax,
        class: PreparedFileReferenceClass::SourceKindNoFileValue,
        outcome: ResolvedFileReferenceOutcome::IdentifiedSourceKind,
    };

    table
        .push(make_reference())
        .expect("first composite key should be unique");
    assert!(table.push(make_reference()).is_err());
}

#[test]
fn resolved_reference_validation_rejects_class_outcome_mismatch() {
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut syntax = PathSyntaxTable::new();
    let path_syntax = syntax
        .try_push_for_source(
            path_fork
                .try_intern_portable_path("assets/logo.svg", &mut strings)
                .expect("test path fits"),
            SourceId::from_index(7),
            LocalSpan::source_start(),
        )
        .expect("test path syntax row should fit");
    let mut table: ResolvedFileReferenceTable = ResolvedFileReferenceTable::default();
    table
        .push(ResolvedFileReference {
            source_file: SourceId::from_index(7),
            path_syntax,
            class: URL_FILE,
            outcome: ResolvedFileReferenceOutcome::IdentifiedSourceKind,
        })
        .expect("first composite key should be unique");

    assert!(table.validate().is_err());
}
