use super::*;
use crate::compiler_frontend::tests::parse_support::{
    assert_ast_diagnostic, parse_single_file_ast_diagnostic,
};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;

#[test]
fn entry_runtime_fragment_count_is_zero_with_no_templates() {
    let headers = parse_single_file_headers("x = 1\n");
    assert_eq!(
        headers.entry_runtime_fragment_count, 0,
        "no top-level templates should yield runtime fragment count of 0"
    );
}

#[test]
fn entry_runtime_fragment_count_is_zero_for_const_only_templates() {
    // A bare direct `[...]` is compile-time page metadata, not a runtime fragment.
    let headers = parse_single_file_headers("[3]\n");
    assert_eq!(
        headers.entry_runtime_fragment_count, 0,
        "const templates should not increment the runtime fragment count"
    );
    assert_eq!(headers.const_fragment_count, 1);
}

#[test]
fn entry_runtime_fragment_count_reflects_runtime_template_count() {
    // `$runtime` marks a runtime fragment; a bare direct `[...]` would be const metadata.
    let headers = parse_single_file_headers("$runtime\n[3]\n");
    assert_eq!(
        headers.entry_runtime_fragment_count, 1,
        "one runtime top-level template should yield runtime fragment count of 1"
    );
}

#[test]
fn retired_tilde_prefix_does_not_mark_runtime_fragments() {
    for source in ["~[1]\n", "~[:text]\n"] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0047",
            Some("invalid_receiver_call.mutable_marker_on_non_receiver_call"),
        );
    }
}

#[test]
fn entry_runtime_fragment_count_accumulates_across_multiple_runtime_templates() {
    let headers = parse_single_file_headers("$runtime\n[1]\n$runtime\n[2]\n$runtime\n[3]\n");
    assert_eq!(
        headers.entry_runtime_fragment_count, 3,
        "three runtime top-level templates should yield runtime fragment count of 3"
    );
}

#[test]
fn entry_runtime_fragment_count_ignores_assigned_templates() {
    let headers = parse_single_file_headers(
        "buffer ~= [:initial content]\n~buffer = [:updated content]\nvalues = [\n[:nested collection]\n]\ngrouped = (\n[:nested group]\n)\nif grouped\n    is values {\n    { local #= 1 }\n    [:this nested statement is not a page fragment]\n}\n[:direct const fragment]\n$runtime\n[:direct runtime fragment]\n",
    );

    assert_eq!(
        headers.entry_runtime_fragment_count, 1,
        "only the direct top-level runtime template should count as an entry runtime fragment"
    );
    assert_eq!(headers.const_fragment_count, 1);
    assert!(
        headers
            .headers
            .iter()
            .all(|header| !matches!(header.kind, HeaderKind::Constant { .. })),
        "the nested local constant belongs to the entry body"
    );
}

#[test]
fn range_loop_continuation_cannot_register_its_operand_as_a_header() {
    let (headers, strings) = parse_single_file_headers_with_table(
        "limit #= 5\n\
         loop 0 to\n\
             limit {}\n\
         loop 0 through\n\
             limit {}\n\
         loop 0 to 3 by\n\
             limit {}\n\
         next {:}\n",
    );
    assert_eq!(declared_header_names(&headers, &strings), ["limit", "next"]);
}

#[test]
fn entry_runtime_fragment_count_is_zero_when_parsed_as_non_entry_file() {
    // An ordinary source file with only declarations reports runtime fragment count 0.
    // WHY: only the start-bearing root contributes runtime fragments.
    let headers = expect_header_success(
        parse_single_file_headers_with_entry(
            "f {  -> I32:\n    1\n}\n",
            "src/lib.moth",
            "src/@entry.moth",
        ),
        "headers should parse",
    );
    assert_eq!(
        headers.entry_runtime_fragment_count, 0,
        "runtime_fragment_count must be 0 when the file is not the active root"
    );
}

