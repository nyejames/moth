//! Slot capture, iteration, presence and replay at structural occurrences.

use super::*;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;

#[cfg(feature = "benchmark_counters")]
#[test]
fn typed_wrapper_schema_is_shared_by_binding_and_receiver_intake() {
    use crate::compiler_frontend::instrumentation::{
        AstCounter, lock_counter_test, reset_ast_counters, test_read_ast_counter,
    };
    let _guard = lock_counter_test();
    reset_ast_counters();
    parse_single_file_ast(concat!(
        "wrap #[I32] = [:[0][from 1]]\n",
        "first #= [wrap, 1:]\n",
        "second #= [wrap, 2:]\n",
    ));
    assert_eq!(test_read_ast_counter(AstCounter::TirSlotSchemaWalks), 1);

    reset_ast_counters();
    parse_single_file_ast(concat!(
        "wrap #String = [:[from = \"a\"]]\n",
        "result #[8 Char] = [wrap:]\n",
        "value = result\n",
    ));
    assert_eq!(test_read_ast_counter(AstCounter::TirSlotSchemaWalks), 1);
}

#[test]
fn typed_ordered_slots_splice_members_in_wrapper_order() {
    let source = concat!(
        "surround #[I32] = [:[0][from 1][99]]\n",
        "numbers #[I32] = [1, 2, 3]\n",
        "result = [surround, numbers:]\n",
    );
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, source),
        &[0, 1, 2, 3, 99],
    );
}

#[test]
fn fixed_character_slot_replays_into_the_receiving_construction() {
    for (application, expected) in [("[frame:]", "<b>"), ("[frame, \"ok\":]", "<ok>")] {
        let source =
            format!("frame #[8 Char] = [:<[from 1 = \"b\"]>]\nresult [8 Char] = {application}\n",);
        let (ast, _, _) = parse_single_file_ast(&source);
        let members = folded_collection(&ast, &source);
        let characters: String = members
            .iter()
            .map(|id| match ast.const_values.payload(*id) {
                Some(ConstValuePayload::Char(character)) => *character,
                _ => panic!("expected folded characters"),
            })
            .collect();
        assert_eq!(characters, expected);
    }
}

#[test]
fn character_slots_execute_in_source_order_and_replay_only_the_result() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for output in ["String", "[64 Char]"] {
            let declarations = format!(
                "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
                 overflow #{{n I32 -> I32: return 2147483647 + n}}\n"
            );
            for (slots, application, expected, calls) in [
                ("[from 1]", "[frame, divide(2):]", "3", 1),
                ("X[if from show:[from 1]]", "[frame, divide(2):]", "X", 1),
                ("[from 1][from 1]", "[frame, divide(2):]", "33", 1),
                (
                    "[from 2][from 1]",
                    "[frame, divide(2), divide(3):]",
                    "23",
                    2,
                ),
                ("[from a][from a]", "[frame:[in a:[divide(2)]]]", "33", 1),
                ("[from a][from a]", "[frame:[in a:[:[divide(2)]]]]", "33", 1),
                ("[from 1][from 1]", "[frame, divide(2), if true:]", "33", 1),
                (
                    "[if from a:Y]",
                    "[frame:[in a:[loop 0 to 1:[divide(0)]]]]",
                    "Y",
                    0,
                ),
                ("[if from:Y]", "[frame, loop 0 to 1:[divide(2)]]", "Y", 1),
                ("[if from:Y]", "[frame, loop 0 to 0:X]", "", 0),
            ] {
                let source = format!(
                    "{declarations}frame #{output} = [:{slots}]\n\
                     out #{output} = {application}\ntext #String = [:[out]]\nresult = text\n"
                );
                let (ast, _, strings) = parse_single_file_ast(&source);
                let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast)
                else {
                    panic!("expected folded text for {source}");
                };
                assert_eq!(strings.resolve(*text), expected, "{source}");
                assert_eq!(
                    ast.const_values.execution_meter().borrow().entered_calls,
                    calls,
                    "{source}"
                );
            }
            for (slots, application) in [
                ("[from 2][from 1]", "[frame, divide(0), overflow(1):]"),
                ("X[if from show:[from a]]", "[frame:[in a:[divide(0)]]]"),
                (
                    "[from b][from a]",
                    "[frame:[in a:[divide(0)]][in b:[overflow(1)]]]",
                ),
                (
                    "[from 2][from 1]",
                    "[frame:[if true:[divide(0)]][overflow(1)]]",
                ),
                (
                    "[from 1][from a]",
                    "[frame, [in a:[divide(0)]], overflow(1):]",
                ),
            ] {
                let failure = parse_single_file_ast_diagnostic(&format!(
                    "{declarations}frame #{output} = [:{slots}]\nout #{output} = {application}\n"
                ));
                assert_ast_diagnostic(
                    &failure,
                    "MOTH-RULE-0053",
                    Some("compile_time_evaluation_error.divide_by_zero"),
                );
            }
        }
    }
}

