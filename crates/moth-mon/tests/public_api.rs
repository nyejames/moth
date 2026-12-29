//! WHAT: outside-crate consumer and hardening coverage for the public `moth_mon` API.
//! WHY: proves another crate can round-trip saves with only public imports and
//!      bounded budgets, without compiler internals or engine dependencies.

use moth_mon::{
    Field, Limits, MonErrorCode, PathSegment, PreparedSchema, Schema, SchemaType, Value, Variant,
    decode_document, decode_document_bytes, encode_document, encode_value,
};

#[derive(Debug, PartialEq, Eq)]
struct Window {
    width: i64,
    height: i64,
}

#[derive(Debug, PartialEq, Eq)]
enum Theme {
    Light,
    Custom(String),
}

#[derive(Debug, PartialEq, Eq)]
struct Save {
    format_version: i64,
    title: String,
    window: Window,
    scores: Vec<(String, i64)>,
    theme: Theme,
    note: Option<String>,
    exact_total: String,
}

fn save_schema() -> PreparedSchema {
    Schema::record(vec![
        Field::required("format_version", SchemaType::I64),
        Field::required("title", SchemaType::String),
        Field::with_default(
            "window",
            SchemaType::Custom {
                name: Some("Window".to_owned()),
                variants: vec![],
                fields: vec![
                    Field::required("width", SchemaType::I64),
                    Field::with_default("height", SchemaType::I64, Value::I64(720)),
                ],
            },
            Value::Record(vec![("width".to_owned(), Value::I64(1280))]),
        ),
        Field::required(
            "scores",
            SchemaType::Map {
                key: Box::new(SchemaType::String),
                value: Box::new(SchemaType::I64),
            },
        ),
        Field::required(
            "theme",
            SchemaType::Custom {
                name: Some("Theme".to_owned()),
                fields: vec![],
                variants: vec![
                    Variant::unit("Light"),
                    Variant::payload("Custom", vec![Field::required("name", SchemaType::String)]),
                ],
            },
        ),
        Field::required("note", SchemaType::Optional(Box::new(SchemaType::String))),
        Field::required("exact_total", SchemaType::Integer),
    ])
    .prepare()
    .expect("static save schema is valid")
}

fn native_save(value: Value) -> Save {
    let Value::Record(fields) = value else {
        panic!("root is a record");
    };
    let field = |name: &str| {
        fields
            .iter()
            .find(|(field_name, _)| field_name == name)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("completed schema result has {name}"))
    };
    let Value::I64(format_version) = field("format_version") else {
        panic!("format_version is I64");
    };
    let Value::String(title) = field("title") else {
        panic!("title is String");
    };
    let Value::Record(window_fields) = field("window") else {
        panic!("window is a record");
    };
    let window_field = |name: &str| {
        window_fields
            .iter()
            .find(|(field_name, _)| field_name == name)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("completed window has {name}"))
    };
    let Value::I64(width) = window_field("width") else {
        panic!("window.width is I64");
    };
    let Value::I64(height) = window_field("height") else {
        panic!("window.height is I64");
    };
    let Value::Map(entries) = field("scores") else {
        panic!("scores is a map");
    };
    let scores = entries
        .iter()
        .map(|(key, value)| {
            let Value::String(key) = key else {
                panic!("score key is String");
            };
            let Value::I64(value) = value else {
                panic!("score value is I64");
            };
            (key.clone(), *value)
        })
        .collect();
    let Value::Choice {
        variant, fields, ..
    } = field("theme")
    else {
        panic!("theme is a choice");
    };
    let theme = match variant.as_str() {
        "Light" => Theme::Light,
        "Custom" => {
            let Some((_, Value::String(name))) =
                fields.iter().find(|(field_name, _)| field_name == "name")
            else {
                panic!("custom theme has name");
            };
            Theme::Custom(name.clone())
        }
        other => panic!("unexpected theme variant {other}"),
    };
    let note = match field("note") {
        Value::None => None,
        Value::String(value) => Some(value.clone()),
        _ => panic!("note is optional String"),
    };
    let Value::Integer(exact_total) = field("exact_total") else {
        panic!("exact_total is Integer");
    };
    Save {
        format_version: *format_version,
        title: title.clone(),
        window: Window {
            width: *width,
            height: *height,
        },
        scores,
        theme,
        note,
        exact_total: exact_total.clone(),
    }
}

#[test]
fn consumer_save_round_trip_drops_source_and_converts_to_native() {
    let schema = save_schema();
    let document = Value::Record(vec![
        ("format_version".into(), Value::I64(1)),
        ("title".into(), Value::String("Strategy".into())),
        (
            "scores".into(),
            Value::Map(vec![
                (Value::String("Priya".into()), Value::I64(10)),
                (Value::String("Rob".into()), Value::I64(12)),
            ]),
        ),
        (
            "theme".into(),
            Value::Choice {
                qualifier: Some("Theme".into()),
                variant: "Custom".into(),
                fields: vec![("name".into(), Value::String("Gold".into()))],
            },
        ),
        ("note".into(), Value::None),
        (
            "exact_total".into(),
            Value::Integer("90071992547409931234567890".into()),
        ),
    ]);
    let encoded = encode_document(&document, &schema).expect("save encodes and fills defaults");
    assert!(
        encoded.contains("height") && encoded.contains("720"),
        "encoding emits completed defaults"
    );

    let window_schema = Schema::value(SchemaType::Custom {
        name: Some("Window".into()),
        variants: vec![],
        fields: vec![
            Field::required("width", SchemaType::I64),
            Field::with_default("height", SchemaType::I64, Value::I64(720)),
        ],
    })
    .prepare()
    .expect("window schema is valid");
    let fragment = encode_value(
        &Value::Record(vec![("width".into(), Value::I64(1280))]),
        &window_schema,
    )
    .expect("nested values use the same writer");
    assert_eq!(fragment, "(width = 1280, height = 720)");

    let shuffled = Value::Record(vec![
        (
            "exact_total".into(),
            Value::Integer("90071992547409931234567890".into()),
        ),
        ("note".into(), Value::None),
        (
            "theme".into(),
            Value::Choice {
                qualifier: Some("Theme".into()),
                variant: "Custom".into(),
                fields: vec![("name".into(), Value::String("Gold".into()))],
            },
        ),
        (
            "scores".into(),
            Value::Map(vec![
                (Value::String("Priya".into()), Value::I64(10)),
                (Value::String("Rob".into()), Value::I64(12)),
            ]),
        ),
        ("title".into(), Value::String("Strategy".into())),
        ("format_version".into(), Value::I64(1)),
    ]);
    let re_encoded =
        encode_document(&shuffled, &schema).expect("field order does not change output");
    assert_eq!(encoded, re_encoded);

    let from_str = decode_document(&encoded, &schema).expect("save decodes");
    let from_bytes =
        decode_document_bytes(encoded.as_bytes(), &schema).expect("bytes decode agrees");
    assert_eq!(from_str, from_bytes);
    drop(encoded);
    let save = native_save(from_str);
    assert_eq!(save.format_version, 1);
    assert_eq!(save.title, "Strategy");
    assert_eq!(
        save.window,
        Window {
            width: 1280,
            height: 720
        }
    );
    assert_eq!(
        save.scores,
        vec![("Priya".to_owned(), 10), ("Rob".to_owned(), 12)]
    );
    assert_eq!(save.theme, Theme::Custom("Gold".to_owned()));
    assert_eq!(save.note, None);
    assert_eq!(save.exact_total, "90071992547409931234567890");
}

