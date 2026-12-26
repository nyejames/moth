//! Bounds for emitted text, characters and structural members.

use super::*;

#[test]
fn deferred_capacity_uses_selected_rows_and_reusable_prefixes() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let source = format!(
            "{methods}one #{{-> [2 I32]: return [1]}}\n\
            off #{{-> Bool: return false}}\n\
            label #{{-> String: return \"é\"}}\n\
            items #[1 I32] = [:[one()][if off():[2][3]]]\n\
            rows #[[1 Char]] = [:[:[label()]]]\n\
            frame #[2 Char] = [:[label()][from]]\n\
            a #[2 Char] = [frame:a]\nb #[2 Char] = [frame:b]\n\
            result = items\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[1]);
        assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 4);
        for bad in [
            source.replace("frame:a", "frame:ab"),
            source.replace("[:[:[label()]]]", "[:[:[label()][label()]]]"),
            source.replace("false", "true"),
        ] {
            let failure = parse_single_file_ast_diagnostic(&bad);
            assert_capacity_overflow(&failure);
        }
    }
}

#[test]
fn selected_fill_cannot_exceed_a_fixed_receiver_inside_a_wider_destination() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for (declarations, destinations) in [
            (
                "label #{-> String: return \"éx\"}\nframe #[2 Char] = [:x[from]]",
                ["[3 Char]", "String"],
            ),
            (
                "label #{-> [I32]: return [1,2]}\nframe #[2 I32] = [:[9][from]]",
                ["[3 I32]", "[I32]"],
            ),
        ] {
            for destination in destinations {
                for body in ["[frame:[label()]]", "[:[frame:[label()]][from tail]]"] {
                    let source = format!(
                        "{methods}{declarations}\nfits #{destination} = [frame:]\nout #{destination} = {body}\n"
                    );
                    let failure = parse_single_file_ast_diagnostic(&source);
                    let (diagnostic, facts) = assert_capacity_overflow(&failure);
                    assert_eq!(
                        (facts.capacity, facts.length),
                        (Some(2), Some(3)),
                        "{source}"
                    );
                    assert_eq!(ast_error_count(&failure), 1);
                    assert_inline_span_at_marker(
                        ast_error_primary_span(diagnostic),
                        &source,
                        "[frame:[label()",
                        1,
                    );
                    let (ast, _, _) =
                        parse_single_file_ast(&source.replace("frame #[2", "frame #[3"));
                    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
                }
            }
        }
    }
}

#[test]
fn forwarded_slot_keeps_the_original_fixed_receiver_after_selection() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for (ty, prefix, pair) in [("I32", "[9]", "[1,2]"), ("Char", "\"9\"", "\"12\"")] {
            let result = if ty == "Char" { "String" } else { "[I32]" };
            let source = format!(
                "{methods}prefix #{{-> {result}: return {prefix}}}\n\
                pair #{{-> {result}: return {pair}}}\n\
                frame #[2 {ty}] = [:[from]]\n\
                relay #[5 {ty}] = [frame:[prefix()][from]]\n\
                fits #[5 {ty}] = [relay:]\n\
                out #[5 {ty}] = [relay:[pair()]]\nresult = out\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            let (diagnostic, facts) = assert_capacity_overflow(&failure);
            assert_eq!((facts.capacity, facts.length), (Some(2), Some(3)));
            assert_eq!(ast_error_count(&failure), 1);
            assert_inline_span_at_marker(
                ast_error_primary_span(diagnostic),
                &source,
                "[relay:[pair()",
                1,
            );
            let source = source.replace("[pair()]", "[prefix()]");
            let (ast, _, _) = parse_single_file_ast(&source);
            let items = folded_collection(&ast, &source);
            if ty == "Char" {
                assert_eq!(items.len(), 2);
                assert!(items.iter().all(|item| matches!(
                    ast.const_values.payload(*item),
                    Some(ConstValuePayload::Char('9'))
                )));
            } else {
                assert_i32_items(&ast.const_values, items, &[9, 9]);
            }
            assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 2);
        }
    }
}

