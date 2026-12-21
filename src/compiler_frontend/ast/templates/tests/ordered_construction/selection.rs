//! Required calls under active and inactive control, including discarded payloads.

use super::*;
use crate::compiler_frontend::tests::parse_support::LayoutSite;

#[test]
fn presence_only_inline_insert_checks_calls_without_executing_them() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let declarations = format!(
            "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
            bound #{{n I64 -> I32: return 1}}\n\
            stop #{{n I32 -> Bool: return divide(n) is 1}}\n\
            present #{{n I32 -> I32?: return divide(n)}}\n\
            guard #[I32] = [:[if from ready:[7]]]\n"
        );
        for application in [
            "[guard:[in ready:[divide(0)]]]",
            "[guard, if true:[([in ready:[divide(0)]])]]",
            "[guard, if true:[in ready:[divide(0)]]]",
            "[guard:[in ready:[if present(0) is |item|:[item]]]]",
            "[guard:[in ready:[loop 0 to divide(0):[1]]]]",
            "[guard:[in ready:[loop 0 to bound(cast divide(0)):[1]]]]",
            "[guard:[in ready:[loop stop(0):[1]]]]",
            "[guard:[in ready:[loop 0 to 1:[divide(0)]]]]",
        ] {
            let source = format!("{declarations}out #[I32] = {application}\nresult = out\n");
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[7]);
        }
        let invalid = parse_single_file_ast_diagnostic(&format!(
            "{declarations}out #[I32] = [guard:[in ready:[loop true:[1]]]]\n"
        ));
        assert_ast_diagnostic(
            &invalid,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.template_conditional_loop_const_true"),
        );
        let invalid = parse_single_file_ast_diagnostic(&format!(
            "{declarations}out #[I32] = [guard:[in ready:[divide(\"x\")]]]\n"
        ));
        assert_ast_diagnostic(&invalid, "MOTH-TYPE-0001", None);
        let invalid = parse_single_file_ast_diagnostic(&format!(
            "{declarations}runtime {{-> I32: return 2}}\nout #[I32] = [guard:[in ready:[loop 0 to runtime():[1]]]]\n"
        ));
        assert_ast_diagnostic(
            &invalid,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.non_constant_reference_in_constant"),
        );
        for declaration in [
            "fill #String = [in ready:[loop 0 to divide(0):[1]]]",
            "frame #[I32] = [:[if from ready:[7]][from ready]]\nout #[I32] = [frame:[in ready:[divide(0)]]]",
            "frame #[I32] = [:[if from:[7]]]\nout #[I32] = [frame, loop 0 to divide(0):[1]]",
        ] {
            let failure =
                parse_single_file_ast_diagnostic(&format!("{declarations}{declaration}\n"));
            assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0053",
                Some("compile_time_evaluation_error.divide_by_zero"),
            );
        }
    }
}

#[test]
fn unresolved_guard_cannot_cross_a_skipped_aggregate_wrapper() {
    for source in [
        "Record = (value I32)\n\
         number #{this Record -> I32: return this.value}\n\
         author #String = [..\"prefix\", loop 0 to 1 |i|:[if from quiet:[Record(7).number()]]]\n\
         result #= author\n",
        "Record = (value I32)\n\
         number #{this Record -> I32: return this.value}\n\
         prefix #String = \"prefix\"\n\
         author #String = [..prefix, $html, loop 0 to 1 |i|:[if from quiet:[Record(7).number()]]]\n\
         result #= author\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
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
        assert_eq!(range.start() as usize, source.find("[if from").unwrap());
    }
}

#[test]
fn discarded_calls_keep_typed_projections_and_cast_requirements() {
    for method in ["", "number #{this Record -> I32: return this.value}\n"] {
        let declarations = format!(
            "Record = (value I32)\n{method}Code = (:\n    Value = (code I32),\n)\n\
             extract #{{v Code -> I32: return 1}}\n\
             capture #{{items [I64] -> I32: return 1}}\n\
             divide #{{n I32 -> I32: return 6 // n}}\n\
             guard #[I32] = [:[if from ready:[7]]]\n"
        );
        for operand in [
            "Record(divide(1)).value",
            "Record(divide(0)).value",
            "(item = divide(0)).item",
            "extract(Code::Value(divide(0)))",
            "capture([loop 0 to 1:[cast divide(1)]])",
            "capture([loop 0 to 1:[cast divide(0)]])",
        ] {
            let source = format!(
                "{declarations}out #[I32] = [guard:[in ready:[{operand}]]]\nresult = out\n"
            );
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[7]);
        }
        for divisor in [0, 1] {
            let source = format!(
                "{declarations}wide #[I64] = [:[if from ready:[7]]]\n\
                out #[I64] = [wide:[in ready:[loop 0 to 1:[cast divide({divisor})]]]]\nresult = out\n"
            );
            let (ast, _, _) = parse_single_file_ast(&source);
            let [item] = folded_collection(&ast, &source) else {
                panic!("expected one guarded item")
            };
            assert!(
                matches!(ast.const_values.payload(*item), Some(ConstValuePayload::FixedScalar(value)) if value.as_i64() == Some(7))
            );
        }
        for application in [
            "out #[I32] = [guard:[in ready:[if true:[accept(cast \"missing\")]]]]",
            "quiet #String = [:[if from ready:Y]]\n$runtime\n[:[quiet:[in ready:[accept(cast \"missing\")]]]]",
        ] {
            let failure = parse_single_file_ast_diagnostic(&format!(
                "{declarations}accept #{{value Error -> I32: return 1}}\n{application}\n"
            ));
            assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0083",
                Some("invalid_cast.builtin_evidence_not_const_foldable"),
            );
        }
        let failure = parse_single_file_ast_diagnostic(&format!(
            "{declarations}get {{-> I32: return 2}}\nout #[I32] = [guard:[in ready:[Record(get()).value]]]\n"
        ));
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.non_constant_reference_in_constant"),
        );
    }
}

#[test]
fn selected_template_calls_fail_in_authored_order_not_slot_order() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let header = format!(
            "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
            overflow #{{n I32 -> I32: return 2147483647 + n}}\n"
        );
        for output in ["[I32]", "[8 I32]", "String", "[64 Char]"] {
            for (first, second, reason, marker) in [
                ("divide(0)", "overflow(1)", "divide_by_zero", "//"),
                ("overflow(1)", "divide(0)", "integer_overflow", "+"),
            ] {
                let forwarded =
                    format!("[frame:[in a:[{first}]][in b:[from other]][in c:[{second}]]]");
                for (slots, application) in [
                    ("[from 2][from 1]", format!("[frame, {first}, {second}:]")),
                    ("[from c][if from show:[from a]][from b]", forwarded),
                    ("[from]", format!("[:[if true:[{first}]][{second}]]")),
                    ("[from]", format!("[:[loop 0 to 1:[{first}]][{second}]]")),
                ] {
                    let source = format!(
                        "{header}frame #{output} = [:{slots}]\nout #{output} = {application}\n"
                    );
                    let failure = parse_single_file_ast_diagnostic(&source);
                    let diagnostic = assert_ast_diagnostic(
                        &failure,
                        "MOTH-RULE-0053",
                        Some(&format!("compile_time_evaluation_error.{reason}")),
                    );
                    assert_inline_span_at_marker(
                        ast_error_primary_span(diagnostic),
                        &source,
                        marker,
                        marker.len(),
                    );
                }
            }
        }
    }
}

#[test]
fn retained_casts_use_the_selected_call_result_in_required_templates() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let header = format!("{methods}divide #{{n I32 -> I32: return 6 // n}}\n");
        let binding = "items #[I64] = [:[if false:[cast divide(0)]][if true:[cast divide(2)]]]";
        let source = format!("{header}{binding}\nresult = items\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        let [item] = folded_collection(&ast, &source) else {
            panic!("expected one selected value: {source}");
        };
        assert!(matches!(ast.const_values.payload(*item),
            Some(ConstValuePayload::FixedScalar(value)) if *value == FixedScalarValue::signed(FixedScalar::I64, 3).unwrap()));
        assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);

        let local = format!("{header}read {{-> [I64]:\n    {binding}\n    return items\n}}\n");
        let (ast, _, _) = parse_single_file_ast(&local);
        assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
    }
}

#[test]
fn selected_signature_wait_consumes_receiver_and_operands_once() {
    let source = "Point = (value I32)\n\
        capacity_a #I32 = calculate()\n\
        capacity_b #I32 = 2\n\
        calculate #{ -> I32:\n\
            return make_point().size_b(make_items())\n\
        }\n\
        make_point #{ -> Point: return Point(1)}\n\
        make_items #{ -> [2 I32]: return [1, 2]}\n\
        size_a #{this Point, items [capacity_a I32] -> I32: return items.length()}\n\
        size_b #{this Point, items [capacity_b I32] -> I32: return items.length()}\n\
        result = capacity_a\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(folded_result_i32(&ast), i32_value(2), "{source}");
    assert_eq!(
        ast.const_values
            .execution_meter()
            .borrow()
            .declaration_wait_resumptions,
        1
    );
    assert_eq!(
        ast.const_values.execution_meter().borrow().entered_calls,
        4,
        "calculate, receiver construction, argument construction and the selected method each run once"
    );
}

