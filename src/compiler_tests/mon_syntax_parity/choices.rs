//! Choice-data parity fixtures.
//!
//! WHAT: owns qualified choice values, payload routing and checked receiver identity.
//! WHY: source and MON share explicit variant construction while MON also validates a schema.

use crate::compiler_frontend::compiler_messages::InvalidChoiceVariantReason;
use crate::compiler_frontend::instrumentation::lock_counter_test;
use crate::mon::{Field, MonErrorCode, PathSegment, Schema, SchemaType, Value, Variant};

use super::support::{
    CallShapeExpectation, MonExpectation, ParityFixture, SourceExpectation, SourceReason,
    assert_fixture, fixture, in_declarations, in_literal, mon_span, source_unknown_variant,
};

fn theme_variants() -> Vec<Variant> {
    vec![
        Variant::unit("Ready"),
        Variant::payload(
            "Pair",
            vec![
                Field::required("first", SchemaType::I32),
                Field::required("second", SchemaType::I32),
            ],
        ),
    ]
}

fn theme_declaration() -> &'static str {
    "Theme = (:\n    Ready,\n    Pair = ( first I32, second I32 ),\n)\n"
}

fn theme_schema() -> Schema {
    Schema::record(vec![Field::required(
        "status",
        SchemaType::Custom {
            name: Some("Theme".into()),
            fields: Vec::new(),
            variants: theme_variants(),
        },
    )])
}

