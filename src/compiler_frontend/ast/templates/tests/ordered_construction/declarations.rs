//! Declaration schedules, typed defaults, projection and cycles.

use super::*;

#[test]
fn slot_default_catch_executes_only_selected_handler_locals() {
    let source = "rows #[[I32]] = [[1]]\n\
        render #{-> [I32]:\n\
            value ~= 1\n\
            output = [[:[value][if true:[from = rows.get(0) catch { inner = divide(0)\n\
            then [inner] }]]]:]\n\
            return output\n\
        }\n\
        divide #{n I32 -> I32: return 1 // n}\n\
        page #[I32] = render()\nresult = page\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[1, 1]);

    let with_local = source
        .replace("get(0)", "get(9)")
        .replace("inner = divide(0)", "inner I32 = divide(1)")
        .replace("then [inner]", "then make_row(inner)");
    let with_local = format!("make_row #{{n I32 -> [I32]: return [n + 1]}}\n{with_local}");
    let (ast, _, _) = parse_single_file_ast(&with_local);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, &with_local),
        &[1, 2],
    );

    let numeric = with_local.replace("inner I32", "inner #I32").replace(
        "then make_row(inner)",
        "extra = 1\n    then [inner + extra]",
    );
    let (ast, _, _) = parse_single_file_ast(&numeric);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, &numeric),
        &[1, 2],
    );

    let selected = source.replace("rows.get(0)", "rows.get(9)");
    let failure = parse_single_file_ast_diagnostic(&selected);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );

    let explicit = source.replace("inner = divide(0)", "inner #= divide(0)");
    let failure = parse_single_file_ast_diagnostic(&explicit);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );

    // The handler runs before the body, so it cannot write the body's ready or pending locals.
    for (outside, write, marker) in [
        (
            "outside ~I32 = 0",
            "~outside = 9\n    inner = 2",
            "outside = 9",
        ),
        ("outside ~= 0", "~outside = 9\n    inner = 2", "outside = 9"),
        (
            "outside ~I32 = 0",
            "~outside, inner = pair()",
            "outside, inner",
        ),
        (
            "outside ~I32 = 0",
            "inner, ~outside = pair()",
            "outside = pair",
        ),
    ] {
        let write = format!("pair #{{-> I32, I32: return 9, 2}}\n{selected}")
            .replace("value ~= 1", &format!("{outside}\n    value ~= 1"))
            .replace("inner = divide(0)", write);
        let failure = parse_single_file_ast_diagnostic(&write);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.non_constant_reference_in_constant"),
        );
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &write, marker, 7);
    }
}

#[test]
fn slot_default_cannot_return_from_enclosing_function() {
    let source = "rows #[[I32]] = [[1]]\n\
        render #{-> [I32]:\n\
            value ~= 1\n\
            output = [[:[value][if true:[from = rows.get(9) catch { return [2] }]]]:]\n\
            return output\n\
        }\n\
        result #[I32] = render()\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0042",
        Some("invalid_control_flow_statement.return_outside_function"),
    );
}

#[test]
fn presence_only_insert_does_not_defer_its_slot_declaration_default() {
    let source = "divide #{n I32 -> I32: return 6 // n}\n\
        guard #[I32] = [:[if from ready:[7]]]\n\
        out #[I32] = [guard:[in ready:[from inner = [divide(0)]]]]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );
}

#[test]
fn pending_receiver_cycle_tracks_the_required_callable_body() {
    let source = "Point = (value I32)\n\
        capacity_a #I32 = calculate()\n\
        capacity_b #I32 = calculate()\n\
        calculate #{-> I32:\n\
            items [2 I32] = [1, 2]\n\
            return Point(1).size_b(items)\n\
        }\n\
        size_a #{this Point, items [capacity_a I32] -> I32: return items.length()}\n\
        size_b #{this Point, items [capacity_b I32] -> I32: return items.length()}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    assert_eq!(ast_error_count(&failure), 1);
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "capacity_b", 10);

    let indirect = source.replace(
        "capacity_b #I32 = calculate()",
        "capacity_b #I32 = bridge()\nbridge #{-> I32: return calculate()}",
    );
    let failure = parse_single_file_ast_diagnostic(&indirect);
    assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    assert_eq!(ast_error_count(&failure), 1);

    let method_body = source
        .replace("capacity_b #I32 = calculate()", "capacity_b #I32 = 2")
        .replace(
            "size_b #{this Point, items [capacity_b I32] -> I32: return items.length()}",
            "size_b #{this Point, items [capacity_b I32] -> I32: return calculate()}",
        );
    let failure = parse_single_file_ast_diagnostic(&method_body);
    assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    assert_eq!(ast_error_count(&failure), 1);
}

#[test]
fn default_prerequisite_uses_its_owner_exact_shape() {
    let source = "width #I32 = 2\n\
        input #[2 U16] = [65535]\n\
        Buffer = (items [width U16], score I32 = answer)\n\
        answer #I32 = Buffer(items = input, score = 7).score\n\
        values #[I32] = [answer]\nresult = values\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[7]);
}

#[test]
fn custom_default_completes_once_across_alias_prefix() {
    let source = "width #I32 = 2\n\
        seed #{-> I32: return 1}\n\
        Holder = (n I32 = seed())\n\
        Words as [width I32]\n\
        values #[I32] = [1]\nresult = values\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[1]);
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
}

#[test]
fn typed_slot_defaults_complete_once_before_application() {
    for method_first in [false, true] {
        let method = "number #{this Record -> I32: return this.value}\n";
        let frame = "frame #[I32] = [:[9][from key = [Record(3).number()]][from key = [Record(5).number()]]]\n";
        let (first, second) = if method_first {
            (method, frame)
        } else {
            (frame, method)
        };
        let source = format!(
            "Record = (value I32)\n{first}{second}\
            a #[I32] = [frame:]\nb #[I32] = [frame:[in key:]]\n\
            both #[I32] = [:[a][b][a]]\nresult = both\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(
            &ast.const_values,
            folded_collection(&ast, &source),
            &[9, 3, 5, 9, 9, 3, 5],
        );
        assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 2);
    }
}

#[test]
fn nested_default_preserves_routed_arguments_and_parameter_defaults() {
    let source = "Record = (value I32)\n\
        echo #{n I32 -> I32: return n}\n\
        take #{a I32, b [I32], c I32 -> I32: return a + b.length() + c}\n\
        read #{v [I32] = [[:[2][from k = [Record(4).number()]]]:] -> I32: return v.length()}\n\
        answer #I32 = take(c = echo(5), b = [[:[1][from k = [Record(7).number()]]]:[in k:]], a = read())\n\
        number #{this Record -> I32: return this.value}\n\
        values #[I32] = [answer]\nresult = values\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[8]);
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 5);
}

