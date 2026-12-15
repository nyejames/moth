//! Focused malformed-template tests for parser-to-TIR surfaces.
//!
//! WHAT: adds diagnostic parity coverage around body text, nested child
//! templates, slot/insert helpers, and suppressed child-template brackets
//! since the parser emits TIR nodes directly.
//!
//! WHY: body and head parsing record TIR nodes incrementally. If an
//! error is raised after some nodes have been recorded, the diagnostic reason
//! and source span must remain stable. These tests pin the
//! expected malformed-surface behavior without relying on internal TIR IDs.

use super::*;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::RedundantTemplateBodyRepair;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateDirectiveCode, InvalidTemplateDirectiveView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    UnexpectedTokenShape, UnexpectedTokenView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::CompactDiagnosticBagForTest;
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, assert_ast_diagnostic, ast_error_label_spans, ast_error_primary_span,
    ast_first_error_rendered_message, parse_single_file_ast, parse_single_file_ast_diagnostic,
};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use std::sync::Arc;

#[test]
fn head_router_rejects_arguments_in_the_authored_lane() {
    let declarations = concat!(
        "img #= [:<img src=\"[$slot 1]\" alt=\"[$slot]\">]\n",
        "inner #= [:<p>[$slot]</p>]\n",
        "logo #= \"logo.png\"\n",
        "base #= \"cdn/\"\n",
        "file #= \"logo.png\"\n",
    );
    for (head, reason, primary, first) in [
        (
            "[img, ..logo:Alt]",
            "spread_in_slot_argument",
            LayoutSite::first(".."),
            None,
        ),
        (
            "[img, inner:Alt]",
            "second_head_receiver",
            LayoutSite::nth("inner", 1),
            Some(LayoutSite::nth("img", 2)),
        ),
        (
            "[count: items]",
            "unsupported_type_in_template_head",
            LayoutSite::nth("count", 1),
            None,
        ),
        (
            "[1:[2][3]]",
            "unsupported_type_in_template_head",
            LayoutSite::nth("1", 1),
            None,
        ),
    ] {
        let source = format!("{declarations}run {{count I32 -> String: return {head} }}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some(&format!("invalid_template_structure.{reason}")),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(primary.span_in(&source)),
            "{head}"
        );
        if let Some(first) = first {
            assert_eq!(
                ast_error_label_spans(diagnostic),
                vec![Some(first.span_in(&source))],
                "{head}"
            );
        }
    }
}

#[test]
fn non_text_slot_diagnoses_incompatible_use_at_both_sites() {
    let source = "typed_slots #[I32] = [:[0][$slot 1]]\nresult = [typed_slots, \"wrong\":]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0052",
        Some("invalid_template_slot.argument_type_mismatch"),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::first("\"wrong\"").span_in(source))
    );
    assert_eq!(
        ast_error_label_spans(diagnostic),
        vec![Some(LayoutSite::nth("[", 3).span_in(source))]
    );
}

#[test]
fn ordered_guard_only_payloads_validate_against_the_named_declaration() {
    let declaration = "wrap #[I32] = [:[$supplied ready:[7]]]\n";
    for application in [
        "result #= [wrap:[$in ready:[true]]]\n",
        "result #= [wrap:[$in ready:[[true]]]]\n",
        "stored #= [$in ready:[if false:[true]]]\nresult #= [wrap:[stored]]\n",
        "run {bad Bool -> [I32]: return [wrap, [$in ready:[bad]]:]}\n",
        "stored #= (fill = [$in ready:[true]])\nrun {-> [I32]: return [wrap:[stored.fill]]}\n",
        "result #= [wrap:[$in ready:wrong]]\n",
        "stored #= [$in ready:wrong]\nresult #= [wrap:[stored]]\n",
        "stored #= (fill = [$in ready:wrong])\nresult #= [wrap, stored.fill:]\n",
        "stored #= [$in ready:[$supplied live, $html:X]]\nresult #= [wrap:[stored]]\n",
        "stored #= (fill = [$in ready:[$raw, $supplied live:X]])\nresult #= [wrap, stored.fill:]\n",
    ] {
        let source = format!("{declaration}{application}");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.argument_type_mismatch"),
        );
        assert_eq!(
            ast_error_label_spans(diagnostic),
            vec![Some(LayoutSite::nth("[", 2).span_in(&source))],
            "{application}"
        );
        if application.contains("[[true]]") {
            assert_eq!(
                ast_error_primary_span(diagnostic),
                Some(LayoutSite::first("true").span_in(&source)),
            );
        }
    }
}

#[test]
fn named_fill_preserves_an_inner_call_argument_mismatch() {
    let source = concat!(
        "takes {items [String] -> I32: return items.length()}\n",
        "wrap #[I32] = [:[$supplied key:[7]]]\n",
        "result = [wrap:[$in key:[takes([\"x\", true])]]]\n",
    );
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::first("true").span_in(source))
    );
    assert!(ast_error_label_spans(diagnostic).is_empty());
}

