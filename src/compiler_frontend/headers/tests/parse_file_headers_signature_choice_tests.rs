use super::*;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::tokenizer::tokens::{TestSourceTokensBuilder, TokenTag};

#[test]
fn braced_signature_after_a_parameter_comma_rejects_parenthesized_parameters() {
    for source in [
        "f {first I32, (x I32) -> I32: return 0}\n",
        "f {first Box of I32, (x I32) -> I32: return 0}\n",
    ] {
        let outcome =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        let errors = expect_header_error(outcome, "parenthesized callable parameter");
        let diagnostic = errors
            .diagnostics
            .views()
            .find(|diagnostic| {
                diagnostic.reason_key() == Some("invalid_signature_member.expected_parameter")
            })
            .expect("expected the callable parameter diagnostic");
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, "(", 0))
        );
    }
}

#[test]
fn function_signature_reports_missing_arrow_before_return_type() {
    let result = parse_single_file_headers_with_entry(
        "f{x I32  I32:\n}\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "missing arrow before return type must fail"
    );
    let errors = expect_header_error(result, "expected parse errors");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<generics_traits_api::InvalidFunctionSignatureView>()
            .is_some()
            && diagnostic.reason_key() == Some("invalid_function_signature.missing_arrow_or_colon")
    }));
}

#[test]
fn function_signature_reports_missing_colon_after_return_list() {
    for source in ["f{ -> I32\n}\n", "f{ -> I32,}\n"] {
        let result =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        let errors = expect_header_error(result, "expected missing body colon");
        assert!(errors.diagnostics.views().any(|diagnostic| {
            diagnostic
                .family_view::<generics_traits_api::InvalidFunctionSignatureView>()
                .is_some()
                && diagnostic.reason_key()
                    == Some("invalid_function_signature.missing_colon_after_returns")
                && diagnostic_primary_span(diagnostic) == Some(source_span_for(source, "}", 0))
        }));
    }
}

#[test]
fn function_signature_reports_missing_return_type_after_arrow_colon() {
    // An authored `->` immediately followed by `:` has no return type. The signature
    // parser owns this boundary and must report `MissingReturnType` at the colon rather
    // than the function name or parameter list.
    let result =
        parse_single_file_headers_with_entry("f{  -> :\n}\n", "src/@entry.moth", "src/@entry.moth");
    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "an arrow immediately followed by ':' must fail"
    );
    let errors = expect_header_error(result, "expected parse errors");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<generics_traits_api::InvalidFunctionSignatureView>()
            .is_some()
            && diagnostic.reason_key() == Some("invalid_function_signature.missing_return_type")
    }));
}

#[test]
fn function_signature_reports_missing_return_type_at_its_closer() {
    let source = "f{ ->\n}\n";
    let result = parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
    let errors = expect_header_error(result, "a closer cannot supply a return type");
    let diagnostic = errors
        .diagnostics
        .views()
        .find(|diagnostic| {
            diagnostic.reason_key() == Some("invalid_function_signature.missing_return_type")
        })
        .expect("expected MissingReturnType");
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "}", 0))
    );
}

#[test]
fn trait_requirement_reports_missing_return_type_after_arrow_colon() {
    // A trait requirement is bodyless, so an authored `->` followed by `:` is a missing
    // return type. The shared boundary predicate routes the trait-requirement parser to
    // `MissingTraitRequirementReturnType`, which never tells a bodyless requirement to add
    // the function-body `:` terminator. The diagnostic points at the first missing-type
    // boundary after the arrow, not at the requirement name or `This` receiver.
    let source = "DISPLAYABLE must:\n    display |This| -> :\n;\n";
    let result = parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "a trait requirement arrow followed by ':' must fail"
    );
    let errors = expect_header_error(result, "expected parse errors");

    let diagnostic = errors
        .diagnostics
        .views()
        .find(|diagnostic| {
            diagnostic
                .family_view::<generics_traits_api::InvalidFunctionSignatureView>()
                .is_some()
                && diagnostic.reason_key()
                    == Some("invalid_function_signature.missing_trait_requirement_return_type")
        })
        .expect("expected MissingTraitRequirementReturnType");

    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, ":", 1)),
        "missing return type should point at the authored boundary after `->`",
    );
}

