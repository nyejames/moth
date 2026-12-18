//! Authored sites and repairs for malformed constructions and misrouted inserts.

use super::*;

#[test]
fn slot_on_ordered_construction_is_rejected() {
    let failure = parse_single_file_ast_diagnostic("numbers #[I32] = [$slot 1: [0]]\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.slot_in_head"),
    );
}

#[test]
fn nested_colon_after_a_head_offers_a_collection_preserving_repair() {
    let failure = parse_single_file_ast_diagnostic("rows #[[I32]] = [:[1:]]\n");
    let message = ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("[[1]]"),
        "ordered nested `[1:]` should offer `[[1]]`: {message}"
    );
    let repaired = "rows #[[I32]] = [:[[1]]]\nresult = rows\n";
    let (ast, _, _) = parse_single_file_ast(repaired);
    let items = folded_collection(&ast, repaired);
    assert_eq!(items.len(), 1);
}

#[test]
fn empty_nested_ordered_colon_suggests_an_empty_collection() {
    let failure = parse_single_file_ast_diagnostic("rows #[[I32]] = [:[:]]\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.ordered_construction"),
    );
    let message = ast_first_error_rendered_message(&failure);
    assert!(message.contains("`[]`"), "{message}");
}

#[test]
fn ordered_empty_body_repairs_belong_to_the_authored_boundary() {
    let failure = parse_single_file_ast_diagnostic("items #[I32] = [1:]\n");
    let message = ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("`[1]`") && !message.contains("`[[1]]`"),
        "{message}"
    );
    let source = "items #[I32] = [1]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[1]);

    let failure = parse_single_file_ast_diagnostic("items #[I32] = [:[1][:]]\n");
    assert!(!ast_first_error_rendered_message(&failure).contains("`[]`"));
}

#[test]
fn ordered_map_child_keeps_keyed_syntax_and_const_diagnostics() {
    for source in [
        "maps #[[I32 = I32]] = [:[[=]]]\n",
        "staff #[[String = I32]] = [:[[\"name\" = 1]]]\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.constant_initializer_not_foldable"),
        );
    }
    let failure =
        parse_single_file_ast_diagnostic("staff #[[String = I32]] = [: [\"name\" = 1]]\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.body_child_must_be_expression"),
    );
    assert!(ast_first_error_rendered_message(&failure).contains("map"));
}

#[test]
fn ordered_restrictions_label_the_authored_directive() {
    use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceId};
    use crate::compiler_frontend::tests::parse_support::ast_error_primary_span;

    let ordered = "invalid_template_structure.ordered_construction";
    for (source, directive, reason) in [
        ("items #[I32] = [$code \"moth\":[1]]\n", "$code", ordered),
        (
            "items #[I32] = [$slot]\n",
            "$slot",
            "invalid_template_structure.slot_in_head",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let error = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0022", Some(reason));
        let span = ast_error_primary_span(error).expect("authored directive span");
        let extended = ExtendedSpanBuilder::new();
        let range = span.resolve_with(extended.resolver_for(SourceId::COMPILATION_ROOT));
        assert_eq!(range.start() as usize, source.find(directive).unwrap());
    }
}

#[test]
fn ordered_construction_rejects_raw_text_and_text_only_head_items() {
    use OrderedConstructionRestriction::{Formatter, RawFormatter, RawText, Wrapper};

    for (source, expected) in [
        ("numbers #[I32] = [:hello]\n", RawText),
        (
            "quiet #[I32] = [:[$supplied ready:[7]]]\nrows #[[I32]] = [[1:A[quiet:[$in ready:[$slot x]]]]:[[8]]]\n",
            RawText,
        ),
        ("numbers #[I32] = [$md:[0]]\n", Formatter),
        ("items #[I32] = [$raw:[0]]\n", RawFormatter),
        ("words #[String] = [$raw:[\"hello\"]]\n", RawFormatter),
        (
            "wrap #[I32] = [:[$supplied active, $raw:[1]]]\n",
            RawFormatter,
        ),
        (
            "wrap #[I32] = [:[$raw, $supplied active:[1]]]\n",
            RawFormatter,
        ),
        (
            "wrap #[I32] = [:[$slot a]]\nitems #[I32] = [wrap:[$in a, $raw:[1]]]\n",
            RawFormatter,
        ),
        (
            "wrap #[String] = [:[$slot a]]\nfill #= [$in a, $raw:[\"value\"]]\nitems #= [wrap:[fill]]\n",
            RawFormatter,
        ),
        (
            "wrap #[String] = [:[$supplied a:[\"yes\"]]]\nrecord #= (fill = [$in a, $html:[\"value\"]])\nitems #= [wrap, record.fill:]\n",
            Formatter,
        ),
        (
            "card #String = [:[$slot = \"ok\"]]\nitems #[I32] = [card:[1]]\n",
            Wrapper,
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.ordered_construction"),
        );
        let facts = diagnostic
            .family_view::<InvalidTemplateStructureView>()
            .expect("template structure diagnostic");
        let Some(InvalidTemplateStructureReason::OrderedConstruction { restriction }) =
            facts.reason.to_reason(None, facts.limit)
        else {
            panic!("expected an ordered construction restriction in {source}");
        };
        assert_eq!(restriction, expected, "{source}");
    }
}

