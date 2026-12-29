//! Element evidence, receiver choice, ambiguity and conflicts.

use super::*;

#[test]
fn colon_templates_choose_their_receiver_before_materialising() {
    for (body, expected) in [
        ("[3]", &[3][..]),
        ("[count]", &[3][..]),
        ("[1][2]", &[1, 2][..]),
        ("[:[1][2]]", &[1, 2][..]),
    ] {
        let source = format!("count #I32 = 3\nitems #= [:{body}]\nresult = items\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(
            &ast.const_values,
            folded_collection(&ast, &source),
            expected,
        );
    }
    for (source, expected) in [
        ("label #String = [:[3]]\nresult = label\n", "3"),
        (
            "count #I32 = 3\nlabel #= [:[count] items]\nresult = label\n",
            "3 items",
        ),
        (
            "count #I32 = 3\np #= [:<p>[from]</p>]\nlabel #= [p:[count]]\nresult = label\n",
            "<p>3</p>",
        ),
    ] {
        let (ast, _, strings) = parse_single_file_ast(source);
        let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
            panic!("expected a folded string in {source}");
        };
        assert_eq!(strings.resolve(*text), expected, "{source}");
    }
}

#[test]
fn inferred_const_loops_complete_their_numeric_source_before_folding() {
    for prefix in DECLARATION_SCHEDULE_PREFIXES {
        for (template, expected) in [
            ("[:[loop [1, 2] |x|:[x]]]", [1, 2]),
            ("[:[loop [1, 2] |x|:[x + 1]]]", [2, 3]),
            ("[loop [1, 2] by -1 |x|:[x]]", [2, 1]),
        ] {
            for source in [
                format!("{prefix}t #= {template}\nresult = t\n"),
                format!(
                    "{prefix}read #{{-> [I32]:\n    t #= {template}\n    return t\n}}\nitems #= read()\nresult = items\n"
                ),
            ] {
                let (ast, _, _) = parse_single_file_ast(&source);
                assert_i32_items(
                    &ast.const_values,
                    folded_collection(&ast, &source),
                    &expected,
                );
            }
        }
    }

    // The local constant must finish without defaulting the enclosing body's
    // still-unconstrained integer before its U64 use.
    let source = "use_wide {n U64 -> U64: return n}\n\
        read {-> U64:\n value = 4294967296\n t #= [:[loop [1, 2] |x|:[x]]]\n return use_wide(value)\n}\n";
    parse_single_file_ast(source);
}

#[test]
fn inferred_const_loops_keep_declaration_defaults_and_reject_runtime_sources() {
    let source = "t #= [:[loop [1, 2147483648] |x|:[x]]]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0008",
        Some("invalid_number_literal.outside_fixed_scalar_range"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "2147483648", 10);
    let source = "read {items [I32]:\n t #= [:[loop items |x|:[x]]]\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.non_constant_reference_in_constant"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "items |", 5);
}

#[test]
fn empty_nested_row_completes_under_an_ordered_receiver() {
    let source = "rows #[[I32]] = [:[]]\nresult = rows\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let items = folded_collection(&ast, source);
    assert_eq!(items.len(), 1);
    let Some(ConstValuePayload::Collection(empty)) = ast.const_values.payload(items[0]) else {
        panic!("expected an empty completed row");
    };
    assert!(empty.is_empty());
}

#[test]
fn receiverless_empty_nested_collection_stays_ambiguous() {
    let failure = parse_single_file_ast_diagnostic("rows = [[]]\n");
    assert_ast_diagnostic(&failure, "MOTH-TYPE-0002", None);
}

#[test]
fn conflicting_nested_row_and_matrix_need_a_receiver() {
    let failure = parse_single_file_ast_diagnostic(
        "row #[I32] = [1]\nmatrix #[[I32]] = [[1]]\nmixed = [:[row][matrix]]\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.ordered_construction"),
    );
}

#[test]
fn ordered_row_stores_one_and_matrix_splices_under_nested_receiver() {
    let source = "\
row #[I32] = [1]
matrix #[[I32]] = [[2]]
mixed #[[I32]] = [:[row][matrix]]
result = mixed
";
    let (ast, _, _) = parse_single_file_ast(source);
    let items = folded_collection(&ast, source);
    assert_eq!(items.len(), 2);
    for (item, expected) in items.iter().zip([1_i64, 2]) {
        let Some(ConstValuePayload::Collection(row)) = ast.const_values.payload(*item) else {
            panic!("expected a nested row");
        };
        assert_i32_items(&ast.const_values, row, &[expected]);
    }
}

