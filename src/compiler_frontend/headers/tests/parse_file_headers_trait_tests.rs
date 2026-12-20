use super::*;
use crate::compiler_frontend::declaration_syntax::signature_members::SignatureMemberKind;

#[test]
fn trait_declaration_headers_parse_requirement_shells() {
    let (headers, string_table) = parse_single_file_headers_with_table(
        "DISPLAYABLE must:\n\
             display {This -> String}\n\
             reset {~This}\n\
             copy_value {This, other This -> This}\n\
         ;\n",
    );

    let trait_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Trait { .. }))
        .expect("expected trait header");

    let HeaderKind::Trait { declaration } = &trait_header.kind else {
        panic!("expected trait header kind");
    };

    assert_eq!(string_table.resolve(declaration.name), "DISPLAYABLE");
    assert_eq!(declaration.requirements.len(), 3);
    assert_eq!(
        declaration.requirements[0].signature.parameters[0].value_mode,
        ValueMode::ImmutableOwned
    );
    assert_eq!(
        declaration.requirements[1].signature.parameters[0].value_mode,
        ValueMode::MutableOwned
    );

    let copy_requirement = &declaration.requirements[2];
    assert!(matches!(
        copy_requirement.signature.parameters[1].kind,
        SignatureMemberKind::DeclaredType(ParsedTypeRef::This { .. })
    ));
    assert!(matches!(
        copy_requirement.signature.ordinary_return_slots()[0].value,
        FunctionReturnSyntax {
            type_annotation: ParsedTypeRef::This { .. },
            ..
        }
    ));
}

#[test]
fn empty_marker_trait_declaration_is_a_valid_header() {
    let headers = parse_single_file_headers("MARKER must:\n;\n");

    let trait_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Trait { .. }))
        .expect("expected trait header");

    let HeaderKind::Trait { declaration } = &trait_header.kind else {
        panic!("expected trait header kind");
    };

    assert!(
        declaration.requirements.is_empty(),
        "marker traits should parse with no requirement shells"
    );
}

#[test]
fn trait_conformance_headers_parse_single_and_continued_trait_lists() {
    let (headers, string_table) =
        parse_single_file_headers_with_table("Card must DISPLAYABLE,\n    SERIALIZABLE\n");

    let conformance_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::TraitConformance { .. }))
        .expect("expected trait conformance header");

    let HeaderKind::TraitConformance { conformance } = &conformance_header.kind else {
        panic!("expected trait conformance header kind");
    };

    let trait_names = conformance
        .traits
        .iter()
        .map(|trait_ref| string_table.resolve(trait_ref.name).to_owned())
        .collect::<Vec<_>>();

    assert_eq!(string_table.resolve(conformance.target.name), "Card");
    assert_eq!(trait_names, vec!["DISPLAYABLE", "SERIALIZABLE"]);
}

#[test]
fn builtin_type_conformance_headers_parse_as_trait_conformances() {
    let (headers, string_table) = parse_single_file_headers_with_table("I32 must DISPLAYABLE\n");

    let conformance_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::TraitConformance { .. }))
        .expect("expected builtin trait conformance header");

    let HeaderKind::TraitConformance { conformance } = &conformance_header.kind else {
        panic!("expected trait conformance header kind");
    };

    assert_eq!(string_table.resolve(conformance.target.name), "I32");
    assert_eq!(
        string_table.resolve(conformance.traits[0].name),
        "DISPLAYABLE"
    );
}

#[test]
fn uint_conformance_header_parses_as_builtin_trait_conformance() {
    let (headers, string_table) = parse_single_file_headers_with_table("U32 must DISPLAYABLE\n");

    let conformance_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::TraitConformance { .. }))
        .expect("expected builtin trait conformance header");

    let HeaderKind::TraitConformance { conformance } = &conformance_header.kind else {
        panic!("expected trait conformance header kind");
    };

    assert_eq!(string_table.resolve(conformance.target.name), "U32");
    assert_eq!(
        string_table.resolve(conformance.traits[0].name),
        "DISPLAYABLE"
    );
}

#[test]
fn trait_requirement_rejects_lowercase_this_receiver() {
    let result = parse_single_file_headers_with_entry(
        "BAD must:\n    wrong {this}\n;\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let errors = expect_header_error(result, "lowercase this should be rejected");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidSignatureMemberView>()
            .is_some_and(|facts| facts.reason == InvalidSignatureMemberReason::ThisNotAllowed)
    }));
}

#[test]
fn trait_receiver_requires_a_head_boundary() {
    let source = "BAD must:\n    wrong {This I32}\n;\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "a receiver cannot run into a parameter type",
    );
    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic.reason_key() == Some("invalid_signature_member.expected_head_member_boundary")
            && diagnostic_primary_span(diagnostic) == Some(source_span_for(source, "I32", 0))
    }));
}