#[test]
fn capacity_follows_transparent_guards_but_not_independent_head_arguments() {
    for (source, site) in [
        (
            "prefix #{-> [I32]: return [9]}\n\
          frame #[2 I32] = [:[if from key:[prefix()][from key]]]\n\
          fits #[4 I32] = [frame:]\nout #[4 I32] = [frame:[in key:[1][2]]]\n",
            "[frame:[in",
        ),
        (
            "label #{-> [I32]: return [1,2]}\n\
          frame #[2 I32] = [:[9][from]]\nouter #[8 I32] = [:[from 1]]\n\
          out #[8 I32] = [outer, [frame:[label()]]:]\n",
            "[frame:",
        ),
        (
            "label #{-> String: return \"ab\"}\n\
          frame #[2 Char] = [:x[from]]\nouter #String = [:[from 1]]\n\
          out #String = [outer, [frame:[label()]]:]\n",
            "[frame:",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let (diagnostic, facts) = assert_capacity_overflow(&failure);
        assert_eq!((facts.capacity, facts.length), (Some(2), Some(3)));
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, site, 1);
    }
}

#[test]
fn retained_numeric_capacity_uses_the_selected_view() {
    let source = "off #{-> Bool: return false}\n\
        read {c Char -> [2 Char]:\n amount = 2\n return [:[c][if off():bad][if amount > 0:y]] }\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
    let failure = parse_single_file_ast_diagnostic(&source.replace("false", "true"));
    assert_capacity_overflow(&failure);
}

#[test]
fn a_growable_numeric_root_keeps_its_fixed_childs_selected_proof() {
    for amount in ["amount = 2", "amount I32 = 2"] {
        for (construction, calls, selected) in [
            ("[:[amount][n][frame:[label()]]]", 1, true),
            ("[:p[:q[amount][n][frame:[label()]]]]", 1, true),
            ("[:p[if n > 0:[amount][n][frame:[label()]]]]", 1, true),
            ("[:[amount][n][frame:[if off():[label()]]]]", 1, false),
            ("[:[amount][n][frame:[if not off():[label()]]]]", 2, true),
        ] {
            let source = format!(
                "off #{{-> Bool: return false}}\nlabel #{{-> String: return \"a\"}}\n\
                frame #[2 Char] = [:x[from]]\nread {{n I32 -> String:\n {amount}\n return {construction}}}\n"
            );
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_eq!(
                ast.const_values.execution_meter().borrow().entered_calls,
                calls,
                "{source}"
            );
            let wide = source.replace("\"a\"", "\"ab\"");
            if !selected {
                let (ast, _, _) = parse_single_file_ast(&wide);
                assert_eq!(
                    ast.const_values.execution_meter().borrow().entered_calls,
                    calls
                );
            } else {
                let failure = parse_single_file_ast_diagnostic(&wide);
                let (diagnostic, _) = assert_capacity_overflow(&failure);
                assert_eq!(ast_error_count(&failure), 1);
                assert_inline_span_at_marker(
                    ast_error_primary_span(diagnostic),
                    &wide,
                    "[frame:",
                    1,
                );
            }
        }
    }
}

#[test]
fn fixed_arguments_are_proved_at_capture_even_without_a_slot_replay() {
    for (wrapper, payload) in [
        ("[:[from]]", "[n][frame:[label()]]"),
        ("[:[from key]]", "[in key:[frame:[label()]]]"),
        (
            "[:X[if from show:[from key]]]",
            "[in key:[frame:[label()]]]",
        ),
        (
            "[:X[if from show:[from key]]]",
            "[in key:[n][frame:[label()]]]",
        ),
        ("[:X[if from show:[from 1]]]", "[frame:[label()]]"),
    ] {
        let source = format!(
            "label #{{-> String: return \"a\"}}\nframe #[2 Char] = [:x[from]]\n\
            outer #String = {wrapper}\nread {{n I32 -> String: return [outer:{payload}]}}\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(
            ast.const_values.execution_meter().borrow().entered_calls,
            1,
            "{source}"
        );
        let wide = source.replace("\"a\"", "\"ab\"");
        let failure = parse_single_file_ast_diagnostic(&wide);
        let (diagnostic, _) = assert_capacity_overflow(&failure);
        assert_eq!(ast_error_count(&failure), 1, "{wide}");
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &wide, "[frame:", 1);
    }
}

