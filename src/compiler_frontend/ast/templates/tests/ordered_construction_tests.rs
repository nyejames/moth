//! Typed ordered construction (V2b.1 const lane) tests.
//!
//! Structural brackets use collection contribution rules rather than ordinary
//! literal entry rules. These fixtures check folded values and their diagnostics.

use crate::compiler_frontend::ast::Ast;
use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::ast::const_values::store::ConstStringValue;
use crate::compiler_frontend::ast::const_values::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExprId, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::InvalidCollectionTypeView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::InvalidTemplateStructureView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::TypeMismatchView;
use crate::compiler_frontend::compiler_messages::{
    InvalidTemplateStructureReason, OrderedConstructionRestriction, RedundantTemplateBodyRepair,
    TypeMismatchContext,
};
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::tests::ast_fixture_support::start_function_body;
use crate::compiler_frontend::tests::parse_support::{
    assert_ast_diagnostic, ast_error_count, ast_error_label_spans, ast_error_primary_span,
    ast_first_error_rendered_message, parse_single_file_ast, parse_single_file_ast_diagnostic,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

#[cfg(feature = "benchmark_counters")]
#[test]
fn typed_wrapper_schema_is_shared_by_binding_and_receiver_intake() {
    use crate::compiler_frontend::instrumentation::{
        AstCounter, lock_counter_test, reset_ast_counters, test_read_ast_counter,
    };
    let _guard = lock_counter_test();
    reset_ast_counters();
    parse_single_file_ast(concat!(
        "wrap #[I32] = [:[0][$slot 1]]\n",
        "first #= [wrap, 1:]\n",
        "second #= [wrap, 2:]\n",
    ));
    assert_eq!(test_read_ast_counter(AstCounter::TirSlotSchemaWalks), 1);

    reset_ast_counters();
    parse_single_file_ast(concat!(
        "wrap #String = [:[$slot = \"a\"]]\n",
        "result #[8 Char] = [wrap:]\n",
        "value = result\n",
    ));
    assert_eq!(test_read_ast_counter(AstCounter::TirSlotSchemaWalks), 1);
}

fn i32_value(value: i64) -> FixedScalarValue {
    FixedScalarValue::signed(FixedScalar::I32, value).expect("test literal fits I32")
}

fn expression_view(ast: &Ast, id: ExprId) -> ExpressionView<'_> {
    ast.expressions
        .view(id)
        .expect("expression id from parsed AST")
}

#[track_caller]
fn folded_result(ast: &Ast) -> &ConstValuePayload {
    let NodeKind::VariableDeclaration(decl) = &start_function_body(ast)[0].kind else {
        panic!("expected a result binding");
    };
    let initializer = expression_view(ast, decl.value.initializer().expect("fixture initializer"));
    let value = match initializer.operation() {
        ExpressionOperationView::Reference(path) => {
            ast.const_values.value_for_path(&path).expect("const path")
        }
        ExpressionOperationView::Constant(value) => value,
        _ => panic!("expected a folded constant"),
    };
    ast.const_values
        .payload(value)
        .expect("folded result payload")
}

#[track_caller]
fn folded_collection<'a>(ast: &'a Ast, source: &str) -> &'a [ConstValueId] {
    let ConstValuePayload::Collection(items) = folded_result(ast) else {
        panic!("expected a folded collection for {source}");
    };
    items
}