#[test]
fn prepared_schema_is_reusable_across_decodes() {
    let schema = save_schema();
    let first = decode_document(
        r#"format_version = 1, title = "A", window = (width = 10, height = 20), scores = [->], theme = ::Light, note = none, exact_total = 1"#,
        &schema,
    )
    .expect("first decode succeeds");
    let second = decode_document(
        r#"format_version = 2, title = "B", scores = ["K" -> 3], theme = ::Custom(name = "X"), note = "hi", exact_total = 42"#,
        &schema,
    )
    .expect("second decode reuses the prepared schema");
    let again = decode_document(
        r#"format_version = 1, title = "A", window = (width = 10, height = 20), scores = [->], theme = ::Light, note = none, exact_total = 1"#,
        &schema,
    )
    .expect("schema remains reusable after success");
    assert_eq!(first, again);
    assert_ne!(first, second);

    let first_save = native_save(first);
    let second_save = native_save(second);
    assert_eq!(first_save.title, "A");
    assert_eq!(second_save.title, "B");
    assert_eq!(
        first_save.window,
        Window {
            width: 10,
            height: 20
        }
    );
    assert_eq!(
        second_save.window,
        Window {
            width: 1280,
            height: 720
        }
    );
}
#[test]
fn record_name_lookup_preserves_unicode_order_and_diagnostics() {
    let schema = Schema::record(vec![
        Field::required("zeta", SchemaType::I64),
        Field::required("café", SchemaType::I64),
        Field::required("alpha", SchemaType::I64),
        Field::required(
            "panel",
            SchemaType::Custom {
                name: Some("Panel".into()),
                variants: vec![],
                fields: vec![
                    Field::required("left", SchemaType::I64),
                    Field::required("right", SchemaType::I64),
                ],
            },
        ),
    ])
    .prepare()
    .expect("record schema prepares");
    let expected = Value::Record(vec![
        ("zeta".into(), Value::I64(1)),
        ("café".into(), Value::I64(2)),
        ("alpha".into(), Value::I64(3)),
        (
            "panel".into(),
            Value::Record(vec![
                ("left".into(), Value::I64(4)),
                ("right".into(), Value::I64(5)),
            ]),
        ),
    ]);

    let decoded = decode_document(
        "panel = Panel(4, right = 5), alpha = 3, café = 2, zeta = 1",
        &schema,
    )
    .expect("permuted Unicode names and positional-before-named values route");
    assert_eq!(decoded, expected);

    let programmatic = Value::Record(vec![
        (
            "panel".into(),
            Value::Record(vec![
                ("right".into(), Value::I64(5)),
                ("left".into(), Value::I64(4)),
            ]),
        ),
        ("alpha".into(), Value::I64(3)),
        ("café".into(), Value::I64(2)),
        ("zeta".into(), Value::I64(1)),
    ]);
    let encoded = encode_document(&programmatic, &schema).expect("permuted value encodes");
    let output_positions: Vec<_> = ["zeta", "café", "alpha", "panel", "left", "right"]
        .map(|name| {
            encoded
                .find(name)
                .expect("encoded output contains each field")
        })
        .into();
    assert!(
        output_positions.windows(2).all(|pair| pair[0] < pair[1]),
        "record and nested fields stay in schema order: {encoded}",
    );
    assert_eq!(
        decode_document(&encoded, &schema).expect("encoded document decodes"),
        expected,
    );

    let unknown = decode_document("mystery = 9", &schema).expect_err("unknown fields stay closed");
    assert_eq!(unknown.code, MonErrorCode::UnknownField);
    assert_eq!(unknown.path, vec![PathSegment::Field("mystery".into())]);

    let unknown_programmatic = Value::Record(vec![("mystery".into(), Value::I64(9))]);
    let unknown_programmatic_error = encode_document(&unknown_programmatic, &schema)
        .expect_err("programmatic values reject unknown fields");
    assert_eq!(unknown_programmatic_error.code, MonErrorCode::UnknownField);
    assert_eq!(
        unknown_programmatic_error.path,
        vec![PathSegment::Field("mystery".into())],
    );

    let duplicate = decode_document("zeta = 1, zeta = 2", &schema)
        .expect_err("a record slot cannot be supplied more than once");
    assert_eq!(duplicate.code, MonErrorCode::DuplicateField);
    assert_eq!(duplicate.path, vec![PathSegment::Field("zeta".into())]);

    let duplicate_declaration = Schema::record(vec![
        Field::required("zeta", SchemaType::I64),
        Field::required("alpha", SchemaType::I64),
        Field::required("zeta", SchemaType::I64),
        Field::required("alpha", SchemaType::I64),
    ])
    .prepare()
    .expect_err("the earliest duplicate declaration remains the diagnostic");
    assert_eq!(duplicate_declaration.code, MonErrorCode::DuplicateField);
    assert_eq!(
        duplicate_declaration.path,
        vec![PathSegment::Field("zeta".into())],
    );

    let overlap = decode_document("panel = Panel(1, left = 2, right = 3)", &schema)
        .expect_err("named fields cannot repeat a positional slot");
    assert_eq!(overlap.code, MonErrorCode::DuplicateField);
    assert_eq!(
        overlap.path,
        vec![
            PathSegment::Field("panel".into()),
            PathSegment::Field("left".into()),
        ],
    );

    let late_positional = decode_document("panel = Panel(left = 1, 2)", &schema)
        .expect_err("positional arguments still precede named arguments");
    assert_eq!(late_positional.code, MonErrorCode::ArgumentOrder);
}

