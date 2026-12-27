//! Small deterministic combinations of compatible source and MON syntax.
//!
//! WHAT: varies named-entry spacing, nested record depth, explicit qualifiers and numeric text.
//! WHY: bounded combinations catch cross-boundary interactions without turning into fuzzing.

use crate::compiler_frontend::compiler_messages::{
    CommonSyntaxMistakeReason, CompileTimeEvaluationErrorReason, InvalidChoiceVariantReason,
    InvalidExpressionReason, MissingWhitespace, SymbolicSpacingConstruct, SymbolicSpacingError,
};
use crate::compiler_frontend::instrumentation::lock_counter_test;
use crate::mon::{Field, MonErrorCode, PathSegment, Schema, SchemaType, Value, Variant};
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use moth_lexical::numeric::parse::NumberLiteralErrorReason;

use super::support::{
    MonExpectation, SourceExpectation, SourceReason, assert_fixture, fixture, in_declarations,
    in_literal, mon_named_entry_error, mon_numeric_error, mon_span, source_expression_assignment,
    source_invalid_expression, source_invalid_number,
};

#[test]
fn bounded_syntax_perturbations_keep_typed_parity() {
    let _guard = lock_counter_test();
    let equal_spacing = [" ", "\t", "\n"];
    let comma_spacing = [" ", "\t", "\n"];
    let integer_literals = [("1", 1), ("1_0", 10)];
    let float_literals = [
        ("1.5", 0x3ff8_0000_0000_0000),
        ("1e0", 0x3ff0_0000_0000_0000),
    ];
    let mut fixtures = Vec::new();

    let flat_schema = Schema::record(vec![
        Field::required("first", SchemaType::I32),
        Field::required("second", SchemaType::F64),
    ]);
    for (equal_index, after_equal) in equal_spacing.iter().enumerate() {
        for (comma_index, after_comma) in comma_spacing.iter().enumerate() {
            for (integer_text, integer_value) in integer_literals {
                for (float_text, float_bits) in float_literals {
                    let literal = format!(
                        "first ={after_equal}{integer_text},{after_comma}second ={after_equal}{float_text}"
                    );
                    fixtures.push(fixture(
                        format!("flat_eq_{equal_index}_comma_{comma_index}_{literal:?}"),
                        literal,
                        "",
                        flat_schema.clone(),
                        SourceExpectation::Accept,
                        MonExpectation::Accept(Value::Record(vec![
                            ("first".into(), Value::I32(integer_value)),
                            ("second".into(), Value::F64(f64::from_bits(float_bits))),
                        ])),
                    ));
                }
            }
        }
    }

    let nested_integer = ("1_0", 10);
    for depth in 0..=2 {
        let nested_schema =
            Schema::record(vec![Field::required("value", nested_record_type(depth))]);
        for (equal_index, after_equal) in equal_spacing.iter().enumerate() {
            let nested_literal = nested_record_literal(depth, after_equal, nested_integer.0);
            let literal = format!("value ={after_equal}{nested_literal}");
            fixtures.push(fixture(
                format!("nested_depth_{depth}_eq_{equal_index}_{literal:?}"),
                literal,
                "",
                nested_schema.clone(),
                SourceExpectation::Accept,
                MonExpectation::Accept(Value::Record(vec![(
                    "value".into(),
                    nested_record_value(depth, nested_integer.1),
                )])),
            ));
        }
    }

    let point_schema = Schema::record(vec![Field::required(
        "point",
        SchemaType::Custom {
            name: Some("Point".into()),
            variants: Vec::new(),
            fields: vec![Field::required("x", SchemaType::I32)],
        },
    )]);
    for (spacing_index, after_equal) in equal_spacing.iter().take(2).enumerate() {
        for (number_text, number_value) in integer_literals {
            let literal = format!("point = Point(x ={after_equal}{number_text})");
            fixtures.push(
                fixture(
                    format!("point_qualifier_{spacing_index}_{literal:?}"),
                    literal,
                    "Point = ( x I32 )\n",
                    point_schema.clone(),
                    SourceExpectation::Accept,
                    MonExpectation::Accept(Value::Record(vec![(
                        "point".into(),
                        Value::Record(vec![("x".into(), Value::I32(number_value))]),
                    )])),
                )
                .with_source_nominal_type("point", "Point"),
            );
        }
    }

    let choice_declarations = "Theme = (:\n    Ready,\n    Selected = ( value I32 ),\n)\n";
    let choice_schema = Schema::record(vec![Field::required(
        "selection",
        SchemaType::Custom {
            name: Some("Theme".into()),
            fields: Vec::new(),
            variants: vec![
                Variant::unit("Ready"),
                Variant::payload("Selected", vec![Field::required("value", SchemaType::I32)]),
            ],
        },
    )]);
    for (spacing_index, after_equal) in equal_spacing.iter().take(2).enumerate() {
        for (number_text, number_value) in integer_literals {
            let literal = format!("selection = Theme::Selected(value ={after_equal}{number_text})");
            fixtures.push(fixture(
                format!("choice_qualifier_{spacing_index}_{literal:?}"),
                literal,
                choice_declarations,
                choice_schema.clone(),
                SourceExpectation::Accept,
                MonExpectation::Accept(Value::Record(vec![(
                    "selection".into(),
                    Value::Choice {
                        qualifier: Some("Theme".into()),
                        variant: "Selected".into(),
                        fields: vec![("value".into(), Value::I32(number_value))],
                    },
                )])),
            ));
        }
    }
    fixtures.push(fixture(
        "choice_unit_qualifier_Theme::Ready",
        "selection = Theme::Ready",
        choice_declarations,
        choice_schema,
        SourceExpectation::Accept,
        MonExpectation::Accept(Value::Record(vec![(
            "selection".into(),
            Value::Choice {
                qualifier: Some("Theme".into()),
                variant: "Ready".into(),
                fields: Vec::new(),
            },
        )])),
    ));

    assert_eq!(
        fixtures.len(),
        54,
        "the deterministic perturbation corpus must remain bounded"
    );
    for fixture in fixtures {
        assert_fixture(fixture);
    }
}

