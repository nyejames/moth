//! Shallow top-level token classification for header file parsing.
//!
//! WHAT: classifies the already-read token at a file boundary into the next header-parser action.
//! WHY: declaration parsing, dependency parsing, and runtime-body validation have separate owners; this
//! module only answers which branch the per-file parser should try next.

use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::{DiagnosticDraft, InvalidDeclarationReason};
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenCursor, TokenIndex, TokenRef, TokenTag,
};
use crate::compiler_frontend::utilities::token_scan::{
    TokenFactView, logical_line_continues, skip_documentation,
};

pub(super) enum HeaderFileItem {
    Symbol(StringId),
    Dependency,
    /// A direct entry bracket. Its attached run selects runtime output or const metadata.
    DirectBracketFragment,
    ReservedTraitSyntax,
    /// A registered `$name` directive token at a top-level statement boundary.
    StyleDirective(StringId),
    /// A `must NAME` constraint prefix at a top-level statement boundary.
    ConstraintPrefix,
    /// The `--` of a `--[...]` documentation comment at a top-level statement boundary.
    Documentation,
    Eof,
    StartBodyToken,
}

/// Classify an item without publishing a header for retired trait syntax.
pub(super) fn classify_current_item_ref(
    mut cursor: TokenCursor<'_>,
    current: TokenRef<'_>,
) -> Result<HeaderFileItem, DiagnosticDraft> {
    let tag = current.tag();
    let at_statement_boundary = statement_boundary_at_source(cursor.source_tokens(), current);
    if at_statement_boundary && (tag == TokenTag::SYMBOL || tag.is_builtin_scalar_type_name()) {
        cursor.advance();
        if let Some(diagnostic) = removed_trait_relation_diagnostic(cursor) {
            return Err(diagnostic);
        }
    }

    let item = match tag {
        TokenTag::SYMBOL if at_statement_boundary => current
            .string_id()
            .map_or(HeaderFileItem::StartBodyToken, HeaderFileItem::Symbol),
        TokenTag::PATH if at_statement_boundary => HeaderFileItem::Dependency,
        TokenTag::TEMPLATE_HEAD if at_statement_boundary => HeaderFileItem::DirectBracketFragment,
        TokenTag::STYLE_DIRECTIVE if at_statement_boundary => current.string_id().map_or(
            HeaderFileItem::StartBodyToken,
            HeaderFileItem::StyleDirective,
        ),
        TokenTag::MUST if at_statement_boundary => HeaderFileItem::ConstraintPrefix,
        TokenTag::DOC_COMMENT if at_statement_boundary => HeaderFileItem::Documentation,
        TokenTag::MUST | TokenTag::TRAIT_THIS => HeaderFileItem::ReservedTraitSyntax,
        TokenTag::EOF => HeaderFileItem::Eof,
        _ => HeaderFileItem::StartBodyToken,
    };
    Ok(item)
}

/// Diagnose the retired operator after a target name, including after `of` arguments.
/// Neither the target nor the trait list needs to parse: these spellings never produce a declaration.
pub(super) fn removed_trait_relation_diagnostic(
    mut follower: TokenCursor<'_>,
) -> Option<DiagnosticDraft> {
    let mut token = follower.current()?;
    if token.tag() == TokenTag::OF {
        follower.advance();
        loop {
            token = follower.current()?;
            match token.tag() {
                TokenTag::MUST => break,
                TokenTag::ASSIGN
                | TokenTag::OPEN_CURLY
                | TokenTag::NEWLINE
                | TokenTag::END
                | TokenTag::EOF => return None,
                _ => {
                    follower.advance();
                }
            }
        }
    }
    if token.tag() != TokenTag::MUST {
        return None;
    }

    let reason = match follower.peek_next().map(TokenRef::tag) {
        Some(TokenTag::NOT) => InvalidDeclarationReason::RemovedTraitExclusion,
        _ => InvalidDeclarationReason::RemovedTraitClaim,
    };
    Some(names_declarations::invalid_declaration(
        reason,
        None,
        Some(token.source_span()),
    ))
}

/// A closer does not itself start a new statement. Only a source boundary or a
/// non-continuing newline can put a declaration or page fragment in the root lane.
fn statement_boundary_at_source(canonical: &SourceTokens, current: TokenRef<'_>) -> bool {
    let mut preceding = (0..current.index().index())
        .rev()
        .filter_map(TokenIndex::try_from_index)
        .filter_map(|index| canonical.token(index).ok())
        .map(TokenRef::tag);
    match preceding.next() {
        None | Some(TokenTag::MODULE_START) => true,
        Some(TokenTag::NEWLINE) => {
            let previous = preceding.find(|tag| *tag != TokenTag::NEWLINE);
            !logical_line_continues(previous, Some(current.tag()))
        }
        _ => false,
    }
}

/// Classification of the token following a top-level symbol name.
///
/// WHAT: a shallow token-only classifier that identifies whether a declaration-start or
///       ordinary continuation follows an already-read symbol token.
/// WHY: duplicate-header detection and dependency-clause continuation diagnostics both need
///      to know whether a symbol starts a declaration. Keeping one classifier prevents a
///      second hard-coded token list in the dependency parser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SymbolStatementStart {
    /// `name = ...` with a value initializer.
    ValueBinding,
    /// `name #= ...` or `name #Type = ...`.
    CompileTimeBinding,
    /// A named callable with `{`, `#{` or a `type` generic clause.
    Function,
    /// `Name = (fields : variants)`.
    Custom,
    /// `name as ...`.
    TypeAlias,
    /// `NAME = { ... }`.
    Trait,
    /// Not a declaration start.
    Other,
}

