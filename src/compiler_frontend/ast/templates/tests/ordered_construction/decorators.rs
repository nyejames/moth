//! Child decoration targets, scope, projection and execution order.

use super::*;

#[test]
fn inferred_ordered_child_decoration_uses_the_body_contract() {
    let source =
        "tail #[I32] = [8, 9]\nitems #= [$before 0, $after [..tail]:[1][2]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, source),
        &[0, 1, 8, 9, 0, 2, 8, 9],
    );
}

#[test]
fn inferred_text_child_decorators_preserve_canonical_values() {
    for (source, expected) in [
        ("value #= [$before []:[:x]]\nresult = value\n", "x"),
        ("value #= [$before [cast 65]:[:x]]\nresult = value\n", "Ax"),
        (
            concat!(
                "wrap #= [$before \"B\", $after \"b\":[$supplied key:G[$slot key]][:z]]\n",
                "value #String = [wrap:[$in key:[\"5\"]]]\n",
                "result = value\n",
            ),
            "BG5bBzb",
        ),
        (
            concat!(
                "pass #String = [:[$slot]]\n",
                "inner #String = [$before \"<\", $after \">\":[pass:[$slot]]]\n",
                "outer #= [$before \"B\", $after \"b\":[inner:[$slot]]]\n",
                "value #String = [outer:[\"v\"]]\n",
                "result = value\n",
            ),
            "B<v>b",
        ),
    ] {
        let (ast, _, strings) = parse_single_file_ast(source);
        let ConstValuePayload::String(ConstStringValue::Text(value)) = folded_result(&ast) else {
            panic!("expected canonical text: {source}");
        };
        assert_eq!(strings.resolve(*value), expected);
    }
}