#[test]
fn moth_semantic_names_are_ordinary_names_in_mon() {
    for name in [
        "type",
        "Type",
        "TYPE",
        "_type",
        "any",
        "Any",
        "_ANY",
        "ANY",
        "String",
        "string",
        "_string",
        "NOT_FAIL",
        "NOT_USE_FAST_MATH",
        "NOT_SUSPEND",
        "_NOT_FAIL",
    ] {
        let schema = Schema::record(vec![Field::required(
            name,
            SchemaType::Custom {
                name: Some(name.into()),
                variants: vec![],
                fields: vec![Field::required(name, SchemaType::I64)],
            },
        )])
        .prepare()
        .expect("a Moth semantic name is not reserved in a MON schema");
        let input = format!("{name} = {name}({name} = 42)");
        let expected = Value::Record(vec![(
            name.into(),
            Value::Record(vec![(name.into(), Value::I64(42))]),
        )]);
        assert_eq!(decode_document(&input, &schema).unwrap(), expected);

        let encoded = encode_document(&expected, &schema).unwrap();
        assert_eq!(decode_document(&encoded, &schema).unwrap(), expected);
    }
}

#[test]
fn choice_name_lookup_preserves_unicode_order_and_diagnostics() {
    let schema = Schema::record(vec![Field::required(
        "choice",
        SchemaType::Custom {
            name: Some("Palette".into()),
            fields: vec![],
            variants: vec![
                Variant::payload(
                    "Zebra",
                    vec![
                        Field::required("zeta", SchemaType::I64),
                        Field::required("café", SchemaType::I64),
                        Field::required("alpha", SchemaType::I64),
                    ],
                ),
                Variant::unit("Amber"),
                Variant::unit("Café"),
            ],
        },
    )])
    .prepare()
    .expect("choice schema prepares");
    let expected = Value::Record(vec![(
        "choice".into(),
        Value::Choice {
            qualifier: None,
            variant: "Zebra".into(),
            fields: vec![
                ("zeta".into(), Value::I64(1)),
                ("café".into(), Value::I64(2)),
                ("alpha".into(), Value::I64(3)),
            ],
        },
    )]);

    let decoded = decode_document("choice = ::Zebra(alpha = 3, zeta = 1, café = 2)", &schema)
        .expect("permuted Unicode payload names route");
    assert_eq!(decoded, expected);
    assert_eq!(
        decode_document("choice = ::Café", &schema).expect("Unicode variant name routes"),
        Value::Record(vec![(
            "choice".into(),
            Value::Choice {
                qualifier: None,
                variant: "Café".into(),
                fields: vec![],
            },
        )]),
    );

    let programmatic = Value::Record(vec![(
        "choice".into(),
        Value::Choice {
            qualifier: None,
            variant: "Zebra".into(),
            fields: vec![
                ("alpha".into(), Value::I64(3)),
                ("café".into(), Value::I64(2)),
                ("zeta".into(), Value::I64(1)),
            ],
        },
    )]);
    let encoded = encode_document(&programmatic, &schema).expect("permuted payload encodes");
    let payload_positions: Vec<_> = ["zeta", "café", "alpha"]
        .map(|name| {
            encoded
                .find(name)
                .expect("encoded payload contains each field")
        })
        .into();
    assert!(
        payload_positions.windows(2).all(|pair| pair[0] < pair[1]),
        "choice payload fields stay in schema order: {encoded}",
    );
    assert_eq!(
        decode_document(&encoded, &schema).expect("encoded choice decodes"),
        expected,
    );

    let unknown_variant =
        decode_document("choice = ::Missing", &schema).expect_err("unknown variants stay closed");
    assert_eq!(unknown_variant.code, MonErrorCode::UnknownVariant);
    assert_eq!(
        unknown_variant.path,
        vec![
            PathSegment::Field("choice".into()),
            PathSegment::Variant("Missing".into()),
        ],
    );

    let unknown_field = decode_document("choice = ::Zebra(mystery = 9)", &schema)
        .expect_err("unknown payload names stay closed");
    assert_eq!(unknown_field.code, MonErrorCode::UnknownArgument);
    assert_eq!(
        unknown_field.path,
        vec![
            PathSegment::Field("choice".into()),
            PathSegment::Variant("Zebra".into()),
            PathSegment::Field("mystery".into()),
        ],
    );

    let duplicate = decode_document("choice = ::Zebra(zeta = 1, zeta = 2)", &schema)
        .expect_err("a payload slot cannot be supplied twice");
    assert_eq!(duplicate.code, MonErrorCode::DuplicateArgument);
    assert_eq!(
        duplicate.path,
        vec![
            PathSegment::Field("choice".into()),
            PathSegment::Variant("Zebra".into()),
            PathSegment::Field("zeta".into()),
        ],
    );

    let overlap = decode_document(
        "choice = ::Zebra(1, zeta = 2, café = 3, alpha = 4)",
        &schema,
    )
    .expect_err("named arguments cannot repeat a positional payload slot");
    assert_eq!(overlap.code, MonErrorCode::DuplicateArgument);
    assert_eq!(overlap.path, duplicate.path);

    let programmatic_duplicate = Value::Record(vec![(
        "choice".into(),
        Value::Choice {
            qualifier: None,
            variant: "Zebra".into(),
            fields: vec![
                ("zeta".into(), Value::I64(1)),
                ("zeta".into(), Value::I64(2)),
            ],
        },
    )]);
    let programmatic_duplicate_error = encode_document(&programmatic_duplicate, &schema)
        .expect_err("duplicate payload fields fail");
    assert_eq!(
        programmatic_duplicate_error.code,
        MonErrorCode::DuplicateArgument,
    );
    assert_eq!(programmatic_duplicate_error.path, duplicate.path);

    let late_positional = decode_document("choice = ::Zebra(zeta = 1, 2)", &schema)
        .expect_err("choice positional arguments still precede named arguments");
    assert_eq!(late_positional.code, MonErrorCode::ArgumentOrder);

    let duplicate_variant = Schema::record(vec![Field::required(
        "choice",
        SchemaType::Custom {
            name: Some("Palette".into()),
            fields: vec![],
            variants: vec![
                Variant::unit("Zebra"),
                Variant::unit("Amber"),
                Variant::unit("Zebra"),
                Variant::unit("Amber"),
            ],
        },
    )])
    .prepare()
    .expect_err("the earliest duplicate variant remains the diagnostic");
    assert_eq!(duplicate_variant.code, MonErrorCode::InvalidSchema);
    assert_eq!(
        duplicate_variant.path,
        vec![
            PathSegment::Field("choice".into()),
            PathSegment::Variant("Zebra".into()),
        ],
    );
}

