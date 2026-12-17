//! Spread operand boundaries, typing, membership and repairs.

use super::*;

#[test]
fn spread_commits_the_lane_and_opens_only_one_level() {
    for (source, expected) in [
        (
            "left #[I32] = [1, 2]\nright #[2 I32] = [3]\nitems #= [0, ..left, ..right, 4]\nresult = items\n",
            &[0, 1, 2, 3, 4][..],
        ),
        (
            "left #[I32] = [1, 2]\nitems #[I32] = [..left, ..[3]]\nresult = items\n",
            &[1, 2, 3][..],
        ),
    ] {
        let (ast, _, _) = parse_single_file_ast(source);
        assert_i32_items(&ast.const_values, folded_collection(&ast, source), expected);
    }
    let source = "parts #[String] = [\"Moth\", \"docs\"]\nitems #= [..parts]\nresult = items\n";
    let (ast, _, strings) = parse_single_file_ast(source);
    let [first, second] = folded_collection(&ast, source) else {
        panic!("spread of [String] must add two whole strings");
    };
    for (item, expected) in [(first, "Moth"), (second, "docs")] {
        let Some(ConstValuePayload::String(ConstStringValue::Text(text))) =
            ast.const_values.payload(*item)
        else {
            panic!("spread opened more than one level");
        };
        assert_eq!(strings.resolve(*text), expected);
    }
    for (source, expected) in [
        (
            "first #String = \"Moth\"\nsecond #String = \"docs\"\npage #= [..first, ..second]\nresult = page\n",
            "Mothdocs",
        ),
        (
            "first #String = \"Moth\"\nsecond #String = \"docs\"\npage #String = [..first: [second]!]\nresult = page\n",
            "Moth docs!",
        ),
    ] {
        assert_folded_text_result(source, expected);
    }
}

#[test]
fn generic_head_spread_keeps_declared_store_and_splice_roles() {
    let source = "\
join type T {left [T], right [T] -> [T]:
    return [..left, ..right]
}
prepend type T {item T, tail [T] -> [T]:
    result = [item, ..tail]
    return result
}
words [String] = [\"docs\"]
matrix [[I32]] = [[2]]
row [I32] = [1]
joined_words [String] = join(words, words)
joined_rows [[I32]] = join(matrix, matrix)
with_word [String] = prepend(\"Moth\", joined_words)
with_row [[I32]] = prepend(row, joined_rows)
";
    parse_single_file_ast(source);

    let source = "invalid type T {items T -> T:\n    return [..items]\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.spread_requires_collection"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "..items", 2);
}

#[test]
fn spread_infers_from_a_retained_numeric_source_without_reparsing() {
    let source = "\
build {-> [I32]:
    left = [1, 2]
    right = [3, 4]
    joined = [..left, ..right]
    return joined
}
";
    parse_single_file_ast(source);

    let source = "\
build {-> [Bool]:
    left [Bool] = [true]
    right = [3, 4]
    joined = [..left, ..right]
    return joined
}
";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "..right", 2);
    let labels = ast_error_label_spans(diagnostic);
    assert_eq!(labels.len(), 1, "{source}");
    assert_inline_span_at_marker(labels[0], source, "..left", 2);
}

#[test]
fn spread_supplies_numeric_element_evidence_in_either_order() {
    for (items, order) in [("[1, ..wide]", [1, 9]), ("[..wide, 1]", [9, 1])] {
        for annotation in ["#", "#[U64] "] {
            let source =
                format!("wide #[U64] = [9]\nitems {annotation}= {items}\nresult = items\n");
            let (ast, _, _) = parse_single_file_ast(&source);
            let [first, second] = folded_collection(&ast, &source) else {
                panic!("expected both spread members");
            };
            for (&item, expected) in [(first, order[0]), (second, order[1])] {
                let expected = FixedScalarValue::unsigned(FixedScalar::U64, expected).unwrap();
                assert!(
                    matches!(ast.const_values.payload(item), Some(ConstValuePayload::FixedScalar(actual)) if *actual == expected)
                );
            }
        }
    }
}

#[test]
fn entry_spread_parses_one_authored_operand_diagnostic() {
    let source = "[..missing]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_eq!(ast_error_count(&failure), 1);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0034", None);
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "missing", 7);
}

#[test]
fn conflicting_spreads_keep_both_witnesses_and_types() {
    for (declarations, expected_types) in [
        (
            "left #[I32] = [1]\nright #[Bool] = [true]\n",
            ["I32", "Bool"],
        ),
        (
            "left #String = \"x\"\nright #[Bool] = [true]\n",
            ["String", "[Bool]"],
        ),
        (
            "left #[Bool] = [true]\nright #String = \"x\"\n",
            ["Bool", "Char"],
        ),
    ] {
        let source = format!("{declarations}items #= [..left, ..right]\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1, "{source}");
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, "..right", 2);
        let labels = ast_error_label_spans(diagnostic);
        assert_eq!(labels.len(), 1, "{source}");
        assert_inline_span_at_marker(labels[0], &source, "..left", 2);
        let message = ast_first_error_rendered_message(&failure);
        for expected_type in expected_types {
            assert!(message.contains(expected_type), "{message}");
        }
    }
}