#[test]
fn ordered_fresh_heads_receive_the_element_shape() {
    let source = "rows #[[I32]] = [[1, 2]:[[3]]]\nresult = rows\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let [first, second] = folded_collection(&ast, source) else {
        panic!("expected two rows")
    };
    for (row, expected) in [(first, &[1, 2][..]), (second, &[3][..])] {
        let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*row) else {
            panic!("expected a row")
        };
        assert_i32_items(&ast.const_values, items, expected);
    }
    let source = "rows #[[U64]] = [[4294967296]:[[3]]]\nresult = rows\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let Some(ConstValuePayload::Collection(first)) =
        ast.const_values.payload(folded_collection(&ast, source)[0])
    else {
        panic!("expected a row")
    };
    assert!(
        matches!(first.as_slice(), [value] if matches!(ast.const_values.payload(*value), Some(ConstValuePayload::FixedScalar(value)) if *value == FixedScalarValue::unsigned(FixedScalar::U64, 4294967296).unwrap()))
    );
}

#[test]
fn capacity_does_not_change_receiverless_collection_element_evidence() {
    let source =
        "row #[I32] = [1]\nfixed #[3 I32] = [2]\nitems #= [:[row][fixed]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[1, 2]);
}

#[test]
fn fresh_ordered_body_operands_keep_context_through_groups() {
    for operand in ["[[1], [2]]", "([[1], [2]])"] {
        let source = format!("rows #[[I32]] = [:[{operand}]]\nresult = rows\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        let [first, second] = folded_collection(&ast, &source) else {
            panic!("expected two spliced rows")
        };
        for (row, value) in [(*first, 1), (*second, 2)] {
            let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(row) else {
                panic!("expected a row")
            };
            assert_i32_items(&ast.const_values, items, &[value]);
        }
    }
    let source = "items #[U64] = [:[([4294967296])]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let [item] = folded_collection(&ast, source) else {
        panic!("expected one member")
    };
    assert!(
        matches!(ast.const_values.payload(*item), Some(ConstValuePayload::FixedScalar(value))
        if *value == FixedScalarValue::unsigned(FixedScalar::U64, 4294967296).unwrap())
    );

    for operand in ["none", "(none)"] {
        let source = format!("items #[I32?] = [:[{operand}]]\nresult = items\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        let [item] = folded_collection(&ast, &source) else {
            panic!("expected one optional member")
        };
        assert!(matches!(
            ast.const_values.payload(*item),
            Some(ConstValuePayload::OptionNone)
        ));
    }
}

#[test]
fn ordered_heads_store_named_values_without_replaying_their_initializers() {
    let source = "make #{x I32 -> [I32]:\n    row [I32] = [:[x]]\n    values [I32] = [row:[2]]\n    return values\n}\n";
    assert_ast_diagnostic(
        &parse_single_file_ast_diagnostic(source),
        "MOTH-TYPE-0001",
        None,
    );

    let source = "make #{x I32 -> [[I32]]:\n    row ~[I32] = [:[x]]\n    ~row.push(9)\n    return [row:[[0]]]\n}\nrows #[[I32]] = make(5)\nresult = rows\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let [row, tail] = folded_collection(&ast, source) else {
        panic!("expected the named row and the body row")
    };
    let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*row) else {
        panic!("expected row content")
    };
    assert_i32_items(&ast.const_values, items, &[5, 9]);
    let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*tail) else {
        panic!("expected the second row")
    };
    assert_i32_items(&ast.const_values, items, &[0]);
}

#[test]
fn pending_slot_keeps_a_named_generic_result_in_its_numeric_family() {
    let source = "T = {}\nidentity {v T -> T: return v}\n\
                  take {v F32 -> F32: return v}\n\
                  run {-> I32:\n    value ~= 1.5\n    other = identity(1)\n    output = [[:[value][from]]:[other]]\n    seen = take(value)\n    return 1\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0052",
        Some("invalid_template_slot.argument_type_mismatch"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "other]", 5);
}