#[derive(Clone, Copy)]
struct TriviaClass {
    name: &'static str,
    text: &'static str,
    source_line_break: Option<&'static str>,
}

const TRIVIA_CLASSES: [TriviaClass; 13] = [
    TriviaClass {
        name: "none",
        text: "",
        source_line_break: None,
    },
    TriviaClass {
        name: "space",
        text: " ",
        source_line_break: None,
    },
    TriviaClass {
        name: "tab",
        text: "\t",
        source_line_break: None,
    },
    TriviaClass {
        name: "lf",
        text: "\n",
        source_line_break: Some("\n"),
    },
    TriviaClass {
        name: "cr",
        text: "\r",
        source_line_break: Some("\r"),
    },
    TriviaClass {
        name: "crlf",
        text: "\r\n",
        source_line_break: Some("\r\n"),
    },
    TriviaClass {
        name: "line_comment",
        text: " -- matrix comment\n",
        source_line_break: Some("\n"),
    },
    TriviaClass {
        name: "vertical_tab",
        text: "\u{000b}",
        source_line_break: None,
    },
    TriviaClass {
        name: "form_feed",
        text: "\u{000c}",
        source_line_break: None,
    },
    TriviaClass {
        name: "nel",
        text: "\u{0085}",
        source_line_break: None,
    },
    TriviaClass {
        name: "line_separator",
        text: "\u{2028}",
        source_line_break: None,
    },
    TriviaClass {
        name: "paragraph_separator",
        text: "\u{2029}",
        source_line_break: None,
    },
    TriviaClass {
        name: "nbsp",
        text: "\u{00a0}",
        source_line_break: None,
    },
];

#[test]
fn logical_layout_boundary_matrix_keeps_typed_parity() {
    let _guard = lock_counter_test();
    let mut fixtures = Vec::new();

    for trivia in TRIVIA_CLASSES {
        fixtures.extend([
            first_field_before_equals(trivia),
            later_field_before_equals(trivia),
            nested_field_before_equals(trivia),
            nominal_field_before_equals(trivia),
            choice_field_before_equals(trivia),
            after_equals(trivia),
            before_comma(trivia),
            after_comma(trivia),
            after_record_opener(trivia),
            before_record_closer(trivia),
            nominal_head_gap(trivia),
            choice_head_gap(trivia),
        ]);
    }

    assert_eq!(
        fixtures.len(),
        TRIVIA_CLASSES.len() * 12,
        "the explicit boundary table covers each trivia class at every selected position and receiver"
    );
    for fixture in fixtures {
        assert_fixture(fixture);
    }
}

struct NamedSpacingCase {
    context: &'static str,
    prefix: &'static str,
    field: &'static str,
    suffix: &'static str,
    declarations: &'static str,
    equals_occurrence: usize,
    value: &'static str,
    schema: Schema,
    path: Vec<PathSegment>,
}

struct MapSpacingCase {
    position: &'static str,
    prefix: &'static str,
    key: &'static str,
    literal_arrow: usize,
    source_arrow: usize,
    value: &'static str,
    path: Vec<PathSegment>,
}