#[test]
fn nested_spread_receives_ordered_body_candidates_but_postfix_base_does_not() {
    let text = "items #[String] = [\"a\"]\nwords #[String] = [:[[..items]]]\nobserve #{ -> String:\n    return words.get(0) catch then \"no\"\n}\nresult #String = observe()\nvalue = result\n";
    assert_folded_text_result(text, "a");
    let empty = "result #[I32] = [0:[[..[]]][1]]\nvalue = result\n";
    let (ast, _, _) = parse_single_file_ast(empty);
    assert_i32_items(&ast.const_values, folded_collection(&ast, empty), &[0, 1]);
    let postfix = "words #[String] = [\"yes\"]\nobserve #{ -> String:\n    word String = [..words].get(0) catch then \"no\"\n    return word\n}\nvalue #String = observe()\nresult = value\n";
    assert_folded_text_result(postfix, "yes");
}

#[test]
fn lexical_spread_heads_keep_copy_and_type_fresh_sources() {
    let copy = "observe #{ -> I32:\n    row ~[I32] = [1]\n    tail [[I32]] = [[2]]\n    rows [[I32]] = [copy row, ..tail]\n    ~row.push(9)\n    held = rows.get(0) catch then [0]\n    return held.length()\n}\nvalue #I32 = observe()\nresult = value\n";
    let (ast, _, _) = parse_single_file_ast(copy);
    assert_eq!(folded_result_i32(&ast), i32_value(1));
    for head in ["[..seed, (1), 2]", "[..seed, ([..seed]).length(), 2]"] {
        let source = format!(
            "observe #{{ -> [I32]:\n    seed [I32] = [5]\n    values [I32] = {head}\n    return values\n}}\nitems #[I32] = observe()\nresult = items\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(
            &ast.const_values,
            folded_collection(&ast, &source),
            &[5, 1, 2],
        );
    }
    for bracket in ["[..[], ..wide]", "[..[]:[wide]]"] {
        let source = format!("wide #[U64] = [9]\nitems #[U64] = {bracket}\nresult = items\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        let [member] = folded_collection(&ast, &source) else {
            panic!("{source}")
        };
        assert!(
            matches!(ast.const_values.payload(*member), Some(ConstValuePayload::FixedScalar(value))
                if *value == FixedScalarValue::unsigned(FixedScalar::U64, 9).unwrap()),
            "{source}"
        );
    }
}

#[test]
fn spread_reports_open_wrappers_and_names_the_expected_sequence() {
    let definition = "card #= [$html:<b>[$slot = \"missing\"]</b>]\n";
    for suffix in [
        "[..card]\n",
        "render { -> String:\n    return [..card]\n}\n",
    ] {
        let source = format!("{definition}{suffix}");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.spread_requires_completed_value"),
        );
        let span = ast_error_primary_span(diagnostic)
            .unwrap()
            .local()
            .inline_range()
            .unwrap();
        assert_eq!(&source[span.start() as usize..span.end() as usize], "card");
        assert!(ast_first_error_rendered_message(&failure).contains("[card:]"));
        parse_single_file_ast(&source.replace("[..card]", "[..[card:]]"));
    }

    let source = "card #= [:<[$slot = \"missing\"]>]\nobserve #{ -> String:\n    return [..[card:]]\n}\nvalue #String = observe()\nresult = value\n";
    assert_folded_text_result(source, "<missing>");

    let source = "page String = \"Moth\"\nitems [I32] = [..page]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "..page", 2);
    assert!(ast_error_label_spans(diagnostic).is_empty());
    let message = ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("expected I32") && message.contains("found Char"),
        "{message}"
    );
}

#[test]
fn spread_body_conflicts_keep_the_head_witness() {
    for (source, marker) in [
        (
            "left #[I32] = [1]\nright #[Bool] = [true]\nresult #= [..left:[right]]\n",
            "[right]",
        ),
        (
            "build {-> [Bool]:\n    left [Bool] = [true]\n    right = [3, 4]\n    joined = [..left:[right]]\n    return joined\n}\n",
            "[right]",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
        let primary = ast_error_primary_span(diagnostic)
            .unwrap()
            .local()
            .inline_range()
            .unwrap();
        let child = source.find(marker).unwrap();
        assert!((child..child + marker.len()).contains(&(primary.start() as usize)));
        let labels = ast_error_label_spans(diagnostic);
        assert_eq!(labels.len(), 1, "{source}");
        assert_inline_span_at_marker(labels[0], source, "..left", 2);
    }
}

#[test]
fn empty_spread_body_repair_keeps_the_formatter_colon() {
    let source = "result = [..\"Moth\", $md:]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.redundant_empty_body"),
    );
    let facts = diagnostic
        .family_view::<InvalidTemplateStructureView>()
        .unwrap();
    assert_eq!(
        facts.reason.to_reason(None, facts.limit),
        Some(InvalidTemplateStructureReason::RedundantEmptyBody {
            repair: RedundantTemplateBodyRepair::SupplyContent,
        }),
    );
    parse_single_file_ast("result = [..\"Moth\", $md:docs]\n");
}