#[test]
fn pending_slot_entry_conflicts_use_the_direct_reference_in_source_order() {
    let program = |before: &str, entries: &str, after: &str| {
        format!(
            "take {{v U64 -> U64: return v}}\nsmall {{v I32 -> I32: return v}}\n\
             run {{-> I32:\n    value ~= 4294967296\n    other ~= 3\n    {before}\
             \n    output = [[:[value][from]]:[[{entries}]]]\n    {after}\n    return 1\n}}\n"
        )
    };
    for (source, first, second) in [
        (
            program(
                "seen = small(other)",
                "other, ..[]",
                "observed = take(value)",
            ),
            "other)",
            "other,",
        ),
        (
            program(
                "",
                "..[], other",
                "observed = take(value)\n    seen = small(other)",
            ),
            "other]",
            "other)",
        ),
        // The entry, not the later use that established its width, owns the witness.
        (
            program(
                "",
                "other, 3",
                "seen = small(other)\n    observed = take(value)",
            ),
            "other,",
            "other)",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, second, 5);
        let labels = ast_error_label_spans(diagnostic);
        assert_eq!(labels.len(), 1, "{source}");
        assert_inline_span_at_marker(labels[0], &source, first, 5);
    }

    // An independently typed fill cannot choose its receiver's width.
    let source = program("", "other, 3", "observed = take(other)");
    let failure = parse_single_file_ast_diagnostic(&source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0008",
        Some("invalid_number_literal.outside_fixed_scalar_range"),
    );
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        &source,
        "4294967296",
        10,
    );
}

#[test]
fn empty_rows_cannot_lend_a_sibling_type_back_to_the_slot_receiver() {
    for application in [
        "[[[[value]]:[from]]:[[[[]], [[wide]]]]]",
        "[[[[value]]:[from]]:[[[[wide]], [[]]]]]",
        "[[:[value][from]]:[[..[], wide]]]",
        "[[:[value][from]]:[[wide, ..[]]]]",
    ] {
        let program = |constraint: &str| {
            format!(
                "take {{v U64 -> U64: return v}}\nrun {{wide U64 -> I32:\n    value ~= 4294967296\n    output = {application}\n    {constraint}\n    return 1\n}}\n"
            )
        };
        let source = program("");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0008",
            Some("invalid_number_literal.outside_fixed_scalar_range"),
        );
        assert_inline_span_at_marker(
            ast_error_primary_span(diagnostic),
            &source,
            "4294967296",
            10,
        );
        parse_single_file_ast(&program("observed = take(value)"));
    }
}

#[test]
fn later_fresh_entries_resolve_an_ambiguous_ordered_splice() {
    for (type_name, literal, expected) in [
        (
            "U64",
            "4294967296",
            FixedScalarValue::unsigned(FixedScalar::U64, 4294967296).unwrap(),
        ),
        (
            "I64",
            "4294967296",
            FixedScalarValue::signed(FixedScalar::I64, 4294967296).unwrap(),
        ),
        (
            "Byte",
            "255",
            FixedScalarValue::unsigned(FixedScalar::Byte, 255).unwrap(),
        ),
        (
            "F32",
            "0.5",
            FixedScalarValue::binary_float(FixedScalar::F32, 0.5).unwrap(),
        ),
    ] {
        let matrix = format!("[[{literal}]]");
        let named = format!("matrix #[[{type_name}]] = {matrix}\n");
        for (declaration, operand) in [
            ("", matrix.clone()),
            ("", format!("({matrix})")),
            (&*named, "matrix".to_owned()),
        ] {
            let source = format!(
                "{declaration}items #[[[{type_name}]]] = [:[[[], {operand}]]]\nresult = items\n"
            );
            assert_first_empty_then_one_member(&source, expected);
        }
    }
}

#[track_caller]
fn assert_first_empty_then_one_member(source: &str, expected: FixedScalarValue) {
    let (ast, _, _) = parse_single_file_ast(source);
    let [empty, populated] = folded_collection(&ast, source) else {
        panic!("expected two matrices")
    };
    assert!(
        matches!(ast.const_values.payload(*empty), Some(ConstValuePayload::Collection(rows)) if rows.is_empty())
    );
    let Some(ConstValuePayload::Collection(rows)) = ast.const_values.payload(*populated) else {
        panic!("expected matrix")
    };
    let [row] = rows.as_slice() else {
        panic!("expected one row")
    };
    let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*row) else {
        panic!("expected row")
    };
    let [item] = items.as_slice() else {
        panic!("expected one wide member")
    };
    assert!(
        matches!(ast.const_values.payload(*item), Some(ConstValuePayload::FixedScalar(value))
        if *value == expected)
    );
}