#[test]
fn guarded_value_supplies_keep_their_bound_without_a_read() {
    for (element, output, body) in [("I32", "[I32]", "[3]"), ("Char", "String", "y")] {
        let source = format!(
            "w #{output} = [:[if from b:{body}][if from c:[from b [1 {element}]]]]\n\
             read #{{z {element} -> {output}: return [w:[in b:[z][z]]]}}\n"
        );
        // The uncalled const function must reject the same supply as a
        // runtime function or an application that keeps the read.
        for invalid in [
            source.clone(),
            source.replace("read #{", "read {"),
            source.replace("[z][z]]", "[z][z]][in c:]"),
        ] {
            let failure = parse_single_file_ast_diagnostic(&invalid);
            let (diagnostic, facts) = assert_capacity_overflow(&failure);
            assert_eq!((facts.capacity, facts.length), (Some(1), Some(2)));
            assert_eq!(ast_error_count(&failure), 1, "{invalid}");
            assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &invalid, "[in b:", 1);
        }
        let valid = source.replace("[z][z]", "[z]");
        if element == "Char" {
            assert_folded_text_result(
                &format!("{valid}items #String = read('x')\nresult = items\n"),
                "y",
            );
        } else {
            // Only the guard's 3 counts toward the enclosing fixed receiver.
            let valid = valid.replace("w #[I32]", "w #[1 I32]");
            let source = format!("{valid}items #[I32] = read(7)\nresult = items\n");
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[3]);
        }
    }
}

#[test]
fn selected_proofs_do_not_retire_independent_numeric_receivers() {
    let header = "label #{-> String: return \"a\"}\nframe #[2 Char] = [:x[from]]\n\
        read {n I32, text String -> String:\n amount = 2\n";
    let selected = "good String = [:[amount][n][frame:[label()]]]";
    let unbounded = "unknown [32 Char] = [:[amount][text]]";
    let wide = "wide [1 Char] = [:x[amount]]";
    for (first, second, reason) in [
        (unbounded, wide, "unproven_fixed_capacity"),
        (wide, unbounded, "initializer_exceeds_fixed_capacity"),
    ] {
        let source = format!("{header} {first}\n {selected}\n {second}\n return good }}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some(&format!("invalid_collection_type.{reason}")),
        );
        assert_eq!(ast_error_count(&failure), 1, "{source}");
    }
}

#[test]
fn deferred_ordered_entries_keep_the_selected_fixed_capacity() {
    for construction in ["[:[[x]]]", "[[x]]"] {
        let source = format!(
            "make #{{ -> [[2 I32]]:\n    x = 1 + 2\n    return {construction}\n}}\nitems #[[2 I32]] = make()\nresult = items\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        let [row] = folded_collection(&ast, &source) else {
            panic!("expected one row");
        };
        let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*row) else {
            panic!("expected a fixed-capacity row");
        };
        assert_i32_items(&ast.const_values, items, &[3]);
    }
}

#[test]
fn deferred_ordered_entries_check_the_selected_fixed_capacity() {
    let source = "make #{ -> [[2 I32]]:\n    x = 1 + 2\n    return [:[[x, x, x]]]\n}\n";
    assert_capacity_overflow(&parse_single_file_ast_diagnostic(source));
}

#[test]
fn fixed_wrapper_counts_each_routed_body_position_before_capacity_check() {
    let definition = "wrap #[3 I32] = [:[5][from 1][from 2][from 2]]\n";
    for application in [
        "result #= [wrap:[3][4]]\n",
        "make {a I32, b I32 -> [3 I32]: return [wrap:[a][b]]}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(&format!("{definition}{application}"));
        let (_, facts) = assert_capacity_overflow(&failure);
        assert_eq!((facts.capacity, facts.length), (Some(3), Some(4)));
    }
}

