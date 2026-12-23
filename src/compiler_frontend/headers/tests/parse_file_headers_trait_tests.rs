use super::*;
use crate::compiler_frontend::declaration_syntax::signature_members::SignatureMemberKind;
use crate::compiler_frontend::execution_constraints::{ExecutionConstraint, RequiredConstraints};

#[test]
fn trait_declaration_headers_parse_requirement_shells() {
    let (headers, string_table) = parse_single_file_headers_with_table(
        "DISPLAYABLE = {\n\
             display {This -> String},\n\
             reset {~This},\n\
             copy_value {This, other This -> This}\n\
         }\n",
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
    let headers = parse_single_file_headers("MARKER = {\n}\n");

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
fn trait_constraint_prefix_stays_apart_from_requirement_constraints() {
    use ExecutionConstraint::{NotFail, NotUseFastMath};

    for source in [
        "SAFE = {must NOT_FAIL, must NOT_USE_FAST_MATH, add {must NOT_FAIL, This}, clear {~This}}\n",
        "SAFE = {\n    must NOT_FAIL,\n    must NOT_USE_FAST_MATH,\n\n    add {\n        must NOT_FAIL,\n        This,\n    },\n    clear {~This},\n}\n",
    ] {
        let headers = parse_single_file_headers(source);
        let declaration = headers
            .headers
            .iter()
            .find_map(|header| match &header.kind {
                HeaderKind::Trait { declaration } => Some(declaration),
                _ => None,
            })
            .expect("expected trait header");
        let declared =
            |constraints: &RequiredConstraints| constraints.set().iter().collect::<Vec<_>>();

        assert_eq!(
            declared(&declaration.constraints),
            [NotUseFastMath, NotFail],
            "{source}"
        );
        let [add, clear] = declaration.requirements.as_slice() else {
            panic!("the prefix must leave both requirements: {source}");
        };
        assert_eq!(declared(&add.signature.constraints), [NotFail], "{source}");
        assert!(clear.signature.constraints.is_empty(), "{source}");
    }
}

#[test]
fn trait_constraint_mistakes_name_the_misplaced_constraint() {
    for (source, reason, site, occurrence) in [
        (
            "SAFE = {add {This}, must NOT_FAIL}\n",
            "after_requirement",
            "must NOT_FAIL",
            0,
        ),
        (
            "SAFE = {must NOT_FAIL, add {This}, must NOT_USE_FAST_MATH, clear {~This}}\n",
            "after_requirement",
            "must NOT_USE_FAST_MATH",
            0,
        ),
        (
            "SAFE = {\n    must NOT_FAIL,\n    must NOT_USE_FAST_MATH,\n}\n",
            "trait_without_requirement",
            "must NOT_FAIL",
            0,
        ),
        (
            "SAFE = {\n    must NOT_SUSPEND,\n}\n",
            "trait_without_requirement",
            "must NOT_SUSPEND",
            0,
        ),
        (
            "SAFE = {must NOT_FAIL, must NOT_FAIL, add {This}}\n",
            "duplicate",
            "must NOT_FAIL",
            1,
        ),
        (
            "SAFE = {must NOT_CRASH, add {This}}\n",
            "unknown_constraint",
            "must NOT_CRASH",
            0,
        ),
        ("SAFE = {must, add {This}}\n", "name_expected", "must", 0),
        (
            "SAFE = {add {This}, must NOT_CRASH}\n",
            "unknown_constraint",
            "must NOT_CRASH",
            0,
        ),
    ] {
        let outcome =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        let errors = expect_header_error(outcome, source);
        assert!(
            errors.diagnostics.views().any(|diagnostic| {
                diagnostic.reason_key() == Some(&format!("invalid_constraint_use.{reason}"))
                    && diagnostic_primary_span(diagnostic)
                        == Some(source_span_for(source, site, occurrence))
                    && (reason != "duplicate"
                        || diagnostic_label_span(diagnostic, 0)
                            == Some(source_span_for(source, site, 0)))
            }),
            "{source}"
        );
    }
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
        "BAD = {\n    wrong {this}\n}\n",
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
    let source = "BAD = {\n    wrong {This I32}\n}\n";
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
        "BAD = {\n    wrong {value I32}\n}\n",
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
        "BAD = {\n    wrong {This, ~This}\n}\n",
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
        "BAD = {\n    wrong {This, values [This]}\n}\n",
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
        "BAD = {\n    wrong {This:\n        return \"bad\"\n    }\n}\n",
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
        "BAD = {\n    wrong {This ~}\n}\n",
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
fn trait_declaration_names_must_be_all_caps() {
    let declaration_result = parse_single_file_headers_with_entry(
        "Displayable = {\n}\n",
        "src/@entry.moth",
        "src/@entry.moth",
    );
    let declaration_errors = expect_header_error(
        declaration_result,
        "trait declarations should require all-caps names",
    );

    assert!(declaration_errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::IdentifierNamingConventionView>()
            .is_some()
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
        "A = {\n\
         }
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

#[test]
fn trait_requirements_allow_a_trailing_comma_and_adjacent_closers() {
    for source in [
        "MARKER = {name {This -> String},}\n",
        "MARKER = {\n    name {This -> String}}\n",
    ] {
        let headers = parse_single_file_headers(source);
        assert!(headers.headers.iter().any(|header| matches!(
            &header.kind, HeaderKind::Trait { declaration } if declaration.requirements.len() == 1
        )));
    }
}

#[test]
fn a_newline_does_not_separate_trait_requirements() {
    let source = "DISPLAY = {name {This -> String}\n reset {~This}}\n";
    let outcome =
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
    let errors = expect_header_error(outcome, "missing requirement comma");
    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic.descriptor().code == "MOTH-SYNTAX-0001"
            && diagnostic_primary_span(diagnostic) == Some(source_span_for(source, "reset", 0))
    }));
}

#[test]
fn trait_closer_trailing_code_reports_the_first_trailing_token() {
    let source = "MARKER = {\n} io.line(\"x\")\n";
    let outcome = parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth");
    assert_scope_layout_diagnostic(
        outcome,
        "trait closer trailing code",
        "invalid_scope_layout.content_after_closer",
        source_span_for(source, "io", 0),
        source_span_for(source, "}", 0),
    );
}

#[test]
fn omitting_trait_assignment_leaves_a_callable_not_a_trait() {
    let source = "MARKER {}\n";
    let outcome =
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
    let errors = expect_header_error(outcome, "callable names must use snake case");
    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::IdentifierNamingConventionView>()
            .is_some()
            && diagnostic_primary_span(diagnostic) == Some(source_span_for(source, "MARKER", 0))
    }));
}

#[test]
fn must_requires_a_relation_not_a_trait_body() {
    let source = "MARKER must:;\n";
    let outcome =
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
    let errors = expect_header_error(outcome, "retired trait spelling");
    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic.reason_key() == Some("invalid_declaration.trait_conformance_missing_trait")
            && diagnostic_primary_span(diagnostic) == Some(source_span_for(source, ":", 0))
    }));
}