#[test]
fn ordered_brackets_do_not_constrain_postfix_literal_receivers() {
    for operand in ["[true].length()", "([true]).length()"] {
        let source = format!(
            "make #{{ -> [I32]: return [:[{operand}]] }}\nitems #[I32] = make()\nresult = items\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[1]);
    }
}

#[test]
fn receiverless_constructions_validate_inactive_authored_evidence() {
    let source =
        "row #[I32] = [1]\nmatrix #[[I32]] = [[2]]\nresult #= [:[row][if false:[matrix]]]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.ordered_construction"),
    );
    assert_eq!(ast_error_label_spans(diagnostic).len(), 1);
    assert!(ast_first_error_rendered_message(&failure).contains("do not share one element type"));

    let source = "fail #{value I32 -> I32: return 3 // value }\nmake #{ -> [I32]:\n    local_items = [:[if false:[fail(0)]][7]]\n    return local_items\n}\nitems #= make()\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[7]);
}

#[test]
fn receiverless_ordinary_head_and_body_share_evidence() {
    let source = "wide #U64 = 8\nitems #= [1:[wide]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let [first, last] = folded_collection(&ast, source) else {
        panic!("expected a head and body contribution");
    };
    for (&item, expected) in [(first, 1), (last, 8)] {
        let expected = FixedScalarValue::unsigned(FixedScalar::U64, expected).unwrap();
        assert!(
            matches!(ast.const_values.payload(item), Some(ConstValuePayload::FixedScalar(actual)) if *actual == expected)
        );
    }
}

#[test]
fn receiverless_splices_join_numeric_literals_before_defaulting() {
    for (entries, expected) in [
        ("[[3, 2.5]]", [3.0, 2.5]),
        ("[loop [3, 2.5] |x|:[x]]", [3.0, 2.5]),
        ("[[2.5, 3]]", [2.5, 3.0]),
        ("[([3, 2.5])]", [3.0, 2.5]),
        ("[(([3, 2.5]))]", [3.0, 2.5]),
        ("[[3]][[2.5]]", [3.0, 2.5]),
        ("[[2.5]][[3]]", [2.5, 3.0]),
        ("[[n, 2.5]]", [3.0, 2.5]),
        ("[[n + 1, 2.5]]", [4.0, 2.5]),
        ("[[2.5, n]]", [2.5, 3.0]),
    ] {
        let source = format!("n #F64 = 3\nitems #= [:{entries}]\nresult = items\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        let items = folded_collection(&ast, &source);
        assert_eq!(items.len(), expected.len());
        for (&item, expected) in items.iter().zip(expected) {
            let Some(ConstValuePayload::FixedScalar(value)) = ast.const_values.payload(item) else {
                panic!("expected a numeric member in {source}");
            };
            assert_eq!(value.as_f64(), Some(expected), "{source}");
        }
    }
}

#[test]
fn receiverless_rows_complete_empty_siblings_and_late_numeric_peers() {
    for (entries, expected) in [("row, [1]", [8, 1]), ("[1], row", [1, 8])] {
        let source = format!("row #[I32] = [8]\nitems #= [:[[{entries}]]]\nresult = items\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        let rows = folded_collection(&ast, &source);
        assert_eq!(rows.len(), expected.len());
        for (&row, value) in rows.iter().zip(expected) {
            let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(row) else {
                panic!("expected nested row")
            };
            assert_i32_items(&ast.const_values, items, &[value]);
        }
    }
    let source = "items #= [:[[[], [1]]]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let [empty, row] = folded_collection(&ast, source) else {
        panic!("expected two rows")
    };
    let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*empty) else {
        panic!("expected empty row")
    };
    assert!(items.is_empty());
    let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*row) else {
        panic!("expected populated row")
    };
    assert_i32_items(&ast.const_values, items, &[1]);
    parse_single_file_ast(
        "take {v U64 -> U64: return v}\nrun {-> [U64]:\nvalue ~= 1\noutput = [:[value][[4294967296]]]\nobserved = take(value)\nreturn output\n}",
    );
}

