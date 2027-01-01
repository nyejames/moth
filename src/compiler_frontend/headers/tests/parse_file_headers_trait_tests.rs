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
fn function_generic_slots_follow_retained_signature_order() {
    use crate::compiler_frontend::datatypes::generic_parameters::{
        GenericLimit, NumericFamily, TypeParameterId,
    };

    let source = "\
merge {
    first ~DISPLAY_TEXT,
    names [Item],
    second DISPLAY_TEXT,
    again Item,
    format {key Key -> [Textual]},
    -> Item, Output, Failure!
:
    body_only BodyOnly = again
}
Box of First, Second = (second Second, first First)
get {
    this Box of First, Second
    -> Second
:
    return this.second
}
BodyOnly = {}
First = {}
Second = NUMERIC
Item = {}
Key = {}
Textual = DISPLAY_TEXT
Output = {}
Failure = {}
DISPLAY_TEXT = {text String}
";
    let (headers, strings) = parse_single_file_headers_with_table(source);
    let parameters = |name| {
        headers
            .headers
            .iter()
            .find_map(|header| {
                if header.name_span != Some(source_span_for(source, name, 0)) {
                    return None;
                }
                match &header.kind {
                    HeaderKind::Function {
                        generic_parameters, ..
                    } => Some(&generic_parameters.parameters),
                    _ => None,
                }
            })
            .expect("function header")
    };

    let slots = parameters("merge");
    let expected = [
        ("DISPLAY_TEXT", 0, true),
        ("Item", 0, false),
        ("DISPLAY_TEXT", 1, true),
        ("Key", 0, false),
        ("Textual", 0, false),
        ("Output", 0, false),
        ("Failure", 0, false),
    ];
    assert_eq!(slots.len(), expected.len());
    for (index, (slot, (name, occurrence, direct))) in slots.iter().zip(expected).enumerate() {
        assert_eq!(slot.id, TypeParameterId(index as u32));
        let display = match index {
            0 => "first",
            2 => "second",
            _ => name,
        };
        assert_eq!(strings.resolve(slot.name), display);
        assert_eq!(slot.span, Some(source_span_for(source, name, occurrence)));
        assert_eq!(slot.limit.is_direct(), direct);
    }
    assert_eq!(slots[0].limit, slots[2].limit);
    assert_eq!(strings.resolve(slots[0].limit.traits()[0]), "DISPLAY_TEXT");
    assert_eq!(slots[4].limit.traits(), slots[0].limit.traits());
    assert_eq!(
        slots[4].limit_span,
        Some(source_span_for(source, "DISPLAY_TEXT", 2))
    );

    let method_slots = parameters("get");
    assert_eq!(
        method_slots
            .iter()
            .map(|slot| (strings.resolve(slot.name), slot.limit))
            .collect::<Vec<_>>(),
        [
            ("First", GenericLimit::Unrestricted),
            ("Second", GenericLimit::Numeric(NumericFamily::Numeric)),
        ],
    );
}

#[test]
fn ordinary_displayable_type_takes_precedence_over_the_implicit_trait() {
    for (declaration, direct) in [
        ("DISPLAYABLE = (value I32)", false),
        ("DISPLAYABLE as I32", false),
        ("", true),
    ] {
        let headers =
            parse_single_file_headers(&format!("{declaration}\naccept {{value DISPLAYABLE: }}\n"));
        let parameters = headers
            .headers
            .iter()
            .find_map(|header| match &header.kind {
                HeaderKind::Function {
                    generic_parameters, ..
                } => Some(&generic_parameters.parameters),
                _ => None,
            })
            .expect("function declaration");
        assert_eq!(parameters.len(), usize::from(direct), "{declaration}");
    }
}

#[test]
fn only_required_bare_trait_inputs_of_runtime_free_functions_make_slots() {
    let headers = parse_single_file_headers(
        "\
DISPLAY_TEXT = {text String}
Box = (value DISPLAY_TEXT)
defaulted {value DISPLAY_TEXT = 1: }
nested {value [DISPLAY_TEXT], callback {value DISPLAY_TEXT}: }
result {-> DISPLAY_TEXT, DISPLAY_TEXT!: }
method {this Box, value DISPLAY_TEXT: }
constant #{value DISPLAY_TEXT -> I32: return 0}
",
    );
    for header in &headers.headers {
        if let HeaderKind::Function {
            generic_parameters, ..
        }
        | HeaderKind::Custom {
            generic_parameters, ..
        } = &header.kind
        {
            assert!(generic_parameters.is_empty(), "{:?}", header.name_span);
        }
    }
}