#[test]
fn fixed_character_capacity_counts_each_insert_body_piece_across_storage_forms() {
    for (body, capacity) in [
        (r#"["{"]["x"]"#, 1),
        (r#"["x"]["}"]"#, 1),
        (r#"["{"]["x"]["}"]"#, 2),
    ] {
        let insert = format!("[in key:{body}]");
        let declarations = format!(
            "piece #String = {insert}\n\
                         fills #= (inner = (piece = piece))\n\
                         wrap #[{capacity} Char] = [:[from key]]\n"
        );
        for application in [
            format!("wrap:[{insert}]"),
            "wrap:[piece]".into(),
            "wrap:[fills.inner.piece]".into(),
            "wrap, fills.inner.piece:".into(),
        ] {
            for use_site in [
                format!("out #[{capacity} Char] = [{application}]"),
                format!("run {{-> [{capacity} Char]: return [{application}]}}"),
            ] {
                let source = format!("{declarations}{use_site}\n");
                let failure = parse_single_file_ast_diagnostic(&source);
                assert_eq!(ast_error_count(&failure), 1, "{source}");
                let (_, facts) = assert_capacity_overflow(&failure);
                assert_eq!(
                    (facts.capacity, facts.length),
                    (Some(capacity), Some(capacity + 1)),
                    "{source}"
                );
            }
        }
    }
}

#[test]
fn fixed_ordered_named_replay_proves_the_emitted_bound() {
    let declaration = "wrap #[3 I32] = [:[from key][if from key:[0]][from key]]\n";
    let fitting = format!("{declaration}items #= [wrap:[in key:[1]]]\nresult = items\n");
    let (ast, _, _) = parse_single_file_ast(&fitting);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, &fitting),
        &[1, 0, 1],
    );

    for (application, reason, length) in [
        (
            "items #= [wrap:[in key:[[1, 2]]]]\n",
            "initializer_exceeds_fixed_capacity",
            Some(5),
        ),
        (
            "run {-> [3 I32]:\n v = 1 + 2\n return [wrap:[in key:[[v, v]]]]\n}\n",
            "initializer_exceeds_fixed_capacity",
            Some(5),
        ),
        (
            "run {v [I32] -> [3 I32]: return [wrap:[in key:[v]]]}\n",
            "unproven_fixed_capacity",
            None,
        ),
    ] {
        let source = format!("{declaration}{application}");
        let diagnostic = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &diagnostic,
            "MOTH-SYNTAX-0016",
            Some(&format!("invalid_collection_type.{reason}")),
        );
        let facts = diagnostic
            .family_view::<InvalidCollectionTypeView>()
            .unwrap();
        assert_eq!(
            (facts.capacity, facts.length),
            (Some(3), length),
            "{application}"
        );
    }
}

#[test]
fn fixed_text_replay_reports_the_receiver_bound_not_one_fill() {
    let source = concat!(
        "wrap #[2 Char] = [:[from key][from key]]\n",
        "part #String = [in key:[\"abc\"]]\n",
        "items #[2 Char] = [wrap:[part]]\n",
    );
    let diagnostic = parse_single_file_ast_diagnostic(source);
    let (_, facts) = assert_capacity_overflow(&diagnostic);
    assert_eq!((facts.capacity, facts.length), (Some(2), Some(6)));
}

#[test]
fn fixed_insert_still_proves_its_own_payload() {
    let source = "hold #[1 I32] = [in parent:[1][2]]\n";
    let diagnostic = parse_single_file_ast_diagnostic(source);
    let (_, facts) = assert_capacity_overflow(&diagnostic);
    assert_eq!((facts.capacity, facts.length), (Some(1), Some(2)));
}