#[test]
fn nested_loose_and_named_fills_receive_one_parent_decoration() {
    for (slot, forwarded, argument) in [
        ("[$slot]", "[$slot]", "[\"x\"]"),
        ("[$slot key]", "[$in key:[$slot key]]", "[$in key:[\"x\"]]"),
    ] {
        let mut passes = format!("pass0 #String = [:{slot}]\n");
        for depth in 0..3 {
            for annotation in ["#=", "#String ="] {
                let source = format!(
                    "{passes}wrap {annotation} [$before \"B\", $after \"b\":[pass{depth}:{forwarded}]]\n\
                     value #String = [wrap:{argument}]\nresult = value\n"
                );
                let (ast, _, strings) = parse_single_file_ast(&source);
                let ConstValuePayload::String(ConstStringValue::Text(value)) = folded_result(&ast)
                else {
                    panic!("expected canonical text: {source}");
                };
                assert_eq!(strings.resolve(*value), "Bxb", "{source}");
            }
            if depth < 2 {
                use std::fmt::Write;
                writeln!(
                    passes,
                    "pass{} #String = [:[pass{depth}:{forwarded}]]",
                    depth + 1
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn inline_child_decorators_use_the_settled_body_receiver() {
    for annotation in ["#=", "#[I32] ="] {
        for (edge, following, expected) in [
            ("[:[1]]", "", &[1, 2][..]),
            ("([:[1]])", "", &[1, 2]),
            ("[:[1]]", ", $after 3", &[1, 2, 3]),
        ] {
            let source =
                format!("items {annotation} [$before {edge}{following}:[2]]\nresult = items\n");
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_i32_items(
                &ast.const_values,
                folded_collection(&ast, &source),
                expected,
            );
        }
    }
}

#[test]
fn decorator_cast_uses_child_type_before_mandatory_defaults() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for body in [
            "[member][$slot k = [narrow(0)]]",
            "[[:[member][$slot k = [narrow(0)]]]:[$in k:]]",
            "[$after narrow(0):[member]]",
            "[frame, $after narrow(0):[member]]",
            "[if false:[[:[member][$slot k = [narrow(0)]]]:[$in k:]]]",
            "[[$after [member]:[member][$slot k = [narrow(0)]]]:[$in k:]]",
            "[[$after narrow(0):[member][$slot k]]:[$in k:]]",
            "[[:[:[member][$slot k = [narrow(0)]]]]:]",
            "[[:[frame:[member][$slot k = [narrow(0)]]]]:]",
        ] {
            for (value, code, reason) in [
                (
                    300,
                    "MOTH-RULE-0083",
                    "invalid_cast.builtin_cast_failed_in_const",
                ),
                (
                    30,
                    "MOTH-RULE-0053",
                    "compile_time_evaluation_error.divide_by_zero",
                ),
            ] {
                let source = format!(
                    "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
                    source #I32 = {value}\nmember #U8 = 1\n\
                    narrow #{{n I32 -> U8: return cast divide(n)}}\n\
                    frame #[U8] = [:[$slot]]\nout #= [$before [cast source]:{body}]\n"
                );
                let failure = parse_single_file_ast_diagnostic(&source);
                assert_ast_diagnostic(&failure, code, Some(reason));
            }
        }
        for body in [
            "[:x[$slot k = bad(0)]]",
            "[[:x[$slot k = bad(0)]]:]",
            "[[$after bad(0):x[$slot k]]:]",
            "[[:[:x[$slot k = bad(0)]]]:]",
            "[:x[$supplied show:[$slot k = bad(0)]]]",
            "[[:x[guard:[$in ready:y[$slot k = bad(0)]]][$slot outer]]:]",
            "[[:x[guard:[([$in ready:y[$slot k = bad(0)]])\n]][$slot outer]]:]",
            "[[:[:[$supplied ready, $raw:[$after bad(0):x]]]]:]",
            "[[guard, [$in ready:y[$slot k = bad(0)]]:[$slot outer]]:]",
            "[[[:x[$slot k = bad(0)]]:[$in k:[$slot inner]]]:]",
            "[[([([:x[$slot k = bad(0)]]):[$in k:[$slot inner]]]):[$in inner:[$slot tail]]]:]",
        ] {
            let source = format!(
                "{methods}source #I32 = 1114112\n\
                guard #String = [:[$supplied ready:Y][$slot]]\n\
                bad #{{n I32 -> String: return [:[6 // n]]}}\n\
                out #= [$before [cast source]:{body}]\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0083",
                Some("invalid_cast.builtin_cast_failed_in_const"),
            );
        }
        for (body, code, reason) in [
            (
                "[$after [cast second]:x[:y[$slot k = bad(0)]]]",
                "MOTH-RULE-0083",
                "invalid_cast.builtin_cast_failed_in_const",
            ),
            (
                "[$after [cast second]:x[if false:y[$slot k = bad(0)]]]",
                "MOTH-RULE-0083",
                "invalid_cast.builtin_cast_failed_in_const",
            ),
            (
                "[:x[$slot a = bad(0)][$after [cast second]:y[$slot k]]]",
                "MOTH-RULE-0053",
                "compile_time_evaluation_error.divide_by_zero",
            ),
            (
                "[:[:[$supplied ready, $raw:[$after bad(0):x]]]]",
                "MOTH-RULE-0053",
                "compile_time_evaluation_error.divide_by_zero",
            ),
            (
                "[[:x[$slot 1 = bad(0)][$slot]], ([$after [cast second]:y]):[$slot tail]]",
                "MOTH-RULE-0053",
                "compile_time_evaluation_error.divide_by_zero",
            ),
            (
                "[[$after [:z[$slot named = bad(2)]]:[:y][$slot k = bad(0)]]:[$in named:[$slot inner]]]",
                "MOTH-RULE-0053",
                "compile_time_evaluation_error.divide_by_zero",
            ),
            (
                "[:x[$after ([$after bad(0):z]):[:y]][$slot k]]",
                "MOTH-RULE-0053",
                "compile_time_evaluation_error.divide_by_zero",
            ),
        ] {
            let source = format!(
                "{methods}source #I32 = 65\nsecond #I32 = 1114112\n\
                bad #{{n I32 -> String: return [:[6 // n]]}}\n\
                out #= [$before [cast source], {body}:]\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_ast_diagnostic(&failure, code, Some(reason));
        }
        for head in [
            "[[$after [cast second]:x[$slot k = bad(0)]]:[$in k:[$slot inner]]]",
            "[[$after [:z[$slot named = bad(0)]]:[:y][$slot k = bad(1)]]:[$in k:[$slot inner]]]",
            "[$after [:z[$slot named = bad(0)]]:[:y]]",
            "[frame, $after [:z[$slot named = bad(0)]]:y]",
            "[$after [:z[$slot named = bad(0)]]:[if true:[$fresh:y]]]",
            "[$after [:z[$slot named = bad(0)]]:[loop 0 to 0 |i|:[\"a\"]]]",
            "[:x[$after ([$after bad(0):z]):[:y]][$slot k]]",
            "[$after [:z[$slot named = bad(0)]]:y], frame",
            "[$after [cast second]:y], frame",
        ] {
            let source = format!(
                "{methods}source #I32 = 1114112\nsecond #I32 = 1114112\nframe #String = [:[$slot]]\n\
                bad #{{n I32 -> String: return [:[6 // n]]}}\n\
                out #= [$before [cast source], {head}:]\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0083",
                Some("invalid_cast.builtin_cast_failed_in_const"),
            );
            let range = ast_error_primary_span(diagnostic)
                .unwrap()
                .local()
                .inline_range()
                .unwrap();
            assert_eq!(
                range.start() as usize,
                source.find("cast source").unwrap(),
                "{source}"
            );
        }
        for head in [
            "[:[member][$slot k = [narrow(0)]]]",
            "[[:[member][$slot k = [narrow(0)]]]:[$in k:[$slot inner]]]",
            "[[$after [member]:[member][$slot k = [narrow(0)]]]:[$in k:[$slot inner]]]",
            "[$after narrow(0):[member][$slot k]]",
            "[$after narrow(0):[:[member]][$slot k]]",
            "[:[$after narrow(0):[member]][$slot k]]",
            "[:[$after narrow(0):[member]][:[member][$slot k]]]",
            "[:[$after narrow(0):[member]][if true:[$slot k]]]",
            "[:[$after narrow(0):[member]][frame:[$in name:[$slot k]]]]",
            "[frame, [$in name:[$slot k = [narrow(0)]]]:]",
            "[:[$after narrow(0):[member]][[:[member][$slot name]]:[$in name:[$slot k]]]]",
        ] {
            let source = format!(
                "{methods}source #I32 = 300\nmember #U8 = 1\nframe #[U8] = [:[$slot name]]\n\
                divide #{{n I32 -> I32: return 6 // n}}\nnarrow #{{n I32 -> U8: return cast divide(n)}}\n\
                out #= [$before [cast source], {head}:]\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0083",
                Some("invalid_cast.builtin_cast_failed_in_const"),
            );
        }
        let earlier_default = format!(
            "{methods}wide #I32 = 300\nmember #U8 = 1\n\
            divide #{{n I32 -> I32: return 6 // n}}\nnarrow #{{n I32 -> U8: return cast divide(n)}}\n\
            out #= [:[$slot k = [narrow(0)]][$after [cast wide]:[member]]]\n"
        );
        let failure = parse_single_file_ast_diagnostic(&earlier_default);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.divide_by_zero"),
        );
    }
}

#[test]
fn projected_member_preserves_cast_target_and_authored_order() {
    let hidden = "echo #String = [:[$slot]]\n\
        masked #String = [:[$supplied show:[$slot 1][$slot 2]]]\n\
        n #I32 = 65\nout #[String] = [[:[cast n][masked:[echo:y][$slot]]]:[\"B\"]]\n";
    let failure = parse_single_file_ast_diagnostic(hidden);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0083",
        Some("invalid_cast.missing_explicit_target"),
    );

    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for (body, code, reason) in [
            (
                "[[cast source]][unknown][masked:[$in show:][$slot k]]",
                "MOTH-RULE-0083",
                "invalid_cast.builtin_cast_failed_in_const",
            ),
            (
                "A[[cast source]][masked:[$in show:][$slot k]]",
                "MOTH-SYNTAX-0022",
                "invalid_template_structure.ordered_construction",
            ),
            (
                "[[cast source]][unknown]A[masked:[$in show:][$slot k]]",
                "MOTH-RULE-0083",
                "invalid_cast.builtin_cast_failed_in_const",
            ),
            (
                "[[cast source]][masked:[$in show:][$slot k = [narrow(0)]]]",
                "MOTH-RULE-0083",
                "invalid_cast.builtin_cast_failed_in_const",
            ),
            (
                "[masked:[$in show:][$slot k = [narrow(0)]]][[cast source]]",
                "MOTH-RULE-0053",
                "compile_time_evaluation_error.divide_by_zero",
            ),
        ] {
            let source = format!(
                "{methods}divide #{{n I32 -> I32: return 6 // n}}\nsource #I32 = 300\nmember #U8 = 1\n\
                narrow #{{n I32 -> U8: return cast divide(n)}}\nmasked #[U8] = [:[$supplied show:[$slot 1]]]\n\
                out #[[U8]] = [[:{body}]:[$in k:[member]]]\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_ast_diagnostic(&failure, code, Some(reason));
        }
    }
}

#[test]
fn deferred_edges_do_not_see_later_locals_during_numeric_completion() {
    for annotation in ["", " [I32]"] {
        let source = format!(
            "run {{-> [I32]:\n    n = 2\n    items{annotation} = [$before [later]:[n]]\n    later #I32 = 1\n    return items\n}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(&failure, "MOTH-RULE-0034", None);
    }
}

#[test]
fn ordered_decorator_operands_are_compatible_constant_and_named_only() {
    for (source, code, reason) in [
        (
            "items #[I32] = [$before true:[1]]\n",
            "MOTH-TYPE-0001",
            None,
        ),
        (
            "run {n I32 -> [I32]: return [$before n:[1]]}\n",
            "MOTH-SYNTAX-0021",
            Some("invalid_template_directive.invalid_child_decorator_value"),
        ),
        (
            "items #[I32] = [$after 1 2:[3]]\n",
            "MOTH-SYNTAX-0021",
            Some("invalid_template_directive.unexpected_arguments"),
        ),
        (
            "items #[I32] = [$before [:[$slot]]:[1]]\n",
            "MOTH-RULE-0052",
            Some("invalid_template_slot.default_slot_in_child_decorator"),
        ),
        (
            "items #[I32] = [$after [:[:[$slot 1]]]:[1]]\n",
            "MOTH-RULE-0052",
            Some("invalid_template_slot.positional_slot_in_child_decorator"),
        ),
        (
            "items #[I32] = [$before [:[$supplied:[2]]]:[1]]\n",
            "MOTH-RULE-0052",
            Some("invalid_template_slot.unnamed_supplied_in_child_decorator"),
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(&failure, code, reason);
    }
}

#[test]
fn ordered_decoration_proves_the_parent_and_independent_edge_bounds() {
    let declaration = "suffix #[2 I32] = [:[$slot key]]\n";
    let wrapper = "[$before 0, $after suffix:[$slot]]";
    let fill = "[$in key:[[2, 3]]][1]";
    let fitting =
        format!("{declaration}wrap #[4 I32] = {wrapper}\nitems #= [wrap:{fill}]\nresult = items\n");
    let (ast, _, _) = parse_single_file_ast(&fitting);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, &fitting),
        &[0, 1, 2, 3],
    );

    for (source, capacity, bound) in [
        (
            format!("{declaration}wrap #[3 I32] = {wrapper}\nitems #= [wrap:{fill}]\n"),
            3,
            4,
        ),
        (
            format!(
                "{declaration}wrap #[I32] = {wrapper}\nitems #= [wrap:[$in key:[[2, 3, 4]]][1]]\n"
            ),
            2,
            3,
        ),
        (
            "base #String = [:[$slot]]\n\
             outer #[2 Char] = [$before \"B\", $after \"b\":[base:[$slot]]]\n\
             run {v Char -> [2 Char]: return [outer:[v]]}\n"
                .into(),
            2,
            3,
        ),
        (
            "run {n I32 -> [2 I32]: return [$before 7, $after 8:[n]]}\n".into(),
            2,
            3,
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(&source);
        let (_, facts) = assert_capacity_overflow(&failure);
        assert_eq!(
            (facts.capacity, facts.length),
            (Some(capacity), Some(bound)),
            "{source}"
        );
    }
}

#[test]
fn queued_child_decorator_consumes_the_whole_operand() {
    let prefix = "tail #[I32] = [8, 9]\nitems #= [$after [..tail], $before ";
    let source = format!("{prefix}0\n777:[1][2]]\n");
    let failure = parse_single_file_ast_diagnostic(&source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.unexpected_arguments"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, "777", 3);

    let source = format!("{prefix}(\n0\n)\n:[1][2]]\nresult = items\n");
    let (ast, _, _) = parse_single_file_ast(&source);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, &source),
        &[0, 1, 8, 9, 0, 2, 8, 9],
    );
}

#[test]
fn child_decorator_declarations_fail_in_authored_order() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for (first, second) in [("$before", "$after"), ("$after", "$before")] {
            for (n, cause) in [(0, "divide_by_zero"), (1, "integer_overflow")] {
                let source = format!(
                    "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
                    overflow #{{a I32, b I32 -> I32: return a + b}}\n\
                    out #= [{first} [:[divide({n})]], {second} overflow(2147483647, 1):[2]]\n"
                );
                let failure = parse_single_file_ast_diagnostic(&source);
                assert_ast_diagnostic(
                    &failure,
                    "MOTH-RULE-0053",
                    Some(&format!("compile_time_evaluation_error.{cause}")),
                );
            }
        }
    }
}