#[test]
fn guard_only_routing_validates_insert_placement_in_inactive_controls() {
    let declarations = "wrap #[I32] = [:[$supplied key:[7]]]\nmissing #I32? = none\n";
    for control in [
        "if true",
        "if false",
        "loop 0 to 0",
        "if missing is |present|",
    ] {
        let fill = format!("[$in key:[{control}:[$in nonexistent:[8]]]]");
        for application in [
            format!("result #= [wrap:{fill}]\n"),
            format!("result {{-> [I32]: return [wrap:{fill}]}}\n"),
            format!("stored #= (part = {fill})\nresult #= [wrap, stored.part:]\n"),
        ] {
            let failure = parse_single_file_ast_diagnostic(&format!("{declarations}{application}"));
            assert_ast_diagnostic(
                &failure,
                "MOTH-SYNTAX-0022",
                Some("invalid_template_structure.runtime_control_flow_unresolved_insert"),
            );
        }
    }
}

#[test]
fn a_control_cannot_lend_a_grandparent_target_to_a_contextual_cast() {
    for control in ["if true", "loop 0 to 1"] {
        let source = format!(
            "wrap #[I64] = [:[$supplied parent:[7]][$slot child]]\n\
             run {{n I32 -> [I64]: return [wrap:[$in parent:[{control}:[$in child:[cast n]]]]]}}\n"
        );
        assert_ast_diagnostic(
            &parse_single_file_ast_diagnostic(&source),
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.runtime_control_flow_unresolved_insert"),
        );
    }
}

#[test]
fn guard_only_routing_rejects_grouped_escaped_inserts() {
    for (result_type, body) in [("[I32]", "[4]"), ("String", "word")] {
        let definition = format!("wrap #{result_type} = [:[$supplied key:[7]]]\n");
        for control in ["if false", "loop 0 to 0 |i|"] {
            let fill = format!("[$in key:[{control}:[([:{body}[$in missing:[8]]])]]]");
            for (binding, application) in [
                (format!("saved #{result_type} = {fill}"), "wrap:[saved]"),
                (format!("saved #= (part = {fill})"), "wrap, saved.part:"),
            ] {
                let source =
                    format!("{definition}{binding}\nresult #{result_type} = [{application}]\n");
                assert_ast_diagnostic(
                    &parse_single_file_ast_diagnostic(&source),
                    "MOTH-SYNTAX-0022",
                    Some("invalid_template_structure.runtime_control_flow_unresolved_insert"),
                );
            }
        }
    }
}

#[test]
fn guard_only_routing_rejects_grouped_inserts_under_deferred_controls() {
    for (result_type, body) in [("[I32]", "[4]"), ("String", "word")] {
        for control in ["if n < 0", "loop 0 to n |i|"] {
            let source = format!(
                "wrap #{result_type} = [:[$supplied key:[7]][$slot child]]\n\
                 probe {{-> {result_type}:\n\
                 n = 0\n\
                 return [wrap:[$in key:[{control}:[([:{body}[$in child:[8]]])]]]]\n\
                 }}\n"
            );
            assert_ast_diagnostic(
                &parse_single_file_ast_diagnostic(&source),
                "MOTH-SYNTAX-0022",
                Some("invalid_template_structure.runtime_control_flow_unresolved_insert"),
            );
        }
    }
}

#[test]
fn ordered_named_helpers_keep_their_immediate_target_and_placement_rules() {
    for (source, code, reason) in [
        (
            "wrap #[I32] = [:[$slot valid]]\nresult #= [wrap:[$in missing:[1]]]\n",
            "MOTH-RULE-0052",
            "invalid_template_slot.insert_targets_unknown_named_slot",
        ),
        (
            "wrap #[I32] = [:[$slot child]]\nresult #= [wrap:[$in missing:[$in child:[8]]]]\n",
            "MOTH-RULE-0052",
            "invalid_template_slot.insert_targets_unknown_named_slot",
        ),
        (
            "wrap #[I32] = [:[$supplied key:[7]]]\nfill #= [$in key:[$in missing:[8]]]\nresult #= [wrap, fill:]\n",
            "MOTH-RULE-0052",
            "invalid_template_slot.insert_targets_unknown_named_slot",
        ),
        (
            "outer #[I32] = [:[$slot outer_key][$slot]]\ninner #[I32] = [:[$slot inner_key]]\nresult #= [outer:[inner:[$in outer_key:[1]]]]\n",
            "MOTH-RULE-0052",
            "invalid_template_slot.insert_targets_unknown_named_slot",
        ),
        (
            "result #[I32] = [$supplied remaining:[1]]\n",
            "MOTH-SYNTAX-0021",
            "invalid_template_directive.wrong_context",
        ),
        (
            "run {-> [I32]: return [$in key:[1]]}\n",
            "MOTH-SYNTAX-0022",
            "invalid_template_structure.helper_outside_wrapper_slot",
        ),
        (
            "stored #= (part = [$in a:[1]], other = 2)\nitems #= [:[stored]]\n",
            "MOTH-SYNTAX-0022",
            "invalid_template_structure.helper_outside_wrapper_slot",
        ),
    ] {
        assert_ast_diagnostic(
            &parse_single_file_ast_diagnostic(source),
            code,
            Some(reason),
        );
    }
}

#[test]
fn typed_receiver_compatibility_precedes_slot_composition() {
    let definition = "wrap #[I32] = [:[$slot = [7]]]\n";
    for application in [
        "result #[Bool] = [wrap:]\n",
        "make {v I32 -> [String]: return [wrap, v:]}\n",
    ] {
        let source = format!("{definition}{application}");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.receiver_output_mismatch"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth("wrap", 1).span_in(&source))
        );
        assert_eq!(
            ast_error_label_spans(diagnostic),
            vec![Some(LayoutSite::nth("[", 1).span_in(&source))]
        );
    }
}