#[test]
fn trait_requirement_reports_missing_return_type_after_arrow_newline() {
    // A newline after `->` is also a missing-return-type boundary for a trait requirement.
    // The requirement-specific reason is used so the guidance never suggests the function
    // body `:` terminator.
    let source = "DISPLAYABLE must:\n    display |This| ->\n;\n";
    let result = parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "a trait requirement arrow followed by a newline must fail"
    );
    let errors = expect_header_error(result, "expected parse errors");

    let diagnostic = errors
        .diagnostics
        .views()
        .find(|diagnostic| {
            diagnostic
                .family_view::<generics_traits_api::InvalidFunctionSignatureView>()
                .is_some()
                && diagnostic.reason_key()
                    == Some("invalid_function_signature.missing_trait_requirement_return_type")
        })
        .expect("expected MissingTraitRequirementReturnType");
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "\n", 1)),
        "missing return type should point at the authored newline boundary",
    );
}

#[test]
fn duplicate_top_level_function_names_error_during_header_parsing() {
    let result = parse_single_file_headers_with_entry(
        "simple_function {count I32  -> I32:\n\
             return count + 1\n\
         }\n\
         \n\
         simple_function {value I32  -> I32:\n\
             return value + 2\n\
         }\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );

    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "duplicate top-level function names should fail during header parsing"
    );
    let errors = expect_header_error(result, "expected parse errors");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::DuplicateDeclarationView>()
            .is_some()
    }));
}

#[test]
fn duplicate_header_detection_ignores_qualified_match_arms() {
    let mut string_table = StringTable::new();
    let status = string_table.intern("Status");
    let ready = string_table.intern("Ready");
    let write = string_table.intern("write");
    let span = LocalSpan::source_start();

    let mut builder = TestSourceTokensBuilder::new(SourceId::COMPILATION_ROOT);
    builder
        .push_symbol(TokenTag::SYMBOL, status, span)
        .expect("status symbol fixture should build");
    builder
        .push_static(TokenTag::DOUBLE_COLON, span)
        .expect("double-colon fixture token should build");
    builder
        .push_symbol(TokenTag::SYMBOL, ready, span)
        .expect("ready symbol fixture should build");
    builder
        .push_static(TokenTag::FAT_ARROW, span)
        .expect("fat-arrow fixture token should build");
    builder
        .push_symbol(TokenTag::SYMBOL, write, span)
        .expect("write symbol fixture should build");
    builder
        .push_static(TokenTag::EOF, span)
        .expect("EOF fixture token should build");
    let owner = builder
        .finish()
        .expect("canonical source-token fixture should build");
    let range = owner
        .full_range()
        .expect("canonical source-token fixture should expose a full range");
    let mut cursor = AstCursor::from_source_tokens(&owner, range)
        .expect("canonical source-token fixture should expose an AST cursor");
    cursor
        .set_position(1)
        .expect("qualified match-arm cursor position should fit");
    assert_eq!(cursor.current_tag(), TokenTag::DOUBLE_COLON);

    assert!(
        !super::super::super::top_level_classifier::classify_symbol_statement_start_at_source(
            &owner,
            cursor.position(),
        )
        .starts_header_declaration(),
        "qualified match arms in the entry body are not choice declarations"
    );
}

#[test]
fn choice_headers_parse_unit_variants_in_declaration_order() {
    let (headers, string_table) =
        parse_single_file_headers_with_table("Status :: Ready,\nBusy,\nIdle,\n;\n");
    let choice_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Choice { .. }))
        .expect("expected choice header");

    let HeaderKind::Choice { variants, .. } = &choice_header.kind else {
        panic!("expected choice metadata");
    };

    assert_eq!(variants.len(), 3, "expected three parsed variants");
    assert_eq!(string_table.resolve(variants[0].id), "Ready");
    assert_eq!(string_table.resolve(variants[1].id), "Busy");
    assert_eq!(string_table.resolve(variants[2].id), "Idle");
}