#[test]
fn selected_trait_limits_order_the_consumer_after_the_real_declaration() {
    let sources = [
        (
            "\
@helper DISPLAY_TEXT as SHOWN
inspect {left SHOWN, right Item: }
Item = SHOWN
"
            .to_owned(),
            "src/@entry.moth".to_owned(),
        ),
        (
            "\
DISPLAY_TEXT = {text String}
other {value Item: }
Item = INTEGER
"
            .to_owned(),
            "src/helper.moth".to_owned(),
        ),
    ];

    use crate::compiler_frontend::datatypes::generic_parameters::{GenericLimit, NumericFamily};

    let (result, strings) = parse_multi_file_headers_with_result(&sources, "src/@entry.moth");
    let headers = result.expect("trait selection and independent same-spelled generics must bind");
    let trait_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Trait { .. }))
        .unwrap();
    let function_slots = |source| {
        let header = headers
            .headers
            .iter()
            .find(|header| {
                header.tokens.source() == source
                    && matches!(header.kind, HeaderKind::Function { .. })
            })
            .unwrap();
        let HeaderKind::Function {
            generic_parameters, ..
        } = &header.kind
        else {
            unreachable!();
        };
        (header, &generic_parameters.parameters)
    };
    let (consumer, slots) = function_slots(SourceId::COMPILATION_ROOT);
    let [direct, named] = slots.as_slice() else {
        panic!("expected a fresh direct slot and a named slot");
    };
    assert!(direct.limit.is_direct());
    assert!(!named.limit.is_direct());
    assert_eq!(direct.limit.traits(), named.limit.traits());
    assert_eq!(strings.resolve(direct.limit.traits()[0]), "SHOWN");
    assert!(
        consumer
            .local_ordering_hints
            .iter()
            .any(|hint| hint.path() == trait_header.declaration_path)
    );

    let (_, provider_slots) = function_slots(trait_header.tokens.source());
    assert_eq!(provider_slots[0].name, named.name);
    assert_eq!(
        provider_slots[0].limit,
        GenericLimit::Numeric(NumericFamily::Integer)
    );
}