#[test]
fn retained_character_replay_is_local_to_each_loop_iteration() {
    let source = concat!(
        "Record = (value I32)\n",
        "number #{this Record -> I32: return this.value}\n",
        "frame #String = [:[from 1][from 1]]\n",
        "out #String = [loop 0 to 2:[frame, Record(3).number():]]\n",
        "result = out\n",
    );
    let (ast, _, strings) = parse_single_file_ast(source);
    let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
        panic!("expected folded iteration text");
    };
    assert_eq!(strings.resolve(*text), "3333");
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 2);
}

#[test]
fn retained_character_children_replay_at_each_slot_occurrence() {
    for (application, expected) in [
        ("[frame:[:[Record(3).number()]]]", "<3><3>"),
        ("[outer:[inner:[:[Record(3).number()]]]]", "<3><3>"),
        ("[frame:[if Record(3).number() is 3:[\"\"]]]", "<><>"),
        ("[frame:[if Record(3).number() is 1:[\"\"]]]", ""),
        ("[hidden, Record(3).number():]", "X"),
    ] {
        let source = format!(
            "Record = (value I32)\n\
             frame #String = [:[loop from [String] |item|:<[item]>][loop from [String] |item|:<[item]>]]\n\
             inner #String = [:[loop from [String] |item|:<[item]>]]\n\
             outer #String = [:[from][from]]\n\
             hidden #String = [:X[if from show:[from 1]]]\n\
             out #String = {application}\n\
             number #{{this Record -> I32: return this.value}}\n\
             result = out\n"
        );
        let (ast, _, strings) = parse_single_file_ast(&source);
        let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
            panic!("expected replayed text for {application}");
        };
        assert_eq!(strings.resolve(*text), expected, "{application}");
        assert_eq!(
            ast.const_values.execution_meter().borrow().entered_calls,
            1,
            "{application}"
        );
    }
}

#[test]
fn staged_slot_arguments_remain_closed_and_run_once_before_replay() {
    for (slots, application) in [
        ("[from 1][from 1]", "[frame, divide(2):]"),
        ("[from a][from a]", "[frame:[in a:[divide(2)]]]"),
    ] {
        for (output, result) in [
            ("String", "I32: return 6 // n"),
            ("[2 Char]", "Char: return '3'"),
            ("[22 Char]", "I32: return 6 // n"),
        ] {
            let source = format!(
                "divide #{{n I32 -> {result}}}\n\
                 frame #{output} = [:{slots}]\n\
                 echo #{{text {output} -> {output}: return text}}\n\
                 result = echo({application})\n"
            );
            let (ast, _, strings) = parse_single_file_ast(&source);
            assert_eq!(
                ast.const_values.execution_meter().borrow().entered_calls,
                2,
                "{source}"
            );
            match folded_result(&ast) {
                ConstValuePayload::String(ConstStringValue::Text(id)) if output == "String" => {
                    assert_eq!(strings.resolve(*id), "33", "{source}");
                }
                ConstValuePayload::Collection(items) if output != "String" => {
                    assert_eq!(items.len(), 2, "{source}");
                    for item in items {
                        assert!(
                            matches!(
                                ast.const_values.payload(*item),
                                Some(ConstValuePayload::Char('3'))
                            ),
                            "{source}"
                        );
                    }
                }
                _ => panic!("expected repeated text for {source}"),
            }
            if output == "[22 Char]" {
                let narrow = source.replace("[22 Char]", "[21 Char]");
                let failure = parse_single_file_ast_diagnostic(&narrow);
                let (diagnostic, _) = assert_capacity_overflow(&failure);
                assert_inline_span_at_marker(
                    ast_error_primary_span(diagnostic),
                    &narrow,
                    "[frame",
                    1,
                );
                assert_eq!(ast_error_count(&failure), 1);
            }
        }
    }
}

