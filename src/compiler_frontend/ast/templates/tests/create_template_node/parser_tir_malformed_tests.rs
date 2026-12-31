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
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateDirectiveCode, InvalidTemplateDirectiveView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    UnexpectedTokenShape, UnexpectedTokenView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::{
    CompactDiagnosticBagForTest, compact_bag_for_test, encode_draft_span_covers_for_test,
};
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, assert_ast_diagnostic, ast_error_count, ast_error_label_spans,
    ast_error_primary_span, ast_first_error_rendered_message, parse_single_file_ast,
    parse_single_file_ast_diagnostic,
};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use std::sync::Arc;

#[test]
fn head_router_rejects_arguments_in_the_authored_lane() {
    let declarations = concat!(
        "img #= [:<img src=\"[from 1]\" alt=\"[from]\">]\n",
        "inner #= [:<p>[from]</p>]\n",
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
    let source = "typed_slots #[I32] = [:[0][from 1]]\nresult = [typed_slots, \"wrong\":]\n";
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
    let declaration = "wrap #[I32] = [:[if from ready:[7]]]\n";
    let receiver = LayoutSite::nth("[", 2);
    let inline = &[receiver][..];
    let stored = &[receiver, LayoutSite::nth("stored", 1)][..];
    // A projected body child is applied at its opening `[`, a head operand at its full path.
    let projected_body = &[receiver, LayoutSite::nth("[", 8)][..];
    let projected_head = &[receiver, LayoutSite::first("stored.fill")][..];
    for (application, labels, primary) in [
        ("result #= [wrap:[in ready:[true]]]\n", inline, None),
        (
            "result #= [wrap:[in ready:[loop 0 to 0:[true]]]]\n",
            inline,
            None,
        ),
        (
            "run {bad Bool -> [I32]: return [wrap:[in ready:[loop 0 to 1:[bad]]]]}\n",
            inline,
            None,
        ),
        (
            "result #= [wrap:[in ready:[[true]]]]\n",
            inline,
            Some(LayoutSite::first("true")),
        ),
        (
            "stored #= [in ready:[if false:[true]]]\nresult #= [wrap:[stored]]\n",
            stored,
            None,
        ),
        (
            "run {bad Bool -> [I32]: return [wrap, [in ready:[bad]]:]}\n",
            inline,
            None,
        ),
        (
            "stored #= (fill = [in ready:[true]])\nrun {-> [I32]: return [wrap:[stored.fill]]}\n",
            projected_body,
            None,
        ),
        ("result #= [wrap:[in ready:wrong]]\n", inline, None),
        (
            "stored #= [in ready:wrong]\nresult #= [wrap:[stored]]\n",
            stored,
            None,
        ),
        (
            "stored #= (fill = [in ready:wrong])\nresult #= [wrap, stored.fill:]\n",
            projected_head,
            None,
        ),
        (
            "stored #= [in ready:[$html, if from live:X]]\nresult #= [wrap:[stored]]\n",
            stored,
            None,
        ),
        (
            "stored #= (fill = [in ready:[$raw, if from live:X]])\nresult #= [wrap, stored.fill:]\n",
            projected_head,
            None,
        ),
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
            labels
                .iter()
                .map(|site| Some(site.span_in(&source)))
                .collect::<Vec<_>>(),
            "{application}"
        );
        if let Some(primary) = primary {
            assert_eq!(
                ast_error_primary_span(diagnostic),
                Some(primary.span_in(&source))
            );
        }
    }
}