#[test]
fn routed_loop_mismatch_identifies_its_selected_slot() {
    let definition = "wrap #[I32] = [:[$slot 1][$slot 2]]\n";
    for application in [
        "result #= [wrap, 1:[loop 0 to 2 |i|:[true]]]\n",
        "make {n I32 -> [I32]: return [wrap, 1:[loop 0 to n |i|:[true]]]}\n",
    ] {
        let source = format!("{definition}{application}");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.argument_type_mismatch"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first("true").span_in(&source))
        );
        assert_eq!(
            ast_error_label_spans(diagnostic),
            vec![Some(LayoutSite::nth("[", 3).span_in(&source))]
        );
    }
}

#[test]
fn routed_control_preserves_selector_type_errors() {
    let definition = "wrap #[I32] = [:[$slot 1]]\n";
    for application in [
        "result #= [wrap:[if 42:[7]]]\n",
        "make {-> [I32]: return [wrap:[if 42:[7]]]}\n",
    ] {
        let source = format!("{definition}{application}");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first("42").span_in(&source)),
        );
        assert!(ast_error_label_spans(diagnostic).is_empty());
    }
}

#[test]
fn raw_routed_body_mismatch_identifies_the_selected_slot() {
    let definition = "wrap #[I32] = [:[$slot 1][$slot 2]]\n";
    for body in [
        "raw",
        "[if flag:raw]",
        "[loop 0 to n:raw]",
        "[if maybe is |present|:raw]",
    ] {
        let source = format!(
            "{definition}make {{flag Bool, n I32, maybe I32? -> [I32]: return [wrap, 1:{body}]}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.argument_type_mismatch"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first("raw").span_in(&source)),
            "{body}"
        );
        assert_eq!(
            ast_error_label_spans(diagnostic),
            vec![Some(LayoutSite::nth("[", 3).span_in(&source))],
            "{body}"
        );
    }
}

#[test]
fn text_receiver_forwarding_a_typed_slot_is_rejected_in_control_heads() {
    let definition = "frame #[8 Char] = [:<[$slot]>]\nwrap #String = [frame:[$slot]]\n";
    for application in [
        "result #= [wrap, if true:ok]\n",
        "make {n I32 -> String: return [wrap, loop 0 to n:ok]}\n",
    ] {
        let source = format!("{definition}{application}");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.ordered_construction"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth("wrap", 1).span_in(&source)),
        );
    }
}

#[test]
fn ordered_receivers_cannot_apply_in_control_heads() {
    let definition = "wrap #[I32] = [:[$slot]]\n";
    for application in [
        "result #= [wrap, if true:[1]]\n",
        "make {n I32 -> [I32]: return [wrap, loop 0 to n |i|:[i]]}\n",
    ] {
        let source = format!("{definition}{application}");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.ordered_construction"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth("wrap", 1).span_in(&source))
        );
    }
}

#[test]
fn slot_argument_collection_reports_the_slot_and_spread_repair() {
    let source = concat!(
        "img #= [:<img src=\"[$slot 1]\" alt=\"[$slot]\">]\n",
        "base #= \"cdn/\"\n",
        "file #= \"logo.png\"\n",
        "result = [img, [base, file]:Alt]\n",
    );
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0052",
        Some("invalid_template_slot.text_collection_argument_mismatch"),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::nth("[", 4).span_in(source))
    );
    assert_eq!(
        ast_error_label_spans(diagnostic),
        vec![Some(LayoutSite::nth("[", 1).span_in(source))]
    );
    assert!(ast_first_error_rendered_message(&failure).contains("[..base, ..file]"));
}

#[test]
fn slots_and_child_decorators_are_not_output_evidence() {
    for source in [
        "wrap #= [:[$slot]]\n",
        "wrap #= [:[$slot = [7]]]\n",
        "wrap #= [$before \"x\", $after \"y\":[$slot]]\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.ordered_construction"),
        );
        assert!(ast_first_error_rendered_message(&failure).contains("#String"));
    }
}

/// Parses one template source that must fail and keeps the span builder that owns its
/// authored spans.
fn parse_template_diagnostic(source: &str) -> (CompactDiagnosticBagForTest, ExtendedSpanBuilder) {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut path_fork = PathInternerFork::empty();
    let file_tokens =
        template_tokens_from_source(source, &mut string_table, &mut span_builder, &mut path_fork);
    let source_path = file_tokens.source_path;
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("template opener position must remain in the canonical range");
    let context = new_constant_context(source_path, &path_fork);

    let diagnostic = expect_template_diagnostic(
        Template::new(
            &mut token_stream,
            source_path,
            &context,
            &mut expression_builder,
            &mut const_values,
            vec![],
            &mut string_table,
            &mut path_fork,
        )
        .expect_err("template source should fail to parse"),
    );
    (diagnostic, span_builder)
}