#[test]
fn a_default_call_needs_its_exact_signature_before_operand_typing() {
    let source = "choose #{value I32 = calculate([1]) -> I32: return value}\n\
        capacity_a #I32 = choose()\n\
        capacity_b #I32 = 2\n\
        calculate #{items [capacity_b I32] -> I32: return items.length()}\n\
        consume #{items [capacity_a I32] -> I32: return 1}\n\
        values #[I32] = [capacity_a]\nresult = values\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[1]);

    // The final alias publishes while outer is waiting on choose's default.
    let nested = source
        .replace(
            "capacity_a #I32 = choose()",
            "outer #{-> I32: return choose()}\ncapacity_a #I32 = outer()",
        )
        .replace(
            "calculate #{items [capacity_b I32]",
            "Items as [capacity_b I32]\ncalculate #{items Items",
        );
    let (ast, _, _) = parse_single_file_ast(&nested);
    assert_i32_items(&ast.const_values, folded_collection(&ast, &nested), &[1]);

    // Reversed use order must not let set iteration pick the failing capacity.
    let source = "choose #{value I32 = calculate([1], [2]) -> I32: return value}\n\
        capacity_a #I32 = choose()\n\
        capacity_b #I32 = 1 // 0\n\
        capacity_c #I32 = 2 // 0\n\
        calculate #{a [capacity_c I32], b [capacity_b I32] -> I32: return a.length()}\n\
        consume #{items [capacity_a I32] -> I32: return 1}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );
    let primary = ast_error_primary_span(diagnostic)
        .expect("authored diagnostic span")
        .local()
        .inline_range()
        .expect("short span");
    let second_capacity = source.find("capacity_c #I32 = 2 // 0").unwrap();
    assert_eq!(
        primary.start() as usize,
        second_capacity + "capacity_c #I32 = 2 ".len()
    );
    assert_eq!(primary.end(), primary.start() + 2);

    // When both failures belong to top-level constant-dependent aliases, the demand-driven
    // pre-trait alias barrier visits them in Stage 3 alias order (`First` before `Second`).
    let alias_source = "choose #{value I32 = calculate([1], [2]) -> I32: return value}\n\
        capacity_a #I32 = choose()\n\
        capacity_b #I32 = 1 // 0\n\
        capacity_c #I32 = 2 // 0\n\
        First as [capacity_b I32]\n\
        Second as [capacity_c I32]\n\
        calculate #{a Second, b First -> I32: return a.length()}\n\
        consume #{items [capacity_a I32] -> I32: return 1}\n";
    let failure = parse_single_file_ast_diagnostic(alias_source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );
    let primary = ast_error_primary_span(diagnostic)
        .expect("authored diagnostic span")
        .local()
        .inline_range()
        .expect("short span");
    let first_capacity = alias_source.find("capacity_b #I32 = 1 // 0").unwrap();
    assert_eq!(
        primary.start() as usize,
        first_capacity + "capacity_b #I32 = 1 ".len()
    );
    assert_eq!(primary.end(), primary.start() + 2);
}

#[test]
fn omitted_parameter_cycle_labels_the_intermediate_call() {
    let reordered = "make_default #{-> I32: return select_value()}\n\
        select_value #{value I32 = make_default() -> I32: return value}\n\
        observed #I32 = select_value()\n";
    let failure = parse_single_file_ast_diagnostic(reordered);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    assert_eq!(ast_error_count(&failure), 1);
    let labels = ast_error_label_spans(diagnostic);
    assert_eq!(labels.len(), 2);
    assert_inline_span_at_marker(labels[0], reordered, "value I32", 5);
    assert_inline_span_at_marker(labels[1], reordered, "select_value()", 12);

    let source = "select_value #{first I32 = select_value(first = 1),\n    second I32 = select_value(second = 2) -> I32: return first}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    assert_eq!(ast_error_count(&failure), 1);
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        source,
        "select_value(second",
        12,
    );
    let labels = ast_error_label_spans(diagnostic);
    assert_eq!(labels.len(), 3);
    assert_inline_span_at_marker(labels[0], source, "first I32", 5);
    assert_inline_span_at_marker(labels[1], source, "second I32", 6);
    assert_inline_span_at_marker(labels[2], source, "select_value(first", 12);

    let source = "select_value #{value I32 = make_default() -> I32: return value}\n\
        make_default #{-> I32: return middle()}\n\
        middle #{-> I32:\n    first I32 = select_value() + 1\n    return select_value()\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        source,
        "select_value()",
        12,
    );
    let labels = ast_error_label_spans(diagnostic);
    assert_eq!(labels.len(), 3);
    assert_inline_span_at_marker(labels[1], source, "make_default()", 12);
    assert_inline_span_at_marker(labels[2], source, "middle()", 6);

    let template = source.replace(
        "first I32 = select_value() + 1",
        "first String = [:[select_value()]]",
    );
    let failure = parse_single_file_ast_diagnostic(&template);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        &template,
        "select_value()",
        12,
    );

    // The second use has an extended span. Its table index is not a byte offset.
    let wide = format!(
        "select_value #{{value I32 = seed + {}seed -> I32: return value}}\nseed #I32 = select_value()\n",
        " ".repeat(1 << 22)
    );
    let source = wide.as_str();
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    let labels = ast_error_label_spans(diagnostic);
    assert_eq!(labels.len(), 2);
    assert_inline_span_at_marker(labels[1], source, "seed +", 4);

    // Extended span table indices are not source offsets. The first authored
    // requirement is right(), although left is declared first.
    let wide_order = format!(
        "choose #{{value I32 = {}right() + left() -> I32: return value}}\n\
         left #{{-> I32: return choose()}}\n\
         right #{{-> I32: return choose()}}\n",
        " ".repeat(1 << 22)
    );
    let failure = parse_single_file_ast_diagnostic(&wide_order);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    assert_eq!(ast_error_count(&failure), 1);
    let primary = ast_error_primary_span(diagnostic);
    // Keep every earlier token's span unchanged while breaking only left's cycle.
    let right_only = wide_order.replace(
        "left #{-> I32: return choose()}",
        "left #{-> I32: return otherx()}",
    ) + "otherx #{-> I32: return 1}\n";
    let control = parse_single_file_ast_diagnostic(&right_only);
    let control_diagnostic = assert_ast_diagnostic(&control, "MOTH-RULE-0033", None);
    assert_eq!(primary, ast_error_primary_span(control_diagnostic));
}

