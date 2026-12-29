use super::*;
use crate::compiler_frontend::declaration_syntax::signature_members::SignatureDefaultTokens;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;

#[test]
fn callable_default_rejects_adjacent_members_and_non_continuations_before_retention() {
    for (source, found) in [
        (
            "f #{first I32 = 1\n second I32 = f()\n -> I32: return first}\n",
            "second",
        ),
        (
            "f #{first I32 = cast \"4\" catch |err| {\n then 4\n }\n second I32 = f()\n -> I32: return first}\n",
            "second",
        ),
        (
            "f {first I32 = cast \"4\" catch |err| {\n then 4\n }\n second I32 = 9\n -> I32: return first}\n",
            "second",
        ),
        (
            "f #{first String = cast 1 catch {\n then @note.txt\n }\n second I32 = f()\n -> String: return first}\n",
            "second",
        ),
        (
            "f {first String = cast 1 catch {\n then @note.txt\n }\n second I32 = 4\n -> String: return first}\n",
            "second",
        ),
        (
            "f {first I32 = 1\n nested {:}\n -> I32: return first}\n",
            "nested",
        ),
        ("f {first I32 = 1; -> I32: return first}\n", ";"),
    ] {
        let outcome =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        let errors =
            expect_header_error(outcome, "expected a missing comma at the default boundary");
        let report = errors
            .diagnostics
            .views()
            .find(|diagnostic| diagnostic.descriptor().code == "MOTH-SYNTAX-0001")
            .expect("expected the head boundary diagnostic");
        assert_eq!(
            diagnostic_primary_span(report),
            Some(source_span_for(source, found, 0)),
            "{source}"
        );
    }
}

#[test]
fn callable_default_retains_every_binary_operator_across_head_whitespace() {
    for (spelling, expected) in [
        ("+", &[TokenTag::ADD][..]),
        ("-", &[TokenTag::SUBTRACT]),
        ("*", &[TokenTag::MULTIPLY]),
        ("/", &[TokenTag::DIVIDE]),
        ("//", &[TokenTag::INT_DIVIDE]),
        ("^", &[TokenTag::EXPONENT]),
        ("%", &[TokenTag::MODULUS]),
        ("<", &[TokenTag::LESS_THAN]),
        ("<=", &[TokenTag::LESS_THAN_OR_EQUAL]),
        (">", &[TokenTag::GREATER_THAN]),
        (">=", &[TokenTag::GREATER_THAN_OR_EQUAL]),
        ("is", &[TokenTag::IS]),
        ("is not", &[TokenTag::IS, TokenTag::NOT]),
        ("and", &[TokenTag::AND]),
        ("or", &[TokenTag::OR]),
        ("to", &[TokenTag::EXCLUSIVE_RANGE]),
    ] {
        for gap in [" ", "\n    "] {
            let source = format!("f {{first I32 = 2 {spelling}{gap}3, second I32 = 4:}}\n");
            let (headers, _) = parse_single_file_headers_with_table(&source);
            let signature = first_function_signature(&headers);
            let parameter = &signature.parameters[0];
            assert_eq!(
                matches!(parameter.default, Some(SignatureDefaultTokens::Sequence(_))),
                gap.contains('\n'),
                "{source}"
            );
            let mut tokens = default_tokens(&headers, parameter);
            let tags: Vec<_> = std::iter::from_fn(|| tokens.advance())
                .map(|token| token.tag())
                .collect();
            let mut complete = vec![TokenTag::NUMERIC_LITERAL];
            complete.extend_from_slice(expected);
            complete.push(TokenTag::NUMERIC_LITERAL);
            assert_eq!(tags, complete, "{source}");
            assert_eq!(signature.parameters.len(), 2, "{source}");
        }
    }
}

#[test]
fn missing_default_value_after_assign_points_at_member_boundary() {
    // An authored `=` for an ordinary parameter or struct field must be followed by a
    // default expression. Each case below reaches a distinct member/EOF boundary before
    // any expression token begins, so the shared member-default owner reports
    // `MissingDefaultValue` (MOTH-RULE-0028) pointing at that boundary, not a generic
    // unexpected-token or end-of-file failure.
    let cases: &[(&str, Option<(&str, usize)>)] = &[
        // function parameter ending at the return arrow
        ("label {prefix String = -> String:\n}\n", Some(("->", 0))),
        // A tight head delimiter after a scalar default is not an attached value.
        ("f {x I32 =-> I32: }\n", Some(("->", 0))),
        ("f {x I32 =: }\n", Some((":", 0))),
        ("f {x I32 =-- comment\n: }\n", Some((":", 0))),
        // struct field ending at a comma
        ("Options = (\n    width I32 =,\n)\n", Some((",", 0))),
        // custom field ending at the closing parenthesis
        ("Options = (\n    width I32 =)\n", Some((")", 0))),
        // a newline does not end the head; the colon owns the missing value
        ("label {prefix String =\n: }\n", Some((":", 0))),
        // braced head without a body after the authored `=`
        ("label {prefix String =}\n", Some(("}", 0))),
        // end of file immediately after the authored `=`
        ("label {prefix String =", None),
    ];

    for (source, boundary) in cases {
        let result =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        let errors =
            expect_header_error(result, "an authored `=` with no value should be rejected");
        let diagnostic = errors
            .diagnostics
            .views()
            .find(|diagnostic| {
                diagnostic
                    .family_view::<names_declarations::InvalidSignatureMemberView>()
                    .is_some_and(|facts| {
                        facts.reason == InvalidSignatureMemberReason::MissingDefaultValue
                    })
            })
            .expect("expected a MissingDefaultValue signature-member diagnostic");
        assert_eq!(
            diagnostic.descriptor().code,
            "MOTH-RULE-0028",
            "MissingDefaultValue must keep the stable signature-member code"
        );
        let expected_span = boundary.map_or_else(
            || {
                // The final empty match is the exact zero-width span at EOF.
                source_span_for(source, "", source.len())
            },
            |(needle, occurrence)| source_span_for(source, needle, occurrence),
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(expected_span),
            "MissingDefaultValue should point at the authored boundary for: {source}",
        );
    }
}