#[test]
fn named_fill_preserves_an_inner_call_argument_mismatch() {
    let source = concat!(
        "takes {items [String] -> I32: return items.length()}\n",
        "wrap #[I32] = [:[if from key:[7]]]\n",
        "result = [wrap:[in key:[takes([\"x\", true])]]]\n",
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
    let declarations = "wrap #[I32] = [:[if from key:[7]]]\nmissing #I32? = none\n";
    for control in [
        "if true",
        "if false",
        "loop 0 to 0",
        "if missing is |present|",
    ] {
        let fill = format!("[in key:[{control}:[in nonexistent:[8]]]]");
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
            "wrap #[I64] = [:[if from parent:[7]][from child]]\n\
             run {{n I32 -> [I64]: return [wrap:[in parent:[{control}:[in child:[cast n]]]]]}}\n"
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
        let definition = format!("wrap #{result_type} = [:[if from key:[7]]]\n");
        for control in ["if false", "loop 0 to 0 |i|"] {
            let fill = format!("[in key:[{control}:[([:{body}[in missing:[8]]])]]]");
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
                "wrap #{result_type} = [:[if from key:[7]][from child]]\n\
                 probe {{-> {result_type}:\n\
                 n = 0\n\
                 return [wrap:[in key:[{control}:[([:{body}[in child:[8]]])]]]]\n\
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
            "wrap #[I32] = [:[from valid]]\nresult #= [wrap:[in missing:[1]]]\n",
            "MOTH-RULE-0052",
            "invalid_template_slot.insert_targets_unknown_named_slot",
        ),
        (
            "wrap #[I32] = [:[from child]]\nresult #= [wrap:[in missing:[in child:[8]]]]\n",
            "MOTH-RULE-0052",
            "invalid_template_slot.insert_targets_unknown_named_slot",
        ),
        (
            "wrap #[I32] = [:[if from key:[7]]]\nfill #= [in key:[in missing:[8]]]\nresult #= [wrap, fill:]\n",
            "MOTH-RULE-0052",
            "invalid_template_slot.insert_targets_unknown_named_slot",
        ),
        (
            "outer #[I32] = [:[from outer_key][from]]\ninner #[I32] = [:[from inner_key]]\nresult #= [outer:[inner:[in outer_key:[1]]]]\n",
            "MOTH-RULE-0052",
            "invalid_template_slot.insert_targets_unknown_named_slot",
        ),
        (
            "result #[I32] = [if from remaining:[1]]\n",
            "MOTH-SYNTAX-0021",
            "invalid_template_directive.wrong_context",
        ),
        (
            "run {-> [I32]: return [in key:[1]]}\n",
            "MOTH-SYNTAX-0022",
            "invalid_template_structure.helper_outside_wrapper_slot",
        ),
        (
            "stored #= (part = [in a:[1]], other = 2)\nitems #= [:[stored]]\n",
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
    let definition = "wrap #[I32] = [:[from = [7]]]\n";
    for (application, expected) in [
        ("result #[Bool] = [wrap:]\n", "[Bool]"),
        ("make {v I32 -> [String]: return [wrap, v:]}\n", "[String]"),
        ("result #String = [wrap:]\n", "String"),
    ] {
        let source = format!("{definition}{application}");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0052",
            Some("invalid_template_slot.receiver_output_mismatch"),
        );
        let message = ast_first_error_rendered_message(&failure);
        assert!(
            message.contains(&format!("Expected `{expected}`, found `[I32]`.")),
            "{message}"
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
    let definition = "wrap #[I32] = [:[from 1][from 2]]\n";
    for application in [
        "result #= [wrap, 1:[loop 0 to 2 |i|:[true]]]\n",
        "make {n I32 -> [I32]: return [wrap, 1:[loop 0 to n |i|:[true]]]}\n",
        "result #= [wrap, 1, if false:[true]]\n",
        "result #= [wrap, 1, loop 0 to 0:[true]]\n",
        "make {n I32 -> [I32]: return [wrap, 1, loop 0 to n:[true]]}\n",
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
    let definition = "wrap #[I32] = [:[from 1]]\n";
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
    let definition = "wrap #[I32] = [:[from 1][from 2]]\n";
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
fn slot_argument_collection_reports_the_slot_and_spread_repair() {
    let source = concat!(
        "img #= [:<img src=\"[from 1]\" alt=\"[from]\">]\n",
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
fn slots_are_not_output_evidence() {
    for source in ["wrap #= [:[from]]\n", "wrap #= [:[from = [7]]]\n"] {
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
    let (diagnostic, _) = parse_template_diagnostic("[from: body]");

    assert_invalid_template_structure(&diagnostic, InvalidTemplateStructureReason::SlotInHead);
    assert_span_is_meaningful(&diagnostic);
}

/// Asserts the compact directive diagnostic, its stable code, and the exact
/// authored byte range its primary span covers.
fn assert_presence_guard_diagnostic(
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
fn presence_guard_rejects_a_quoted_key() {
    assert_presence_guard_diagnostic(
        "[:[if from \"title\": body]]",
        InvalidTemplateDirectiveCode::InvalidSuppliedTarget,
        "\"title\"",
    );
}

#[test]
fn presence_guard_rejects_a_zero_position() {
    assert_presence_guard_diagnostic(
        "[:[if from 0: body]]",
        InvalidTemplateDirectiveCode::InvalidSuppliedTarget,
        "0",
    );
}

#[test]
fn presence_guard_rejects_a_fractional_position() {
    assert_presence_guard_diagnostic(
        "[:[if from 1.5: body]]",
        InvalidTemplateDirectiveCode::InvalidSuppliedTarget,
        "1.5",
    );
}

#[test]
fn presence_guard_rejects_a_slot_default_assignment() {
    assert_presence_guard_diagnostic(
        "[:[if from title = \"x\": body]]",
        InvalidTemplateDirectiveCode::InvalidSuppliedDefault,
        "=",
    );
}

#[test]
fn presence_guard_rejects_a_missing_body() {
    assert_presence_guard_diagnostic(
        "[:[if from title]]",
        InvalidTemplateDirectiveCode::MissingSuppliedBody,
        "]",
    );
}

#[test]
fn presence_guard_rejects_the_parenthesised_form() {
    assert_presence_guard_diagnostic(
        "[:[if from(title): body]]",
        InvalidTemplateDirectiveCode::UnexpectedArguments,
        "(",
    );
}

#[test]
fn presence_guard_rejects_an_extra_operand() {
    assert_presence_guard_diagnostic(
        "[:[if from title \"x\": body]]",
        InvalidTemplateDirectiveCode::UnexpectedArguments,
        "\"x\"",
    );
}

/// Parses one template source and returns its first diagnostic draft before compaction.
fn template_source_diagnostic_draft(source: &str) -> DiagnosticDraft {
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
    match Template::new(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    ) {
        Err(TemplateError::Diagnostic(draft)) => draft,
        Err(error) => panic!("expected a template source diagnostic, got {error:?}"),
        Ok(_) => panic!("template source should fail to parse"),
    }
}

#[test]
fn presence_guard_span_covers_both_keywords_across_long_layout() {
    // More layout than an inline span can encode separates `if` from `from`, so the guard's
    // diagnostic span has to keep both endpoints until the source owner can encode them.
    let layout = " ".repeat(2048);
    for (source, code, reason_key) in [
        (
            format!("[:[from x = [if{layout}from title: hi]]]"),
            "MOTH-SYNTAX-0021",
            "invalid_template_directive.wrong_context",
        ),
        (
            format!("[in x, if{layout}from title: x]"),
            "MOTH-SYNTAX-0022",
            "invalid_template_structure.incompatible_head_item",
        ),
    ] {
        let mut draft = template_source_diagnostic_draft(&source);
        let mut span_builder = ExtendedSpanBuilder::new();
        encode_draft_span_covers_for_test(&mut draft, &mut span_builder);
        let primary_span = draft
            .primary_span()
            .expect("guard diagnostic should retain its primary span");
        let range = primary_span.resolve_with(span_builder.resolver_for(primary_span.source()));
        let if_start = source.find("if").expect("fixture guard");
        let from_end =
            if_start + source[if_start..].find("from").expect("fixture guard") + "from".len();
        assert_eq!(
            (range.start() as usize, range.end() as usize),
            (if_start, from_end),
            "{reason_key}"
        );
        let diagnostic = compact_bag_for_test(DiagnosticBag::from(draft), None);
        let view = diagnostic
            .first()
            .expect("guard diagnostic should compact to one record");
        assert_eq!(view.descriptor().code, code, "{reason_key}");
        assert_eq!(view.reason_key(), Some(reason_key), "{source}");
    }
}

#[test]
fn presence_guard_is_rejected_in_a_slot_default_expression() {
    let (start, end) = assert_presence_guard_diagnostic(
        "[:[from x = [if from title: hi]]]",
        InvalidTemplateDirectiveCode::WrongContext,
        "if from",
    );
    assert_eq!(
        (start, end),
        (13, 20),
        "slot-default placement should cover the `if from` keywords"
    );
}

#[test]
fn presence_guard_is_rejected_in_a_directive_operand_expression() {
    let source = "[:[$code [if from title: hi]: body]]";
    let (start, end) = assert_presence_guard_diagnostic(
        source,
        InvalidTemplateDirectiveCode::WrongContext,
        "if from",
    );
    let expected_start = source.find("if from").expect("fixture guard") as u32;
    assert_eq!(
        (start, end),
        (expected_start, expected_start + "if from".len() as u32),
        "directive-operand placement should cover the `if from` keywords"
    );
}

#[test]
fn ordinary_body_children_reject_top_level_separators_and_spread() {
    for (source, operator, start) in [
        ("[:[1, 2]]", ",", 4),
        ("[:[\"a\" -> 1]]", "->", 7),
        ("[:[..value]]", "..", 3),
        ("[:[1, \"k\" -> 2]]", ",", 4),
        ("[:[..x, \"k\" -> 2]]", "..", 3),
        ("[:[1 ..xs, \"k\" -> 2]]", "..", 5),
        ("[:[1 ..xs -> 2]]", "..", 5),
    ] {
        let (diagnostic, spans) = parse_template_diagnostic(source);
        assert_invalid_template_structure(
            &diagnostic,
            if operator == "->" {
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
            "[in title]",
            InvalidTemplateDirectiveCode::MissingDirectiveBody,
        ),
    ] {
        assert_presence_guard_diagnostic(source, reason, "]");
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
    for source in ["text = [:[]]\n", "text = [:[->]]\n"] {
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
        ("[in title]", "[in title:]", "[in title:]"),
        ("[if from title]", "[if from title:]", "[if from title:]"),
    ] {
        let source = |child| {
            if template.starts_with("[if from") {
                format!("card #String = [:[from title]{child}]\ntext = [card:[in title:]]\n")
            } else if template.starts_with("[in") {
                format!("card #String = [:[from title]]\ntext = [card:{child}]\n")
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
    for prefix in ["", "$runtime\n"] {
        let failure = parse_single_file_ast_diagnostic(&format!("{prefix}[:\n]\n"));
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.empty_body"),
        );
        let message = ast_first_error_rendered_message(&failure);
        assert!(message.contains("`[:[\"\"]]`"));
        if prefix == "$runtime\n" {
            assert!(message.contains("keeping any preceding `$runtime` directive"));
        }
        parse_single_file_ast(&format!("{prefix}[:[\"\"]]\n"));
    }
}

#[test]
fn empty_body_uses_immutable_binding_initializer_evidence() {
    let wrapper = "card #= [:<p>[from = \"default\"]</p>]\n";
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
    use crate::compiler_frontend::ast::templates::top_level_templates::ConstFragmentValue;

    let (ast, _, strings) = parse_single_file_ast(concat!(
        "card #= [:<p>[from = \"default\"]</p>]\n",
        "pattern #= (card = card)\n",
        "text #= [:[card:]]\n",
        "conditional #= [card, if true:]\n",
        "[:local=[text]|conditional=[conditional]|projected=[pattern.card:]]\n",
    ));
    let fragment = &ast.const_top_level_fragments[0];
    let ConstFragmentValue::Text(ConstStringValue::Text(value)) = fragment.value else {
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
        "card #= [:<p>[from = \"default\"]</p>]\n",
        "insert #= [in title:Draft]\n",
        "holder #= (wrapper = card, helper = insert)\n",
        "take {value String:}\n",
    );
    for (body, name, insert) in [
        ("wrong #= [card]", "card", false),
        ("wrong #[String] = [: [[card]]]", "card", false),
        ("wrong #[String] = [:[if false:[[card]]]]", "card", false),
        ("wrong #= [:[[card]]]", "card", false),
        ("wrong = [card -> 1]", "card", false),
        ("wrong #= [1 -> card]", "card", false),
        ("wrong = card\nreturn [..wrong]", "card", false),
        ("wrong = copy card", "card", false),
        ("take(card)", "card", false),
        ("text String = [:[card]]", "card", false),
        ("return card", "card", false),
        ("return holder.wrapper", "wrapper", false),
        ("return copy holder.wrapper", "wrapper", false),
        ("wrong = card.length()", "card", false),
        ("wrong = holder.helper.length()", "helper", true),
        ("wrong #= [insert]", "insert", true),
        ("wrong #= [1 -> holder.helper]", "helper", true),
        ("queue ~[String] = []\n~queue.push(card)", "card", false),
    ] {
        let source = format!("{declarations}run {{ -> String:\n{body}\nreturn \"\"\n}}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let reason = if insert {
            "invalid_template_structure.helper_outside_wrapper_slot"
        } else {
            "invalid_template_structure.open_head_wrapper_not_applied"
        };
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0022", Some(reason));
        let index = declarations.matches(name).count();
        let message = ast_first_error_rendered_message(&failure);
        let repair = if insert { "`[in name:" } else { "`[card:]`" };
        assert!(message.contains(repair), "{body}: {message}");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth(name, index).span_in(&source)),
            "{body}",
        );
    }
}

#[test]
fn whole_inserts_reject_the_exact_extra_or_unfinished_token() {
    let declarations = concat!(
        "rows #[I32] = [:[from r]]\n",
        "open #[I32] = [:[from]]\n",
        "stored #= [in r, 1]\n",
        "held #= (wrapper = open)\n",
        "T = {}\nBox of T = (v T)\nWrapper = (boxed Box of I32)\n",
        "read {this Box of T -> T: return this.v}\n",
        "retain_box {boxed Box of I32 -> Box of I32: return boxed}\n",
    );
    let directive = "MOTH-SYNTAX-0021";
    let structure = "MOTH-SYNTAX-0022";
    let alone = "invalid_template_directive.whole_insert_not_alone";
    let operand = "invalid_template_directive.missing_insert_operand";
    let escape = "invalid_template_structure.helper_outside_wrapper_slot";
    for (value, code, reason, token) in [
        ("[in r, ]", directive, operand, "]"),
        ("[rows, [in r, ]]", directive, operand, "]"),
        ("[rows, [in r, 7, 8]]", directive, alone, "8"),
        ("[rows, [7, in r, 8]]", directive, alone, "in"),
        (
            "[in r]",
            directive,
            "invalid_template_directive.missing_directive_body",
            "]",
        ),
        (
            "[in, 7]",
            directive,
            "invalid_template_directive.missing_argument",
            ",",
        ),
        (
            "[in r, 7 8]",
            directive,
            "invalid_template_directive.unexpected_arguments",
            "8",
        ),
        (
            "[in r, open]",
            structure,
            "invalid_template_structure.open_head_wrapper_not_applied",
            "open",
        ),
        ("[in r, stored]", structure, escape, "stored"),
        (
            "[in r, held]",
            structure,
            "invalid_template_structure.open_head_wrapper_not_applied",
            "held",
        ),
        (
            "[in r, Wrapper(Box(1)).boxed.read()]",
            structure,
            "invalid_template_structure.runtime_value_in_const_template_head",
            "Wrapper(Box(1)).boxed.read()",
        ),
    ] {
        let source = format!("{declarations}run {{:\nvalue #= {value}\n}}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, code, Some(reason));
        let start = source.find(value).expect("authored value")
            + value.find(token).expect("offending token");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth(token, source[..start].matches(token).count()).span_in(&source)),
            "{value}",
        );
    }

    // A wrong key outranks an operand that only a receiver could type.
    for value in [
        "[rows, [in q, none]]",
        "[rows, [in q, []]]",
        "[rows:[in q, []]]",
    ] {
        let source = format!("{declarations}run {{:\nvalue #= {value}\n}}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let unknown = "invalid_template_slot.insert_targets_unknown_named_slot";
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0052", Some(unknown));
        let insert = source.find("[in q").expect("authored insert");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth("[", source[..insert].matches('[').count()).span_in(&source)),
            "{value}",
        );
    }

    // A runtime binding can't hold an insert, whatever its operand's type.
    for operand in ["n", "1", "1 + 1", "retain_box(Box(1))", "[1, 2]"] {
        let source = format!("{declarations}run {{ n I32:\nvalue = [in r, {operand}]\n}}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, structure, Some(escape));
        let insert = source.rfind("[in r, ").expect("authored runtime insert");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth("in", source[..insert].matches("in").count()).span_in(&source)),
            "{operand}",
        );
    }
}

/// A runtime insert without a receiver reports what its colon form reports.
#[test]
fn whole_inserts_without_a_receiver_report_the_insert() {
    let declarations = "card #= [:<b>[from r]</b>]\n";
    let outside = (
        "MOTH-RULE-0052",
        "invalid_template_slot.insert_outside_parent_slot",
    );
    let unresolved = (
        "MOTH-SYNTAX-0022",
        "invalid_template_structure.runtime_control_flow_unresolved_insert",
    );
    for (value, (code, reason)) in [
        ("[[in r, 4]:a]", outside),
        ("[:a[in r, 4]]", outside),
        ("[:a[in r:[4]]]", outside),
        // The local's numeric type is still open here.
        ("[:a[in r, count + 1]]", outside),
        ("[card:[if flag:[in r, 1 + 1]]]", unresolved),
        ("[card:[if flag:[in r:[1 + 1]]]]", unresolved),
    ] {
        let source =
            format!("{declarations}run {{flag Bool -> String:\ncount = 3\nreturn {value}\n}}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(&failure, code, Some(reason));
    }
}

#[test]
fn an_annotation_types_a_stored_whole_insert() {
    for (annotation, operand, rejection) in [
        ("[U64]", "5", None),
        ("[U64]", "[5, 6]", None),
        ("[U64]", "[]", None),
        ("[I32?]", "none", None),
        ("[Box of I32]", "Box(1)", None),
        ("String", "5", None),
        // The operand counts its members, not its rendered width.
        ("[2 I32]", "3", None),
        ("[2 I32]", "[1, 2]", None),
        ("[2 String]", "\"abcdef\"", None),
        // An empty operand can be one empty member, as it is with a receiver.
        ("[[I32]]", "[]", None),
        ("[String]", "[]", None),
        ("[I32]", "\"x\"", Some(("MOTH-TYPE-0001", None))),
        (
            "String",
            "[1]",
            Some((
                "MOTH-SYNTAX-0022",
                Some("invalid_template_structure.unsupported_type_in_template_head"),
            )),
        ),
    ] {
        let source =
            format!("T = {{}}\nBox of T = (v T)\nstored #{annotation} = [in r, {operand}]\n");
        let Some((code, reason)) = rejection else {
            parse_single_file_ast(&source);
            continue;
        };
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, code, reason);
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth(operand, source.matches(operand).count() - 1).span_in(&source)),
            "{annotation} {operand}",
        );
    }
}

#[test]
fn open_template_rejection_precedes_default_and_const_return_type_checks() {
    for (source, token) in [
        ("card #= [:<p>[from]</p>]\nf {value I32 = card:}\n", "card"),
        (
            "card #= [:<p>[from]</p>]\nf #{ -> I32: return card }\n",
            "card",
        ),
        (
            "p #= [:<p>[from]</p>]\nf {name String -> String:\n    open = [p:[name][from next]]\n    return [open:[in next:Tail]]\n}\n",
            "[",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.open_head_wrapper_not_applied"),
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
    for payload in ["fixed", "[text]"] {
        for call in ["", "result = render(1, \"text\")\n"] {
            let source = format!(
                "T = {{}}\nrender {{value T, text String -> String:\n    return [in style:{payload}]\n}}\n{call}"
            );
            let failure = parse_single_file_ast_diagnostic(&source);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-SYNTAX-0022",
                Some("invalid_template_structure.helper_outside_wrapper_slot"),
            );
            // `String` contains `in` twice before the insert keyword.
            assert_eq!(
                ast_error_primary_span(diagnostic),
                Some(LayoutSite::nth("in", 2).span_in(&source))
            );
        }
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
    let failure = parse_single_file_ast_diagnostic(&format!("{declaration}$runtime\n[:[f():]]\n"));
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.redundant_empty_body"),
    );
    assert!(ast_first_error_rendered_message(&failure).contains("`[f()]`"));
    parse_single_file_ast(&format!("{declaration}$runtime\n[:[f()]]\n"));
}

#[test]
fn redundant_entry_body_repair_keeps_the_string_fragment() {
    for (declaration, marker) in [
        ("f #{ -> String: return \"x\" }\n", ""),
        ("f { -> String: return \"x\" }\n", "$runtime\n"),
    ] {
        let failure = parse_single_file_ast_diagnostic(&format!("{declaration}{marker}[f():]\n"));
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.redundant_empty_body"),
        );
        let message = ast_first_error_rendered_message(&failure);
        assert!(message.contains("`[:[f()]]`"));
        assert!(message.contains("Keep any preceding `$runtime` directive"));
        parse_single_file_ast(&format!("{declaration}{marker}[:[f()]]\n"));
    }
}

#[test]
fn entry_helper_placement_precedes_bodyless_directive_repair() {
    for (marker, head, advice) in [
        ("", "[if from title]", "inside the template body"),
        ("$runtime\n", "[if from title]", "inside the template body"),
        ("$runtime\n", "[in title]", "into a template body"),
        ("", "[in title]", "into a template body"),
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
        "card #String = [:[if from title:Shown][from title]]\n",
        "[card:[in title:Text]]\n",
        "$runtime\n[card:[in title:Text]]\n",
    ));
}

#[test]
fn entry_formatter_and_keyed_child_repairs_compile_in_their_receivers() {
    for (marker, repaired) in [("", "[:[\"\"]]"), ("$runtime\n", "$runtime\n[:[\"\"]]")] {
        let failure = parse_single_file_ast_diagnostic(&format!("{marker}[$md]\n"));
        assert!(ast_first_error_rendered_message(&failure).contains("`[:[\"\"]]`"));
        parse_single_file_ast(&format!("{repaired}\n"));
    }
    let failure = parse_single_file_ast_diagnostic("$runtime\n[:[\"a\" -> 1]]\n");
    let message = ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("Build the map outside the text body"),
        "{message}"
    );
    parse_single_file_ast(concat!(
        "items = [\"a\" -> 1]\n",
        "item = items.get(\"a\") catch {\nthen 0\n}\n",
        "$runtime\n[:[item]]\n",
    ));
}

#[test]
fn applied_fixed_character_children_keep_their_own_capacity() {
    parse_single_file_ast("exact #[5 Char] = [$escape_html:π[\"<\"]]\n");
    parse_single_file_ast("exact #[9 Char] = [$escape_html:π[$escape_html:<]]\n");
    parse_single_file_ast("exact #[4 Char] = [$escape_html:['<']]\n");
    parse_single_file_ast("render {c Char -> [7 Char]: return [$escape_html:[['x', c]]]}\n");
    parse_single_file_ast("source #[1 Char] = \"x\"\nexact #[1 Char] = [$escape_html:[source]]\n");
    parse_single_file_ast(
        "left #{ -> Char: return '<' }\nexact #[4 Char] = [$escape_html:[left()]]\n",
    );
    let frame = "frame #[3 Char] = [:[from]]\n";
    let forwarded = "mix #String = [:[from 1]/[frame:[from 2 = \"q\"]]/[from 3]]\n";
    let two_character_outer = "outer #[2 Char] = [:<[from tone]>]\n";
    let four_character_outer = "outer #[4 Char] = [:<[from tone]>]\n";
    for (source, capacity) in [
        ("out #[4 Char] = [$escape_html:π<]\n".to_owned(), 4),
        (
            "render {c Char -> [6 Char]: return [$escape_html:[['x', c]]]}\n".to_owned(),
            6,
        ),
        (
            "run {c Char -> [5 Char]: return [$escape_html:[c]]}\n".to_owned(),
            5,
        ),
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
            format!("{two_character_outer}val #String = [outer:[in tone:p]]\n"),
            2,
        ),
        (
            format!(
                "{four_character_outer}run {{text [3 Char] -> String: return [outer:[in tone:[text]]]}}\n"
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
        "frame #[3 I32] = [:[0][from][9]]\n",
        "relay #[[3 I32]] = [:[frame:[from]]]\n",
    );
    let decorated = "outer #[3 Char] = [:[from]<>]\n";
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
        "frame #[8 Char] = [:<[from]>]\n",
        "fill #String = [in named:[frame:[from tone = \"q\"]]]\n",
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

/// Builds a compact diagnostic for a lexer-rejected template source and keeps its span builder.
fn parse_lex_diagnostic(
    source: &str,
) -> (
    CompactDiagnosticBagForTest,
    StringTable,
    ExtendedSpanBuilder,
) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let style_directives = frontend_test_style_directives();
    let source_path = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let failure = match tokenize(
        source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    ) {
        Ok(_) => panic!("template source should fail lexical validation: {source}"),
        Err(TokenizeFailure::Diagnosed(draft)) => {
            compact_bag_for_test(DiagnosticBag::from(draft), None)
        }
        Err(TokenizeFailure::Infrastructure(error)) => {
            panic!("retired-directive fixture encountered infrastructure failure: {error:?}")
        }
    };
    (failure, string_table, span_builder)
}

#[test]
fn structural_slot_repairs_name_the_missing_operand_or_invalid_loop_key() {
    for (source, site, reason, repair) in [
        (
            "[in:x]",
            LayoutSite::nth(":", 1),
            "missing_argument",
            "bare slot name",
        ),
        (
            "[in]",
            LayoutSite::first("]"),
            "missing_argument",
            "bare slot name",
        ),
        (
            "[from =]",
            LayoutSite::first("]"),
            "missing_argument",
            "compile-time default after `=`",
        ),
        (
            "[from title =]",
            LayoutSite::first("]"),
            "missing_argument",
            "compile-time default after `=`",
        ),
        (
            "[loop from 0 [I32] |a|:[a]]",
            LayoutSite::first("0"),
            "invalid_slot_target",
            "loop from 1 [I32]",
        ),
        (
            "[loop from \"rows\" [I32] |a|:[a]]",
            LayoutSite::first("\"rows\""),
            "invalid_slot_target",
            "loop from 1 [I32]",
        ),
    ] {
        let source = format!("w #String = [:{source}]");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1, "{source}");
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0021",
            Some(&format!("invalid_template_directive.{reason}")),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(site.span_in(&source)),
            "{source}"
        );
        let message = ast_first_error_rendered_message(&failure);
        assert!(message.contains(repair), "{source}: {message}");
    }
}

#[test]
fn slot_loop_repair_prepares_values_in_an_ordinary_loop_before_routing() {
    let (ast, _, strings) = parse_single_file_ast(concat!(
        "Product = (price I32)\n",
        "cells #String = [loop from [String] |item|:<li>[item]</li>]\n",
        "price_cells {products [Product] -> String:\n",
        "    prices [String] = [loop products |product|:[:[product.price] GBP]]\n",
        "    return [cells:[prices]]\n",
        "}\n",
        "labels #[String] = [\"2 GBP\", \"3 GBP\"]\n",
        "[:[cells:[labels]][loop labels:!]]\n",
    ));
    use crate::compiler_frontend::ast::templates::top_level_templates::ConstFragmentValue;
    let ConstFragmentValue::Text(ConstStringValue::Text(value)) =
        ast.const_top_level_fragments[0].value
    else {
        panic!("expected the price list to fold to text");
    };
    assert_eq!(strings.resolve(value), "<li>2 GBP</li><li>3 GBP</li>!!");
}

#[test]
fn retired_child_decorator_directives_report_at_their_authored_span() {
    for (directive, expected_reason, message) in [
        (
            "$before",
            InvalidTemplateDirectiveCode::RetiredBeforeDirective,
            "Retired directive `$before`. Child decorators were removed.",
        ),
        (
            "$after",
            InvalidTemplateDirectiveCode::RetiredAfterDirective,
            "Retired directive `$after`. Child decorators were removed.",
        ),
        (
            "$fresh",
            InvalidTemplateDirectiveCode::RetiredFreshDirective,
            "Retired directive `$fresh`. Child decorators were removed",
        ),
    ] {
        let source = format!("[:[{directive} \"x\": body]]");
        let (diagnostic, string_table, span_builder) = parse_lex_diagnostic(&source);
        let view = diagnostic
            .first()
            .expect("retired directive diagnostic should compact to one record");
        assert_eq!(view.descriptor().code, "MOTH-SYNTAX-0021");
        let facts = view
            .family_view::<InvalidTemplateDirectiveView>()
            .expect("retired directive should retain typed directive facts");
        assert_eq!(facts.reason, expected_reason, "{source}");
        let SiteRef::Local(primary_span) = view.primary_site() else {
            panic!("retired directive should retain its authored local span");
        };
        let range =
            primary_span.resolve_with(span_builder.resolver_for(SourceId::COMPILATION_ROOT));
        assert_eq!(
            &source[range.start() as usize..range.end() as usize],
            directive
        );
        let rendered =
            terse::format_terse_diagnostic_view(view, DiagnosticRenderContext::new(&string_table));
        assert!(rendered.contains(message), "{source}: {rendered}");
        if directive != "$fresh" {
            assert_eq!(rendered.split('|').count(), 5);
            assert!(rendered.contains("`loop from`"), "{rendered}");
            assert!(!rendered.contains("/item/"), "{rendered}");
            let guidance =
                terminal::format_guidance_view(view, DiagnosticRenderContext::new(&string_table));
            assert!(guidance.iter().any(|line| line.contains("|item|")));
        }
    }
}

#[test]
fn guard_only_fixed_text_checks_the_operand_before_discarding_it() {
    let declaration = "frame #[8 Char] = [:[if from:yes]]\n";
    for source in [
        format!("{declaration}xs #[I32] = [1, 2]\n$runtime\n[:[frame:[xs]]]\n"),
        format!("{declaration}xs #[I32] = [1, 2]\n$runtime\n[:[frame, xs:]]\n"),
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