#[test]
fn typed_default_prerequisites_precede_routing_and_detect_cycles() {
    let source = "Record = (value I32)\n\
        frame #[I32] = [:[1][from key = [Record(3).number()]]]\n\
        base #I32 = 7\n\
        number #{this Record -> I32: return base}\n\
        out #[I32] = [frame:]\nresult = out\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[1, 7]);
    for key in ["key", "other"] {
        let source = format!(
            "Record = (value I32)\n\
            out #[I32] = [[:[1][from key = [Record(0).number()]]]:[in {key}:]]\n\
            number #{{this Record -> I32: return 6 // this.value}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.divide_by_zero"),
        );
    }
    let source = "Record = (value I32)\n\
        frame #[I32] = [:[from key = [Record(3).number()]]]\n\
        number #{this Record -> I32: return [frame:].length()}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
}

#[test]
fn nested_default_resumes_after_a_completed_method_receiver() {
    for base in ["Record(2)", "(Record(2))", "Record(1).next()"] {
        let source = format!(
            "Record = (value I32)\n\
            score #{{this Record, items [I32] -> I32: return this.value + items.length()}}\n\
            next #{{this Record -> Record: return Record(this.value + 1)}}\n\
            answer #I32 = {base}.score([[:[3][from x = [Record(2).number()]]]:])\n\
            number #{{this Record -> I32: return 6 // this.value}}\n\
            values #[I32] = [answer]\nresult = values\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[4]);
        assert_eq!(
            ast.const_values.execution_meter().borrow().entered_calls,
            if base.ends_with(".next()") { 3 } else { 2 }
        );
    }
}

#[test]
fn nested_default_completes_before_selected_arguments_in_both_schedules() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for (value, cause) in [(0, "divide_by_zero"), (1, "integer_overflow")] {
            let slot = format!("[[:[2][from k = [divide({value})]]]:[in k:]]");
            for consumer in [
                format!("out #I32 = take(overflow(1), {slot})"),
                format!("out I32 = take(overflow(1), {slot})"),
                format!("read {{-> I32: return take(overflow(1), {slot})}}"),
                format!("read {{n I32 -> I32: return use_items(n + overflow(1), {slot})}}"),
                format!("out = Pair(overflow(1), {slot})"),
                format!("out [I32] = [:[overflow(1)]{slot}]"),
                format!("read {{flag Bool -> [I32]: return [:[if flag:[overflow(1)]]{slot}]}}"),
            ] {
                let source = format!(
                    "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
                    overflow #{{n I32 -> I32: return 2147483647 + n}}\n\
                    take #{{a I32, b [I32] -> I32: return a + b.length()}}\n\
                    use_items {{a I32, b [I32] -> I32: return a + b.length()}}\n\
                    Pair = (a I32, b [I32])\n{consumer}\n"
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
fn nested_default_resumes_range_bounds_and_collection_steps() {
    let size = "size([[:[1][from k = [Record(3).number()]]]:])";
    for (header, expected, calls) in [
        (format!("0 to {size} |i|:[i]"), &[0, 1][..], 2),
        (format!("0 to 5 by {size} |i|:[i]"), &[0, 2, 4][..], 2),
        (format!("0 to {size} by {size} |i|:[i]"), &[0][..], 4),
        (format!("items by {size} |i|:[i]"), &[5, 7][..], 2),
        (format!("0 to {size} by stride:[9]"), &[9, 9][..], 2),
        (format!("record.text by {size}:[9]"), &[9, 9, 9][..], 2),
    ] {
        let source = format!(
            "Record = (value I32)\n\
            size #{{v [I32] -> I32: return v.length()}}\n\
            items #[I32] = [5, 6, 7]\n\
            stride #I32 = 1\nrecord #= (text = \"abcde\")\n\
            out #[I32] = [loop {header}]\n\
            number #{{this Record -> I32: return this.value}}\nresult = out\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(
            &ast.const_values,
            folded_collection(&ast, &source),
            expected,
        );
        assert_eq!(
            ast.const_values.execution_meter().borrow().entered_calls,
            calls,
            "{header}"
        );
    }
}

#[test]
fn nested_default_in_non_collection_loop_reports_adjacent_identifier() {
    let source = "Record = (value I32)\n\
        size #{v [I32] -> I32: return v.length()}\n\
        out #[I32] = [loop size([[:[1][from k = [Record(2).number()]]]:]) stride:[9]]\n\
        number #{this Record -> I32: return this.value}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0023",
        Some("invalid_expression.expected_operator_before_expression"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "stride", 6);
}

#[test]
fn pending_guard_cannot_become_a_head_receiver() {
    let source = "out #String = [[if from ready:x[from k = \"q\"]]:[in k:[from inner]]]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.wrong_context"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "if from", 7);
}

#[test]
fn nested_default_resumes_each_parameter_once() {
    let source = "Record = (value I32)\n\
        read #{a [I32] = [[:[1][from k = [Record(4).number()]]]:], \
        b [I32] = [[:[2][from k = [Record(5).number()]]]:] -> [I32]: return [:[a][b]]}\n\
        answer #[I32] = read()\n\
        number #{this Record -> I32: return this.value}\nresult = answer\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, source),
        &[1, 4, 2, 5],
    );
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 3);
}

#[test]
fn declaration_operands_complete_before_fixed_membership() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let source = format!(
            "{methods}label #{{-> String: return \"é\"}}\n\
            out #[1 Char] = [:[label()]]\nresult = out\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        let [item] = folded_collection(&ast, &source) else {
            panic!("one scalar")
        };
        assert!(matches!(
            ast.const_values.payload(*item),
            Some(ConstValuePayload::Char('é'))
        ));
        assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
        let failure = parse_single_file_ast_diagnostic(&source.replace('é', "éx"));
        let (_, facts) = assert_capacity_overflow(&failure);
        assert_eq!((facts.capacity, facts.length), (Some(1), Some(2)));
    }
}