#[test]
fn missing_separator_spacing_is_rejected_by_source_and_mon() {
    let _guard = lock_counter_test();
    let named_cases = [
        NamedSpacingCase {
            context: "first",
            prefix: "",
            field: "first",
            suffix: "",
            declarations: "",
            equals_occurrence: 1,
            value: "1",
            schema: Schema::record(vec![Field::required("first", SchemaType::I32)]),
            path: vec![PathSegment::Field("first".into())],
        },
        NamedSpacingCase {
            context: "later",
            prefix: "first = 10, ",
            field: "later",
            suffix: "",
            declarations: "",
            equals_occurrence: 2,
            value: "2",
            schema: Schema::record(vec![
                Field::required("first", SchemaType::I32),
                Field::required("later", SchemaType::I32),
            ]),
            path: vec![PathSegment::Field("later".into())],
        },
        NamedSpacingCase {
            context: "nested",
            prefix: "outer = (",
            field: "inner",
            suffix: ")",
            declarations: "",
            equals_occurrence: 2,
            value: "3",
            schema: Schema::record(vec![Field::required(
                "outer",
                SchemaType::Record {
                    fields: vec![Field::required("inner", SchemaType::I32)],
                },
            )]),
            path: vec![
                PathSegment::Field("outer".into()),
                PathSegment::Field("inner".into()),
            ],
        },
        NamedSpacingCase {
            context: "nominal",
            prefix: "box = Box(",
            field: "inner",
            suffix: ")",
            declarations: "Box = ( inner I32 )\n",
            equals_occurrence: 2,
            value: "4",
            schema: Schema::record(vec![Field::required(
                "box",
                SchemaType::Custom {
                    name: Some("Box".into()),
                    variants: Vec::new(),
                    fields: vec![Field::required("inner", SchemaType::I32)],
                },
            )]),
            path: vec![
                PathSegment::Field("box".into()),
                PathSegment::Field("inner".into()),
            ],
        },
        NamedSpacingCase {
            context: "choice_payload",
            prefix: "state = Theme::Pair(",
            field: "inner",
            suffix: ")",
            declarations: "Theme = (:\n    Pair = ( inner I32 ),\n)\n",
            equals_occurrence: 2,
            value: "5",
            schema: Schema::record(vec![Field::required(
                "state",
                SchemaType::Custom {
                    name: Some("Theme".into()),
                    fields: Vec::new(),
                    variants: vec![Variant::payload(
                        "Pair",
                        vec![Field::required("inner", SchemaType::I32)],
                    )],
                },
            )]),
            path: vec![
                PathSegment::Field("state".into()),
                PathSegment::Variant("Pair".into()),
                PathSegment::Field("inner".into()),
            ],
        },
    ];
    let mut fixtures = Vec::new();

    for case in named_cases {
        for spacing in SHARED_SEPARATOR_SPACINGS {
            fixtures.push(named_spacing_fixture(&case, spacing));
        }
    }

    let map_cases = [
        MapSpacingCase {
            position: "first",
            prefix: "",
            key: "\"alpha\"",
            literal_arrow: 1,
            source_arrow: 2,
            value: "1",
            path: vec![PathSegment::Field("items".into())],
        },
        MapSpacingCase {
            position: "later",
            prefix: "\"alpha\" -> 10, ",
            key: "\"beta\"",
            literal_arrow: 2,
            source_arrow: 3,
            value: "2",
            path: vec![PathSegment::Field("items".into()), PathSegment::Index(1)],
        },
    ];
    for case in map_cases {
        for spacing in SHARED_SEPARATOR_SPACINGS
            .iter()
            .chain(&MAP_KEY_GAP_SPACINGS)
        {
            fixtures.push(map_spacing_fixture(&case, *spacing));
        }
    }

    assert_eq!(
        fixtures.len(),
        5 * SHARED_SEPARATOR_SPACINGS.len()
            + 2 * (SHARED_SEPARATOR_SPACINGS.len() + MAP_KEY_GAP_SPACINGS.len()),
        "each named-entry context and map-entry position covers every missing-side spelling"
    );
    for fixture in fixtures {
        assert_fixture(fixture);
    }
}

/// One malformed gap around the separator between an entry label or key and its value.
#[derive(Clone, Copy)]
struct SeparatorSpacing {
    name: &'static str,
    before: &'static str,
    after: &'static str,
    missing: MissingWhitespace,
}