#[test]
fn fixed_char_constructions_count_decoded_unicode_scalars() {
    for (construction, expected) in [
        ("\"🙂\\n\"", &['🙂', '\n'][..]),
        ("[:🙂x]", &['🙂', 'x'][..]),
        ("[:[\"🙂\\n\"]]", &['🙂', '\n'][..]),
    ] {
        for capacity in [2, 3] {
            let source = format!("buffer #[{capacity} Char] = {construction}\nresult = buffer\n");
            let (ast, _, _) = parse_single_file_ast(&source);
            let items = folded_collection(&ast, &source);
            assert_eq!(items.len(), expected.len(), "{source}");
            for (&item, &scalar) in items.iter().zip(expected) {
                assert!(
                    matches!(ast.const_values.payload(item), Some(ConstValuePayload::Char(value)) if *value == scalar),
                    "{source}"
                );
            }
        }
        let source = format!("buffer [1 Char] = {construction}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let (_, facts) = assert_capacity_overflow(&failure);
        assert_eq!((facts.capacity, facts.length), (Some(1), Some(2)));
    }
}

#[test]
fn fixed_ordered_construction_folds_bounded_ranges_and_const_spreads() {
    let source = "prefix #[I32] = [4, 5]\nitems #[5 I32] = [..prefix, loop 4 through 0 by -2 |i|:[i]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, source),
        &[4, 5, 4, 2, 0],
    );

    let source = "items #[2 I32] = [loop 4 to 4 |i|:[i]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[]);

    let source = "prefix #[I32] = [4, 5]\nitems #[2 I32] = [loop prefix |i|:[i]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[4, 5]);
}

#[test]
fn loop_source_sums_splices_and_individual_members_before_repetition() {
    let source = "numbers #[I32] = [:[from, [3 I32]]]\n\
        read {pair [2 I32] -> [I32]: return [numbers, loop [..pair, 3] |i|:[i]]}\n";
    parse_single_file_ast(source);
    // The static maximum is three, but a shorter argument adds no padding.
    let called = format!(
        "{}items #[I32] = read([1])\nresult = items\n",
        source.replace("read {", "read #{")
    );
    let (ast, _, _) = parse_single_file_ast(&called);
    assert_i32_items(&ast.const_values, folded_collection(&ast, &called), &[1, 3]);

    for (invalid, capacity, length) in [
        (source.replace("[3 I32]", "[2 I32]"), 2, 3),
        (source.replace("..pair, 3", "..pair, 3, ..pair"), 3, 5),
        (source.replace(":[i]", ":[i][i]"), 3, 6),
    ] {
        let failure = parse_single_file_ast_diagnostic(&invalid);
        let (diagnostic, facts) = assert_capacity_overflow(&failure);
        assert_eq!(
            (facts.capacity, facts.length),
            (Some(capacity), Some(length))
        );
        assert_eq!(ast_error_count(&failure), 1, "{invalid}");
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &invalid, "loop", 4);
    }
    let unknown = source.replace("[2 I32]", "[I32]");
    let failure = parse_single_file_ast_diagnostic(&unknown);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.unproven_fixed_capacity"),
    );
    let facts = diagnostic
        .family_view::<InvalidCollectionTypeView>()
        .unwrap();
    assert_eq!((facts.capacity, facts.length), (Some(3), None));
    assert_eq!(ast_error_count(&failure), 1);
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &unknown, "loop", 4);
}