fn parse_template_diagnostic_with_replaced_body_token(
    source: &str,
) -> (CompactDiagnosticBagForTest, ExtendedSpanBuilder) {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut path_fork = PathInternerFork::empty();
    let file_tokens =
        template_tokens_from_source(source, &mut string_table, &mut span_builder, &mut path_fork);
    // Normal template-body lexing emits text, newline, nested-template, and close tokens only.
    // Corrupt the canonical payload in place so the parser exercises its defensive
    // unexpected-token lane without materialising a separate token vector.
    let opener_index = file_tokens.opener_index;
    let source_path = file_tokens.source_path;
    let mut canonical_owner = file_tokens.canonical_owner();
    drop(file_tokens);
    let body_index = canonical_owner
        .shapes()
        .iter()
        .position(|shape| shape.tag() == TokenTag::STRING_SLICE_LITERAL)
        .expect("template source should contain a body token");
    Arc::get_mut(&mut canonical_owner)
        .expect("canonical owner should be uniquely mutable before cursor construction")
        .corrupt_payload_for_test(body_index, TokenTag::COMMA);
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(opener_index)
        .expect("template opener position must remain in the canonical range");
    let context = new_constant_context(source_path, &path_fork);

    let diagnostic = expect_template_diagnostic(
        Template::new(
            &mut token_stream,
            source_path,
            &context,
            &mut expression_builder,
            &mut const_values,
            vec![],
            &mut string_table,
            &mut path_fork,
        )
        .expect_err("template source should fail to parse"),
    );
    (diagnostic, span_builder)
}

/// Asserts that the diagnostic carries a meaningful source span rather
/// than the absent span used for synthetic errors.
fn assert_span_is_meaningful(diagnostic: &CompactDiagnosticBagForTest) {
    let site = diagnostic
        .first()
        .expect("template diagnostic should compact to one record")
        .primary_site();
    let SiteRef::Local(span) = site else {
        panic!("template diagnostic should retain a local source span, got {site:?}");
    };
    assert!(
        !is_default_error_span(Some(span)),
        "diagnostic should carry a meaningful source span, got {span:?}"
    );
}

#[test]
fn unexpected_template_body_token_retains_exact_primary_span() {
    let source = "[:π]";
    let (diagnostic, span_builder) = parse_template_diagnostic_with_replaced_body_token(source);

    let view = diagnostic
        .first()
        .expect("unexpected body token should compact to one record");
    let facts = view
        .family_view::<UnexpectedTokenView>()
        .expect("unexpected body token should retain typed token facts");
    assert!(matches!(facts.shape, UnexpectedTokenShape::Token(_)));
    let SiteRef::Local(primary_span) = view.primary_site() else {
        panic!("unexpected body token should retain a local source span");
    };
    assert_eq!(primary_span.source(), SourceId::COMPILATION_ROOT);
    let range = primary_span.resolve_with(span_builder.resolver_for(SourceId::COMPILATION_ROOT));
    assert_eq!(range.start(), 2);
    assert_eq!(range.end(), 4);
    assert_eq!(&source[range.start() as usize..range.end() as usize], "π");
    assert_eq!(view.durable_labels().count(), 0);
}

#[test]
fn slot_definition_with_body_is_rejected() {
    let (diagnostic, _) = parse_template_diagnostic("[$slot: body]");

    assert_invalid_template_structure(&diagnostic, InvalidTemplateStructureReason::SlotInHead);
    assert_span_is_meaningful(&diagnostic);
}

/// Asserts the compact directive diagnostic, its stable code, and the exact
/// authored byte range its primary span covers.
fn assert_supplied_directive_diagnostic(
    source: &str,
    expected_reason: InvalidTemplateDirectiveCode,
    expected_span_text: &str,
) -> (u32, u32) {
    let (diagnostic, span_builder) = parse_template_diagnostic(source);
    let view = diagnostic
        .first()
        .expect("supplied directive diagnostic should compact to one record");
    assert_eq!(view.descriptor().code, "MOTH-SYNTAX-0021");
    let facts = view
        .family_view::<InvalidTemplateDirectiveView>()
        .expect("supplied directive diagnostic should retain typed directive facts");
    assert_eq!(
        facts.reason, expected_reason,
        "unexpected supplied directive reason for {source}"
    );
    let SiteRef::Local(primary_span) = view.primary_site() else {
        panic!("supplied directive diagnostic should retain a local source span");
    };
    assert_eq!(primary_span.source(), SourceId::COMPILATION_ROOT);
    let range = primary_span.resolve_with(span_builder.resolver_for(SourceId::COMPILATION_ROOT));
    let expected_start = source
        .find(expected_span_text)
        .expect("expected diagnostic text should occur in the source");
    assert_eq!(
        range.start(),
        expected_start as u32,
        "supplied directive diagnostic should start at the offending source"
    );
    assert_eq!(
        range.end(),
        (expected_start + expected_span_text.len()) as u32,
        "supplied directive diagnostic should end after the offending source"
    );
    (range.start(), range.end())
}

#[test]
fn supplied_directive_rejects_a_quoted_key() {
    assert_supplied_directive_diagnostic(
        "[:[$supplied \"title\": body]]",
        InvalidTemplateDirectiveCode::InvalidSuppliedTarget,
        "\"title\"",
    );
}

#[test]
fn supplied_directive_rejects_a_zero_position() {
    assert_supplied_directive_diagnostic(
        "[:[$supplied 0: body]]",
        InvalidTemplateDirectiveCode::InvalidSuppliedTarget,
        "0",
    );
}

