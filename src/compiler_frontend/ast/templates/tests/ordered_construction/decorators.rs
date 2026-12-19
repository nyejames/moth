//! Ordinary template composition order and schedule interactions that survived child decorator retirement.

use super::*;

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
    let source = "Record = |value I32|\n\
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
fn unresolved_guard_cannot_cross_a_skipped_aggregate_wrapper() {
    for source in [
        "Record = |value I32|\n\
         number #{this Record -> I32: return this.value}\n\
         author #String = [..\"prefix\", loop 0 to 1 |i|:[if from quiet:[Record(7).number()]]]\n\
         result #= author\n",
        "Record = |value I32|\n\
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