#[test]
fn trait_requirement_rejects_missing_this_receiver() {
    let result = parse_single_file_headers_with_entry(
        "BAD must:\n    wrong {value I32}\n;\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let errors = expect_header_error(result, "trait requirements should start with This");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidSignatureMemberView>()
            .is_some_and(|facts| {
                facts.reason == InvalidSignatureMemberReason::TraitReceiverMustBeThis
            })
    }));
}

#[test]
fn trait_requirement_rejects_mutable_this_after_receiver() {
    let result = parse_single_file_headers_with_entry(
        "BAD must:\n    wrong {This, ~This}\n;\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let errors = expect_header_error(result, "mutable This is receiver-only");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidSignatureMemberView>()
            .is_some_and(|facts| {
                facts.reason == InvalidSignatureMemberReason::TraitMutableThisOnlyFirstParameter
            })
    }));
}

#[test]
fn trait_requirement_rejects_composed_this_type_forms() {
    let result = parse_single_file_headers_with_entry(
        "BAD must:\n    wrong {This, values [This]}\n;\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let errors = expect_header_error(result, "composed This forms are deferred");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidTypeAnnotationView>()
            .is_some()
            && diagnostic.reason_key() == Some("invalid_type_annotation.trait_this_must_be_direct")
    }));
}

#[test]
fn trait_requirement_rejects_method_bodies_and_reversed_mutability() {
    let method_body_result = parse_single_file_headers_with_entry(
        "BAD must:\n    wrong {This:\n        return \"bad\"\n    }\n;\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let method_body_errors = expect_header_error(
        method_body_result,
        "trait requirements cannot have method bodies",
    );

    assert!(method_body_errors.diagnostics.views().any(|diagnostic| {
        diagnostic_has_family::<token_lexical::UnexpectedTokenInDeclarationView>(&diagnostic)
    }));

    let reversed_mutability_result = parse_single_file_headers_with_entry(
        "BAD must:\n    wrong {This ~}\n;\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let reversed_mutability_errors = expect_header_error(
        reversed_mutability_result,
        "trait receiver mutability must be written as ~This",
    );

    assert!(
        reversed_mutability_errors
            .diagnostics
            .views()
            .any(|diagnostic| {
                diagnostic_has_family::<token_lexical::ExpectedTokenView>(&diagnostic)
            })
    );
}

#[test]
fn trait_conformance_rejects_missing_trait_name() {
    let result =
        parse_single_file_headers_with_entry("Card must\n", "src/@entry.moth", "src/@entry.moth");
    let errors = expect_header_error(result, "conformance declarations require a trait name");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidDeclarationView>()
            .is_some()
            && diagnostic.reason_key()
                == Some("invalid_declaration.trait_conformance_missing_trait")
    }));
}

#[test]
fn trait_declaration_and_reference_names_must_be_all_caps() {
    let declaration_result = parse_single_file_headers_with_entry(
        "Displayable must:\n;\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let declaration_errors = expect_header_error(
        declaration_result,
        "trait declarations should require all-caps names",
    );

    assert!(declaration_errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidDeclarationView>()
            .is_some()
            && diagnostic.reason_key() == Some("invalid_declaration.invalid_trait_name")
    }));

    let conformance_result = parse_single_file_headers_with_entry(
        "Card must Displayable\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let conformance_errors = expect_header_error(
        conformance_result,
        "trait references should require all-caps names",
    );

    assert!(conformance_errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidDeclarationView>()
            .is_some()
            && diagnostic.reason_key() == Some("invalid_declaration.invalid_trait_name")
    }));
}

#[test]
fn trait_incompatibility_headers_parse_single_and_continued_trait_lists() {
    let (headers, string_table) = parse_single_file_headers_with_table("A must not B,\n    C\n");

    let incompatibility_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::TraitIncompatibility { .. }))
        .expect("expected trait incompatibility header");

    let HeaderKind::TraitIncompatibility { incompatibility } = &incompatibility_header.kind else {
        panic!("expected trait incompatibility header kind");
    };

    let trait_names = incompatibility
        .incompatible_traits
        .iter()
        .map(|trait_ref| string_table.resolve(trait_ref.name).to_owned())
        .collect::<Vec<_>>();

    assert_eq!(string_table.resolve(incompatibility.subject.name), "A");
    assert_eq!(trait_names, vec!["B", "C"]);
}