#[test]
fn ordered_named_insert_rejects_its_own_child_decorators() {
    use OrderedConstructionRestriction::{After, Before, Fresh};

    let declarations = "ordinary #[1 String] = [:[$slot key]]\n\
                        guarded #[1 String] = [:[$supplied key:[\"on\"]]]\n\
                        text #String = [:[$slot key]]\n";
    for (directive, reason) in [
        ("$before \"{\"", Before),
        ("$after \"}\"", After),
        ("$fresh", Fresh),
    ] {
        for receiver in ["ordinary", "guarded"] {
            let insert = format!("[$in key, {directive}:[\"x\"]]");
            for (provider, application, site) in [
                (String::new(), format!("{receiver}:{insert}"), "[$in"),
                (
                    format!("fill #String = {insert}\n"),
                    format!("{receiver}, fill:"),
                    "fill:",
                ),
                (
                    format!("fill #String = {insert}\n"),
                    format!("{receiver}:[fill]"),
                    "[fill]",
                ),
                (
                    format!(
                        "fill #String = {insert}\nheld #= (outer = (part = fill))\n\
                             good #String = [text:[held.outer.part]]\n"
                    ),
                    format!("{receiver}:[held.outer.part]"),
                    "[held.outer.part]",
                ),
            ] {
                let source = format!("{declarations}{provider}out #[1 String] = [{application}]\n");
                let failure = parse_single_file_ast_diagnostic(&source);
                assert_eq!(ast_error_count(&failure), 1, "{source}");
                let diagnostic = assert_ast_diagnostic(
                    &failure,
                    "MOTH-SYNTAX-0022",
                    Some("invalid_template_structure.ordered_construction"),
                );
                assert!(
                    ast_first_error_rendered_message(&failure).contains("named insert (`$in`)"),
                    "{source}"
                );
                let facts = diagnostic
                    .family_view::<InvalidTemplateStructureView>()
                    .unwrap();
                assert_eq!(
                    facts.reason.to_reason(None, facts.limit),
                    Some(InvalidTemplateStructureReason::OrderedConstruction {
                        restriction: reason
                    }),
                    "{source}",
                );
                let token = directive.split_whitespace().next().unwrap();
                assert_inline_span_at_marker(
                    ast_error_primary_span(diagnostic),
                    &source,
                    token,
                    token.len(),
                );
                let labels = ast_error_label_spans(diagnostic);
                assert_eq!(labels.len(), 1);
                let starts_at = labels[0].unwrap().local().inline_range().unwrap().start() as usize;
                let site_start = source.rfind(site).unwrap();
                assert!(
                    (site_start..site_start + site.len()).contains(&starts_at),
                    "{source}"
                );
            }
        }
    }
}

#[test]
fn unknown_ordered_insert_points_to_current_record_projection() {
    let declarations = "fill #String = [$in key:[1]]\n\
                        held #= (part = fill)\n\
                        text #String = [:[$slot key]]\n\
                        numbers #[I32] = [:[$slot other]]\n\
                        earlier #String = [text:[held.part]]\n";
    for (application, occurrence) in [
        ("numbers:[held.part]", "[held.part]"),
        ("numbers, held.part:", "held.part"),
    ] {
        let source = format!("{declarations}out #[I32] = [{application}]\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.insert_targets_unknown_named_slot"),
        );
        let range = ast_error_primary_span(diagnostic)
            .unwrap()
            .local()
            .inline_range()
            .unwrap();
        let start = source.rfind(occurrence).unwrap();
        assert_eq!(range.start() as usize, start, "{source}");
    }
}