#[test]
fn supplied_directive_rejects_a_fractional_position() {
    assert_supplied_directive_diagnostic(
        "[:[$supplied 1.5: body]]",
        InvalidTemplateDirectiveCode::InvalidSuppliedTarget,
        "1.5",
    );
}

#[test]
fn supplied_directive_rejects_a_slot_default_assignment() {
    assert_supplied_directive_diagnostic(
        "[:[$supplied title = \"x\": body]]",
        InvalidTemplateDirectiveCode::InvalidSuppliedDefault,
        "=",
    );
}

#[test]
fn supplied_directive_rejects_a_missing_body() {
    assert_supplied_directive_diagnostic(
        "[:[$supplied title]]",
        InvalidTemplateDirectiveCode::MissingSuppliedBody,
        "]",
    );
}

#[test]
fn supplied_directive_rejects_the_parenthesised_form() {
    assert_supplied_directive_diagnostic(
        "[:[$supplied(title): body]]",
        InvalidTemplateDirectiveCode::UnexpectedArguments,
        "(",
    );
}

#[test]
fn supplied_directive_rejects_an_extra_operand() {
    assert_supplied_directive_diagnostic(
        "[:[$supplied title \"x\": body]]",
        InvalidTemplateDirectiveCode::UnexpectedArguments,
        "\"x\"",
    );
}

#[test]
fn supplied_directive_is_rejected_in_a_slot_default_expression() {
    let (start, end) = assert_supplied_directive_diagnostic(
        "[:[$slot x = [$supplied title: hi]]]",
        InvalidTemplateDirectiveCode::WrongContext,
        "$supplied",
    );
    assert_eq!(
        (start, end),
        (14, 23),
        "slot-default placement should point at the $supplied directive"
    );
}

#[test]
fn supplied_directive_is_rejected_in_a_child_decorator_value() {
    let (start, end) = assert_supplied_directive_diagnostic(
        "[:[$before [$supplied title: hi]: body]]",
        InvalidTemplateDirectiveCode::WrongContext,
        "$supplied",
    );
    assert_eq!(
        (start, end),
        (12, 21),
        "child-decorator placement should point at the $supplied directive"
    );
}

#[test]
fn ordinary_body_children_reject_top_level_separators_and_spread() {
    for (source, operator, start) in [
        ("[:[1, 2]]", ",", 4),
        ("[:[\"a\" = 1]]", "=", 7),
        ("[:[..value]]", "..", 3),
        ("[:[1, \"k\" = 2]]", ",", 4),
        ("[:[..x, \"k\" = 2]]", "..", 3),
        ("[:[1 ..xs, \"k\" = 2]]", "..", 5),
        ("[:[1 ..xs = 2]]", "..", 5),
    ] {
        let (diagnostic, spans) = parse_template_diagnostic(source);
        assert_invalid_template_structure(
            &diagnostic,
            if operator == "=" {
                InvalidTemplateStructureReason::BodyChildMapMustBeOutsideText
            } else {
                InvalidTemplateStructureReason::BodyChildMustBeExpression
            },
        );
        let SiteRef::Local(span) = diagnostic.first().unwrap().primary_site() else {
            panic!("expected authored operator span for {source}");
        };
        let range = span.resolve_with(spans.resolver_for(SourceId::COMPILATION_ROOT));
        assert_eq!(
            (range.start(), range.end()),
            (start, start + operator.len() as u32),
            "{source}"
        );
    }
}

#[test]
fn bodyless_formatters_and_helpers_point_at_the_closing_bracket() {
    for (source, reason) in [
        ("[$md]", InvalidTemplateDirectiveCode::MissingFormatterBody),
        (
            "[$html]",
            InvalidTemplateDirectiveCode::MissingFormatterBody,
        ),
        (
            "[$code \"moth\"]",
            InvalidTemplateDirectiveCode::MissingFormatterBody,
        ),
        (
            "[$in title]",
            InvalidTemplateDirectiveCode::MissingDirectiveBody,
        ),
        (
            "[$before \"x\"]",
            InvalidTemplateDirectiveCode::MissingDirectiveBody,
        ),
        (
            "[$after \"x\"]",
            InvalidTemplateDirectiveCode::MissingDirectiveBody,
        ),
    ] {
        assert_supplied_directive_diagnostic(source, reason, "]");
    }
}

#[test]
fn body_children_keep_their_type_until_text_validation() {
    let failure = parse_single_file_ast_diagnostic("text String = [:[[1]]]\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.unsupported_type_in_template_head"),
    );
    for source in ["text = [:[]]\n", "text = [:[=]]\n"] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(&failure, "MOTH-TYPE-0002", None);
    }
}

