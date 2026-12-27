use super::*;
use crate::compiler_frontend::declaration_syntax::signature_members::SignatureMemberKind;
use crate::compiler_frontend::execution_constraints::{ExecutionConstraint, RequiredConstraints};
use crate::compiler_frontend::style_directives::PrefixAnnotationKind;
use crate::compiler_frontend::traits::syntax::TraitRequirementSyntaxKind;

#[test]
fn trait_declaration_headers_parse_requirement_shells() {
    let (headers, string_table) = parse_single_file_headers_with_table(
        "DISPLAYABLE = {\n\
             display {This -> String},\n\
             coordinates Pair of String, I32,\n\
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
    let [display, coordinates, reset, copy] = declaration.requirements.as_slice() else {
        panic!("expected all four requirements in source order");
    };
    assert_eq!(string_table.resolve(coordinates.name), "coordinates");
    let TraitRequirementSyntaxKind::Field(ParsedTypeRef::Applied { arguments, .. }) =
        &coordinates.kind
    else {
        panic!("an applied field type must leave the next member to the trait");
    };
    assert_eq!(arguments.len(), 2);
    assert_eq!(
        display.method().expect("display method").parameters[0].value_mode,
        ValueMode::ImmutableOwned
    );
    assert_eq!(
        reset.method().expect("reset method").parameters[0].value_mode,
        ValueMode::MutableOwned
    );

    let copy_signature = copy.method().expect("copy method");
    assert!(matches!(
        copy_signature.parameters[1].kind,
        SignatureMemberKind::DeclaredType(ParsedTypeRef::This { .. })
    ));
    assert!(matches!(
        copy_signature.ordinary_return_slots()[0].value,
        FunctionReturnSyntax {
            type_annotation: ParsedTypeRef::This { .. },
            ..
        }
    ));
}

#[test]
fn empty_trait_declaration_is_rejected_before_casing() {
    for (source, name) in [
        ("MARKER = {}\n", "MARKER"),
        ("Item = {\n    -- no requirements\n}\n", "Item"),
    ] {
        let result =
            parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth");
        let errors = expect_header_error(result, "empty braces do not declare a marker or generic");
        assert!(
            errors.diagnostics.views().any(|diagnostic| {
                diagnostic.reason_key() == Some("invalid_declaration.empty_trait_declaration")
                    && diagnostic_primary_span(diagnostic) == Some(source_span_for(source, name, 0))
            }),
            "{source}"
        );
    }
}

#[test]
fn trait_field_heads_reject_method_only_syntax() {
    for (member, reason, site) in [
        (
            "value String = \"\"",
            "invalid_signature_member.trait_field_default_value",
            "=",
        ),
        (
            "value ~String",
            "invalid_signature_member.trait_field_access_marker",
            "~",
        ),
        (
            "value #String",
            "invalid_signature_member.trait_field_access_marker",
            "#",
        ),
        (
            "value must NOT_FAIL",
            "invalid_constraint_use.trait_field",
            "must NOT_FAIL",
        ),
        (
            "value String must NOT_FAIL",
            "invalid_constraint_use.trait_field",
            "must NOT_FAIL",
        ),
        (
            "value This",
            "invalid_type_annotation.trait_this_in_field",
            "This",
        ),
        (
            "value [String -> [This]]",
            "invalid_type_annotation.trait_this_in_field",
            "This",
        ),
        (
            "value Box of This",
            "invalid_type_annotation.trait_this_in_field",
            "This",
        ),
        (
            "Callback {must NOT_FAIL, value I32}",
            "invalid_signature_member.trait_receiver_must_be_this",
            "value",
        ),
    ] {
        let source = format!("CONTRACT = {{ {member} }}\n");
        let site_occurrence = usize::from(site == "=");
        let result =
            parse_single_file_headers_with_entry(&source, "src/@mod.moth", "src/@entry.moth");
        let errors = expect_header_error(result, member);
        assert!(
            errors.diagnostics.views().any(|diagnostic| {
                diagnostic.reason_key() == Some(reason)
                    && diagnostic_primary_span(diagnostic)
                        == Some(source_span_for(&source, site, site_occurrence))
            }),
            "{member}"
        );
    }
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
        assert_eq!(
            declared(&add.method().expect("add method").constraints),
            [NotFail],
            "{source}"
        );
        assert!(
            clear.method().expect("clear method").constraints.is_empty(),
            "{source}"
        );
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
            "SAFE = {\n    must NOT_SUSPEND,\n    text String,\n}\n",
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
fn retired_trait_relations_report_the_must_token() {
    for (source, reason) in [
        (
            "Card = (text String)\nCard must DISPLAYABLE,\n    SERIALIZABLE\n",
            "invalid_declaration.removed_trait_claim",
        ),
        (
            "U32 must DISPLAYABLE\n",
            "invalid_declaration.removed_trait_claim",
        ),
        (
            "Box of String must DISPLAYABLE\n",
            "invalid_declaration.removed_trait_claim",
        ),
        (
            "READABLE = { text String }\nREADABLE must not WRITABLE\n",
            "invalid_declaration.removed_trait_exclusion",
        ),
        ("Card must:\n", "invalid_declaration.removed_trait_claim"),
        (
            "READABLE must not\n",
            "invalid_declaration.removed_trait_exclusion",
        ),
        (
            "Card must NOT_FAIL\n",
            "invalid_declaration.removed_trait_claim",
        ),
    ] {
        let outcome =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        let errors = expect_header_error(outcome, source);
        let diagnostic = errors
            .diagnostics
            .first()
            .expect("removed syntax diagnostic");
        assert_eq!(diagnostic.reason_key(), Some(reason), "{source}");
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, "must", 0)),
            "{source}"
        );
    }
}

#[test]
fn method_and_entry_statement_not_fail_guarantees_remain_valid() {
    let source = r#"
Card = (text String)

display {
    must NOT_FAIL,
    this Card -> String
:
    return this.text
}

must NOT_FAIL
value = 1
"#;
    let headers = parse_single_file_headers(source);
    let method = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Function { .. }))
        .expect("receiver method header");
    assert_eq!(
        method
            .required_constraints()
            .span(ExecutionConstraint::NotFail),
        Some(source_span_for(source, "must NOT_FAIL", 0))
    );

    let runs = headers
        .headers
        .iter()
        .find_map(|header| match &header.kind {
            HeaderKind::StartFunction { runs } => Some(runs),
            _ => None,
        })
        .expect("entry body header");
    let [run] = runs.as_slice() else {
        panic!("expected one standalone statement constraint run");
    };
    let [annotation] = run.annotations.as_slice() else {
        panic!("expected one constraint on the entry statement");
    };
    assert!(matches!(
        annotation.kind,
        PrefixAnnotationKind::Constraint {
            constraint: ExecutionConstraint::NotFail,
            ..
        }
    ));
    assert_eq!(annotation.span, source_span_for(source, "must NOT_FAIL", 1));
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
fn trait_declaration_names_must_be_all_caps() {
    let declaration_result = parse_single_file_headers_with_entry(
        "Displayable = {\n text String\n}\n",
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
        "ANY = {name String,}\n",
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
    let source = "DISPLAY = {name String\n reset {~This}}\n";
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
    let source = "DISPLAY = {\n    name String,\n} io.line(\"x\")\n";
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