/// A line break after a compact separator still leaves the left side unspaced.
const SHARED_SEPARATOR_SPACINGS: [SeparatorSpacing; 4] = [
    SeparatorSpacing {
        name: "before",
        before: "",
        after: " ",
        missing: MissingWhitespace::Before,
    },
    SeparatorSpacing {
        name: "after",
        before: " ",
        after: "",
        missing: MissingWhitespace::After,
    },
    SeparatorSpacing {
        name: "both",
        before: "",
        after: "",
        missing: MissingWhitespace::Both,
    },
    SeparatorSpacing {
        name: "before_with_line_break_value",
        before: "",
        after: "\n",
        missing: MissingWhitespace::Before,
    },
];

/// Map keys may reach `->` across a line break or comment, which still leaves `->` needing
/// whitespace after it.
const MAP_KEY_GAP_SPACINGS: [SeparatorSpacing; 2] = [
    SeparatorSpacing {
        name: "after_line_break_key",
        before: "\n",
        after: "",
        missing: MissingWhitespace::After,
    },
    SeparatorSpacing {
        name: "after_comment_key",
        before: " -- gap\n",
        after: "",
        missing: MissingWhitespace::After,
    },
];

fn named_spacing_fixture(
    case: &NamedSpacingCase,
    spacing: SeparatorSpacing,
) -> super::support::ParityFixture {
    let entry = format!(
        "{}{}={}{}",
        case.field, spacing.before, spacing.after, case.value
    );
    let literal = format!("{}{entry}{}", case.prefix, case.suffix);
    fixture(
        format!("{}_named_spacing_missing_{}", case.context, spacing.name),
        literal.clone(),
        case.declarations,
        case.schema.clone(),
        source_spacing_error(
            SymbolicSpacingConstruct::Assignment,
            spacing.missing,
            in_literal(&literal, "=", case.equals_occurrence),
        ),
        MonExpectation::Reject {
            code: MonErrorCode::UnexpectedToken,
            span: mon_span(&literal, "=", case.equals_occurrence),
            path: case.path.clone(),
        },
    )
}

fn map_spacing_fixture(
    case: &MapSpacingCase,
    spacing: SeparatorSpacing,
) -> super::support::ParityFixture {
    let entry = format!(
        "{}{}->{}{}",
        case.key, spacing.before, spacing.after, case.value
    );
    let map_literal = format!("[{}{entry}]", case.prefix);
    let literal = format!("items = {map_literal}");
    let source = format!(
        "MapHolder = ( items [String -> I32] )\n\
         data = MapHolder(items = {map_literal})\n"
    );
    let schema = Schema::record(vec![Field::required(
        "items",
        SchemaType::Map {
            key: Box::new(SchemaType::String),
            value: Box::new(SchemaType::I32),
        },
    )]);

    fixture(
        format!(
            "map_{}_entry_spacing_missing_{}",
            case.position, spacing.name
        ),
        literal.clone(),
        "",
        schema,
        source_spacing_error(
            SymbolicSpacingConstruct::MapArrow,
            spacing.missing,
            in_declarations(&source, "->", case.source_arrow),
        ),
        MonExpectation::Reject {
            code: MonErrorCode::UnexpectedToken,
            span: mon_span(&literal, "->", case.literal_arrow),
            path: case.path.clone(),
        },
    )
    .with_source_override(source)
    .with_source_nominal_type("", "MapHolder")
}

fn source_spacing_error(
    construct: SymbolicSpacingConstruct,
    missing: MissingWhitespace,
    site: super::support::SourceSite,
) -> SourceExpectation {
    SourceExpectation::Reject {
        code: "MOTH-SYNTAX-0031",
        reason: SourceReason::CommonSyntaxMistake(
            CommonSyntaxMistakeReason::InvalidSymbolicSpacing {
                error: SymbolicSpacingError { construct, missing },
            },
        ),
        site,
    }
}

fn first_field_before_equals(trivia: TriviaClass) -> super::support::ParityFixture {
    let literal = format!("first{} = 1", trivia.text);
    let schema = Schema::record(vec![Field::required("first", SchemaType::I32)]);
    let (source, mon) = if trivia.source_line_break.is_some() {
        (
            source_expression_assignment(in_literal(&literal, "=", 1)),
            mon_named_entry_error(&literal, "first", Vec::new()),
        )
    } else {
        (
            SourceExpectation::Accept,
            MonExpectation::Accept(Value::Record(vec![("first".into(), Value::I32(1))])),
        )
    };
    fixture(
        format!("first_field_before_equals_{}", trivia.name),
        literal,
        "first #= 0\n",
        schema,
        source,
        mon,
    )
}