#[test]
fn empty_bodies_point_at_the_colon() {
    let empty_body = InvalidTemplateStructureReason::EmptyBody {
        entry_fragment: false,
    };
    for (source, reason) in [
        ("[:]", empty_body),
        ("[:\n]", empty_body),
        ("[:\n\n]", empty_body),
        ("[$html:\n]", empty_body),
        ("[$md:]", empty_body),
        ("[$code \"moth\":]", empty_body),
        ("[$css:]", empty_body),
        ("[$md:\n]", empty_body),
        (
            r#"["head", $before "x":]"#,
            InvalidTemplateStructureReason::RedundantEmptyBody {
                repair: RedundantTemplateBodyRepair::SupplyContent,
            },
        ),
        (
            r#"["head", $md:]"#,
            InvalidTemplateStructureReason::RedundantEmptyBody {
                repair: RedundantTemplateBodyRepair::SupplyContent,
            },
        ),
    ] {
        let (diagnostic, spans) = parse_template_diagnostic(source);
        assert_invalid_template_structure(&diagnostic, reason);
        let SiteRef::Local(span) = diagnostic.first().unwrap().primary_site() else {
            panic!("expected authored colon span for {source}");
        };
        let range = span.resolve_with(spans.resolver_for(SourceId::COMPILATION_ROOT));
        let colon = source.find(':').unwrap() as u32;
        assert_eq!((range.start(), range.end()), (colon, colon + 1), "{source}");
    }

    let failure = parse_single_file_ast_diagnostic("ref #= \"text\"\ntext = [ref:]\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.redundant_empty_body"),
    );
}

#[test]
fn bodyless_directives_offer_an_empty_value_or_explicit_colon() {
    for (template, advice, repaired) in [
        ("[$md]", "\"\"", "[\"\"]"),
        ("[$html]", "\"\"", "[\"\"]"),
        ("[$code \"moth\"]", "\"\"", "[\"\"]"),
        ("[$css]", "\"\"", "[\"\"]"),
        ("[$in title]", "[$in title:]", "[$in title:]"),
        (
            "[$supplied title]",
            "[$supplied title:]",
            "[$supplied title:]",
        ),
        ("[$before x]", "[$before x:]", "[$before x:]"),
        ("[$after x]", "[$after x:]", "[$after x:]"),
    ] {
        let source = |child| {
            if template.starts_with("[$supplied") {
                format!("card #String = [:[$slot title]{child}]\ntext = [card:[$in title:]]\n")
            } else if template.starts_with("[$in") {
                format!("card #String = [:[$slot title]]\ntext = [card:{child}]\n")
            } else {
                format!("x #= \"wrapper text\"\ntext String = [:{child}]\n")
            }
        };
        let failure = parse_single_file_ast_diagnostic(&source(template));
        assert!(
            ast_first_error_rendered_message(&failure).contains(advice),
            "{template}"
        );
        parse_single_file_ast(&source(repaired));
    }
}

#[test]
fn empty_body_repairs_render_valid_text_at_the_same_boundary() {
    for (template, advice, repaired, output) in [
        ("[:[1:]]", "[:[1]]", "[:[1]]", "1"),
        ("[:[1, 2:]]", "[:[1][2]]", "[:[1][2]]", "12"),
        (
            r#"[.."head", $md:]"#,
            "supply body content",
            r#"[.."head", $md:body]"#,
            "head<p>body</p>",
        ),
        (
            r#"[$md, $before "x"]"#,
            "supply body content",
            r#"[$md, $before "x":body]"#,
            "<p>body</p>",
        ),
        (
            r#"[.."head", $before "x"]"#,
            "supply body content",
            r#"[.."head", $before "x":body]"#,
            "headbody",
        ),
        (
            r#"[.."head", $after "x"]"#,
            "supply body content",
            r#"[.."head", $after "x":body]"#,
            "headbody",
        ),
    ] {
        let source = format!("text = {template}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let message = ast_first_error_rendered_message(&failure);
        assert!(message.contains(advice), "{template}: {message}");
        assert_eq!(folded_template_output(repaired), output);
    }
}

#[test]
fn empty_entry_body_repair_preserves_the_fragment_receiver() {
    for prefix in ["", "~"] {
        let failure = parse_single_file_ast_diagnostic(&format!("{prefix}[:\n]\n"));
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.empty_body"),
        );
        let message = ast_first_error_rendered_message(&failure);
        assert!(message.contains("`[:[\"\"]]`"));
        if prefix == "~" {
            assert!(message.contains("keeping any `~` prefix"));
        }
        parse_single_file_ast(&format!("{prefix}[:[\"\"]]\n"));
    }
}

#[test]
fn empty_body_uses_immutable_binding_initializer_evidence() {
    let wrapper = "card #= [:<p>[$slot = \"default\"]</p>]\n";
    parse_single_file_ast(&format!(
        "{wrapper}show {{ -> String:\n    alias #= card\n    return [alias:]\n}}\n"
    ));
    let failure = parse_single_file_ast_diagnostic(
        "show { -> String:\n    alias = \"completed text\"\n    return [..alias:]\n}\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.redundant_empty_body"),
    );
}

#[test]
fn settled_receiver_heads_keep_their_base_defaults() {
    use crate::compiler_frontend::ast::const_values::store::ConstStringValue;

    let (ast, _, strings) = parse_single_file_ast(concat!(
        "card #= [:<p>[$slot = \"default\"]</p>]\n",
        "pattern #= (card = card)\n",
        "text #= [:[card:]]\n",
        "conditional #= [card, if true:]\n",
        "[:local=[text]|conditional=[conditional]|projected=[pattern.card:]]\n",
    ));
    let fragment = &ast.const_top_level_fragments[0];
    let ConstStringValue::Text(value) = fragment.value else {
        panic!("expected plain folded text");
    };
    assert_eq!(
        strings.resolve(value),
        "local=<p>default</p>|conditional=<p>default</p>|projected=<p>default</p>"
    );
}