fn assert_i32_items(store: &ConstValueStore, items: &[ConstValueId], expected: &[i64]) {
    assert_eq!(items.len(), expected.len());
    for (item, expected) in items.iter().zip(expected) {
        assert!(matches!(
            store.payload(*item),
            Some(ConstValuePayload::FixedScalar(value)) if *value == i32_value(*expected)
        ));
    }
}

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
            "BGB5bbBzb",
        ),
        (
            concat!(
                "pass #String = [:[$slot]]\n",
                "wrap #= [$before \"{\", $after \"}\":[pass:[$slot]]]\n",
                "value #String = [wrap:[\"v\"]]\n",
                "result = value\n",
            ),
            "{{v}}",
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
fn forwarded_text_decorators_preserve_canonical_values() {
    for (slot, forwarded, argument, expected) in [
        ("[$slot]", "[$slot]", "[\"x\"]", "BBxbb"),
        (
            "[$slot key]",
            "[$in key:[$slot key]]",
            "[$in key:[\"x\"]]",
            "Bxb",
        ),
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
                assert_eq!(strings.resolve(*value), expected, "{source}");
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
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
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

    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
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
            "run {n I32 -> [2 I32]: return [$before 7, $after 8:[n]]}\n".into(),
            2,
            3,
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let facts = diagnostic
            .family_view::<InvalidCollectionTypeView>()
            .unwrap();
        assert_eq!(
            (facts.capacity, facts.length),
            (Some(capacity), Some(bound)),
            "{source}"
        );
    }
}

#[test]
fn typed_ordered_construction_folds_i32_children() {
    let source = "numbers #[I32] = [:[0][1][2]]\nresult = numbers\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let items = folded_collection(&ast, source);
    assert_i32_items(&ast.const_values, items, &[0, 1, 2]);
}

#[test]
fn typed_ordered_slots_splice_members_in_wrapper_order() {
    let source = concat!(
        "surround #[I32] = [:[0][$slot 1][99]]\n",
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
            format!("frame #[8 Char] = [:<[$slot 1 = \"b\"]>]\nresult [8 Char] = {application}\n",);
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
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        for output in ["String", "[64 Char]"] {
            let declarations = format!(
                "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
                 overflow #{{n I32 -> I32: return 2147483647 + n}}\n"
            );
            for (slots, application, expected, calls) in [
                ("[$slot 1]", "[frame, divide(2):]", "3", 1),
                ("X[$supplied show:[$slot 1]]", "[frame, divide(2):]", "X", 1),
                ("[$slot 1][$slot 1]", "[frame, divide(2):]", "33", 1),
                (
                    "[$slot 2][$slot 1]",
                    "[frame, divide(2), divide(3):]",
                    "23",
                    2,
                ),
                ("[$slot a][$slot a]", "[frame:[$in a:[divide(2)]]]", "33", 1),
                (
                    "[$slot a][$slot a]",
                    "[frame:[$in a:[:[divide(2)]]]]",
                    "33",
                    1,
                ),
                (
                    "[$slot 1][$slot 1]",
                    "[frame, divide(2), if true:]",
                    "33",
                    1,
                ),
                (
                    "[$supplied a:Y]",
                    "[frame:[$in a:[loop 0 to 1:[divide(0)]]]]",
                    "Y",
                    0,
                ),
                ("[$supplied:Y]", "[frame, loop 0 to 1:[divide(2)]]", "Y", 1),
                ("[$supplied:Y]", "[frame, loop 0 to 0:X]", "", 0),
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
                ("[$slot 2][$slot 1]", "[frame, divide(0), overflow(1):]"),
                ("X[$supplied show:[$slot a]]", "[frame:[$in a:[divide(0)]]]"),
                (
                    "[$slot b][$slot a]",
                    "[frame:[$in a:[divide(0)]][$in b:[overflow(1)]]]",
                ),
                (
                    "[$slot 2][$slot 1]",
                    "[frame:[if true:[divide(0)]][overflow(1)]]",
                ),
                (
                    "[$slot 1][$slot a]",
                    "[frame, [$in a:[divide(0)]], overflow(1):]",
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
        "Record = |value I32|\n",
        "number #{this Record -> I32: return this.value}\n",
        "frame #String = [:[$slot 1][$slot 1]]\n",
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
fn retained_character_children_replay_inside_each_occurrence_decoration() {
    for (application, expected) in [
        ("[frame:[$in a:[:[Record(3).number()]]]]", "<3><3>"),
        (
            "[outer:[$in x:[inner:[$in a:[:[Record(3).number()]]]]]]",
            "<3><3>",
        ),
        ("[frame:[$in a:[$fresh:[Record(3).number()]]]]", "33"),
        (
            "[frame:[$in a:[if Record(3).number() is 3:[\"\"]]]]",
            "<><>",
        ),
        ("[frame:[$in a:[if Record(3).number() is 1:[\"\"]]]]", ""),
        ("[hidden, Record(3).number():]", "X"),
    ] {
        let source = format!(
            "Record = |value I32|\n\
             frame #String = [$before \"<\", $after \">\":[$slot a][$slot a]]\n\
             inner #String = [$before \"<\", $after \">\":[$slot a]]\n\
             outer #String = [:[$slot x][$slot x]]\n\
             hidden #String = [:X[$supplied show:[$slot 1]]]\n\
             out #String = {application}\n\
             number #{{this Record -> I32: return this.value}}\n\
             result = out\n"
        );
        let (ast, _, strings) = parse_single_file_ast(&source);
        let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
            panic!("expected decorated text for {application}");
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
            "count #I32 = 3\np #= [:<p>[$slot]</p>]\nlabel #= [p:[count]]\nresult = label\n",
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
fn const_call_receiver_reaches_structural_brackets() {
    let source = "capture #{items [I32] -> I32: return items.length() }\ncount #I32 = capture([:[1]])\nresult = count\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(folded_result_i32(&ast), i32_value(1));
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
fn slot_on_ordered_construction_is_rejected() {
    let failure = parse_single_file_ast_diagnostic("numbers #[I32] = [$slot 1: [0]]\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.slot_in_head"),
    );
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

#[track_caller]
fn folded_result_i32(ast: &Ast) -> FixedScalarValue {
    match folded_result(ast) {
        ConstValuePayload::FixedScalar(scalar) => *scalar,
        _ => panic!("expected a folded integer"),
    }
}

#[test]
fn nested_colon_after_a_head_offers_a_collection_preserving_repair() {
    let failure = parse_single_file_ast_diagnostic("rows #[[I32]] = [:[1:]]\n");
    let message = ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("[[1]]"),
        "ordered nested `[1:]` should offer `[[1]]`: {message}"
    );
    let repaired = "rows #[[I32]] = [:[[1]]]\nresult = rows\n";
    let (ast, _, _) = parse_single_file_ast(repaired);
    let items = folded_collection(&ast, repaired);
    assert_eq!(items.len(), 1);
}

#[test]
fn empty_nested_ordered_colon_suggests_an_empty_collection() {
    let failure = parse_single_file_ast_diagnostic("rows #[[I32]] = [:[:]]\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.ordered_construction"),
    );
    let message = ast_first_error_rendered_message(&failure);
    assert!(message.contains("`[]`"), "{message}");
}

#[test]
fn receiverless_empty_nested_collection_stays_ambiguous() {
    let failure = parse_single_file_ast_diagnostic("rows = [[]]\n");
    assert_ast_diagnostic(&failure, "MOTH-TYPE-0002", None);
}

#[test]
fn live_const_get_observes_an_ordered_construction() {
    let source = "\
observe #{values [I32] -> I32:
    return values.get(1) catch:
        then 0
    ;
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
    item = values.get(1) catch: then 0;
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
    retained = rows.get(0) catch: then [0];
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
fn ordered_empty_body_repairs_belong_to_the_authored_boundary() {
    let failure = parse_single_file_ast_diagnostic("items #[I32] = [1:]\n");
    let message = ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("`[1]`") && !message.contains("`[[1]]`"),
        "{message}"
    );
    let source = "items #[I32] = [1]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[1]);

    let failure = parse_single_file_ast_diagnostic("items #[I32] = [:[1][:]]\n");
    assert!(!ast_first_error_rendered_message(&failure).contains("`[]`"));
}

#[test]
fn ordered_map_child_keeps_keyed_syntax_and_const_diagnostics() {
    for source in [
        "maps #[[I32 = I32]] = [:[[=]]]\n",
        "staff #[[String = I32]] = [:[[\"name\" = 1]]]\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.constant_initializer_not_foldable"),
        );
    }
    let failure =
        parse_single_file_ast_diagnostic("staff #[[String = I32]] = [: [\"name\" = 1]]\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.body_child_must_be_expression"),
    );
    assert!(ast_first_error_rendered_message(&failure).contains("map"));
}

#[test]
fn presence_only_inline_insert_checks_calls_without_executing_them() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        let declarations = format!(
            "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
            bound #{{n I64 -> I32: return 1}}\n\
            stop #{{n I32 -> Bool: return divide(n) is 1}}\n\
            present #{{n I32 -> I32?: return divide(n)}}\n\
            guard #[I32] = [:[$supplied ready:[7]]]\n"
        );
        for application in [
            "[guard:[$in ready:[divide(0)]]]",
            "[guard, if true:[([$in ready:[divide(0)]])]]",
            "[guard, if true:[$in ready:[divide(0)]]]",
            "[guard:[$in ready:[if present(0) is |item|:[item]]]]",
            "[guard:[$in ready:[loop 0 to divide(0):[1]]]]",
            "[guard:[$in ready:[loop 0 to bound(cast divide(0)):[1]]]]",
            "[guard:[$in ready:[loop stop(0):[1]]]]",
            "[guard:[$in ready:[loop 0 to 1:[divide(0)]]]]",
        ] {
            let source = format!("{declarations}out #[I32] = {application}\nresult = out\n");
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[7]);
        }
        let invalid = parse_single_file_ast_diagnostic(&format!(
            "{declarations}out #[I32] = [guard:[$in ready:[loop true:[1]]]]\n"
        ));
        assert_ast_diagnostic(
            &invalid,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.template_conditional_loop_const_true"),
        );
        let invalid = parse_single_file_ast_diagnostic(&format!(
            "{declarations}out #[I32] = [guard:[$in ready:[divide(\"x\")]]]\n"
        ));
        assert_ast_diagnostic(&invalid, "MOTH-TYPE-0001", None);
        let invalid = parse_single_file_ast_diagnostic(&format!(
            "{declarations}runtime {{-> I32: return 2}}\nout #[I32] = [guard:[$in ready:[loop 0 to runtime():[1]]]]\n"
        ));
        assert_ast_diagnostic(
            &invalid,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.non_constant_reference_in_constant"),
        );
        for declaration in [
            "fill #String = [$in ready:[loop 0 to divide(0):[1]]]",
            "frame #[I32] = [:[$supplied ready:[7]][$slot ready]]\nout #[I32] = [frame:[$in ready:[divide(0)]]]",
            "frame #[I32] = [:[$supplied:[7]]]\nout #[I32] = [frame, loop 0 to divide(0):[1]]",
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
fn discarded_calls_keep_typed_projections_and_cast_requirements() {
    for method in ["", "number #{this Record -> I32: return this.value}\n"] {
        let declarations = format!(
            "Record = |value I32|\n{method}Code ::\n    Value |code I32|,\n;\n\
             extract #{{v Code -> I32: return 1}}\n\
             capture #{{items [I64] -> I32: return 1}}\n\
             divide #{{n I32 -> I32: return 6 // n}}\n\
             guard #[I32] = [:[$supplied ready:[7]]]\n"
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
                "{declarations}out #[I32] = [guard:[$in ready:[{operand}]]]\nresult = out\n"
            );
            let (ast, _, _) = parse_single_file_ast(&source);
            assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[7]);
        }
        for divisor in [0, 1] {
            let source = format!(
                "{declarations}wide #[I64] = [:[$supplied ready:[7]]]\n\
                out #[I64] = [wide:[$in ready:[loop 0 to 1:[cast divide({divisor})]]]]\nresult = out\n"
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
            "out #[I32] = [guard:[$in ready:[if true:[accept(cast \"missing\")]]]]",
            "quiet #String = [:[$supplied ready:Y]]\n~[:[quiet:[$in ready:[accept(cast \"missing\")]]]]",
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
            "{declarations}get {{-> I32: return 2}}\nout #[I32] = [guard:[$in ready:[Record(get()).value]]]\n"
        ));
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.non_constant_reference_in_constant"),
        );
    }
}

#[test]
fn presence_only_insert_does_not_defer_its_slot_declaration_default() {
    let source = "divide #{n I32 -> I32: return 6 // n}\n\
        guard #[I32] = [:[$supplied ready:[7]]]\n\
        out #[I32] = [guard:[$in ready:[$slot inner = [divide(0)]]]]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );
}

#[test]
fn typed_slot_defaults_complete_once_before_application() {
    for method_first in [false, true] {
        let method = "number #{this Record -> I32: return this.value}\n";
        let frame = "frame #[I32] = [:[9][$slot key = [Record(3).number()]][$slot key = [Record(5).number()]]]\n";
        let (first, second) = if method_first {
            (method, frame)
        } else {
            (frame, method)
        };
        let source = format!(
            "Record = |value I32|\n{first}{second}\
            a #[I32] = [frame:]\nb #[I32] = [frame:[$in key:]]\n\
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
    let source = "Record = |value I32|\n\
        echo #{n I32 -> I32: return n}\n\
        take #{a I32, b [I32], c I32 -> I32: return a + b.length() + c}\n\
        read #{v [I32] = [[:[2][$slot k = [Record(4).number()]]]:] -> I32: return v.length()}\n\
        answer #I32 = take(c = echo(5), b = [[:[1][$slot k = [Record(7).number()]]]:[$in k:]], a = read())\n\
        number #{this Record -> I32: return this.value}\n\
        values #[I32] = [answer]\nresult = values\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[8]);
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 5);
}

#[test]
fn typed_default_prerequisites_precede_routing_and_detect_cycles() {
    let source = "Record = |value I32|\n\
        frame #[I32] = [:[1][$slot key = [Record(3).number()]]]\n\
        base #I32 = 7\n\
        number #{this Record -> I32: return base}\n\
        out #[I32] = [frame:]\nresult = out\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[1, 7]);
    for key in ["key", "other"] {
        let source = format!(
            "Record = |value I32|\n\
            out #[I32] = [[:[1][$slot key = [Record(0).number()]]]:[$in {key}:]]\n\
            number #{{this Record -> I32: return 6 // this.value}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.divide_by_zero"),
        );
    }
    let source = "Record = |value I32|\n\
        frame #[I32] = [:[$slot key = [Record(3).number()]]]\n\
        number #{this Record -> I32: return [frame:].length()}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(&failure, "MOTH-RULE-0033", None);
}

#[test]
fn nested_default_resumes_after_a_completed_method_receiver() {
    for base in ["Record(2)", "(Record(2))", "Record(1).next()"] {
        let source = format!(
            "Record = |value I32|\n\
            score #{{this Record, items [I32] -> I32: return this.value + items.length()}}\n\
            next #{{this Record -> Record: return Record(this.value + 1)}}\n\
            answer #I32 = {base}.score([[:[3][$slot x = [Record(2).number()]]]:])\n\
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
fn queued_child_decorator_consumes_the_whole_operand() {
    let prefix = "tail #[I32] = [8, 9]\nitems #= [$after [..tail], $before ";
    let source = format!("{prefix}0\n777:[1][2]]\n");
    let failure = parse_single_file_ast_diagnostic(&source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.unexpected_arguments"),
    );
    assert_spread_span(ast_error_primary_span(diagnostic), &source, "777", 3);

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
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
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
fn nested_default_completes_before_selected_arguments_in_both_schedules() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        for (value, cause) in [(0, "divide_by_zero"), (1, "integer_overflow")] {
            let slot = format!("[[:[2][$slot k = [divide({value})]]]:[$in k:]]");
            for consumer in [
                format!("out #I32 = take(overflow(1), {slot})"),
                format!("out I32 = take(overflow(1), {slot})"),
                format!("read {{-> I32: return take(overflow(1), {slot})}}"),
                format!("read {{n I32 -> I32: return use_items(n + overflow(1), {slot})}}"),
                format!("out = Pair(overflow(1), {slot})"),
                format!("out [I32] = [:[overflow(1)]{slot}]"),
                format!("out I32 = take(overflow(1), [$before divide({value}):[2]])"),
                format!("read {{flag Bool -> [I32]: return [:[if flag:[overflow(1)]]{slot}]}}"),
            ] {
                let source = format!(
                    "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
                    overflow #{{n I32 -> I32: return 2147483647 + n}}\n\
                    take #{{a I32, b [I32] -> I32: return a + b.length()}}\n\
                    use_items {{a I32, b [I32] -> I32: return a + b.length()}}\n\
                    Pair = |a I32, b [I32]|\n{consumer}\n"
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
    let size = "size([[:[1][$slot k = [Record(3).number()]]]:])";
    for (header, expected, calls) in [
        (format!("0 to {size} |i|:[i]"), &[0, 1][..], 2),
        (format!("0 to 5 by {size} |i|:[i]"), &[0, 2, 4][..], 2),
        (format!("0 to {size} by {size} |i|:[i]"), &[0][..], 4),
        (format!("items by {size} |i|:[i]"), &[5, 7][..], 2),
        (format!("0 to {size} by stride:[9]"), &[9, 9][..], 2),
        (format!("record.text by {size}:[9]"), &[9, 9, 9][..], 2),
    ] {
        let source = format!(
            "Record = |value I32|\n\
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
    let source = "Record = |value I32|\n\
        size #{v [I32] -> I32: return v.length()}\n\
        out #[I32] = [loop size([[:[1][$slot k = [Record(2).number()]]]:]) stride:[9]]\n\
        number #{this Record -> I32: return this.value}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0023",
        Some("invalid_expression.expected_operator_before_expression"),
    );
    assert_spread_span(ast_error_primary_span(diagnostic), source, "stride", 6);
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
fn pending_guard_cannot_become_a_head_receiver() {
    let source = "source #I32 = 65\n\
        out #= [$before [cast source], [[$supplied ready:x[$slot k = \"q\"]]:[$in k:[$slot inner]]]:[$in inner:y]]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.wrong_context"),
    );
    assert_spread_span(ast_error_primary_span(diagnostic), source, "$supplied", 9);
}

#[test]
fn suspended_control_edges_expose_names_without_running_defaults_twice() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        for (control, body, expected) in [
            ("if true", "[:y][$slot k]", "Ayzq"),
            ("if true", "[\"y\"]", "Ayzq"),
            ("if false", "[\"y\"]", ""),
            ("loop 0 to 2 |i|", "[:y][$slot k]", "Ayzqyzq"),
            ("loop 0 to 2 |i|", "[\"y\"]", "Ayzqyzq"),
            ("loop 0 to 0 |i|", "[\"y\"]", ""),
        ] {
            let source = format!(
                "{methods}source #I32 = 65\n\
                label #{{n I32 -> String: return [:[6 // n]]}}\n\
                out #= [$before [cast source], [[$after [:z[$slot named = label(2)]], {control}:{body}]:[$in named:[$slot inner]]]:[$in inner:q]]\nresult = out\n"
            );
            let (ast, _, strings) = parse_single_file_ast(&source);
            let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast)
            else {
                panic!("expected decorated text for {source}");
            };
            assert_eq!(strings.resolve(*text), expected, "{source}");
            assert_eq!(
                ast.const_values.execution_meter().borrow().entered_calls,
                1,
                "{source}"
            );
        }
    }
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
fn nested_default_resumes_each_parameter_once() {
    let source = "Record = |value I32|\n\
        read #{a [I32] = [[:[1][$slot k = [Record(4).number()]]]:], \
        b [I32] = [[:[2][$slot k = [Record(5).number()]]]:] -> [I32]: return [:[a][b]]}\n\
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
fn declaration_operands_complete_before_wrapping_and_fixed_membership() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        for (body, expected) in [("[:a][:b]", "éaéb"), ("[if false:[:a]]", "")] {
            let source = format!(
                "{methods}label #{{-> String: return \"é\"}}\n\
                out #String = [$before label():{body}]\nresult = out\n"
            );
            let (ast, _, strings) = parse_single_file_ast(&source);
            let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast)
            else {
                panic!("expected decorated text");
            };
            assert_eq!(strings.resolve(*text), expected);
            assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
        }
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
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let facts = diagnostic
            .family_view::<InvalidCollectionTypeView>()
            .unwrap();
        assert_eq!((facts.capacity, facts.length), (Some(1), Some(2)));
    }
}

#[test]
fn deferred_capacity_uses_selected_rows_and_reusable_prefixes() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        let source = format!(
            "{methods}one #{{-> [2 I32]: return [1]}}\n\
            off #{{-> Bool: return false}}\n\
            label #{{-> String: return \"é\"}}\n\
            items #[1 I32] = [:[one()][if off():[2][3]]]\n\
            rows #[[1 Char]] = [:[:[label()]]]\n\
            frame #[2 Char] = [:[label()][$slot]]\n\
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
            assert_ast_diagnostic(
                &failure,
                "MOTH-SYNTAX-0016",
                Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
            );
        }
    }
}

#[test]
fn selected_fill_cannot_exceed_a_fixed_receiver_inside_a_wider_destination() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        for (declarations, destinations) in [
            (
                "label #{-> String: return \"éx\"}\nframe #[2 Char] = [:x[$slot]]",
                ["[3 Char]", "String"],
            ),
            (
                "label #{-> [I32]: return [1,2]}\nframe #[2 I32] = [:[9][$slot]]",
                ["[3 I32]", "[I32]"],
            ),
        ] {
            for destination in destinations {
                for body in ["[frame:[label()]]", "[:[frame:[label()]][$slot tail]]"] {
                    let source = format!(
                        "{methods}{declarations}\nfits #{destination} = [frame:]\nout #{destination} = {body}\n"
                    );
                    let failure = parse_single_file_ast_diagnostic(&source);
                    let diagnostic = assert_ast_diagnostic(
                        &failure,
                        "MOTH-SYNTAX-0016",
                        Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
                    );
                    let facts = diagnostic
                        .family_view::<InvalidCollectionTypeView>()
                        .unwrap();
                    assert_eq!(
                        (facts.capacity, facts.length),
                        (Some(2), Some(3)),
                        "{source}"
                    );
                    assert_eq!(ast_error_count(&failure), 1);
                    assert_spread_span(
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
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        for (ty, prefix, pair) in [("I32", "[9]", "[1,2]"), ("Char", "\"9\"", "\"12\"")] {
            let result = if ty == "Char" { "String" } else { "[I32]" };
            let source = format!(
                "{methods}prefix #{{-> {result}: return {prefix}}}\n\
                pair #{{-> {result}: return {pair}}}\n\
                frame #[2 {ty}] = [:[$slot]]\n\
                relay #[5 {ty}] = [frame:[prefix()][$slot]]\n\
                fits #[5 {ty}] = [relay:]\n\
                out #[5 {ty}] = [relay:[pair()]]\nresult = out\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-SYNTAX-0016",
                Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
            );
            let facts = diagnostic
                .family_view::<InvalidCollectionTypeView>()
                .unwrap();
            assert_eq!((facts.capacity, facts.length), (Some(2), Some(3)));
            assert_eq!(ast_error_count(&failure), 1);
            assert_spread_span(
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
          frame #[2 I32] = [:[$supplied key:[prefix()][$slot key]]]\n\
          fits #[4 I32] = [frame:]\nout #[4 I32] = [frame:[$in key:[1][2]]]\n",
            "[frame:[$in",
        ),
        (
            "label #{-> [I32]: return [1,2]}\n\
          frame #[2 I32] = [:[9][$slot]]\nouter #[8 I32] = [:[$slot 1]]\n\
          out #[8 I32] = [outer, [frame:[label()]]:]\n",
            "[frame:",
        ),
        (
            "label #{-> String: return \"ab\"}\n\
          frame #[2 Char] = [:x[$slot]]\nouter #String = [:[$slot 1]]\n\
          out #String = [outer, [frame:[label()]]:]\n",
            "[frame:",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let facts = diagnostic
            .family_view::<InvalidCollectionTypeView>()
            .unwrap();
        assert_eq!((facts.capacity, facts.length), (Some(2), Some(3)));
        assert_spread_span(ast_error_primary_span(diagnostic), source, site, 1);
    }
}

#[test]
fn declaration_fields_complete_before_projection_in_authored_order() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        let header = format!(
            "{methods}Pair = |first I32, second I32|\n\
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
            "{methods}Box = |x I32 = 1|\n\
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
    let source = "Counter = |count I32|\nscore #{this Counter -> I32: return this.count }\nvalues #[I32] = [:[Counter(2).score()]]\nresult = values\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[2]);
}

#[test]
fn open_declaration_reuses_selected_calls_across_applications() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        let declarations = format!("{methods}divide #{{n I32 -> I32: return 6 // n}}\n");
        for (body, expected, calls) in [
            (
                "[if true:[divide(2)]][$slot key][if false:[divide(0)]]",
                &[3, 8, 3][..],
                1,
            ),
            (
                "[loop 1 to 4 |i|:[divide(i)][$slot key]]",
                &[6, 8, 3, 8, 2, 8, 6, 3, 2],
                3,
            ),
            (
                "[loop 1 to 3 |i|:[$supplied key:[divide(i)][$slot key]]]",
                &[6, 8, 3, 8],
                2,
            ),
            (
                "[loop 0 to 0 |i|:[divide(0)]][$slot key = [7]][divide(1)]",
                &[8, 6, 7, 6],
                1,
            ),
        ] {
            let source = format!(
                "{declarations}frame #[I32] = [:{body}]\n\
             left #[I32] = [frame:[$in key:[8]]]\n\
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
            "{declarations}frame #[I32] = [:[if true:[divide(0)]][$slot]]\n"
        ));
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.divide_by_zero"),
        );
    }
}

#[test]
fn selected_template_calls_fail_in_authored_order_not_slot_order() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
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
                    format!("[frame:[$in a:[{first}]][$in b:[$slot other]][$in c:[{second}]]]");
                for (slots, application) in [
                    ("[$slot 2][$slot 1]", format!("[frame, {first}, {second}:]")),
                    ("[$slot c][$supplied show:[$slot a]][$slot b]", forwarded),
                    ("[$slot]", format!("[:[if true:[{first}]][{second}]]")),
                    ("[$slot]", format!("[:[loop 0 to 1:[{first}]][{second}]]")),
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
                    assert_spread_span(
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
fn forwarded_sibling_preserves_hidden_calls_and_its_own_defaults() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        for output in ["String", "[8 Char]"] {
            let source = format!(
                "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
                frame #{output} = [:X[$supplied show:[$slot a]][$slot b][$slot b]]\n\
                relay #{output} = [frame:[$in b:[$slot other = \"y\"]][$in a:[divide(2)]]]\n\
                first #{output} = [relay:]\nsecond #{output} = [relay:[$in other:z]]\n\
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
fn retained_casts_use_the_selected_call_result_in_required_templates() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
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
fn module_constant_rejects_value_blocks_before_entering_either_arm() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        for declaration in [
            "out #String = if true then [$before label():[:x]] else \"other\"",
            "out #String = if false then \"other\" else [$after label():[:x]]",
            "out #String = if true then \"other\" else false",
            "value #I32 = 0\nout #= if value is:\n    0 => then \"x\"\n    else => then \"other\"\n;",
        ] {
            let source = format!("{methods}label #{{-> String: return \"K\"}}\n{declaration}\n");
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_eq!(ast_error_count(&failure), 1, "{source}");
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0053",
                Some("compile_time_evaluation_error.module_constant_value_block"),
            );
            assert_spread_span(ast_error_primary_span(diagnostic), &source, "if", 2);
        }
    }
}

#[test]
fn eager_const_arguments_keep_inactive_template_calls_unevaluated() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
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
            "{header}Boxed = |text String|\n\
             unbox #{{arg Boxed -> String: return arg.text}}\n\
             result = unbox(Boxed([:ok[if false:[divide(0)]]]))\n"
        );
        assert_spread_text_result(&nested, "ok");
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
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        let header = format!(
            "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
             echo #{{text String -> String: return text}}\n\
             guard #String = [:[$supplied ready:Y]]\n"
        );
        for payload in ["[loop true:x]", "[divide(0)][loop true:x]"] {
            for argument in [
                format!("[:ok[if false:{payload}]]"),
                format!("[guard:[$in ready:{payload}]]"),
            ] {
                let source = format!("{header}result = echo({argument})\n");
                let failure = parse_single_file_ast_diagnostic(&source);
                let diagnostic = assert_ast_diagnostic(
                    &failure,
                    "MOTH-SYNTAX-0022",
                    Some("invalid_template_structure.template_conditional_loop_const_true"),
                );
                assert_spread_span(ast_error_primary_span(diagnostic), &source, "true", 4);
            }
        }
        assert_spread_text_result(
            &format!("{header}result = echo([guard:[$in ready:[divide(0)]]])\n"),
            "Y",
        );
    }
}