#[test]
fn projected_member_preserves_cast_target_and_authored_order() {
    let hidden = "echo #String = [:[from]]\n\
        masked #String = [:[if from show:[from 1][from 2]]]\n\
        n #I32 = 65\nout #[String] = [[:[cast n][masked:[echo:y][from]]]:[\"B\"]]\n";
    let failure = parse_single_file_ast_diagnostic(hidden);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0083",
        Some("invalid_cast.missing_explicit_target"),
    );

    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for (body, code, reason) in [
            (
                "[[cast source]][unknown][masked:[in show:][from k]]",
                "MOTH-RULE-0083",
                "invalid_cast.builtin_cast_failed_in_const",
            ),
            (
                "A[[cast source]][masked:[in show:][from k]]",
                "MOTH-SYNTAX-0022",
                "invalid_template_structure.ordered_construction",
            ),
            (
                "[[cast source]][unknown]A[masked:[in show:][from k]]",
                "MOTH-RULE-0083",
                "invalid_cast.builtin_cast_failed_in_const",
            ),
            (
                "[[cast source]][masked:[in show:][from k = [narrow(0)]]]",
                "MOTH-RULE-0083",
                "invalid_cast.builtin_cast_failed_in_const",
            ),
            (
                "[masked:[in show:][from k = [narrow(0)]]][[cast source]]",
                "MOTH-RULE-0053",
                "compile_time_evaluation_error.divide_by_zero",
            ),
        ] {
            let source = format!(
                "{methods}divide #{{n I32 -> I32: return 6 // n}}\nsource #I32 = 300\nmember #U8 = 1\n\
                narrow #{{n I32 -> U8: return cast divide(n)}}\nmasked #[U8] = [:[if from show:[from 1]]]\n\
                out #[[U8]] = [[:{body}]:[in k:[member]]]\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_ast_diagnostic(&failure, code, Some(reason));
        }
    }
}

#[test]
fn ordinary_cast_uses_surrounding_type_before_mandatory_defaults() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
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
                out #[U8] = [:[cast source][member][from k = [narrow(0)]]]\nresult = out\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_ast_diagnostic(&failure, code, Some(reason));
        }
        let earlier_default = format!(
            "{methods}wide #I32 = 300\nmember #U8 = 1\n\
            divide #{{n I32 -> I32: return 6 // n}}\nnarrow #{{n I32 -> U8: return cast divide(n)}}\n\
            out #[U8] = [:[from k = [narrow(0)]][member][cast wide]]\n"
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
fn deferred_edges_do_not_see_later_locals_during_numeric_completion() {
    for annotation in ["", " [I32]"] {
        let source = format!(
            "run {{-> [I32]:\n    n = 2\n    items{annotation} = [:[later][n]]\n    later #I32 = 1\n    return items\n}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(&failure, "MOTH-RULE-0034", None);
    }
}

#[test]
fn nested_default_completes_before_its_body() {
    let source = "Record = (value I32)\n\
        rows #String = [:<b title=\"[from hint = Record(1).label()]\">a</b>]\n\
        label #{this Record -> String: return \"t\"}\n\
        out #String = [rows:]\nresult = out\n";
    let (ast, _, strings) = parse_single_file_ast(source);
    let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
        panic!("expected folded text");
    };
    assert_eq!(strings.resolve(*text), "<b title=\"t\">a</b>");
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
}

#[test]
fn declaration_fields_complete_before_projection_in_authored_order() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let header = format!(
            "{methods}Pair = (first I32, second I32)\n\
            divide #{{n I32 -> I32: return 6 // n}}\n\
            overflow #{{n I32 -> I32: return 2147483647 + n}}\n"
        );
        for receiver in [
            "(first = divide(2), second = divide(3))",
            "Pair(second = divide(3), first = divide(2))",
        ] {
            let source = format!("{header}out #I32 = {receiver}.second\nresult = out\n");
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_eq!(folded_result_i32(&ast), i32_value(2));
            assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 2);
        }
        for receiver in [
            "(first = divide(2) + 1, second = 4)",
            "Pair(divide(2) + 1, 4)",
        ] {
            let source =
                format!("{header}data #= {receiver}\nout #I32 = data.first\nresult = out\n");
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_eq!(folded_result_i32(&ast), i32_value(4));
            assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
        }
        let source = format!(
            "{methods}Box = (x I32 = 1)\n\
            make #{{n I32 -> Box: return Box(6 // n)}}\n\
            out #I32 = (child = make(2)).child.x\nresult = out\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(folded_result_i32(&ast), i32_value(3));
        assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
        for receiver in [
            "(first = divide(0), second = 4)",
            "Pair(divide(0), 4)",
            "(first = divide(2) // 0, second = 4)",
            "Pair(divide(2) // 0, 4)",
            "Pair(second = divide(0), first = overflow(1))",
            "Pair(second = divide(2) // 0, first = overflow(1))",
        ] {
            let failure = parse_single_file_ast_diagnostic(&format!(
                "{header}out #I32 = {receiver}.second\n"
            ));
            assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0053",
                Some("compile_time_evaluation_error.divide_by_zero"),
            );
        }
    }
}

#[test]
fn staged_const_method_contributes_an_ordered_member() {
    let source = "Counter = (count I32)\nscore #{this Counter -> I32: return this.count }\nvalues #[I32] = [:[Counter(2).score()]]\nresult = values\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[2]);
}

#[test]
fn open_declaration_reuses_selected_calls_across_applications() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let declarations = format!("{methods}divide #{{n I32 -> I32: return 6 // n}}\n");
        for (body, expected, calls) in [
            (
                "[if true:[divide(2)]][from key][if false:[divide(0)]]",
                &[3, 8, 3][..],
                1,
            ),
            (
                "[loop 1 to 4 |i|:[divide(i)][from key]]",
                &[6, 8, 3, 8, 2, 8, 6, 3, 2],
                3,
            ),
            (
                "[loop 1 to 3 |i|:[if from key:[divide(i)][from key]]]",
                &[6, 8, 3, 8],
                2,
            ),
            (
                "[loop 0 to 0 |i|:[divide(0)]][from key = [7]][divide(1)]",
                &[8, 6, 7, 6],
                1,
            ),
        ] {
            let source = format!(
                "{declarations}frame #[I32] = [:{body}]\n\
             left #[I32] = [frame:[in key:[8]]]\n\
             right #[I32] = [frame:]\n\
             both #[I32] = [:[left][right]]\nresult = both\n"
            );
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_i32_items(
                &ast.const_values,
                folded_collection(&ast, &source),
                expected,
            );
            assert_eq!(
                ast.const_values.execution_meter().borrow().entered_calls,
                calls,
                "{source}"
            );
        }

        let failure = parse_single_file_ast_diagnostic(&format!(
            "{declarations}frame #[I32] = [:[if true:[divide(0)]][from]]\n"
        ));
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.divide_by_zero"),
        );
    }
}