#[test]
fn trait_incompatibility_reuses_subject_trait_name_without_duplicate_error() {
    let headers = parse_single_file_headers(
        "A must:\n\
         ;
\
         A must not B\n",
    );

    let trait_headers = headers
        .headers
        .iter()
        .filter(|header| matches!(header.kind, HeaderKind::Trait { .. }))
        .count();
    let incompatibility_headers = headers
        .headers
        .iter()
        .filter(|header| matches!(header.kind, HeaderKind::TraitIncompatibility { .. }))
        .count();

    assert_eq!(trait_headers, 1, "subject trait should parse once");
    assert_eq!(
        incompatibility_headers, 1,
        "incompatibility declaration should parse without duplicate-name error"
    );
}

#[test]
fn trait_incompatibility_rejects_missing_trait_name() {
    let result =
        parse_single_file_headers_with_entry("A must not\n", "src/@entry.moth", "src/@entry.moth");
    let errors = expect_header_error(
        result,
        "incompatibility declarations require at least one trait name",
    );

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidDeclarationView>()
            .is_some()
            && diagnostic.reason_key()
                == Some("invalid_declaration.trait_incompatibility_missing_trait")
    }));
}

#[test]
fn trait_incompatibility_rejects_trailing_comma() {
    let result = parse_single_file_headers_with_entry(
        "A must not B,\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let errors = expect_header_error(result, "trailing incompatibility commas should be rejected");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic_has_family::<token_lexical::UnexpectedTrailingCommaView>(&diagnostic)
    }));
}

#[test]
fn trait_incompatibility_rejects_semicolon_terminator() {
    let result = parse_single_file_headers_with_entry(
        "A must not B;\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let errors = expect_header_error(
        result,
        "incompatibility declarations should be newline terminated",
    );

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidDeclarationView>()
            .is_some()
            && diagnostic.reason_key()
                == Some("invalid_declaration.trait_incompatibility_semicolon")
    }));
}

#[test]
fn trait_incompatibility_subject_and_reference_names_must_be_all_caps() {
    let declaration_result = parse_single_file_headers_with_entry(
        "Displayable must not Other\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let declaration_errors = expect_header_error(
        declaration_result,
        "incompatibility subjects should require all-caps names",
    );

    assert!(declaration_errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidDeclarationView>()
            .is_some()
            && diagnostic.reason_key() == Some("invalid_declaration.invalid_trait_name")
    }));

    let reference_result = parse_single_file_headers_with_entry(
        "DISPLAYABLE must not Other\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let reference_errors = expect_header_error(
        reference_result,
        "incompatibility trait references should require all-caps names",
    );

    assert!(reference_errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidDeclarationView>()
            .is_some()
            && diagnostic.reason_key() == Some("invalid_declaration.invalid_trait_name")
    }));
}

#[test]
fn trait_this_outside_trait_declaration_is_targeted() {
    let result = parse_single_file_headers_with_entry(
        "value This = 1\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let errors = expect_header_error(result, "This outside trait declarations should be rejected");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<generics_traits_api::InvalidThisUsageView>()
            .is_some()
            && diagnostic.reason_key() == Some("invalid_this_usage.outside_trait_declaration")
    }));
}

/// Retained Alpha trait shells accept inline or standalone semicolon closers.
///
/// WHAT: inline and empty multiline marker traits stay legal.
/// WHY: the trait shell consumes its own declaration `;`, so AST never sees a misplaced closer.
#[test]
fn trait_scope_layout_accepts_inline_and_multiline_closers() {
    let cases = [
        ("inline empty marker trait", "MARKER must:;\n"),
        (
            "inline trait requirement",
            "MARKER must: name {This -> String};\n",
        ),
        ("multiline empty marker trait", "MARKER must:\n;\n"),
    ];

    for (case, source) in cases {
        let outcome =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        expect_header_success(outcome, case);
    }
}

#[test]
fn multiline_trait_closer_after_a_requirement_reports_the_closer_and_must_colon() {
    let source = "MARKER must:\n    name {This -> String};\n";
    let outcome =
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");

    assert_scope_layout_diagnostic(
        outcome,
        "multiline trait closer after code",
        "invalid_scope_layout.multiline_closer_after_code",
        source_span_for(source, ";", 0),
        &[(
            ExpectedScopeLayoutLabel::OpenerStartsHere,
            source_span_for(source, ":", 0),
        )],
    );
}

#[test]
fn trait_closer_trailing_code_reports_the_first_trailing_token() {
    for (source, trailing) in [
        ("MARKER must:\n; io.line(\"x\")\n", "io"),
        ("MARKER must:\n;}\n", "}"),
    ] {
        let outcome =
            parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth");

        assert_scope_layout_diagnostic(
            outcome,
            "trait closer trailing code",
            "invalid_scope_layout.content_after_closer",
            source_span_for(source, trailing, 0),
            &[(
                ExpectedScopeLayoutLabel::EarlierCloser,
                source_span_for(source, ";", 0),
            )],
        );
    }
}
