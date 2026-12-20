//! Compiler-local identifier naming and diagnostic helpers.
//!
//! WHAT: owns naming-style checks and structured diagnostic construction for
//! identifiers; shared character and reserved-name rules come from moth-lexical.
//! WHY: compiler presentation and diagnostics must remain local without duplicating neutral name
//! policy across frontend stages.

use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::{NamingConvention, ReservedNameOwner};
use crate::compiler_frontend::keywords;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use moth_lexical::identifier::{is_identifier, is_reserved_user_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IdentifierNamingKind {
    TypeLike,
    ValueLike,
    Trait,
}

fn is_cased(character: char) -> bool {
    character.is_lowercase()
        || character.is_uppercase()
        || !character.to_lowercase().eq(character.to_uppercase())
}

/// PascalCase permits uncased letters before the first cased letter.
fn is_pascal_case_name(name: &str) -> bool {
    is_identifier(name)
        && !name.contains('_')
        && name.chars().any(char::is_alphabetic)
        && name
            .chars()
            .find(|character| is_cased(*character))
            .is_none_or(char::is_uppercase)
}

/// Shared snake_case predicate also used for configuration names.
pub(crate) fn is_lowercase_with_underscores_name(name: &str) -> bool {
    is_identifier(name)
        && name.chars().any(char::is_alphabetic)
        && name
            .chars()
            .all(|character| !is_cased(character) || character.is_lowercase())
}

pub(crate) fn is_uppercase_with_underscores_name(name: &str) -> bool {
    is_identifier(name)
        && name.chars().any(char::is_alphabetic)
        && name
            .chars()
            .all(|character| !is_cased(character) || character.is_uppercase())
}

pub(crate) fn validate_identifier_naming(
    name: StringId,
    span: Option<SourceSpan>,
    naming_kind: IdentifierNamingKind,
    string_table: &StringTable,
) -> Result<(), DiagnosticDraft> {
    if let Some(expected) = naming_violation(string_table.resolve(name), naming_kind) {
        return Err(names_declarations::identifier_naming_convention(
            name, expected, span,
        ));
    }
    Ok(())
}

/// Foreign annotations can check the same category before entering the compiler string table.
pub(crate) fn naming_violation(
    identifier: &str,
    naming_kind: IdentifierNamingKind,
) -> Option<NamingConvention> {
    let (valid, expected) = match naming_kind {
        IdentifierNamingKind::TypeLike => {
            (is_pascal_case_name(identifier), NamingConvention::CamelCase)
        }
        IdentifierNamingKind::ValueLike => (
            is_lowercase_with_underscores_name(identifier),
            NamingConvention::LowercaseWithUnderscores,
        ),
        IdentifierNamingKind::Trait => (
            is_uppercase_with_underscores_name(identifier),
            NamingConvention::UppercaseWithUnderscores,
        ),
    };
    (!valid).then_some(expected)
}

/// Direct diagnostic result for reserved-identifier checks.
///
/// Most parser callers preserve this source diagnostic on their own typed boundary.
type IdentifierPolicyResult<T> = Result<T, DiagnosticDraft>;

pub(crate) fn ensure_not_keyword_shadow_identifier(
    name: StringId,
    span: Option<SourceSpan>,
    string_table: &StringTable,
) -> IdentifierPolicyResult<()> {
    let identifier = string_table.resolve(name);
    if is_reserved_user_name(identifier) {
        return Err(names_declarations::reserved_name_collision(
            name,
            ReservedNameOwner::Keyword,
            span,
        ));
    }

    Ok(())
}

/// Reports a reserved word used where a binding or declaration name belongs.
///
/// WHAT: derives the authored spelling from a keyword or word-operator token and builds the
///       shared reserved-name diagnostic at that token's span.
/// WHY: name-position parsers often receive a reserved token instead of a symbol token. Naming the
///      reserved word explains the authored mistake, while a generic unexpected-token diagnostic
///      makes a valid-looking binding read as unrelated syntax noise.
pub(crate) fn reject_reserved_word_token(
    token_tag: TokenTag,
    span: Option<SourceSpan>,
    string_table: &mut StringTable,
) -> Option<DiagnosticDraft> {
    let spelling = keywords::reserved_word_spelling(token_tag)?;
    let name = string_table.intern(spelling);
    Some(names_declarations::reserved_name_collision(
        name,
        ReservedNameOwner::Keyword,
        span,
    ))
}
