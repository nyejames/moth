//! Tests for the shared exact source-word inventory.

use super::{SourceWord, SourceWordClass, classify_source_word};
use crate::identifier::{is_identifier, is_reserved_user_name};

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
        "group",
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
fn structural_words_are_exact_keywords_and_reserve_case_variants() {
    for (spelling, word) in [
        ("case", SourceWord::Case),
        ("of", SourceWord::Of),
        ("from", SourceWord::From),
        ("in", SourceWord::In),
        ("into", SourceWord::Into),
        ("through", SourceWord::Through),
        ("when", SourceWord::When),
    ] {
        assert_eq!(classify_source_word(spelling), Some(word));
        assert_eq!(word.class(), SourceWordClass::Keyword);
        assert!(is_reserved_user_name(spelling));
    }
    for reserved in [
        "Case",
        "__CASE",
        "From",
        "FROM",
        "fRoM",
        "_from",
        "_From",
        "__FROM",
        "In",
        "IN",
        "iN",
        "_in",
        "_IN",
        "__in",
        "Into",
        "_INTO",
        "Through",
        "__through",
        "When",
        "_WHEN",
    ] {
        assert_eq!(classify_source_word(reserved), None, "{reserved:?}");
        assert!(
            is_reserved_user_name(reserved),
            "{reserved:?} should be reserved"
        );
    }
    for ordinary in [
        "caseload",
        "fromage",
        "from_",
        "_from_x",
        "inner",
        "in_",
        "_inx",
        "into_value",
        "throughput",
        "whenever",
    ] {
        assert!(
            !is_reserved_user_name(ordinary),
            "{ordinary:?} only contains a structural keyword and stays ordinary"
        );
    }
}

#[test]
fn retired_and_unreserved_spellings_are_ordinary_names() {
    for ordinary in [
        "select", "Select", "_SELECT", "async", "Async", "__ASYNC", "yield", "Yield", "__yield",
        "checked", "Checked", "_CHECKED", "type", "Type", "TYPE", "_type", "any", "Any", "_ANY",
        "ANY",
    ] {
        assert!(is_identifier(ordinary), "{ordinary:?}");
        assert_eq!(classify_source_word(ordinary), None, "{ordinary:?}");
        assert!(!is_reserved_user_name(ordinary), "{ordinary:?}");
    }
}