fn later_field_before_equals(trivia: TriviaClass) -> super::support::ParityFixture {
    let literal = format!("first = 0, later{} = 1", trivia.text);
    let schema = Schema::record(vec![
        Field::required("first", SchemaType::I32),
        Field::required("later", SchemaType::I32),
    ]);
    let (source, mon) = if trivia.source_line_break.is_some() {
        (
            source_invalid_expression(
                InvalidExpressionReason::AnonymousRecordFieldNotNamed,
                in_literal(&literal, "later", 1),
            ),
            mon_named_entry_error(&literal, "later", Vec::new()),
        )
    } else {
        (
            SourceExpectation::Accept,
            MonExpectation::Accept(Value::Record(vec![
                ("first".into(), Value::I32(0)),
                ("later".into(), Value::I32(1)),
            ])),
        )
    };
    fixture(
        format!("later_field_before_equals_{}", trivia.name),
        literal,
        "",
        schema,
        source,
        mon,
    )
}

fn nested_field_before_equals(trivia: TriviaClass) -> super::support::ParityFixture {
    let literal = format!("outer = (inner{} = 1)", trivia.text);
    let schema = Schema::record(vec![Field::required(
        "outer",
        SchemaType::Record {
            fields: vec![Field::required("inner", SchemaType::I32)],
        },
    )]);
    let (source, mon) = if trivia.source_line_break.is_some() {
        (
            source_expression_assignment(in_literal(&literal, "=", 2)),
            mon_named_entry_error(&literal, "inner", vec![PathSegment::Field("outer".into())]),
        )
    } else {
        (
            SourceExpectation::Accept,
            MonExpectation::Accept(Value::Record(vec![(
                "outer".into(),
                Value::Record(vec![("inner".into(), Value::I32(1))]),
            )])),
        )
    };
    fixture(
        format!("nested_field_before_equals_{}", trivia.name),
        literal,
        "inner #= 0\n",
        schema,
        source,
        mon,
    )
}

fn nominal_field_before_equals(trivia: TriviaClass) -> super::support::ParityFixture {
    let literal = format!("box = Box(inner{} = 1)", trivia.text);
    let schema = Schema::record(vec![Field::required(
        "box",
        SchemaType::Custom {
            name: Some("Box".into()),
            variants: Vec::new(),
            fields: vec![Field::required("inner", SchemaType::I32)],
        },
    )]);
    let (source, mon) = if trivia.source_line_break.is_some() {
        (
            source_expression_assignment(in_literal(&literal, "=", 2)),
            mon_named_entry_error(&literal, "inner", vec![PathSegment::Field("box".into())]),
        )
    } else {
        (
            SourceExpectation::Accept,
            MonExpectation::Accept(Value::Record(vec![(
                "box".into(),
                Value::Record(vec![("inner".into(), Value::I32(1))]),
            )])),
        )
    };
    fixture(
        format!("nominal_field_before_equals_{}", trivia.name),
        literal,
        "inner #= 0\nBox = ( inner I32 )\n",
        schema,
        source,
        mon,
    )
    .with_source_nominal_type("box", "Box")
}

fn choice_field_before_equals(trivia: TriviaClass) -> super::support::ParityFixture {
    let literal = format!("state = Theme::Pair(inner{} = 1)", trivia.text);
    let schema = Schema::record(vec![Field::required(
        "state",
        SchemaType::Custom {
            name: Some("Theme".into()),
            fields: Vec::new(),
            variants: vec![
                Variant::unit("Ready"),
                Variant::payload("Pair", vec![Field::required("inner", SchemaType::I32)]),
            ],
        },
    )]);
    let (source, mon) = if trivia.source_line_break.is_some() {
        (
            source_expression_assignment(in_literal(&literal, "=", 2)),
            mon_named_entry_error(
                &literal,
                "inner",
                vec![
                    PathSegment::Field("state".into()),
                    PathSegment::Variant("Pair".into()),
                ],
            ),
        )
    } else {
        (
            SourceExpectation::Accept,
            MonExpectation::Accept(Value::Record(vec![(
                "state".into(),
                Value::Choice {
                    qualifier: Some("Theme".into()),
                    variant: "Pair".into(),
                    fields: vec![("inner".into(), Value::I32(1))],
                },
            )])),
        )
    };
    fixture(
        format!("choice_field_before_equals_{}", trivia.name),
        literal,
        "inner #= 0\nTheme = (:\n    Ready,\n    Pair = ( inner I32 ),\n)\n",
        schema,
        source,
        mon,
    )
}

fn after_equals(trivia: TriviaClass) -> super::support::ParityFixture {
    let literal = format!("first = {}1", trivia.text);
    fixture(
        format!("after_equals_{}", trivia.name),
        literal,
        "",
        Schema::record(vec![Field::required("first", SchemaType::I32)]),
        SourceExpectation::Accept,
        MonExpectation::Accept(Value::Record(vec![("first".into(), Value::I32(1))])),
    )
}