#[test]
fn forwarded_sibling_preserves_hidden_calls_and_its_own_defaults() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for output in ["String", "[8 Char]"] {
            let source = format!(
                "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
                frame #{output} = [:X[if from show:[from a]][from b][from b]]\n\
                relay #{output} = [frame:[in b:[from other = \"y\"]][in a:[divide(2)]]]\n\
                first #{output} = [relay:]\nsecond #{output} = [relay:[in other:z]]\n\
                text #String = [:[first]/[second]]\nresult = text\n"
            );
            let (ast, _, strings) = parse_single_file_ast(&source);
            let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast)
            else {
                panic!("expected rendered text: {source}");
            };
            assert_eq!(strings.resolve(*text), "Xyy/Xzz", "{source}");
            assert_eq!(
                ast.const_values.execution_meter().borrow().entered_calls,
                1,
                "{source}"
            );
        }
    }
}

#[test]
fn selected_declaration_keeps_receivers_when_only_the_schema_survives() {
    let declarations = "Record = (value I32)\n\
        number #{this Record -> I32: return this.value}\n\
        divide #{n I32 -> I32: return 6 // n}\n\
        frame #[I32] = [:[divide(2)][if false:[from key]]]\n";
    let source = format!("{declarations}out #[I32] = [frame:[in key:[divide(1)]]]\nresult = out\n");
    let (ast, _, _) = parse_single_file_ast(&source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[3]);
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 2);
}

#[test]
fn custom_field_default_resumes_selected_signature_wait() {
    let witness = "Point = (value I32)\n\
        Holder = (value I32 = Point(1).size_b([1, 2]))\n\
        width #I32 = 2\n\
        size_b #{this Point, items [width I32] -> I32: return items.length()}\n\
        answer #I32 = Holder().value\n\
        result = answer\n";
    let (ast, _, _) = parse_single_file_ast(witness);
    assert_eq!(folded_result_i32(&ast), i32_value(2), "{witness}");
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);

    let constructed = "Point = (value I32)\n\
        Holder = (value I32 = make_point().size_b(items = make_items()))\n\
        capacity_b #I32 = 2\n\
        make_point #{-> Point: return Point(1)}\n\
        make_items #{-> [2 I32]: return [1, 2]}\n\
        size_b #{this Point, items [capacity_b I32] -> I32: return items.length()}\n\
        answer #I32 = Holder().value\n\
        result = answer\n";
    let (ast, _, _) = parse_single_file_ast(constructed);
    assert_eq!(folded_result_i32(&ast), i32_value(2), "{constructed}");
    assert_eq!(
        ast.const_values.execution_meter().borrow().entered_calls,
        3,
        "field default receiver, named operand and selected method each run once"
    );
}

#[test]
fn selected_call_stays_independent_of_unused_pending_method_default() {
    let source = |default: &str| {
        format!(
            "Point = (value I32)\n\
            capacity_a #I32 = calculate()\n\
            capacity_b #I32 = 2\n\
            calculate #{{-> I32:\n\
                items [2 I32] = [1, 2]\n\
                return Point(1).size_b(items)\n\
            }}\n\
            size_b #{{this Point, items [capacity_b I32] -> I32: return items.length()}}\n\
            unused #{{this Point, items [capacity_a I32], n I32 = {default} -> I32:\n\
                return n\n\
            }}\n\
            result = capacity_a\n"
        )
    };
    let valid = source("1");
    let (ast, _, _) = parse_single_file_ast(&valid);
    assert_eq!(folded_result_i32(&ast), i32_value(2), "{valid}");
    assert_eq!(
        ast.const_values
            .execution_meter()
            .borrow()
            .declaration_wait_resumptions,
        1,
        "the selected call must wait on its own signature while the unused one stays pending"
    );

    let invalid = source("\"bad\"");
    let failure = parse_single_file_ast_diagnostic(&invalid);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    assert_eq!(ast_error_count(&failure), 1, "{invalid}");
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &invalid, "\"bad\"", 5);
}

#[test]
fn selected_signature_wait_requirements_follow_authored_call_order() {
    let source = "Point = (value I32)\n\
        read #{-> I32:\n\
            local #I32 = make_point().number()\n\
            return local\n\
        }\n\
        number #{this Point -> I32:\n\
            io.line(\"number\")\n\
            return this.value\n\
        }\n\
        make_point #{-> Point:\n\
            io.line(\"make\")\n\
            return Point(1)\n\
        }\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.const_function_runtime_operation"),
    );
    assert_eq!(ast_error_count(&failure), 1);
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        source,
        "line(\"make\")",
        4,
    );
}

#[test]
fn selected_declaration_keeps_text_slot_boundaries() {
    let declarations = "Record = (value I32)\n\
        number #{this Record -> I32: return this.value}\n\
        divide #{n I32 -> I32: return 6 // n}\n";
    for output in ["String", "[64 Char]"] {
        let source = format!(
            "{declarations}frame #{output} = [:[if false:[divide(0)]][divide(2)][from 1 = \"x\"]]\n\
             a #{output} = [frame:]\nb #{output} = [frame, \"!\":]\n\
             both #String = [:[a][b]]\nresult = both\n"
        );
        let (ast, _, strings) = parse_single_file_ast(&source);
        let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
            panic!("expected both character values: {source}");
        };
        assert_eq!(strings.resolve(*text), "3x3!", "{source}");
        assert_eq!(
            ast.const_values.execution_meter().borrow().entered_calls,
            1,
            "{source}"
        );
    }
    let source = format!(
        "{declarations}frame #[String] = [:[ :X[divide(2)][if from show:[from 1]]][from 2]]\n\
         a #[String] = [frame, \"a\", \"b\":[in show:]]\nb #[String] = [frame, \"c\", \"d\":]\n\
         both #[String] = [:[a][b]]\nresult = both\n"
    );
    let (ast, _, strings) = parse_single_file_ast(&source);
    let items = folded_collection(&ast, &source);
    assert_eq!(items.len(), 4);
    for (&item, expected) in items.iter().zip(["X3a", "b", "X3", "d"]) {
        let Some(ConstValuePayload::String(ConstStringValue::Text(text))) =
            ast.const_values.payload(item)
        else {
            panic!("expected a grouped text member: {source}");
        };
        assert_eq!(strings.resolve(*text), expected);
    }
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
}