#[test]
fn nested_selected_argument_wait_retains_outer_retained_call() {
    let source = "Point = (value I32)\n\
        capacity_a #I32 = calculate()\n\
        capacity_b #I32 = 2\n\
        calculate #{-> I32:\n\
            raw = 1\n\
            items [2 I32] = [1, 2]\n\
            return Point(raw).add(Point(1).size_b(items))\n\
        }\n\
        add #{this Point, n I32 -> I32:\n\
            return n\n\
        }\n\
        size_a #{this Point, items [capacity_a I32] -> I32:\n\
            return items.length()\n\
        }\n\
        size_b #{this Point, items [capacity_b I32] -> I32:\n\
            return items.length()\n\
        }\n\
        result = capacity_a\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(folded_result_i32(&ast), i32_value(2), "{source}");
    assert_eq!(
        ast.const_values
            .execution_meter()
            .borrow()
            .declaration_wait_resumptions,
        1,
        "the nested selected contract must resume the outer retained receiver once"
    );
    assert_eq!(
        ast.const_values.execution_meter().borrow().entered_calls,
        3,
        "calculate, the outer receiver call and the selected method each run once"
    );
}

#[test]
fn ready_receiver_statement_resumes_retained_chain_after_wait() {
    let source = "Point = (value I32)\n\
        capacity_a #I32 = calculate(Point(1))\n\
        capacity_b #I32 = 2\n\
        with_value #{this Point, n I32 -> Point: return Point(n)}\n\
        calculate #{base Point -> I32:\n\
            raw = 1\n\
            items [2 I32] = [1, 2]\n\
            base.with_value(raw).size_b(items)\n\
            return 2\n\
        }\n\
        size_a #{this Point, items [capacity_a I32] -> I32:\n\
            return items.length()\n\
        }\n\
        size_b #{this Point, items [capacity_b I32] -> I32:\n\
            return items.length()\n\
        }\n\
        result = capacity_a\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(folded_result_i32(&ast), i32_value(2), "{source}");
    assert_eq!(
        ast.const_values
            .execution_meter()
            .borrow()
            .declaration_wait_resumptions,
        1,
        "the standalone statement must resume its retained chain after the selected wait"
    );
}

#[test]
fn copy_place_resumes_retained_chain_before_copy_validation() {
    let source = "Point = (x I32)\n\
        capacity_b #I32 = 2\n\
        with_value #{this Point, n I32 -> Point: return Point(n)}\n\
        calculate #{base Point -> I32:\n\
            raw = 1\n\
            items [2 I32] = [1, 2]\n\
            return copy base.with_value(raw).size_b(items)\n\
        }\n\
        size_b #{this Point, items [capacity_b I32] -> I32:\n\
            return items.length()\n\
        }\n\
        result = calculate(Point(1))\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0056",
        Some("invalid_copy_target.non_place"),
    );
    assert_eq!(ast_error_count(&failure), 1);

    let two_waits = "Point = (value I32)\n\
        with_value #{this Point, n I32 -> Point: return Point(n)}\n\
        calculate #{base Point -> I32:\n\
            raw = 1\n\
            items [2 I32] = [1, 2]\n\
            other [3 I32] = [1, 2, 3]\n\
            return copy base.with_value(raw).step_b(items).size_c(other)\n\
        }\n\
        capacity_b #I32 = 2\n\
        capacity_c #I32 = 3\n\
        step_b #{this Point, items [capacity_b I32] -> Point: return Point(this.value)}\n\
        size_c #{this Point, items [capacity_c I32] -> I32: return items.length()}\n\
        result = calculate(Point(1))\n";
    let two_wait_failure = parse_single_file_ast_diagnostic(two_waits);
    assert_ast_diagnostic(
        &two_wait_failure,
        "MOTH-RULE-0056",
        Some("invalid_copy_target.non_place"),
    );
    assert_eq!(ast_error_count(&two_wait_failure), 1);
}

#[test]
fn rejected_chain_resumes_inside_interrupted_argument_list_once() {
    let source = "Point = (x I32, y I32)\n\
        capacity_b #I32 = 2\n\
        parts #{this Point -> I32, I32: return this.x, this.y}\n\
        with_value #{this Point, n I32 -> Point: return Point(n, n)}\n\
        size_b #{this Point, items [capacity_b I32] -> I32:\n\
            return items.length()\n\
        }\n\
        calculate #{base Point -> I32:\n\
            raw = 1\n\
            items [2 I32] = [1, 2]\n\
            [:[base.with_value(raw).parts().missing(1).later(Point(raw, 2).size_b(items),]]\n\
            return 2\n\
        }\n\
        result = calculate(Point(1, 2))\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
    assert_eq!(ast_error_count(&failure), 1);
    let mut later_opener = source.find(".later(").expect("fixture has .later(");
    later_opener += ".later".len();
    let opener_occurrence = source[..later_opener].matches('(').count();
    assert_eq!(
        ast_error_label_spans(diagnostic),
        vec![Some(
            LayoutSite::nth("(", opener_occurrence).span_in(source)
        )]
    );
}

#[test]
fn selected_signature_wait_resumes_nested_owners_once() {
    let setup = "Point = (value I32)\n\
        capacity_b #I32 = 2\n\
        make_point #{-> Point: return Point(1)}\n\
        make_items #{-> [2 I32]: return [1, 2]}\n";
    let size_b = "size_b #{this Point, items [capacity_b I32] -> I32: return items.length()}\n";

    let parameter_default = format!(
        "{setup}\
         pick #{{value I32 = make_point().size_b(items = make_items()) -> I32: return value}}\n\
         {size_b}\
         answer #I32 = pick()\nresult = answer\n"
    );
    let (ast, _, _) = parse_single_file_ast(&parameter_default);
    assert_eq!(folded_result_i32(&ast), i32_value(2), "{parameter_default}");
    assert_eq!(
        ast.const_values
            .execution_meter()
            .borrow()
            .declaration_wait_resumptions,
        1,
        "the parameter default must suspend on the selected contract"
    );
    assert_eq!(
        ast.const_values.execution_meter().borrow().entered_calls,
        4,
        "parameter default call, receiver, named operand and selected method each run once"
    );

    let constructor_argument = format!(
        "{setup}\
         Pair = (value I32)\n\
         answer #I32 = Pair(make_point().size_b(items = make_items())).value\n\
         {size_b}\
         result = answer\n"
    );
    let (ast, _, _) = parse_single_file_ast(&constructor_argument);
    assert_eq!(
        folded_result_i32(&ast),
        i32_value(2),
        "{constructor_argument}"
    );
    assert_eq!(
        ast.const_values
            .execution_meter()
            .borrow()
            .declaration_wait_resumptions,
        1,
        "the constructor argument must suspend on the selected contract"
    );
    assert_eq!(
        ast.const_values.execution_meter().borrow().entered_calls,
        3,
        "constructor operand receiver, named argument and selected method each run once"
    );

    let template = format!(
        "{setup}\
         reader #{{-> String:\n    return [:[make_point().size_b(items = make_items())]]\n}}\n\
         {size_b}\
         out #String = reader()\nresult = out\n"
    );
    assert_folded_text_result(&template, "2");
    let (ast, _, _) = parse_single_file_ast(&template);
    assert_eq!(
        ast.const_values
            .execution_meter()
            .borrow()
            .declaration_wait_resumptions,
        1,
        "the template owner must suspend on the selected contract"
    );
    assert_eq!(
        ast.const_values.execution_meter().borrow().entered_calls,
        4,
        "template owner call, receiver, named operand and selected method each run once"
    );

    let numeric = "Point = (value I32)\n\
        capacity_b #I32 = 2\n\
        make_point #{value I32 -> Point: return Point(value)}\n\
        make_items #{-> [2 I32]: return [1, 2]}\n\
        calculate #{-> I32:\n\
            raw = 1\n\
            return make_point(raw).size_b(items = make_items())\n\
        }\n\
        size_b #{this Point, items [capacity_b I32] -> I32: return items.length()}\n\
        answer #I32 = calculate()\nresult = answer\n";
    let (ast, _, _) = parse_single_file_ast(numeric);
    assert_eq!(folded_result_i32(&ast), i32_value(2), "{numeric}");
    assert_eq!(
        ast.const_values
            .execution_meter()
            .borrow()
            .declaration_wait_resumptions,
        1,
        "the numeric-dependent caller must suspend on the selected contract"
    );
    assert_eq!(
        ast.const_values.execution_meter().borrow().entered_calls,
        4,
        "numeric-dependent call, receiver, named operand and selected method each run once"
    );
}

#[test]
fn runtime_receiver_default_folds_after_selected_contract_prerequisites() {
    for (source, expected) in [
        (
            "Point = (value I32)\n\
             warmup #{-> I32: return 0}\n\
             width #I32 = 2\n\
             show {this Point, n I32 = Point(1).size([1, 2]) -> I32: return n}\n\
             size #{this Point, items [width I32] -> I32: return items.length()}\n\
             answer = Point(1).show()\n",
            2,
        ),
        (
            "Point = (value I32)\n\
             warmup #{-> I32: return 0}\n\
             show {this Point, n I32 = later.value -> I32: return n}\n\
             later #= Point(7)\n\
             answer = Point(1).show()\n",
            7,
        ),
    ] {
        let (ast, paths, strings) = parse_single_file_ast(source);
        let show = ast
            .nodes
            .iter()
            .find_map(|node| match &node.kind {
                NodeKind::Function(path, signature, _)
                    if paths.component(*path).map(|id| strings.resolve(id)) == Some("show") =>
                {
                    Some(signature)
                }
                _ => None,
            })
            .expect("runtime receiver method should be present");
        let default = show.parameters[1]
            .default
            .expect("runtime receiver default should be retained in the signature");
        assert!(
            matches!(
                ast.const_values.payload(default),
                Some(ConstValuePayload::FixedScalar(value)) if *value == i32_value(expected)
            ),
            "the default must fold to {expected} after its late signature prerequisites"
        );
    }
}

