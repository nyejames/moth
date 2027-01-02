//! Common quoted string and character parity fixtures.
//!
//! WHAT: covers source/MON shared escapes, Unicode literal scalars, string-contained syntax, and
//!       character scalar boundaries.
//! WHY: quoted content must not leak delimiters or comments into the surrounding parser.

use crate::compiler_frontend::instrumentation::lock_counter_test;
use crate::mon::{Field, MonErrorCode, PathSegment, Schema, SchemaType, Value};

use super::support::{
    MonExpectation, ParityFixture, SourceExpectation, SourceReason, assert_fixture, fixture,
    in_literal, mon_span,
};

fn string_fixtures() -> Vec<ParityFixture> {
    let mut fixtures = Vec::new();

    let escaped_literal = r#"escaped = "quote: \" slash: \\ newline: \n carriage: \r tab: \t", unicode = "Moth 🪁 café", delimiters = "// -- ) , = {1, 2} {\"key\" = 1}", letter = '🧪'"#;
    fixtures.push(fixture(
        "common_quoted_escapes_unicode_and_delimiter_text",
        escaped_literal,
        "",
        Schema::record(vec![
            Field::required("escaped", SchemaType::String),
            Field::required("unicode", SchemaType::String),
            Field::required("delimiters", SchemaType::String),
            Field::required("letter", SchemaType::Char),
        ]),
        SourceExpectation::Accept,
        MonExpectation::Accept(Value::Record(vec![
            (
                "escaped".into(),
                Value::String("quote: \" slash: \\ newline: \n carriage: \r tab: \t".into()),
            ),
            ("unicode".into(), Value::String("Moth 🪁 café".into())),
            (
                "delimiters".into(),
                Value::String(r#"// -- ) , = {1, 2} {"key" = 1}"#.into()),
            ),
            ("letter".into(), Value::Char('🧪')),
        ])),
    ));

    let boundary_literal = r#"empty = "", quote = "\"", slash = "\\", pair = "\\\"""#;
    fixtures.push(fixture(
        "quoted_string_escape_boundaries",
        boundary_literal,
        "",
        Schema::record(vec![
            Field::required("empty", SchemaType::String),
            Field::required("quote", SchemaType::String),
            Field::required("slash", SchemaType::String),
            Field::required("pair", SchemaType::String),
        ]),
        SourceExpectation::Accept,
        MonExpectation::Accept(Value::Record(vec![
            ("empty".into(), Value::String(String::new())),
            ("quote".into(), Value::String("\"".into())),
            ("slash".into(), Value::String("\\".into())),
            ("pair".into(), Value::String("\\\"".into())),
        ])),
    ));

    let text_literal = r#"text = "Hi", blank = "", letter = 'H', words = ["Hello", "World"], no_words = [], one_blank = [""], counts = ["Hi" -> 2]"#;
    fixtures.push(
        fixture(
            "text_character_and_text_collection_boundaries",
            text_literal,
            "",
            Schema::record(vec![
                Field::required("text", SchemaType::String),
                Field::required("blank", SchemaType::String),
                Field::required("letter", SchemaType::Char),
                Field::required(
                    "words",
                    SchemaType::Collection { element: Box::new(SchemaType::String) },
                ),
                Field::required(
                    "no_words",
                    SchemaType::Collection { element: Box::new(SchemaType::String) },
                ),
                Field::required(
                    "one_blank",
                    SchemaType::Collection { element: Box::new(SchemaType::String) },
                ),
                Field::required(
                    "counts",
                    SchemaType::Map {
                        key: Box::new(SchemaType::String),
                        value: Box::new(SchemaType::I32),
                    },
                ),
            ]),
            SourceExpectation::Accept,
            MonExpectation::Accept(Value::Record(vec![
                ("text".into(), Value::String("Hi".into())),
                ("blank".into(), Value::String(String::new())),
                ("letter".into(), Value::Char('H')),
                ("words".into(), Value::Collection(vec![
                    Value::String("Hello".into()),
                    Value::String("World".into()),
                ])),
                ("no_words".into(), Value::Collection(vec![])),
                ("one_blank".into(), Value::Collection(vec![Value::String(String::new())])),
                ("counts".into(), Value::Map(vec![(Value::String("Hi".into()), Value::I32(2))])),
            ])),
        )
        .with_source_override(format!(
            "Texts = (text String, blank [Char], letter Char, words [String], no_words [String], one_blank [String], counts [String -> I32])\ndata = Texts({text_literal})\n"
        ))
        .with_source_nominal_type("", "Texts"),
    );

    for (name, literal, text, fragment) in [
        (
            "character_list_is_not_mon_text",
            "text = ['H', 'i']",
            "Hi",
            "['H', 'i']",
        ),
        ("empty_list_is_not_mon_text", "text = []", "", "[]"),
    ] {
        fixtures.push(
            fixture(
                name,
                literal,
                "",
                Schema::record(vec![Field::required("text", SchemaType::String)]),
                SourceExpectation::AcceptObserved(Value::Record(vec![(
                    "text".into(),
                    Value::String(text.into()),
                )])),
                MonExpectation::Reject {
                    code: MonErrorCode::TypeMismatch,
                    span: mon_span(literal, fragment, 1),
                    path: vec![PathSegment::Field("text".into())],
                },
            )
            .with_source_override(format!("Texts = (text String)\ndata = Texts({literal})\n"))
            .with_source_nominal_type("", "Texts")
            .with_outcome_difference("literal-data-versus-source-syntax"),
        );
    }

    let multi_scalar_literal = "letter = 'ab'";
    fixtures.push(fixture(
        "character_rejects_multiple_unicode_scalars",
        multi_scalar_literal,
        "",
        Schema::record(vec![Field::required("letter", SchemaType::Char)]),
        SourceExpectation::Reject {
            code: "MOTH-SYNTAX-0009",
            reason: SourceReason::UnexpectedCharacterScalar,
            site: in_literal(multi_scalar_literal, "b", 1),
        },
        MonExpectation::Reject {
            code: MonErrorCode::InvalidCharacter,
            span: mon_span(multi_scalar_literal, "b", 1),
            path: vec![PathSegment::Field("letter".into())],
        },
    ));

    fixtures
}

#[test]
fn conventional_character_escapes_match_mon_data() {
    let _guard = lock_counter_test();
    let literal =
        r"slash = '\\', apostrophe = '\'', newline = '\n', carriage_return = '\r', tab = '\t'";
    let expected = [
        ("slash", '\\'),
        ("apostrophe", '\''),
        ("newline", '\n'),
        ("carriage_return", '\r'),
        ("tab", '\t'),
    ];
    assert_fixture(fixture(
        "conventional_character_escapes",
        literal,
        "",
        Schema::record(
            expected
                .iter()
                .map(|(name, _)| Field::required(*name, SchemaType::Char))
                .collect(),
        ),
        SourceExpectation::Accept,
        MonExpectation::Accept(Value::Record(
            expected
                .into_iter()
                .map(|(name, value)| (name.into(), Value::Char(value)))
                .collect(),
        )),
    ));
}

#[test]
fn quoted_strings_and_characters_match_mon_data() {
    let _guard = lock_counter_test();
    for fixture in string_fixtures() {
        assert_fixture(fixture);
    }
}