#[test]
fn duplicate_declarations_keep_the_earliest_error() {
    // Duplicate detection indexes the declarations before the walk, so it must not report a
    // repeat that an earlier declaration's own error already outranks, and the earliest
    // declaration-order repeat must stay the diagnostic.
    let field_error_first = Schema::record(vec![
        Field::required("zeta", SchemaType::I64),
        Field::required("9bad", SchemaType::I64),
        Field::required("zeta", SchemaType::I64),
    ])
    .prepare()
    .expect_err("the earlier invalid field name remains the diagnostic");
    assert_eq!(field_error_first.code, MonErrorCode::InvalidSchema);

    let duplicate_field_first = Schema::record(vec![
        Field::required("zeta", SchemaType::I64),
        Field::required("zeta", SchemaType::I64),
        Field::required("9bad", SchemaType::I64),
    ])
    .prepare()
    .expect_err("a repeat outranks a later invalid field name");
    assert_eq!(duplicate_field_first.code, MonErrorCode::DuplicateField);
    assert_eq!(
        duplicate_field_first.path,
        vec![PathSegment::Field("zeta".into())],
    );
    let duplicate_field_before_child_error = Schema::record(vec![
        Field::required("zeta", SchemaType::I64),
        Field::required(
            "zeta",
            SchemaType::Unsupported {
                name: "Missing".into(),
            },
        ),
    ])
    .prepare()
    .expect_err("the duplicate check precedes the child schema validation");
    assert_eq!(
        duplicate_field_before_child_error.code,
        MonErrorCode::DuplicateField,
    );

    let duplicate_field_before_default_error = Schema::record(vec![
        Field::required("zeta", SchemaType::I64),
        Field::with_default(
            "zeta",
            SchemaType::I64,
            Value::String("not an integer".into()),
        ),
    ])
    .prepare()
    .expect_err("the duplicate check precedes default validation");
    assert_eq!(
        duplicate_field_before_default_error.code,
        MonErrorCode::DuplicateField,
    );

    let variant_error_first = Schema::record(vec![Field::required(
        "choice",
        SchemaType::Custom {
            name: Some("Palette".into()),
            fields: vec![],
            variants: vec![
                Variant::unit("Zebra"),
                Variant::unit("9bad"),
                Variant::unit("Zebra"),
            ],
        },
    )])
    .prepare()
    .expect_err("the earlier invalid variant name remains the diagnostic");
    assert_eq!(variant_error_first.code, MonErrorCode::InvalidSchema);
    assert_eq!(
        variant_error_first.path,
        vec![
            PathSegment::Field("choice".into()),
            PathSegment::Variant("9bad".into()),
        ],
    );

    let duplicate_variant_first = Schema::record(vec![Field::required(
        "choice",
        SchemaType::Custom {
            name: Some("Palette".into()),
            fields: vec![],
            variants: vec![
                Variant::unit("Zebra"),
                Variant::payload("Zebra", vec![Field::required("9bad", SchemaType::I64)]),
                Variant::unit("9bad"),
            ],
        },
    )])
    .prepare()
    .expect_err("a repeat outranks a later invalid variant name");
    assert_eq!(duplicate_variant_first.code, MonErrorCode::InvalidSchema);
    assert_eq!(
        duplicate_variant_first.path,
        vec![
            PathSegment::Field("choice".into()),
            PathSegment::Variant("Zebra".into()),
        ],
    );
}

#[test]
fn duplicate_declarations_respect_the_node_budget_prefix() {
    // Every declaration pays one node before its own duplicate check, so a repeat the
    // remaining node budget cannot reach must keep the budget error.
    let field_repeat = |max_nodes: usize| {
        Schema::record(vec![
            Field::required("zeta", SchemaType::I64),
            Field::required("zeta", SchemaType::I64),
        ])
        .with_limits(Limits {
            max_nodes,
            ..Limits::default()
        })
        .prepare()
    };

    let exhausted = field_repeat(3).expect_err("the field repeat sits past the remaining nodes");
    assert_eq!(exhausted.code, MonErrorCode::NodeBudget);

    let reachable = field_repeat(4).expect_err("the field repeat stays inside the node budget");
    assert_eq!(reachable.code, MonErrorCode::DuplicateField);
    assert_eq!(reachable.path, vec![PathSegment::Field("zeta".into())]);

    let variant_repeat = |max_nodes: usize| {
        Schema::record(vec![Field::required(
            "choice",
            SchemaType::Custom {
                name: Some("Palette".into()),
                fields: vec![],
                variants: vec![Variant::unit("Zebra"), Variant::unit("Zebra")],
            },
        )])
        .with_limits(Limits {
            max_nodes,
            ..Limits::default()
        })
        .prepare()
    };

    let exhausted =
        variant_repeat(4).expect_err("the variant repeat sits past the remaining nodes");
    assert_eq!(exhausted.code, MonErrorCode::NodeBudget);

    let reachable = variant_repeat(5).expect_err("the variant repeat stays inside the node budget");
    assert_eq!(reachable.code, MonErrorCode::InvalidSchema);
    assert_eq!(
        reachable.path,
        vec![
            PathSegment::Field("choice".into()),
            PathSegment::Variant("Zebra".into()),
        ],
    );
}

#[test]
fn first_error_is_deterministic() {
    let schema = save_schema();
    let input = r#"format_version = 1 title = "x", scores = [->], theme = ::Light, note = none, exact_total = 1"#;
    let first = decode_document(input, &schema).expect_err("missing comma fails");
    let second = decode_document(input, &schema).expect_err("same input fails identically");
    assert_eq!(first.code, MonErrorCode::MissingComma);
    assert_eq!(first.code, second.code);
    assert_eq!(first.span, second.span);
    assert_eq!(first.path, second.path);
    assert!(first.span.is_some());
}

#[test]
fn invalid_utf8_bytes_report_stable_span() {
    let schema = save_schema();
    let error = decode_document_bytes(&[0xff], &schema).expect_err("invalid UTF-8 fails");
    assert_eq!(error.code, MonErrorCode::InvalidUtf8);
    assert!(error.span.is_some());
    assert_eq!(error.span.unwrap().start, 0);
    assert!(error.path.is_empty());
}

#[test]
fn default_expansion_budget_is_distinct_from_syntax() {
    let tight = Schema::record(vec![Field::with_default(
        "value",
        SchemaType::I64,
        Value::I64(1),
    )])
    .with_limits(Limits {
        max_default_expansions: 0,
        ..Limits::default()
    })
    .prepare()
    .expect("tight schema prepares");
    let error = decode_document("", &tight).expect_err("default expansion exceeds budget");
    assert_eq!(error.code, MonErrorCode::DefaultBudget);

    let normal = Schema::record(vec![Field::with_default(
        "value",
        SchemaType::I64,
        Value::I64(1),
    )])
    .prepare()
    .expect("normal schema prepares");
    assert_eq!(
        decode_document("", &normal).expect("default applies"),
        Value::Record(vec![("value".into(), Value::I64(1))])
    );
}