#[test]
fn pending_runtime_receiver_keeps_runtime_classification_in_const_body() {
    for (source, operation, operation_len) in [
        (
            "Point = (value I32)\n\
             warmup #{base Point -> I32: return base.show()}\n\
             width #I32 = 2\n\
             show {this Point, n I32 = width -> I32: return n}\n\
             size #{this Point, items [width I32] -> I32: return items.length()}\n\
             answer = Point(1).show()\n",
            "show",
            4,
        ),
        (
            "Point = (value I32)\n\
             warmup #{-> I32:\n\
                 base ~= Point(1)\n\
                 return ~base.show()\n\
             }\n\
             width #I32 = 2\n\
             show {this ~Point, n I32 = width -> I32: return n}\n\
             size #{this Point, items [width I32] -> I32: return items.length()}\n",
            "show",
            4,
        ),
        (
            "Box type A = (value A)\n\
             warmup #{base Box of I32 -> I32: return base.combine()}\n\
             width #I32 = 2\n\
             combine type A {this Box of A\n\
             , n I32 = width -> I32: return n\n\
             }\n\
             size #{items [width I32] -> I32: return items.length()}\n",
            "combine",
            7,
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_eq!(ast_error_count(&failure), 1);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.const_function_runtime_operation"),
        );
        assert_inline_span_at_marker(
            ast_error_primary_span(diagnostic),
            source,
            operation,
            operation_len,
        );
        let labels = ast_error_label_spans(diagnostic);
        assert_eq!(labels.len(), 1);
        assert_inline_span_at_marker(labels[0], source, "warmup", 6);
    }

    let module_constant = "Point = (value I32)\n\
        warmup #{-> I32: return 0}\n\
        answer #I32 = Point(1).show()\n\
        width #I32 = 2\n\
        show {this Point, n I32 = width -> I32: return n}\n\
        size #{this Point, items [width I32] -> I32: return items.length()}\n";
    let failure = parse_single_file_ast_diagnostic(module_constant);
    assert_eq!(ast_error_count(&failure), 1);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.constant_initializer_not_foldable"),
    );
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        module_constant,
        "#I32 = Point(1).show()",
        1,
    );
    assert!(ast_error_label_spans(diagnostic).is_empty());
}

#[test]
fn pending_runtime_receiver_uses_ready_retained_chain_rejection() {
    for default in ["2", "width"] {
        let source = format!(
            "Point = (value I32)\n\
             capacity_a #I32 = calculate(Point(1))\n\
             capacity_b #I32 = 2\n\
             with_value #{{this Point, n I32 -> Point: return Point(n)}}\n\
             calculate #{{base Point -> I32:\n\
                 raw = 1\n\
                 items [2 I32] = [1, 2]\n\
                 base.with_value(raw).show()\n\
                 return 2\n\
             }}\n\
             width #I32 = 2\n\
             show {{this Point, n I32 = {default} -> I32: return n}}\n\
             result = capacity_a\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1, "{source}");
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.const_function_execution_unsupported"),
        );
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, "show", 4);
        assert!(ast_error_label_spans(diagnostic).is_empty(), "{source}");
    }
}

#[test]
fn pending_runtime_receiver_preserves_template_head_owner() {
    for default in ["2", "width"] {
        let source = format!(
            "Point = (value I32)\n\
             warmup #{{-> I32: return 0}}\n\
             width #I32 = 2\n\
             answer #String = [..Point(1).show()]\n\
             show {{this Point, n I32 = {default} -> String: return \"ok\"}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1, "{source}");
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.runtime_value_in_const_template_head"),
        );
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, "..", 2);
        assert!(ast_error_label_spans(diagnostic).is_empty(), "{source}");
    }
}

#[test]
fn pending_runtime_receiver_preserves_call_shape_error_order() {
    for default in ["2", "width"] {
        let sources = [
            format!(
                "Point = (value I32)\n\
                 warmup #{{-> I32: return 0}}\n\
                 width #I32 = 2\n\
                 answer #I32 = Point(1).show(wrong = 1)\n\
                 show {{this Point, n I32 = {default} -> I32: return n}}\n"
            ),
            format!(
                "Point = (value I32)\n\
                 warmup #{{-> I32: return 0}}\n\
                 width #I32 = 2\n\
                 pick #{{x I32 = Point(1).show(wrong = 1) -> I32: return x}}\n\
                 show {{this Point, n I32 = {default} -> I32: return n}}\n"
            ),
            format!(
                "Point = (value I32)\n\
                 warmup #{{-> I32: return 0}}\n\
                 width #I32 = 2\n\
                 Holder = (value I32 = Point(1).show(wrong = 1))\n\
                 show {{this Point, n I32 = {default} -> I32: return n}}\n"
            ),
        ];
        for source in sources {
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_eq!(ast_error_count(&failure), 1, "{source}");
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0054",
                Some("invalid_call_shape.named_argument_not_found"),
            );
            assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, "wrong", 5);
        }
    }

    // Finding A controls: a Custom Type field default enables scheduling without a warmup const
    // function. Both ready `[2 I32]` and waiting `[width I32]` parameters must reach the runtime
    // receiver contract before argument routing and ordinary runtime-in-constant refusal.
    for warmup in ["", "warmup #{-> I32: return 0}\n"] {
        for capacity in ["2", "width"] {
            let bad_label = format!(
                "Point = (value I32 = 0)\n\
                 {warmup}\
                 answer #I32 = Point(1).show(wrong = 1)\n\
                 width #I32 = 2\n\
                 show {{this Point, n [{capacity} I32] -> I32: return 0}}\n"
            );
            let failure = parse_single_file_ast_diagnostic(&bad_label);
            assert_eq!(ast_error_count(&failure), 1, "{bad_label}");
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0054",
                Some("invalid_call_shape.named_argument_not_found"),
            );
            assert_inline_span_at_marker(
                ast_error_primary_span(diagnostic),
                &bad_label,
                "wrong",
                5,
            );

            let missing_arg = format!(
                "Point = (value I32 = 0)\n\
                 {warmup}\
                 answer #I32 = Point(1).show()\n\
                 width #I32 = 2\n\
                 show {{this Point, n [{capacity} I32] -> I32: return 0}}\n"
            );
            let failure = parse_single_file_ast_diagnostic(&missing_arg);
            assert_eq!(ast_error_count(&failure), 1, "{missing_arg}");
            assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0054",
                Some("invalid_call_shape.missing_argument"),
            );

            let valid_operand = format!(
                "Point = (value I32 = 0)\n\
                 {warmup}\
                 answer #I32 = Point(1).show([1, 2])\n\
                 width #I32 = 2\n\
                 show {{this Point, n [{capacity} I32] -> I32: return 0}}\n"
            );
            let failure = parse_single_file_ast_diagnostic(&valid_operand);
            assert_eq!(ast_error_count(&failure), 1, "{valid_operand}");
            assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0053",
                Some("compile_time_evaluation_error.constant_initializer_not_foldable"),
            );
        }
    }
}

#[test]
fn scheduled_constant_without_warmup_suspends_on_selected_receiver_contract() {
    let source = "Point = (value I32 = 0)\n\
        answer #I32 = Point(1).show([1, 2])\n\
        width #I32 = 2\n\
        show #{this Point, n [width I32] -> I32: return n.length()}\n\
        result = answer\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(folded_result_i32(&ast), i32_value(2), "{source}");
    assert!(
        ast.const_values
            .execution_meter()
            .borrow()
            .declaration_wait_resumptions
            >= 1,
        "scheduled constant without warmup const function must actually suspend"
    );
}