#[test]
fn receiverless_nested_control_uses_sibling_numeric_evidence() {
    for (operand, first_value) in [("[if true:[1]]", 1), ("[[4294967296]]", 4294967296)] {
        let source = &format!("wide #[U64] = [8]\nitems #= [:{operand}[wide]]\nresult = items\n");
        let (ast, _, _) = parse_single_file_ast(source);
        let [first, second] = folded_collection(&ast, source) else {
            panic!("expected both authored contributions");
        };
        for (&item, expected) in [(first, first_value), (second, 8)] {
            let expected = FixedScalarValue::unsigned(FixedScalar::U64, expected).unwrap();
            assert!(
                matches!(ast.const_values.payload(item), Some(ConstValuePayload::FixedScalar(actual)) if *actual == expected)
            );
        }
    }
}

#[test]
fn shared_control_spread_conflicts_with_authored_siblings_even_when_inactive() {
    for source in [
        "row #[4 I64] = [5, 6]\nitems #= [:[..row, if true:[1]][false]]\n",
        "row #[4 I64] = [5, 6]\nitems #= [:[..row, if false:[1]][false]]\n",
        "row #[4 I64] = [5, 6]\nmake {selected Bool -> [Bool]:\n    items = [:[..row, if selected:[1]][false]]\n    return items\n}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.ordered_construction"),
        );
        assert!(
            ast_first_error_rendered_message(&failure).contains("do not share one element type")
        );
    }
}

#[test]
fn an_inactive_wrapped_control_still_checks_the_text_prefix() {
    for source in [
        "card #= [:<p>[from]</p>]\nout #= [:[false, card, if false:[7]]]\n",
        "card #= [:<p>[from]</p>]\ncheck {n I32 -> Bool: return false }\nf {:\n    n = 3\n    out = [:[check(n), card, if false:[7]]]\n}\n",
    ] {
        let error = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &error,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.unsupported_type_in_template_head"),
        );
    }
}

#[test]
fn mixed_prefixes_without_a_wrapper_remain_conflicting() {
    for source in [
        "out #= ['x', \"prefix\":[5]]\n",
        "out #= [\"prefix\", 'x':[5]]\n",
    ] {
        let error = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &error,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.ordered_construction"),
        );
    }
}

#[test]
fn ready_and_deferred_contributions_report_the_later_authored_conflict() {
    for (expression, earlier, earlier_length, later, length) in [
        ("[:[if false:[n]][false]]", "n]][false", 1, "false]]", 5),
        ("[:[[n]][matrix]]", "[n]][matrix", 1, "matrix]]", 6),
        ("[wide, ..[n]:[true]]", "wide, ..", 4, "true]]", 4),
    ] {
        for (parameter, declaration) in [("n I64", ""), ("", "n = 3\n    ")] {
            let source = format!(
                "wide #I64 = 7\nmatrix #[[I64]] = [[7]]\nf {{{parameter}:\n    {declaration}out = {expression}\n    take(n)\n}}\ntake {{n I64:}}\n"
            );
            let error = parse_single_file_ast_diagnostic(&source);
            let (code, reason) = if expression.contains("..") {
                ("MOTH-TYPE-0001", None)
            } else {
                (
                    "MOTH-SYNTAX-0022",
                    Some("invalid_template_structure.ordered_construction"),
                )
            };
            let diagnostic = assert_ast_diagnostic(&error, code, reason);
            assert_inline_span_at_marker(
                ast_error_primary_span(diagnostic),
                &source,
                later,
                length,
            );
            let labels = ast_error_label_spans(diagnostic);
            assert_eq!(labels.len(), 1);
            assert_inline_span_at_marker(labels[0], &source, earlier, earlier_length);
        }
    }
}