#[test]
fn optional_and_default_rules_are_exact() {
    let schema = save_schema();
    let missing = decode_document(
        r#"format_version = 1, title = "T", scores = [->], theme = ::Light, exact_total = 1"#,
        &schema,
    )
    .expect_err("omitted optional without a default fails");
    assert_eq!(missing.code, MonErrorCode::MissingField);
    assert_eq!(missing.path, vec![PathSegment::Field("note".into())]);

    let with_none = decode_document(
        r#"format_version = 1, title = "T", scores = [->], theme = ::Light, note = none, exact_total = 1"#,
        &schema,
    )
    .expect("explicit none succeeds and window uses its default");
    let save = native_save(with_none);
    assert_eq!(save.note, None);
    assert_eq!(
        save.window,
        Window {
            width: 1280,
            height: 720
        }
    );

    let parent = Schema::record(vec![Field::with_default(
        "layout",
        SchemaType::Record {
            fields: vec![
                Field::required("width", SchemaType::I64),
                Field::required("height", SchemaType::I64),
            ],
        },
        Value::Record(vec![
            ("width".into(), Value::I64(1)),
            ("height".into(), Value::I64(2)),
        ]),
    )])
    .prepare()
    .expect("parent default schema prepares");
    let partial = decode_document("layout = (width = 9)", &parent)
        .expect_err("partial nested record does not deep-merge");
    assert_eq!(partial.code, MonErrorCode::MissingField);
}

#[test]
fn malformed_input_reports_syntax_not_budget() {
    let schema = Schema::record(vec![
        Field::required("a", SchemaType::I64),
        Field::required("b", SchemaType::I64),
    ])
    .prepare()
    .expect("schema prepares");
    let error = decode_document("a = 1 b = 2", &schema).expect_err("missing comma fails");
    assert_eq!(error.code, MonErrorCode::MissingComma);
    assert!(error.span.is_some());
}

#[test]
fn wide_input_hits_node_budget() {
    let schema = Schema::record(vec![Field::required(
        "values",
        SchemaType::Collection {
            element: Box::new(SchemaType::I64),
        },
    )])
    .with_limits(Limits {
        max_nodes: 6,
        ..Limits::default()
    })
    .prepare()
    .expect("wide schema prepares");
    let error = decode_document("values = [1, 2, 3, 4, 5, 6, 7, 8]", &schema)
        .expect_err("wide input exceeds node budget");
    assert_eq!(error.code, MonErrorCode::NodeBudget);
}

#[test]
fn deep_input_hits_depth_budget() {
    let schema = Schema::record(vec![Field::required("value", SchemaType::I64)])
        .with_limits(Limits {
            max_depth: 1,
            ..Limits::default()
        })
        .prepare()
        .expect("shallow schema prepares");
    let error = decode_document("value = (nested = 1)", &schema)
        .expect_err("deep input exceeds depth budget");
    assert_eq!(error.code, MonErrorCode::DepthBudget);
}

#[test]
fn failure_then_success_shows_no_leaked_state() {
    let schema = Schema::record(vec![Field::required("value", SchemaType::I64)])
        .prepare()
        .expect("schema prepares");
    let bad = Value::Record(vec![("value".into(), Value::String("bad".into()))]);
    let encode_error = encode_document(&bad, &schema).expect_err("wrong value type fails encoding");
    assert_eq!(encode_error.code, MonErrorCode::TypeMismatch);

    let good = Value::Record(vec![("value".into(), Value::I64(1))]);
    let encoded = encode_document(&good, &schema).expect("encoding succeeds after a failure");
    let decoded = decode_document(&encoded, &schema).expect("encoded output is valid");
    assert_eq!(decoded, good);

    let decode_error =
        decode_document("value = bad", &schema).expect_err("bare names are not literals");
    assert_eq!(decode_error.code, MonErrorCode::UnexpectedToken);
    let again =
        encode_document(&good, &schema).expect("encoding still succeeds after decode failure");
    assert_eq!(again, encoded);
}

#[test]
fn nested_scalar_encoding_quotes_strings() {
    let string_schema = Schema::value(SchemaType::String)
        .prepare()
        .expect("string schema prepares");
    assert_eq!(
        encode_value(&Value::String("looks = MON".into()), &string_schema)
            .expect("string data encodes quoted"),
        "\"looks = MON\""
    );
    let optional_schema = Schema::value(SchemaType::Optional(Box::new(SchemaType::String)))
        .prepare()
        .expect("optional schema prepares");
    assert_eq!(
        encode_value(&Value::None, &optional_schema).expect("explicit none encodes"),
        "none"
    );
}

#[test]
fn max_depth_policy_has_an_implementation_safe_ceiling() {
    let schema = Schema::value(SchemaType::I64)
        .with_limits(Limits {
            max_depth: Limits::MAX_SAFE_DEPTH + 1,
            ..Limits::default()
        })
        .prepare()
        .expect_err("unsafe recursion policies are rejected");
    assert_eq!(schema.code, MonErrorCode::DepthBudget);
}

#[test]
fn encoder_preserves_decoded_node_budget() {
    let schema = Schema::record(vec![Field::required(
        "items",
        SchemaType::Collection {
            element: Box::new(SchemaType::Record {
                fields: vec![Field::required("value", SchemaType::I64)],
            }),
        },
    )])
    .with_limits(Limits {
        max_nodes: 6,
        ..Limits::default()
    })
    .prepare()
    .expect("schema types fit the node budget");
    let decoded = decode_document("items = [(value = 1), (value = 2)]", &schema)
        .expect("collection records fit the node budget");

    let encoded = encode_document(&decoded, &schema)
        .expect("encoding a decoded value uses the same node budget");
    let round_trip =
        decode_document(&encoded, &schema).expect("encoded output remains valid under the schema");
    assert_eq!(round_trip, decoded);
}

#[test]
fn default_maps_use_the_same_node_cost_as_authored_maps() {
    use moth_mon::{
        Field, Limits, MonErrorCode, PreparedSchema, Schema, SchemaType, Value, decode_document,
        encode_document,
    };

    fn prepared(max_nodes: usize) -> PreparedSchema {
        Schema::record(vec![Field::required(
            "items",
            SchemaType::Collection {
                element: Box::new(SchemaType::Record {
                    fields: vec![Field::with_default(
                        "m",
                        SchemaType::Map {
                            key: Box::new(SchemaType::I64),
                            value: Box::new(SchemaType::I64),
                        },
                        Value::Map(vec![(Value::I64(1), Value::I64(2))]),
                    )],
                }),
            },
        )])
        .with_limits(Limits {
            max_nodes,
            ..Limits::default()
        })
        .prepare()
        .expect("schema preparation fits the selected budget")
    }

    let omitted = "items = [(), (), (), ()]";
    let explicit = "items = [(m = [1 -> 2]), (m = [1 -> 2]), \
                    (m = [1 -> 2]), (m = [1 -> 2])]";

    let tight = prepared(18);
    for input in [omitted, explicit] {
        let error = decode_document(input, &tight)
            .expect_err("the same completed maps need the same node budget");
        assert_eq!(error.code, MonErrorCode::NodeBudget);
    }

    let sufficient = prepared(22);
    let from_defaults =
        decode_document(omitted, &sufficient).expect("defaulted maps fit the complete node budget");
    let from_explicit =
        decode_document(explicit, &sufficient).expect("explicit maps fit the complete node budget");
    assert_eq!(from_defaults, from_explicit);

    let encoded = encode_document(&from_defaults, &sufficient)
        .expect("the completed decoded value remains encodable");
    assert_eq!(
        decode_document(&encoded, &sufficient).expect("encoded maps decode"),
        from_defaults,
    );
}