#[test]
fn discarded_calls_validate_arguments_without_executing_siblings() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        let header = format!(
            "{methods}guard #String = [:[$supplied ready:Y]]\n\
             divide #{{n I32 -> I32: return 6 // n}}\n\
             off #{{-> Bool: return false}}\n\
             echo #{{text String, n I32 -> String: return [:[text][n]]}}\n"
        );
        for (control, entries) in [
            ("[if false:CALL]", 0),
            ("[if off():CALL]", 1),
            ("[loop 0 to 0:CALL]", 0),
            ("[loop 0 to divide(7):CALL]", 1),
            ("[guard:[$in ready:CALL]]", 0),
        ] {
            let body = control.replace("CALL", "[echo(ARG, divide(0))]");
            let source = format!("{header}read {{b Bool -> String: return [:[b]{body}]}}\n");
            let valid = source.replace("ARG", "[guard:[$in ready:[divide(0)]]]");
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
            assert_spread_span(ast_error_primary_span(diagnostic), &invalid, "true", 4);

            let runtime = source.replace("ARG", "[guard:[$in ready:[b][divide(0)]]]");
            let failure = parse_single_file_ast_diagnostic(&runtime);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0053",
                Some("compile_time_evaluation_error.const_call_requires_constant_arguments"),
            );
            assert_spread_span(ast_error_primary_span(diagnostic), &runtime, "echo(", 4);
        }
    }
}

