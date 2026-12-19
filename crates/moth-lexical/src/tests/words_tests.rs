//! Tests for the shared exact source-word inventory.

use super::{SourceWord, SourceWordClass, classify_source_word};
use crate::identifier::is_reserved_user_name;

#[test]
fn non_word_spellings_stay_unclassified() {
    for non_word in [
        "",
        "import",
        "Import",
        "Copy",
        "RETURN",
        "TRUE",
        "Int",
        "Uint",
        "Float",
        "int",
        "fn",
        "config",
        "export",
        "return!",
        "block",
        "_block",
        "block_value",
        "yield",
        "Yield",
        "YIELD",
        "__yield",
        "group",
        "into",
        "where",
        "u8",
        "i64",
        "f32",
        "byte",
        "I128",
        "U08",
        "Bytes",
        "U8v2",
    ] {
        assert_eq!(
            classify_source_word(non_word),
            None,
            "{non_word:?} is not an exact word"
        );
    }
}

#[test]
fn exact_word_identity_preserves_case_and_literal_type_distinctions() {
    assert_eq!(classify_source_word("this"), Some(SourceWord::This));
    assert_eq!(classify_source_word("This"), Some(SourceWord::ThisType));
    assert_ne!(classify_source_word("this"), classify_source_word("This"));

    let true_literal = classify_source_word("true").expect("true is a literal word");
    let true_type = classify_source_word("True").expect("True is a builtin type word");
    assert_eq!(true_literal.class(), SourceWordClass::Literal);
    assert_eq!(true_literal.bool_literal_value(), Some(true));
    assert_eq!(true_type.class(), SourceWordClass::BuiltinType);
    assert_eq!(true_type.bool_literal_value(), None);
}

#[test]
fn template_structurals_are_keywords_and_reserved_names() {
    for (spelling, word) in [("from", SourceWord::From), ("in", SourceWord::In)] {
        assert_eq!(classify_source_word(spelling), Some(word));
        assert_eq!(word.class(), SourceWordClass::Keyword);
    }
    for reserved in [
        "from", "From", "FROM", "fRoM", "_from", "_From", "__FROM", "in", "In", "IN", "iN", "_in",
        "_IN", "__in",
    ] {
        assert!(
            is_reserved_user_name(reserved),
            "{reserved:?} should be reserved"
        );
    }
    for ordinary in [
        "fromage", "from_", "_from_x", "inner", "in_", "_inx", "into",
    ] {
        assert!(
            !is_reserved_user_name(ordinary),
            "{ordinary:?} only contains a structural keyword and stays ordinary"
        );
    }
}