#[test]
fn default_maps_inside_choice_payload_share_the_same_node_cost() {
    use moth_mon::{
        Field, Limits, MonErrorCode, PreparedSchema, Schema, SchemaType, Value, Variant,
        decode_document, encode_document,
    };

    fn prepared(max_nodes: usize) -> PreparedSchema {
        Schema::record(vec![Field::required(
            "items",
            SchemaType::Collection {
                element: Box::new(SchemaType::Custom {
                    name: Some("Pick".to_owned()),
                    fields: vec![],
                    variants: vec![Variant::payload(
                        "With",
                        vec![Field::required(
                            "settings",
                            SchemaType::Record {
                                fields: vec![Field::with_default(
                                    "m",
                                    SchemaType::Map {
                                        key: Box::new(SchemaType::I64),
                                        value: Box::new(SchemaType::I64),
                                    },
                                    Value::Map(vec![
                                        (Value::I64(1), Value::I64(2)),
                                        (Value::I64(3), Value::I64(4)),
                                    ]),
                                )],
                            },
                        )],
                    )],
                }),
            },
        )])
        .with_limits(Limits {
            max_nodes,
            ..Limits::default()
        })
        .prepare()
        .expect("schema preparation fits the selected budget")
    }

    let omitted = "items = [::With(settings = ()), ::With(settings = ()), ::With(settings = ())]";
    let explicit = "items = [::With(settings = (m = [1 -> 2, 3 -> 4])), \
                    ::With(settings = (m = [1 -> 2, 3 -> 4])), \
                    ::With(settings = (m = [1 -> 2, 3 -> 4]))]";

    let tight = prepared(26);
    for input in [omitted, explicit] {
        let error = decode_document(input, &tight)
            .expect_err("the same completed choice maps need the same node budget");
        assert_eq!(error.code, MonErrorCode::NodeBudget);
    }
    let programmatic = Value::Record(vec![(
        "items".into(),
        Value::Collection(vec![
            Value::Choice {
                qualifier: None,
                variant: "With".into(),
                fields: vec![("settings".into(), Value::Record(vec![]))],
            },
            Value::Choice {
                qualifier: None,
                variant: "With".into(),
                fields: vec![("settings".into(), Value::Record(vec![]))],
            },
            Value::Choice {
                qualifier: None,
                variant: "With".into(),
                fields: vec![("settings".into(), Value::Record(vec![]))],
            },
        ]),
    )]);
    let error = encode_document(&programmatic, &tight)
        .expect_err("programmatic choice defaults need the same node budget");
    assert_eq!(error.code, MonErrorCode::NodeBudget);

    let sufficient = prepared(29);
    let from_defaults = decode_document(omitted, &sufficient)
        .expect("defaulted choice maps fit the complete node budget");
    let from_explicit = decode_document(explicit, &sufficient)
        .expect("explicit choice maps fit the complete node budget");
    assert_eq!(from_defaults, from_explicit);

    let encoded_programmatic = encode_document(&programmatic, &sufficient)
        .expect("programmatic choice defaults fit the complete node budget");
    assert_eq!(
        decode_document(&encoded_programmatic, &sufficient)
            .expect("encoded programmatic choice maps decode"),
        from_defaults,
    );

    let encoded = encode_document(&from_defaults, &sufficient)
        .expect("the completed decoded choice value remains encodable");
    assert_eq!(
        decode_document(&encoded, &sufficient).expect("encoded choice maps decode"),
        from_defaults,
    );
}

#[test]
fn input_and_output_byte_limits_are_distinct() {
    use moth_mon::{
        Field, Limits, MonErrorCode, Schema, SchemaType, Value, decode_document, encode_document,
    };

    let schema = Schema::record(vec![Field::required("v", SchemaType::String)])
        .with_limits(Limits {
            max_input_bytes: 8,
            max_output_bytes: 1024,
            ..Limits::default()
        })
        .prepare()
        .expect("schema prepares despite the tight input limit");

    let value = Value::Record(vec![("v".into(), Value::String("hello".into()))]);
    let encoded = encode_document(&value, &schema).expect("output fits the larger output budget");
    assert!(
        encoded.len() > 8,
        "encoded text exceeds the input budget: {encoded:?}"
    );
    let error =
        decode_document(&encoded, &schema).expect_err("the same text exceeds the input budget");
    assert_eq!(error.code, MonErrorCode::InputBudget);
}

#[test]
fn encoded_duplicate_map_key_reports_the_key_path() {
    let schema = Schema::value(SchemaType::Map {
        key: Box::new(SchemaType::String),
        value: Box::new(SchemaType::I64),
    })
    .prepare()
    .expect("map schema prepares");
    let error = encode_value(
        &Value::Map(vec![
            (Value::String("same".into()), Value::I64(1)),
            (Value::String("same".into()), Value::I64(2)),
        ]),
        &schema,
    )
    .expect_err("duplicate map keys must fail");

    assert_eq!(error.code, MonErrorCode::DuplicateMapKey);
    assert_eq!(error.path, vec![PathSegment::MapKey("same".into())]);
}

#[test]
fn encoded_duplicate_key_path_respects_decoded_byte_budget() {
    let schema = Schema::value(SchemaType::Map {
        key: Box::new(SchemaType::String),
        value: Box::new(SchemaType::I64),
    })
    .with_limits(Limits {
        max_decoded_bytes: 12,
        ..Limits::default()
    })
    .prepare()
    .expect("map schema prepares");
    let error = encode_value(
        &Value::Map(vec![
            (Value::String("same".into()), Value::I64(1)),
            (Value::String("same".into()), Value::I64(2)),
        ]),
        &schema,
    )
    .expect_err("duplicate diagnostic path bytes are budgeted before allocation");

    assert_eq!(error.code, MonErrorCode::DecodedBudget);
}

