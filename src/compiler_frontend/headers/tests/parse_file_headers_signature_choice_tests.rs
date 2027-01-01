use super::*;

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
    for source in [
        "f{x I32  I32:\n}\n",
        "f {x I32 String:}\n",
        "Label as [Char]\nf {x I32 Label:}\n",
        "Label as [Char]\nf {x I32 Label\n:}\n",
        "Label as [Char]\nf {x I32 Label -- result\n:}\n",
    ] {
        let result =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        let errors = expect_header_error(result, "expected missing return arrow");
        assert!(
            errors.diagnostics.views().any(|diagnostic| {
                diagnostic.reason_key() == Some("invalid_function_signature.missing_arrow_or_colon")
                    && (!source.contains("Label")
                        || diagnostic_primary_span(diagnostic)
                            == Some(source_span_for(source, "Label", 1)))
            }),
            "{source}"
        );
    }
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
    let source = "DISPLAYABLE = {\n    display {This -> :}\n}\n";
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
        Some(source_span_for(source, ":", 0)),
        "missing return type should point at the authored boundary after `->`",
    );
}

#[test]
fn trait_requirement_reports_missing_return_type_after_arrow_before_closer() {
    // A newline inside the head is whitespace; the closer is the missing type boundary.
    // The requirement-specific reason is used so the guidance never suggests the function
    // body `:` terminator.
    let source = "DISPLAYABLE = {\n    display {This ->\n    }\n}\n";
    let result = parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "a trait requirement arrow followed by a closer must fail"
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
        Some(source_span_for(source, "}", 0)),
        "missing return type should point at the authored closing brace",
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
fn same_name_methods_and_a_function_keep_separate_declarations() {
    let source = "Left = (value I32)\nRight = (value I32)\n\
                  read {this Left -> I32: return this.value}\n\
                  read { -> I32: return 0}\n\
                  read {this Right -> I32: return this.value}\n";
    let headers = parse_single_file_headers(source);
    let symbols = &headers.module_symbols;
    let functions = headers
        .headers
        .iter()
        .filter(|header| matches!(header.kind, HeaderKind::Function { .. }))
        .collect::<Vec<_>>();
    assert_eq!(functions.len(), 3);

    for (occurrence, header) in functions.iter().enumerate() {
        let name_span = source_span_for(source, "read", occurrence);
        assert_eq!(header.name_span, Some(name_span));
        // A shared path would leave only the last declaration's span.
        assert_eq!(
            symbols
                .declaration_spans_by_symbol_path
                .get(&header.declaration_path),
            Some(&name_span)
        );
        assert_eq!(
            symbols
                .receiver_method_paths
                .contains(&header.declaration_path),
            occurrence != 1,
            "only the function without a receiver is an ordinary declaration"
        );
    }
}

#[test]
fn a_method_between_duplicate_functions_does_not_hide_the_collision() {
    let source = "Left = (value I32)\n\
                  read { -> I32: return 0}\n\
                  read {this Left -> I32: return this.value}\n\
                  read { -> I32: return 1}\n";
    let result = parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
    let errors = expect_header_error(result, "two functions cannot share a name");
    let diagnostic =
        find_diagnostic_family::<names_declarations::DuplicateDeclarationView>(&errors.diagnostics)
            .expect("expected duplicate declaration diagnostic");
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "read", 2))
    );
    assert_eq!(
        diagnostic_previous_declaration_span(diagnostic),
        Some(source_span_for(source, "read", 0))
    );
}

#[test]
fn empty_wrong_case_shell_keeps_type_name_span() {
    let source = "marker = ()\n";
    let result = parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
    let errors = expect_header_error(result, "wrong-case type must fail");
    let diagnostic = errors
        .diagnostics
        .views()
        .find(|diagnostic| {
            diagnostic
                .family_view::<names_declarations::IdentifierNamingConventionView>()
                .is_some()
        })
        .expect("naming diagnostic");
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "marker", 0))
    );
}

#[test]
fn duplicate_header_detection_ignores_qualified_match_arms() {
    let source = "Status = (: Ready, Busy)\nif status {\n    case Status::Ready: update()\n    case Status::Busy: report()\n}\nnext {:}\n";
    let (headers, strings) = parse_single_file_headers_with_table(source);
    assert_eq!(
        declared_header_names(&headers, &strings),
        ["Status", "next"]
    );
}

#[test]
fn choice_headers_parse_unit_variants_in_declaration_order() {
    let (headers, string_table) =
        parse_single_file_headers_with_table("Status = (: Ready,\nBusy,\nIdle,\n)\n");
    let choice_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Custom { ref members, .. } if !members.variants.is_empty()))
        .expect("expected choice header");

    let HeaderKind::Custom { members, .. } = &choice_header.kind else {
        panic!("expected custom metadata");
    };
    let variants = &members.variants;

    assert_eq!(variants.len(), 3, "expected three parsed variants");
    assert_eq!(string_table.resolve(variants[0].id), "Ready");
    assert_eq!(string_table.resolve(variants[1].id), "Busy");
    assert_eq!(string_table.resolve(variants[2].id), "Idle");
}

