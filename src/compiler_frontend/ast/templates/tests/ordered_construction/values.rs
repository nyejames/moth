//! Folded ordered values, live references, effects and nested membership.

use super::*;

#[test]
fn typed_ordered_construction_folds_i32_children() {
    let source = "numbers #[I32] = [:[0][1][2]]\nresult = numbers\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let items = folded_collection(&ast, source);
    assert_i32_items(&ast.const_values, items, &[0, 1, 2]);
}

#[test]
fn const_call_receiver_reaches_structural_brackets() {
    let source = "capture #{items [I32] -> I32: return items.length() }\ncount #I32 = capture([:[1]])\nresult = count\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(folded_result_i32(&ast), i32_value(1));
}

#[test]
fn live_const_length_observes_an_ordered_construction() {
    let source = "\
observe #{values [I32] -> I32:
    return values.length()
}
numbers #[I32] = [:[0][1][2]]
count #I32 = observe(numbers)
result = count
";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(folded_result_i32(&ast), i32_value(3));
}

#[test]
fn scalar_and_collection_children_keep_distinct_roles() {
    let source = "row #[I32] = [1, 2]\nnumbers #[I32] = [:[0][row]]\nresult = numbers\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let items = folded_collection(&ast, source);
    assert_i32_items(&ast.const_values, items, &[0, 1, 2]);
}

#[test]
fn absent_branch_contributes_no_row() {
    let source = "rows #[[I32]] = [if false: [:[1]]]\nresult = rows\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let items = folded_collection(&ast, source);
    assert!(items.is_empty());
}

#[test]
fn live_const_get_observes_an_ordered_construction() {
    let source = "\
observe #{values [I32] -> I32:
    return values.get(1) catch {
        then 0
    }
}
numbers #[I32] = [:[0][1][2]]
count #I32 = observe(numbers)
result = count
";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(folded_result_i32(&ast), i32_value(1));
}

#[test]
fn live_const_repeated_references_observe_the_same_ordered_construction() {
    let source = "\
observe #{values [I32] -> I32:
    first = values.length()
    second = values.length()
    return first + second
}
numbers #[I32] = [:[0][1][2]]
count #I32 = observe(numbers)
result = count
";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(folded_result_i32(&ast), i32_value(6));
}

#[test]
fn live_const_stale_reference_after_mutation_is_diagnosed() {
    let failure = parse_single_file_ast_diagnostic(
        "\
invalid #{input [I32] -> I32:
    holder ~= input
    alias = holder
    ~holder.push(9)
    return alias.length()
}
numbers #[I32] = [:[0][1]]
result #I32 = invalid(numbers)
",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-BORROW-0007",
        Some("invalid_mutable_access.immutable_place"),
    );
}

#[test]
fn byte_and_u64_leaves_fold() {
    let source = "bytes #[Byte] = [:[0][1]]\nresult = bytes\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let items = folded_collection(&ast, source);
    assert_eq!(items.len(), 2);
    let NodeKind::VariableDeclaration(result) = &start_function_body(&ast)[0].kind else {
        panic!("expected result");
    };
    let type_id = expression_view(&ast, result.value.initializer().unwrap())
        .value_type_id()
        .unwrap();
    assert_eq!(
        ast.type_environment.collection_element_type(type_id),
        Some(builtin_type_ids::fixed_scalar(FixedScalar::Byte)),
    );
}

#[test]
fn u64_leaves_fold_under_an_ordered_receiver() {
    let source = "numbers #[U64] = [:[0][1]]\nresult = numbers\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let items = folded_collection(&ast, source);
    assert_eq!(items.len(), 2);
    let NodeKind::VariableDeclaration(result) = &start_function_body(&ast)[0].kind else {
        panic!("expected result");
    };
    let type_id = expression_view(&ast, result.value.initializer().unwrap())
        .value_type_id()
        .unwrap();
    assert_eq!(
        ast.type_environment.collection_element_type(type_id),
        Some(builtin_type_ids::fixed_scalar(FixedScalar::U64)),
    );
}