#[test]
fn nested_default_resumes_deferred_decorator_before_its_body() {
    let source = "Record = |value I32|\n\
        rows #= [$before [:<b title=\"[$slot hint = Record(1).label()]\">], $after \"</b>\":[:a]]\n\
        label #{this Record -> String: return \"t\"}\n\
        out #String = [rows:]\nresult = out\n";
    let (ast, _, strings) = parse_single_file_ast(source);
    let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
        panic!("expected decorated text");
    };
    assert_eq!(strings.resolve(*text), "<b title=\"t\">a</b>");
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
}

#[test]
fn forwarded_insert_keeps_the_ordered_contract_without_repeating_application_edges() {
    for part in ["$in name:[$slot inner]", "part", "parts.part"] {
        let source = format!(
            "source #U8 = 2\nmember #I32 = 9\ntail #I32 = 3\n\
            frame #[I32] = [:[$slot name]]\npart #String = [$in name:[$slot inner]]\nparts #= (part = part)\n\
            out #= [$before [cast source], [[frame, $after member:[{part}]]:[$in inner:[cast source][$slot tail]]]:[$in tail:[tail]]]\nresult = out\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(
            &ast.const_values,
            folded_collection(&ast, &source),
            &[2, 2, 3, 9],
        );
    }
}

#[test]
fn projected_decorators_wait_for_inline_member_selection() {
    let source = "Record = |value I32|\n\
        number #{this Record -> I32: return this.value}\n\
        inner #[I32] = [:[$slot]]\n\
        frame #[[I32]] = [$before [7]:[inner:[$slot]][[Record(3).number()]]]\n\
        a #[[I32]] = [frame:]\nb #[[I32]] = [frame:[([])]]\n\
        both #[[I32]] = [:[a][b]]\nresult = both\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let rows = folded_collection(&ast, source);
    let expected = [&[7][..], &[3], &[7], &[], &[7], &[3]];
    assert_eq!(rows.len(), expected.len());
    for (&row, expected) in rows.iter().zip(expected) {
        let Some(ConstValuePayload::Collection(values)) = ast.const_values.payload(row) else {
            panic!("expected grouped rows");
        };
        assert_i32_items(&ast.const_values, values, expected);
    }
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
}