#[test]
fn task_3a_early_and_late_buffer_constructors_share_exact_field_type() {
    // No warmup const function and no field defaults: capacity-dependent Buffer must still
    // resolve its exact `[2 U16]` field contract before typing the early constructor operand.
    let pretyped = "capacity #I32 = 2\n\
        input #[2 U16] = [65535]\n\
        early #= Buffer(items = input)\n\
        Buffer = (items [capacity U16])\n\
        late #= Buffer(items = input)\n\
        out #= early.items\n\
        result = out\n";
    let (ast, _, _) = parse_single_file_ast(pretyped);
    let ConstValuePayload::Collection(items) = folded_result(&ast) else {
        panic!("expected folded Buffer.items collection: {pretyped}");
    };
    assert_eq!(items.len(), 1);
    assert!(
        matches!(
            ast.const_values.payload(items[0]),
            Some(ConstValuePayload::FixedScalar(value)) if value.as_u64() == Some(65535)
        ),
        "expected early Buffer pretyped field to fold 65535: {pretyped}"
    );

    let contextual = "capacity #I32 = 2\n\
        early #= Buffer(items = [65535])\n\
        Buffer = (items [capacity U16])\n\
        late #= Buffer(items = [65535])\n\
        out #= early.items\n\
        result = out\n";
    let (ast, _, _) = parse_single_file_ast(contextual);
    let ConstValuePayload::Collection(items) = folded_result(&ast) else {
        panic!("expected folded Buffer.items collection: {contextual}");
    };
    assert_eq!(items.len(), 1);
    assert!(
        matches!(
            ast.const_values.payload(items[0]),
            Some(ConstValuePayload::FixedScalar(value)) if value.as_u64() == Some(65535)
        ),
        "expected early Buffer contextual literal to fold 65535: {contextual}"
    );

    // Wrong capacity, wrong element type, and over-capacity literal must report exact `[2 U16]`
    // in both early and late positions (never growable `[U16]` or `None`).
    for operand in ["wrong_cap", "wrong_elem", "[1, 2, 3]"] {
        for (position, early_decl, late_decl) in [
            (
                "early",
                format!("item #= Buffer(items = {operand})\n"),
                String::new(),
            ),
            (
                "late",
                String::new(),
                format!("item #= Buffer(items = {operand})\n"),
            ),
        ] {
            let source = format!(
                "capacity #I32 = 2\n\
                 wrong_cap #[3 U16] = [1, 2, 3]\n\
                 wrong_elem #[2 I32] = [1, 2]\n\
                 {early_decl}\
                 Buffer = (items [capacity U16])\n\
                 {late_decl}"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            if operand == "[1, 2, 3]" {
                let (_, facts) = assert_capacity_overflow(&failure);
                assert_eq!(
                    (facts.capacity, facts.length),
                    (Some(2), Some(3)),
                    "{position}: {source}"
                );
                continue;
            }
            let rendered =
                crate::compiler_frontend::compiler_messages::render::terse::format_terse_compilation_result(
                    &failure,
                );
            let joined = rendered.join("\n");
            assert!(
                joined.contains("[2 U16]"),
                "{position} {operand} must report exact expected type [2 U16], got:\n{joined}"
            );
            assert!(
                !joined.contains("expected [U16]") && !joined.contains("expected None"),
                "{position} {operand} leaked provisional expected type:\n{joined}"
            );
        }
    }
}

#[test]
fn task_3a_unpublished_capacity_alias_reports_exact_target_without_demanding_default() {
    // Translated to current bracket syntax from findings doc "Continuation and exact contract retry".
    // When Outer runs before Inner's unused default, resolving Alias -> [2 Inner] must NOT demand
    // Inner.n's default (`width`) or an unrelated failing constant.
    for (label, suffix) in [
        (
            "with_unrelated_and_bad_width",
            "width #I32 = second_missing\nunrelated #I32 = first_missing\n",
        ),
        ("with_bad_width", "width #I32 = second_missing\n"),
        ("repaired_width", "width #I32 = 3\n"),
    ] {
        let source = format!(
            "capacity #I32 = 2\n\
             Outer = (n I32 = Wrapper(w = \"wrong\").w.length())\n\
             Alias as [capacity Inner]\n\
             Wrapper = (w Alias)\n\
             Inner = (n I32 = width)\n\
             {suffix}"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
        let rendered =
            crate::compiler_frontend::compiler_messages::render::terse::format_terse_compilation_result(
                &failure,
            )
            .join("\n");
        assert!(
            rendered.contains("[2 Inner]"),
            "{label}: expected [2 Inner], got:\n{rendered}"
        );
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, "\"wrong\"", 7);
    }

    // With Inner before Outer and width repaired, Wrapper(w = "wrong") still sees exact [2 Inner]
    // (never `None`).
    let ordered_repaired = "Inner = (n I32 = width)\n\
        capacity #I32 = 2\n\
        Alias as [capacity Inner]\n\
        Wrapper = (w Alias)\n\
        Outer = (n I32 = Wrapper(w = \"wrong\").w.length())\n\
        width #I32 = 3\n";
    let failure = parse_single_file_ast_diagnostic(ordered_repaired);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let rendered =
        crate::compiler_frontend::compiler_messages::render::terse::format_terse_compilation_result(
            &failure,
        )
        .join("\n");
    assert!(
        rendered.contains("[2 Inner]"),
        "ordered_repaired: expected [2 Inner], got:\n{rendered}"
    );
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        ordered_repaired,
        "\"wrong\"",
        7,
    );
}

#[test]
fn task_3a_shared_capacity_and_own_failed_prerequisite() {
    let valid = "width #I32 = 3\n\
        input #[3 I32] = [1, 2, 3]\n\
        Inner = (items [width I32], spare I32 = width)\n\
        value #Inner = Inner(items = input, spare = 9)\n\
        result = value.spare\n";
    let (ast, _, _) = parse_single_file_ast(valid);
    assert_eq!(folded_result_i32(&ast), i32_value(9), "{valid}");

    let mismatch = "width #I32 = 3\n\
        Inner = (items [width I32], spare I32 = width)\n\
        value #Inner = Inner(items = \"bad\", spare = 9)\n";
    let failure = parse_single_file_ast_diagnostic(mismatch);
    let rendered =
        crate::compiler_frontend::compiler_messages::render::terse::format_terse_compilation_result(
            &failure,
        )
        .join("\n");
    assert!(
        rendered.contains("[3 I32]"),
        "expected [3 I32], got:\n{rendered}"
    );

    let failed_cap = "bad_capacity #I32 = unknown_constant\n\
        Bad = (items [bad_capacity I32] = missing_default)\n";
    let failure = parse_single_file_ast_diagnostic(failed_cap);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0034", None);
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        failed_cap,
        "unknown_constant",
        16,
    );
}