#[test]
fn finding_b_selected_receiver_attachment_precedes_field_not_method() {
    // Exact Finding B witness: pending/ready const method colliding with a field.
    let source = "Point = (show I32)\n\
        warmup #{-> I32: return 0}\n\
        answer #I32 = Point(1).show()\n\
        show #{this Point -> I32: return 1}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_eq!(ast_error_count(&failure), 1, "{source}");
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0041",
        Some("invalid_receiver_declaration.field_name_conflict"),
    );
    let method_show = source.rfind("show #{").expect("method declaration");
    let span = ast_error_primary_span(diagnostic).expect("primary span");
    let extended = crate::compiler_frontend::source::ExtendedSpanBuilder::new();
    let range = span.resolve_with(
        extended.resolver_for(crate::compiler_frontend::source::SourceId::COMPILATION_ROOT),
    );
    assert_eq!(range.start() as usize, method_show, "{source}");
    assert_eq!(range.end() as usize, method_show + 4, "{source}");

    // Pending method colliding with a common field (no unrelated capacity forced).
    let pending_source = "Point = (show I32)\n\
        warmup #{-> I32: return 0}\n\
        answer #I32 = Point(1).show()\n\
        width #I32 = 2\n\
        show #{this Point, items [width I32] -> I32: return items.length()}\n";
    let failure = parse_single_file_ast_diagnostic(pending_source);
    assert_eq!(ast_error_count(&failure), 1, "{pending_source}");
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0041",
        Some("invalid_receiver_declaration.field_name_conflict"),
    );

    // Retained postfix dispatch: numeric-dependent receiver calls a colliding ready and pending method.
    for (label, method_decl) in [
        ("ready", "show {this Point -> I32: return 1}"),
        (
            "pending",
            "width #I32 = 2\nshow {this Point, items [width I32] -> I32: return items.length()}",
        ),
    ] {
        let retained_source = format!(
            "Point = (show I32)\n\
             warmup #{{-> I32: return 0}}\n\
             read {{-> I32:\n\
                 raw = 1\n\
                 return Point(raw).show()\n\
             }}\n\
             {method_decl}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&retained_source);
        assert_eq!(ast_error_count(&failure), 1, "{label}: {retained_source}");
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0041",
            Some("invalid_receiver_declaration.field_name_conflict"),
        );
        let method_show = retained_source.rfind("show {").expect("method declaration");
        let span = ast_error_primary_span(diagnostic).expect("primary span");
        let extended = crate::compiler_frontend::source::ExtendedSpanBuilder::new();
        let range = span.resolve_with(
            extended.resolver_for(crate::compiler_frontend::source::SourceId::COMPILATION_ROOT),
        );
        assert_eq!(
            range.start() as usize,
            method_show,
            "{label}: {retained_source}"
        );
        assert_eq!(
            range.end() as usize,
            method_show + 4,
            "{label}: {retained_source}"
        );
    }

    // Const-body retained postfix dispatch during preparation (before final catalogue validation).
    for (label, method_decl) in [
        ("ready", "show #{this Point -> I32: return 1}"),
        (
            "pending",
            "width #I32 = 2\nshow #{this Point, items [width I32] -> I32: return items.length()}",
        ),
    ] {
        let retained_const = format!(
            "Point = (show I32)\n\
             warmup #{{-> I32: return 0}}\n\
             read #{{-> I32:\n\
                 raw = 1\n\
                 return Point(raw).show()\n\
             }}\n\
             answer #I32 = read()\n\
             {method_decl}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&retained_const);
        assert_eq!(ast_error_count(&failure), 1, "{label}: {retained_const}");
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0041",
            Some("invalid_receiver_declaration.field_name_conflict"),
        );
        let method_show = retained_const.rfind("show #{").expect("method declaration");
        let span = ast_error_primary_span(diagnostic).expect("primary span");
        let extended = crate::compiler_frontend::source::ExtendedSpanBuilder::new();
        let range = span.resolve_with(
            extended.resolver_for(crate::compiler_frontend::source::SourceId::COMPILATION_ROOT),
        );
        assert_eq!(
            range.start() as usize,
            method_show,
            "{label}: {retained_const}"
        );
        assert_eq!(
            range.end() as usize,
            method_show + 4,
            "{label}: {retained_const}"
        );
    }

    // Inactive payload collision on a Choice (both ready and pending).
    for (label, method_decl) in [
        ("ready", "show #{this Item -> I32: return 1}"),
        (
            "pending",
            "width #I32 = 2\nshow #{this Item, items [width I32] -> I32: return items.length()}",
        ),
    ] {
        let choice_source = format!(
            "Item = (:\n\
                 Active = (x I32),\n\
                 Inactive = (show I32),\n\
             )\n\
             warmup #{{-> I32: return 0}}\n\
             answer #I32 = Item::Active(1).show()\n\
             {method_decl}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&choice_source);
        assert_eq!(ast_error_count(&failure), 1, "{label}: {choice_source}");
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0041",
            Some("invalid_receiver_declaration.field_name_conflict"),
        );
    }

    // Genuine field-only call retains FieldNotMethod.
    let field_only = "Point = (show I32)\n\
        warmup #{-> I32: return 0}\n\
        answer #I32 = Point(1).show()\n";
    let failure = parse_single_file_ast_diagnostic(field_only);
    assert_eq!(ast_error_count(&failure), 1, "{field_only}");
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0048",
        Some("invalid_field_access.field_not_method"),
    );

    // Unrelated same-name method on another type leaves Point(1).show() as FieldNotMethod.
    let unrelated = "Point = (show I32)\n\
        Other = (value I32)\n\
        warmup #{-> I32: return 0}\n\
        answer #I32 = Point(1).show()\n\
        show #{this Other -> I32: return 1}\n";
    let failure = parse_single_file_ast_diagnostic(unrelated);
    assert_eq!(ast_error_count(&failure), 1, "{unrelated}");
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0048",
        Some("invalid_field_access.field_not_method"),
    );

    // Invalid unused method is still rejected by final validation when nothing earlier fails.
    let unused_invalid = "Point = (show I32)\n\
        warmup #{-> I32: return 0}\n\
        show #{this Point -> I32: return 1}\n";
    let failure = parse_single_file_ast_diagnostic(unused_invalid);
    assert_eq!(ast_error_count(&failure), 1, "{unused_invalid}");
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0041",
        Some("invalid_receiver_declaration.field_name_conflict"),
    );
}

#[test]
fn finding_b_wrong_file_receiver_attachment_reports_nonlocal_source_type() {
    use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceResolutions;
    use crate::compiler_frontend::AstBuildRequest;
    use crate::compiler_frontend::CompilerFrontend;
    use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
    use crate::compiler_frontend::headers::parse_file_headers::{
        FileRole, HeaderParseOptions, bind_module_headers, prepare_file_from_tokens,
        prepare_header_syntax,
    };
    use crate::compiler_frontend::paths::file_references::ResolvedFileReferenceTable;
    use crate::compiler_frontend::paths::module_roots::ModuleRootTable;
    use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
    use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceDatabase};
    use crate::compiler_frontend::source_packages::root_file::PreparedSourcePackageRoots;
    use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
    use crate::compiler_frontend::symbols::string_interning::StringTable;
    use crate::compiler_frontend::tests::parse_support::{
        freeze_ast_diagnostic_failure, tokenize_source_for_test,
    };
    use crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode;
    use std::sync::Arc;

    let run_files = |files: &[(&str, &str)]| -> CompilationResult<()> {
        let directory = tempfile::tempdir().expect("fixture tempdir");
        let mut canonical_files = Vec::new();
        for (name, source) in files {
            let path = directory.path().join(name);
            std::fs::write(&path, source).expect("write fixture");
            canonical_files.push(std::fs::canonicalize(path).expect("canonicalize"));
        }
        let root = std::fs::canonicalize(directory.path()).expect("canonicalize root");
        let resolver = ProjectPathResolver::new_with_module_roots(
            root.clone(),
            root,
            PreparedSourcePackageRoots::default(),
            &crate::builder_surface::SourceFileKindRegistry::default(),
            ModuleRootTable::empty(),
        );
        let entry = &canonical_files[0];
        let mut strings = StringTable::new();
        let sources = Arc::new(
            SourceDatabase::build(&canonical_files, entry, Some(&resolver), &mut strings)
                .expect("build sources"),
        );
        let styles = StyleDirectiveRegistry::built_ins();
        let registry = Arc::new(ExternalPackageRegistry::new());
        let mut frontend = CompilerFrontend::new(
            Default::default(),
            strings,
            sources.fork_path_interner(),
            &styles,
            &registry,
            Some(&resolver),
            &sources,
        );
        let options = HeaderParseOptions {
            selected_file: sources
                .get_by_canonical_path(entry)
                .map(|source| (source.id, FileRole::ActiveEntryRoot)),
            ..Default::default()
        };
        let mut outputs = Vec::new();
        let mut const_offset = 0;
        let mut runtime_offset = 0;
        for ((_, source), path) in files.iter().zip(&canonical_files) {
            let mut spans = ExtendedSpanBuilder::new();
            let (owner, syntax) = tokenize_source_for_test(
                &mut frontend,
                source,
                path,
                TokenizerEntryMode::SourceFile,
                &mut spans,
            )
            .expect("tokenize fixture");
            let logical_path = sources
                .get_by_canonical_path(path)
                .expect("registered source")
                .logical_path;
            let output = prepare_file_from_tokens(
                owner,
                logical_path,
                syntax,
                &options,
                &mut frontend.string_table,
                const_offset,
                runtime_offset,
                &mut spans,
                &mut frontend.path_fork,
            )
            .expect("fixture headers should prepare");
            const_offset += output.const_template_count;
            runtime_offset += output.runtime_fragment_count;
            outputs.push(output);
        }
        let syntax = prepare_header_syntax(
            &mut outputs,
            &mut frontend.string_table,
            &mut |source, diagnostic| {
                crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                    diagnostic, source,
                )
            },
            &mut frontend.path_fork,
        )
        .expect("prepare headers");
        let bound = bind_module_headers(
            syntax,
            &registry,
            ExternalImportSourceResolutions::default(),
            &Default::default(),
            Some(&resolver),
            &sources,
            &mut frontend.string_table,
            &mut frontend.path_fork,
        )
        .expect("bind headers");
        let sorted = frontend
            .sort_headers(bound, &ResolvedFileReferenceTable::default())
            .expect("sort headers");
        let err = frontend
            .headers_to_ast(
                AstBuildRequest {
                    sorted,
                    module_anchor_path: entry,
                    synthesizes_entry_start: true,
                    capacity_estimate: Default::default(),
                    resolved_file_references: ResolvedFileReferenceTable::default(),
                    module_origin: None,
                    source_module_origins: None,
                    public_source_trait_origins: Arc::default(),
                    build_config_values: Arc::new(Default::default()),
                    builder_root_slots: None,
                    provider_materialisations: None,
                },
                #[cfg(feature = "timers")]
                None,
            )
            .err()
            .expect("wrong-file attachment should fail");
        freeze_ast_diagnostic_failure(err)
    };

    for (label, method_decl) in [
        ("ready", "show #{this Point -> I32: return 1}"),
        (
            "pending",
            "width #I32 = 2\nshow #{this Point, items [width I32] -> I32: return items.length()}",
        ),
    ] {
        let entry = format!(
            "@types Point\n\
             warmup #{{-> I32: return 0}}\n\
             answer #I32 = Point(1).show()\n\
             {method_decl}\n"
        );
        let failure = run_files(&[
            ("@entry.moth", &entry),
            ("types.moth", "Point = (value I32)\n"),
        ]);
        assert_eq!(ast_error_count(&failure), 1, "{label}: {entry}");
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0041",
            Some("invalid_receiver_declaration.nonlocal_source_type"),
        );
    }
}