fn comma_boundary_schema() -> Schema {
    Schema::record(vec![
        Field::required("first", SchemaType::I32),
        Field::required("later", SchemaType::I32),
    ])
}

fn comma_boundary_value() -> Value {
    Value::Record(vec![
        ("first".into(), Value::I32(1)),
        ("later".into(), Value::I32(2)),
    ])
}

fn before_comma(trivia: TriviaClass) -> super::support::ParityFixture {
    let literal = format!("first = 1{}, later = 2", trivia.text);
    fixture(
        format!("before_comma_{}", trivia.name),
        literal,
        "",
        comma_boundary_schema(),
        SourceExpectation::Accept,
        MonExpectation::Accept(comma_boundary_value()),
    )
}

fn after_comma(trivia: TriviaClass) -> super::support::ParityFixture {
    let literal = format!("first = 1,{}later = 2", trivia.text);
    fixture(
        format!("after_comma_{}", trivia.name),
        literal,
        "",
        comma_boundary_schema(),
        SourceExpectation::Accept,
        MonExpectation::Accept(comma_boundary_value()),
    )
}

fn nested_record_boundary_schema() -> Schema {
    Schema::record(vec![Field::required(
        "outer",
        SchemaType::Record {
            fields: vec![Field::required("inner", SchemaType::I32)],
        },
    )])
}

fn nested_record_boundary_value() -> Value {
    Value::Record(vec![(
        "outer".into(),
        Value::Record(vec![("inner".into(), Value::I32(1))]),
    )])
}

fn after_record_opener(trivia: TriviaClass) -> super::support::ParityFixture {
    let literal = format!("outer = ({}inner = 1)", trivia.text);
    fixture(
        format!("after_record_opener_{}", trivia.name),
        literal,
        "",
        nested_record_boundary_schema(),
        SourceExpectation::Accept,
        MonExpectation::Accept(nested_record_boundary_value()),
    )
}

fn before_record_closer(trivia: TriviaClass) -> super::support::ParityFixture {
    let literal = format!("outer = (inner = 1{})", trivia.text);
    fixture(
        format!("before_record_closer_{}", trivia.name),
        literal,
        "",
        nested_record_boundary_schema(),
        SourceExpectation::Accept,
        MonExpectation::Accept(nested_record_boundary_value()),
    )
}

fn nominal_head_gap(trivia: TriviaClass) -> super::support::ParityFixture {
    let literal = format!("box = Box{}(inner = 1)", trivia.text);
    let schema = Schema::record(vec![Field::required(
        "box",
        SchemaType::Custom {
            name: Some("Box".into()),
            variants: Vec::new(),
            fields: vec![Field::required("inner", SchemaType::I32)],
        },
    )]);
    let expected = Value::Record(vec![(
        "box".into(),
        Value::Record(vec![("inner".into(), Value::I32(1))]),
    )]);
    let (source, mon) = match trivia.source_line_break {
        None => (SourceExpectation::Accept, MonExpectation::Accept(expected)),
        Some(_) => (
            SourceExpectation::Reject {
                code: "MOTH-RULE-0053",
                reason: SourceReason::CompileTimeEvaluation(
                    CompileTimeEvaluationErrorReason::NonConstantReferenceInConstant,
                ),
                site: in_literal(&literal, "Box", 1),
            },
            MonExpectation::Reject {
                code: MonErrorCode::UnexpectedToken,
                span: mon_span(&literal, "Box", 1),
                path: vec![PathSegment::Field("box".into())],
            },
        ),
    };
    fixture(
        format!("nominal_head_gap_{}", trivia.name),
        literal,
        "Box = ( inner I32 )\n",
        schema,
        source,
        mon,
    )
    .with_source_nominal_type("box", "Box")
}

fn choice_head_gap(trivia: TriviaClass) -> super::support::ParityFixture {
    let literal = format!("status = Theme::Pair{}(inner = 1)", trivia.text);
    let schema = Schema::record(vec![Field::required(
        "status",
        SchemaType::Custom {
            name: Some("Theme".into()),
            fields: Vec::new(),
            variants: vec![
                Variant::unit("Ready"),
                Variant::payload("Pair", vec![Field::required("inner", SchemaType::I32)]),
            ],
        },
    )]);
    let expected = Value::Record(vec![(
        "status".into(),
        Value::Choice {
            qualifier: Some("Theme".into()),
            variant: "Pair".into(),
            fields: vec![("inner".into(), Value::I32(1))],
        },
    )]);
    let (source, mon) = match trivia.source_line_break {
        None => (SourceExpectation::Accept, MonExpectation::Accept(expected)),
        Some(_) => (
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
        ),
    };
    fixture(
        format!("choice_head_gap_{}", trivia.name),
        literal,
        "Theme = (:\n    Ready,\n    Pair = ( inner I32 ),\n)\n",
        schema,
        source,
        mon,
    )
}