/// Classify a follower token in canonical source storage.
///
/// WHAT: reads shapes/spans on demand for canonical source callers.
/// WHY: keeps the same offsets without a second implementation or retained references.
pub(crate) fn classify_symbol_statement_start_at_source(
    tokens: &crate::compiler_frontend::tokenizer::tokens::SourceTokens,
    follower_index: usize,
) -> SymbolStatementStart {
    classify_symbol_statement_start_at_scanned(TokenFactView::from_source(tokens), follower_index)
}

/// Tag-based follower classification over short-lived indexed facts.
///
/// WHAT: classifies the token after an already-read symbol over short-lived indexed facts.
/// WHY: indexed views read only the follower and its bounded lookahead instead of
///      retaining a second indexed copy per query.
pub(crate) fn classify_symbol_statement_start_at_scanned(
    tokens: TokenFactView<'_>,
    follower_index: usize,
) -> SymbolStatementStart {
    let Some(follower) = tokens.get(follower_index) else {
        return SymbolStatementStart::Other;
    };

    match follower.tag {
        TokenTag::OPEN_CURLY | TokenTag::TYPE => SymbolStatementStart::Function,
        TokenTag::ASSIGN => match tokens.get(follower_index + 1).map(|token| token.tag) {
            Some(TokenTag::OPEN_CURLY) => SymbolStatementStart::Trait,
            Some(TokenTag::OPEN_PARENTHESIS) if starts_custom_type(tokens, follower_index + 2) => {
                SymbolStatementStart::Custom
            }
            _ => SymbolStatementStart::ValueBinding,
        },
        TokenTag::AS => SymbolStatementStart::TypeAlias,
        TokenTag::HASH
            if tokens
                .get(follower_index + 1)
                .is_some_and(|token| token.tag == TokenTag::OPEN_CURLY) =>
        {
            SymbolStatementStart::Function
        }
        TokenTag::HASH => SymbolStatementStart::CompileTimeBinding,
        _ => SymbolStatementStart::Other,
    }
}

/// At module scope, empty members, a variant colon or a declared field identify a type.
/// Grouped value expressions and ordinary named-entry literals remain initializers.
fn starts_custom_type(tokens: TokenFactView<'_>, first: usize) -> bool {
    let members = tokens
        .cursor_at(first)
        .expect("the opening parenthesis before these members is in the view");
    starts_custom_members(members, true)
}

/// Empty parentheses at any depth indicate a declaration only at module scope.
/// Documentation proves nothing about its surroundings, so the item after it decides.
pub(crate) fn starts_custom_members(mut members: TokenCursor<'_>, module_scope: bool) -> bool {
    use crate::compiler_frontend::declaration_syntax::type_syntax::token_can_start_type_specification;
    let mut tags = std::iter::from_fn(|| {
        loop {
            let skipped = skip_documentation(&mut members)
                .expect("a complete bracket pair closes inside its own token view");
            if skipped {
                continue;
            }
            let tag = members.advance().map(TokenRef::tag);
            if tag != Some(TokenTag::NEWLINE) {
                return tag;
            }
        }
    });
    loop {
        return match tags.next() {
            Some(TokenTag::CLOSE_PARENTHESIS) if module_scope => true,
            Some(TokenTag::COLON | TokenTag::STYLE_DIRECTIVE) => true,
            Some(TokenTag::THIS) => tags.next().is_some_and(token_can_start_type_specification),
            Some(TokenTag::SYMBOL) => match tags.next() {
                Some(TokenTag::OPEN_CURLY | TokenTag::BANG) => true,
                Some(TokenTag::ASSIGN) if tags.next() == Some(TokenTag::OPEN_PARENTHESIS) => {
                    continue;
                }
                Some(tag) => token_can_start_type_specification(tag),
                None => false,
            },
            Some(TokenTag::BANG) => {
                // Invalid punctuation may precede a field. Require an actual following field
                // shape rather than treating an arbitrary grouped expression as a declaration.
                let next = tags.find(|tag| *tag != TokenTag::BANG);
                match next {
                    Some(TokenTag::SYMBOL) => {
                        tags.next().is_some_and(token_can_start_type_specification)
                    }
                    _ => false,
                }
            }
            _ => false,
        };
    }
}

impl SymbolStatementStart {
    /// A comma-continued dependency name that starts any following statement.
    pub(crate) fn starts_statement_after_dependency_selection(self) -> bool {
        !matches!(self, Self::Other)
    }

    /// A follower that starts an actual header declaration, not a runtime binding.
    pub(super) fn starts_header_declaration(self) -> bool {
        matches!(
            self,
            Self::CompileTimeBinding
                | Self::Function
                | Self::Custom
                | Self::TypeAlias
                | Self::Trait
        )
    }
}

#[cfg(test)]
#[path = "tests/top_level_classifier_tests.rs"]
mod top_level_classifier_tests;