fn choice_fixtures() -> Vec<ParityFixture> {
    let mut fixtures = Vec::new();

    for (name, literal, variant, fields) in [
        (
            "contextual_unit_choice_variant",
            "status = ::Ready",
            "Ready",
            vec![],
        ),
        (
            "contextual_payload_choice_variant",
            "status = ::Pair(second = 2, first = 1)",
            "Pair",
            vec![
                ("first".into(), Value::I32(1)),
                ("second".into(), Value::I32(2)),
            ],
        ),
    ] {
        let source_value = Value::Record(vec![(
            "status".into(),
            Value::Choice {
                qualifier: Some("Theme".into()),
                variant: variant.into(),
                fields: fields.clone(),
            },
        )]);
        let mon_value = Value::Record(vec![(
            "status".into(),
            Value::Choice {
                qualifier: None,
                variant: variant.into(),
                fields,
            },
        )]);
        fixtures.push(
            fixture(
                name,
                literal,
                theme_declaration(),
                theme_schema(),
                SourceExpectation::AcceptObserved(source_value),
                MonExpectation::Accept(mon_value),
            )
            .with_source_override(format!(
                "{}Holder = ( status Theme )\ndata = Holder({literal})\n",
                theme_declaration()
            ))
            .with_source_nominal_type("", "Holder"),
        );
    }

    fixtures.push(fixture(
        "qualified_unit_choice_variant",
        "status = Theme::Ready",
        theme_declaration(),
        theme_schema(),
        SourceExpectation::Accept,
        MonExpectation::Accept(Value::Record(vec![(
            "status".into(),
            Value::Choice {
                qualifier: Some("Theme".into()),
                variant: "Ready".into(),
                fields: Vec::new(),
            },
        )])),
    ));

    fixtures.push(fixture(
        "qualified_payload_variant_with_reordered_named_fields",
        "status = Theme::Pair(second = 2, first = 1)",
        theme_declaration(),
        theme_schema(),
        SourceExpectation::Accept,
        MonExpectation::Accept(Value::Record(vec![(
            "status".into(),
            Value::Choice {
                qualifier: Some("Theme".into()),
                variant: "Pair".into(),
                fields: vec![
                    ("first".into(), Value::I32(1)),
                    ("second".into(), Value::I32(2)),
                ],
            },
        )])),
    ));

    let expected_pair = Value::Record(vec![(
        "status".into(),
        Value::Choice {
            qualifier: Some("Theme".into()),
            variant: "Pair".into(),
            fields: vec![
                ("first".into(), Value::I32(1)),
                ("second".into(), Value::I32(2)),
            ],
        },
    )]);

    for (layout_name, spacing) in [("space", " "), ("tab", "\t")] {
        let literal = format!("status = Theme::Pair{spacing}(first = 1, second = 2)");
        fixtures.push(fixture(
            format!("choice_payload_head_same_line_{layout_name}"),
            literal,
            theme_declaration(),
            theme_schema(),
            SourceExpectation::Accept,
            MonExpectation::Accept(expected_pair.clone()),
        ));
    }

    for (layout_name, separator) in [("lf", "\n"), ("crlf", "\r\n"), ("line_comment", " -- c\n")] {
        let literal = format!("status = Theme::Pair{separator}(first = 1, second = 2)");
        fixtures.push(fixture(
            format!("choice_payload_head_separated_{layout_name}"),
            literal.clone(),
            theme_declaration(),
            theme_schema(),
            SourceExpectation::Reject {
                code: "MOTH-RULE-0029",
                reason: SourceReason::InvalidChoiceVariant(
                    InvalidChoiceVariantReason::VariantMissingParentheses,
                ),
                site: in_literal(&literal, "Pair", 1),
            },
            MonExpectation::Reject {
                code: MonErrorCode::MissingComma,
                span: mon_span(&literal, "(", 1),
                path: Vec::new(),
            },
        ));
    }

    let unknown = "status = Theme::Missing".to_owned();
    fixtures.push(fixture(
        "unknown_choice_variant",
        unknown.clone(),
        theme_declaration(),
        theme_schema(),
        source_unknown_variant(in_literal(&unknown, "Missing", 1)),
        MonExpectation::Reject {
            code: MonErrorCode::UnknownVariant,
            span: mon_span(&unknown, "Missing", 1),
            path: vec![
                PathSegment::Field("status".into()),
                PathSegment::Variant("Missing".into()),
            ],
        },
    ));

    let duplicate = "status = Theme::Pair(first = 1, first = 2, second = 3)".to_owned();
    fixtures.push(fixture(
        "duplicate_choice_payload_fields",
        duplicate.clone(),
        theme_declaration(),
        theme_schema(),
        SourceExpectation::Reject {
            code: "MOTH-RULE-0054",
            reason: SourceReason::CallShape(CallShapeExpectation::DuplicateArgument {
                parameter_index: 0,
            }),
            site: in_literal(&duplicate, "first", 2),
        },
        MonExpectation::Reject {
            code: MonErrorCode::DuplicateArgument,
            span: mon_span(&duplicate, "first", 2),
            path: vec![
                PathSegment::Field("status".into()),
                PathSegment::Variant("Pair".into()),
                PathSegment::Field("first".into()),
            ],
        },
    ));

    // Source builds its declared choice; MON checks the qualifier against the supplied schema.
    let wrong_qualifier = "status = OtherTheme::Ready".to_owned();
    fixtures.push(
        fixture(
            "wrong_choice_qualifier_with_matching_variant_shape",
            wrong_qualifier.clone(),
            "Theme = (: Ready)\nOtherTheme = (: Ready)\n",
            theme_schema(),
            SourceExpectation::AcceptObserved(Value::Record(vec![(
                "status".into(),
                Value::Choice {
                    qualifier: Some("OtherTheme".into()),
                    variant: "Ready".into(),
                    fields: Vec::new(),
                },
            )])),
            MonExpectation::Reject {
                code: MonErrorCode::QualifierMismatch,
                span: mon_span(&wrong_qualifier, "OtherTheme", 1),
                path: vec![PathSegment::Field("status".into())],
            },
        )
        .with_outcome_difference("schema-versus-source-identity"),
    );
    let typed_declarations =
        "Theme = (: Ready)\nOtherTheme = (: Ready)\nHolder = ( status Theme )\n";
    let typed_source = format!("{typed_declarations}data = Holder({wrong_qualifier})\n");
    fixtures.push(
        fixture(
            "wrong_choice_qualifier_rejected_by_typed_source_receiver",
            wrong_qualifier.clone(),
            typed_declarations,
            theme_schema(),
            SourceExpectation::Reject {
                code: "MOTH-TYPE-0001",
                reason: SourceReason::TypeMismatch,
                site: in_declarations(&typed_source, "Ready", 3),
            },
            MonExpectation::Reject {
                code: MonErrorCode::QualifierMismatch,
                span: mon_span(&wrong_qualifier, "OtherTheme", 1),
                path: vec![PathSegment::Field("status".into())],
            },
        )
        .with_source_override(typed_source),
    );

    let event_declarations = concat!(
        "Event = (serial I32 = 7, detail = (height I32 = 720), ",
        ": Changed = (width I32 = 1280, note String? = \"guest\"), Ready)\n",
        "Holder = (event Event)\n",
    );
    let event_schema = || {
        Schema::record(vec![Field::required(
            "event",
            SchemaType::Custom {
                name: Some("Event".into()),
                fields: vec![
                    Field::with_default("serial", SchemaType::I32, Value::I32(7)),
                    Field::with_default(
                        "detail",
                        SchemaType::Custom {
                            name: None,
                            fields: vec![Field::with_default(
                                "height",
                                SchemaType::I32,
                                Value::I32(720),
                            )],
                            variants: Vec::new(),
                        },
                        Value::Record(vec![("height".into(), Value::I32(720))]),
                    ),
                ],
                variants: vec![
                    Variant::payload(
                        "Changed",
                        vec![
                            Field::with_default("width", SchemaType::I32, Value::I32(1280)),
                            Field::with_default(
                                "note",
                                SchemaType::Optional(Box::new(SchemaType::String)),
                                Value::String("guest".into()),
                            ),
                        ],
                    ),
                    Variant::unit("Ready"),
                ],
            },
        )])
    };
    for (name, literal, variant, fields) in [
        (
            "common_and_payload_defaults_with_explicit_none",
            "event = Event::Changed(9, width = 4, note = none)",
            "Changed",
            vec![
                ("serial".into(), Value::I32(9)),
                (
                    "detail".into(),
                    Value::Record(vec![("height".into(), Value::I32(720))]),
                ),
                ("width".into(), Value::I32(4)),
                ("note".into(), Value::None),
            ],
        ),
        (
            "omitted_common_and_payload_defaults",
            "event = Event::Changed()",
            "Changed",
            vec![
                ("serial".into(), Value::I32(7)),
                (
                    "detail".into(),
                    Value::Record(vec![("height".into(), Value::I32(720))]),
                ),
                ("width".into(), Value::I32(1280)),
                ("note".into(), Value::String("guest".into())),
            ],
        ),
        (
            "bare_variant_with_defaulted_common_fields",
            "event = Event::Ready()",
            "Ready",
            vec![
                ("serial".into(), Value::I32(7)),
                (
                    "detail".into(),
                    Value::Record(vec![("height".into(), Value::I32(720))]),
                ),
            ],
        ),
    ] {
        let mut case = fixture(
            name,
            literal,
            event_declarations,
            event_schema(),
            SourceExpectation::Accept,
            MonExpectation::Accept(Value::Record(vec![(
                "event".into(),
                Value::Choice {
                    qualifier: Some("Event".into()),
                    variant: variant.into(),
                    fields,
                },
            )])),
        )
        .with_source_override(format!("{event_declarations}data = Holder({literal})\n"))
        .with_source_nominal_type("", "Holder");
        if variant == "Changed" {
            case = case.with_source_optional("event.note");
        }
        fixtures.push(case);
    }

    let anonymous = "Holder = (status = (: Ready, Pair = (first I32, second I32)))\n";
    let literal = "status = ::Pair(1, 2)";
    fixtures.push(
        fixture(
            "anonymous_contextual_payload",
            literal,
            anonymous,
            Schema::record(vec![Field::required(
                "status",
                SchemaType::Custom {
                    name: None,
                    fields: Vec::new(),
                    variants: theme_variants(),
                },
            )]),
            SourceExpectation::Accept,
            MonExpectation::Accept(Value::Record(vec![(
                "status".into(),
                Value::Choice {
                    qualifier: None,
                    variant: "Pair".into(),
                    fields: vec![
                        ("first".into(), Value::I32(1)),
                        ("second".into(), Value::I32(2)),
                    ],
                },
            )])),
        )
        .with_source_override(format!("{anonymous}data = Holder({literal})\n"))
        .with_source_nominal_type("", "Holder"),
    );
    fixtures
}

#[test]
fn source_and_mon_choice_data_parity() {
    let _guard = lock_counter_test();
    for fixture in choice_fixtures() {
        assert_fixture(fixture);
    }
}