#[test]
fn ordinary_hidden_and_reordered_slots_capture_in_source_order() {
    let calls =
        "divide #{n I32 -> I32: return 6 // n}\noverflow #{n I32 -> I32: return 2147483647 + n}\n";
    let hidden = "frame #String = [:X[if from show:[from a]]]\n";
    let valid = format!("{calls}{hidden}result = [frame:[in a:[divide(2)]]]\n");
    let (ast, _, strings) = parse_single_file_ast(&valid);
    let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
        panic!("expected visible part of the wrapper");
    };
    assert_eq!(strings.resolve(*text), "X");
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
    for (body, reason, marker) in [
        (format!("{hidden}result = [frame:[in a:[divide(0)]]]"), "divide_by_zero", "//"),
        (format!("{hidden}read {{n I32 -> String: return [frame:[in a:[n][divide(0)]]]}}"), "divide_by_zero", "//"),
        ("frame #String = [:X[from b][from a]]\nresult = [frame:[in a:[divide(0)]][in b:[overflow(1)]]]".to_owned(), "divide_by_zero", "//"),
        ("frame #String = [:X[from b][from a]]\nresult = [frame:[in b:[overflow(1)]][in a:[divide(0)]]]".to_owned(), "integer_overflow", "+"),
    ] {
        let source = format!("{calls}{body}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0053", Some(&format!("compile_time_evaluation_error.{reason}")));
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, marker, marker.len());
    }
}

#[track_caller]
fn assert_const_slot_failure(source: &str, reason: &str, operator: &str) {
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some(&format!("compile_time_evaluation_error.{reason}")),
    );
    assert_eq!(ast_error_count(&failure), 1, "{source}");
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        source,
        operator,
        operator.len(),
    );

    let label = diagnostic
        .durable_labels()
        .find(|label| matches!(label.message, DurableLabelMessage::ConstCallSite))
        .expect("expected an authored const call site");
    let SiteRef::Local(span) = label.site else {
        panic!("expected a local const call site for {source}");
    };
    let range = span.local().inline_range().expect("short call site");
    assert_eq!(
        range.start() as usize,
        source.find("f(").expect("fixture call"),
        "{source}"
    );
}

#[test]
fn inactive_text_reads_still_evaluate_their_supplies_on_entry() {
    for (reads, supplies) in [
        ("[if false:[from l String]]", "[in l, [:[1 // n]]]"),
        ("[if false:[from l]]", "[in l:[:[1 // n]]]"),
        ("[if from l:G][if false:[from l]]", "[in l:[1 // n]]"),
        (
            "[loop from rows [String] |row|:[from style][row]]",
            "[in style:[1 // n]][in rows, []]",
        ),
    ] {
        let source = format!(
            "w #String = [:{reads}]\n\
             f #{{n I32 -> String: return [w:{supplies}]}}\n\
             x #= f(0)\n\
             [:result=[x]]\n"
        );
        assert_const_slot_failure(&source, "divide_by_zero", "//");
    }
}

#[test]
fn mixed_text_and_number_slots_evaluate_in_authored_order() {
    let number = "[in r, 2147483647 + n]";
    for (read, text) in [
        ("[from l String]", "[in l, [:[1 // (n - 1)]]]"),
        ("[from l]", "[in l:[1 // (n - 1)]]"),
    ] {
        for (first, second, reason, operator) in [
            (text, number, "divide_by_zero", "//"),
            (number, text, "integer_overflow", "+"),
        ] {
            let source = format!(
                "w #String = [:[from r I32][if false:{read}]]\n\
                 f #{{n I32 -> String: return [w:{first}{second}]}}\n\
                 x #= f(1)\n"
            );
            assert_const_slot_failure(&source, reason, operator);
        }
    }
}