#[test]
fn structural_templates_cannot_escape_at_storage_positions() {
    let declarations = concat!(
        "card #= [:<p>[$slot = \"default\"]</p>]\n",
        "insert #= [$in title:Draft]\n",
        "holder #= (wrapper = card, helper = insert)\n",
        "take {value String:}\n",
    );
    for (body, name, insert) in [
        ("wrong #= [card]", "card", false),
        ("wrong #[String] = [: [[card]]]", "card", false),
        ("wrong #[String] = [:[if false:[[card]]]]", "card", false),
        ("wrong #= [:[[card]]]", "card", false),
        ("wrong = [card = 1]", "card", false),
        ("wrong #= [1 = card]", "card", false),
        ("wrong = card\nreturn [..wrong]", "card", false),
        ("wrong = copy card", "card", false),
        ("take(card)", "card", false),
        ("text String = [:[card]]", "card", false),
        ("text String = [$fresh, card]", "card", false),
        ("return card", "card", false),
        ("return holder.wrapper", "wrapper", false),
        ("return copy holder.wrapper", "wrapper", false),
        ("wrong = card.length()", "card", false),
        ("wrong = holder.helper.length()", "helper", true),
        ("wrong #= [insert]", "insert", true),
        ("wrong #= [1 = holder.helper]", "helper", true),
        ("queue ~[String] = []\n~queue.push(card)", "card", false),
    ] {
        let source = format!("{declarations}run {{ -> String:\n{body}\nreturn \"\"\n}}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let reason = if insert {
            "invalid_template_structure.helper_outside_wrapper_slot"
        } else {
            "invalid_template_structure.open_head_wrapper_requires_body"
        };
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0022", Some(reason));
        let index = declarations.matches(name).count();
        let message = ast_first_error_rendered_message(&failure);
        let repair = if insert { "`$in name:" } else { "`[card:]`" };
        assert!(message.contains(repair), "{body}: {message}");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth(name, index).span_in(&source)),
            "{body}",
        );
    }
}

#[test]
fn open_template_rejection_precedes_default_and_const_return_type_checks() {
    for (source, token) in [
        ("card #= [:<p>[$slot]</p>]\nf {value I32 = card:}\n", "card"),
        (
            "card #= [:<p>[$slot]</p>]\nf #{ -> I32: return card }\n",
            "card",
        ),
        (
            "p #= [:<p>[$slot]</p>]\nf {name String -> String:\n    open = [p:[name][$slot next]]\n    return [open:[$in next:Tail]]\n}\n",
            "[",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.open_head_wrapper_requires_body"),
        );
        let primary = if token == "card" {
            LayoutSite::nth("card", 1)
        } else {
            LayoutSite::nth("[", 2)
        };
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(primary.span_in(source))
        );
    }
}

#[test]
fn standalone_insert_is_rejected_in_dormant_and_instantiated_generics() {
    for call in ["", "result = render(1, \"text\")\n"] {
        let source = format!(
            "render type T {{value T, text String -> String:\n    return [$in style:[text]]\n}}\n{call}"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.helper_outside_wrapper_slot"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first("$in").span_in(&source))
        );
    }
}

#[test]
fn known_scalar_references_do_not_make_empty_body_structural() {
    for head in ["n + 1", "1 + n"] {
        let source = format!("f {{n I32 -> String: return [:[{head}:]]}}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.redundant_empty_body"),
        );
    }
    for source in [
        "f {value I32 -> String: return [:[value:]]}\n",
        "value ~I32 = 1\ntext = [:[value:]]\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.redundant_empty_body"),
        );
    }
}

#[test]
fn runtime_string_call_is_not_an_empty_body_receiver() {
    let declaration = "f { -> String: return \"x\" }\n";
    let failure = parse_single_file_ast_diagnostic(&format!("{declaration}~[:[f():]]\n"));
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.redundant_empty_body"),
    );
    assert!(ast_first_error_rendered_message(&failure).contains("`[f()]`"));
    parse_single_file_ast(&format!("{declaration}~[:[f()]]\n"));
}

#[test]
fn redundant_entry_body_repair_keeps_the_string_fragment() {
    for (declaration, marker) in [
        ("f #{ -> String: return \"x\" }\n", ""),
        ("f { -> String: return \"x\" }\n", "~"),
    ] {
        let failure = parse_single_file_ast_diagnostic(&format!("{declaration}{marker}[f():]\n"));
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.redundant_empty_body"),
        );
        let message = ast_first_error_rendered_message(&failure);
        assert!(message.contains("`[:[f()]]`"));
        assert!(message.contains("Keep any `~` prefix"));
        parse_single_file_ast(&format!("{declaration}{marker}[:[f()]]\n"));
    }
}