#[test]
fn task_5_imported_only_scheduled_receiver_resolves_and_validates() {
    use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceResolutions;
    use crate::compiler_frontend::AstBuildRequest;
    use crate::compiler_frontend::CompilerFrontend;
    use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
    use crate::compiler_frontend::headers::parse_file_headers::{
        FileRole, HeaderParseOptions, bind_module_headers, prepare_file_from_tokens,
        prepare_header_syntax,
    };
    use crate::compiler_frontend::paths::file_references::ResolvedFileReferenceTable;
    use crate::compiler_frontend::paths::module_roots::ModuleRootTable;
    use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
    use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceDatabase};
    use crate::compiler_frontend::source_packages::root_file::PreparedSourcePackageRoots;
    use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
    use crate::compiler_frontend::symbols::string_interning::StringTable;
    use crate::compiler_frontend::tests::parse_support::{
        freeze_ast_diagnostic_failure, tokenize_source_for_test,
    };
    use crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode;
    use std::sync::Arc;

    let run_files = |files: &[(&str, &str)]| -> Result<Ast, CompilationResult<()>> {
        let directory = tempfile::tempdir().expect("fixture tempdir");
        let mut canonical_files = Vec::new();
        for (name, source) in files {
            let path = directory.path().join(name);
            std::fs::write(&path, source).expect("write fixture");
            canonical_files.push(std::fs::canonicalize(path).expect("canonicalize"));
        }
        let root = std::fs::canonicalize(directory.path()).expect("canonicalize root");
        let resolver = ProjectPathResolver::new_with_module_roots(
            root.clone(),
            root,
            PreparedSourcePackageRoots::default(),
            &crate::builder_surface::SourceFileKindRegistry::default(),
            ModuleRootTable::empty(),
        );
        let entry = &canonical_files[0];
        let mut strings = StringTable::new();
        let sources = Arc::new(
            SourceDatabase::build(&canonical_files, entry, Some(&resolver), &mut strings)
                .expect("build sources"),
        );
        let styles = StyleDirectiveRegistry::built_ins();
        let registry = Arc::new(ExternalPackageRegistry::new());
        let mut frontend = CompilerFrontend::new(
            Default::default(),
            strings,
            sources.fork_path_interner(),
            &styles,
            &registry,
            Some(&resolver),
            &sources,
        );
        let options = HeaderParseOptions {
            selected_file: sources
                .get_by_canonical_path(entry)
                .map(|source| (source.id, FileRole::ActiveEntryRoot)),
            ..Default::default()
        };
        let mut outputs = Vec::new();
        let mut const_offset = 0;
        let mut runtime_offset = 0;
        for ((_, source), path) in files.iter().zip(&canonical_files) {
            let mut spans = ExtendedSpanBuilder::new();
            let (owner, syntax) = tokenize_source_for_test(
                &mut frontend,
                source,
                path,
                TokenizerEntryMode::SourceFile,
                &mut spans,
            )
            .expect("tokenize fixture");
            let logical_path = sources
                .get_by_canonical_path(path)
                .expect("registered source")
                .logical_path;
            let output = prepare_file_from_tokens(
                owner,
                logical_path,
                syntax,
                &options,
                &mut frontend.string_table,
                const_offset,
                runtime_offset,
                &mut spans,
                &mut frontend.path_fork,
            )
            .expect("fixture headers should prepare");
            const_offset += output.const_template_count;
            runtime_offset += output.runtime_fragment_count;
            outputs.push(output);
        }
        let syntax = prepare_header_syntax(
            &mut outputs,
            &mut frontend.string_table,
            &mut |source, diagnostic| {
                crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                    diagnostic, source,
                )
            },
            &mut frontend.path_fork,
        )
        .expect("prepare headers");
        let bound = bind_module_headers(
            syntax,
            &registry,
            ExternalImportSourceResolutions::default(),
            &Default::default(),
            Some(&resolver),
            &sources,
            &mut frontend.string_table,
            &mut frontend.path_fork,
        )
        .expect("bind headers");
        let sorted = frontend
            .sort_headers(bound, &ResolvedFileReferenceTable::default())
            .expect("sort headers");
        frontend
            .headers_to_ast(
                AstBuildRequest {
                    sorted,
                    module_anchor_path: entry,
                    synthesizes_entry_start: true,
                    capacity_estimate: Default::default(),
                    resolved_file_references: ResolvedFileReferenceTable::default(),
                    module_origin: None,
                    source_module_origins: None,
                    public_source_trait_origins: Arc::default(),
                    build_config_values: Arc::new(Default::default()),
                    builder_root_slots: None,
                    provider_materialisations: None,
                },
                #[cfg(feature = "timers")]
                None,
            )
            .map(|result| result.ast)
            .map_err(freeze_ast_diagnostic_failure)
    };

    let provider = "Point = (value I32)\n\
        show #{this Point, n I32 = 2 -> I32: return this.value + n}\n";

    // Valid imported receiver called by a scheduled constant with no local const functions.
    let valid_entry = "@types Point\n\
        Holder = (seed I32 = 0)\n\
        answer #I32 = Point(3).show(n = 4)\n\
        result = answer\n";
    let ast = run_files(&[("@entry.moth", valid_entry), ("types.moth", provider)])
        .expect("imported scheduled receiver should resolve");
    assert_eq!(folded_result_i32(&ast), i32_value(7), "{valid_entry}");

    // Bad named argument on the imported receiver preserves call-shape error order.
    let bad_label_entry = "@types Point\n\
        Holder = (seed I32 = 0)\n\
        answer #I32 = Point(3).show(wrong = 4)\n";
    let failure = run_files(&[("@entry.moth", bad_label_entry), ("types.moth", provider)])
        .err()
        .expect("bad label should fail");
    assert_eq!(ast_error_count(&failure), 1, "{bad_label_entry}");
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0054",
        Some("invalid_call_shape.named_argument_not_found"),
    );
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        bad_label_entry,
        "wrong",
        5,
    );
}

#[test]
fn pending_runtime_receiver_row_survives_alias_prefix_walk() {
    let source = "Point = (value I32)\n\
        prefix_width #I32 = Point(1).seed()\n\
        Prefix as [prefix_width I32]\n\
        answer #I32 = Point(1).show()\n\
        width #I32 = 2\n\
        show {this Point, n I32 = width -> I32: return n}\n\
        size #{this Point, items [width I32] -> I32: return items.length()}\n\
        seed #{this Point -> I32: return 1}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_eq!(ast_error_count(&failure), 1, "{source}");
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.constant_initializer_not_foldable"),
    );
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        source,
        "#I32 = Point(1).show()",
        1,
    );
    assert!(ast_error_label_spans(diagnostic).is_empty(), "{source}");
}

#[test]
fn runtime_receiver_default_rejects_forward_constant_type_mismatch() {
    let source = "Point = (value I32)\n\
        warmup #{-> I32: return 0}\n\
        show {this Point, n I32 = later -> I32: return n}\n\
        later #Bool = true\n\
        answer = Point(1).show()\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
}

#[test]
fn module_constant_value_blocks_execute_only_selected_paths() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for (initializer, expected, calls) in [
            ("if gate(3) then divide(4) else divide(0)", 3, 2),
            (
                "if gate(3) {\n    n I32 = divide(4)\n    then divide(n)\nelse:\n    then divide(0)\n}",
                4,
                3,
            ),
            (
                "if divide(3) {\n    case 4 if gate(1): then divide(4)\n    case 4: then divide(0)\n    else: then 0\n}",
                3,
                3,
            ),
            (
                "if {\n    case gate(12): then divide(0)\n    case gate(3): then divide(4)\n    case gate(0): then 0\n    else: then divide(0)\n}",
                3,
                3,
            ),
            (
                "if item {\n    case none: then divide(0)\n    case |number|: then divide(number)\n}",
                4,
                1,
            ),
        ] {
            let source = format!(
                "{methods}divide #{{n I32 -> I32: return 12 // n}}\n\
                 gate #{{n I32 -> Bool: return n < 4}}\n\
                 item #I32? = 3\n\
                 out #= {initializer}\nresult = out\n"
            );
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_eq!(folded_result_i32(&ast), i32_value(expected), "{source}");
            assert_eq!(
                ast.const_values.execution_meter().borrow().entered_calls,
                calls,
                "{source}"
            );
        }
    }
}

#[test]
fn module_constant_value_blocks_validate_inactive_arms() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for initializer in [
            "if true then 1 else \"wrong\"",
            "if 1 {\n    case 1: then 1\n    else: then \"wrong\"\n}",
            "if {\n    case true: then 1\n    case false: then \"wrong\"\n    else: then 2\n}",
        ] {
            let source = format!("{methods}out #I32 = {initializer}\n");
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_eq!(ast_error_count(&failure), 1, "{source}");
            let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
            assert_inline_span_at_marker(
                ast_error_primary_span(diagnostic),
                &source,
                "\"wrong\"",
                "\"wrong\"".len(),
            );
        }
    }
}