#[test]
fn reusable_limits_are_not_executable_or_dependency_bindable() {
    let source = "\
A = {}
Item = {
    -- no requirements
}
Number = NUMERIC
Textual = DISPLAY_TEXT
Pair of Textual, Item = (second Item, first Textual)
ANY = {show {This}}
DISPLAY_TEXT = {text String}
Marker = ()
callback { format {}: }
count = 1
other = count
";
    let (bound, strings) = parse_single_file_headers_with_table(source);
    let file = bound.module_symbols.source_paths_by_source_id[&SourceId::COMPILATION_ROOT];
    let visibility = bound.binding_environment.visibility_for(&file).unwrap();
    let limit = |spelling, token, occurrence| {
        let declaration = visibility
            .reusable_generics
            .values()
            .find(|declaration| strings.resolve(declaration.name) == spelling)
            .unwrap();
        assert_eq!(declaration.span, source_span_for(source, spelling, 0));
        assert_eq!(
            declaration.limit_span,
            source_span_for(source, token, occurrence)
        );
        let name = declaration.name;
        assert!(!visibility.visible_source_names.contains_key(&name));
        assert!(!visibility.visible_trait_names.contains_key(&name));
        assert!(!visibility.start_body_binding_spans.contains_key(&name));
        declaration.limit
    };

    use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
    use crate::compiler_frontend::headers::reusable_generics::ReusableGenericLimit;
    assert_eq!(limit("A", "{", 0), ReusableGenericLimit::Unrestricted);
    assert_eq!(limit("Item", "{", 1), ReusableGenericLimit::Unrestricted);
    assert_eq!(
        limit("Number", "NUMERIC", 0),
        ReusableGenericLimit::Numeric(NumericFamily::Numeric)
    );
    let ReusableGenericLimit::Trait {
        identity: name,
        direct: false,
    } = limit("Textual", "DISPLAY_TEXT", 0)
    else {
        panic!("expected the forward reference to resolve as a trait limit");
    };
    assert_eq!(strings.resolve(name), "DISPLAY_TEXT");
    let trait_path = *visibility.visible_trait_names[&name].local_path();
    let pair = bound
        .headers
        .iter()
        .find(|header| header.name_span == Some(source_span_for(source, "Pair", 0)))
        .unwrap();
    let HeaderKind::Custom {
        generic_parameters, ..
    } = &pair.kind
    else {
        panic!("the ordered nominal list must belong to the Custom Type shell");
    };
    let order: Vec<_> = generic_parameters
        .parameters
        .iter()
        .map(|parameter| strings.resolve(parameter.name))
        .collect();
    assert_eq!(order, ["Textual", "Item"]);
    assert!(
        pair.local_ordering_hints
            .iter()
            .any(|hint| hint.path() == trait_path)
    );
    assert!(
        !bound
            .headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Constant { .. }))
    );
    let root = start_function_header(&bound);
    let owner = &bound.source_token_owners[&SourceId::COMPILATION_ROOT];
    let body = owner
        .tokens_ref()
        .token_sequence(root.token_sequence.unwrap())
        .unwrap();
    let body_symbols: Vec<_> = body
        .ranges()
        .flat_map(|range| {
            let mut cursor = owner.cursor(range).unwrap();
            std::iter::from_fn(move || cursor.advance()).take_while(|token| !token.is_eof())
        })
        .filter_map(|token| token.string_id())
        .map(|symbol| strings.resolve(symbol))
        .collect();
    assert_eq!(body_symbols, ["count", "other", "count"]);
}

#[test]
fn metadata_in_a_facade_does_not_admit_ordinary_runtime_binding() {
    let source = "Item = {}\nNumber = NUMERIC\nother = count\n";
    let outcome = parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth");
    let reported = expect_header_error(outcome, "other = count is runtime work in a facade");
    let diagnostic = reported.diagnostics.first().unwrap();
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "other", 0))
    );
}

#[test]
fn misplaced_field_limit_reports_the_field_not_its_owner() {
    for source in [
        "Box = (Item = {})\n",
        "Box = (value I32, Item =\n {})\n",
        "Box = (value I32, Item\n = {})\n",
        "Box = (value I32, Item = INTEGER)\n",
        "Box = (Item = NUMERIC)\n",
        "READABLE = {size I32}\nBox = (Item = READABLE, size I32)\n",
        "Box = (Item = READABLE, next = value, size I32)\nREADABLE = {size I32}\n",
        "Box = (Item = READABLE, child = (), size I32)\nREADABLE = {size I32}\n",
        "Box = (size I32, Item = NUMERIC, Later = {})\n",
        "Box = (size I32, Item = READABLE, Later = {})\nREADABLE = {size I32}\n",
        "Box = (Item = READABLE : Ready)\nREADABLE = {size I32}\n",
        "Box = (: Ready = (Item = READABLE), Failed = (Later = {}))\nREADABLE = {size I32}\n",
        "Box = (: Ready = (count I32 = 1 +\n2, Item = READABLE), Failed = (Later = {}))\nREADABLE = {size I32}\n",
        "Box = (: Ready = (child = (count I32 = 1 +\n2), Item = READABLE), Failed = (Later = {}))\nREADABLE = {size I32}\n",
        "Box = (size I32, Item = READABLE)\nREADABLE = {size I32}\n",
        "Box = (: Named = (Item =\n READABLE\n))\nREADABLE = {size I32}\n",
    ] {
        let result =
            parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth");
        let errors = expect_header_error(result, "a field cannot declare a generic");
        let diagnostic = errors.diagnostics.first().unwrap();
        assert_eq!(
            diagnostic.reason_key(),
            Some("invalid_declaration.generic_requires_file_scope")
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, "Item", 0))
        );
    }
}