#[test]
fn task_3b_admits_default_arguments_before_demanding_constant_operands() {
    // Field-default witness: unknown label must win over the un-admitted operand's failure.
    let field_bad_label = "take #{value I32 -> I32: return value}\n\
        Box = (n I32 = take(wrong = broken))\n\
        broken #I32 = 1 // 0\n";
    let failure = parse_single_file_ast_diagnostic(field_bad_label);
    assert_eq!(ast_error_count(&failure), 1, "{field_bad_label}");
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0054",
        Some("invalid_call_shape.named_argument_not_found"),
    );
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        field_bad_label,
        "wrong",
        5,
    );

    // Repairing the label admits `broken` and exposes its divide-by-zero.
    let field_bad_value = "take #{value I32 -> I32: return value}\n\
        Box = (n I32 = take(value = broken))\n\
        broken #I32 = 1 // 0\n";
    let failure = parse_single_file_ast_diagnostic(field_bad_value);
    assert_eq!(ast_error_count(&failure), 1, "{field_bad_value}");
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );

    // Repairing `broken` proves the wait suspends inside call arguments and resumes cleanly.
    let field_valid = "take #{value I32 -> I32: return value}\n\
        Box = (n I32 = take(value = broken))\n\
        broken #I32 = 7\n\
        out #I32 = Box().n\n\
        result = out\n";
    let (ast, _, _) = parse_single_file_ast(field_valid);
    assert_eq!(folded_result_i32(&ast), i32_value(7), "{field_valid}");

    // Parameter-default witness: identical contract for callable defaults.
    let param_bad_label = "take #{value I32 -> I32: return value}\n\
        pick #{n I32 = take(wrong = broken) -> I32: return n}\n\
        broken #I32 = 1 // 0\n";
    let failure = parse_single_file_ast_diagnostic(param_bad_label);
    assert_eq!(ast_error_count(&failure), 1, "{param_bad_label}");
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0054",
        Some("invalid_call_shape.named_argument_not_found"),
    );
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        param_bad_label,
        "wrong",
        5,
    );

    let param_bad_value = "take #{value I32 -> I32: return value}\n\
        pick #{n I32 = take(value = broken) -> I32: return n}\n\
        broken #I32 = 1 // 0\n";
    let failure = parse_single_file_ast_diagnostic(param_bad_value);
    assert_eq!(ast_error_count(&failure), 1, "{param_bad_value}");
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );

    let param_valid = "take #{value I32 -> I32: return value}\n\
        pick #{n I32 = take(value = broken) -> I32: return n}\n\
        broken #I32 = 7\n\
        out #I32 = pick()\n\
        result = out\n";
    let (ast, _, _) = parse_single_file_ast(param_valid);
    assert_eq!(folded_result_i32(&ast), i32_value(7), "{param_valid}");

    // Authored operand order across waits: `ok_const` completes before `wrong` rejects `broken`.
    let order_bad_label = "take #{first I32, second I32 -> I32: return first + second}\n\
        Box = (n I32 = take(second = ok_const, wrong = broken))\n\
        ok_const #I32 = 1\n\
        broken #I32 = 1 // 0\n";
    let failure = parse_single_file_ast_diagnostic(order_bad_label);
    assert_eq!(ast_error_count(&failure), 1, "{order_bad_label}");
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0054",
        Some("invalid_call_shape.named_argument_not_found"),
    );
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        order_bad_label,
        "wrong",
        5,
    );

    let order_bad_value = "take #{first I32, second I32 -> I32: return first + second}\n\
        Box = (n I32 = take(second = ok_const, first = broken))\n\
        ok_const #I32 = 1\n\
        broken #I32 = 1 // 0\n";
    let failure = parse_single_file_ast_diagnostic(order_bad_value);
    assert_eq!(ast_error_count(&failure), 1, "{order_bad_value}");
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );
}

#[test]
fn task_3c_pending_field_omissions_stay_in_real_slots() {
    // Middle omission with out-of-order named operands.
    let middle = "Trio = (x I32, y I32 = 2, z I32)\n\
        make #{-> Trio: return Trio(z = 3, x = 1)}\n\
        out #[I32] = [make().x, make().y, make().z]\n\
        result = out\n";
    let (ast, _, _) = parse_single_file_ast(middle);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, middle),
        &[1, 2, 3],
    );

    // Nested constructor and TIR omission.
    let nested_tir = "Leaf = (n I32 = 5)\n\
        Envelope = (n I32 = Leaf().n)\n\
        out #String = [:[Envelope().n]]\n\
        result = out\n";
    assert_folded_text_result(nested_tir, "5");

    // Projecting only one field must still enforce an omitted sibling's dependency cycle.
    let omitted_cycle = "Trio = (x I32, y I32 = observed, z I32)\n\
        choose #{-> I32:\n\
            trio = Trio(z = 3, x = 1)\n\
            return trio.x\n\
        }\n\
        observed #I32 = choose()\n";
    let failure = parse_single_file_ast_diagnostic(omitted_cycle);
    assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);

    // Explicit `none` overrides a non-none optional default.
    let explicit_none = "Item = (value I32? = 9)\n\
        read #{-> I32:\n\
            item = Item(value = none)\n\
            return if item.value is |v| then v else 0\n\
        }\n\
        out #I32 = read()\n\
        result = out\n";
    let (ast, _, _) = parse_single_file_ast(explicit_none);
    assert_eq!(folded_result_i32(&ast), i32_value(0), "{explicit_none}");

    // Fresh graph materialisation: mutating one default copy leaves another independent.
    let fresh_graph = "Box = (items [I32] = [10])\n\
        run #{-> I32:\n\
            first ~= Box()\n\
            second = Box()\n\
            ~first.items.push(20)\n\
            return first.items.length() * 10 + second.items.length()\n\
        }\n\
        out #I32 = run()\n\
        result = out\n";
    let (ast, _, _) = parse_single_file_ast(fresh_graph);
    assert_eq!(folded_result_i32(&ast), i32_value(21), "{fresh_graph}");

    // Choice variant with common and payload defaults.
    let variant_defaults = "Packet = (\n\
        version I32 = 1,\n\
        :\n\
        Data = (size I32 = 42),\n\
    )\n\
    read #{-> I32:\n\
        packet = Packet::Data()\n\
        if packet {\n\
            case Data |size|: return packet.version * 100 + size\n\
        }\n\
    }\n\
    out #I32 = read()\n\
    result = out\n";
    let (ast, _, _) = parse_single_file_ast(variant_defaults);
    assert_eq!(
        folded_result_i32(&ast),
        i32_value(142),
        "{variant_defaults}"
    );

    // Derived inline child default completed children-first.
    let derived_inline = "Outer = (inner = (x I32 = 4, y I32 = 5))\n\
        out #I32 = Outer().inner.x * 10 + Outer().inner.y\n\
        result = out\n";
    let (ast, _, _) = parse_single_file_ast(derived_inline);
    assert_eq!(folded_result_i32(&ast), i32_value(45), "{derived_inline}");

    // Supplying every slot cannot hide an invalid authored default at final validation.
    let invalid_unused = "Box = (x I32, y I32 = \"wrong\")\n\
        out #I32 = Box(x = 1, y = 2).x\n";
    let failure = parse_single_file_ast_diagnostic(invalid_unused);
    assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
}