#[test]
fn ordered_named_head_operand_mismatch_labels_guard_only_contract() {
    for (element, guard_value, operand, marker) in [
        ("I32", "7", "true", "true"),
        ("I32", "7", "[true]", "true"),
        ("Bool", "false", "[1,2]", "1"),
    ] {
        let declaration = format!("wrap #[{element}] = [:[$supplied key:[{guard_value}]]]\n");
        for application in [
            format!("wrap:[$in key, {operand}:]"),
            format!("wrap:[{operand}, $in key:]"),
            format!("wrap, [$in key, {operand}:]:"),
            format!("wrap:[([$in key, {operand}:])]"),
        ] {
            let source = format!("{declaration}out #[{element}] = [{application}]\n");
            let failure = parse_single_file_ast_diagnostic(&source);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0052",
                Some("invalid_template_slot.argument_type_mismatch"),
            );
            let span = ast_error_primary_span(diagnostic)
                .unwrap()
                .local()
                .inline_range()
                .unwrap();
            let start = declaration.len() + source[declaration.len()..].find(marker).unwrap();
            assert_eq!(span.start() as usize, start, "{source}");
            let labels = ast_error_label_spans(diagnostic);
            assert_eq!(labels.len(), 1);
            let span = labels[0].unwrap().local().inline_range().unwrap();
            assert_eq!(
                span.start() as usize,
                source.find("[$supplied").unwrap(),
                "{source}"
            );
        }
    }
}

#[test]
fn ordinary_head_arithmetic_does_not_receive_a_named_slot_contract() {
    let source = "wrap #[U64] = [:[$slot key]]\n\
        out #[U64] = [wrap, ([$in key, 4294967296:] + 1):]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0008",
        Some("invalid_number_literal.outside_fixed_scalar_range"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "4294967296", 10);
}

#[test]
fn named_slot_without_a_map_shape_preserves_the_map_entry_diagnostic() {
    for application in [
        "wrap, [$in key, [1 = true, 2 = 4]:]:",
        "wrap, ([$in key, [1 = true, 2 = 4]:]):",
        "wrap:[([$in key, [1 = true, 2 = 4]:])]",
    ] {
        let source =
            format!("wrap #[I32] = [:[$supplied key:[7]]]\nout #[I32] = [{application}]\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
        let mismatch = diagnostic.family_view::<TypeMismatchView>().unwrap();
        assert_eq!(mismatch.context, TypeMismatchContext::MapValue, "{source}");
        assert!(ast_error_label_spans(diagnostic).is_empty(), "{source}");
    }
}

#[test]
fn unknown_ordered_insert_takes_priority_over_its_decorator() {
    let declarations = "wrap #[I32] = [:[$slot actual]]\n";
    let insert = "[$in missing, $before \"{\":[1]]";
    for (setup, application) in [
        (String::new(), format!("wrap:{insert}")),
        (String::new(), format!("wrap:[$in actual:{insert}]")),
        (String::new(), format!("wrap, {insert}:")),
        (format!("fill #String = {insert}\n"), "wrap:[fill]".into()),
        (
            format!("fill #String = [$in actual:{insert}]\nheld #= (inner = (part = fill))\n"),
            "wrap:[held.inner.part]".into(),
        ),
    ] {
        let source = format!("{declarations}{setup}out #[I32] = [{application}]\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.insert_targets_unknown_named_slot"),
        );
    }
}

#[test]
fn rejected_row_insert_reaches_named_routing() {
    let declarations = "wrap #[[I32]] = [:[$slot key]]\n";
    for (head, code, reason, marker) in [
        (
            "$in missing, \"no contract\"",
            "MOTH-RULE-0052",
            "invalid_template_slot.insert_targets_unknown_named_slot",
            "[$in",
        ),
        (
            "$in key, $html",
            "MOTH-SYNTAX-0022",
            "invalid_template_structure.ordered_construction",
            "$html",
        ),
        (
            "$in missing",
            "MOTH-RULE-0052",
            "invalid_template_slot.insert_targets_unknown_named_slot",
            "[$in",
        ),
    ] {
        for (application, site) in [
            (format!("wrap:[{head}:[[4,5]]]"), "[$in"),
            (format!("wrap, [{head}:[[4,5]]]:"), "[$in"),
        ] {
            let source = format!("{declarations}out #[[I32]] = [{application}]\n");
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_eq!(ast_error_count(&failure), 1);
            let diagnostic = assert_ast_diagnostic(&failure, code, Some(reason));
            let span = ast_error_primary_span(diagnostic)
                .unwrap()
                .local()
                .inline_range()
                .unwrap();
            assert_eq!(
                span.start() as usize,
                source.find(marker).unwrap(),
                "{source}"
            );
            if code == "MOTH-SYNTAX-0022" {
                let labels = ast_error_label_spans(diagnostic);
                assert_eq!(labels.len(), 1);
                let label = labels[0].unwrap().local().inline_range().unwrap();
                assert_eq!(
                    label.start() as usize,
                    source.find(site).unwrap(),
                    "{source}"
                );
            }
        }
    }
}