#[test]
fn misplaced_field_values_are_not_reported_as_limits() {
    for (source, primary, occurrence) in [
        ("Box = (anchor I32, count = make())\n", "make", 0),
        (
            "count #= 1\nBox = (anchor I32, value = count)\n",
            "count",
            1,
        ),
        ("Box = (anchor I32, value = READABLE)\n", "READABLE", 0),
    ] {
        let result =
            parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth");
        let errors = expect_header_error(result, "an ordinary field default still needs a type");
        let diagnostic = errors.diagnostics.first().unwrap();
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, primary, occurrence)),
            "{source}"
        );
        assert!(
            diagnostic_has_family::<token_lexical::UnexpectedTokenView>(&diagnostic),
            "{source}"
        );
    }

    let source = "count #= 1\nBox = (anchor I32, Item = count)\n";
    let result = parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth");
    let errors = expect_header_error(result, "a value RHS does not change the field's naming");
    let diagnostic = errors.diagnostics.first().unwrap();
    assert!(diagnostic_has_family::<
        names_declarations::IdentifierNamingConventionView,
    >(&diagnostic));
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "Item", 0))
    );
}

#[test]
fn reusable_limits_preserve_authored_collision_order() {
    for source in [
        "A = {}\nA = ()\n",
        "A = ()\nA = {}\n",
        "A = {}\nA = {}\n",
        "A = {}\nA = {}\nA = ()\n",
        "A = {}\nA = ()\nA = {}\n",
        "A = {}\nA = ()\nA = ()\n",
        "A as I32\nA = NUMERIC\n",
    ] {
        let outcome =
            parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth");
        let errors = expect_header_error(outcome, "the later name is a duplicate");
        let diagnostic = errors.diagnostics.first().unwrap();
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, "A", 1))
        );
        assert_eq!(
            diagnostic_previous_declaration_span(diagnostic),
            Some(source_span_for(source, "A", 0))
        );
    }
}

#[test]
fn reusable_limits_do_not_hide_duplicate_headers_behind_an_ordinary_read() {
    for source in [
        "name = count\nname {:}\nname {:}\n",
        "Box = (size I32)\nname = count\nname {this Box:}\nname {this Box:}\n",
    ] {
        let outcome =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        let errors = expect_header_error(outcome, "a value read is not a generic declaration");
        let diagnostic = errors.diagnostics.first().unwrap();
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, "name", 2))
        );
        assert_eq!(
            diagnostic_previous_declaration_span(diagnostic),
            Some(source_span_for(source, "name", 1))
        );
    }
}

#[test]
fn reusable_limits_reject_binding_modifiers() {
    for (source, marker) in [
        ("Item #= {}\n", "#"),
        ("Number #Type = NUMERIC\n", "#"),
        ("Number = ()\nNumber #= NUMERIC\n", "#"),
        ("Number ~= NUMERIC\n", "~"),
    ] {
        let outcome =
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
        let errors = expect_header_error(outcome, "metadata cannot be typed, mutable or constant");
        let diagnostic = errors.diagnostics.first().unwrap();
        assert_eq!(
            diagnostic.reason_key(),
            Some("invalid_declaration.generic_requires_equals")
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, marker, 0))
        );
    }
}

#[test]
fn reusable_limits_do_not_fragment_entry_lookahead() {
    use std::fmt::Write;
    let mut source = String::from("count ~I32 = 1\n~count = 2\n");
    for index in 0..256 {
        writeln!(&mut source, "Number{index} = NUMERIC").unwrap();
    }
    source.push_str("other = count\n");
    let (bound, _) = parse_single_file_headers_with_table(&source);
    let owner = &bound.source_token_owners[&SourceId::COMPILATION_ROOT];
    let root = start_function_header(&bound);
    let body = owner
        .tokens_ref()
        .token_sequence(root.token_sequence.unwrap())
        .unwrap();
    // Only the two executable runs remain; there is no segment per skipped line.
    assert_eq!(body.ranges().count(), 2);
}

#[test]
fn malformed_requirements_do_not_become_an_empty_generic_limit() {
    let source = "Item = {,}\n";
    let result = parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth");
    let errors = expect_header_error(result, "a comma isn't an empty requirement list");
    assert_eq!(
        diagnostic_primary_span(errors.diagnostics.first().unwrap()),
        Some(source_span_for(source, ",", 0))
    );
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
    let source = "MARKER {:}\n";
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