#[test]
fn fixed_char_construction_counts_each_routed_slot_emission() {
    let wrapper = "repeat #= [:[from]•[from]]\n";
    let source = format!("{wrapper}buffer #[3 Char] = [repeat:🙂]\nresult = buffer\n");
    let (ast, _, _) = parse_single_file_ast(&source);
    let items = folded_collection(&ast, &source);
    assert_eq!(
        items
            .iter()
            .map(|&id| match ast.const_values.payload(id) {
                Some(ConstValuePayload::Char(value)) => *value,
                _ => panic!("expected one Unicode scalar per member"),
            })
            .collect::<String>(),
        "🙂•🙂",
    );

    let source = format!("{wrapper}buffer [2 Char] = [repeat:🙂]\n");
    let failure = parse_single_file_ast_diagnostic(&source);
    let (diagnostic, facts) = assert_capacity_overflow(&failure);
    assert_eq!((facts.capacity, facts.length), (Some(2), Some(3)));
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, "[repeat:", 1);

    // The receiver needs a bound on both emissions, not just the deferred fill.
    let source =
        format!("{wrapper}render {{flag Bool -> [24 Char]: return [repeat:[if flag:[@/]]]}}\n");
    let failure = parse_single_file_ast_diagnostic(&source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.unproven_fixed_capacity"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, "[repeat:", 1);
}

#[test]
fn fixed_text_bound_rejects_unbounded_formatting_and_accepts_integer_width() {
    parse_single_file_ast("render {n I32 -> [11 Char]:\n    return [:[n]]\n}\n");
    parse_single_file_ast("render {flag Bool -> [5 Char]:\n    return [:[flag]]\n}\n");
    for (source, reason) in [
        (
            "render {n I32 -> [10 Char]:\n    return [:[n]]\n}\n",
            "initializer_exceeds_fixed_capacity",
        ),
        (
            "render {n F64 -> [24 Char]:\n    return [:[n]]\n}\n",
            "unproven_fixed_capacity",
        ),
        ("buffer [24 Char] = [:[@/]]\n", "unproven_fixed_capacity"),
        (
            "buffer [24 Char] = [loop 0.0 to 2.0 by 1.0 |i|:['x']]\n",
            "unproven_fixed_capacity",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some(&format!("invalid_collection_type.{reason}")),
        );
        assert!(ast_error_primary_span(diagnostic).is_some(), "{source}");
        if source.contains("@/") {
            assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "@/", 2);
        }
    }
}

#[test]
fn fixed_wrappers_distinguish_absent_output_from_selected_empty_text() {
    // A head prefix wraps loop output only when the loop emits, and a selected empty child emits.
    let no_output = "buffer #[1 Char] = [..\"XX\", loop 0 to 0:X]\nresult = buffer\n";
    let (ast, _, _) = parse_single_file_ast(no_output);
    assert!(folded_collection(&ast, no_output).is_empty());

    let selected_empty = "buffer [1 Char] = [..\"XX\", loop 0 to 1:[\"\"]]\n";
    let failure = parse_single_file_ast_diagnostic(selected_empty);
    let (_, facts) = assert_capacity_overflow(&failure);
    assert_eq!((facts.capacity, facts.length), (Some(1), Some(2)));

    for (source, application, capacity, width) in [
        (
            "wrap #String = [:[from = \"abc\"]]\nbuffer [1 Char] = [wrap:]\n",
            "[wrap:",
            1,
            3,
        ),
        (
            "repeat #String = [:[from][from]]\nrender {c Char -> [1 Char]:\n    return [repeat:[c]]\n}\n",
            "[repeat:",
            1,
            2,
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let (diagnostic, facts) = assert_capacity_overflow(&failure);
        assert_eq!(
            (facts.capacity, facts.length),
            (Some(capacity), Some(width))
        );
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, application, 1);
    }
}

#[test]
fn fixed_capacity_checks_sums_and_independent_structural_rows() {
    let term = "[loop 0 to 2147483647:[loop 0 to 2147483647:[1]]]";
    let sum = format!("values [4 I32] = [:{}]\n", term.repeat(5));
    let nested = "render {prefix [3 I32] -> [1 [3 I32]]:\n    return [:[..prefix:[9]]]\n}\n";
    for (source, capacity, length) in [(&*sum, 4, None), (nested, 3, Some(4))] {
        let failure = parse_single_file_ast_diagnostic(source);
        let (_, facts) = assert_capacity_overflow(&failure);
        assert_eq!((facts.capacity, facts.length), (Some(capacity), length));
    }
}