#[test]
fn nested_numeric_receivers_preserve_exact_width_and_fixed_values() {
    let _guard = lock_counter_test();
    let fixtures = nested_numeric_width_fixtures()
        .into_iter()
        .chain([
            nested_fixed_numeric_fixture(),
            nested_narrow_integer_rejection(),
        ])
        .collect::<Vec<_>>();

    assert_eq!(
        fixtures.len(),
        6,
        "four exact width combinations, one fixed-width stress case and one nested rejection"
    );
    for fixture in fixtures {
        assert_fixture(fixture);
    }
}

/// The four supported exact integer/float width combinations, each declaring its own receiver.
///
/// WHY: width and precision belong to the declared source and schema types, so the same
///      observable pairs are asserted through exact scalar receivers.
fn nested_numeric_width_fixtures() -> Vec<super::support::ParityFixture> {
    let f32_0_1 = f64::from(f32::from_bits(0x3dcc_cccd));
    let f64_0_1 = f64::from_bits(0x3fb9_9999_9999_999a);
    vec![
        nested_width_fixture(
            "nested_exact_int32_float32",
            "I32",
            SchemaType::I32,
            "-2147483648",
            Value::I32(i32::MIN),
            "F32",
            SchemaType::F32,
            Value::F32(f32_0_1),
        ),
        nested_width_fixture(
            "nested_exact_int32_float64",
            "I32",
            SchemaType::I32,
            "-2147483648",
            Value::I32(i32::MIN),
            "F64",
            SchemaType::F64,
            Value::F64(f64_0_1),
        ),
        nested_width_fixture(
            "nested_exact_int64_float32",
            "I64",
            SchemaType::I64,
            "-9223372036854775808",
            Value::I64(i64::MIN),
            "F32",
            SchemaType::F32,
            Value::F32(f32_0_1),
        ),
        nested_width_fixture(
            "nested_exact_int64_float64",
            "I64",
            SchemaType::I64,
            "-9223372036854775808",
            Value::I64(i64::MIN),
            "F64",
            SchemaType::F64,
            Value::F64(f64_0_1),
        ),
    ]
}

/// One nested exact-width receiver pair inside a nominal struct.
#[allow(
    clippy::too_many_arguments,
    reason = "the parity fixture keeps its name, integer type/schema/source spelling/value and floating type/schema/value explicit so authored syntax and expected exact-width values remain independently specified"
)]
fn nested_width_fixture(
    name: &str,
    int_type: &str,
    int_schema: SchemaType,
    int_text: &str,
    int_value: Value,
    float_type: &str,
    float_schema: SchemaType,
    float_value: Value,
) -> super::support::ParityFixture {
    fixture(
        name,
        format!("value = WidthPacket(int_value = {int_text}, float_value = 0.1)"),
        format!("WidthPacket = ( int_value {int_type}, float_value {float_type} )\n"),
        Schema::record(vec![Field::required(
            "value",
            SchemaType::Custom {
                name: Some("WidthPacket".into()),
                variants: Vec::new(),
                fields: vec![
                    Field::required("int_value", int_schema),
                    Field::required("float_value", float_schema),
                ],
            },
        )]),
        SourceExpectation::Accept,
        MonExpectation::Accept(Value::Record(vec![(
            "value".into(),
            Value::Record(vec![
                ("int_value".into(), int_value),
                ("float_value".into(), float_value),
            ]),
        )])),
    )
    .with_source_nominal_type("value", "WidthPacket")
}