#[test]
fn task_4_capacity_alias_prefix_validates_trait_before_unrelated_constant() {
    let both_invalid = "unrelated #I32 = \"wrong\"\n\
        capacity #I32 = 2\n\
        Alias as [capacity I32]\n\
        BAD_TRAIT = {\n\
            show {This -> Unknown}\n\
        }\n";
    let failure = parse_single_file_ast_diagnostic(both_invalid);
    assert_eq!(ast_error_count(&failure), 1, "{both_invalid}");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0035", None);
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        both_invalid,
        "Unknown",
        7,
    );

    // Repairing the trait exposes the unrelated invalid constant.
    let bad_constant = both_invalid.replace("Unknown", "I32");
    let failure = parse_single_file_ast_diagnostic(&bad_constant);
    assert_eq!(ast_error_count(&failure), 1, "{bad_constant}");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        &bad_constant,
        "\"wrong\"",
        7,
    );

    // Repairing the unrelated constant keeps the trait error.
    let bad_trait = both_invalid.replace("\"wrong\"", "1");
    let failure = parse_single_file_ast_diagnostic(&bad_trait);
    assert_eq!(ast_error_count(&failure), 1, "{bad_trait}");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0035", None);
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &bad_trait, "Unknown", 7);
}

#[test]
fn task_4_trait_requirement_uses_constant_dependent_alias() {
    let source = "capacity #I32 = 2\n\
        Words as [capacity I32]\n\
        HAS_WORDS = {\n\
            words {This -> Words}\n\
        }\n\
        Box = (a I32, b I32)\n\
        words #{this Box -> Words:\n\
            return [this.a, this.b]\n\
        }\n\
        out #Words = Box(a = 3, b = 4).words()\n\
        result = out\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[3, 4]);
}

#[test]
fn task_4_core_only_pre_trait_work_preserves_user_trait_rejection() {
    // A Custom Type not demanded by any waiting alias must still be validated
    // against user traits in the full walk.
    let via_alias_constant = "USER_TRAIT = {\n\
            show {This -> I32}\n\
        }\n\
        Bad = (x USER_TRAIT, count I32)\n\
        capacity #I32 = 2\n\
        Alias as [capacity I32]\n";
    let failure = parse_single_file_ast_diagnostic(via_alias_constant);
    assert_eq!(ast_error_count(&failure), 1, "{via_alias_constant}");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0075", None);
    let field_use = via_alias_constant.find("x USER_TRAIT").unwrap() + 2;
    let primary = ast_error_primary_span(diagnostic)
        .expect("authored diagnostic span")
        .local()
        .inline_range()
        .expect("short span");
    assert_eq!(primary.start() as usize, field_use);
    assert_eq!(primary.end() as usize, field_use + "USER_TRAIT".len());

    // Same rejection even when a constant referenced by a waiting alias touches `Bad`.
    let touched_by_alias_prerequisite = "USER_TRAIT = {\n\
            show {This -> I32}\n\
        }\n\
        Bad = (x USER_TRAIT, n I32)\n\
        capacity #I32 = Bad(x = 1, n = 2).n\n\
        Alias as [capacity I32]\n";
    let failure = parse_single_file_ast_diagnostic(touched_by_alias_prerequisite);
    assert_eq!(
        ast_error_count(&failure),
        1,
        "{touched_by_alias_prerequisite}"
    );
    assert_ast_diagnostic(&failure, "MOTH-RULE-0075", None);
}

#[test]
fn task_5_extended_span_dependency_order_follows_authored_order() {
    // Task 3B deferred constant operands until argument routing, so `Holder`'s field default
    // parses `right + left` directly and reports `right` first even when >4 MiB padding forces
    // both operand sites to use extended spans.
    let padding = " ".repeat(4 * 1024 * 1024 + 64);
    let source = format!(
        "Holder = (n I32 = {padding}right + left)\n\
         left #I32 = 1 // 0\n\
         right #I32 = \"wrong\"\n"
    );
    let failure = parse_single_file_ast_diagnostic(&source);
    assert_eq!(
        ast_error_count(&failure),
        1,
        "extended-span Holder default should fail once"
    );
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let primary_span = ast_error_primary_span(diagnostic).expect("primary span");
    assert!(
        primary_span.local().inline_range().is_none(),
        "right failure should use an extended span"
    );

    // Distinct check with inline spans confirms the same winner (`right`).
    let inline = "Holder = (n I32 = right + left)\n\
         left #I32 = 1 // 0\n\
         right #I32 = \"wrong\"\n";
    let inline_failure = parse_single_file_ast_diagnostic(inline);
    assert_eq!(ast_error_count(&inline_failure), 1, "{inline}");
    assert_ast_diagnostic(&inline_failure, "MOTH-TYPE-0001", None);
}

#[test]
fn default_argument_label_fails_before_nested_const_contracts() {
    for source in [
        "take #{value I32 -> I32: return value}\n\
         Box = (n I32 = take(wrong = bad([])))\n\
         broken #I32 = 1 // 0\n\
         bad #{items [broken I32] -> I32: return 1}\n",
        "take #{value I32 -> I32: return value}\n\
         Box = (n I32 = take(wrong = broken))\n\
         broken #I32 = 1 // 0\n",
        "take #{value I32 -> I32: return value}\n\
         f #{n I32 = take(wrong = bad([])) -> I32: return n}\n\
         broken #I32 = 1 // 0\n\
         bad #{items [broken I32] -> I32: return 1}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0054",
            Some("invalid_call_shape.named_argument_not_found"),
        );
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "wrong", 5);
    }

    let fixed_label = "take #{value I32 -> I32: return value}\n\
         Box = (n I32 = take(value = bad([])))\n\
         broken #I32 = 1 // 0\n\
         bad #{items [broken I32] -> I32: return 1}\n";
    let failure = parse_single_file_ast_diagnostic(fixed_label);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );

    let fixed_both = "take #{value I32 -> I32: return value}\n\
         Box = (n I32 = take(value = bad([])))\n\
         broken #I32 = 1\n\
         bad #{items [broken I32] -> I32: return 1}\n";
    let _ = parse_single_file_ast(fixed_both);
}
