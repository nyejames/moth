//! Fixed receiver proofs without evaluating skipped calls or arguments.

use super::*;

#[track_caller]
fn assert_unproven_receiver(source: &str, marker: &str) {
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.unproven_fixed_capacity"),
    );
    assert_eq!(ast_error_count(&failure), 1, "{source}");
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, marker, 1);
}

#[track_caller]
fn assert_unproven_skipped_call(source: &str, calls: usize) {
    assert_unproven_receiver(source, "[frame:");
    let bounded = source.replace("-> String: assert", "-> [1 Char]: assert");
    let (ast, _, _) = parse_single_file_ast(&bounded);
    assert_eq!(
        ast.const_values.execution_meter().borrow().entered_calls,
        calls,
        "{bounded}"
    );
}

#[test]
fn inactive_fixed_receivers_use_static_bounds_without_running_the_call() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for (control, calls) in [("if false", 0), ("if off()", 1), ("loop 0 to 0", 0)] {
            for numeric in ["", "amount = 2\n"] {
                let amount = if numeric.is_empty() { "" } else { "[amount]" };
                let source = format!(
                    "{methods}off #{{-> Bool: return false}}\n\
                     label #{{-> String: assert(false)\n return \"a\"}}\n\
                     frame #[2 Char] = [:x[$slot]]\n\
                     read {{n I32 -> String:\n {numeric}return [:[n][{control}:{amount}[frame:[label()]]]]}}\n"
                );
                assert_unproven_skipped_call(&source, calls);
            }
        }
    }
}

#[test]
fn skipped_initializer_arguments_require_static_capacity_without_execution() {
    let header = "off #{-> Bool: return false}\nmaybe #I32? = none\nrows #[I32] = []\n\
        label #{-> String: assert(false)\n return \"a\"}\nframe #[2 Char] = [:x[$slot]]\n\
        echo #{value [2 Char] -> [2 Char]: return value}\n";
    for (control, calls) in [
        ("if off()", 1),
        ("if maybe is |i|", 0),
        ("loop 0 to 0", 0),
        ("loop false", 0),
        ("loop rows |i|", 0),
    ] {
        for body in ["[frame:[label()]]", "[echo([frame:[label()]])]"] {
            let source = format!("{header}result #String = [:[{control}:{body}]]\n");
            assert_unproven_skipped_call(&source, calls);
        }
        let contribution = format!("{header}result #[2 Char] = [frame:[{control}:[label()]]]\n");
        let (ast, _, _) = parse_single_file_ast(&contribution);
        assert_eq!(
            ast.const_values.execution_meter().borrow().entered_calls,
            calls,
            "{contribution}"
        );
    }
}

#[test]
fn skipped_call_reports_the_first_unproven_argument_in_source_order() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for (first, marker) in [("String", "[frame:[left"), ("[1 Char]", "[frame:[right")] {
            let source = format!(
                "{methods}frame #[2 Char] = [:x[$slot]]\n\
                 left #{{-> {first}: assert(false)\n return \"a\"}}\n\
                 right #{{-> String: assert(false)\n return \"b\"}}\n\
                 pair #{{a [2 Char], b [2 Char] -> String: return \"z\"}}\n\
                 result #String = [:[if false:[pair([frame:[left()]], [frame:[right()]])]]]\n"
            );
            assert_unproven_receiver(&source, marker);
        }
    }
}

#[test]
fn skipped_control_operands_prove_the_declared_return_bound() {
    let header = "label #{-> String: assert(false)\n return \"a\"}\nframe #[2 Char] = [:x[$slot]]\n\
        test #{value [2 Char] -> Bool: return false}\nsize #{value [2 Char] -> I32: return 0}\n";
    for control in [
        "if test([frame:[label()]])",
        "loop 0 to size([frame:[label()]])",
    ] {
        let source = format!("{header}result #String = [:[if false:[{control}:x]]]\n");
        assert_unproven_skipped_call(&source, 0);

        // Even though the function would return just one character, a skipped
        // call can only promise its declared maximum. The prefix adds one.
        let wide = source.replace("-> String: assert", "-> [2 Char]: assert");
        let failure = parse_single_file_ast_diagnostic(&wide);
        let (diagnostic, facts) = assert_capacity_overflow(&failure);
        assert_eq!((facts.capacity, facts.length), (Some(2), Some(3)));
        assert_eq!(ast_error_count(&failure), 1, "{wide}");
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &wide, "[frame:", 1);
    }
}