#[test]
fn start_function_retains_segmented_source_runs_in_order_with_eof() {
    let source_text = "before = [\n\
                           (\n\
                               Status::Ready(1)\n\
                           ),\n\
                       ]\n\
                       answer #= 2\n\
                       after = [\n\
                           \"ready\" = Status::Ready(\n\
                               3\n\
                           ),\n\
                       ]\n\
                       measure {-> I32:\n\
                           return 42}\n\
                       icon = (\n\
                           @assets/icon.svg\n\
                       )\n\
                       Status = (: Ready = (value I32),)\n";
    let (headers, string_table) = parse_single_file_headers_with_table(source_text);
    assert_eq!(headers.headers.len(), 4);
    assert!(
        headers
            .headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Constant { .. })),
        "the constant after the collection must remain a declaration"
    );
    assert!(
        headers
            .headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Custom { ref members, .. } if !members.variants.is_empty())),
        "the choice after the grouped file expression must remain a declaration"
    );
    let start_header = start_function_header(&headers);
    assert!(
        start_header.tokens.is_empty(),
        "start syntax should be retained by its sequence handle, not a contiguous body range"
    );
    let sequence = start_header
        .token_sequence
        .expect("active start function should retain a source sequence");
    let source = headers
        .source_token_owners
        .get(&start_header.tokens.source())
        .expect("start sequence should retain its canonical source owner");
    let source = source.tokens_ref();
    let view = source
        .token_sequence(sequence)
        .expect("start sequence handle should resolve");
    let ranges = view.ranges().collect::<Vec<_>>();
    assert_eq!(
        ranges.len(),
        4,
        "the constant, callable and choice headers should split the start-body runs"
    );
    assert!(
        ranges
            .windows(2)
            .all(|pair| pair[0].end() < pair[1].start())
    );

    let mut body = header_body_tokens(&headers, start_header);
    let mut symbols = Vec::new();
    let mut contains_answer = false;
    let mut last_tag = None;
    let mut delimiter_tags = Vec::new();
    let mut path_count = 0;
    while let Some(token) = body.advance() {
        let tag = token.tag();
        last_tag = Some(tag);
        if matches!(
            tag,
            TokenTag::OPEN_PARENTHESIS
                | TokenTag::CLOSE_PARENTHESIS
                | TokenTag::TEMPLATE_HEAD
                | TokenTag::TEMPLATE_CLOSE
        ) {
            delimiter_tags.push(tag);
        }
        path_count += usize::from(tag == TokenTag::PATH);
        if tag == TokenTag::SYMBOL
            && let Some(symbol) = token.string_id()
        {
            let symbol = string_table.resolve(symbol);
            contains_answer |= symbol == "answer";
            symbols.push(symbol.to_owned());
        }
        if token.is_eof() {
            break;
        }
    }
    assert_eq!(
        symbols,
        [
            "before", "Status", "Ready", "after", "Status", "Ready", "icon"
        ]
    );
    assert_eq!(
        delimiter_tags,
        [
            TokenTag::TEMPLATE_HEAD,
            TokenTag::OPEN_PARENTHESIS,
            TokenTag::OPEN_PARENTHESIS,
            TokenTag::CLOSE_PARENTHESIS,
            TokenTag::CLOSE_PARENTHESIS,
            TokenTag::TEMPLATE_CLOSE,
            TokenTag::TEMPLATE_HEAD,
            TokenTag::OPEN_PARENTHESIS,
            TokenTag::CLOSE_PARENTHESIS,
            TokenTag::TEMPLATE_CLOSE,
            TokenTag::OPEN_PARENTHESIS,
            TokenTag::CLOSE_PARENTHESIS,
        ],
        "nested expression delimiters must remain intact in authored order"
    );
    assert_eq!(path_count, 1, "the file value must remain a runtime token");
    assert!(
        !contains_answer,
        "the constant declaration must not leak into the entry body"
    );
    assert_eq!(
        last_tag,
        Some(TokenTag::EOF),
        "segmented start syntax must retain the source EOF sentinel"
    );

    let duplicate_source = format!("{source_text}Status = (: Other,)\n");
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(
            &duplicate_source,
            "src/@entry.moth",
            "src/@entry.moth",
        ),
        "a real duplicate after the closed expressions must still be rejected",
    );
    let duplicate_span = source_span_for(&duplicate_source, "Status", 3);
    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::DuplicateDeclarationView>()
            .is_some()
            && diagnostic_primary_span(diagnostic) == Some(duplicate_span)
    }));
}

#[test]
fn runtime_directive_attaches_across_comments_but_not_blank_lines() {
    let headers = parse_single_file_headers("$runtime\n-- selected\n[3]\n");
    assert_eq!(headers.entry_runtime_fragment_count, 1);
    assert_eq!(headers.const_fragment_count, 0);
    let headers = parse_single_file_headers("$todo \"note\"\n$runtime\n[3]\n");
    assert_eq!(headers.entry_runtime_fragment_count, 1);
    assert_eq!(headers.const_fragment_count, 0);
    for source in [
        "$runtime [3]\n",
        "$runtime\n\n[3]\n",
        "$runtime $runtime\n[3]\n",
        "$runtime\nvalue = [3]\n",
    ] {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
            "invalid runtime attachment",
        );
        assert!(
            errors
                .diagnostics
                .views()
                .any(|diagnostic| diagnostic.descriptor().code == "MOTH-SYNTAX-0021")
        );
    }
}