#[test]
fn const_body_directives_cannot_depend_on_partially_prepared_callees() {
    for (declaration, callee) in [
        (
            "label #{this Record -> String: return \"K\"}",
            "Record(1).label()",
        ),
        ("label #{-> String: return \"K\"}", "label()"),
    ] {
        for template in [
            format!("[[:P[$slot x = {callee}][$slot]]:Z]"),
            format!("[$before {callee}:[:z]]"),
            format!("[$after [:[{callee}]]:[:z]]"),
        ] {
            for body in [
                format!("read #{{-> String: return {template}}}"),
                format!("read #{{-> String:\n value #String = {template}\n return value}}"),
                format!("read #{{-> String:\n value String = {template}\n return value}}"),
            ] {
                for (first, second) in [(declaration, body.as_str()), (body.as_str(), declaration)]
                {
                    let source = format!("Record = |value I32|\n{first}\n{second}\n");
                    let failure = parse_single_file_ast_diagnostic(&source);
                    let diagnostic = assert_ast_diagnostic(
                        &failure,
                        "MOTH-RULE-0053",
                        Some("compile_time_evaluation_error.const_call_in_const_body_directive"),
                    );
                    assert_eq!(ast_error_count(&failure), 1, "{source}");
                    assert_spread_span(ast_error_primary_span(diagnostic), &source, "label()", 5);
                }
            }
        }
    }
    assert_spread_text_result(
        "stored #String = \"K\"\n\
        read #{-> String: return [[:P[$slot x = stored][$slot]]:Z]}\n\
        out #String = read()\nresult = out\n",
        "PKZ",
    );
}

#[test]
fn ordinary_text_defaults_check_guard_only_payloads_before_folding() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        let source = format!(
            "{methods}guard #String = [:[$supplied ready:Y]]\n\
             read {{b Bool -> String: return [[:P[$slot key = [guard:[$in ready:X]]][$slot]]:Z]}}\n"
        );
        let invalid = source.replace("ready:X", "ready:[loop true:x]");
        let failure = parse_single_file_ast_diagnostic(&invalid);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.template_conditional_loop_const_true"),
        );
        assert_spread_span(ast_error_primary_span(diagnostic), &invalid, "true", 4);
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
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        for (operand, invalid, valid, reason, marker) in [
            (
                "[[:P[$slot x = [:[divide(0)]]][$slot]]:Z]",
                "divide(0)",
                "divide(2)",
                "divide_by_zero",
                "//",
            ),
            (
                "[$before label(false):[:k]]",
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
            assert_spread_span(ast_error_primary_span(diagnostic), &source, marker, 2);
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
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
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
        assert_spread_span(ast_error_primary_span(diagnostic), &present, "//", 2);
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
fn staged_slot_arguments_remain_closed_and_run_once_before_replay() {
    for (slots, application) in [
        ("[$slot 1][$slot 1]", "[frame, divide(2):]"),
        ("[$slot a][$slot a]", "[frame:[$in a:[divide(2)]]]"),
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
                let diagnostic = assert_ast_diagnostic(
                    &failure,
                    "MOTH-SYNTAX-0016",
                    Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
                );
                assert_spread_span(ast_error_primary_span(diagnostic), &narrow, "[frame", 1);
                assert_eq!(ast_error_count(&failure), 1);
            }
        }
    }
}

#[test]
fn ordinary_hidden_and_reordered_slots_capture_in_source_order() {
    let calls =
        "divide #{n I32 -> I32: return 6 // n}\noverflow #{n I32 -> I32: return 2147483647 + n}\n";
    let hidden = "frame #String = [:X[$supplied show:[$slot a]]]\n";
    let valid = format!("{calls}{hidden}result = [frame:[$in a:[divide(2)]]]\n");
    let (ast, _, strings) = parse_single_file_ast(&valid);
    let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
        panic!("expected visible part of the wrapper");
    };
    assert_eq!(strings.resolve(*text), "X");
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
    for (body, reason, marker) in [
        (format!("{hidden}result = [frame:[$in a:[divide(0)]]]"), "divide_by_zero", "//"),
        (format!("{hidden}read {{n I32 -> String: return [frame:[$in a:[n][divide(0)]]]}}"), "divide_by_zero", "//"),
        ("frame #String = [:X[$slot b][$slot a]]\nresult = [frame:[$in a:[divide(0)]][$in b:[overflow(1)]]]".to_owned(), "divide_by_zero", "//"),
        ("frame #String = [:X[$slot b][$slot a]]\nresult = [frame:[$in b:[overflow(1)]][$in a:[divide(0)]]]".to_owned(), "integer_overflow", "+"),
    ] {
        let source = format!("{calls}{body}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0053", Some(&format!("compile_time_evaluation_error.{reason}")));
        assert_spread_span(ast_error_primary_span(diagnostic), &source, marker, marker.len());
    }
}

#[test]
fn grouped_ordered_arguments_distinguish_skipped_and_selected_empty() {
    for (child, expected) in [
        ("if off():[1]", &[7, 2][..]),
        ("if not off():[empty]", &[7, 7, 2][..]),
    ] {
        let source = format!(
            "off #{{-> Bool: return false}}\nframe #[I32] = [:[$slot]]\nempty #[I32] = []\n\
            echo #{{v [I32] -> [I32]: return v}}\nresult = echo([$before 7:[([frame:[{child}]])][2]])\n"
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
             named #[I32] = [:[$supplied ready:[6]]]\n\
             result [I32] = [named:[$in ready:{payload}]]\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[6]);
        assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 0);
    }
}

#[test]
fn conditional_loop_in_a_staged_slot_stays_eligible_until_selection() {
    let source = "off #{-> Bool: return false}\n\
        frame #String = [:A[$slot key]]\n\
        echo #{text String -> String: return text}\n\
        result = echo([frame:[$in key:[loop off():X]]])\n";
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
        frame #String = [:[$slot 1]X[$slot]]\n";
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
        let source =
            format!("{header}guard #String = [:X[$supplied:Y]]\nresult = {construction}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some("compile_time_evaluation_error.divide_by_zero"),
        );
        assert_spread_span(ast_error_primary_span(diagnostic), &source, "//", 2);
    }
    for (slots, construction) in [
        ("[$supplied:Y]", "[guard, loop 0 to 0:[divide(0)]]"),
        (
            "[$supplied key:Y]",
            "[guard:[$in key:[loop 0 to 1:[divide(0)]]]]",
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
fn retained_numeric_capacity_uses_the_selected_view() {
    let source = "off #{-> Bool: return false}\n\
        read {c Char -> [2 Char]:\n amount = 2\n return [:[c][if off():bad][if amount > 0:y]] }\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
    let failure = parse_single_file_ast_diagnostic(&source.replace("false", "true"));
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
    );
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
                frame #[2 Char] = [:x[$slot]]\nread {{n I32 -> String:\n {amount}\n return {construction}}}\n"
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
                let diagnostic = assert_ast_diagnostic(
                    &failure,
                    "MOTH-SYNTAX-0016",
                    Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
                );
                assert_eq!(ast_error_count(&failure), 1);
                assert_spread_span(ast_error_primary_span(diagnostic), &wide, "[frame:", 1);
            }
        }
    }
}

#[test]
fn fixed_arguments_are_proved_at_capture_even_without_a_slot_replay() {
    for (wrapper, payload) in [
        ("[:[$slot]]", "[n][frame:[label()]]"),
        ("[:[$slot key]]", "[$in key:[frame:[label()]]]"),
        (
            "[:X[$supplied show:[$slot key]]]",
            "[$in key:[frame:[label()]]]",
        ),
        (
            "[:X[$supplied show:[$slot key]]]",
            "[$in key:[n][frame:[label()]]]",
        ),
        ("[:X[$supplied show:[$slot 1]]]", "[frame:[label()]]"),
    ] {
        let source = format!(
            "label #{{-> String: return \"a\"}}\nframe #[2 Char] = [:x[$slot]]\n\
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
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        assert_eq!(ast_error_count(&failure), 1, "{wide}");
        assert_spread_span(ast_error_primary_span(diagnostic), &wide, "[frame:", 1);
    }
}

fn assert_unproven_receiver(source: &str, marker: &str) {
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.unproven_fixed_capacity"),
    );
    assert_eq!(ast_error_count(&failure), 1, "{source}");
    assert_spread_span(ast_error_primary_span(diagnostic), source, marker, 1);
}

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
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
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
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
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
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let facts = diagnostic
            .family_view::<InvalidCollectionTypeView>()
            .unwrap();
        assert_eq!((facts.capacity, facts.length), (Some(2), Some(3)));
        assert_eq!(ast_error_count(&failure), 1, "{wide}");
        assert_spread_span(ast_error_primary_span(diagnostic), &wide, "[frame:", 1);
    }
}

#[test]
fn repeated_skips_do_not_suppress_later_selections() {
    let source = "selected #{i I32 -> Bool: return i is 2}\n\
        label #{-> [1 Char]: return \"a\"}\nframe #[2 Char] = [:x[$slot]]\n\
        text #String = [loop 0 to 4 |i|:[if selected(i):[frame:[label()]]]]\nresult = text\n";
    let (ast, _, strings) = parse_single_file_ast(source);
    let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
        panic!("expected folded text");
    };
    assert_eq!(strings.resolve(*text), "xa");
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 5);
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
                assert_spread_span(ast_error_primary_span(diagnostic), &invalid, "[frame:", 1);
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

#[test]
fn selected_proofs_do_not_retire_independent_numeric_receivers() {
    let header = "label #{-> String: return \"a\"}\nframe #[2 Char] = [:x[$slot]]\n\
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
fn ordinary_templates_complete_selected_calls_once_after_dynamic_and_static_selectors() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        for output in ["String", "[64 Char]"] {
            let source = format!(
                "{methods}divide #{{n I32 -> I32: return 6 // n}}\n\
                 off #{{-> Bool: return false}}\n\
                 frame #{output} = [:A[$slot key][$slot key]]\n\
                 read {{n I32, flag Bool -> String: return [:[n][if off():[divide(0)]]\
                 [loop 0 to divide(7):[divide(0)]][if flag:[frame:[$in key:[divide(2)]]]]]}}\n"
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
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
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
fn ordinary_local_constants_select_calls_but_const_body_constants_require_ready_values() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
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
            let source = format!(
                "{header}read #{{-> {ty}:\n    items #{ty} = {value}\n    return items\n}}\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0053",
                Some("compile_time_evaluation_error.const_call_in_const_body_local"),
            );
            assert_spread_span(ast_error_primary_span(diagnostic), &source, "divide(2)", 6);
        }
    }
}

#[test]
fn projected_slot_replay_keeps_the_contributions_own_guard() {
    let source = "Record = |value I32|\n\
        number #{this Record -> I32: return this.value}\n\
        panel #[I32] = [:[$slot data][$slot data]]\n\
        author #[I32] = [:[panel:[$in data:[$supplied quiet:[Record(7).number()]]]][$slot tail]]\n\
        a #[I32] = [author:[$in quiet:]]\n\
        b #[I32] = [author:[$in tail:[9]]]\n\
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
    let source = "Record = |value I32|\n\
        number #{this Record -> I32: return this.value}\n\
        yes #{-> Bool: return true}\nRow = |data [I32]|\n\
        frame #[Row] = [:[if yes():[loop 1 to 3 |i|:[Row([:[i]])]]][$slot]]\n\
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
    let source = "Record = |value I32|\n\
        number #{this Record -> I32: return this.value}\n\
        inner #[I32] = [:[$slot]]\n\
        frame #[[I32]] = [:[inner:[$slot]][[Record(3).number()]]]\n\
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
fn selected_declaration_keeps_receivers_when_only_the_schema_survives() {
    let declarations = "Record = |value I32|\n\
        number #{this Record -> I32: return this.value}\n\
        divide #{n I32 -> I32: return 6 // n}\n\
        frame #[I32] = [:[divide(2)][if false:[$slot key]]]\n";
    let source =
        format!("{declarations}out #[I32] = [frame:[$in key:[divide(1)]]]\nresult = out\n");
    let (ast, _, _) = parse_single_file_ast(&source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, &source), &[3]);
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 2);
}