#[test]
fn inferred_conflicts_precede_later_operand_failures_and_respect_local_constraints() {
    for (expression, earlier, earlier_len, later, later_len) in [
        ("[:[true][wide][load(n)]]", "true][wide", 4, "wide][load", 4),
        ("[:[wide][n][true]]", "wide][n", 4, "n][true", 1),
    ] {
        for (parameter, declaration) in [("n I32", ""), ("", "n = 3\n    ")] {
            let source = format!(
                "Fault = ( detail I32 )\nload {{n I32 -> I64, Fault!: return! Fault(n) }}\nwide #I64 = 7\nneed {{n I32:}}\nf {{{parameter}:\n    {declaration}out = {expression}\n    need(n)\n}}\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-SYNTAX-0022",
                Some("invalid_template_structure.ordered_construction"),
            );
            assert_inline_span_at_marker(
                ast_error_primary_span(diagnostic),
                &source,
                later,
                later_len,
            );
            let labels = ast_error_label_spans(diagnostic);
            assert_eq!(labels.len(), 1);
            assert_inline_span_at_marker(labels[0], &source, earlier, earlier_len);
        }
    }
}

#[test]
fn open_sibling_origins_keep_distinct_explicit_receivers() {
    for (parameters, declarations) in [("n I32, m I64", ""), ("", "n = 3\n    m = 4\n    ")] {
        let source = format!(
            "take32 {{n I32:}}\ntake64 {{n I64:}}\nf {{{parameters}:\n    {declarations}out = [:[n][m]]\n    take32(n)\n    take64(m)\n}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.ordered_construction"),
        );
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, "m]]", 1);
        assert_inline_span_at_marker(ast_error_label_spans(diagnostic)[0], &source, "n][m", 1);
    }
}

#[test]
fn both_operand_states_reject_ordered_values_in_text() {
    for (parameter, declaration) in [("n I64", ""), ("", "n = 3\n    ")] {
        for expression in ["[:value [[..[:[n]]]]]", "[card:[[..[:[n]]]]]"] {
            let source = format!(
                "card #= [:<p>[from]</p>]\nf {{{parameter}:\n    {declaration}out = {expression}\n    take(n)\n}}\ntake {{n I64:}}\n"
            );
            let error = parse_single_file_ast_diagnostic(&source);
            assert_ast_diagnostic(
                &error,
                "MOTH-SYNTAX-0022",
                Some("invalid_template_structure.unsupported_type_in_template_head"),
            );
            assert!(ast_first_error_rendered_message(&error).contains("[I64]"));
        }
    }
}

#[test]
fn inferred_receivers_do_not_retype_named_arithmetic() {
    for expression in [
        "[wide:[n + 1]]",
        "[:[wide][(n + 1)]]",
        "[:[n + 1][wide]]",
        "[n + 1:[wide]]",
        "[:[wide][if false:[n * 2]]]",
    ] {
        for (parameter, declaration) in [("n I32", ""), ("", "n = 3\n    ")] {
            let source = format!(
                "wide #I64 = 7\nneed {{n I32:}}\nf {{{parameter}:\n    {declaration}out = {expression}\n    need(n)\n}}\n"
            );
            let error = parse_single_file_ast_diagnostic(&source);
            assert_ast_diagnostic(
                &error,
                "MOTH-SYNTAX-0022",
                Some("invalid_template_structure.ordered_construction"),
            );
            assert!(
                ast_first_error_rendered_message(&error).contains("do not share one element type")
            );
        }
    }
}

#[test]
fn bare_postfix_has_the_same_boundary_for_ready_and_deferred_templates() {
    for (parameter, binding, operand) in
        [("", "", "3"), ("n I32", "", "n"), ("", "n = 3\n    ", "n")]
    {
        let source = format!(
            "f {{{parameter} -> I32:\n    {binding}len = [:[{operand}]].length()\n    return len\n}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
        assert!(ast_first_error_rendered_message(&failure).contains("Unexpected token `.`"));
    }
    parse_single_file_ast("f { -> I32:\n    n = 3\n    return ([:[n]]).length()\n}\n");
}

#[test]
fn a_typed_call_catch_checks_the_whole_newly_inferred_construction_argument() {
    let source = "Failure = ( message String )\npick {value I32 -> I32, Failure!: return value }\nobserve {step I32 -> I32:\n    limit = 3\n    return pick(([7:[step + limit]]).length()) catch then 99\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.custom_error_mixed_with_implicit_failure"),
    );
}