#[test]
fn custom_type_common_and_payload_defaults_round_trip_through_public_api() {
    let size = SchemaType::Custom {
        name: None,
        fields: vec![
            Field::required("width", SchemaType::I32),
            Field::with_default("height", SchemaType::I32, Value::I32(720)),
        ],
        variants: vec![],
    };
    let schema = Schema::record(vec![Field::required(
        "event",
        SchemaType::Custom {
            name: Some("event_type".into()),
            fields: vec![
                Field::with_default("serial", SchemaType::U64, Value::U64(u64::MAX)),
                Field::with_default(
                    "note",
                    SchemaType::Optional(Box::new(SchemaType::String)),
                    Value::String("default".into()),
                ),
            ],
            variants: vec![
                Variant::unit("ready"),
                Variant::payload(
                    "resized",
                    vec![
                        Field::required("size", size),
                        Field::with_default(
                            "empty",
                            SchemaType::Custom {
                                name: None,
                                fields: vec![],
                                variants: vec![],
                            },
                            Value::Record(vec![]),
                        ),
                    ],
                ),
            ],
        },
    )])
    .prepare()
    .expect("common and payload defaults prepare");
    let expected = |qualifier| {
        Value::Record(vec![(
            "event".into(),
            Value::Choice {
                qualifier,
                variant: "resized".into(),
                fields: vec![
                    ("serial".into(), Value::U64(u64::MAX)),
                    ("note".into(), Value::None),
                    (
                        "size".into(),
                        Value::Record(vec![
                            ("width".into(), Value::I32(1280)),
                            ("height".into(), Value::I32(720)),
                        ]),
                    ),
                    ("empty".into(), Value::Record(vec![])),
                ],
            },
        )])
    };
    let input = "event = event_type::resized(note = none, size = (width = 1280), empty = ())";
    let decoded = decode_document(input, &schema).expect("mixed defaults complete");
    assert_eq!(decoded, expected(Some("event_type".into())));
    let encoded = encode_document(&decoded, &schema).expect("completed event encodes");
    assert_eq!(decode_document(&encoded, &schema).unwrap(), expected(None));

    let ready = decode_document("event = ::ready()", &schema)
        .expect("a bare declared variant with common fields requires parentheses");
    assert_eq!(
        ready,
        Value::Record(vec![(
            "event".into(),
            Value::Choice {
                qualifier: None,
                variant: "ready".into(),
                fields: vec![
                    ("serial".into(), Value::U64(u64::MAX)),
                    ("note".into(), Value::String("default".into())),
                ],
            },
        )])
    );
    let tight_schema = Schema::record(vec![Field::required(
        "event",
        SchemaType::Custom {
            name: None,
            fields: vec![Field::with_default(
                "serial",
                SchemaType::I32,
                Value::I32(1),
            )],
            variants: vec![
                Variant::unit("ready"),
                Variant::payload(
                    "changed",
                    vec![Field::with_default("count", SchemaType::I32, Value::I32(3))],
                ),
            ],
        },
    )])
    .with_limits(Limits {
        max_default_expansions: 0,
        ..Limits::default()
    })
    .prepare()
    .unwrap();
    let error = decode_document("event = ::ready()", &tight_schema).unwrap_err();
    assert_eq!(error.code, MonErrorCode::DefaultBudget);
    assert_eq!(
        error.path,
        [
            PathSegment::Field("event".into()),
            PathSegment::Variant("ready".into()),
            PathSegment::Field("serial".into())
        ]
    );
    assert_eq!(error.span, Some(moth_mon::Span { start: 8, end: 17 }));
    for (variant, omitted, mut fields) in [
        ("ready", "serial", vec![]),
        ("changed", "count", vec![("serial".into(), Value::I32(1))]),
    ] {
        let document = |fields| {
            Value::Record(vec![(
                "event".into(),
                Value::Choice {
                    qualifier: None,
                    variant: variant.into(),
                    fields,
                },
            )])
        };
        let error = encode_document(&document(fields.clone()), &tight_schema).unwrap_err();
        assert_eq!(error.code, MonErrorCode::DefaultBudget);
        assert_eq!(
            error.path,
            [
                PathSegment::Field("event".into()),
                PathSegment::Variant(variant.into()),
                PathSegment::Field(omitted.into())
            ]
        );
        assert_eq!(error.span, None);
        fields.push((omitted.into(), Value::I32(2)));
        let explicit = document(fields);
        let text = encode_document(&explicit, &tight_schema).unwrap();
        assert_eq!(decode_document(&text, &tight_schema).unwrap(), explicit);
    }
    decode_document("event = ::ready(serial = 2)", &tight_schema)
        .expect("an explicitly supplied common field needs no default budget");
    assert!(decode_document("event = ::ready", &schema).is_err());
    assert_eq!(
        decode_document("event = Other::ready()", &schema)
            .unwrap_err()
            .code,
        MonErrorCode::QualifierMismatch,
    );
    assert!(decode_document("event = ::resized(size = (height = 3))", &schema).is_err());
    assert!(decode_document("event = ::resized(size = (width = 1 + 2))", &schema).is_err());
    assert_eq!(
        decode_document("event = ::ready(serial = 1, serial = 2)", &schema)
            .unwrap_err()
            .code,
        MonErrorCode::DuplicateArgument,
    );
    assert_eq!(
        decode_document("event = ::ready(extra = 1)", &schema)
            .unwrap_err()
            .code,
        MonErrorCode::UnknownArgument,
    );
    assert!(decode_document("::ready()", &schema).is_err());
}

#[test]
fn variant_name_fits_once_across_omitted_common_and_payload_fields() {
    let name = "V".repeat(256);
    let schema = Schema::record(vec![Field::required(
        "event",
        SchemaType::Custom {
            name: None,
            fields: vec![Field::with_default("id", SchemaType::I32, Value::I32(7))],
            variants: vec![Variant::payload(
                &name,
                vec![Field::with_default(
                    "ok",
                    SchemaType::Bool,
                    Value::Bool(true),
                )],
            )],
        },
    )])
    .with_limits(Limits {
        // The parser and the completed value each own the name, not each default.
        max_decoded_bytes: 600,
        ..Limits::default()
    })
    .prepare()
    .unwrap();
    let data = decode_document(&format!("event = ::{name}()"), &schema).unwrap();
    assert_eq!(
        data,
        Value::Record(vec![(
            "event".into(),
            Value::Choice {
                qualifier: None,
                variant: name,
                fields: vec![
                    ("id".into(), Value::I32(7)),
                    ("ok".into(), Value::Bool(true))
                ],
            }
        )])
    );
}

#[test]
fn supplied_output_label_budget_failure_stays_on_the_parent() {
    let schema = Schema::record(vec![Field::required(
        "event",
        SchemaType::Custom {
            name: None,
            fields: vec![Field::required("enabled", SchemaType::Bool)],
            variants: vec![Variant::unit("Ready")],
        },
    )])
    .with_limits(Limits {
        max_decoded_bytes: 32,
        ..Limits::default()
    })
    .prepare()
    .unwrap();
    let error = decode_document("event = ::Ready(true)", &schema).unwrap_err();
    assert_eq!(error.code, MonErrorCode::DecodedBudget);
    assert_eq!(error.path, [PathSegment::Field("event".into())]);
    assert_eq!(error.span, Some(moth_mon::Span { start: 8, end: 21 }));
}