#[test]
fn selected_declaration_keeps_text_slot_boundaries() {
    let declarations = "Record = |value I32|\n\
        number #{this Record -> I32: return this.value}\n\
        divide #{n I32 -> I32: return 6 // n}\n";
    for output in ["String", "[64 Char]"] {
        let source = format!(
            "{declarations}frame #{output} = [:[if false:[divide(0)]][divide(2)][$slot 1 = \"x\"]]\n\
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
        "{declarations}frame #[String] = [:[ :X[divide(2)][$supplied show:[$slot 1]]][$slot 2]]\n\
         a #[String] = [frame, \"a\", \"b\":[$in show:]]\nb #[String] = [frame, \"c\", \"d\":]\n\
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
fn ordered_slot_calls_survive_an_absent_guard_around_their_occurrences() {
    for output in ["[I32]", "[8 I32]"] {
        let declarations = format!(
            "Record = |value I32|\n\
             overflow #{{n I32 -> I32: return 2147483647 + n}}\n\
             frame #{output} = [:[7][$supplied show:[$slot 1][$slot 1]]]\n"
        );
        let method = "number #{this Record -> I32: return 6 // this.value}";
        for (application, expected, calls) in [
            ("[frame, Record(2).number():]", &[7][..], 1),
            (
                "[frame, Record(2).number():[$in show:[Record(0).number()]]]",
                &[7, 3, 3][..],
                1,
            ),
            ("[frame, Record(2).number():[$in show:]]", &[7, 3, 3][..], 1),
            ("[frame:[$in show:[Record(0).number()]]]", &[7][..], 0),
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
                "[$supplied show:[$slot a]]",
                "[hidden:[$in a:[Record(0).number()]]]",
            ),
            (
                "[$slot 2][$supplied show:[$slot 1]]",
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
        "Record = |value I32|\n",
        "overflow #{n I32 -> String: return [:[2147483647 + n]]}\n",
        "frame #[String] = [:[ :X[$supplied show:[$slot 1][$slot 1]]][$slot 2]]\n",
    );
    let method = "number #{this Record -> I32: return 6 // this.value}";
    for (fill, expected) in [("", "X"), ("[$in show:]", "X33")] {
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
    for mutation in ["~source.push(9)", "~source.set(0, 9) catch: return 0;"] {
        let source = format!(
            "observe #{{ -> I32:\n    source ~[I32] = [1, 2]\n    values [I32] = [:[source]]\n    {mutation}\n    return values.get(0) catch: then 0;\n}}\nvalue #I32 = observe()\nresult = value\n"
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
        let source = source.replace("catch then [99]", "catch: return calls.length() + 6;");
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(folded_result_i32(&ast), i32_value(7), "{construction}");
    }
}

#[test]
fn retained_numeric_template_catch_reports_missing_failure_facts() {
    // See "Deferred numeric template contributions do not reach an enclosing `catch`"
    // in docs/bug-reports.md. The ordinary bracket retains its whole protected fragment.
    let ordered = "observe #{ -> I32:\n    source = [1, 2]\n    values [I32] = [:[source.get(9)][2]] catch: return 7;\n    return values.length()\n}\nvalue #I32 = observe()\nresult = value\n";
    let ordinary = ordered.replace("[:[source.get(9)][2]]", "[source.get(9), 2]");
    let (ast, _, _) = parse_single_file_ast(&ordinary);
    assert_eq!(folded_result_i32(&ast), i32_value(7));
    let failure = parse_single_file_ast_diagnostic(ordered);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.catch_on_non_fallible"),
    );
    assert_spread_span(ast_error_primary_span(diagnostic), ordered, "catch", 5);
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
            "observe #{{ -> String:\n    source [String] = [\"original\"]\n    text String = {construction} catch: return \"x\";\n    return text\n}}\nvalue #String = observe()\nresult = value\n"
        );
        assert_spread_text_result(&source, "x");
    }
}

#[test]
fn ordered_const_copy_preserves_its_independent_row() {
    for construction in ["[copy source]", "[:[copy source]]"] {
        let source = format!(
            "observe #{{ -> I32:\n    source ~[I32] = [1, 2]\n    values [[I32]] = {construction}\n    ~source.push(9)\n    row = values.get(0) catch: then [0];\n    return row.length()\n}}\nvalue #I32 = observe()\nresult = value\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(folded_result_i32(&ast), i32_value(2), "{construction}");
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
fn ordered_string_child_completes_default_only_wrapper() {
    let source =
        "card #= [:<[$slot = \"default\"]>]\nwords #[String] = [:[card:]]\nresult = words\n";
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
fn ordered_restrictions_label_the_authored_directive() {
    use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceId};
    use crate::compiler_frontend::tests::parse_support::ast_error_primary_span;

    let ordered = "invalid_template_structure.ordered_construction";
    for (source, directive, reason) in [
        ("items #[I32] = [$code \"moth\":[1]]\n", "$code", ordered),
        (
            "items #[I32] = [$slot]\n",
            "$slot",
            "invalid_template_structure.slot_in_head",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let error = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0022", Some(reason));
        let span = ast_error_primary_span(error).expect("authored directive span");
        let extended = ExtendedSpanBuilder::new();
        let range = span.resolve_with(extended.resolver_for(SourceId::COMPILATION_ROOT));
        assert_eq!(range.start() as usize, source.find(directive).unwrap());
    }
}

#[test]
fn ordered_construction_rejects_raw_text_and_text_only_head_items() {
    use OrderedConstructionRestriction::{Formatter, RawFormatter, RawText, Wrapper};

    for (source, expected) in [
        ("numbers #[I32] = [:hello]\n", RawText),
        (
            "quiet #[I32] = [:[$supplied ready:[7]]]\nrows #[[I32]] = [[1:A[quiet:[$in ready:[$slot x]]]]:[[8]]]\n",
            RawText,
        ),
        ("numbers #[I32] = [$md:[0]]\n", Formatter),
        ("items #[I32] = [$raw:[0]]\n", RawFormatter),
        ("words #[String] = [$raw:[\"hello\"]]\n", RawFormatter),
        (
            "wrap #[I32] = [:[$supplied active, $raw:[1]]]\n",
            RawFormatter,
        ),
        (
            "wrap #[I32] = [:[$raw, $supplied active:[1]]]\n",
            RawFormatter,
        ),
        (
            "wrap #[I32] = [:[$slot a]]\nitems #[I32] = [wrap:[$in a, $raw:[1]]]\n",
            RawFormatter,
        ),
        (
            "wrap #[String] = [:[$slot a]]\nfill #= [$in a, $raw:[\"value\"]]\nitems #= [wrap:[fill]]\n",
            RawFormatter,
        ),
        (
            "wrap #[String] = [:[$supplied a:[\"yes\"]]]\nrecord #= (fill = [$in a, $html:[\"value\"]])\nitems #= [wrap, record.fill:]\n",
            Formatter,
        ),
        (
            "card #String = [:[$slot = \"ok\"]]\nitems #[I32] = [card:[1]]\n",
            Wrapper,
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.ordered_construction"),
        );
        let facts = diagnostic
            .family_view::<InvalidTemplateStructureView>()
            .expect("template structure diagnostic");
        let Some(InvalidTemplateStructureReason::OrderedConstruction { restriction }) =
            facts.reason.to_reason(None, facts.limit)
        else {
            panic!("expected an ordered construction restriction in {source}");
        };
        assert_eq!(restriction, expected, "{source}");
    }
}

#[test]
fn ordered_named_insert_rejects_its_own_child_decorators() {
    use OrderedConstructionRestriction::{After, Before, Fresh};

    let declarations = "ordinary #[1 String] = [:[$slot key]]\n\
                        guarded #[1 String] = [:[$supplied key:[\"on\"]]]\n\
                        text #String = [:[$slot key]]\n";
    for (directive, reason) in [
        ("$before \"{\"", Before),
        ("$after \"}\"", After),
        ("$fresh", Fresh),
    ] {
        for receiver in ["ordinary", "guarded"] {
            let insert = format!("[$in key, {directive}:[\"x\"]]");
            for (provider, application, site) in [
                (String::new(), format!("{receiver}:{insert}"), "[$in"),
                (
                    format!("fill #String = {insert}\n"),
                    format!("{receiver}, fill:"),
                    "fill:",
                ),
                (
                    format!("fill #String = {insert}\n"),
                    format!("{receiver}:[fill]"),
                    "[fill]",
                ),
                (
                    format!(
                        "fill #String = {insert}\nheld #= (outer = (part = fill))\n\
                             good #String = [text:[held.outer.part]]\n"
                    ),
                    format!("{receiver}:[held.outer.part]"),
                    "[held.outer.part]",
                ),
            ] {
                let source = format!("{declarations}{provider}out #[1 String] = [{application}]\n");
                let failure = parse_single_file_ast_diagnostic(&source);
                assert_eq!(ast_error_count(&failure), 1, "{source}");
                let diagnostic = assert_ast_diagnostic(
                    &failure,
                    "MOTH-SYNTAX-0022",
                    Some("invalid_template_structure.ordered_construction"),
                );
                assert!(
                    ast_first_error_rendered_message(&failure).contains("named insert (`$in`)"),
                    "{source}"
                );
                let facts = diagnostic
                    .family_view::<InvalidTemplateStructureView>()
                    .unwrap();
                assert_eq!(
                    facts.reason.to_reason(None, facts.limit),
                    Some(InvalidTemplateStructureReason::OrderedConstruction {
                        restriction: reason
                    }),
                    "{source}",
                );
                let token = directive.split_whitespace().next().unwrap();
                assert_spread_span(
                    ast_error_primary_span(diagnostic),
                    &source,
                    token,
                    token.len(),
                );
                let labels = ast_error_label_spans(diagnostic);
                assert_eq!(labels.len(), 1);
                let starts_at = labels[0].unwrap().local().inline_range().unwrap().start() as usize;
                let site_start = source.rfind(site).unwrap();
                assert!(
                    (site_start..site_start + site.len()).contains(&starts_at),
                    "{source}"
                );
            }
        }
    }
}

#[test]
fn unknown_ordered_insert_points_to_current_record_projection() {
    let declarations = "fill #String = [$in key:[1]]\n\
                        held #= (part = fill)\n\
                        text #String = [:[$slot key]]\n\
                        numbers #[I32] = [:[$slot other]]\n\
                        earlier #String = [text:[held.part]]\n";
    for (application, occurrence) in [
        ("numbers:[held.part]", "[held.part]"),
        ("numbers, held.part:", "held.part"),
    ] {
        let source = format!("{declarations}out #[I32] = [{application}]\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.insert_targets_unknown_named_slot"),
        );
        let range = ast_error_primary_span(diagnostic)
            .unwrap()
            .local()
            .inline_range()
            .unwrap();
        let start = source.rfind(occurrence).unwrap();
        assert_eq!(range.start() as usize, start, "{source}");
    }
}

#[test]
fn ordered_named_head_operand_mismatch_labels_guard_only_contract() {
    for (element, guard_value, operand, marker) in [
        ("I32", "7", "true", "true"),
        ("I32", "7", "[true]", "true"),
        ("Bool", "false", "[1,2]", "1"),
    ] {
        let declaration = format!("wrap #[{element}] = [:[$supplied key:[{guard_value}]]]\n");
        for application in [
            format!("wrap:[$in key, {operand}:]"),
            format!("wrap:[{operand}, $in key:]"),
            format!("wrap, [$in key, {operand}:]:"),
            format!("wrap:[([$in key, {operand}:])]"),
        ] {
            let source = format!("{declaration}out #[{element}] = [{application}]\n");
            let failure = parse_single_file_ast_diagnostic(&source);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0052",
                Some("invalid_template_slot.argument_type_mismatch"),
            );
            let span = ast_error_primary_span(diagnostic)
                .unwrap()
                .local()
                .inline_range()
                .unwrap();
            let start = declaration.len() + source[declaration.len()..].find(marker).unwrap();
            assert_eq!(span.start() as usize, start, "{source}");
            let labels = ast_error_label_spans(diagnostic);
            assert_eq!(labels.len(), 1);
            let span = labels[0].unwrap().local().inline_range().unwrap();
            assert_eq!(
                span.start() as usize,
                source.find("[$supplied").unwrap(),
                "{source}"
            );
        }
    }
}

#[test]
fn ordinary_head_arithmetic_does_not_receive_a_named_slot_contract() {
    let source = "wrap #[U64] = [:[$slot key]]\n\
        out #[U64] = [wrap, ([$in key, 4294967296:] + 1):]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0008",
        Some("invalid_number_literal.outside_fixed_scalar_range"),
    );
    assert_spread_span(ast_error_primary_span(diagnostic), source, "4294967296", 10);
}

#[test]
fn named_slot_without_a_map_shape_preserves_the_map_entry_diagnostic() {
    for application in [
        "wrap, [$in key, [1 = true, 2 = 4]:]:",
        "wrap, ([$in key, [1 = true, 2 = 4]:]):",
        "wrap:[([$in key, [1 = true, 2 = 4]:])]",
    ] {
        let source =
            format!("wrap #[I32] = [:[$supplied key:[7]]]\nout #[I32] = [{application}]\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
        let mismatch = diagnostic.family_view::<TypeMismatchView>().unwrap();
        assert_eq!(mismatch.context, TypeMismatchContext::MapValue, "{source}");
        assert!(ast_error_label_spans(diagnostic).is_empty(), "{source}");
    }
}

#[test]
fn unknown_ordered_insert_takes_priority_over_its_decorator() {
    let declarations = "wrap #[I32] = [:[$slot actual]]\n";
    let insert = "[$in missing, $before \"{\":[1]]";
    for (setup, application) in [
        (String::new(), format!("wrap:{insert}")),
        (String::new(), format!("wrap:[$in actual:{insert}]")),
        (String::new(), format!("wrap, {insert}:")),
        (format!("fill #String = {insert}\n"), "wrap:[fill]".into()),
        (
            format!("fill #String = [$in actual:{insert}]\nheld #= (inner = (part = fill))\n"),
            "wrap:[held.inner.part]".into(),
        ),
    ] {
        let source = format!("{declarations}{setup}out #[I32] = [{application}]\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.insert_targets_unknown_named_slot"),
        );
    }
}

#[test]
fn rejected_row_insert_reaches_named_routing() {
    let declarations = "wrap #[[I32]] = [:[$slot key]]\n";
    for (head, code, reason, marker) in [
        (
            "$in missing, \"no contract\"",
            "MOTH-RULE-0052",
            "invalid_template_slot.insert_targets_unknown_named_slot",
            "[$in",
        ),
        (
            "$in key, $html",
            "MOTH-SYNTAX-0022",
            "invalid_template_structure.ordered_construction",
            "$html",
        ),
        (
            "$in missing",
            "MOTH-RULE-0052",
            "invalid_template_slot.insert_targets_unknown_named_slot",
            "[$in",
        ),
    ] {
        for (application, site) in [
            (format!("wrap:[{head}:[[4,5]]]"), "[$in"),
            (format!("wrap, [{head}:[[4,5]]]:"), "[$in"),
        ] {
            let source = format!("{declarations}out #[[I32]] = [{application}]\n");
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_eq!(ast_error_count(&failure), 1);
            let diagnostic = assert_ast_diagnostic(&failure, code, Some(reason));
            let span = ast_error_primary_span(diagnostic)
                .unwrap()
                .local()
                .inline_range()
                .unwrap();
            assert_eq!(
                span.start() as usize,
                source.find(marker).unwrap(),
                "{source}"
            );
            if code == "MOTH-SYNTAX-0022" {
                let labels = ast_error_label_spans(diagnostic);
                assert_eq!(labels.len(), 1);
                let label = labels[0].unwrap().local().inline_range().unwrap();
                assert_eq!(
                    label.start() as usize,
                    source.find(site).unwrap(),
                    "{source}"
                );
            }
        }
    }
}

#[test]
fn an_unbound_insert_has_no_type_contract_for_its_nested_row() {
    let source = "wrap #[[I32]] = [:[$slot key]]\n\
         out #[[I32]] = [wrap:[([$in missing:[:[[4,5]]]])]]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0052",
        Some("invalid_template_slot.insert_targets_unknown_named_slot"),
    );
    assert_spread_span(
        ast_error_primary_span(diagnostic),
        source,
        "[$in missing",
        1,
    );
}

#[test]
fn an_insert_cannot_supply_a_grandparent_slot() {
    for (ty, slots, payload) in [
        ("String", "[$slot parent][$slot child]", "text"),
        ("[8 Char]", "[$slot parent][$slot child]", "text"),
        ("[I32]", "[$slot parent][$slot child]", "[1]"),
        ("[I32]", "[$supplied parent:[7]][$slot child]", ""),
        ("[I32]", "[$slot parent][$supplied child:[8]]", "[1]"),
    ] {
        let declarations = format!("wrap #{ty} = [:{slots}]\n");
        let fill = format!("[$in parent:{payload}[$in child:[2]]]");
        for usage in [
            format!("result #{ty} = [wrap:{fill}]\n"),
            format!("result {{-> {ty}: return [wrap, {fill}:]}}\n"),
            format!("saved #{ty} = {fill}\nresult #{ty} = [wrap:[saved]]\n"),
            format!("record #= (part = {fill})\nresult #{ty} = [wrap, record.part:]\n"),
            format!("result #{ty} = [wrap:[$in parent:[([:[$in child:[2]]])]]]\n"),
        ] {
            let source = format!("{declarations}{usage}");
            let failure = parse_single_file_ast_diagnostic(&source);
            assert_eq!(ast_error_count(&failure), 1, "{source}");
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0052",
                Some("invalid_template_slot.insert_targets_unknown_named_slot"),
            );
            assert_spread_span(ast_error_primary_span(diagnostic), &source, "[$in child", 1);
        }
    }
}

#[test]
fn runtime_slot_sources_cannot_hide_an_insert_before_guard_only_discard() {
    for parent in ["[$supplied parent:P]", "[$slot parent]"] {
        let source = format!(
            "outer #String = [:{parent}[$slot child]]\n\
             inner #String = [:[$slot]]\n\
             run {{value String -> String: return [outer:[$in parent:[inner:[:[value][$in child:X]]]]]}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1, "{source}");
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.insert_targets_unknown_named_slot"),
        );
        assert_spread_span(ast_error_primary_span(diagnostic), &source, "[$in child", 1);
    }
}

#[test]
fn stored_and_grouped_inserts_cannot_cross_a_fill_boundary() {
    for fill in [
        "[$in parent:[$in parent:[2]]]",
        "[$in parent:[part]]",
        "[$in parent:[record.part]]",
        "[$in parent, (part):]",
        "[$in parent, [:[record.part]]:]",
        "[$in parent, [:[$in child:[2]]]:]",
        "[$in parent:[$in child:]]",
    ] {
        let source = format!(
            "wrap #[I32] = [:[$slot parent][$slot child]]\n\
             part #[I32] = [$in child:[2]]\n\
             record #= (part = part)\n\
             saved #[I32] = {fill}\n\
             result #[I32] = [wrap:[saved]]\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1, "{source}");
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.insert_targets_unknown_named_slot"),
        );
    }
}

#[test]
fn unhandled_fallible_ordered_operands_are_diagnosed_after_retention() {
    for contribution in [
        "[:[source.get(0)][2]]",
        "[source.get(0):[2]]",
        "[if true:[source.get(0)]]",
    ] {
        for call in ["", "value #I32 = o()\n"] {
            let source = format!(
                "o #{{ -> I32:\n    source = [1, 2]\n    v [I32] = {contribution}\n    return 1\n}}\n{call}[:hello]\n"
            );
            assert_ast_diagnostic(
                &parse_single_file_ast_diagnostic(&source),
                "MOTH-RULE-0046",
                Some("invalid_builtin_call.unhandled_fallible_call"),
            );
        }
    }
}

#[test]
fn ordered_operand_errors_and_casts_use_value_bracket_rules() {
    let source = "v #[I32] = [:[cast \"7\"]]\nresult = v\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[7]);

    let source =
        "o #{ -> [I32]:\n    src = [1, 2]\n    return [: [(src.get(9) catch: then 7;)][2]]\n}\n";
    assert_ast_diagnostic(
        &parse_single_file_ast_diagnostic(source),
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.catch_outside_boundary"),
    );

    let ordered = parse_single_file_ast_diagnostic("items #[I32] = [:[none]]\n");
    let ordinary = parse_single_file_ast_diagnostic("items #[I32] = [none]\n");
    assert_eq!(
        ast_first_error_rendered_message(&ordered),
        ast_first_error_rendered_message(&ordinary)
    );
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
    let source = "identity type T {v T -> T: return v}\n\
                  take {v F32 -> F32: return v}\n\
                  run {-> I32:\n    value ~= 1.5\n    other = identity(1)\n    output = [[:[value][$slot]]:[other]]\n    seen = take(value)\n    return 1\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0052",
        Some("invalid_template_slot.argument_type_mismatch"),
    );
    assert_spread_span(ast_error_primary_span(diagnostic), source, "other]", 5);
}

#[test]
fn pending_slot_entry_conflicts_use_the_direct_reference_in_source_order() {
    let program = |before: &str, entries: &str, after: &str| {
        format!(
            "take {{v U64 -> U64: return v}}\nsmall {{v I32 -> I32: return v}}\n\
             run {{-> I32:\n    value ~= 4294967296\n    other ~= 3\n    {before}\
             \n    output = [[:[value][$slot]]:[[{entries}]]]\n    {after}\n    return 1\n}}\n"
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
        assert_spread_span(ast_error_primary_span(diagnostic), &source, second, 5);
        let labels = ast_error_label_spans(diagnostic);
        assert_eq!(labels.len(), 1, "{source}");
        assert_spread_span(labels[0], &source, first, 5);
    }

    // An independently typed fill cannot choose its receiver's width.
    let source = program("", "other, 3", "observed = take(other)");
    let failure = parse_single_file_ast_diagnostic(&source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0008",
        Some("invalid_number_literal.outside_fixed_scalar_range"),
    );
    assert_spread_span(
        ast_error_primary_span(diagnostic),
        &source,
        "4294967296",
        10,
    );
}

#[test]
fn empty_rows_cannot_lend_a_sibling_type_back_to_the_slot_receiver() {
    for application in [
        "[[[[value]]:[$slot]]:[[[[]], [[wide]]]]]",
        "[[[[value]]:[$slot]]:[[[[wide]], [[]]]]]",
        "[[:[value][$slot]]:[[..[], wide]]]",
        "[[:[value][$slot]]:[[wide, ..[]]]]",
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
        assert_spread_span(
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
fn receiverless_nested_control_uses_sibling_numeric_evidence() {
    let source = "wide #[U64] = [8]\nitems #= [:[if true:[1]][wide]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    let [first, second] = folded_collection(&ast, source) else {
        panic!("expected both authored contributions");
    };
    for (&item, expected) in [(first, 1), (second, 8)] {
        let expected = FixedScalarValue::unsigned(FixedScalar::U64, expected).unwrap();
        assert!(
            matches!(ast.const_values.payload(item), Some(ConstValuePayload::FixedScalar(actual)) if *actual == expected)
        );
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
        "card #= [:<p>[$slot]</p>]\nout #= [:[false, card, if false:[7]]]\n",
        "card #= [:<p>[$slot]</p>]\ncheck {n I32 -> Bool: return false }\nf {:\n    n = 3\n    out = [:[check(n), card, if false:[7]]]\n}\n",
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
            assert_spread_span(ast_error_primary_span(diagnostic), &source, later, length);
            let labels = ast_error_label_spans(diagnostic);
            assert_eq!(labels.len(), 1);
            assert_spread_span(labels[0], &source, earlier, earlier_length);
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
                "Fault = | detail I32 |\nload {{n I32 -> I64, Fault!: return! Fault(n) }}\nwide #I64 = 7\nneed {{n I32:}}\nf {{{parameter}:\n    {declaration}out = {expression}\n    need(n)\n}}\n"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-SYNTAX-0022",
                Some("invalid_template_structure.ordered_construction"),
            );
            assert_spread_span(
                ast_error_primary_span(diagnostic),
                &source,
                later,
                later_len,
            );
            let labels = ast_error_label_spans(diagnostic);
            assert_eq!(labels.len(), 1);
            assert_spread_span(labels[0], &source, earlier, earlier_len);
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
        assert_spread_span(ast_error_primary_span(diagnostic), &source, "m]]", 1);
        assert_spread_span(ast_error_label_spans(diagnostic)[0], &source, "n][m", 1);
    }
}

#[test]
fn both_operand_states_reject_ordered_values_in_text() {
    for (parameter, declaration) in [("n I64", ""), ("", "n = 3\n    ")] {
        for expression in ["[:value [[..[:[n]]]]]", "[card:[[..[:[n]]]]]"] {
            let source = format!(
                "card #= [:<p>[$slot]</p>]\nf {{{parameter}:\n    {declaration}out = {expression}\n    take(n)\n}}\ntake {{n I64:}}\n"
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
    let source = "Failure = | message String |\npick {value I32 -> I32, Failure!: return value }\nobserve {step I32 -> I32:\n    limit = 3\n    return pick(([7:[step + limit]]).length()) catch then 99\n}\n";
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
fn ordered_const_functions_read_module_constants_and_const_record_fields() {
    for (declaration, operand) in [
        ("row #[I32] = [1, 2]\n", "row"),
        ("Box = |items [I32]|\nbox #Box = Box([1, 2])\n", "box.items"),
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
    assert_ast_diagnostic(
        &parse_single_file_ast_diagnostic(source),
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
    );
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
    let source = "Item = |value I32|\nitems #[Item] = [Item(4):[Item(5)]]\nresult = items\n";
    assert_folded_record_values(source, &[4, 5]);
}

#[test]
fn eager_ordered_loop_ingests_a_custom_type_list() {
    let source = "Item = |value I32|\nitems #[Item] = [loop 0 to 2 |i|:[[Item(i), Item(i + 10)]]]\nresult = items\n";
    assert_folded_record_values(source, &[0, 10, 1, 11]);
}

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
        "count #{{source String -> I32:\n    total ~I32 = 0\n    loop source |ch|:\n        if ch is '🙂':\n            ~total += 1\n        ;\n    ;\n    return total\n}}\nresult #I32 = count(\"{}\")\nvalue = result\n",
        "é🙂".repeat(750)
    );
    let (ast, _, _) = parse_single_file_ast(&source);
    assert_eq!(folded_result_i32(&ast), i32_value(750));
}

#[test]
fn known_character_list_and_quoted_map_keys_compare_by_content() {
    for source in [
        "bad = [\"Hi\" = 1, ['H', 'i'] = 2]\n",
        "word #{-> String: return \"Hi\"}\nbad [String = I32] = [\"Hi\" = 1, [:[word()]] = 2]\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0033",
            Some("invalid_map_literal.duplicate_known_key"),
        );
    }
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
        assert_spread_text_result(source, expected);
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
    assert_spread_span(ast_error_primary_span(diagnostic), source, "..items", 2);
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
    assert_spread_span(ast_error_primary_span(diagnostic), source, "..right", 2);
    let labels = ast_error_label_spans(diagnostic);
    assert_eq!(labels.len(), 1, "{source}");
    assert_spread_span(labels[0], source, "..left", 2);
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
    assert_spread_span(ast_error_primary_span(diagnostic), source, "missing", 7);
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
        assert_spread_span(ast_error_primary_span(diagnostic), &source, "..right", 2);
        let labels = ast_error_label_spans(diagnostic);
        assert_eq!(labels.len(), 1, "{source}");
        assert_spread_span(labels[0], &source, "..left", 2);
        let message = ast_first_error_rendered_message(&failure);
        for expected_type in expected_types {
            assert!(message.contains(expected_type), "{message}");
        }
    }
}

#[test]
fn nested_spread_receives_ordered_body_candidates_but_postfix_base_does_not() {
    let text = "items #[String] = [\"a\"]\nwords #[String] = [:[[..items]]]\nobserve #{ -> String:\n    return words.get(0) catch then \"no\"\n}\nresult #String = observe()\nvalue = result\n";
    assert_spread_text_result(text, "a");
    let empty = "result #[I32] = [0:[[..[]]][1]]\nvalue = result\n";
    let (ast, _, _) = parse_single_file_ast(empty);
    assert_i32_items(&ast.const_values, folded_collection(&ast, empty), &[0, 1]);
    let postfix = "words #[String] = [\"yes\"]\nobserve #{ -> String:\n    word String = [..words].get(0) catch then \"no\"\n    return word\n}\nvalue #String = observe()\nresult = value\n";
    assert_spread_text_result(postfix, "yes");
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
    assert_spread_text_result(source, "<missing>");

    let source = "page String = \"Moth\"\nitems [I32] = [..page]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    assert_spread_span(ast_error_primary_span(diagnostic), source, "..page", 2);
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
        assert_spread_span(labels[0], source, "..left", 2);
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
        assert_spread_span(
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
    assert_spread_span(ast_error_primary_span(diagnostic), source, "..", 2);
}

#[test]
fn fixed_wrapper_counts_each_routed_body_position_before_capacity_check() {
    let definition = "wrap #[3 I32] = [:[5][$slot 1][$slot 2][$slot 2]]\n";
    for application in [
        "result #= [wrap:[3][4]]\n",
        "make {a I32, b I32 -> [3 I32]: return [wrap:[a][b]]}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(&format!("{definition}{application}"));
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let facts = diagnostic
            .family_view::<InvalidCollectionTypeView>()
            .unwrap();
        assert_eq!((facts.capacity, facts.length), (Some(3), Some(4)));
    }
}

#[test]
fn fixed_character_capacity_counts_each_insert_edge_across_storage_forms() {
    for (edges, capacity) in [
        (r#"$before "{""#, 1),
        (r#"$after "}""#, 1),
        (r#"$before "{", $after "}""#, 2),
    ] {
        let insert = format!(r#"[$in key, {edges}:["x"]]"#);
        let declarations = format!(
            "piece #String = {insert}\n\
                         fills #= (inner = (piece = piece))\n\
                         wrap #[{capacity} Char] = [:[$slot key]]\n"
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
                let diagnostic = assert_ast_diagnostic(
                    &failure,
                    "MOTH-SYNTAX-0016",
                    Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
                );
                let facts = diagnostic
                    .family_view::<InvalidCollectionTypeView>()
                    .unwrap();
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
    let declaration = "wrap #[3 I32] = [:[$slot key][$supplied key:[0]][$slot key]]\n";
    let fitting = format!("{declaration}items #= [wrap:[$in key:[1]]]\nresult = items\n");
    let (ast, _, _) = parse_single_file_ast(&fitting);
    assert_i32_items(
        &ast.const_values,
        folded_collection(&ast, &fitting),
        &[1, 0, 1],
    );

    for (application, reason, length) in [
        (
            "items #= [wrap:[$in key:[[1, 2]]]]\n",
            "initializer_exceeds_fixed_capacity",
            Some(5),
        ),
        (
            "run {-> [3 I32]:\n v = 1 + 2\n return [wrap:[$in key:[[v, v]]]]\n}\n",
            "initializer_exceeds_fixed_capacity",
            Some(5),
        ),
        (
            "run {v [I32] -> [3 I32]: return [wrap:[$in key:[v]]]}\n",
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
        "wrap #[2 Char] = [:[$slot key][$slot key]]\n",
        "part #String = [$in key:[\"abc\"]]\n",
        "items #[2 Char] = [wrap:[part]]\n",
    );
    let diagnostic = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &diagnostic,
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
    );
    let facts = diagnostic
        .family_view::<InvalidCollectionTypeView>()
        .unwrap();
    assert_eq!((facts.capacity, facts.length), (Some(2), Some(6)));
}

#[test]
fn fixed_insert_still_proves_its_own_payload() {
    let source = "hold #[1 I32] = [$in parent:[1][2]]\n";
    let diagnostic = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &diagnostic,
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
    );
    let facts = diagnostic
        .family_view::<InvalidCollectionTypeView>()
        .unwrap();
    assert_eq!((facts.capacity, facts.length), (Some(1), Some(2)));
}

#[test]
fn inferred_guard_bodies_share_the_output_without_using_the_routed_payload() {
    let source = "wrap #= [:[1][$supplied active:][$supplied active:[2]]]\nitems #= [wrap:[$in active:[3]]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[1, 2]);

    let source =
        "wrap #= [:[$supplied active:[2]]]\nitems #= [wrap:[$in active:[3]]]\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[2]);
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
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let facts = diagnostic
            .family_view::<InvalidCollectionTypeView>()
            .unwrap();
        assert_eq!((facts.capacity, facts.length), (Some(1), Some(2)));
    }
}

#[test]
fn fixed_ordered_construction_folds_bounded_ranges_and_const_spreads() {
    let source = "prefix #[I32] = [4, 5]\nitems #[5 I32] = [..prefix, loop 4 to & 0 by -2 |i|:[i]]\nresult = items\n";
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
fn fixed_char_construction_counts_each_routed_slot_emission() {
    let wrapper = "repeat #= [:[$slot]•[$slot]]\n";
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
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
    );
    let facts = diagnostic
        .family_view::<InvalidCollectionTypeView>()
        .unwrap();
    assert_eq!((facts.capacity, facts.length), (Some(2), Some(3)));
    assert_spread_span(ast_error_primary_span(diagnostic), &source, "[repeat:", 1);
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
            assert_spread_span(ast_error_primary_span(diagnostic), source, "@/", 2);
        }
    }
}

#[test]
fn fixed_wrappers_distinguish_absent_output_from_selected_empty_text() {
    let no_output = "buffer #[1 Char] = [$before [:XX]:[loop 0 to 0:X]]\nresult = buffer\n";
    let (ast, _, _) = parse_single_file_ast(no_output);
    assert!(folded_collection(&ast, no_output).is_empty());

    for (source, application, capacity, width) in [
        (
            "buffer [1 Char] = [$before [:XX]:[\"\"]]\n",
            "[$before",
            1,
            2,
        ),
        (
            "wrap #String = [:[$slot = \"abc\"]]\nbuffer [1 Char] = [wrap:]\n",
            "[wrap:",
            1,
            3,
        ),
        (
            "repeat #String = [:[$slot][$slot]]\nrender {c Char -> [1 Char]:\n    return [repeat:[c]]\n}\n",
            "[repeat:",
            1,
            2,
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let facts = diagnostic
            .family_view::<InvalidCollectionTypeView>()
            .unwrap();
        assert_eq!(
            (facts.capacity, facts.length),
            (Some(capacity), Some(width))
        );
        assert_spread_span(ast_error_primary_span(diagnostic), source, application, 1);
    }
}

#[test]
fn fixed_capacity_checks_sums_and_independent_structural_rows() {
    let term = "[loop 0 to 2147483647:[loop 0 to 2147483647:[1]]]";
    let sum = format!("values [4 I32] = [:{}]\n", term.repeat(5));
    let nested = "render {prefix [3 I32] -> [1 [3 I32]]:\n    return [:[..prefix:[9]]]\n}\n";
    for (source, capacity, length) in [(&*sum, 4, None), (nested, 3, Some(4))] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let facts = diagnostic
            .family_view::<InvalidCollectionTypeView>()
            .unwrap();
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
            "rep #= [:[$slot]|[$slot]]\nmake {{c Char, flag Bool -> [2 Char]: return {body}}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let facts = diagnostic
            .family_view::<InvalidCollectionTypeView>()
            .unwrap();
        assert_eq!((facts.capacity, facts.length), (Some(2), Some(upper_bound)));
        assert_spread_span(ast_error_primary_span(diagnostic), &source, body, 1);
    }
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
        assert_spread_span(ast_error_primary_span(diagnostic), bad, ":]", 1);
        let facts = diagnostic
            .family_view::<InvalidTemplateStructureView>()
            .unwrap();
        assert_eq!(
            facts.reason.to_reason(None, facts.limit),
            Some(InvalidTemplateStructureReason::RedundantEmptyBody { repair })
        );
        match result {
            RepairedResult::Text => assert_spread_text_result(fixed, "Moth"),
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

#[test]
fn routed_forwarding_preserves_control_row_bound() {
    let declarations = concat!(
        "wrap #[2 [I32]] = [:[ :[$slot 1]][$slot 2]]\n",
        "row #[I32] = [3,4]\n",
        "relay #= [wrap:[$slot][loop 0 to 2 |i|:[row]]]\n",
    );
    for application in [
        "result #= [relay, 1:]\n",
        "call {a I32 -> [2 [I32]]: return [relay, a:]}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(&format!("{declarations}{application}"));
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let facts = diagnostic
            .family_view::<InvalidCollectionTypeView>()
            .unwrap();
        assert_eq!(facts.capacity, Some(2));
    }
}

#[test]
fn const_head_effects_begin_on_entry_even_without_emission() {
    for head in [
        "2147483647 + n, [:[8][$slot]]",
        "[:[8][$slot 1][$slot]], 2147483647 + n",
    ] {
        let source = format!(
            "run #{{n I32 -> [I32]: return [{head}, loop 0 to n:[if false:[n]]] }}\nitems #= run(1)\nresult = items\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert!(
            ast_first_error_rendered_message(&failure).contains("integer overflow"),
            "{head}"
        );
        let skipped = source
            .replace("run(1)", "run(0)")
            .replace("2147483647 + n", "2147483647 + (1 - n)");
        let (ast, _, _) = parse_single_file_ast(&skipped);
        assert!(folded_collection(&ast, &skipped).is_empty());
    }
}

#[test]
fn const_character_head_argument_runs_on_entry_not_emission() {
    let source = "run #{n I32 -> [32 Char]: return [[:A[$slot 1][$slot]], 2147483647 + n, loop 0 to 1:[if false:x]]}\nitems #= run(1)\nresult = items\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert!(ast_first_error_rendered_message(&failure).contains("integer overflow"));
    let skipped = source.replace("loop 0 to 1", "loop 0 to 0");
    let (ast, _, _) = parse_single_file_ast(&skipped);
    assert!(folded_collection(&ast, &skipped).is_empty());
}

#[test]
fn const_guard_only_insert_discards_the_loop_but_owning_guard_runs_it() {
    let source = "run #{n I32 -> [I32]: return [[:[6][$supplied ready:[7]]]:[$in ready:[loop 0 to (2147483647 + n):[n]]]]}\nitems #= run(1)\nresult = items\n";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_i32_items(&ast.const_values, folded_collection(&ast, source), &[6, 7]);
    let owning = "run #{n I32 -> [I32]: return [[:[6][$supplied:[7]]], loop 0 to n:[2147483647 + n]]}\nitems #= run(1)\n";
    let failure = parse_single_file_ast_diagnostic(owning);
    assert!(ast_first_error_rendered_message(&failure).contains("integer overflow"));
}

#[test]
fn typed_control_heads_check_the_complete_wrapped_bound() {
    for (declaration, application, capacity, length) in [
        (
            "identity #[I32] = [:[$slot]]\nrow #[I32] = [2]",
            "result #[1 [I32]] = [([identity:]):[row]]",
            1,
            2,
        ),
        (
            "frame #[3 Char] = [:<[$slot]>]",
            "result #= [frame, if true:ok]",
            3,
            4,
        ),
        (
            "frame #[3 Char] = [:<[$slot]>]",
            "result #= [frame, loop 0 to 2:x]",
            3,
            4,
        ),
        (
            "frame #[3 I32] = [:[$slot][$slot]]",
            "result #= [frame, loop 0 to 2:[1]]",
            3,
            4,
        ),
        (
            "frame #[1 I32] = [:[1][$slot][2]]",
            "empty #[I32] = []\nresult #= [frame, loop 0 to 1:[empty]]",
            1,
            2,
        ),
    ] {
        let source = format!("{declaration}\n{application}\n");
        let diagnostic = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &diagnostic,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let facts = diagnostic
            .family_view::<InvalidCollectionTypeView>()
            .unwrap();
        assert_eq!(
            (facts.capacity, facts.length),
            (Some(capacity), Some(length)),
            "{source}"
        );
    }
    let source = "frame #[8 Char] = [:<[$slot]>]\nwrap #String = [frame:[$slot]]\nmake {n I32 -> String: return [wrap, loop 0 to n:ok]}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0016",
        Some("invalid_collection_type.unproven_fixed_capacity"),
    );
}

#[test]
fn pending_inline_receiver_duplicate_spans_include_mixed_settled_states() {
    const INLINE_RECEIVER: &str = "[:[value][$slot]]";
    const GROUPED_RECEIVER: &str = "([:[value][$slot]])";
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        for annotation in ["", "[I32] "] {
            for (earlier, later) in [
                (INLINE_RECEIVER, INLINE_RECEIVER),
                ("frame", INLINE_RECEIVER),
                (INLINE_RECEIVER, "frame"),
                ("[[:[value][$slot]]:[:[value][$slot x]]]", "frame"),
                (GROUPED_RECEIVER, "frame"),
                ("frame", GROUPED_RECEIVER),
            ] {
                let source = format!(
                    "{methods}frame #[I32] = [:[$slot]]\nrun {{-> [I32]:\n    value ~= 1\n    output {annotation}= [{earlier}, {later}:]\n    return output\n}}\n"
                );
                let failure = parse_single_file_ast_diagnostic(&source);
                assert_eq!(ast_error_count(&failure), 1, "{source}");
                let diagnostic = assert_ast_diagnostic(
                    &failure,
                    "MOTH-SYNTAX-0022",
                    Some("invalid_template_structure.second_head_receiver"),
                );
                assert_spread_span(
                    ast_error_primary_span(diagnostic),
                    &source,
                    &format!("{later}:]"),
                    later.len(),
                );
                let labels = ast_error_label_spans(diagnostic);
                assert_eq!(labels.len(), 1, "{source}");
                assert_spread_span(labels[0], &source, &format!("{earlier},"), earlier.len());
            }
        }
    }
}

#[test]
fn pending_inline_receiver_slot_diagnostics_keep_typed_reasons_and_sites() {
    for methods in [
        "",
        "Record = |value I32|\nnumber #{this Record -> I32: return this.value}\n",
    ] {
        for annotation in ["", "[I32] "] {
            for (head, code, reason, primary, primary_length, label, message) in [
                (
                    "= [[:[value][$slot]], ..[9]:]",
                    "MOTH-SYNTAX-0022",
                    "invalid_template_structure.spread_in_slot_argument",
                    "..[9]",
                    "..".len(),
                    None,
                    None,
                ),
                (
                    "= [[:[value][$slot]]:[\"x\"]]",
                    "MOTH-RULE-0052",
                    "invalid_template_slot.argument_type_mismatch",
                    "\"x\"",
                    "\"x\"".len(),
                    Some(("[$slot]", 1)),
                    Some("Expected `[I32]`, found `String`"),
                ),
            ] {
                let source = format!(
                    "{methods}run {{-> [I32]:\n    value ~= 1\n    output {annotation}{head}\n    return output\n}}\n"
                );
                let failure = parse_single_file_ast_diagnostic(&source);
                assert_eq!(ast_error_count(&failure), 1, "{source}");
                let diagnostic = assert_ast_diagnostic(&failure, code, Some(reason));
                assert_spread_span(
                    ast_error_primary_span(diagnostic),
                    &source,
                    primary,
                    primary_length,
                );
                let labels = ast_error_label_spans(diagnostic);
                match label {
                    Some((marker, length)) => {
                        assert_eq!(labels.len(), 1, "{source}");
                        assert_spread_span(labels[0], &source, marker, length);
                    }
                    None => assert!(labels.is_empty(), "{source}"),
                }
                if let Some(message) = message {
                    let rendered = ast_first_error_rendered_message(&failure);
                    assert!(rendered.contains(message), "{rendered}");
                }
            }
        }
    }
}

fn assert_spread_span(span: Option<SourceSpan>, source: &str, marker: &str, length: usize) {
    let range = span
        .expect("authored diagnostic span")
        .local()
        .inline_range()
        .expect("short span");
    let start = source.find(marker).expect("fixture marker");
    assert_eq!(
        (range.start() as usize, range.end() as usize),
        (start, start + length),
        "{source}"
    );
}

fn assert_spread_text_result(source: &str, expected: &str) {
    let (ast, _, strings) = parse_single_file_ast(source);
    let ConstValuePayload::String(ConstStringValue::Text(text)) = folded_result(&ast) else {
        panic!("expected a folded String for {source}");
    };
    assert_eq!(strings.resolve(*text), expected);
}