#[test]
fn module_constant_value_blocks_fold_selected_map_members() {
    let source = "key #String = \"visible\"\n\
        value #I32 = 42\n\
        out #[String = I32] = if true {\n\
            then [key = value]\n\
        else:\n\
            then [=]\n\
        }\n\
        result = out\n";
    let (ast, _, strings) = parse_single_file_ast(source);
    let ConstValuePayload::Map(entries) = folded_result(&ast) else {
        panic!("expected one folded map");
    };
    let [entry] = entries.as_slice() else {
        panic!("expected one selected map entry");
    };
    assert!(matches!(ast.const_values.payload(entry.key),
        Some(ConstValuePayload::String(ConstStringValue::Text(text))) if strings.resolve(*text) == "visible"));
    assert_i32_items(&ast.const_values, &[entry.value], &[42]);
}

#[test]
fn module_constant_value_blocks_reject_keys_that_collide_during_execution() {
    let source = "key #{-> I32: return 1}\n\
        out #[I32 = I32] = if true then [key() = 10, 1 = 20] else [=]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_eq!(ast_error_count(&failure), 1);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0033",
        Some("invalid_map_literal.duplicate_known_key"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "1 = 20", 1);
}

#[test]
fn module_constant_value_blocks_prepare_templates_with_live_and_nested_bindings() {
    let source = "gate #{-> Bool: return true}\n\
        id #{text String -> String: return text}\n\
        words #[String] = [\"a\"]\n\
        out #String = if true {\n\
            enabled Bool = gate()\n\
            disabled Bool = not enabled\n\
            items [I32] = [1]\n\
            then [if enabled and items.length() > 0:[loop disabled:no][loop words |s|:[id([:x[s]])]]]\n\
        else:\n\
            then [loop words |s|:[id([:y[s]])]]\n\
        }\n\
        result = out\n";
    let (ast, _, strings) = parse_single_file_ast(source);
    let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
        panic!("expected a folded string");
    };
    assert_eq!(strings.resolve(*text), "xa");
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 2);
}

#[test]
fn module_constant_preserves_branch_progress_across_directive_waits() {
    let source = "Record = (value I32)\n\
        gate #{-> Bool: return true}\n\
        out #I32 = if gate() {\n\
            $todo Record(3).note()\n\
            first [I32] = [[:[10][from key = [Record(3).first_value()]]]:]\n\
            {\n\
                second [I32] = [[:[20][from key = [Record(5).second_value()]]]:]\n\
                then first.length() + second.length()\n\
            }\n\
        else:\n\
            then 0\n\
        }\n\
        first_value #{this Record -> I32: return this.value}\n\
        second_value #{this Record -> I32: return this.value}\n\
        note #{this Record -> String: return \"checked\"}\n\
        result = out\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(folded_result_i32(&ast), i32_value(4));
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 4);
}

#[test]
fn eager_const_arguments_keep_inactive_template_calls_unevaluated() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let header = format!("{methods}divide #{{n I32 -> I32: return 6 // n}}\n");
        for (ty, content) in [("String", "ok"), ("[16 Char]", "ok"), ("[I32]", "[7]")] {
            let source = format!(
                "{header}echo #{{arg {ty} -> {ty}: return arg}}\n\
                 result = echo([:{content}[if false:[divide(0)]][loop 0 to 0:[divide(0)]]])\n"
            );
            let (ast, _, strings) = parse_single_file_ast(&source);
            assert_eq!(
                ast.const_values.execution_meter().borrow().entered_calls,
                1,
                "{source}"
            );
            match ty {
                "String" => {
                    let ConstValuePayload::String(ConstStringValue::Text(text)) =
                        folded_result(&ast)
                    else {
                        panic!("expected selected String: {source}")
                    };
                    assert_eq!(strings.resolve(*text), "ok");
                }
                "[I32]" => {
                    assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[7])
                }
                _ => {
                    let [first, second] = folded_collection(&ast, &source) else {
                        panic!("expected exactly two characters: {source}");
                    };
                    assert!(matches!(
                        ast.const_values.payload(*first),
                        Some(ConstValuePayload::Char('o'))
                    ));
                    assert!(matches!(
                        ast.const_values.payload(*second),
                        Some(ConstValuePayload::Char('k'))
                    ));
                }
            }
            let selected = parse_single_file_ast_diagnostic(&source.replace("if false", "if true"));
            assert_ast_diagnostic(
                &selected,
                "MOTH-RULE-0053",
                Some("compile_time_evaluation_error.divide_by_zero"),
            );
        }
        let nested = format!(
            "{header}Boxed = (text String)\n\
             unbox #{{arg Boxed -> String: return arg.text}}\n\
             result = unbox(Boxed([:ok[if false:[divide(0)]]]))\n"
        );
        assert_folded_text_result(&nested, "ok");
        let mixed = format!(
            "{header}echo #{{arg String -> String: return arg}}\n\
             read {{b Bool -> String: return echo([:ok[if false:[b][divide(0)]]])}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&mixed);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.const_call_requires_constant_arguments"),
        );
    }
}

#[test]
fn eager_arguments_validate_skipped_loops_before_folding_away_their_bodies() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let header = format!(
            "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
             echo #{{text String -> String: return text}}\n\
             guard #String = [:[if from ready:Y]]\n"
        );
        for payload in ["[loop true:x]", "[divide(0)][loop true:x]"] {
            for argument in [
                format!("[:ok[if false:{payload}]]"),
                format!("[guard:[in ready:{payload}]]"),
            ] {
                let source = format!("{header}result = echo({argument})\n");
                let failure = parse_single_file_ast_diagnostic(&source);
                let diagnostic = assert_ast_diagnostic(
                    &failure,
                    "MOTH-SYNTAX-0022",
                    Some("invalid_template_structure.template_conditional_loop_const_true"),
                );
                assert_inline_span_at_marker(
                    ast_error_primary_span(diagnostic),
                    &source,
                    "true",
                    4,
                );
            }
        }
        assert_folded_text_result(
            &format!("{header}result = echo([guard:[in ready:[divide(0)]]])\n"),
            "Y",
        );
    }
}

#[test]
fn discarded_calls_validate_arguments_without_executing_siblings() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let header = format!(
            "{methods}guard #String = [:[if from ready:Y]]\n\
             divide #{{n I32 -> I32: return 6 // n}}\n\
             off #{{-> Bool: return false}}\n\
             echo #{{text String, n I32 -> String: return [:[text][n]]}}\n"
        );
        for (control, entries) in [
            ("[if false:CALL]", 0),
            ("[if off():CALL]", 1),
            ("[loop 0 to 0:CALL]", 0),
            ("[loop 0 to divide(7):CALL]", 1),
            ("[guard:[in ready:CALL]]", 0),
        ] {
            let body = control.replace("CALL", "[echo(ARG, divide(0))]");
            let source = format!("{header}read {{b Bool -> String: return [:[b]{body}]}}\n");
            let valid = source.replace("ARG", "[guard:[in ready:[divide(0)]]]");
            let (ast, _, _) = parse_single_file_ast(&valid);
            assert_eq!(
                ast.const_values.execution_meter().borrow().entered_calls,
                entries,
                "{valid}"
            );

            let invalid = source.replace("ARG", "[:ok[if false:[loop true:x]]]");
            let failure = parse_single_file_ast_diagnostic(&invalid);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-SYNTAX-0022",
                Some("invalid_template_structure.template_conditional_loop_const_true"),
            );
            assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &invalid, "true", 4);

            let runtime = source.replace("ARG", "[guard:[in ready:[b][divide(0)]]]");
            let failure = parse_single_file_ast_diagnostic(&runtime);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0053",
                Some("compile_time_evaluation_error.const_call_requires_constant_arguments"),
            );
            assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &runtime, "echo(", 4);
        }
    }
}

#[test]
fn const_body_slot_defaults_complete_for_free_functions_and_methods() {
    for (declaration, callee) in [
        (
            "label #{this Record -> String: return \"K\"}",
            "Record(1).label()",
        ),
        ("label #{-> String: return \"K\"}", "label()"),
    ] {
        let template = format!("[[:P[from x = {callee}][from]]:Z]");
        for body in [
            format!("read #{{-> String: return {template}}}"),
            format!("read #{{-> String:\n value #String = {template}\n return value}}"),
            format!("read #{{-> String:\n value String = {template}\n return value}}"),
        ] {
            for (first, second) in [(declaration, body.as_str()), (body.as_str(), declaration)] {
                let source = format!(
                    "Record = (value I32)\n{first}\n{second}\nout #String = read()\nresult = out\n"
                );
                let (ast, _, strings) = parse_single_file_ast(&source);
                let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast)
                else {
                    panic!("expected folded text: {source}");
                };
                assert_eq!(strings.resolve(*text), "PKZ", "{source}");
                assert_eq!(
                    ast.const_values.execution_meter().borrow().entered_calls,
                    2,
                    "{source}"
                );
            }
        }
    }
}

#[test]
fn numeric_receiver_resumes_slot_defaults_in_direct_and_nested_catch() {
    for directive in [
        "[from = [number()]]",
        "[if true:[from = rows.get(9) catch { inner #I32 = number()\n then [inner] }]]",
    ] {
        let source = format!(
            "rows #[[I32]] = [[1]]\n\
             render #{{ -> [I32]:\n    value ~= 1\n\
                 output = [[:[value]{directive}]:]\n    return output\n}}\n\
             number #{{ -> I32: return 2}}\nout #[I32] = render()\nresult = out\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[1, 2]);
        assert_eq!(
            ast.const_values.execution_meter().borrow().entered_calls,
            2,
            "{source}"
        );
    }

    let source = "render #{ -> String:\n    value ~= 1\n\
        output = [[:[value][from = [number()]]]:]\n    return output\n}\n\
        number #{ -> I32: return 2}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    assert_eq!(ast_error_count(&failure), 1);
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "output\n}", 6);
}