#[test]
fn cumulative_bound_from_control_head_prefix_uses_construction_span() {
    for (body, upper_bound) in [
        ("['p', if flag:[c][c]]", 3),
        ("['p', rep, loop 0 to 2:[c]]", 6),
    ] {
        let source = format!(
            "rep #= [:[from]|[from]]\nmake {{c Char, flag Bool -> [2 Char]: return {body}}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let (diagnostic, facts) = assert_capacity_overflow(&failure);
        assert_eq!((facts.capacity, facts.length), (Some(2), Some(upper_bound)));
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, body, 1);
    }
}

#[test]
fn routed_forwarding_preserves_control_row_bound() {
    let declarations = concat!(
        "wrap #[2 [I32]] = [:[ :[from 1]][from 2]]\n",
        "row #[I32] = [3,4]\n",
        "relay #= [wrap:[from][loop 0 to 2 |i|:[row]]]\n",
    );
    for application in [
        "result #= [relay, 1:]\n",
        "call {a I32 -> [2 [I32]]: return [relay, a:]}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(&format!("{declarations}{application}"));
        let (_, facts) = assert_capacity_overflow(&failure);
        assert_eq!(facts.capacity, Some(2));
    }
}

#[test]
fn typed_control_heads_check_the_complete_wrapped_bound() {
    for (declaration, application, capacity, length) in [
        (
            "identity #[I32] = [:[from]]\nrow #[I32] = [2]",
            "result #[1 [I32]] = [([identity:]):[row]]",
            1,
            2,
        ),
        (
            "frame #[3 Char] = [:<[from]>]",
            "result #= [frame, if true:ok]",
            3,
            4,
        ),
        (
            "frame #[3 Char] = [:<[from]>]",
            "result #= [frame, loop 0 to 2:x]",
            3,
            4,
        ),
        (
            "frame #[3 I32] = [:[from][from]]",
            "result #= [frame, loop 0 to 2:[1]]",
            3,
            4,
        ),
        (
            "frame #[1 I32] = [:[1][from][2]]",
            "empty #[I32] = []\nresult #= [frame, loop 0 to 1:[empty]]",
            1,
            2,
        ),
    ] {
        let source = format!("{declaration}\n{application}\n");
        let diagnostic = parse_single_file_ast_diagnostic(&source);
        let (_, facts) = assert_capacity_overflow(&diagnostic);
        assert_eq!(
            (facts.capacity, facts.length),
            (Some(capacity), Some(length)),
            "{source}"
        );
    }
    let source = "frame #[8 Char] = [:<[from]>]\nwrap #String = [frame:[from]]\nmake {n I32 -> String: return [wrap, loop 0 to n:ok]}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.unproven_fixed_capacity"),
    );
}

#[test]
fn ordered_loop_aggregate_uses_standalone_budget_and_enforces_limits() {
    for (body, expected) in [
        ("[cells, loop 0 to 2 |i|:[:x[i]]]", "<x0><x1>"),
        ("[cells:[loop 0 to 2 |i|:[:x[i]]]]", "<x0><x1>"),
        (
            "[:[cells, loop 0 to 2 |i|:[:y[i]]][cells, loop 0 to 2 |i|:[:z[i]]]]",
            "<y0><y1><z0><z1>",
        ),
        ("[cells, loop 0 to 0 |i|:[:never[i]]]", ""),
        ("[cells, loop 0 to 2 |i|:[if false:[:nope[i]]]]", ""),
    ] {
        let source = format!(
            "cells #String = [loop from [String] |s|:<[s]>]\n\
            out #String = {body}\n\
            result = out\n"
        );
        assert_folded_text_result(&source, expected);
    }

    let exact = "cells #[2 String] = [loop from [String] |s|:[:<[s]>]]\n\
        out #[2 String] = [cells, loop 0 to 2 |i|:[:x[i]]]\n";
    parse_single_file_ast(exact);

    let exceeded = "cells #[2 String] = [loop from [String] |s|:[:<[s]>]]\n\
        out #[2 String] = [cells, loop 0 to 3 |i|:[:x[i]]]\n";
    let failure = parse_single_file_ast_diagnostic(exceeded);
    let (_, facts) = assert_capacity_overflow(&failure);
    assert_eq!((facts.capacity, facts.length), (Some(2), Some(3)));
}