#[test]
fn unselected_collecting_applications_and_operands_do_not_execute() {
    for (reads, body, expected) in [
        (
            "[if true:[from l]]",
            "[:X[if false:[w:[in l:[1 // n]]]]]",
            "X",
        ),
        (
            "[from l = \"fallback\"]",
            "[w:[in l:[if false:[1 // n]]]]",
            "",
        ),
    ] {
        let source = format!(
            "w #String = [:{reads}]\n\
             f #{{n I32 -> String: return {body}}}\n\
             x #= f(0)\nresult = x\n"
        );
        assert_folded_text_result(&source, expected);
    }
}

#[test]
fn text_reads_replay_without_reexecuting_supplies() {
    let value = "[:x[loop 0 to n:[if false:unused]]]";
    for (reads, supplies, expected) in [
        (
            "[from l String][from l String]",
            format!("[in l, {value}]"),
            "xx",
        ),
        (
            "[from l][from l]",
            format!("[in l:{value}][in l:y]"),
            "xyxy",
        ),
        (
            "[if from l:G][if false:[from l][from l]]",
            format!("[in l:{value}]"),
            "G",
        ),
    ] {
        // The extra iteration emits nothing and costs one step, regardless of how often we read it.
        let [one_visit, two_visits] = [1, 2].map(|n| {
            let source = format!(
                "w #String = [:{reads}]\n\
                 f #{{n I32 -> String: return [w:{supplies}]}}\n\
                 x #= f({n})\nresult = x\n"
            );
            let (ast, _, strings) = parse_single_file_ast(&source);
            let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast)
            else {
                panic!("expected folded text for {source}");
            };
            assert_eq!(strings.resolve(*text), expected, "{source}");
            ast.const_values.execution_meter().borrow().steps
        });
        assert_eq!(two_visits, one_visit + 1, "{reads} with {supplies}");
    }
}

#[test]
fn conditional_ordered_applications_distinguish_skipped_and_selected_empty() {
    for (child, expected) in [
        ("if off():[1]", &[7, 2][..]),
        ("if not off():[empty]", &[7, 7, 2][..]),
    ] {
        let source = format!(
            "off #{{-> Bool: return false}}\nempty #[I32] = []\nmark #[I32] = [:[7][from]]\n\
            echo #{{v [I32] -> [I32]: return v}}\nresult = echo([:[mark, {child}][mark:[2]]])\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(
            &ast.const_values,
            folded_collection(&ast, &source),
            expected,
        );
        assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 2);
    }
}

#[test]
fn a_call_inside_a_required_fold_materialises_its_empty_argument() {
    let header = "off #{-> Bool: return false}\n";
    for (ty, result) in [
        ("String", "[:x[echo([if off():X])]]"),
        ("[I32]", "[:[1][echo([if off():[1]])]]"),
    ] {
        let source = format!(
            "{header}echo #{{v {ty} -> {ty}: assert(v.length() is 0)\n return v}}\n\
            output #{ty} = {result}\nresult = output\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(
            ast.const_values.execution_meter().borrow().entered_calls,
            2,
            "{source}"
        );
    }
}

#[test]
fn ordinary_presence_only_applications_publish_their_ordered_value() {
    for payload in ["", "[1]", "[divide(0)]", "[loop 0 to divide(0):[1]]"] {
        let source = format!(
            "divide #{{n I32 -> I32: return 6 // n}}\n\
             named #[I32] = [:[if from ready:[6]]]\n\
             result [I32] = [named:[in ready:{payload}]]\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[6]);
        assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 0);
    }
}

#[test]
fn conditional_loop_in_a_staged_slot_stays_eligible_until_selection() {
    let source = "off #{-> Bool: return false}\n\
        frame #String = [:A[from key]]\n\
        echo #{text String -> String: return text}\n\
        result = echo([frame:[in key:[loop off():X]]])\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 2);
    let invalid = parse_single_file_ast_diagnostic(&source.replace("false", "true"));
    assert_ast_diagnostic(
        &invalid,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.template_conditional_loop_const_true"),
    );
}