#[test]
fn choice_headers_reject_duplicate_variants() {
    let result = parse_single_file_headers_with_entry(
        "Status :: Ready, Ready;\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "duplicate choice variants must fail"
    );
    let errors = expect_header_error(result, "expected parse errors");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::DuplicateDeclarationView>()
            .is_some()
    }));
}

#[test]
fn choice_headers_reject_invalid_payload_forms() {
    // Shorthand payload is invalid by design (not deferred).
    let payload_shorthand_result = parse_single_file_headers_with_entry(
        "Status :: Ready String;\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    assert!(
        matches!(&payload_shorthand_result, HeaderTestOutcome::Diagnostics(_)),
        "shorthand payload variants must be rejected"
    );
    let payload_errors =
        expect_header_error(payload_shorthand_result, "expected payload parse errors");
    assert!(payload_errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<choices_control_flow::InvalidChoiceVariantView>()
            .is_some_and(|_| {
                diagnostic.reason_key()
                    == Some("invalid_choice_variant.payload_shorthand_not_supported")
            })
    }));

    // Constructor-style declarations are invalid by design.
    let payload_paren_result = parse_single_file_headers_with_entry(
        "Status :: Ready(String);\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    assert!(
        matches!(&payload_paren_result, HeaderTestOutcome::Diagnostics(_)),
        "constructor-style payload variants must be rejected"
    );
    let payload_paren_errors = expect_header_error(
        payload_paren_result,
        "expected constructor-style payload parse errors",
    );
    assert!(payload_paren_errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<choices_control_flow::InvalidChoiceVariantView>()
            .is_some()
            && diagnostic.reason_key()
                == Some("invalid_choice_variant.constructor_style_not_supported")
    }));
    // Default values remain deferred.
    let defaults_result = parse_single_file_headers_with_entry(
        "Status :: Ready = true;\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    assert!(
        matches!(&defaults_result, HeaderTestOutcome::Diagnostics(_)),
        "choice variant defaults must fail"
    );
    let default_errors = expect_header_error(defaults_result, "expected default parse errors");
    assert!(default_errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::DeferredFeatureView>()
            .is_some_and(|facts| {
                facts.code == names_declarations::DeferredFeatureCode::ChoiceVariantDefaultValue
            })
    }));
}

#[test]
fn choice_headers_accept_record_payload_variants() {
    let (headers, string_table) =
        parse_single_file_headers_with_table("Status :: Pending |\n    RetryCount I32,\n|\n;\n");

    let choice_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Choice { .. }))
        .expect("expected choice header");

    let HeaderKind::Choice { variants, .. } = &choice_header.kind else {
        panic!("expected choice metadata");
    };

    assert_eq!(variants.len(), 1, "expected one parsed variant");
    assert_eq!(
        string_table.resolve(variants[0].id),
        "Pending",
        "expected Pending variant"
    );
    match &variants[0].payload {
        ChoiceVariantPayloadSyntax::Record { fields } => {
            assert_eq!(fields.len(), 1, "expected one payload field");
            assert_ne!(
                fields[0].id,
                PathId::ROOT,
                "expected RetryCount field to have a non-root path"
            );
        }
        other => panic!("expected Record payload, got {other:?}"),
    }
}

#[test]
fn header_parsing_emits_naming_warnings_for_non_camel_type_like_symbols() {
    let (headers, warnings) = parse_single_file_headers_with_warnings(
        "SITE_TITLE #= \"Moth\"\nStatus_type :: bad_variant;\n",
    );

    assert!(
        headers
            .headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Choice { .. })),
        "fixture should still parse a choice header"
    );
    assert_eq!(
        warnings.len(),
        2,
        "expected warnings for choice name and variant only; uppercase constant should be allowed"
    );
    assert!(warnings.views().all(|warning| {
        warning
            .family_view::<names_declarations::IdentifierNamingConventionView>()
            .is_some()
    }),);
}