#[test]
fn special_member_default_reasons_win_over_missing_default_value() {
    let trait_requirement = parse_single_file_headers_with_entry(
        "BAD = {\n    wrong {This, value I32 =}\n}\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let trait_errors = expect_header_error(
        trait_requirement,
        "trait requirement defaults must be rejected",
    );
    assert!(trait_errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidSignatureMemberView>()
            .is_some_and(|facts| {
                facts.reason == InvalidSignatureMemberReason::TraitRequirementDefaultValue
            })
    }));

    let choice = parse_single_file_headers_with_entry(
        "Response = (: Err = (message String =), Success)\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let choice_errors = expect_header_error(choice, "missing payload default must be rejected");
    assert!(choice_errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidSignatureMemberView>()
            .is_some_and(|facts| facts.reason == InvalidSignatureMemberReason::MissingDefaultValue)
    }));
}

#[test]
fn authored_default_expression_survives_newline_and_multiline_continuation() {
    // A newline before the return arrow must not discard the default, and a newline
    // after an operator must not cut off its right operand.
    let (single_line_then_newline, _string_table) =
        parse_single_file_headers_with_table("label {prefix String = \"a\"\n  -> String:\n}\n");
    let signature = first_function_signature(&single_line_then_newline);
    assert!(matches!(
        signature.parameters[0].default,
        Some(SignatureDefaultTokens::Range(_))
    ));
    assert!(
        signature.parameters.iter().any(|parameter| {
            let mut cursor = default_tokens(&single_line_then_newline, parameter);
            while let Some(token) = cursor.advance() {
                if token.tag() == TokenTag::STRING_SLICE_LITERAL {
                    return true;
                }
                if token.is_eof() {
                    break;
                }
            }
            false
        }),
        "a default that begins before a newline should be captured"
    );

    let (multiline, _string_table) = parse_single_file_headers_with_table(
        "label {prefix String = \"a\" +\n    \"b\"  -> String:\n}\n",
    );
    let multiline_signature = first_function_signature(&multiline);
    assert!(
        multiline_signature.parameters.iter().any(|parameter| {
            let mut cursor = default_tokens(&multiline, parameter);
            let mut literal_count = 0;
            while let Some(token) = cursor.advance() {
                if token.tag() == TokenTag::STRING_SLICE_LITERAL {
                    literal_count += 1;
                }
                if token.is_eof() {
                    break;
                }
            }
            literal_count == 2
        }),
        "an operator-continued default should retain both string literals"
    );
}

#[test]
fn callable_default_preserves_body_newlines_inside_braces() {
    let source =
        "f {first I32 = (cast \"4\") catch |err| {\n    n = 4\n    then n\n}, later I32: }";
    let (headers, _) = parse_single_file_headers_with_table(source);
    let signature = first_function_signature(&headers);
    let mut tokens = default_tokens(&headers, &signature.parameters[0]);
    let tags: Vec<_> = std::iter::from_fn(|| tokens.advance())
        .map(|token| token.tag())
        .collect();
    let body_start = tags
        .iter()
        .position(|tag| *tag == TokenTag::OPEN_CURLY)
        .expect("the default should retain its catch body");
    assert_eq!(
        &tags[body_start..],
        &[
            TokenTag::OPEN_CURLY,
            TokenTag::NEWLINE,
            TokenTag::SYMBOL,
            TokenTag::ASSIGN,
            TokenTag::NUMERIC_LITERAL,
            TokenTag::NEWLINE,
            TokenTag::THEN,
            TokenTag::SYMBOL,
            TokenTag::NEWLINE,
            TokenTag::CLOSE_CURLY,
        ],
    );
    assert_eq!(signature.parameters.len(), 2);
}

#[test]
fn function_signature_retains_default_inventory_for_zero_default_walks() {
    let (headers, _) = parse_single_file_headers_with_table(
        "warmup #{-> I32: return 0}\n\
         take {x I32, y I32 -> I32: return x + y}\n\
         with_default {n I32 = 1 -> I32: return n}\n\
         multiline {n I32 = if true\n    then 1\n    else 2 -> I32: return n}\n\
         callback_default {apply {x I32 = 1 -> I32} -> I32: return apply()}\n\
         after_defaults {x I32 -> I32: return x}\n",
    );
    let signatures: Vec<_> = headers
        .headers
        .iter()
        .filter_map(|header| match &header.kind {
            HeaderKind::Function { signature, .. } => Some(signature),
            _ => None,
        })
        .collect();
    assert_eq!(signatures.len(), 6);
    assert!(!signatures[0].has_defaults, "no parameters");
    assert_eq!(signatures[1].parameters.len(), 2);
    assert!(!signatures[1].has_defaults, "parameters without defaults");
    assert_eq!(signatures[2].parameters.len(), 1);
    assert!(signatures[2].has_defaults, "contiguous default");
    assert!(signatures[3].has_defaults, "multiline default");
    assert!(signatures[4].has_defaults, "nested-callback-only default");
    assert!(
        !signatures[5].has_defaults,
        "following declaration without defaults must reset has_defaults"
    );
}
