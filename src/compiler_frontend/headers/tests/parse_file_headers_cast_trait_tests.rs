use super::*;

// ------------------------------
//  Core cast trait and execution constraint name collision tests
// ------------------------------

#[test]
fn header_parsing_rejects_core_cast_trait_source_declaration() {
    for (trait_name, method_name, return_types) in [
        ("CASTABLE_TO_I8", "to_i8", "I8"),
        ("TRY_CASTABLE_TO_F64", "try_to_f64", "F64, Error!"),
    ] {
        let source =
            format!("{trait_name} = {{\n    {method_name} {{This -> {return_types}}}\n}}\n");
        let result =
            parse_single_file_headers_with_entry(&source, "src/@entry.moth", "src/@entry.moth");
        let error_message =
            format!("source declaration of {trait_name} must be rejected as a core cast trait");
        let errors = expect_header_error(result, &error_message);

        assert!(errors.diagnostics.views().any(|diagnostic| {
            diagnostic
                .family_view::<names_declarations::ReservedNameCollisionView>()
                .is_some_and(|facts| facts.reserved_by == ReservedNameOwner::CoreTrait)
        }));
    }
}

#[test]
fn header_parsing_rejects_constraint_names_on_every_declaration_surface() {
    for source in [
        "NOT_FAIL {:\n    return\n}\n",
        "NOT_USE_FAST_MATH #= 1\n",
        "NOT_SUSPEND = (value I32)\n",
        "NOT_FAIL as I32\n",
        "NOT_SUSPEND = {\n    show {This -> String},\n}\n",
        "SHOW = {\n    NOT_USE_FAST_MATH {This -> String},\n}\n",
        "keep {NOT_FAIL I32:\n    return\n}\n",
        "keep type NOT_SUSPEND {value I32:\n    return\n}\n",
        "Box type NOT_FAIL = (value I32)\n",
    ] {
        let result =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        let errors = expect_header_error(result, source);

        assert!(
            errors.diagnostics.views().any(|diagnostic| {
                diagnostic
                    .family_view::<names_declarations::ReservedNameCollisionView>()
                    .is_some_and(|facts| {
                        facts.reserved_by == ReservedNameOwner::ExecutionConstraint
                    })
            }),
            "{source:?} must report the reserved constraint name"
        );
    }
}

#[test]
fn header_parsing_allows_displayable_source_declaration() {
    let headers = parse_single_file_headers("DISPLAYABLE = {\n    display {This -> String}\n}\n");

    assert!(
        headers
            .headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Trait { .. })),
        "DISPLAYABLE declarations must remain valid outside the core cast trait hardening slice"
    );
}

#[test]
fn header_parsing_allows_non_core_cast_trait_names_as_user_traits() {
    for (trait_name, method_name, target_name) in [
        ("CASTABLE_TO_INT", "to_int", "I32"),
        ("TRY_CASTABLE_TO_INT", "try_to_int", "I32"),
        ("CASTABLE_TO_FLOAT", "to_float", "F64"),
        ("TRY_CASTABLE_TO_FLOAT", "try_to_float", "F64"),
    ] {
        let source =
            format!("{trait_name} = {{\n    {method_name} {{This -> {target_name}}}\n}}\n");
        let headers = parse_single_file_headers(&source);
        assert_eq!(
            headers
                .headers
                .iter()
                .filter(|header| matches!(header.kind, HeaderKind::Trait { .. }))
                .count(),
            1,
            "{trait_name} must follow ordinary user-trait name resolution"
        );
    }
}

#[test]
fn header_parsing_rejects_selection_alias_to_core_cast_trait_name() {
    let sources = vec![
        (
            "USER_TRAIT = {\n    to_string {This -> String}\n}\n".to_owned(),
            "src/helper.moth".to_owned(),
        ),
        (
            "@helper USER_TRAIT as TRY_CASTABLE_TO_F64\n".to_owned(),
            "src/@entry.moth".to_owned(),
        ),
    ];

    let (result, _string_table) = parse_multi_file_headers_with_result(&sources, "src/@entry.moth");
    assert!(
        result.is_err(),
        "a dependency selection alias to a core cast trait name must be rejected"
    );

    let errors = compact_bag_for_test(result.err().expect("expected parse errors"), None);
    assert!(errors.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::ReservedNameCollisionView>()
            .is_some_and(|facts| facts.reserved_by == ReservedNameOwner::CoreTrait)
    }));
}

#[test]
fn header_parsing_rejects_module_public_surface_re_export_with_compiler_owned_name() {
    for (exported_name, owner) in [
        ("CASTABLE_TO_STRING", ReservedNameOwner::CoreTrait),
        ("NOT_FAIL", ReservedNameOwner::ExecutionConstraint),
    ] {
        let sources = vec![
            (
                "USER_TRAIT = {\n    to_string {This -> String}\n}\n".to_owned(),
                "src/helper.moth".to_owned(),
            ),
            (
                format!("$export\n@helper USER_TRAIT as {exported_name}\n"),
                "src/@mod.moth".to_owned(),
            ),
            ("@helper\n".to_owned(), "src/@entry.moth".to_owned()),
        ];

        let (result, _string_table) =
            parse_multi_file_headers_with_result(&sources, "src/@entry.moth");
        assert!(
            result.is_err(),
            "module public-surface re-export as {exported_name} must be rejected"
        );

        let errors = compact_bag_for_test(result.err().expect("expected parse errors"), None);
        assert!(errors.views().any(|diagnostic| {
            diagnostic
                .family_view::<names_declarations::ReservedNameCollisionView>()
                .is_some_and(|facts| facts.reserved_by == owner)
        }));
    }
}