#[test]
fn ordinary_loop_captures_follow_header_and_precede_body_only_on_entry() {
    let header = "divide #{n I32 -> I32: return 6 // n}\n\
        overflow #{n I32 -> I32: return 2147483647 + n}\n\
        frame #String = [:[from 1]X[from]]\n";
    for (limit, reason) in [("n", "divide_by_zero"), ("overflow(1)", "integer_overflow")] {
        let source = format!(
            "{header}read {{n I32 -> String: return [frame, divide(0), loop 0 to {limit}:[overflow(1)]]}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some(&format!("compile_time_evaluation_error.{reason}")),
        );
    }
    let source = format!(
        "{header}read {{n I32 -> String: return [:[n][frame, divide(0), loop 0 to divide(7):[overflow(1)]]]}}\n"
    );
    let (ast, _, _) = parse_single_file_ast(&source);
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
    for construction in [
        "[frame, divide(0), loop 0 to 1:[if false:x]]",
        "[guard, loop 0 to 1:[divide(0)]]",
    ] {
        let source = format!("{header}guard #String = [:X[if from:Y]]\nresult = {construction}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.divide_by_zero"),
        );
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, "//", 2);
    }
    for (slots, construction) in [
        ("[if from:Y]", "[guard, loop 0 to 0:[divide(0)]]"),
        (
            "[if from key:Y]",
            "[guard:[in key:[loop 0 to 1:[divide(0)]]]]",
        ),
    ] {
        let source = format!("{header}guard #String = [:X{slots}]\nresult = {construction}\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(
            ast.const_values.execution_meter().borrow().entered_calls,
            0,
            "{source}"
        );
    }
}

#[test]
fn projected_slot_replay_keeps_the_contributions_own_guard() {
    let source = "Record = (value I32)\n\
        number #{this Record -> I32: return this.value}\n\
        panel #[I32] = [:[from data][from data]]\n\
        author #[I32] = [:[panel:[in data:[if from quiet:[Record(7).number()]]]][from tail]]\n\
        a #[I32] = [author:[in quiet:]]\n\
        b #[I32] = [author:[in tail:[9]]]\n\
        both #[I32] = [:[a][b]]\nresult = both\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, source),
        &[7, 7, 9],
    );
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
}

#[test]
fn projected_record_leaves_keep_the_selected_iterations_members() {
    let source = "Record = (value I32)\n\
        number #{this Record -> I32: return this.value}\n\
        yes #{-> Bool: return true}\nRow = (data [I32])\n\
        frame #[Row] = [:[if yes():[loop 1 to 3 |i|:[Row([:[i]])]]][from]]\n\
        out #[Row] = [frame:]\nresult = out\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let rows = folded_collection(&ast, source);
    assert_eq!(rows.len(), 2);
    for (&row, expected) in rows.iter().zip([1, 2]) {
        let Some(ConstValuePayload::Record(fields)) = ast.const_values.payload(row) else {
            panic!("expected record");
        };
        let Some(ConstValuePayload::Collection(values)) = ast.const_values.payload(fields[0].value)
        else {
            panic!("expected row contents");
        };
        assert_i32_items(&ast.const_values, values, &[expected]);
    }
}

#[test]
fn projected_inline_rows_distinguish_absence_from_empty_members() {
    let source = "Record = (value I32)\n\
        number #{this Record -> I32: return this.value}\n\
        inner #[I32] = [:[from]]\n\
        frame #[[I32]] = [:[inner:[from]][[Record(3).number()]]]\n\
        a #[[I32]] = [frame:]\nb #[[I32]] = [frame:[([])]]\n\
        both #[[I32]] = [:[a][b]]\nresult = both\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let rows = folded_collection(&ast, source);
    assert_eq!(rows.len(), 3);
    for (&row, expected) in rows.iter().zip([&[3][..], &[], &[3]]) {
        let Some(ConstValuePayload::Collection(values)) = ast.const_values.payload(row) else {
            panic!("expected a grouped member");
        };
        assert_i32_items(&ast.const_values, values, expected);
    }
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
}