#[test]
fn choice_headers_reject_duplicate_variants() {
    let result = parse_single_file_headers_with_entry(
        "Status = (: Ready, Ready)\n",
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
fn choice_headers_reject_empty_payloads() {
    let result = parse_single_file_headers_with_entry(
        "Status = (: Ready = ())\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let errors = expect_header_error(result, "empty payload must be rejected");
    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<choices_control_flow::InvalidChoiceVariantView>()
            .is_some()
    }));
}

#[test]
fn choice_headers_accept_record_payload_variants() {
    let (headers, string_table) = parse_single_file_headers_with_table(
        "Status = (: Pending = (\n    retry_count I32,\n)\n)\n",
    );

    let choice_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Custom { ref members, .. } if !members.variants.is_empty()))
        .expect("expected choice header");

    let HeaderKind::Custom { members, .. } = &choice_header.kind else {
        panic!("expected custom metadata");
    };
    let variants = &members.variants;

    assert_eq!(variants.len(), 1, "expected one parsed variant");
    assert_eq!(
        string_table.resolve(variants[0].id),
        "Pending",
        "expected Pending variant"
    );
    let fields = &variants[0].fields;
    assert_eq!(fields.len(), 1, "expected one payload field");
    assert_ne!(
        fields[0].id,
        PathId::ROOT,
        "expected payload field to have a non-root path"
    );
}

#[test]
fn header_parsing_rejects_invalid_names_in_each_declaration_category() {
    for (source, name) in [
        ("SITE_TITLE #= \"Moth\"\n", "SITE_TITLE"),
        ("Status_type = (: Ready)\n", "Status_type"),
        ("Status = (: bad_variant)\n", "bad_variant"),
        ("Status = (Wrong I32: Ready)\n", "Wrong"),
        ("Wrong {:}\n", "Wrong"),
        ("run {Wrong I32:}\n", "Wrong"),
        ("DISPLAY = {Wrong {This}}\n", "Wrong"),
        ("Display = { text String }\n", "Display"),
        ("wrong = {}\n", "wrong"),
        ("wrong as I32\n", "wrong"),
        ("_TITLE #= \"Moth\"\n", "_TITLE"),
        ("_Status = (: Ready)\n", "_Status"),
        ("Status = (: _Ready)\n", "_Ready"),
        (
            "Status = (private_field I32: Ready = (__count I32))\n",
            "__count",
        ),
        ("Status = (settings = (_Count I32))\n", "_Count"),
        ("_run {:}\n", "_run"),
        ("run {action {_value I32}:}\n", "_value"),
        ("DISPLAY = {_show {This}}\n", "_show"),
        ("DISPLAY = {_text String}\n", "_text"),
        ("_DISPLAY = { text String }\n", "_DISPLAY"),
        ("_Item = {}\n", "_Item"),
        ("_Count as I32\n", "_Count"),
    ] {
        let result =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        let errors = expect_header_error(result, "invalid declaration name must fail");
        let diagnostic = errors
            .diagnostics
            .views()
            .find(|diagnostic| {
                diagnostic
                    .family_view::<names_declarations::IdentifierNamingConventionView>()
                    .is_some()
            })
            .expect("naming diagnostic");
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, name, 0)),
            "{source}"
        );
    }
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
fn parameterised_type_aliases_are_rejected_during_header_parsing() {
    let source = "Response of Item as ResultShape of Item, Error\n";
    let result = parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");

    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "generic type aliases should fail during header parsing"
    );
    let errors = expect_header_error(result, "expected parse errors");

    let diagnostic = errors.diagnostics.first().expect("syntax diagnostic");
    assert!(diagnostic_has_family::<token_lexical::UnexpectedTokenView>(
        &diagnostic
    ));
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "as", 0))
    );
}

/// The enclosing parentheses allow inline and multiline variants.
#[test]
fn choice_scope_layout_accepts_inline_and_standalone_closers() {
    let cases = [
        ("inline choice", "Status = (: Ready, Waiting)\n"),
        (
            "standalone closer",
            "Status = (:\n    Ready,\n    Waiting\n)\n",
        ),
    ];

    for (case, source) in cases {
        let outcome =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        expect_header_success(outcome, case);
    }
}

#[test]
fn multiline_choice_closer_after_code_preserves_following_header() {
    let source = "Status = (:\n    Ready,\n    Waiting)\nnext {:}\n";
    let (headers, strings) = parse_single_file_headers_with_table(source);
    assert_eq!(
        declared_header_names(&headers, &strings),
        ["Status", "next"]
    );
}

#[test]
fn choice_closer_trailing_code_reports_the_first_trailing_token() {
    let source = "Status = (: Ready) io.line(\"x\")\n";
    let outcome = parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth");

    assert_scope_layout_diagnostic(
        outcome,
        "choice closer trailing code",
        "invalid_scope_layout.content_after_closer",
        source_span_for(source, "io", 0),
        source_span_for(source, ")", 0),
    );
}

#[test]
fn second_choice_on_a_closer_line_reports_the_first_trailing_token() {
    let source = "A = (: X) B = (: Y)\n";
    let outcome =
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");

    assert_scope_layout_diagnostic(
        outcome,
        "second choice after a closer",
        "invalid_scope_layout.content_after_closer",
        source_span_for(source, "B", 0),
        source_span_for(source, ")", 0),
    );
}