fn nested_fixed_numeric_fixture() -> super::support::ParityFixture {
    fixture(
        "nested_fixed_numeric_representations",
        concat!(
            "value = FixedPacket(",
            "signed_minimum = I64Box(number = -9223372036854775808), ",
            "unsigned_maximum = U64Box(number = 18446744073709551615), ",
            "fixed = FloatBox(half = 1.0004882812500000000001, ",
            "single = 1.0000000596046449, negative_zero = -0.0), ",
            "price = PriceBox(number = 1.20))",
        ),
        concat!(
            "I64Box = ( number I64 )\n",
            "U64Box = ( number U64 )\n",
            "FloatBox = ( half F16, single F32, negative_zero F32 )\n",
            "PriceBox = ( number Dec2 )\n",
            "FixedPacket = ( signed_minimum I64Box, unsigned_maximum U64Box, ",
            "fixed FloatBox, price PriceBox )\n",
        ),
        Schema::record(vec![Field::required(
            "value",
            SchemaType::Custom {
                name: Some("FixedPacket".into()),
                variants: Vec::new(),
                fields: vec![
                    Field::required(
                        "signed_minimum",
                        SchemaType::Custom {
                            name: Some("I64Box".into()),
                            variants: Vec::new(),
                            fields: vec![Field::required("number", SchemaType::I64)],
                        },
                    ),
                    Field::required(
                        "unsigned_maximum",
                        SchemaType::Custom {
                            name: Some("U64Box".into()),
                            variants: Vec::new(),
                            fields: vec![Field::required("number", SchemaType::U64)],
                        },
                    ),
                    Field::required(
                        "fixed",
                        SchemaType::Custom {
                            name: Some("FloatBox".into()),
                            variants: Vec::new(),
                            fields: vec![
                                Field::required("half", SchemaType::F16),
                                Field::required("single", SchemaType::F32),
                                Field::required("negative_zero", SchemaType::F32),
                            ],
                        },
                    ),
                    Field::required(
                        "price",
                        SchemaType::Custom {
                            name: Some("PriceBox".into()),
                            variants: Vec::new(),
                            fields: vec![Field::required(
                                "number",
                                SchemaType::Decimal { scale: 2 },
                            )],
                        },
                    ),
                ],
            },
        )]),
        SourceExpectation::Accept,
        MonExpectation::Accept(Value::Record(vec![(
            "value".into(),
            Value::Record(vec![
                (
                    "signed_minimum".into(),
                    Value::Record(vec![("number".into(), Value::I64(i64::MIN))]),
                ),
                (
                    "unsigned_maximum".into(),
                    Value::Record(vec![("number".into(), Value::U64(u64::MAX))]),
                ),
                (
                    "fixed".into(),
                    Value::Record(vec![
                        (
                            "half".into(),
                            Value::F16(f64::from_bits(0x3ff0_0400_0000_0000)),
                        ),
                        (
                            "single".into(),
                            Value::F32(f64::from(f32::from_bits(0x3f80_0001))),
                        ),
                        (
                            "negative_zero".into(),
                            Value::F32(f64::from_bits(0x8000_0000_0000_0000)),
                        ),
                    ]),
                ),
                (
                    "price".into(),
                    Value::Record(vec![("number".into(), Value::Decimal("1.20".into()))]),
                ),
            ]),
        )])),
    )
    .with_source_nominal_type("value", "FixedPacket")
    .with_source_nominal_type("value.signed_minimum", "I64Box")
    .with_source_nominal_type("value.unsigned_maximum", "U64Box")
    .with_source_nominal_type("value.fixed", "FloatBox")
    .with_source_nominal_type("value.price", "PriceBox")
    .with_source_decimal("value.price.number", "120", 2)
}

fn nested_narrow_integer_rejection() -> super::support::ParityFixture {
    let literal = "outer = (small = I8Box(number = 128))";
    fixture(
        "nested_i8_out_of_range",
        literal,
        "I8Box = ( number I8 )\n",
        Schema::record(vec![Field::required(
            "outer",
            SchemaType::Record {
                fields: vec![Field::required(
                    "small",
                    SchemaType::Custom {
                        name: Some("I8Box".into()),
                        variants: Vec::new(),
                        fields: vec![Field::required("number", SchemaType::I8)],
                    },
                )],
            },
        )]),
        source_invalid_number(
            NumberLiteralErrorReason::OutsideFixedScalarRange(FixedScalar::I8),
            in_literal(literal, "128", 1),
        ),
        mon_numeric_error(
            literal,
            "128",
            1,
            MonErrorCode::NumericRange,
            vec![
                PathSegment::Field("outer".into()),
                PathSegment::Field("small".into()),
                PathSegment::Field("number".into()),
            ],
        ),
    )
}

fn nested_record_type(depth: usize) -> SchemaType {
    if depth == 0 {
        return SchemaType::I32;
    }

    SchemaType::Record {
        fields: vec![Field::required("next", nested_record_type(depth - 1))],
    }
}

fn nested_record_literal(depth: usize, after_equal: &str, number: &str) -> String {
    let mut literal = number.to_owned();
    for _ in 0..depth {
        literal = format!("(next ={after_equal}{literal})");
    }
    literal
}

fn nested_record_value(depth: usize, number: i32) -> Value {
    if depth == 0 {
        return Value::I32(number);
    }

    Value::Record(vec![(
        "next".into(),
        nested_record_value(depth - 1, number),
    )])
}
