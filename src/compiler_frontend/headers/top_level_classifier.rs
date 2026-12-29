//! Shallow top-level token classification for header file parsing.
//!
//! WHAT: classifies the already-read token at a file boundary into the next header-parser action.
//! WHY: declaration parsing, dependency parsing, and runtime-body validation have separate owners; this
//! module only answers which branch the per-file parser should try next.

use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::{DiagnosticDraft, InvalidDeclarationReason};
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::declaration_syntax::signature_members::bare_field_reference_end;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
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
    /// A named callable with `{` or `#{`.
    Function,
    /// `Name = (fields : variants)` or `Name of Generic = (...)`.
    Custom,
    /// `name as ...`.
    TypeAlias,
    /// `Name = { ... }`, either a trait or an unrestricted generic.
    Requirements,
    /// Not a declaration start.
    Other,
}

/// Classify a follower token in canonical source storage.
///
/// WHAT: reads shapes/spans on demand for canonical source callers.
/// WHY: keeps the same offsets without a second implementation or retained references.
pub(super) fn classify_symbol_statement_start_at_source(
    tokens: &SourceTokens,
    follower_index: usize,
    strings: &StringTable,
) -> SymbolStatementStart {
    let tokens = TokenFactView::from_source(tokens);
    let marker = classify_symbol_statement_marker(tokens, follower_index);
    if marker != SymbolStatementStart::ValueBinding {
        return marker;
    }

    let mut rhs = follower_index + 1;
    while tokens
        .get(rhs)
        .is_some_and(|token| token.tag == TokenTag::NEWLINE)
    {
        rhs += 1;
    }
    match tokens.get(rhs).map(|token| token.tag) {
        Some(TokenTag::OPEN_CURLY) => SymbolStatementStart::Requirements,
        Some(TokenTag::OPEN_PARENTHESIS) => {
            let members = tokens
                .cursor_at(rhs + 1)
                .expect("the opening parenthesis before these members is in the view");
            if starts_custom_members(members, true, strings) {
                SymbolStatementStart::Custom
            } else {
                marker
            }
        }
        _ => marker,
    }
}

/// Dependency continuation only needs the marker, not the kind of an assignment's RHS.
pub(super) fn classify_symbol_statement_marker(
    tokens: TokenFactView<'_>,
    follower_index: usize,
) -> SymbolStatementStart {
    let Some(follower) = tokens.get(follower_index) else {
        return SymbolStatementStart::Other;
    };

    match follower.tag {
        TokenTag::OPEN_CURLY => SymbolStatementStart::Function,
        TokenTag::OF => SymbolStatementStart::Custom,
        TokenTag::ASSIGN => SymbolStatementStart::ValueBinding,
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
pub(crate) fn starts_custom_members(
    mut members: TokenCursor<'_>,
    module_scope: bool,
    strings: &StringTable,
) -> bool {
    use crate::compiler_frontend::declaration_syntax::type_syntax::token_can_start_type_specification;
    let mut after_named_entry = false;
    loop {
        return match next_member_token(&mut members).map(TokenRef::tag) {
            Some(TokenTag::CLOSE_PARENTHESIS) if module_scope && !after_named_entry => true,
            Some(TokenTag::COLON | TokenTag::STYLE_DIRECTIVE) => true,
            Some(TokenTag::THIS) => next_member_token(&mut members)
                .map(TokenRef::tag)
                .is_some_and(token_can_start_type_specification),
            Some(TokenTag::SYMBOL) => match next_member_token(&mut members).map(TokenRef::tag) {
                Some(TokenTag::OPEN_CURLY | TokenTag::BANG) => true,
                Some(TokenTag::ASSIGN) => {
                    let Some(rhs) = next_member_token(&mut members) else {
                        return false;
                    };
                    match rhs.tag() {
                        TokenTag::OPEN_PARENTHESIS => {
                            // A nested member list starts fresh: its immediate close denotes
                            // an empty type, not a trailing comma in the enclosing list.
                            after_named_entry = false;
                            continue;
                        }
                        TokenTag::OPEN_CURLY => {
                            next_member_token(&mut members).map(TokenRef::tag)
                                == Some(TokenTag::CLOSE_CURLY)
                        }
                        // A bare assignment can also be a named value entry. Only a
                        // compiler limit, variant colon or later field proves the declaration.
                        TokenTag::SYMBOL if module_scope => {
                            let Some(end) = bare_field_reference_end(members) else {
                                return false;
                            };
                            if rhs
                                .string_id()
                                .and_then(|id| NumericFamily::from_name(strings.resolve(id)))
                                .is_some()
                            {
                                return true;
                            }
                            members = end;
                            match members.advance().map(TokenRef::tag) {
                                Some(TokenTag::COLON) => true,
                                Some(TokenTag::COMMA) => {
                                    after_named_entry = true;
                                    continue;
                                }
                                _ => false,
                            }
                        }
                        _ => false,
                    }
                }
                Some(tag) => token_can_start_type_specification(tag),
                None => false,
            },
            Some(TokenTag::BANG) => {
                // Invalid punctuation may precede a field. Require an actual following field
                // shape rather than treating an arbitrary grouped expression as a declaration.
                let mut next = next_member_token(&mut members).map(TokenRef::tag);
                while next == Some(TokenTag::BANG) {
                    next = next_member_token(&mut members).map(TokenRef::tag);
                }
                next == Some(TokenTag::SYMBOL)
                    && next_member_token(&mut members)
                        .map(TokenRef::tag)
                        .is_some_and(token_can_start_type_specification)
            }
            _ => false,
        };
    }
}

/// Documentation proves nothing about the member form. The token after it decides.
fn next_member_token<'a>(members: &mut TokenCursor<'a>) -> Option<TokenRef<'a>> {
    loop {
        let skipped = skip_documentation(members)
            .expect("a complete bracket pair closes inside its own token view");
        if skipped {
            continue;
        }
        let token = members.advance()?;
        if token.tag() != TokenTag::NEWLINE {
            return Some(token);
        }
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
                | Self::Requirements
        )
    }
}

#[cfg(test)]
#[path = "tests/top_level_classifier_tests.rs"]
mod top_level_classifier_tests;