#[test]
fn ordered_slot_calls_survive_an_absent_guard_around_their_occurrences() {
    for output in ["[I32]", "[8 I32]"] {
        let declarations = format!(
            "Record = (value I32)\n\
             overflow #{{n I32 -> I32: return 2147483647 + n}}\n\
             frame #{output} = [:[7][if from show:[from 1][from 1]]]\n"
        );
        let method = "number #{this Record -> I32: return 6 // this.value}";
        for (application, expected, calls) in [
            ("[frame, Record(2).number():]", &[7][..], 1),
            (
                "[frame, Record(2).number():[in show:[Record(0).number()]]]",
                &[7, 3, 3][..],
                1,
            ),
            ("[frame, Record(2).number():[in show:]]", &[7, 3, 3][..], 1),
            ("[frame:[in show:[Record(0).number()]]]", &[7][..], 0),
        ] {
            let source =
                format!("{declarations}out #{output} = {application}\n{method}\nresult = out\n");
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
        for (slots, application) in [
            (
                "[if from show:[from a]]",
                "[hidden:[in a:[Record(0).number()]]]",
            ),
            (
                "[from 2][if from show:[from 1]]",
                "[hidden, Record(0).number(), overflow(1):]",
            ),
        ] {
            let failure = parse_single_file_ast_diagnostic(&format!(
                "{declarations}hidden #{output} = [:[7]{slots}]\nout #{output} = {application}\n{method}\n"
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
fn retained_calls_follow_slot_types_inside_an_ordered_text_collection() {
    let declarations = concat!(
        "Record = (value I32)\n",
        "overflow #{n I32 -> String: return [:[2147483647 + n]]}\n",
        "frame #[String] = [:[ :X[if from show:[from 1][from 1]]][from 2]]\n",
    );
    let method = "number #{this Record -> I32: return 6 // this.value}";
    for (fill, expected) in [("", "X"), ("[in show:]", "X33")] {
        let source = format!(
            "{declarations}out #[String] = [frame, Record(2).number(), \"ok\":{fill}]\n{method}\nresult = out\n"
        );
        let (ast, _, strings) = parse_single_file_ast(&source);
        let [first, second] = folded_collection(&ast, &source) else {
            panic!("expected two text members: {source}");
        };
        for (&id, value) in [(first, expected), (second, "ok")] {
            let Some(ConstValuePayload::String(ConstStringValue::Text(text))) =
                ast.const_values.payload(id)
            else {
                panic!("expected a text member: {source}");
            };
            assert_eq!(strings.resolve(*text), value, "{source}");
        }
        assert_eq!(
            ast.const_values.execution_meter().borrow().entered_calls,
            1,
            "{source}"
        );
    }
    let failure = parse_single_file_ast_diagnostic(&format!(
        "{declarations}out #[String] = [frame, Record(0).number(), overflow(1):]\n{method}\n"
    ));
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );
}

#[test]
fn ordered_string_child_completes_default_only_wrapper() {
    let source =
        "card #= [:<[from = \"default\"]>]\nwords #[String] = [:[card:]]\nresult = words\n";
    let (ast, _, strings) = parse_single_file_ast(source);
    let [member] = folded_collection(&ast, source) else {
        panic!("expected one string")
    };
    let Some(ConstValuePayload::String(
        crate::compiler_frontend::ast::const_values::store::ConstStringValue::Text(id),
    )) = ast.const_values.payload(*member)
    else {
        panic!("expected a completed string")
    };
    assert_eq!(strings.resolve(*id), "<default>");
}

#[test]
fn inferred_guard_bodies_share_the_output_without_using_the_routed_payload() {
    let source = "wrap #= [:[1][if from active:][if from active:[2]]]\nitems #= [wrap:[in active:[3]]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[1, 2]);

    let source =
        "wrap #= [:[if from active:[2]]]\nitems #= [wrap:[in active:[3]]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[2]);
}

#[track_caller]
fn assert_head_overflow(source: &str) {
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.integer_overflow"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "+", 1);
}

#[test]
fn const_head_effects_begin_on_entry_even_without_emission() {
    for head in [
        "2147483647 + n, [:[8][from]]",
        "[:[8][from 1][from]], 2147483647 + n",
    ] {
        let source = format!(
            "run #{{n I32 -> [I32]: return [{head}, loop 0 to n:[if false:[n]]] }}\nitems #= run(1)\nresult = items\n"
        );
        assert_head_overflow(&source);
        let skipped = source
            .replace("run(1)", "run(0)")
            .replace("2147483647 + n", "2147483647 + (1 - n)");
        let (ast, _, _) = parse_single_file_ast(&skipped);
        assert!(folded_collection(&ast, &skipped).is_empty());
    }
}

#[test]
fn const_character_head_argument_runs_on_entry_not_emission() {
    let source = "run #{n I32 -> [32 Char]: return [[:A[from 1][from]], 2147483647 + n, loop 0 to 1:[if false:x]]}\nitems #= run(1)\nresult = items\n";
    assert_head_overflow(source);
    let skipped = source.replace("loop 0 to 1", "loop 0 to 0");
    let (ast, _, _) = parse_single_file_ast(&skipped);
    assert!(folded_collection(&ast, &skipped).is_empty());
}

#[test]
fn const_guard_only_insert_discards_the_loop_but_owning_guard_runs_it() {
    let source = "run #{n I32 -> [I32]: return [[:[6][if from ready:[7]]]:[in ready:[loop 0 to (2147483647 + n):[n]]]]}\nitems #= run(1)\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[6, 7]);
    let owning = "run #{n I32 -> [I32]: return [[:[6][if from:[7]]], loop 0 to n:[2147483647 + n]]}\nitems #= run(1)\n";
    assert_head_overflow(owning);
}

#[test]
fn completed_wrapper_applications_fold_inside_const_bodies() {
    let source = concat!(
        "cells #String = [:X[from]]\n",
        "pos #String = [:P[from 1]Q[from 2]]\n",
        "named #String = [$html:<div data-a=\"[from first]\" data-b=\"[from second]\">[from body]</div>]\n",
        "ordered #[String] = [loop from [String] |s|:[:<[s]>]]\n",
        "render #{text String -> String: return [cells:[text]]}\n",
        "render_if #{text String -> String: return [cells, if true:[text]]}\n",
        "render_pos #{a String, b String -> String: return [pos:[a][b]]}\n",
        "render_named #{a String, b String, c String -> String: return [named:[in first:[a]][in second:[b]][in body:[c]]]}\n",
        "render_ordered #{a String, b String -> [String]: return [ordered:[a][b]]}\n",
        "len #{items [String] -> I32: return items.length()}\n",
        "out1 #String = render(\"Priya\")\n",
        "out2 #String = render(\"Rob\")\n",
        "out3 #String = render_if(\"hi\")\n",
        "out4 #String = render_pos(\"1\", \"2\")\n",
        "out5 #String = render_named(\"A\", \"B\", \"C\")\n",
        "out6 #[String] = render_ordered(\"x\", \"y\")\n",
        "out6_len #I32 = len(out6)\n",
        "out7 #String = if false then render(\"skip\") else \"kept\"\n",
        "summary #String = [:[out1]|[out2]|[out3]|[out4]|[out5]|[out6_len]|[out7]]\n",
        "result = summary\n",
    );
    assert_folded_text_result(
        source,
        "XPriya|XRob|Xhi|P1Q2|<div data-a=\"A\" data-b=\"B\">C</div>|2|kept",
    );

    let open_value = "open #String = [:X[from]]\nf #{-> String: return open}\n";
    let failure = parse_single_file_ast_diagnostic(open_value);
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.open_head_wrapper_not_applied"),
    );

    let runtime_arg = "cells #String = [:X[from]]\n\
        render #{text String -> String: return [cells:[text]]}\n\
        run {arg String -> String: return render(arg)}\n";
    let failure = parse_single_file_ast_diagnostic(runtime_arg);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.const_call_requires_constant_arguments"),
    );

    // Ordinary free and receiver calls remain runtime AST calls alongside const wrapper helpers.
    let ordinary = concat!(
        "cells #String = [:X[from]]\n",
        "Tag = (name String)\n",
        "label {this Tag -> String: return [cells:[this.name]]}\n",
        "free {name String -> String: return [cells:[name]]}\n",
        "run {-> String: return [:[Tag(\"Priya\").label()]|[free(\"Rob\")]]}\n",
    );
    let (ast, paths, strings) = parse_single_file_ast(ordinary);
    for expected in ["label", "free", "run"] {
        assert!(
            ast.nodes.iter().any(|node| {
                matches!(
                    &node.kind,
                    NodeKind::Function(path, _, _)
                        if paths.component(*path).map(|id| strings.resolve(id)) == Some(expected)
                )
            }),
            "ordinary function '{expected}' should remain in the runtime AST"
        );
    }
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 0);
}