#[test]
fn entry_helper_placement_precedes_bodyless_directive_repair() {
    for (marker, head, advice) in [
        ("", "[$supplied title]", "inside the template body"),
        ("~", "[$supplied title]", "inside the template body"),
        ("~", "[$in title]", "into a template body"),
        ("", "[$in title]", "into a template body"),
    ] {
        let failure = parse_single_file_ast_diagnostic(&format!("{marker}{head}\n"));
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0021",
            Some("invalid_template_directive.wrong_context"),
        );
        assert!(ast_first_error_rendered_message(&failure).contains(advice));
    }
    parse_single_file_ast(concat!(
        "card #String = [:[$supplied title:Shown][$slot title]]\n",
        "[card:[$in title:Text]]\n",
        "~[card:[$in title:Text]]\n",
    ));
}

#[test]
fn entry_formatter_and_keyed_child_repairs_compile_in_their_receivers() {
    for (marker, repaired) in [("", "[:[\"\"]]"), ("~", "~[:[\"\"]]")] {
        let failure = parse_single_file_ast_diagnostic(&format!("{marker}[$md]\n"));
        assert!(ast_first_error_rendered_message(&failure).contains("`[:[\"\"]]`"));
        parse_single_file_ast(&format!("{repaired}\n"));
    }
    let failure = parse_single_file_ast_diagnostic("~[:[\"a\" = 1]]\n");
    let message = ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("Build the map outside the text body"),
        "{message}"
    );
    parse_single_file_ast(concat!(
        "items = [\"a\" = 1]\n",
        "item = items.get(\"a\") catch:\nthen 0\n;\n",
        "~[:[item]]\n",
    ));
}

#[test]
fn applied_fixed_character_children_keep_their_own_capacity() {
    let frame = "frame #[3 Char] = [:[$slot]]\n";
    let forwarded = "mix #String = [:[$slot 1]/[frame:[$slot 2 = \"q\"]]/[$slot 3]]\n";
    let decorator = "deco #[2 Char] = [:<[$slot tone]>]\n";
    let four_character_decorator = "deco #[4 Char] = [:<[$slot tone]>]\n";
    let before = "outer #String = [$before deco:[$slot]]\n";
    let nested_after = "outer #String = [:[ $after deco:[$slot]]]\n";
    for (source, capacity) in [
        (format!("{frame}mix #String = [:[frame:1234]]\n"), 3),
        (format!("{frame}out #[6 Char] = [:[frame:1234]]\n"), 3),
        (
            format!("{frame}run {{text [4 Char] -> String: return [:[frame:[text]]]}}\n"),
            3,
        ),
        (
            format!("{frame}{forwarded}out #String = [mix:[\"x\"][\"1234\"]]\n"),
            3,
        ),
        (
            format!(
                "{frame}{forwarded}run {{text [4 Char] -> String: return [mix:[\"x\"][text]]}}\n"
            ),
            3,
        ),
        (
            format!("{decorator}{before}val #String = [outer:[$in tone:p][:x]]\n"),
            2,
        ),
        (
            format!(
                "{four_character_decorator}{nested_after}run {{text [3 Char] -> String: return [outer:[$in tone:[text]][:hi]]}}\n"
            ),
            4,
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let message = ast_first_error_rendered_message(&failure);
        assert!(
            message.contains(&format!("exceeding fixed capacity {capacity}")),
            "{source}: {message}"
        );
    }
}

#[test]
fn fixed_ordered_relay_children_keep_their_own_capacity() {
    let wrappers = concat!(
        "frame #[3 I32] = [:[0][$slot][9]]\n",
        "relay #[[3 I32]] = [:[frame:[$slot]]]\n",
    );
    let decorated = "outer #[3 Char] = [$after \"<>\":[$slot]]\n";
    for source in [
        format!("{wrappers}ans #= [relay:[[1, 2]]]\n"),
        format!("{wrappers}make {{a I32, b I32 -> [[3 I32]]: return [relay:[[a, b]]]}}\n"),
        format!("{decorated}ans #= [outer:[\"xy\"]]\n"),
        format!("{decorated}make {{t [2 Char] -> [3 Char]: return [outer:[t]]}}\n"),
    ] {
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0016",
            Some("invalid_collection_type.initializer_exceeds_fixed_capacity"),
        );
        let message = ast_first_error_rendered_message(&failure);
        assert!(
            message.contains("upper bound of 4 elements, exceeding fixed capacity 3"),
            "{source}: {message}"
        );
    }
}

#[test]
fn escaped_typed_insert_reports_the_insert_diagnostic() {
    let helper = concat!(
        "frame #[8 Char] = [:<[$slot]>]\n",
        "fill #String = [$in named:[frame:[$slot tone = \"q\"]]]\n",
    );
    for suffix in [
        "wrapped = [fill]\n",
        "held #= (value = fill)\nwrapped = [held.value]\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(&format!("{helper}{suffix}"));
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.helper_outside_wrapper_slot"),
        );
    }
}

#[test]
fn guard_only_fixed_text_checks_the_operand_before_discarding_it() {
    let declaration = "frame #[8 Char] = [:[$supplied:yes]]\n";
    for source in [
        format!("{declaration}xs #[I32] = [1, 2]\n~[:[frame:[xs]]]\n"),
        format!("{declaration}xs #[I32] = [1, 2]\n~[:[frame, xs:]]\n"),
        format!("{declaration}run {{xs [I32] -> [8 Char]: return [frame:[xs]]}}\n"),
    ] {
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.argument_type_mismatch"),
        );
        assert!(ast_first_error_rendered_message(&failure).contains("[I32]"));
    }
}