#[test]
fn forwarded_guard_cannot_cross_a_skipped_ordered_decorator() {
    for (output, prefix) in [("[I32]", "0"), ("[[I32]]", "[7]")] {
        let source = format!(
            "Record = |value I32|\n\
        number #{{this Record -> I32: return this.value}}\n\
        panel #[I32] = [:[$slot data][$slot data]]\n\
        author #{output} = [$before {prefix}:[panel:[$in data:[$supplied quiet:[Record(7).number()]]]][$slot tail]]\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let error = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.supplied_guard_across_skipped_wrapper"),
        );
        let span = ast_error_primary_span(error).expect("authored guard");
        let extended = crate::compiler_frontend::source::ExtendedSpanBuilder::new();
        let range = span.resolve_with(
            extended.resolver_for(crate::compiler_frontend::source::SourceId::COMPILATION_ROOT),
        );
        assert_eq!(range.start() as usize, source.find("[$supplied").unwrap());
    }
}

#[test]
fn bracketed_ordered_decorator_operands_reject_runtime_bindings() {
    for source in [
        "run {source I32, value I64 -> [I64]: return [$before [cast source]:[value]]}\n",
        "run {value I64 -> [I64]:\n source I32 = 65\n return [$before [cast source]:[value]]\n}\n",
        "run {value I32 -> [I32]:\n source I32 = 65\n items = [$before [source]:[value]]\n return items\n}\n",
    ] {
        assert_ast_diagnostic(
            &parse_single_file_ast_diagnostic(source),
            "MOTH-SYNTAX-0021",
            Some("invalid_template_directive.invalid_child_decorator_value"),
        );
    }
}
