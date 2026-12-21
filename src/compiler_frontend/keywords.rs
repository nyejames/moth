//! Compiler-owned token mapping for neutral source-word identities.
//!
//! WHAT: maps moth-lexical word identities to compiler token tags and recognizes `return!`.
//! WHY: source-word classification is shared, while token storage and the retained `return!` tag
//! remain compiler-owned.

use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use moth_lexical::words::{SourceWord, SourceWordClass, classify_source_word};

/// The authored spelling of the `[if from ...]` presence guard, which diagnostics name as one
/// structural item although it spans the `if` and `from` keywords.
pub(crate) const PRESENCE_GUARD_SPELLING: &str = "if from";

/// Returns the compiler token identity for a shared exact source word.
pub(crate) fn token_tag_for_source_word(word: SourceWord) -> TokenTag {
    match word {
        SourceWord::Type => TokenTag::TYPE,
        SourceWord::Of => TokenTag::OF,
        SourceWord::As => TokenTag::AS,
        SourceWord::Copy => TokenTag::COPY,
        SourceWord::If => TokenTag::IF,
        SourceWord::Return => TokenTag::RETURN,
        SourceWord::Catch => TokenTag::CATCH,
        SourceWord::Then => TokenTag::THEN,
        SourceWord::Else => TokenTag::ELSE,
        SourceWord::Case => TokenTag::CASE,
        SourceWord::When => TokenTag::WHEN,
        SourceWord::Cast => TokenTag::CAST,
        SourceWord::Break => TokenTag::BREAK,
        SourceWord::Continue => TokenTag::CONTINUE,
        SourceWord::Must => TokenTag::MUST,
        SourceWord::This => TokenTag::THIS,
        SourceWord::ThisType => TokenTag::TRAIT_THIS,
        SourceWord::Assert => TokenTag::ASSERT,
        SourceWord::Loop => TokenTag::LOOP,
        SourceWord::From => TokenTag::FROM,
        SourceWord::In => TokenTag::IN,
        SourceWord::Into => TokenTag::INTO,
        SourceWord::To => TokenTag::EXCLUSIVE_RANGE,
        SourceWord::Through => TokenTag::THROUGH,
        SourceWord::By => TokenTag::BY,
        SourceWord::Is => TokenTag::IS,
        SourceWord::Not => TokenTag::NOT,
        SourceWord::And => TokenTag::AND,
        SourceWord::Or => TokenTag::OR,
        SourceWord::TrueLiteral | SourceWord::FalseLiteral => TokenTag::BOOL_LITERAL,
        SourceWord::NoneLiteral => TokenTag::NONE_LITERAL,
        SourceWord::BoolType => TokenTag::DATATYPE_BOOL,
        SourceWord::CharType => TokenTag::DATATYPE_CHAR,
        SourceWord::NoneType => TokenTag::DATATYPE_NONE,
        SourceWord::TrueType => TokenTag::DATATYPE_TRUE,
        SourceWord::FalseType => TokenTag::DATATYPE_FALSE,
        SourceWord::I8Type => TokenTag::DATATYPE_I8,
        SourceWord::I16Type => TokenTag::DATATYPE_I16,
        SourceWord::I32Type => TokenTag::DATATYPE_I32,
        SourceWord::I64Type => TokenTag::DATATYPE_I64,
        SourceWord::U8Type => TokenTag::DATATYPE_U8,
        SourceWord::U16Type => TokenTag::DATATYPE_U16,
        SourceWord::U32Type => TokenTag::DATATYPE_U32,
        SourceWord::U64Type => TokenTag::DATATYPE_U64,
        SourceWord::F16Type => TokenTag::DATATYPE_F16,
        SourceWord::F32Type => TokenTag::DATATYPE_F32,
        SourceWord::F64Type => TokenTag::DATATYPE_F64,
        SourceWord::ByteType => TokenTag::DATATYPE_BYTE,
    }
}

/// Returns the compiler token identity for the supported attached-bang keyword form.
pub(crate) fn attached_bang_keyword_token_tag(text: &str) -> Option<TokenTag> {
    match classify_source_word(text)? {
        SourceWord::Return => Some(TokenTag::RETURN_BANG),
        _ => None,
    }
}

/// Returns the authored spelling of a reserved source word token.
///
/// WHAT: reverse lookup over the shared source-word inventory for keyword and word-operator
///       tokens, derived from `token_tag_for_source_word`.
/// WHY: a name-position diagnostic must name the exact word the author wrote. Keeping the reverse
///      lookup derived avoids a second hand-maintained keyword table that could drift.
pub(crate) fn reserved_word_spelling(token_tag: TokenTag) -> Option<&'static str> {
    SourceWord::ALL
        .iter()
        .copied()
        .find(|word| {
            matches!(
                word.class(),
                SourceWordClass::Keyword | SourceWordClass::WordOperator
            ) && token_tag_for_source_word(*word) == token_tag
        })
        .map(SourceWord::spelling)
}
