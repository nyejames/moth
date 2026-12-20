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
    classify_symbol_statement_start_at_source(&owner, 0)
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
fn function_and_compile_time_bindings_are_header_declarations() {
    for tags in [
        vec![TokenTag::OPEN_CURLY],
        vec![TokenTag::HASH, TokenTag::OPEN_CURLY],
        vec![TokenTag::TYPE],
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