#[test]
fn const_loop_rows_fold_nested_i32_pairs() {
    let source = "rows #[[I32]] = [loop 0 to 3 |i|:[:[i][i + 1]]]\nresult = rows\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let items = folded_collection(&ast, source);
    assert_eq!(items.len(), 3);
    for (index, row) in items.iter().enumerate() {
        let Some(ConstValuePayload::Collection(pair)) = ast.const_values.payload(*row) else {
            panic!("expected a folded row");
        };
        let i = index as i64;
        assert_i32_items(&ast.const_values, pair, &[i, i + 1]);
    }
}

#[test]
fn ordered_string_construction_publishes_a_const_collection() {
    let source = "hello #String = \"hello\"\nworld #String = \"world\"\nlabels #[String] = [:[hello][world]]\nresult = labels\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let items = folded_collection(&ast, source);
    assert_eq!(items.len(), 2);
    for item in items {
        assert!(matches!(
            ast.const_values.payload(*item),
            Some(ConstValuePayload::String(_))
        ));
    }
}

#[test]
fn ordered_body_checks_every_authored_contribution() {
    for source in [
        "row #[I32] = [1, 2]\nflat #[I32] = [row:[3]]\n",
        "row #[Bool] = [true]\nflat #[I32] = [:[row]]\n",
        "wrong #[I32] = [if false:[true]]\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    }
    for body in ["[if false:[1]]", "[loop 0 to 0 |i|:[i]]"] {
        let source = format!("rows #[[I32]] = [:{body}]\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    }
}

#[test]
fn ordered_controls_keep_head_items_and_splice_selected_membership() {
    let source = "row #[I32] = [1, 2]\nresult_values #[I32] = [9, loop 0 to 2 |i|:[row]]\nresult = result_values\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, source),
        &[9, 1, 2, 1, 2],
    );

    for (body, expected) in [
        ("[if true:[row][row]]", &[1, 1][..]),
        ("[if true:[:[1]][:[2]]]", &[1, 2][..]),
        ("[if false:[row]]", &[][..]),
        ("[if false:[[1]]]", &[][..]),
        ("[loop 0 to 0 |i|:[row]]", &[][..]),
    ] {
        let source = format!("row #[I32] = [1]\nrows #[[I32]] = [:{body}]\nresult = rows\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        let rows = folded_collection(&ast, &source);
        assert_eq!(rows.len(), expected.len(), "{body}");
        for (&id, &expected) in rows.iter().zip(expected) {
            let Some(ConstValuePayload::Collection(row)) = ast.const_values.payload(id) else {
                panic!("expected a row for {body}");
            };
            assert_i32_items(&ast.const_values, row, &[expected]);
        }
    }
}

#[test]
fn ordered_layout_does_not_contribute_and_fresh_brackets_use_the_receiver() {
    for body in [
        ":[1] [2]",
        ":\n    [1]\n    [2]\n",
        ":[[1, 2]]",
        "if true:[row]",
    ] {
        let source = format!("row #[I32] = [1, 2]\nnumbers #[I32] = [{body}]\nresult = numbers\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[1, 2]);
    }
    let source = "values #[U64] = [:[[4294967296]]]\nresult = values\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let items = folded_collection(&ast, source);
    assert!(
        matches!(items, [item] if matches!(ast.const_values.payload(*item), Some(ConstValuePayload::FixedScalar(value)) if *value == FixedScalarValue::unsigned(FixedScalar::U64, 4294967296).unwrap()))
    );
}

#[test]
fn independent_text_children_complete_before_becoming_members() {
    for (body, expected) in [
        ("[$raw:hello]", "hello"),
        ("[:hello]", "hello"),
        ("[$md:[3]]", "3"),
    ] {
        let source = format!("words #[String] = [:{body}]\nresult = words\n");
        let (ast, _, strings) = parse_single_file_ast(&source);
        let items = folded_collection(&ast, &source);
        let [item] = items else {
            panic!("expected one string for {body}, got {items:?}");
        };
        let payload = ast.const_values.payload(*item);
        let Some(ConstValuePayload::String(
            crate::compiler_frontend::ast::const_values::store::ConstStringValue::Text(text),
        )) = payload
        else {
            panic!("expected plain text for {body}, got {payload:?}");
        };
        assert_eq!(strings.resolve(*text).trim(), expected, "{body}");
    }
}

#[test]
fn required_const_returns_and_observes_an_ordered_local() {
    let source = "\
build #{x I32 -> [I32]: return [:[x]] }
observe #{x I32 -> I32:
    values ~[I32] = [:[x][x + 1]]
    ~values.push(9)
    item = values.get(1) catch { then 0 }
    return values.length() + item
}
built #[I32] = build(4)
count #I32 = observe(4)
result = count
";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(folded_result_i32(&ast), i32_value(8));
}

#[test]
fn required_ordered_construction_shares_a_live_row_like_a_value_bracket() {
    for construction in ["[row]", "[:[row]]"] {
        let source = format!(
            "\
observe #{{x I32 -> I32:
    row ~[I32] = [x]
    rows [[I32]] = {construction}
    ~row.push(9)
    retained = rows.get(0) catch {{ then [0] }}
    return retained.length()
}}
count #I32 = observe(4)
result = count
"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-BORROW-0010",
            Some("invalid_const_access.invalidated_reference"),
        );
    }
}

#[test]
fn retained_ordered_expressions_preserve_membership() {
    for (body, expected) in [
        ("[:[sum]]", &[3][..]),
        ("[sum:[x]]", &[3, 5][..]),
        ("[loop [x, x + 1] |v|:[1]]", &[1, 1][..]),
        ("[if enabled:[x]]", &[5][..]),
        ("[loop 0 to sum |i|:[x]]", &[5, 5, 5][..]),
    ] {
        let source = format!(
            "make #{{x I32 -> [I32]:\n    sum = 1 + 2\n    enabled = sum is 3\n    return {body}\n}}\nvalues #[I32] = make(5)\nresult = values\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(
            &ast.const_values,
            folded_collection(&ast, &source),
            expected,
        );
    }
}

#[test]
fn completed_empty_text_children_are_members() {
    for (body, expected) in [
        ("[$md:[if false:never]]", &[""][..]),
        ("[$raw:[$note:skip]][\"second\"]", &["", "second"][..]),
    ] {
        let source = format!("words #[String] = [:{body}]\nresult = words\n");
        let (ast, _, strings) = parse_single_file_ast(&source);
        let members = folded_collection(&ast, &source);
        assert_eq!(members.len(), expected.len());
        for (&member, &text) in members.iter().zip(expected) {
            let Some(ConstValuePayload::String(
                crate::compiler_frontend::ast::const_values::store::ConstStringValue::Text(id),
            )) = ast.const_values.payload(member)
            else {
                panic!("expected a string member")
            };
            assert_eq!(strings.resolve(*id), text);
        }
    }
}

#[test]
fn splicing_owned_items_does_not_retain_the_source_edge() {
    for mutation in ["~source.push(9)", "~source.set(0, 9) catch { return 0 }"] {
        let source = format!(
            "observe #{{ -> I32:\n    source ~[I32] = [1, 2]\n    values [I32] = [:[source]]\n    {mutation}\n    return values.get(0) catch {{ then 0 }}\n}}\nvalue #I32 = observe()\nresult = value\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(folded_result_i32(&ast), i32_value(1));
    }
}

#[test]
fn construction_contributions_share_the_enclosing_catch() {
    for construction in [
        "[~calls.remove(0), blocker.get(index), ~calls.remove(0)]",
        "[..seed, ~calls.remove(0), blocker.get(index), ~calls.remove(0)]",
        "[..seed, ~calls.remove(0):[blocker.get(index)][~calls.remove(0)]]",
        "[:[~calls.remove(0)][blocker.get(index)][~calls.remove(0)]]",
        "[..seed, ~calls.remove(0), ..rows.get(index), ~calls.remove(0)]",
        "([:[~calls.remove(0)][blocker.get(index)][~calls.remove(0)]])",
        "[..seed, ~calls.remove(0):[loop 0 to 3 |i|:[blocker.get(index)]][~calls.remove(0)]]",
        "[..seed, ~calls.remove(0):[if true:[blocker.get(index)]][~calls.remove(0)]]",
        "[..seed, ~calls.remove(0):[if flags.get(index):[~calls.remove(0)]]]",
    ] {
        let source = format!(
            "observe #{{index I32 -> I32:\n    seed [I32] = [5]\n    blocker [I32] = [3]\n    rows [[I32]] = [[3]]\n    flags [Bool] = [true]\n    calls ~[I32] = [1, 2]\n    values [I32] = {construction} catch then [99]\n    first = values.get(0) catch then 0\n    return calls.length() * 1000 + values.length() * 100 + first\n}}\n\
             value #I32 = observe(9)\nresult = value\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(folded_result_i32(&ast), i32_value(1199), "{construction}");
        let source = source.replace("catch then [99]", "catch { return calls.length() + 6 }");
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(folded_result_i32(&ast), i32_value(7), "{construction}");
    }
}

#[test]
fn retained_numeric_template_catch_reports_missing_failure_facts() {
    // See "Deferred numeric template contributions do not reach an enclosing `catch`"
    // in docs/bug-reports.md. The ordinary bracket retains its whole protected fragment.
    let ordered = "observe #{ -> I32:\n    source = [1, 2]\n    values [I32] = [:[source.get(9)][2]] catch { return 7 }\n    return values.length()\n}\nvalue #I32 = observe()\nresult = value\n";
    let ordinary = ordered.replace("[:[source.get(9)][2]]", "[source.get(9), 2]");
    let (ast, _, _) = parse_single_file_ast(&ordinary);
    assert_eq!(folded_result_i32(&ast), i32_value(7));
    let failure = parse_single_file_ast_diagnostic(ordered);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.catch_on_non_fallible"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), ordered, "catch", 5);
}

#[test]
fn text_contributions_share_the_enclosing_catch() {
    for construction in [
        "[:[source.get(9)]]",
        "([:[source.get(9)]])",
        "[..source.get(9):tail]",
        "[..source.get(9)]",
    ] {
        let source = format!(
            "observe #{{ -> String:\n    source [String] = [\"original\"]\n    text String = {construction} catch {{ return \"x\" }}\n    return text\n}}\nvalue #String = observe()\nresult = value\n"
        );
        assert_folded_text_result(&source, "x");
    }
}

#[test]
fn ordered_const_copy_preserves_its_independent_row() {
    for construction in ["[copy source]", "[:[copy source]]"] {
        let source = format!(
            "observe #{{ -> I32:\n    source ~[I32] = [1, 2]\n    values [[I32]] = {construction}\n    ~source.push(9)\n    row = values.get(0) catch {{ then [0] }}\n    return row.length()\n}}\nvalue #I32 = observe()\nresult = value\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(folded_result_i32(&ast), i32_value(2), "{construction}");
    }
}

#[test]
fn ordered_const_functions_read_module_constants_and_const_record_fields() {
    for (declaration, operand) in [
        ("row #[I32] = [1, 2]\n", "row"),
        ("Box = (items [I32])\nbox #Box = Box([1, 2])\n", "box.items"),
    ] {
        let source = format!(
            "{declaration}make #{{ -> [[I32]]: return [{operand}:[[0]]] }}\nitems #[[I32]] = make()\nresult = items\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        let [head, tail] = folded_collection(&ast, &source) else {
            panic!("expected two rows")
        };
        for (row, expected) in [(head, &[1, 2][..]), (tail, &[0][..])] {
            let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*row) else {
                panic!("expected row")
            };
            assert_i32_items(&ast.const_values, items, expected);
        }
    }
}

#[test]
fn eager_ordered_loop_ingests_rows_after_substituting_the_counter() {
    let source = "rows #[[I32]] = [loop 0 to 2 |i|:[[i, i + 1]]]\nresult = rows\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let [first, second] = folded_collection(&ast, source) else {
        panic!("expected one row per iteration");
    };
    for (row, expected) in [(first, [0, 1]), (second, [1, 2])] {
        let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*row) else {
            panic!("expected a stored row, not its spliced fields");
        };
        assert_i32_items(&ast.const_values, items, &expected);
    }
}

#[test]
fn eager_ordered_head_and_body_ingest_record_constructors() {
    let source = "Item = (value I32)\nitems #[Item] = [Item(4):[Item(5)]]\nresult = items\n";
    assert_folded_record_values(source, &[4, 5]);
}

#[test]
fn eager_ordered_loop_ingests_a_custom_type_list() {
    let source = "Item = (value I32)\nitems #[Item] = [loop 0 to 2 |i|:[[Item(i), Item(i + 10)]]]\nresult = items\n";
    assert_folded_record_values(source, &[0, 10, 1, 11]);
}

#[track_caller]
fn assert_folded_record_values(source: &str, expected: &[i64]) {
    let (ast, _, _) = parse_single_file_ast(source);
    let items = folded_collection(&ast, source);
    assert_eq!(items.len(), expected.len());
    for (item, value) in items.iter().zip(expected) {
        let Some(ConstValuePayload::Record(fields)) = ast.const_values.payload(*item) else {
            panic!("expected a folded Item");
        };
        let [field] = fields.as_slice() else {
            panic!("expected Item.value");
        };
        assert_i32_items(&ast.const_values, &[field.value], &[*value]);
    }
}

#[test]
fn eager_aggregate_folds_nested_text_with_the_selected_loop_binding() {
    let source = "rows #[[String]] = [loop 0 to 2 |i|:[[[$html:[i]], [:x]]]]\nresult = rows\n";
    let (ast, _, strings) = parse_single_file_ast(source);
    let [first, second] = folded_collection(&ast, source) else {
        panic!("expected two rows");
    };
    for (row, expected) in [(first, "0"), (second, "1")] {
        let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*row) else {
            panic!("expected a String row");
        };
        let [first, second] = items.as_slice() else {
            panic!("expected both strings in the row");
        };
        for (item, expected) in [(first, expected), (second, "x")] {
            let Some(ConstValuePayload::String(ConstStringValue::Text(text))) =
                ast.const_values.payload(*item)
            else {
                panic!("expected a folded Text child");
            };
            assert_eq!(strings.resolve(*text), expected);
        }
    }
}

#[test]
fn const_text_loop_counts_scalars_within_the_default_step_budget() {
    let source = format!(
        "count #{{source String -> I32:\n    total ~I32 = 0\n    loop source |ch| {{\n        if ch is '🙂' {{\n            ~total += 1\n        }}\n    }}\n    return total\n}}\nresult #I32 = count(\"{}\")\nvalue = result\n",
        "é🙂".repeat(750)
    );
    let (ast, _, _) = parse_single_file_ast(&source);
    assert_eq!(folded_result_i32(&ast), i32_value(750));
}

#[test]
fn eager_ordered_loop_rows_read_resolved_module_constants() {
    for construction in ["[[a, b], [a, b]]", "[loop 0 to 2 |i|:[[a, b]]]"] {
        let source =
            format!("a #I32 = 4\nb #I32 = 5\nrows #[[I32]] = {construction}\nresult = rows\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        let [first, second] = folded_collection(&ast, &source) else {
            panic!("expected two rows");
        };
        for row in [first, second] {
            let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*row) else {
                panic!("expected the folded row");
            };
            assert_i32_items(&ast.const_values, items, &[4, 5]);
        }
    }
}