#[test]
fn an_unbound_insert_has_no_type_contract_for_its_nested_row() {
    let source = "wrap #[[I32]] = [:[$slot key]]\n\
         out #[[I32]] = [wrap:[([$in missing:[:[[4,5]]]])]]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0052",
        Some("invalid_template_slot.insert_targets_unknown_named_slot"),
    );
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        source,
        "[$in missing",
        1,
    );
}

#[test]
fn an_insert_cannot_supply_a_grandparent_slot() {
    for (ty, slots, payload) in [
        ("String", "[$slot parent][$slot child]", "text"),
        ("[8 Char]", "[$slot parent][$slot child]", "text"),
        ("[I32]", "[$slot parent][$slot child]", "[1]"),
        ("[I32]", "[$supplied parent:[7]][$slot child]", ""),
        ("[I32]", "[$slot parent][$supplied child:[8]]", "[1]"),
    ] {
        let declarations = format!("wrap #{ty} = [:{slots}]\n");
        let fill = format!("[$in parent:{payload}[$in child:[2]]]");
        for usage in [
            format!("result #{ty} = [wrap:{fill}]\n"),
            format!("result {{-> {ty}: return [wrap, {fill}:]}}\n"),
            format!("saved #{ty} = {fill}\nresult #{ty} = [wrap:[saved]]\n"),
            format!("record #= (part = {fill})\nresult #{ty} = [wrap, record.part:]\n"),
            format!("result #{ty} = [wrap:[$in parent:[([:[$in child:[2]]])]]]\n"),
        ] {
            let source = format!("{declarations}{usage}");
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_eq!(ast_error_count(&failure), 1, "{source}");
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0052",
                Some("invalid_template_slot.insert_targets_unknown_named_slot"),
            );
            assert_inline_span_at_marker(
                ast_error_primary_span(diagnostic),
                &source,
                "[$in child",
                1,
            );
        }
    }
}

#[test]
fn runtime_slot_sources_cannot_hide_an_insert_before_guard_only_discard() {
    for parent in ["[$supplied parent:P]", "[$slot parent]"] {
        let source = format!(
            "outer #String = [:{parent}[$slot child]]\n\
             inner #String = [:[$slot]]\n\
             run {{value String -> String: return [outer:[$in parent:[inner:[:[value][$in child:X]]]]]}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1, "{source}");
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.insert_targets_unknown_named_slot"),
        );
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, "[$in child", 1);
    }
}

#[test]
fn stored_and_grouped_inserts_cannot_cross_a_fill_boundary() {
    for fill in [
        "[$in parent:[$in parent:[2]]]",
        "[$in parent:[part]]",
        "[$in parent:[record.part]]",
        "[$in parent, (part):]",
        "[$in parent, [:[record.part]]:]",
        "[$in parent, [:[$in child:[2]]]:]",
        "[$in parent:[$in child:]]",
    ] {
        let source = format!(
            "wrap #[I32] = [:[$slot parent][$slot child]]\n\
             part #[I32] = [$in child:[2]]\n\
             record #= (part = part)\n\
             saved #[I32] = {fill}\n\
             result #[I32] = [wrap:[saved]]\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1, "{source}");
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.insert_targets_unknown_named_slot"),
        );
    }
}

#[test]
fn unhandled_fallible_ordered_operands_are_diagnosed_after_retention() {
    for contribution in [
        "[:[source.get(0)][2]]",
        "[source.get(0):[2]]",
        "[if true:[source.get(0)]]",
    ] {
        for call in ["", "value #I32 = o()\n"] {
            let source = format!(
                "o #{{ -> I32:\n    source = [1, 2]\n    v [I32] = {contribution}\n    return 1\n}}\n{call}[:hello]\n"
            );
            assert_ast_diagnostic(
                &parse_single_file_ast_diagnostic(&source),
                "MOTH-RULE-0046",
                Some("invalid_builtin_call.unhandled_fallible_call"),
            );
        }
    }
}