#[test]
fn spread_rejections_name_the_operand_destination_or_slot() {
    for (source, marker, reason) in [
        ("items = [..7]\n", "..", "spread_requires_collection"),
        (
            "items [I32]? = [1]\nbad [I32] = [..items]\n",
            "..",
            "spread_requires_collection",
        ),
        (
            "numbers [I32] = [1]\nbad String = [..numbers]\n",
            "..",
            "spread_requires_string",
        ),
        (
            "img #= [$html:<img src=\"[$slot 1]\" alt=\"[$slot]\">]\nlogo #String = \"logo.svg\"\n[img, ..logo:Alt]\n",
            "..",
            "spread_in_slot_argument",
        ),
        (
            "img #= [$html:<img src=\"[$slot 1]\" alt=\"[$slot]\">]\nrows #[I32] = [1]\n[img, ..rows:]\n",
            "..",
            "spread_in_slot_argument",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_eq!(ast_error_count(&failure), 1, "{source}");
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some(&format!("invalid_template_structure.{reason}")),
        );
        assert!(
            diagnostic
                .family_view::<InvalidTemplateStructureView>()
                .is_some()
        );
        assert_inline_span_at_marker(
            ast_error_primary_span(diagnostic),
            source,
            marker,
            if marker == ".." { 2 } else { 1 },
        );
    }
    let source = "img #= [$html:<img src=\"[$slot 1]\" alt=\"[$slot]\">]\nlogo #String = \"logo.svg\"\nprefix #String = \"Start\"\n[img, logo:Alt]\n[..prefix, img, logo:Alt]\n[img, [..logo]:Alt]\n";
    parse_single_file_ast(source);
}

#[test]
fn fixed_spread_rejects_runtime_growable_source_at_that_contribution() {
    let source = "make {items [I32] -> [4 I32]:\n    return [..items, 9]\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_eq!(ast_error_count(&failure), 1);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.unproven_fixed_capacity"),
    );
    let facts = diagnostic
        .family_view::<InvalidCollectionTypeView>()
        .unwrap();
    assert_eq!(facts.capacity, Some(4));
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "..", 2);
}

#[test]
fn empty_spread_body_repairs_preserve_the_intended_contribution() {
    enum RepairedResult {
        Text,
        Ordered,
        EntryFragment,
    }

    for (bad, fixed, repair, result) in [
        (
            "page #String = \"Moth\"\nresult #= [..page:]\nvalue = result\n",
            "page #String = \"Moth\"\nresult #= [..page]\nvalue = result\n",
            RedundantTemplateBodyRepair::RemoveCollectionColon,
            RepairedResult::Text,
        ),
        (
            "page #String = \"Moth\"\n[..page:]\n",
            "page #String = \"Moth\"\n[..page]\n",
            RedundantTemplateBodyRepair::RemoveCollectionColon,
            RepairedResult::EntryFragment,
        ),
        (
            "page #[I32] = [1, 2]\nitems #= [..page:]\nresult = items\n",
            "page #[I32] = [1, 2]\nitems #= [..page]\nresult = items\n",
            RedundantTemplateBodyRepair::RemoveCollectionColon,
            RepairedResult::Ordered,
        ),
        (
            "page #String = \"Moth\"\nresult #String = [:[..page:]]\nvalue = result\n",
            "page #String = \"Moth\"\nresult #String = [:[[..page]]]\nvalue = result\n",
            RedundantTemplateBodyRepair::PreserveCollection,
            RepairedResult::Text,
        ),
        (
            "page #[I32] = [1, 2]\nitems #[I32] = [:[..page:]]\nresult = items\n",
            "page #[I32] = [1, 2]\nitems #[I32] = [:[[..page]]]\nresult = items\n",
            RedundantTemplateBodyRepair::PreserveCollection,
            RepairedResult::Ordered,
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(bad);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.redundant_empty_body"),
        );
        assert_eq!(ast_error_count(&failure), 1, "{bad}");
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), bad, ":]", 1);
        let facts = diagnostic
            .family_view::<InvalidTemplateStructureView>()
            .unwrap();
        assert_eq!(
            facts.reason.to_reason(None, facts.limit),
            Some(InvalidTemplateStructureReason::RedundantEmptyBody { repair })
        );
        match result {
            RepairedResult::Text => assert_folded_text_result(fixed, "Moth"),
            RepairedResult::Ordered => {
                let (ast, _, _) = parse_single_file_ast(fixed);
                assert_i32_items(&ast.const_values, folded_collection(&ast, fixed), &[1, 2]);
            }
            RepairedResult::EntryFragment => {
                parse_single_file_ast(fixed);
            }
        }
    }
}