#[test]
fn numeric_slot_wait_keeps_enclosing_constructors_and_return_channels() {
    let template = "[[:[value][from = [number()]]]:]";
    for expression in [
        format!("({template}).length()"),
        format!("({template}).get(1) catch {{ then 0 }}"),
    ] {
        let source = format!(
            "render #{{ -> I32:\n    value ~= 1\n    output = {expression}\n    return output\n}}\nnumber #{{ -> I32: return 2}}\nout #I32 = render()\nresult = out\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(folded_result_i32(&ast), i32_value(2));
        assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 2);
    }
    let length = format!("({template}).length()");
    // Header completion must reach the ordinary const eligibility boundary.
    let stepped = format!(
        "render #{{ -> I32:\n    value ~= 1\n    loop [0, 1] by {length} {{ return 1 }}\n    return 9\n}}\nnumber #{{ -> I32: return 2}}\n"
    );
    let failure = parse_single_file_ast_diagnostic(&stepped);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.const_function_execution_unsupported"),
    );
    for (body, expected) in [
        ("output ~= 0\n    ~output = @\n    return output", 2),
        ("output ~= 1\n    ~output += @\n    return output", 3),
        ("if true { return @ }\n    return 0", 2),
        ("output = if true then @ else 0\n    return output", 2),
        (
            "output = if value {\n        case 1: then @\n        else: then 0\n    }\n    return output",
            2,
        ),
        (
            "if value {\n        case 1: return @\n        else: return 0\n    }",
            2,
        ),
        ("loop false { return @ }\n    return 0", 0),
        ("loop 0 to @ |i| { return i }\n    return 9", 0),
        ("loop 0 to @ { return 1 }\n    return 9", 1),
        ("loop [@] |item| { return item }\n    return 9", 2),
        (
            "first I32, second = if true then @ + value, 4 else 0, 5\n    return first + second",
            7,
        ),
        (
            "first, second = if true then @ + value, 4 else 0, 5\n    return first + second",
            7,
        ),
        ("first, second = pair(3, @)\n    return first + second", 5),
        ("return Boxed(3, @).amount", 2),
        ("output I64 = cast @\n    return cast output", 2),
    ] {
        let body = body.replace('@', &length);
        let source = format!(
            "Boxed = (start I32, amount I32)\npair #{{a I32, b I32 -> I32, I32: return a, b}}\nrender #{{ -> I32:\n    value ~= 1\n    {body}\n}}\nnumber #{{ -> I32: return 2}}\nout #I32 = render()\nresult = out\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(folded_result_i32(&ast), i32_value(expected), "{source}");
        assert_eq!(
            ast.const_values.execution_meter().borrow().entered_calls,
            if body.contains("pair(") { 3 } else { 2 },
            "{source}"
        );
    }
    let source = format!(
        "render #{{ -> [[I32]]:\n    value ~= 1\n    output = [[0], {template}, [3]]\n    return output\n}}\nnumber #{{ -> I32: return 2}}\nout #[[I32]] = render()\nresult = out\n"
    );
    let (ast, _, _) = parse_single_file_ast(&source);
    let rows = folded_collection(&ast, &source);
    assert_eq!(rows.len(), 3);
    for (row, expected) in rows.iter().zip([&[0][..], &[1, 2], &[3]]) {
        let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(*row) else {
            panic!("missing row")
        };
        assert_i32_items(&ast.const_values, items, expected);
    }
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 2);

    let source = "pair #{ -> I32, String: return 1, [[:P[from x = label()][from]]:Z]}\n\
        label #{ -> String: return \"K\"}\n\
        read #{ -> String: first, second = pair()\n    return [:[first][second]]}\n\
        out #String = read()\nresult = out\n";
    let (ast, _, strings) = parse_single_file_ast(source);
    let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
        panic!("expected folded text")
    };
    assert_eq!(strings.resolve(*text), "1PKZ");
}

#[test]
fn const_body_slot_defaults_resume_repeated_waits_once() {
    let source = "render #{-> [I32]:\n    value ~= 1\n\
        output = [[:[value][from first = [first()]][from second = [second()]]]:]\n\
        return output\n}\n\
        first #{-> I32: return 2}\nsecond #{-> I32: return 3}\n\
        out #[I32] = render()\nresult = out\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, source),
        &[1, 2, 3],
    );
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 3);
}

#[test]
fn uncalled_const_bodies_still_complete_slot_defaults() {
    for body in [
        "[[:[from key = [divide(0)]]]:]",
        "[[:[loop from [I32] |item|:[item][from key = [divide(0)]]]]:]",
    ] {
        let source = format!(
            "read #{{-> [I32]: return {body}}}\n\
             divide #{{n I32 -> I32: return 6 // n}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.divide_by_zero"),
        );
        assert_eq!(ast_error_count(&failure), 1, "{source}");
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, "//", 2);
    }
}

#[test]
fn const_body_slot_defaults_reject_nonconstant_parameters() {
    let source = "read #{n I32 -> [I32]: return [[:[from key = [number(n)]]]:]}\n\
        number #{n I32 -> I32: return n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_eq!(ast_error_count(&failure), 1);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.non_constant_reference_in_constant"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "n)]", 1);
}

#[test]
fn const_body_slot_default_retains_real_dependency_cycles() {
    let source = "frame #[I32] = [:[from key = [number()]]]\n\
        number #{-> I32: return [[:[from key = [frame.length()]]]:].length()}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_eq!(ast_error_count(&failure), 1);
    assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);

    // Method selection creates the second edge during numeric replay, not Stage 3.
    let source = "Record = (n I32)\nrender #{ -> [I32]: value ~= 1\n    output = [[:[value][from = [Record(2).number()]]]:]\n    return output\n}\nnumber #{ this Record -> I32: return render().length()}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    assert_eq!(ast_error_count(&failure), 1);
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "render()", 6);
    let labels = ast_error_label_spans(diagnostic);
    assert_eq!(labels.len(), 1);
    assert_inline_span_at_marker(labels[0], source, "number()", 6);
}

#[test]
fn ordinary_text_defaults_check_guard_only_payloads_before_folding() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let source = format!(
            "{methods}guard #String = [:[if from ready:Y]]\n\
             read {{b Bool -> String: return [[:P[from key = [guard:[in ready:X]]][from]]:Z]}}\n"
        );
        let invalid = source.replace("ready:X", "ready:[loop true:x]");
        let failure = parse_single_file_ast_diagnostic(&invalid);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.template_conditional_loop_const_true"),
        );
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &invalid, "true", 4);
        let runtime = source.replace("ready:X", "ready:[b]");
        let failure = parse_single_file_ast_diagnostic(&runtime);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0021",
            Some("invalid_template_directive.invalid_slot_default"),
        );
    }
}

#[test]
fn discarded_runtime_bodies_still_complete_their_declaration_operands() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for (operand, invalid, valid, reason, marker) in [
            (
                "[[:P[from x = [:[divide(0)]]][from]]:Z]",
                "divide(0)",
                "divide(2)",
                "divide_by_zero",
                "//",
            ),
            (
                "[[:P[from x = [:[label(false)]]][from]]:Z]",
                "label(false)",
                "label(true)",
                "const_assertion_failed",
                "ok,",
            ),
        ] {
            let source = format!(
                "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
                 label #{{ok Bool -> String: assert(ok, \"bad operand\")\n    return \"x\"\n}}\n\
                 read {{n I32 -> String: return [:[n][if false:[divide(0)]{operand}]]}}\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0053",
                Some(&format!("compile_time_evaluation_error.{reason}")),
            );
            assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &source, marker, 2);
            let accepted = source.replace(operand, &operand.replace(invalid, valid));
            let (ast, _, _) = parse_single_file_ast(&accepted);
            assert_eq!(
                ast.const_values.execution_meter().borrow().entered_calls,
                1,
                "{accepted}"
            );
        }
    }
}

#[test]
fn runtime_templates_complete_only_potentially_executed_calls() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let header = format!("{methods}divide #{{n I32 -> I32: return 6 // n}}\n");
        let absent = format!(
            "{header}maybe #I32? = none\n\
             read {{n I32 -> String: return [:[n][if maybe is |i|:[divide(0)]]]}}\n"
        );
        let (ast, _, _) = parse_single_file_ast(&absent);
        assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 0);
        let present = absent.replace("none", "1");
        let failure = parse_single_file_ast_diagnostic(&present);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.divide_by_zero"),
        );
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), &present, "//", 2);
        for output in ["[I32]", "[8 I32]", "String", "[64 Char]"] {
            let source = format!(
                "{header}read {{n I32 -> {output}:\n\
                return [:[n][if false:[divide(0)]][loop 0 to 0:[divide(0)]][if n > 0:[divide(2)]]]\n}}\n"
            );
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_eq!(
                ast.const_values.execution_meter().borrow().entered_calls,
                1,
                "{source}"
            );
            for selected in ["if true", "if n > 0", "loop 0 to 1"] {
                let failure =
                    parse_single_file_ast_diagnostic(&source.replace("if false", selected));
                assert_ast_diagnostic(
                    &failure,
                    "MOTH-RULE-0053",
                    Some("compile_time_evaluation_error.divide_by_zero"),
                );
            }
            let invalid =
                parse_single_file_ast_diagnostic(&source.replacen("divide(0)", "divide(false)", 1));
            assert_ast_diagnostic(&invalid, "MOTH-TYPE-0001", None);
        }
    }
}