#[test]
fn discarded_loop_headers_still_validate_body_receivers() {
    let chain = "n + ".repeat(4096);
    for header in [
        format!("loop 0 to {chain}n"),
        format!("loop rows by {chain}n |v|"),
    ] {
        let source = format!(
            "guard #String = [:[$supplied:Y]]\nframe #[2 Char] = [:x[$slot]]\n\
             label #{{-> String: assert(false)\n return \"a\"}}\n\
             read {{n I32, rows [I32] -> String: return [guard:[{header}:[frame:[label()]]]]}}\n"
        );
        assert_unproven_skipped_call(&source, 0);
    }
}

#[test]
fn discarded_calls_check_late_template_arguments_after_deep_arithmetic() {
    // The first operand is a flat source chain but a deep completed left spine.
    // Reaching the second argument must not take a native frame per addition.
    let source = format!(
        "label #{{-> String: assert(false)\n return \"a\"}}\nframe #[2 Char] = [:x[$slot]]\n\
         guard #[I32] = [:[$supplied 1:[7]]]\n\
         take {{n I32, text [2 Char] -> I32: return n}}\n\
         read {{n I32 -> [I32]: return [guard:[take({}n, [frame:[label()]])]]}}\n",
        "n + ".repeat(4096),
    );
    assert_unproven_skipped_call(&source, 0);
}

#[test]
fn skipped_loop_heads_validate_fixed_arguments_without_capturing_them() {
    let header = "rows #[I32] = []\nouter #String = [:[$slot 1][$slot]]\n\
        label #{-> String: assert(false)\n return \"a\"}\nframe #[2 Char] = [:x[$slot]]\n\
        echo #{value [2 Char] -> [2 Char]: return value}\n";
    for control in ["loop 0 to 0", "loop false", "loop rows |i|"] {
        for prefix in [
            "outer, echo([frame:[label()]])",
            "..echo([frame:[label()]])",
        ] {
            let source = format!("{header}result #String = [{prefix}, {control}:x]\n");
            assert_unproven_skipped_call(&source, 0);
        }
    }
}

#[test]
fn discarded_numeric_slot_sources_keep_independent_receiver_bounds() {
    for functions in ["", "helper #{-> I32: return 1}\n"] {
        for (slot, body) in [
            ("1", "[frame:[amount]]"),
            ("key", "[$in key:[frame:[amount]]]"),
        ] {
            let source = format!(
                "{functions}frame #[32 Char] = [:x[$slot]]\nguard #String = [:[$supplied {slot}:Y]]\n\
                read {{text String -> String:\n amount = 2\n return [guard:{body}]}}\n"
            );
            for (invalid, reason) in [
                (
                    source.replace("[32 Char]", "[2 Char]"),
                    "initializer_exceeds_fixed_capacity",
                ),
                (
                    source.replace("[amount]", "[text][amount]"),
                    "unproven_fixed_capacity",
                ),
            ] {
                let failure = parse_single_file_ast_diagnostic(&invalid);
                let diagnostic = assert_ast_diagnostic(
                    &failure,
                    "MOTH-SYNTAX-0016",
                    Some(&format!("invalid_collection_type.{reason}")),
                );
                assert_eq!(ast_error_count(&failure), 1, "{invalid}");
                assert_inline_span_at_marker(
                    ast_error_primary_span(diagnostic),
                    &invalid,
                    "[frame:",
                    1,
                );
            }
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 0);
        }
    }
}

#[test]
fn discarded_call_arguments_must_fit_without_execution() {
    let header = "label #{-> String: assert(false)\n return \"a\"}\nframe #[2 Char] = [:x[$slot]]\n\
        echo #{value [2 Char] -> [2 Char]: return value}\nguard #String = [:[$supplied 1:Y]]\n";
    for payload in ["[frame:[label()]]", "[echo([frame:[label()]])]"] {
        let source = format!("{header}result #String = [guard:{payload}]\n");
        assert_unproven_skipped_call(&source, 0);
    }
}
