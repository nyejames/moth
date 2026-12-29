//! Compiler-local identifier naming and diagnostic helpers.
//!
//! WHAT: owns naming-style checks and structured diagnostic construction for
//! identifiers, plus the exact names Moth source reserves semantically; shared character and
//! reserved-name rules come from moth-lexical.
//! WHY: compiler presentation and diagnostics must remain local without duplicating neutral name
//! policy across frontend stages. MON shares the lexical rules but none of the semantic names.

use crate::compiler_frontend::builtins::casts::traits::is_core_cast_trait_name;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::{NamingConvention, ReservedNameOwner};
use crate::compiler_frontend::datatypes::display::STRING_TYPE_SPELLING;
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::execution_constraints::ExecutionConstraint;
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
    Field,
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

fn is_lowercase_with_underscores_name(name: &str) -> bool {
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
    if naming_kind != IdentifierNamingKind::Field && identifier.starts_with('_') {
        return Some(NamingConvention::LeadingUnderscoreReservedForFields);
    }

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
        IdentifierNamingKind::Field => {
            let name = identifier.strip_prefix('_').unwrap_or(identifier);
            (
                !name.starts_with('_') && is_lowercase_with_underscores_name(name),
                NamingConvention::FieldSnakeCase,
            )
        }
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

/// Checks the name of a new declaration or binding before its category casing.
///
/// WHAT: rejects shared reserved words, closed numeric families and execution constraints.
/// WHY: a constraint name fails most casing rules, and advice to recase it would hide that the
///      compiler owns the spelling. Field labels and variants are reached through their type, so
///      they use only `ensure_not_keyword_shadow_identifier`.
pub(crate) fn ensure_bindable_name(
    name: StringId,
    span: Option<SourceSpan>,
    string_table: &StringTable,
) -> IdentifierPolicyResult<()> {
    ensure_not_keyword_shadow_identifier(name, span, string_table)?;
    if let Some(
        owner @ (ReservedNameOwner::ExecutionConstraint | ReservedNameOwner::NumericFamily),
    ) = compiler_owned_name(string_table.resolve(name))
    {
        return Err(names_declarations::reserved_name_collision(
            name, owner, span,
        ));
    }
    Ok(())
}

/// Rejects a binding that would claim an exact name Moth predefines.
///
/// WHAT: covers the `String` alias, core cast traits, numeric families and execution constraints.
/// WHY: these names are ordinary identifiers lexically, so every place that publishes or shadows
///      a visible name asks this one classifier.
pub(crate) fn compiler_owned_name_collision(
    name: StringId,
    span: Option<SourceSpan>,
    string_table: &StringTable,
) -> Option<DiagnosticDraft> {
    let owner = compiler_owned_name(string_table.resolve(name))?;
    Some(names_declarations::reserved_name_collision(
        name, owner, span,
    ))
}

/// Also used before a builder-supplied export name has been interned.
pub(crate) fn compiler_owned_name(spelling: &str) -> Option<ReservedNameOwner> {
    // Every predefined name starts with an uppercase letter, unlike an ordinary value binding.
    if !spelling.starts_with(|first: char| first.is_ascii_uppercase()) {
        return None;
    }
    let owner = if spelling == STRING_TYPE_SPELLING {
        ReservedNameOwner::PredefinedTypeAlias
    } else if is_core_cast_trait_name(spelling) {
        ReservedNameOwner::CoreTrait
    } else if NumericFamily::from_name(spelling).is_some() {
        ReservedNameOwner::NumericFamily
    } else if ExecutionConstraint::from_name(spelling).is_some() {
        ReservedNameOwner::ExecutionConstraint
    } else {
        return None;
    };
    Some(owner)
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