#[test]
fn repeated_skips_do_not_suppress_later_selections() {
    let source = "selected #{i I32 -> Bool: return i is 2}\n\
        label #{-> [1 Char]: return \"a\"}\nframe #[2 Char] = [:x[from]]\n\
        text #String = [loop 0 to 4 |i|:[if selected(i):[frame:[label()]]]]\nresult = text\n";
    let (ast, _, strings) = parse_single_file_ast(source);
    let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
        panic!("expected folded text");
    };
    assert_eq!(strings.resolve(*text), "xa");
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 5);
}

#[test]
fn ordinary_templates_complete_selected_calls_once_after_dynamic_and_static_selectors() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        for output in ["String", "[64 Char]"] {
            let source = format!(
                "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
                 off #{{-> Bool: return false}}\n\
                 frame #{output} = [:A[from key][from key]]\n\
                 read {{n I32, flag Bool -> String: return [:[n][if off():[divide(0)]]\
                 [loop 0 to divide(7):[divide(0)]][if flag:[frame:[in key:[divide(2)]]]]]}}\n"
            );
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_eq!(
                ast.const_values.execution_meter().borrow().entered_calls,
                3,
                "{source}"
            );
            let invalid =
                parse_single_file_ast_diagnostic(&source.replace("divide(2)", "divide(0)"));
            assert_ast_diagnostic(
                &invalid,
                "MOTH-RULE-0053",
                Some("compile_time_evaluation_error.divide_by_zero"),
            );
        }
    }
}

#[test]
fn discarded_calls_stay_inactive_across_numeric_completion() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let source = format!(
            "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
            rows #[I32] = []\n\
            read {{n I32 -> String:\n\
                amount = 2\n\
                return [:[n][if false:[amount + divide(0)][if amount is divide(0):x]]\
                    [loop 1 to 1 by amount |i|:[divide(0)]]\
                    [loop rows by amount |item|:[divide(0)]]\
                    [loop \"\" by amount |ch|:[divide(0)]]\
                    [if n > 0:[amount + divide(2)]]]\n}}\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(
            ast.const_values.execution_meter().borrow().entered_calls,
            1,
            "{source}"
        );
        for (from, to) in [
            ("if false", "if true"),
            ("1 to 1", "1 to 2"),
            ("= []", "= [1]"),
            ("\"\"", "\"x\""),
        ] {
            let failure = parse_single_file_ast_diagnostic(&source.replace(from, to));
            assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0053",
                Some("compile_time_evaluation_error.divide_by_zero"),
            );
        }
    }
}

#[test]
fn local_constants_complete_required_calls_in_ordinary_and_const_bodies() {
    for methods in DECLARATION_SCHEDULE_PREFIXES {
        let header = format!("{methods}divide #{{n I32 -> I32: return 6 // n}}\n");
        for output in ["[I32]", "[8 I32]", "String", "[64 Char]"] {
            let source = format!(
                "{header}read {{-> {output}:\n\
                items #{output} = [:[if false:[divide(0)]][loop 0 to 0:[divide(0)]][divide(2)]]\n\
                return items\n}}\n"
            );
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_eq!(
                ast.const_values.execution_meter().borrow().entered_calls,
                1,
                "{source}"
            );
            let failure = parse_single_file_ast_diagnostic(&source.replace("if false", "if true"));
            assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0053",
                Some("compile_time_evaluation_error.divide_by_zero"),
            );
        }
        for (ty, value) in [
            ("I32", "divide(2)"),
            ("[I32]", "[:[if false:[divide(2)]][1]]"),
        ] {
            for (first, second) in [
                (
                    header.as_str(),
                    format!("read #{{-> {ty}:\n items #{ty} = {value}\n return items\n}}\n"),
                ),
                (
                    "",
                    format!(
                        "read #{{-> {ty}:\n items #{ty} = {value}\n return items\n}}\n{header}"
                    ),
                ),
            ] {
                let source = format!("{first}{second}out #{ty} = read()\nresult = out\n");
                let (ast, _, _) = parse_single_file_ast(&source);
                let expected_calls = if ty == "I32" { 2 } else { 1 };
                assert_eq!(
                    ast.const_values.execution_meter().borrow().entered_calls,
                    expected_calls,
                    "{source}"
                );
            }
        }
    }

    for (method, call) in [
        (
            "value #{this Record -> I32: return this.n}",
            "Record(6).value()",
        ),
        ("value #{-> I32: return 6}", "value()"),
    ] {
        let read = format!("read #{{-> String:\n local #String = [:[{call}]]\n return local\n}}");
        for (first, second) in [(method, read.as_str()), (read.as_str(), method)] {
            let source = format!(
                "Record = (n I32)\n{first}\n{second}\nout #String = read()\nresult = out\n"
            );
            assert_folded_text_result(&source, "6");
        }
    }

    assert_folded_text_result(
        "identity #{n I32 -> I32: return n}\n\
         read #{n I32 -> String: return [:[identity(n)]]}\n\
         out #String = read(6)\nresult = out\n",
        "6",
    );

    let failure = parse_single_file_ast_diagnostic(
        "divide #{n I32 -> I32: return 6 // n}\n\
         read #{-> I32: unused #I32 = divide(0)\n return 1}\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );

    for source in [
        "identity #{n I32 -> I32: return n}\n\
         read #{n I32 -> I32: local #I32 = identity(n)\n return local}\n",
        "identity #{n I32 -> I32: return n}\n\
         read #{n I32 -> I32: local #I32 = n\n return local}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.non_constant_reference_in_constant"),
        );
    }

    for body in [
        "local #I32 = read()\n return local",
        "unused #String = [:[from x = [:[read()]]]]\n return 1",
    ] {
        let source = format!("read #{{-> I32:\n {body}\n}}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
    }
}

#[test]
fn runtime_receiver_contract_routes_arguments_before_default_prerequisites() {
    let self_default_missing_args = "Point = (value I32)\n\
        warmup #{-> I32: return 0}\n\
        answer #I32 = Point(1).show(wrong = 1)\n\
        show {this Point, n I32 = answer -> I32: return n}\n";
    let selected_const_body = "Point = (value I32)\n\
        warmup #{-> I32: return 0}\n\
        width #I32 = 2\n\
        answer #I32 = Point(1).show(wrong = 1)\n\
        show {this Point, n I32 = Point(1).size([1, 2]) -> I32: return n}\n\
        size #{this Point, items [width I32] -> I32: return items.length()}\n";
    for source in [self_default_missing_args, selected_const_body] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_eq!(ast_error_count(&failure), 1, "{source}");
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0054",
            Some("invalid_call_shape.named_argument_not_found"),
        );
        assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "wrong", 5);
    }

    let supplied_slot = "Point = (value I32)\n\
        warmup #{-> I32: return 0}\n\
        answer #I32 = Point(1).show(n = 1)\n\
        show {this Point, n I32 = answer -> I32: return n}\n";
    let failure = parse_single_file_ast_diagnostic(supplied_slot);
    assert_eq!(ast_error_count(&failure), 1, "{supplied_slot}");
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.constant_initializer_not_foldable"),
    );
    assert_inline_span_at_marker(
        ast_error_primary_span(diagnostic),
        supplied_slot,
        "#I32 = Point(1).show(n = 1)",
        1,
    );
}

#[test]
fn self_referential_runtime_receiver_default_keeps_known_method() {
    let source = "Point = (value I32)\n\
        warmup #{-> I32: return 0}\n\
        show {this Point, n I32 = Point(1).show(1) -> I32: return n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_eq!(ast_error_count(&failure), 1, "{source}");
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.constant_initializer_not_foldable"),
    );
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "show(1)", 4);
}

#[test]
fn runtime_receiver_catalogue_collision_stays_behind_earlier_signature_error() {
    let source = "Point = (show I32)\n\
        warmup #{-> I32: return 0}\n\
        broken {x Missing -> I32: return 0}\n\
        width #I32 = 2\n\
        show {this Point, n I32 = width -> I32: return n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_eq!(ast_error_count(&failure), 1, "{source}");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0035", None);
    assert_inline_span_at_marker(ast_error_primary_span(diagnostic), source, "Missing", 7);
}

#[test]
fn runtime_receiver_defaults_fold_once_at_their_late_position() {
    let source = "Point = (value I32)\n\
        warmup #{-> I32: return 0}\n\
        seed_point #{-> Point: return Point(9)}\n\
        width #I32 = 2\n\
        show {this Point, seed Point = seed_point(), n I32 = Point(1).size([1, 2]) -> I32: return n}\n\
        size #{this Point, items [width I32] -> I32: return items.length()}\n\
        answer = Point(1).show()\n";
    let (ast, paths, strings) = parse_single_file_ast(source);
    let show = ast
        .nodes
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::Function(path, signature, _)
                if paths.component(*path).map(|id| strings.resolve(id)) == Some("show") =>
            {
                Some(signature)
            }
            _ => None,
        })
        .expect("runtime receiver method should be present");
    let default = show.parameters[2]
        .default
        .expect("runtime receiver default should be retained in the signature");
    assert!(matches!(
        ast.const_values.payload(default),
        Some(ConstValuePayload::FixedScalar(value)) if *value == i32_value(2)
    ));
    assert_eq!(
        ast.const_values.execution_meter().borrow().entered_calls,
        2,
        "each runtime default callee evaluates once at the late signature position"
    );
}