#[test]
fn header_parsing_rejects_keyword_shadow_constant_name() {
    let result =
        parse_single_file_headers_with_entry("FALSE #= 1\n", "src/@entry.moth", "src/@entry.moth");
    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "keyword-shadow top-level constants must fail during header parsing"
    );
    let errors = expect_header_error(result, "expected parse errors");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::ReservedNameCollisionView>()
            .is_some_and(|facts| facts.reserved_by == ReservedNameOwner::Keyword)
    }));
}

#[test]
fn trait_declarations_using_must_parse_as_trait_headers() {
    let headers = parse_single_file_headers("DISPLAYABLE must:\n    display |This| -> String\n;\n");

    assert!(
        headers
            .headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Trait { .. })),
        "trait declarations using 'must:' should produce trait headers"
    );
}

#[test]
fn generic_type_aliases_are_rejected_during_header_parsing() {
    let result = parse_single_file_headers_with_entry(
        "Response type T as ResultShape of T, Error\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );

    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "generic type aliases should fail during header parsing"
    );
    let errors = expect_header_error(result, "expected parse errors");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidDeclarationView>()
            .is_some()
            && diagnostic.reason_key()
                == Some("invalid_declaration.parameterized_generic_type_alias")
    }));
}

/// Choice declarations close under the same physical-line contract as functions.
///
/// WHAT: an inline choice and a multiline choice with a standalone closer stay legal.
/// WHY: the choice shell owns its own `;`, so a regression here would never reach AST.
#[test]
fn choice_scope_layout_accepts_inline_and_standalone_closers() {
    let cases = [
        ("inline choice", "Status :: Ready, Waiting;\n"),
        (
            "standalone closer",
            "Status ::\n    Ready,\n    Waiting\n;\n",
        ),
    ];

    for (case, source) in cases {
        let outcome =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        expect_header_success(outcome, case);
    }
}

#[test]
fn multiline_choice_closer_after_code_reports_the_closer_and_double_colon() {
    let source = "Status ::\n    Ready,\n    Waiting;\n";
    let outcome =
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");

    assert_scope_layout_diagnostic(
        outcome,
        "multiline choice closer after code",
        "invalid_scope_layout.multiline_closer_after_code",
        source_span_for(source, ";", 0),
        &[(
            ExpectedScopeLayoutLabel::OpenerStartsHere,
            source_span_for(source, "::", 0),
        )],
    );
}

#[test]
fn choice_closer_trailing_code_reports_the_first_trailing_token() {
    for (source, trailing) in [
        ("Status :: Ready; io.line(\"x\")\n", "io"),
        ("Status :: Ready;}\n", "}"),
    ] {
        let outcome =
            parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth");

        assert_scope_layout_diagnostic(
            outcome,
            "choice closer trailing code",
            "invalid_scope_layout.content_after_closer",
            source_span_for(source, trailing, 0),
            &[(
                ExpectedScopeLayoutLabel::EarlierCloser,
                source_span_for(source, ";", 0),
            )],
        );
    }
}

#[test]
fn second_choice_on_a_closer_line_reports_the_first_trailing_token() {
    let source = "A :: X; B :: Y;\n";
    let outcome =
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");

    assert_scope_layout_diagnostic(
        outcome,
        "second choice after a closer",
        "invalid_scope_layout.content_after_closer",
        source_span_for(source, "B", 0),
        &[(
            ExpectedScopeLayoutLabel::EarlierCloser,
            source_span_for(source, ";", 0),
        )],
    );
}

#[test]
fn stacked_choice_closers_report_the_second_closer() {
    let source = "Status :: Ready;;\n";
    let outcome =
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");

    assert_scope_layout_diagnostic(
        outcome,
        "stacked choice closers",
        "invalid_scope_layout.additional_closer_on_line",
        source_span_for(source, ";", 1),
        &[(
            ExpectedScopeLayoutLabel::EarlierCloser,
            source_span_for(source, ";", 0),
        )],
    );
}