#[test]
fn ordered_operand_errors_and_casts_use_value_bracket_rules() {
    let source = "v #[I32] = [:[cast \"7\"]]\nresult = v\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[7]);

    let source =
        "o #{ -> [I32]:\n    src = [1, 2]\n    return [: [(src.get(9) catch: then 7;)][2]]\n}\n";
    assert_ast_diagnostic(
        &parse_single_file_ast_diagnostic(source),
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.catch_outside_boundary"),
    );

    let ordered = parse_single_file_ast_diagnostic("items #[I32] = [:[none]]\n");
    let ordinary = parse_single_file_ast_diagnostic("items #[I32] = [none]\n");
    assert_eq!(
        ast_first_error_rendered_message(&ordered),
        ast_first_error_rendered_message(&ordinary)
    );
}

#[test]
fn known_character_list_and_quoted_map_keys_compare_by_content() {
    for source in [
        "bad = [\"Hi\" = 1, ['H', 'i'] = 2]\n",
        "word #{-> String: return \"Hi\"}\nbad [String = I32] = [\"Hi\" = 1, [:[word()]] = 2]\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0033",
            Some("invalid_map_literal.duplicate_known_key"),
        );
    }
}

#[test]
fn pending_inline_receiver_duplicate_spans_include_mixed_settled_states() {
    const INLINE_RECEIVER: &str = "[:[value][$slot]]";
    const GROUPED_RECEIVER: &str = "([:[value][$slot]])";
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for annotation in ["", "[I32] "] {
            for (earlier, later) in [
                (INLINE_RECEIVER, INLINE_RECEIVER),
                ("frame", INLINE_RECEIVER),
                (INLINE_RECEIVER, "frame"),
                ("[[:[value][$slot]]:[:[value][$slot x]]]", "frame"),
                (GROUPED_RECEIVER, "frame"),
                ("frame", GROUPED_RECEIVER),
            ] {
                let source = format!(
                    "{methods}frame #[I32] = [:[$slot]]\nrun {{-> [I32]:\n    value ~= 1\n    output {annotation}= [{earlier}, {later}:]\n    return output\n}}\n"
                );
                let failure = parse_single_file_ast_diagnostic(&source);
                assert_eq!(ast_error_count(&failure), 1, "{source}");
                let diagnostic = assert_ast_diagnostic(
                    &failure,
                    "MOTH-SYNTAX-0022",
                    Some("invalid_template_structure.second_head_receiver"),
                );
                assert_inline_span_at_marker(
                    ast_error_primary_span(diagnostic),
                    &source,
                    &format!("{later}:]"),
                    later.len(),
                );
                let labels = ast_error_label_spans(diagnostic);
                assert_eq!(labels.len(), 1, "{source}");
                assert_inline_span_at_marker(
                    labels[0],
                    &source,
                    &format!("{earlier},"),
                    earlier.len(),
                );
            }
        }
    }
}

#[test]
fn pending_inline_receiver_slot_diagnostics_keep_typed_reasons_and_sites() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for annotation in ["", "[I32] "] {
            for (head, code, reason, primary, primary_length, label, message) in [
                (
                    "= [[:[value][$slot]], ..[9]:]",
                    "MOTH-SYNTAX-0022",
                    "invalid_template_structure.spread_in_slot_argument",
                    "..[9]",
                    "..".len(),
                    None,
                    None,
                ),
                (
                    "= [[:[value][$slot]]:[\"x\"]]",
                    "MOTH-RULE-0052",
                    "invalid_template_slot.argument_type_mismatch",
                    "\"x\"",
                    "\"x\"".len(),
                    Some(("[$slot]", 1)),
                    Some("Expected `[I32]`, found `String`"),
                ),
            ] {
                let source = format!(
                    "{methods}run {{-> [I32]:\n    value ~= 1\n    output {annotation}{head}\n    return output\n}}\n"
                );
                let failure = parse_single_file_ast_diagnostic(&source);
                assert_eq!(ast_error_count(&failure), 1, "{source}");
                let diagnostic = assert_ast_diagnostic(&failure, code, Some(reason));
                assert_inline_span_at_marker(
                    ast_error_primary_span(diagnostic),
                    &source,
                    primary,
                    primary_length,
                );
                let labels = ast_error_label_spans(diagnostic);
                match label {
                    Some((marker, length)) => {
                        assert_eq!(labels.len(), 1, "{source}");
                        assert_inline_span_at_marker(labels[0], &source, marker, length);
                    }
                    None => assert!(labels.is_empty(), "{source}"),
                }
                if let Some(message) = message {
                    let rendered = ast_first_error_rendered_message(&failure);
                    assert!(rendered.contains(message), "{rendered}");
                }
            }
        }
    }
}