#[test]
fn ordered_optional_contributions_can_splice_fresh_and_named_sources() {
    for (declaration, contribution) in [
        ("", "[none, none]"),
        ("row #[I32?] = [none, none]\n", "row"),
        ("row #[3 I32?] = [none, none]\n", "row"),
    ] {
        let source = format!("{declaration}items #[I32?] = [:[{contribution}]]\nresult = items\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        let [first, second] = folded_collection(&ast, &source) else {
            panic!("expected two optional members")
        };
        for item in [first, second] {
            assert!(matches!(
                ast.const_values.payload(*item),
                Some(ConstValuePayload::OptionNone)
            ));
        }
    }
}

#[test]
fn ordered_fresh_entries_take_the_typed_result_of_copies_and_calls() {
    for construction in [
        "[copy row]",
        "[:[[copy row]]]",
        "[:[[(copy row)]]]",
        "[:[[read_row()]]]",
    ] {
        let source = format!(
            "read_row #{{ -> [I32]: return [1] }}\nmake #{{ -> [[I32]]:\n    row [I32] = [1]\n    return {construction}\n}}\nitems #[[I32]] = make()\nresult = items\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        let [row] = folded_collection(&ast, &source) else {
            panic!("expected one copied row")
        };
        let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*row) else {
            panic!("expected row")
        };
        assert_i32_items(&ast.const_values, items, &[1]);
    }
}

#[test]
fn ambiguous_empty_ordered_bracket_names_the_type_annotation_repair() {
    let failure = parse_single_file_ast_diagnostic("rows #[[I32]] = [:[[]]]\n");
    assert!(ast_first_error_rendered_message(&failure).contains("Add an explicit type annotation"));

    let source = "row #[I32] = []\nrows #[[I32]] = [:[row]]\nresult = rows\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let [row] = folded_collection(&ast, source) else {
        panic!("expected one empty row")
    };
    assert!(
        matches!(ast.const_values.payload(*row), Some(ConstValuePayload::Collection(items)) if items.is_empty())
    );
}

#[test]
fn grouped_empty_ordered_entry_waits_for_its_sibling() {
    let source = "items #[[[U64]]] = [:[[([]), [[4294967296]]]]]\nresult = items\n";
    assert_first_empty_then_one_member(
        source,
        FixedScalarValue::unsigned(FixedScalar::U64, 4294967296).unwrap(),
    );
}

#[test]
fn bare_row_selects_the_optional_splice_candidate_in_either_order() {
    for (construction, present_index) in [
        ("[:[[[1], none]]]", 0),
        ("[:[[none, [1]]]]", 1),
        ("[[1], none]", 0),
    ] {
        let source = format!("items #[[I32]?] = {construction}\nresult = items\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        let items = folded_collection(&ast, &source);
        assert_eq!(items.len(), 2);
        assert!(matches!(
            ast.const_values.payload(items[1 - present_index]),
            Some(ConstValuePayload::OptionNone)
        ));
        let Some(ConstValuePayload::OptionSome(row)) =
            ast.const_values.payload(items[present_index])
        else {
            panic!("expected an optional row");
        };
        let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*row) else {
            panic!("expected the present row");
        };
        assert_i32_items(&ast.const_values, items, &[1]);
    }
}

#[test]
fn empty_inline_list_in_string_slot_contributes_zero_items() {
    for (source, expected_len) in [
        (
            "w #[String] = [:[from]]\nitems #= [w, []]\nresult = items\n",
            0,
        ),
        (
            "w #[String] = [:[from k]]\nitems #= [w:[in k, []]]\nresult = items\n",
            0,
        ),
        (
            "w #[String] = [:[from]]\nitems #= [w:[]]\nresult = items\n",
            0,
        ),
        (
            "w #[String] = [:[from]]\nitems #= [w:[\"\"]]\nresult = items\n",
            1,
        ),
        (
            "w #[I32] = [:[from]]\nitems #= [w, []]\nresult = items\n",
            0,
        ),
        (
            "w #[[I32]] = [:[from]]\nitems #= [w, []]\nresult = items\n",
            1,
        ),
    ] {
        let (ast, _, strings) = parse_single_file_ast(source);
        let items = folded_collection(&ast, source);
        assert_eq!(items.len(), expected_len, "{source}");
        if expected_len == 1 && source.contains("[String]") {
            let Some(ConstValuePayload::String(ConstStringValue::Text(text))) =
                ast.const_values.payload(items[0])
            else {
                panic!("expected one empty String in {source}");
            };
            assert_eq!(strings.resolve(*text), "", "{source}");
        }
    }
}
