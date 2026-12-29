//! Shared top-level statement-start classification tests.

use super::*;
use crate::compiler_frontend::source::{LocalSpan, SourceId};
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TestSourceTokensBuilder, TokenTag,
};
use std::sync::Arc;

fn canonical_static(tags: Vec<TokenTag>) -> Arc<SourceTokens> {
    let mut builder = TestSourceTokensBuilder::new(SourceId::COMPILATION_ROOT);
    for tag in tags {
        builder
            .push_static(tag, LocalSpan::source_start())
            .expect("static classifier fixture should build");
    }
    builder
        .finish()
        .expect("canonical classifier fixture should satisfy source-token invariants")
}

fn classify_after(tags: Vec<TokenTag>) -> SymbolStatementStart {
    let owner = canonical_static(tags);
    classify_symbol_statement_start_at_source(&owner, 0, &StringTable::new())
}

#[test]
fn empty_parentheses_are_a_custom_shell_before_name_validation() {
    let classification = classify_after(vec![
        TokenTag::ASSIGN,
        TokenTag::OPEN_PARENTHESIS,
        TokenTag::CLOSE_PARENTHESIS,
    ]);
    assert_eq!(classification, SymbolStatementStart::Custom);
    assert!(classification.starts_header_declaration());
}

#[test]
fn runtime_binding_is_a_statement_but_not_a_header_declaration() {
    let classification = classify_after(vec![TokenTag::ASSIGN]);
    assert!(classification.starts_statement_after_dependency_selection());
    assert!(!classification.starts_header_declaration());
}

#[test]
fn bare_named_value_entry_does_not_start_a_custom_type() {
    let mut strings = StringTable::new();
    let mut builder = TestSourceTokensBuilder::new(SourceId::COMPILATION_ROOT);
    let span = LocalSpan::source_start();
    builder.push_static(TokenTag::ASSIGN, span).unwrap();
    builder
        .push_static(TokenTag::OPEN_PARENTHESIS, span)
        .unwrap();
    for (field, value) in [("size", "count"), ("length", "capacity")] {
        builder
            .push_symbol(TokenTag::SYMBOL, strings.intern(field), span)
            .unwrap();
        builder.push_static(TokenTag::ASSIGN, span).unwrap();
        builder
            .push_symbol(TokenTag::SYMBOL, strings.intern(value), span)
            .unwrap();
        builder.push_static(TokenTag::COMMA, span).unwrap();
    }
    builder
        .push_static(TokenTag::CLOSE_PARENTHESIS, span)
        .unwrap();
    let owner = builder.finish().unwrap();
    assert_eq!(
        classify_symbol_statement_start_at_source(&owner, 0, &strings),
        SymbolStatementStart::ValueBinding
    );
}

#[test]
fn nominal_parameter_clause_is_a_custom_declaration() {
    let classification = classify_after(vec![TokenTag::OF]);
    assert_eq!(classification, SymbolStatementStart::Custom);
    assert!(classification.starts_header_declaration());
}

#[test]
fn function_and_compile_time_bindings_are_header_declarations() {
    for tags in [
        vec![TokenTag::OPEN_CURLY],
        vec![TokenTag::HASH, TokenTag::OPEN_CURLY],
    ] {
        assert_eq!(classify_after(tags), SymbolStatementStart::Function);
    }
    assert_eq!(
        classify_after(vec![TokenTag::HASH]),
        SymbolStatementStart::CompileTimeBinding
    );
    assert_eq!(
        classify_after(vec![TokenTag::TYPE_PARAMETER_BRACKET]),
        SymbolStatementStart::Other
    );
}