#[test]
fn required_parent_does_not_inherit_child_defaults() {
    let schema = Schema::record(vec![Field::required(
        "layout",
        SchemaType::Custom {
            name: None,
            fields: vec![Field::with_default(
                "height",
                SchemaType::I32,
                Value::I32(720),
            )],
            variants: vec![],
        },
    )])
    .prepare()
    .unwrap();
    for error in [
        decode_document("()", &schema).unwrap_err(),
        encode_document(&Value::Record(vec![]), &schema).unwrap_err(),
    ] {
        assert_eq!(error.code, MonErrorCode::MissingField);
        assert_eq!(error.path, [PathSegment::Field("layout".into())]);
    }
    let value = decode_document("layout = ()", &schema).unwrap();
    assert_eq!(
        value,
        Value::Record(vec![(
            "layout".into(),
            Value::Record(vec![("height".into(), Value::I32(720))])
        )])
    );
    let encoded = encode_document(&value, &schema).unwrap();
    assert_eq!(decode_document(&encoded, &schema).unwrap(), value);
}

#[test]
fn anonymous_variants_require_context_and_schema_fields_stay_required() {
    let anonymous = SchemaType::Custom {
        name: None,
        fields: vec![Field::required("host", SchemaType::I32)],
        variants: vec![Variant::payload(
            "selected",
            vec![Field::with_default(
                "amount",
                SchemaType::I32,
                Value::I32(4),
            )],
        )],
    };
    let schema = Schema::record(vec![Field::required("item", anonymous)])
        .prepare()
        .unwrap();
    let expected = Value::Record(vec![(
        "item".into(),
        Value::Choice {
            qualifier: None,
            variant: "selected".into(),
            fields: vec![
                ("host".into(), Value::I32(9)),
                ("amount".into(), Value::I32(4)),
            ],
        },
    )]);
    assert_eq!(
        decode_document("item = ::selected(9)", &schema).unwrap(),
        expected
    );
    let encoded = encode_document(&expected, &schema).unwrap();
    assert_eq!(decode_document(&encoded, &schema).unwrap(), expected);
    assert!(decode_document("item = ::selected()", &schema).is_err());
    assert_eq!(
        decode_document("item = Named::selected(9)", &schema)
            .unwrap_err()
            .code,
        MonErrorCode::QualifierMismatch,
    );

    let collision = Schema::value(SchemaType::Custom {
        name: None,
        fields: vec![Field::required("host", SchemaType::I32)],
        variants: vec![Variant::payload(
            "selected",
            vec![Field::required("host", SchemaType::I32)],
        )],
    });
    assert!(collision.prepare().is_err());
}

#[test]
fn quoted_text_and_standalone_character_sequences_remain_distinct() {
    let schema = Schema::record(vec![
        Field::required("text", SchemaType::String),
        Field::required(
            "chars",
            SchemaType::Collection {
                element: Box::new(SchemaType::Char),
            },
        ),
    ])
    .prepare()
    .unwrap();
    let expected = Value::Record(vec![
        ("text".into(), Value::String("é".into())),
        ("chars".into(), Value::Collection(vec![Value::Char('é')])),
    ]);
    assert_eq!(
        decode_document("text = \"é\", chars = ['é']", &schema).unwrap(),
        expected
    );
    let encoded = encode_document(&expected, &schema).unwrap();
    assert_eq!(decode_document(&encoded, &schema).unwrap(), expected);
    assert!(decode_document("text = ['é'], chars = ['é']", &schema).is_err());
    assert!(decode_document("text = \"é\", chars = \"é\"", &schema).is_err());
    assert!(decode_document("text = [], chars = []", &schema).is_err());
    for chars in [vec![], vec![Value::Char('é')]] {
        let error = Schema::record(vec![Field::with_default(
            "text",
            SchemaType::String,
            Value::Collection(chars),
        )])
        .prepare()
        .unwrap_err();
        assert_eq!(error.code, MonErrorCode::InvalidDefault);
        assert_eq!(error.path, [PathSegment::Field("text".into())]);
        assert_eq!(error.span, None);
    }
}

#[test]
fn nested_variant_and_field_errors_restore_paths_and_enforce_exact_byte_budget() {
    let schema = |max_decoded_bytes| {
        Schema::record(vec![Field::required(
            "outer",
            SchemaType::Custom {
                name: None,
                fields: Vec::new(),
                variants: vec![Variant::payload(
                    "Full",
                    vec![Field::required("item", SchemaType::I64)],
                )],
            },
        )])
        .with_limits(Limits {
            max_decoded_bytes,
            ..Limits::default()
        })
        .prepare()
        .expect("schema prepares")
    };

    // Exact decoded bytes for `outer = ::Full(item = 1)`: parser + validation + owned header.
    let exact_ok = (13..=128)
        .find(|&limit| decode_document("outer = ::Full(item = 1)", &schema(limit)).is_ok())
        .unwrap_or_else(|| {
            panic!(
                "expected decode to succeed: {:?}",
                decode_document("outer = ::Full(item = 1)", &schema(1024))
            )
        });
    assert!(matches!(
        decode_document("outer = ::Full(item = 1)", &schema(exact_ok)).expect("exact budget fits"),
        Value::Record(_)
    ));
    assert_eq!(
        decode_document("outer = ::Full(item = 1)", &schema(exact_ok - 1))
            .unwrap_err()
            .code,
        MonErrorCode::DecodedBudget
    );

    // One byte short of each error's own exact budget reports DecodedBudget; exact reports the
    // distinct choice error with its complete nested variant/field path.
    for (input, expected_code, expected_field) in [
        (
            "outer = ::Full(nope = 1)",
            MonErrorCode::UnknownArgument,
            "nope",
        ),
        (
            "outer = ::Full(item = 1, item = 2)",
            MonErrorCode::DuplicateArgument,
            "item",
        ),
    ] {
        let exact = (13..=128)
            .find(|&limit| {
                decode_document(input, &schema(limit)).unwrap_err().code == expected_code
            })
            .expect("exact error budget exists");
        assert_eq!(
            decode_document(input, &schema(exact - 1)).unwrap_err().code,
            MonErrorCode::DecodedBudget,
            "{input}"
        );
        let error = decode_document(input, &schema(exact)).unwrap_err();
        assert_eq!(error.code, expected_code, "{input}");
        assert_eq!(
            error.path,
            [
                PathSegment::Field("outer".into()),
                PathSegment::Variant("Full".into()),
                PathSegment::Field(expected_field.into()),
            ],
            "{input}"
        );
    }
}

#[path = "public_api/numeric.rs"]
mod numeric;
#[path = "public_api/resources.rs"]
mod resources;