/// Code after a root fragment on the same line is rejected at its first token.
///
/// WHAT: covers static, runtime and mixed fragment pairs, and a binding or call after a fragment.
///       Each row names the follower's first token and its occurrence in the source.
/// WHY: header capture consumes only the fragment. Every follower used to reach the start body on
///      its own, where a binding or a runtime fragment after a static one was accepted.
#[test]
fn code_after_a_root_fragment_on_its_line_is_rejected() {
    for (source, follower, occurrence) in [
        ("[1] [2]\n", "[", 1),
        ("$runtime\n[1] $runtime\n[2]\n", "$runtime", 1),
        ("[1] $runtime\n[2]\n", "$runtime", 0),
        ("$runtime\n[1] [2]\n", "[", 1),
        ("[1] value = 1\n", "value", 0),
        ("$runtime\n[1] io.line(\"after\")\n", "io", 0),
    ] {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
            "code after a root fragment on the same line must be rejected",
        );
        let diagnostic = errors
            .diagnostics
            .views()
            .next()
            .expect("the header walk reports one diagnostic");
        let facts = diagnostic
            .family_view::<choices_control_flow::InvalidStatementPositionView>()
            .unwrap_or_else(|| panic!("{source:?} should report an invalid statement position"));
        assert_eq!(
            facts.reason,
            crate::compiler_frontend::compiler_messages::InvalidStatementPositionReason::ContentAfterRootFragment
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, follower, occurrence)),
            "{source:?} should point at the follower {follower:?}"
        );
    }
}

/// Line endings of every shape, comments, trailing space and the file end all close a fragment.
#[test]
fn root_fragment_line_end_accepts_every_line_ending() {
    for (source, const_fragments, runtime_fragments) in [
        (
            "[:[1]] -- static\n$runtime\n[:[2]]   \n$runtime\n[:[3]] -- runtime\n",
            1,
            2,
        ),
        ("[:[1]]\r\n$runtime\n[:[2]]\r\n", 1, 1),
        ("[1]\r$runtime\n[2]\r", 1, 1),
        ("[:one\n]\n$runtime\n[:[2]]", 1, 1),
        ("$runtime\n[1]", 0, 1),
    ] {
        let headers = parse_single_file_headers(source);
        assert_eq!(headers.const_fragment_count, const_fragments, "{source:?}");
        assert_eq!(
            headers.entry_runtime_fragment_count, runtime_fragments,
            "{source:?}"
        );
    }
}

/// A file that cannot own fragments keeps its role diagnostic for a same-line runtime pair.
///
/// WHY: the fragment itself is the error there, so a layout repair would mislead.
#[test]
fn non_entry_runtime_fragment_pair_reports_the_role_restriction() {
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(
            "$runtime\n[1] $runtime\n[2]\n",
            "src/lib.moth",
            "src/@entry.moth",
        ),
        "an ordinary file cannot own runtime fragments",
    );
    let diagnostic = errors
        .diagnostics
        .views()
        .next()
        .expect("the header walk reports one diagnostic");
    assert_eq!(
        diagnostic.reason_key(),
        Some("invalid_template_directive.directive_not_allowed_here")
    );
}

/// A closer does not allow a same-line sibling to escape the entry parser's layout check.
#[test]
fn declaration_shaped_tokens_after_a_closer_stay_in_the_entry_body() {
    let source = "if x { a() } Status = (: A)\n";
    let (headers, string_table) = parse_single_file_headers_with_table(source);

    assert!(
        !headers
            .headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Custom { ref members, .. } if !members.variants.is_empty())),
        "`Status` after a scope closer must not become a module declaration header"
    );

    let start_header = start_function_header(&headers);
    let mut body = header_body_tokens(&headers, start_header);
    let mut body_symbols = Vec::new();
    while let Some(token) = body.advance() {
        if token.tag() == TokenTag::SYMBOL
            && let Some(symbol) = token.string_id()
        {
            body_symbols.push(string_table.resolve(symbol).to_owned());
        }
        if token.is_eof() {
            break;
        }
    }
    assert!(
        body_symbols.iter().any(|symbol| symbol == "Status"),
        "the authored declaration-shaped token must remain in the entry body, found {body_symbols:?}"
    );
}
