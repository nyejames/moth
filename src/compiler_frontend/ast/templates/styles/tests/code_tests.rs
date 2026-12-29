//! Tests code highlighting and HTML escaping directly, including how the
//! formatter preserves opaque pieces among highlighted text.

use crate::compiler_frontend::ast::templates::formatter_contract::{
    FormatterInput, FormatterInputPiece, FormatterOpaqueKind, FormatterOpaquePiece,
    FormatterOutputPiece, FormatterTextPiece,
};
use crate::compiler_frontend::ast::templates::styles::code::{
    CodeLanguage, code_formatter, highlight_code_html,
};
use crate::compiler_frontend::ast::templates::styles::escape_html::push_escaped_html_text;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::symbols::string_interning::StringTable;

#[test]
fn generic_code_highlighter_marks_syntax_but_not_keywords() {
    let highlighted = highlight_code_html("loop(x + 1)", CodeLanguage::Generic);

    assert!(highlighted.contains("<span class='moth-code-delimiter'>(</span>"));
    assert!(highlighted.contains("<span class='moth-code-operator'>+</span>"));
    assert!(highlighted.contains("<span class='moth-code-number'>1</span>"));
    assert!(!highlighted.contains("moth-code-keyword"));
    assert!(highlighted.contains("loop"));
}

#[test]
fn direct_moth_highlighter_marks_comments_and_keywords() {
    let highlighted = highlight_code_html("loop x\n-- hi", CodeLanguage::Moth);

    assert!(highlighted.contains("<span class='moth-code-keyword'>loop</span>"));
    assert!(highlighted.contains("<span class='moth-code-comment'>-- hi</span>"));
}

#[test]
fn direct_javascript_highlighter_marks_line_comments() {
    let highlighted = highlight_code_html("const x = 1\n// hi", CodeLanguage::JavaScript);

    assert!(highlighted.contains("<span class='moth-code-keyword'>const</span>"));
    assert!(highlighted.contains("<span class='moth-code-comment'>// hi</span>"));
}

#[test]
fn direct_python_highlighter_marks_hash_comments() {
    let highlighted = highlight_code_html("def run():\n# hi", CodeLanguage::Python);

    assert!(highlighted.contains("<span class='moth-code-keyword'>def</span>"));
    assert!(highlighted.contains("<span class='moth-code-comment'># hi</span>"));
}

#[test]
fn direct_typescript_highlighter_marks_type_keywords() {
    let highlighted = highlight_code_html("type Name = string", CodeLanguage::TypeScript);

    assert!(highlighted.contains("<span class='moth-code-keyword'>type</span>"));
    assert!(highlighted.contains("<span class='moth-code-type'>string</span>"));
}

#[test]
fn direct_code_highlighter_preserves_trailing_words_at_eof() {
    let highlighted = highlight_code_html("value", CodeLanguage::Generic);

    assert!(highlighted.ends_with("value"));
}

#[test]
fn direct_code_highlighter_preserves_single_quoted_strings() {
    let highlighted = highlight_code_html("'value'", CodeLanguage::Generic);

    assert!(highlighted.contains("&#39;value&#39;"));
}

#[test]
fn direct_code_highlighter_escapes_html_sensitive_content() {
    let highlighted = highlight_code_html("<tag>", CodeLanguage::Generic);

    assert!(highlighted.contains("&lt;"));
    assert!(highlighted.contains("tag"));
    assert!(highlighted.contains("&gt;"));
    assert!(!highlighted.contains("<tag>"));
}

#[test]
fn text_code_formatter_escapes_html_without_highlighting() {
    let mut string_table = StringTable::new();
    let formatter = code_formatter(CodeLanguage::Text);

    let id = string_table.intern("<tag>&\"quoted\"");
    let input = FormatterInput {
        pieces: vec![FormatterInputPiece::Text(FormatterTextPiece {
            text: id,
            span: None,
        })],
    };

    let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
    let output = formatter
        .formatter
        .format(input, &mut diagnostic_strings)
        .expect("code formatter should succeed");
    let content = output
        .output
        .pieces
        .iter()
        .map(|piece| match piece {
            FormatterOutputPiece::Text(text) => text.as_str(),
            FormatterOutputPiece::Opaque(_) | FormatterOutputPiece::GeneratedLink(_) => "<opaque>",
        })
        .collect::<String>();

    assert!(content.starts_with("<code class='codeblock'>"));
    assert!(content.ends_with("</code>"));
    assert!(content.contains("&lt;tag&gt;&amp;&quot;quoted&quot;"));
    assert!(!content.contains("<tag>"));
    assert!(!content.contains("moth-code-"));
}

#[test]
fn code_formatter_wraps_opaque_pieces_inside_the_code_block() {
    let mut string_table = StringTable::new();
    let formatter = code_formatter(CodeLanguage::Moth);
    let text_id = string_table.intern("value = 1");
    let opaque = FormatterOpaquePiece {
        id: crate::compiler_frontend::ast::templates::formatter_contract::FormatterAnchorId(0),
        kind: FormatterOpaqueKind::DynamicExpression,
    };
    let input = FormatterInput {
        pieces: vec![
            FormatterInputPiece::Opaque(opaque),
            FormatterInputPiece::Text(FormatterTextPiece {
                text: text_id,
                span: None,
            }),
            FormatterInputPiece::Opaque(opaque),
        ],
    };

    let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
    let output = formatter
        .formatter
        .format(input, &mut diagnostic_strings)
        .expect("code formatter should succeed");
    let pieces = output.output.pieces;

    assert!(
        matches!(
            &pieces[0],
            FormatterOutputPiece::Text(text) if text == "<code class='codeblock'>"
        ),
        "the opening wrapper must be the first output piece"
    );
    assert!(
        matches!(
            &pieces[1],
            FormatterOutputPiece::Opaque(anchor) if *anchor == opaque
        ),
        "a leading dynamic expression must stay inside the wrapper"
    );
    assert!(matches!(
        &pieces[2],
        FormatterOutputPiece::Text(text) if text.contains("moth-code-operator'>=</span>")
    ));
    assert!(
        matches!(
            &pieces[3],
            FormatterOutputPiece::Opaque(anchor) if *anchor == opaque
        ),
        "a trailing dynamic expression must stay inside the wrapper"
    );
    assert!(
        matches!(
            &pieces[4],
            FormatterOutputPiece::Text(text) if text == "</code>"
        ),
        "the closing wrapper must be the last output piece"
    );
}

#[test]
fn code_formatter_wraps_an_opaque_only_body() {
    let mut string_table = StringTable::new();
    let formatter = code_formatter(CodeLanguage::Moth);
    let opaque = FormatterOpaquePiece {
        id: crate::compiler_frontend::ast::templates::formatter_contract::FormatterAnchorId(7),
        kind: FormatterOpaqueKind::DynamicExpression,
    };
    let input = FormatterInput {
        pieces: vec![FormatterInputPiece::Opaque(opaque)],
    };

    let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
    let output = formatter
        .formatter
        .format(input, &mut diagnostic_strings)
        .expect("code formatter should succeed");
    let pieces = output.output.pieces;

    let piece_kinds = pieces
        .iter()
        .map(|piece| match piece {
            FormatterOutputPiece::Text(text) => format!("text:{text}"),
            FormatterOutputPiece::Opaque(_) | FormatterOutputPiece::GeneratedLink(_) => {
                "opaque".to_owned()
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(
        piece_kinds,
        vec![
            "text:<code class='codeblock'>".to_owned(),
            "opaque".to_owned(),
            "text:</code>".to_owned(),
        ],
        "an opaque-only body must still produce a complete code block wrapper"
    );
}

#[test]
fn moth_highlighter_uses_final_syntax_word_roles() {
    let highlighted = highlight_code_html(
        "if case when into select through import return assert is not and or Int Uint Float I8 I16 I32 I64 U8 U16 U32 U64 Byte F16 F32 F64 Dec Dec0 Dec1 Dec256 Bool String string _string Char None True False async yield checked block group region",
        CodeLanguage::Moth,
    );

    for word in ["if", "case", "when", "into", "through", "return", "assert"] {
        assert!(
            highlighted.contains(&format!("<span class='moth-code-keyword'>{word}</span>")),
            "expected keyword span for {word:?} in: {highlighted}"
        );
    }
    assert!(
        !highlighted.contains("<span class='moth-code-keyword'>import</span>"),
        "import must remain an ordinary identifier: {highlighted}"
    );
    for word in [
        "async", "yield", "checked", "select", "block", "group", "region",
    ] {
        assert!(
            !highlighted.contains(&format!("<span class='moth-code-keyword'>{word}</span>")),
            "{word} must remain an ordinary identifier: {highlighted}"
        );
    }

    for word in ["is", "not", "and", "or"] {
        assert!(
            highlighted.contains(&format!("<span class='moth-code-operator'>{word}</span>")),
            "expected operator span for {word:?} in: {highlighted}"
        );
    }

    for word in [
        "I8", "I16", "I32", "I64", "U8", "U16", "U32", "U64", "Byte", "F16", "F32", "F64", "Dec",
        "Dec0", "Dec1", "Dec256", "Bool", "String", "Char", "None", "True", "False",
    ] {
        assert!(
            highlighted.contains(&format!("<span class='moth-code-type'>{word}</span>")),
            "expected type span for {word:?} in: {highlighted}"
        );
    }

    for word in ["Int", "Uint", "Float", "string", "_string"] {
        assert!(
            !highlighted.contains(&format!("<span class='moth-code-type'>{word}</span>")),
            "ordinary name {word} must not have a type role: {highlighted}"
        );
    }

    for word in ["async", "yield", "checked", "select"] {
        let call = highlight_code_html(&format!("{word}()"), CodeLanguage::Moth);
        assert!(call.contains(&format!("<span class='moth-code-function'>{word}</span>")));
    }
}

#[test]
fn foreign_numeric_words_keep_their_host_language_type_roles() {
    for language in [CodeLanguage::C, CodeLanguage::Sql] {
        let highlighted = highlight_code_html("int float", language);
        for word in ["int", "float"] {
            assert!(
                highlighted.contains(&format!("<span class='moth-code-type'>{word}</span>")),
                "host-language type {word} must retain its role: {highlighted}"
            );
        }
    }
}

#[test]
fn moth_highlighter_wraps_literals_and_keeps_non_keywords_plain() {
    let highlighted = highlight_code_html(
        "true false none in fn group region where",
        CodeLanguage::Moth,
    );

    assert_eq!(
        highlighted,
        "<span class='moth-code-literal'>true</span> <span class='moth-code-literal'>false</span> <span class='moth-code-literal'>none</span> <span class='moth-code-keyword'>in</span> fn group region where"
    );
}

#[test]
fn moth_multi_character_operators_and_binding_markers_use_one_span() {
    let highlighted = highlight_code_html(
        "a //= b += c -= d *= e /= f %= g ^= h #= i ~= j -> k :: [..n] << o >> p <= q >= r // s",
        CodeLanguage::Moth,
    );

    for operator in [
        "//=", "+=", "-=", "*=", "/=", "%=", "^=", "#=", "~=", "::", "//", "..",
    ] {
        assert!(
            highlighted.contains(&format!(
                "<span class='moth-code-operator'>{operator}</span>"
            )),
            "expected one operator span for {operator:?} in: {highlighted}"
        );
    }

    for (operator, escaped) in [
        ("->", "-&gt;"),
        ("<<", "&lt;&lt;"),
        (">>", "&gt;&gt;"),
        ("<=", "&lt;="),
        (">=", "&gt;="),
    ] {
        assert!(
            highlighted.contains(&format!(
                "<span class='moth-code-operator'>{escaped}</span>"
            )),
            "expected one escaped operator span for {operator:?} in: {highlighted}"
        );
    }

    assert_eq!(
        highlighted
            .matches("<span class='moth-code-operator'>")
            .count(),
        17,
        "expected exactly one span per multi-character token in: {highlighted}"
    );
}

#[test]
fn moth_operator_fallbacks_keep_single_char_spans() {
    let highlighted = highlight_code_html(
        "a = b + c - d * e / f % g ^ h < i > j ~ k # l $ m ! n ? o & p @ q",
        CodeLanguage::Moth,
    );

    for operator in ["=", "+", "-", "*", "/", "%", "^", "~", "#", "$", "?", "@"] {
        assert!(
            highlighted.contains(&format!(
                "<span class='moth-code-operator'>{operator}</span>"
            )),
            "expected operator span for {operator:?} in: {highlighted}"
        );
    }
    assert!(highlighted.contains("<span class='moth-code-error'>!</span>"));

    for (operator, escaped) in [("<", "&lt;"), (">", "&gt;")] {
        assert!(
            highlighted.contains(&format!(
                "<span class='moth-code-operator'>{escaped}</span>"
            )),
            "expected escaped operator span for {operator:?} in: {highlighted}"
        );
    }
}

#[test]
fn moth_scanner_does_not_invent_equality_or_logical_operators() {
    let equality = highlight_code_html("a == b", CodeLanguage::Moth);
    assert!(
        equality.contains(
            "<span class='moth-code-operator'>=</span><span class='moth-code-operator'>=</span>"
        ),
        "== must stay two separate '=' operator spans, got: {equality}"
    );

    let inequality = highlight_code_html("a != b", CodeLanguage::Moth);
    assert!(
        inequality.contains(
            "<span class='moth-code-error'>!</span><span class='moth-code-operator'>=</span>"
        ),
        "!= must stay separate punctuation spans, got: {inequality}"
    );

    let logical_and = highlight_code_html("a && b", CodeLanguage::Moth);
    assert_eq!(logical_and, "a &amp;&amp; b");

    let logical_or = highlight_code_html("a || b", CodeLanguage::Moth);
    assert!(
        logical_or.contains(
            "<span class='moth-code-delimiter'>|</span><span class='moth-code-delimiter'>|</span>"
        ),
        "|| must stay two delimiter spans, got: {logical_or}"
    );
    assert!(!logical_or.contains("moth-code-operator'>|"));
}

#[test]
fn moth_punctuation_forms_word_boundaries() {
    assert_eq!(
        highlight_code_html("String,", CodeLanguage::Moth),
        "<span class='moth-code-type'>String</span>,"
    );

    assert_eq!(
        highlight_code_html("Status::Ready,", CodeLanguage::Moth),
        "<span class='moth-code-nominal'>Status</span><span class='moth-code-operator'>::</span><span class='moth-code-nominal'>Ready</span>,"
    );

    assert_eq!(
        highlight_code_html("io.line", CodeLanguage::Moth),
        "<span class='moth-code-type'>io</span>.line"
    );
}

#[test]
fn moth_number_runs_cover_exponents_and_separators() {
    for source in ["1", "1_000", "1.5", "1e6", "1e-6", "1.0e+21"] {
        let highlighted = highlight_code_html(source, CodeLanguage::Moth);
        assert_eq!(
            highlighted,
            format!("<span class='moth-code-number'>{source}</span>"),
            "expected one number run for {source:?}"
        );
    }
}

#[test]
fn moth_number_runs_stop_before_plain_dots() {
    let highlighted = highlight_code_html("1..10", CodeLanguage::Moth);

    assert_eq!(
        highlighted,
        "<span class='moth-code-number'>1</span>..<span class='moth-code-number'>10</span>"
    );
}

#[test]
fn non_moth_number_runs_stop_before_ranges_and_method_dots() {
    let range = highlight_code_html("for i in 0..10", CodeLanguage::Rust);
    assert!(
        range.contains(
            "<span class='moth-code-number'>0</span>..<span class='moth-code-number'>10</span>"
        ),
        "a Rust range must keep `..` outside the number spans, got: {range}"
    );

    let float_method = highlight_code_html("let value = 1.0.to_string();", CodeLanguage::Rust);
    assert!(
        float_method.contains("<span class='moth-code-number'>1.0</span>.to_string"),
        "a float method dot must not join the number span, got: {float_method}"
    );
    assert!(
        !float_method.contains("<span class='moth-code-number'>1.0.</span>"),
        "the trailing method dot must stay outside the number span, got: {float_method}"
    );

    let python_attribute = highlight_code_html("value = 1.0.real", CodeLanguage::Python);
    assert!(
        python_attribute.contains("<span class='moth-code-number'>1.0</span>.real"),
        "a Python float attribute dot must not join the number span, got: {python_attribute}"
    );
}

#[test]
fn unicode_identifiers_and_text_survive_scanning() {
    assert_eq!(highlight_code_html("héllo", CodeLanguage::Moth), "héllo");
    assert_eq!(
        highlight_code_html("π_value", CodeLanguage::Moth),
        "π_value"
    );
    assert_eq!(highlight_code_html("名前", CodeLanguage::Moth), "名前");

    assert_eq!(
        highlight_code_html("'λ'", CodeLanguage::Moth),
        "<span class='moth-code-string'>&#39;λ&#39;</span>"
    );
    assert_eq!(
        highlight_code_html("\"héllo\"", CodeLanguage::Moth),
        "<span class='moth-code-string'>&quot;héllo&quot;</span>"
    );
}

#[test]
fn escaping_is_preserved_across_plain_string_and_comment_runs() {
    let plain = highlight_code_html("<tag>", CodeLanguage::Moth);
    assert_eq!(
        plain,
        "<span class='moth-code-operator'>&lt;</span>tag<span class='moth-code-operator'>&gt;</span>"
    );

    let string = highlight_code_html("\"<&>\"", CodeLanguage::Moth);
    assert_eq!(
        string,
        "<span class='moth-code-string'>&quot;&lt;&amp;&gt;&quot;</span>"
    );

    let comment = highlight_code_html("-- <&>", CodeLanguage::Moth);
    assert_eq!(
        comment,
        "<span class='moth-code-comment'>-- &lt;&amp;&gt;</span>"
    );
}

#[test]
fn scanner_handles_end_of_input_runs() {
    assert_eq!(highlight_code_html("value", CodeLanguage::Moth), "value");

    assert_eq!(
        highlight_code_html("123", CodeLanguage::Moth),
        "<span class='moth-code-number'>123</span>"
    );

    assert_eq!(
        highlight_code_html("-- comment", CodeLanguage::Moth),
        "<span class='moth-code-comment'>-- comment</span>"
    );

    assert_eq!(
        highlight_code_html("\"unterminated", CodeLanguage::Moth),
        "<span class='moth-code-string'>&quot;unterminated</span>"
    );
}

#[test]
fn rust_profile_keeps_a_regression_example() {
    let highlighted = highlight_code_html(
        "fn main() -> String { let name = \"moth\"; }",
        CodeLanguage::Rust,
    );

    assert!(highlighted.contains("<span class='moth-code-keyword'>fn</span>"));
    assert!(highlighted.contains("<span class='moth-code-operator'>-</span>"));
    assert!(highlighted.contains("<span class='moth-code-keyword'>let</span>"));
    assert!(highlighted.contains("<span class='moth-code-string'>&quot;moth&quot;</span>"));
    assert!(!highlighted.contains("<span class='moth-code-keyword'>main</span>"));
}

#[test]
fn shell_profile_keeps_a_regression_example() {
    let highlighted = highlight_code_html("if true; then echo hi; fi", CodeLanguage::Shell);

    assert!(highlighted.contains("<span class='moth-code-keyword'>if</span>"));
    assert!(highlighted.contains("<span class='moth-code-keyword'>then</span>"));
    assert!(highlighted.contains("<span class='moth-code-keyword'>fi</span>"));
    assert!(highlighted.contains("<span class='moth-code-literal'>true</span>"));
    assert!(highlighted.contains(";"));
}

#[test]
fn moth_highlighter_marks_nominal_names() {
    let highlighted = highlight_code_html("Label Point Maybe Status A", CodeLanguage::Moth);

    for word in ["Label", "Point", "Maybe", "Status", "A"] {
        assert!(
            highlighted.contains(&format!("<span class='moth-code-nominal'>{word}</span>")),
            "expected nominal span for {word:?} in: {highlighted}"
        );
    }
}

#[test]
fn moth_highlighter_marks_error_and_io_namespace_as_types() {
    let highlighted = highlight_code_html("Error io.line io", CodeLanguage::Moth);

    assert!(highlighted.contains("<span class='moth-code-type'>Error</span>"));
    assert!(highlighted.contains("<span class='moth-code-type'>io</span>.line"));
    assert!(!highlighted.contains("moth-code-type'>io</span> <"));
}

#[test]
fn moth_highlighter_marks_functions_declarations_calls_and_methods() {
    for source in [
        "render {\n    title [Char] -> [Char]\n:\n    return title\n}",
        "    render #{title [Char] -> [Char]: return title}",
        "render #{-> [Char]: return \"title\"}",
        "render {: io.line(\"title\") }",
    ] {
        let declaration = highlight_code_html(source, CodeLanguage::Moth);
        assert!(
            declaration.contains("<span class='moth-code-function'>render</span>"),
            "declaration name must be a function, got: {declaration}"
        );
    }

    let call = highlight_code_html("draw_rect(canvas, 10, 20)", CodeLanguage::Moth);
    assert!(
        call.contains("<span class='moth-code-function'>draw_rect</span>"),
        "call name before ( must be a function, got: {call}"
    );

    let method = highlight_code_html(
        "scores [String -> I32] = [\"Rob\" -> 12]\nentries = scores.length()\ncount = record.length",
        CodeLanguage::Moth,
    );
    assert!(
        method.contains("scores.<span class='moth-code-function'>length</span>"),
        "map length call must be a function, got: {method}"
    );
    assert!(
        method.ends_with(" record.length"),
        "a same-named field must stay plain, got: {method}"
    );

    let plain = highlight_code_html("count = total", CodeLanguage::Moth);
    assert_eq!(
        plain,
        "count <span class='moth-code-operator'>=</span> total"
    );
}

#[test]
fn moth_highlighter_marks_contracts_with_bounded_context() {
    let declaration = highlight_code_html(
        "DISPLAY_TEXT = {\n    must NOT_FAIL,\n    text String,\n    display {This -> String},\n}",
        CodeLanguage::Moth,
    );
    assert!(
        declaration.contains("<span class='moth-code-contract'>DISPLAY_TEXT</span>"),
        "trait declaration name must be a contract, got: {declaration}"
    );
    assert!(
        declaration.contains(
            "<span class='moth-code-keyword'>must</span> <span class='moth-code-contract'>NOT_FAIL</span>"
        ),
        "trait-wide guarantee must be a contract, got: {declaration}"
    );
    assert!(
        declaration.contains("text <span class='moth-code-type'>String</span>"),
        "trait field name must stay plain before its type, got: {declaration}"
    );

    let statement =
        highlight_code_html("must NOT_FAIL\ncount = scores.length()", CodeLanguage::Moth);
    assert!(
        statement.contains(
            "<span class='moth-code-keyword'>must</span> <span class='moth-code-contract'>NOT_FAIL</span>"
        ),
        "statement constraint must be a contract, got: {statement}"
    );

    for source in [
        "Label must DISPLAY_TEXT",
        "READABLE must not WRITABLE",
        "value is NOT_FAIL",
    ] {
        let highlighted = highlight_code_html(source, CodeLanguage::Moth);
        assert!(
            !highlighted.contains("moth-code-contract"),
            "only a known execution constraint after `must` is a contract: {highlighted}"
        );
    }
}

#[test]
fn moth_highlighter_keeps_value_names_non_contract() {
    let highlighted = highlight_code_html("pi tau e max_size", CodeLanguage::Moth);
    assert_eq!(highlighted, "pi tau e max_size");
    assert!(!highlighted.contains("moth-code-contract"));
}

#[test]
fn moth_highlighter_marks_directives_and_import_paths() {
    let directives = highlight_code_html("$md $code from in $raw $html $css", CodeLanguage::Moth);
    for directive in ["$md", "$code", "$raw", "$html", "$css"] {
        assert!(
            directives.contains(&format!(
                "<span class='moth-code-directive'>{directive}</span>"
            )),
            "expected directive span for {directive:?} in: {directives}"
        );
    }
    // The structural slot forms are keywords, not registered directives.
    for keyword in ["from", "in"] {
        assert!(
            directives.contains(&format!("<span class='moth-code-keyword'>{keyword}</span>")),
            "expected keyword span for {keyword:?} in: {directives}"
        );
    }

    let paths = highlight_code_html("@core/io print", CodeLanguage::Moth);
    assert!(
        paths.contains("<span class='moth-code-string'>@core/io</span>"),
        "dependency path must use the string role, got: {paths}"
    );

    let double_at = highlight_code_html("@@name", CodeLanguage::Moth);
    assert_eq!(
        double_at,
        "<span class='moth-code-operator'>@</span><span class='moth-code-operator'>@</span>name",
        "doubled @ must stay visible as two operator spans, got: {double_at}"
    );
}

#[test]
fn moth_highlighter_marks_dependency_selections_and_aliases() {
    let highlighted = highlight_code_html(
        "@core/math sin as sine,\n    pi as circle\nimport = 1",
        CodeLanguage::Moth,
    );

    assert!(highlighted.contains("<span class='moth-code-string'>@core/math</span>"));
    for name in ["sin", "sine", "pi", "circle"] {
        assert!(
            highlighted.contains(&format!("<span class='moth-code-nominal'>{name}</span>")),
            "dependency name {name:?} should use the nominal role: {highlighted}"
        );
    }
    assert_eq!(
        highlighted
            .matches("<span class='moth-code-keyword'>as</span>")
            .count(),
        2
    );
    assert!(
        !highlighted.contains("<span class='moth-code-keyword'>import</span>"),
        "import must remain an ordinary identifier: {highlighted}"
    );
}

#[test]
fn moth_highlighter_keeps_expression_path_followers_plain() {
    let highlighted = highlight_code_html("value = @core/math sin", CodeLanguage::Moth);
    assert!(highlighted.contains("<span class='moth-code-string'>@core/math</span> sin"));
    assert!(!highlighted.contains("moth-code-nominal'>sin"));
}

#[test]
fn moth_highlighter_limits_direct_selection_roles_to_start_of_line_paths() {
    let marked = highlight_code_html("$export\n@core/math sin as sine", CodeLanguage::Moth);
    assert!(
        marked.contains("<span class='moth-code-directive'>$export</span>"),
        "$export must keep its directive role, got: {marked}"
    );
    assert!(
        marked.contains("<span class='moth-code-string'>@core/math</span>"),
        "a marked dependency path must keep its string role, got: {marked}"
    );
    for name in ["sin", "sine"] {
        assert!(
            marked.contains(&format!("<span class='moth-code-nominal'>{name}</span>")),
            "a real marked selection name {name:?} must keep its nominal role, got: {marked}"
        );
    }

    let unmarked = highlight_code_html("@core/math sin as sine", CodeLanguage::Moth);
    for name in ["sin", "sine"] {
        assert!(
            unmarked.contains(&format!("<span class='moth-code-nominal'>{name}</span>")),
            "a real unmarked selection name {name:?} must keep its nominal role, got: {unmarked}"
        );
    }

    let same_line = highlight_code_html("$export @core/math sin", CodeLanguage::Moth);
    assert!(
        same_line.contains("<span class='moth-code-directive'>$export</span>"),
        "$export must keep its directive role, got: {same_line}"
    );
    assert!(
        same_line.contains("<span class='moth-code-string'>@core/math</span> sin"),
        "a same-line path must not present a direct-selection name, got: {same_line}"
    );
    assert!(
        !same_line.contains("moth-code-nominal'>sin"),
        "an invalid same-line dependency must keep its follower plain, got: {same_line}"
    );
}

#[test]
fn moth_highlighter_keeps_non_directive_dollar_prefix_as_operator() {
    let type_dollar = highlight_code_html("$Bool", CodeLanguage::Moth);
    assert!(
        type_dollar.contains("<span class='moth-code-operator'>$</span>"),
        "$Bool must keep $ as an operator, got: {type_dollar}"
    );
    assert!(
        type_dollar.contains("<span class='moth-code-type'>Bool</span>"),
        "Bool after $ must keep its type role, got: {type_dollar}"
    );
}

#[test]
fn moth_highlighter_separates_attached_error_bangs_from_keywords() {
    let highlighted = highlight_code_html("return! value cast! value", CodeLanguage::Moth);

    assert!(
        highlighted.contains(
            "<span class='moth-code-keyword'>return</span><span class='moth-code-error'>!</span>"
        ),
        "return! must separate the error marker from its keyword, got: {highlighted}"
    );
    assert!(
        highlighted.contains(
            "<span class='moth-code-keyword'>cast</span><span class='moth-code-error'>!</span>"
        ),
        "cast! must separate the error marker from its keyword, got: {highlighted}"
    );
}

#[test]
fn moth_highlighter_marks_delimiters() {
    let highlighted = highlight_code_html("a : b ; c | d ( e ) [ f ] { g }", CodeLanguage::Moth);

    for delimiter in [":", "|", "(", ")", "[", "]", "{", "}"] {
        assert!(
            highlighted.contains(&format!(
                "<span class='moth-code-delimiter'>{delimiter}</span>"
            )),
            "expected delimiter span for {delimiter:?} in: {highlighted}"
        );
    }
    assert_eq!(highlight_code_html("a ; b", CodeLanguage::Moth), "a ; b");
}

#[test]
fn moth_highlighter_enters_body_only_at_the_brackets_own_colon() {
    let highlighted = highlight_code_html(
        "[f(Status::Ready, {: return [:false]}):true -- text]",
        CodeLanguage::Moth,
    );
    for fragment in [
        "<span class='moth-code-operator'>::</span>",
        "<span class='moth-code-keyword'>return</span>",
        ">:</span>false<span",
        ">:</span>true -- text<span",
    ] {
        assert!(
            highlighted.contains(fragment),
            "missing {fragment:?} in {highlighted}"
        );
    }

    // The mismatched `}` must leave the outer `(` open, and the child `]`
    // must discard the inner `(` without affecting that outer group.
    let highlighted = highlight_code_html("[f(}:false, [g(]):true]", CodeLanguage::Moth);
    assert!(
        highlighted.contains("<span class='moth-code-literal'>false</span>"),
        "{highlighted}"
    );
    assert!(highlighted.contains(">:</span>true<span"), "{highlighted}");
}

#[test]
fn non_moth_profiles_share_literal_role() {
    let javascript = highlight_code_html("const x = true", CodeLanguage::JavaScript);
    assert!(javascript.contains("<span class='moth-code-literal'>true</span>"));

    let python = highlight_code_html("value = None", CodeLanguage::Python);
    assert!(python.contains("<span class='moth-code-literal'>None</span>"));

    let rust = highlight_code_html("let x = false", CodeLanguage::Rust);
    assert!(rust.contains("<span class='moth-code-literal'>false</span>"));
}

#[test]
fn non_moth_profiles_share_function_and_contract_roles() {
    let javascript = highlight_code_html("function render() {}", CodeLanguage::JavaScript);
    assert!(javascript.contains("<span class='moth-code-function'>render</span>"));

    let python = highlight_code_html("def run():", CodeLanguage::Python);
    assert!(python.contains("<span class='moth-code-function'>run</span>"));

    let rust = highlight_code_html("fn main() {}", CodeLanguage::Rust);
    assert!(rust.contains("<span class='moth-code-function'>main</span>"));

    let typescript =
        highlight_code_html("interface User { name: string }", CodeLanguage::TypeScript);
    assert!(typescript.contains("<span class='moth-code-contract'>User</span>"));

    let rust_trait = highlight_code_html("trait Display {}", CodeLanguage::Rust);
    assert!(rust_trait.contains("<span class='moth-code-contract'>Display</span>"));
}

#[test]
fn rust_types_no_longer_inherit_typescript_words() {
    let rust = highlight_code_html("let value: string = name", CodeLanguage::Rust);
    assert!(
        !rust.contains("<span class='moth-code-type'>string</span>"),
        "Rust must not inherit the TypeScript type word, got: {rust}"
    );

    let typescript = highlight_code_html("let value: string = name", CodeLanguage::TypeScript);
    assert!(typescript.contains("<span class='moth-code-type'>string</span>"));
}

#[test]
fn moth_execution_constraints_do_not_cross_token_boundaries() {
    let horizontal_unicode = highlight_code_html("must \u{a0}NOT_FAIL", CodeLanguage::Moth);
    assert!(horizontal_unicode.ends_with("<span class='moth-code-contract'>NOT_FAIL</span>"));
    let form_feed = highlight_code_html("must\u{c}NOT_FAIL", CodeLanguage::Moth);
    assert!(form_feed.ends_with("<span class='moth-code-contract'>NOT_FAIL</span>"));
    for source in [
        "asset = @assets/must\u{a0}NOT_FAIL",
        "asset = @assets/café/must\u{a0}NOT_FAIL",
    ] {
        let path = highlight_code_html(source, CodeLanguage::Moth);
        assert!(!path.contains("moth-code-contract"), "{path}");
    }

    for separator in ["->", "=", ",", "\n", "\r", ".", "42", "\"text\""] {
        let highlighted =
            highlight_code_html(&format!("must {separator} NOT_FAIL"), CodeLanguage::Moth);
        assert!(
            !highlighted.contains("moth-code-contract"),
            "{separator:?} must separate the keyword from a later name: {highlighted}"
        );
    }
}

#[test]
fn moth_directive_and_path_emit_exactly_once() {
    let directive = highlight_code_html("$md", CodeLanguage::Moth);
    assert_eq!(
        directive, "<span class='moth-code-directive'>$md</span>",
        "a directive must emit exactly one span, got: {directive}"
    );

    let path = highlight_code_html("@core/io", CodeLanguage::Moth);
    assert_eq!(
        path, "<span class='moth-code-string'>@core/io</span>",
        "a path must emit exactly one span, got: {path}"
    );

    let dependency = highlight_code_html("@core/io", CodeLanguage::Moth);
    assert_eq!(
        dependency, "<span class='moth-code-string'>@core/io</span>",
        "dependency path must emit exactly once, got: {dependency}"
    );
}

#[test]
fn highlighted_output_preserves_every_source_byte_exactly_once() {
    let cases = [
        "value",
        "héllo π_value 名前",
        "-- comment <&>",
        "\"quoted <&>\" and 'single'",
        "$md(from)",
        "@core/io print, line",
        "a //= b += c .. d :: e -> f => g",
        "return! cast! value",
        "record Dec2 into scratch = cast value",
        "case |value| if ready: return value;",
        "render {label [Char] = [:Text], callback {text [Char] = fallback -> [Char]}: }",
        "items [[Char]] = [loop names |name|: [[:Hello, [name]]]]",
        "must NOT_FAIL\n~total += 1",
        "value 42\n-- note",
    ];

    for source in cases {
        let highlighted = highlight_code_html(source, CodeLanguage::Moth);
        let stripped = strip_role_spans(&highlighted);
        let expected = escape_source_for_comparison(source);
        assert_eq!(
            stripped, expected,
            "span-free output must equal escaped input for {source:?}\ngot: {stripped}\nhighlighted: {highlighted}"
        );
    }
}

#[test]
fn escape_html_covers_all_special_chars_and_unicode() {
    let mut content = String::new();
    push_escaped_html_text(&mut content, "<tag>&\"quoted\" 'single' héllo π");
    assert_eq!(
        content,
        "&lt;tag&gt;&amp;&quot;quoted&quot; &#39;single&#39; héllo π"
    );
}

#[test]
fn non_moth_declaration_roles_target_only_the_exact_next_identifier() {
    let anonymous = highlight_code_html("function (value) {}", CodeLanguage::JavaScript);
    assert_eq!(
        anonymous,
        "<span class='moth-code-keyword'>function</span> <span class='moth-code-delimiter'>(</span>value<span class='moth-code-delimiter'>)</span> <span class='moth-code-delimiter'>{</span><span class='moth-code-delimiter'>}</span>",
        "anonymous function must not colour value, got: {anonymous}"
    );

    let comment = highlight_code_html("function // note\nname", CodeLanguage::JavaScript);
    assert!(
        !comment.contains("<span class='moth-code-function'>name</span>"),
        "comment must interrupt the declaration lookahead, got: {comment}"
    );

    let newline = highlight_code_html("function\nname", CodeLanguage::JavaScript);
    assert!(
        !newline.contains("<span class='moth-code-function'>name</span>"),
        "newline must interrupt the declaration lookahead, got: {newline}"
    );

    let delimiter = highlight_code_html("function : name", CodeLanguage::JavaScript);
    assert!(
        !delimiter.contains("<span class='moth-code-function'>name</span>"),
        "delimiter must interrupt the declaration lookahead, got: {delimiter}"
    );

    let typescript = highlight_code_html("interface (User)", CodeLanguage::TypeScript);
    assert!(
        !typescript.contains("<span class='moth-code-contract'>User</span>"),
        "interface lookahead must not jump past a delimiter, got: {typescript}"
    );
}

#[test]
fn generic_profile_has_no_language_word_vocabulary() {
    let highlighted = highlight_code_html("function string true None", CodeLanguage::Generic);

    assert!(!highlighted.contains("moth-code-keyword"));
    assert!(!highlighted.contains("moth-code-type"));
    assert!(!highlighted.contains("moth-code-literal"));
    assert!(!highlighted.contains("moth-code-nominal"));
    assert!(highlighted.contains("function string true None"));
}

#[test]
fn html_markdown_and_toml_aliases_select_dedicated_profiles() {
    assert_eq!(CodeLanguage::from_alias("html"), Some(CodeLanguage::Html));
    assert_eq!(CodeLanguage::from_alias("md"), Some(CodeLanguage::Markdown));
    assert_eq!(
        CodeLanguage::from_alias("markdown"),
        Some(CodeLanguage::Markdown)
    );
    assert_eq!(CodeLanguage::from_alias("toml"), Some(CodeLanguage::Toml));
    assert_eq!(CodeLanguage::from_alias("json"), Some(CodeLanguage::Json));
    assert_eq!(CodeLanguage::from_alias("yaml"), Some(CodeLanguage::Yaml));
    assert_eq!(CodeLanguage::from_alias("yml"), Some(CodeLanguage::Yaml));
    assert_eq!(CodeLanguage::from_alias("css"), Some(CodeLanguage::Css));
    assert_eq!(CodeLanguage::from_alias("c"), Some(CodeLanguage::C));
    assert_eq!(CodeLanguage::from_alias("sql"), Some(CodeLanguage::Sql));
}

#[test]
fn language_alias_table_is_consistent_with_supported_values_message() {
    let supported = CodeLanguage::supported_aliases();

    for (alias, expected_language) in
        crate::compiler_frontend::ast::templates::styles::code::LANGUAGE_ALIASES
    {
        assert_eq!(
            CodeLanguage::from_alias(alias),
            Some(*expected_language),
            "alias {alias:?} must resolve through the table"
        );
        assert!(
            supported.contains(&format!("\"{alias}\"")),
            "alias {alias:?} must appear in the supported-values message, got: {supported}"
        );
    }
}

#[test]
fn json_profile_highlights_keys_literals_and_numbers() {
    let small = highlight_code_html(r#"{"name": "Priya"}"#, CodeLanguage::Json);
    assert_eq!(
        small,
        "<span class='moth-code-delimiter'>{</span><span class='moth-code-nominal'>&quot;name&quot;</span><span class='moth-code-operator'>:</span> <span class='moth-code-string'>&quot;Priya&quot;</span><span class='moth-code-delimiter'>}</span>",
        "a quoted key must be nominal and a value must stay a string, got: {small}"
    );

    let values = highlight_code_html(
        r#"{"age": 30, "active": true, "note": null}"#,
        CodeLanguage::Json,
    );
    assert!(values.contains("<span class='moth-code-number'>30</span>"));
    assert!(values.contains("<span class='moth-code-literal'>true</span>"));
    assert!(values.contains("<span class='moth-code-literal'>null</span>"));
}

#[test]
fn yaml_profile_highlights_keys_literals_markers_and_comments() {
    let yaml = highlight_code_html(
        r#"# config
name: Priya
- host: localhost
active: yes
---
..."#,
        CodeLanguage::Yaml,
    );
    assert!(yaml.contains("<span class='moth-code-comment'># config</span>"));
    assert!(
        yaml.contains(
            "<span class='moth-code-nominal'>name</span><span class='moth-code-operator'>:</span>"
        ),
        "a line-start mapping key must be nominal, got: {yaml}"
    );
    assert!(
        yaml.contains("<span class='moth-code-nominal'>host</span>"),
        "a list-item mapping key must be nominal, got: {yaml}"
    );
    assert!(yaml.contains("<span class='moth-code-literal'>yes</span>"));
    assert!(yaml.contains("<span class='moth-code-keyword'>---</span>"));
    assert!(yaml.contains("<span class='moth-code-keyword'>...</span>"));

    let quoted = highlight_code_html(r#""key": value"#, CodeLanguage::Yaml);
    assert!(
        quoted.contains("<span class='moth-code-nominal'>&quot;key&quot;</span>"),
        "a quoted line-start key must be nominal, got: {quoted}"
    );
}

#[test]
fn css_profile_highlights_comments_at_rules_and_properties() {
    let css = highlight_code_html(
        r#"/* note */
@media screen {
  color: red;
}"#,
        CodeLanguage::Css,
    );
    assert!(css.contains("<span class='moth-code-comment'>/* note */</span>"));
    assert!(css.contains("<span class='moth-code-keyword'>@media</span>"));
    assert!(
        css.contains(
            "<span class='moth-code-nominal'>color</span><span class='moth-code-operator'>:</span>"
        ),
        "a property inside a declaration block must be nominal, got: {css}"
    );
    assert!(
        !css.contains("<span class='moth-code-nominal'>screen</span>"),
        "selector words must stay plain, got: {css}"
    );
}

#[test]
fn c_profile_highlights_preprocessor_types_functions_and_comments() {
    let c = highlight_code_html(
        r#"#include <stdio.h>
int main(void) {
  // note
  printf("hi");
  return 0;
}"#,
        CodeLanguage::C,
    );
    assert!(c.contains("<span class='moth-code-keyword'>#include</span>"));
    assert!(c.contains("<span class='moth-code-type'>int</span>"));
    assert!(c.contains("<span class='moth-code-function'>main</span>"));
    assert!(c.contains("<span class='moth-code-comment'>// note</span>"));
    assert!(c.contains("<span class='moth-code-function'>printf</span>"));
    assert!(c.contains("<span class='moth-code-string'>&quot;hi&quot;</span>"));
    assert!(c.contains("<span class='moth-code-keyword'>return</span>"));

    let block = highlight_code_html("/* block */", CodeLanguage::C);
    assert_eq!(block, "<span class='moth-code-comment'>/* block */</span>");

    let nominal = highlight_code_html("Person", CodeLanguage::C);
    assert!(nominal.contains("<span class='moth-code-nominal'>Person</span>"));
}

#[test]
fn sql_profile_highlights_keywords_functions_literals_and_comments() {
    let sql = highlight_code_html(
        "SELECT name, COUNT(*) FROM users WHERE active = true; -- note",
        CodeLanguage::Sql,
    );
    assert!(sql.contains("<span class='moth-code-keyword'>SELECT</span>"));
    assert!(sql.contains("<span class='moth-code-function'>COUNT</span>"));
    assert!(sql.contains("<span class='moth-code-keyword'>FROM</span>"));
    assert!(sql.contains("<span class='moth-code-keyword'>WHERE</span>"));
    assert!(sql.contains("<span class='moth-code-literal'>true</span>"));
    assert!(sql.contains("<span class='moth-code-comment'>-- note</span>"));

    let lowercase = highlight_code_html("select name from users", CodeLanguage::Sql);
    assert!(lowercase.contains("<span class='moth-code-keyword'>select</span>"));
    assert!(lowercase.contains("<span class='moth-code-keyword'>from</span>"));
}

#[test]
fn html_profile_highlights_comments_declarations_and_tags() {
    let comment = highlight_code_html("<!-- note -->", CodeLanguage::Html);
    assert_eq!(
        comment, "<span class='moth-code-comment'>&lt;!-- note --&gt;</span>",
        "an HTML comment must be one comment span, got: {comment}"
    );

    let declaration = highlight_code_html("<!DOCTYPE html>", CodeLanguage::Html);
    assert_eq!(
        declaration, "<span class='moth-code-keyword'>&lt;!DOCTYPE html&gt;</span>",
        "a declaration must be one keyword span, got: {declaration}"
    );

    let tag = highlight_code_html("<div class=\"card\">text</div>", CodeLanguage::Html);
    assert_eq!(
        tag,
        "<span class='moth-code-delimiter'>&lt;</span><span class='moth-code-type'>div</span> <span class='moth-code-nominal'>class</span><span class='moth-code-operator'>=</span><span class='moth-code-string'>&quot;card&quot;</span><span class='moth-code-delimiter'>&gt;</span>text<span class='moth-code-delimiter'>&lt;/</span><span class='moth-code-type'>div</span><span class='moth-code-delimiter'>&gt;</span>",
        "tag parts must use the shared palette, got: {tag}"
    );

    let prose = highlight_code_html("Hello!", CodeLanguage::Html);
    assert_eq!(
        prose, "Hello!",
        "HTML prose must keep `!` plain, got: {prose}"
    );
}

#[test]
fn markdown_profile_highlights_headings_and_inline_code() {
    let heading = highlight_code_html("# Title\nbody", CodeLanguage::Markdown);
    assert_eq!(
        heading, "<span class='moth-code-keyword'>#</span> Title\nbody",
        "an ATX heading marker must be a keyword, got: {heading}"
    );

    let code = highlight_code_html("use `code` now", CodeLanguage::Markdown);
    assert_eq!(
        code, "use <span class='moth-code-string'>`code`</span> now",
        "an inline code span must be a string, got: {code}"
    );

    let unclosed = highlight_code_html("`oops", CodeLanguage::Markdown);
    assert_eq!(
        unclosed, "<span class='moth-code-operator'>`</span>oops",
        "an unclosed backtick must stay an operator, got: {unclosed}"
    );
}

#[test]
fn toml_profile_highlights_comments_tables_keys_and_values() {
    let comment = highlight_code_html("# config", CodeLanguage::Toml);
    assert_eq!(comment, "<span class='moth-code-comment'># config</span>");

    let table = highlight_code_html("[server]", CodeLanguage::Toml);
    assert_eq!(
        table, "<span class='moth-code-keyword'>[server]</span>",
        "a table header must be one keyword span, got: {table}"
    );

    let array_table = highlight_code_html("[[items]]", CodeLanguage::Toml);
    assert_eq!(
        array_table, "<span class='moth-code-keyword'>[[items]]</span>",
        "an array-of-tables header must be one keyword span, got: {array_table}"
    );

    let pair = highlight_code_html("host = \"localhost\"", CodeLanguage::Toml);
    assert_eq!(
        pair,
        "<span class='moth-code-nominal'>host</span> <span class='moth-code-operator'>=</span> <span class='moth-code-string'>&quot;localhost&quot;</span>",
        "a key, operator and string value must use the shared palette, got: {pair}"
    );

    let boolean = highlight_code_html("enabled = true", CodeLanguage::Toml);
    assert_eq!(
        boolean,
        "<span class='moth-code-nominal'>enabled</span> <span class='moth-code-operator'>=</span> <span class='moth-code-literal'>true</span>",
        "a boolean value must be a literal, got: {boolean}"
    );

    let dotted = highlight_code_html("a.b = 1", CodeLanguage::Toml);
    assert_eq!(
        dotted,
        "<span class='moth-code-nominal'>a</span>.<span class='moth-code-nominal'>b</span> <span class='moth-code-operator'>=</span> <span class='moth-code-number'>1</span>",
        "dotted key segments must be nominal, got: {dotted}"
    );
}

#[test]
fn prose_like_profiles_keep_ordinary_words_plain() {
    for (language, source) in [
        (CodeLanguage::Html, "Hello world"),
        (CodeLanguage::Markdown, "Hello world"),
        (CodeLanguage::Toml, "Hello world"),
        (CodeLanguage::Json, "Hello world"),
        (CodeLanguage::Yaml, "Hello world"),
        (CodeLanguage::Css, "Hello world"),
        (CodeLanguage::Sql, "Hello world"),
    ] {
        let highlighted = highlight_code_html(source, language);
        assert!(
            !highlighted.contains("moth-code-nominal"),
            "{language:?} must not colour prose words nominal, got: {highlighted}"
        );
    }
}

#[test]
fn new_language_profiles_preserve_every_source_byte_exactly_once() {
    let cases = [
        (
            CodeLanguage::Html,
            r#"<div class="card">text</div>
<!-- note -->"#,
        ),
        (
            CodeLanguage::Markdown,
            r#"# Title
use `code` now
`oops"#,
        ),
        (
            CodeLanguage::Toml,
            r#"[server]
host = "localhost"
enabled = true
# note"#,
        ),
        (CodeLanguage::Json, r#"{"name": "Priya", "age": 30}"#),
        (
            CodeLanguage::Yaml,
            r#"name: Priya
active: yes
---"#,
        ),
        (
            CodeLanguage::Css,
            r#"/* note */
.card { color: red; }"#,
        ),
        (
            CodeLanguage::C,
            r#"#include <stdio.h>
int main(void) { return 0; }"#,
        ),
        (CodeLanguage::Sql, "SELECT name FROM users; -- note"),
        (CodeLanguage::JavaScript, "/* <&> ! */ throw error;"),
        (CodeLanguage::TypeScript, "try { work(); } catch (error) {}"),
        (CodeLanguage::Python, "raise ValueError('π <&>')"),
        (CodeLanguage::Rust, "/* outer /* inner */ π */ fn main() {}"),
    ];

    for (language, source) in cases {
        let highlighted = highlight_code_html(source, language);
        let stripped = strip_role_spans(&highlighted);
        let expected = escape_source_for_comparison(source);
        assert_eq!(
            stripped, expected,
            "span-free output must equal escaped input for {language:?} {source:?}\ngot: {stripped}\nhighlighted: {highlighted}"
        );
    }
}

#[test]
fn moth_control_subjects_and_captures_stay_plain() {
    for source in [
        "if ready {}",
        "loop running {}",
        "if score {\n    case 1: run()\n}",
    ] {
        let highlighted = highlight_code_html(source, CodeLanguage::Moth);
        for name in ["ready", "running", "score"] {
            assert!(!highlighted.contains(&format!("moth-code-function'>{name}</span>")));
        }
    }

    let capture = highlight_code_html("if option is |value|", CodeLanguage::Moth);
    assert_eq!(
        capture,
        "<span class='moth-code-keyword'>if</span> option <span class='moth-code-operator'>is</span> <span class='moth-code-delimiter'>|</span>value<span class='moth-code-delimiter'>|</span>",
        "captured value must stay plain inside pipes, got: {capture}"
    );
}

#[test]
fn moth_highlighter_leaves_unresolved_limits_and_direct_trait_inputs_neutral() {
    let highlighted = highlight_code_html(
        "Item = DISPLAY_TEXT\nrender {left DISPLAY_TEXT, right DISPLAY_TEXT: }\n\
         selected = type\nown type = selected\nif type is MAX_SIZE and ready {}",
        CodeLanguage::Moth,
    );
    assert!(!highlighted.contains("moth-code-contract"), "{highlighted}");
    assert!(!highlighted.contains(">type</span>"), "{highlighted}");
    assert!(!highlighted.contains(">own</span>"), "{highlighted}");
    assert!(highlighted.contains("<span class='moth-code-operator'>and</span>"));
    assert!(highlighted.contains("<span class='moth-code-operator'>is</span> MAX_SIZE"));
}

#[test]
fn moth_highlighter_marks_only_exact_numeric_limits() {
    for family in [
        "NUMERIC",
        "INTEGER",
        "SIGNED_INTEGER",
        "FLOAT",
        "DEC",
        "INT_16_PLUS",
        "INT_32_PLUS",
        "FLOAT_32_PLUS",
    ] {
        let source = format!("Amount = {family}");
        let highlighted = highlight_code_html(&source, CodeLanguage::Moth);
        assert!(
            highlighted.ends_with(&format!("<span class='moth-code-contract'>{family}</span>")),
            "{highlighted}"
        );
    }

    let ordinary = highlight_code_html(
        "Lower = numeric\nTitle = Numeric\nUnderscore = _NUMERIC\nExtended = NUMERICExtra\n\
         Unicode = NUMERIC帳\nObsolete = DECIMAL\nDecimalName = Decimal\n\
         Ordinary = ANY\nAnyName = Any\nLowerAny = any\nUnderscoreAny = _ANY",
        CodeLanguage::Moth,
    );
    assert!(!ordinary.contains("moth-code-contract"), "{ordinary}");
    assert!(!ordinary.contains("moth-code-type"), "{ordinary}");

    let ambiguous = highlight_code_html(
        "Number = FLOAT\nMode = (: FLOAT, Fixed)\nmode = Mode::FLOAT\nvalue = number(FLOAT)\nBad = FLOAT + 1",
        CodeLanguage::Moth,
    );
    assert_eq!(
        ambiguous
            .matches("<span class='moth-code-contract'>FLOAT</span>")
            .count(),
        1,
        "{ambiguous}"
    );
    assert!(ambiguous.contains(
        "<span class='moth-code-nominal'>Number</span> <span class='moth-code-operator'>=</span> <span class='moth-code-contract'>FLOAT</span>"
    ));

    let decimal = highlight_code_html("price Dec = 12", CodeLanguage::Moth);
    assert!(decimal.contains("<span class='moth-code-type'>Dec</span>"));

    let comment = highlight_code_html("Amount = DEC\u{a0}-- Scale family", CodeLanguage::Moth);
    assert!(comment.ends_with(
        "<span class='moth-code-contract'>DEC</span>\u{a0}<span class='moth-code-comment'>-- Scale family</span>"
    ));
}

#[test]
fn moth_loop_sources_are_not_function_declarations() {
    let plain = highlight_code_html("loop items |item|:", CodeLanguage::Moth);
    assert_eq!(
        plain,
        "<span class='moth-code-keyword'>loop</span> items <span class='moth-code-delimiter'>|</span>item<span class='moth-code-delimiter'>|</span><span class='moth-code-delimiter'>:</span>",
        "loop source must stay plain, got: {plain}"
    );

    let projection = highlight_code_html("loop collection.items |item|:", CodeLanguage::Moth);
    assert!(
        !projection.contains("<span class='moth-code-function'>collection</span>")
            && !projection.contains("<span class='moth-code-function'>items</span>"),
        "loop projections must stay plain, got: {projection}"
    );

    let call = highlight_code_html("loop get_items() |item|:", CodeLanguage::Moth);
    assert!(
        call.contains("<span class='moth-code-function'>get_items</span>"),
        "the loop source call must keep its function role, got: {call}"
    );
    assert!(
        !call.contains("<span class='moth-code-function'>item</span>"),
        "the loop binding must stay plain, got: {call}"
    );

    let nested_call = highlight_code_html("loop get_items().children |child|:", CodeLanguage::Moth);
    assert_eq!(
        nested_call,
        "<span class='moth-code-keyword'>loop</span> <span class='moth-code-function'>get_items</span><span class='moth-code-delimiter'>(</span><span class='moth-code-delimiter'>)</span>.children <span class='moth-code-delimiter'>|</span>child<span class='moth-code-delimiter'>|</span><span class='moth-code-delimiter'>:</span>",
        "a call result followed by a projection must keep the final source plain, got: {nested_call}"
    );

    let grouped_call =
        highlight_code_html("loop (get_items()).children |child|:", CodeLanguage::Moth);
    assert_eq!(
        grouped_call,
        "<span class='moth-code-keyword'>loop</span> <span class='moth-code-delimiter'>(</span><span class='moth-code-function'>get_items</span><span class='moth-code-delimiter'>(</span><span class='moth-code-delimiter'>)</span><span class='moth-code-delimiter'>)</span>.children <span class='moth-code-delimiter'>|</span>child<span class='moth-code-delimiter'>|</span><span class='moth-code-delimiter'>:</span>",
        "a grouped call result followed by a projection must keep the final source plain, got: {grouped_call}"
    );

    let projected_call = highlight_code_html(
        "loop source.get_items().children |child|:",
        CodeLanguage::Moth,
    );
    assert_eq!(
        projected_call,
        "<span class='moth-code-keyword'>loop</span> source.<span class='moth-code-function'>get_items</span><span class='moth-code-delimiter'>(</span><span class='moth-code-delimiter'>)</span>.children <span class='moth-code-delimiter'>|</span>child<span class='moth-code-delimiter'>|</span><span class='moth-code-delimiter'>:</span>",
        "a projected call result followed by a projection must keep the final source plain, got: {projected_call}"
    );

    let following = highlight_code_html("loop items |item| {}\nrender {: }", CodeLanguage::Moth);
    assert!(following.contains("<span class='moth-code-function'>render</span>"));
}

#[test]
fn moth_generic_function_owners_are_functions() {
    let free = highlight_code_html(
        "Element = {}\nidentity {value Element -> Element: return value}",
        CodeLanguage::Moth,
    );
    assert!(
        free.contains("<span class='moth-code-function'>identity</span>"),
        "generic free-function owner must be a function, got: {free}"
    );

    let bounded = highlight_code_html(
        "Item = DISPLAY_TEXT\nrender {item Item -> [Char]: return item.display()}",
        CodeLanguage::Moth,
    );
    assert!(
        bounded.contains("<span class='moth-code-function'>render</span>"),
        "generic declaration owner must be a function, got: {bounded}"
    );
}

#[test]
fn moth_contract_names_use_compiler_uppercase_policy() {
    let single = highlight_code_html("A = {value I32}", CodeLanguage::Moth);
    assert!(
        single.contains("<span class='moth-code-contract'>A</span>"),
        "single-letter trait name must be a contract, got: {single}"
    );

    let titlecase = highlight_code_html("ǅ = {value I32}", CodeLanguage::Moth);
    assert!(!titlecase.contains("moth-code-contract"), "{titlecase}");
    for name in ["TRAIT2", "HTTP_2", "帳", "ANY"] {
        let highlighted =
            highlight_code_html(&format!("{name} = {{value I32}}"), CodeLanguage::Moth);
        assert!(
            highlighted.contains(&format!("<span class='moth-code-contract'>{name}</span>")),
            "{name} must be a contract under the compiler naming policy, got: {highlighted}"
        );
    }
}

#[test]
fn moth_empty_requirements_are_not_traits_even_with_trait_casing() {
    for (name, body) in [("A", "{}"), ("帳", "{ -- } stays in the comment\r\n }")] {
        let highlighted = highlight_code_html(&format!("{name} = {body}"), CodeLanguage::Moth);
        assert!(
            highlighted.starts_with(&format!("<span class='moth-code-nominal'>{name}</span>")),
            "{highlighted}"
        );
        assert!(!highlighted.contains("moth-code-contract"), "{highlighted}");
    }

    let callback = highlight_code_html("call {done {}: done()}", CodeLanguage::Moth);
    assert!(callback.contains("done <span class='moth-code-delimiter'>{</span>"));
    assert!(!callback.contains("moth-code-nominal"), "{callback}");

    let closure = highlight_code_html("帳 = {value: return value}", CodeLanguage::Moth);
    assert!(!closure.contains("moth-code-contract"), "{closure}");
}

#[test]
fn moth_path_boundaries_are_unicode_aware() {
    assert_eq!(
        highlight_code_html("π@core/io", CodeLanguage::Moth),
        "π<span class='moth-code-operator'>@</span>core<span class='moth-code-operator'>/</span>io",
        "a path must not start after a Unicode identifier continuation"
    );
    assert_eq!(
        highlight_code_html("name@core/io", CodeLanguage::Moth),
        "name<span class='moth-code-operator'>@</span>core<span class='moth-code-operator'>/</span>io",
        "a path must not start after an ASCII identifier continuation"
    );
    assert_eq!(
        highlight_code_html("@@core/io", CodeLanguage::Moth),
        "<span class='moth-code-operator'>@</span><span class='moth-code-operator'>@</span>core<span class='moth-code-operator'>/</span>io",
        "a doubled @ must not present a valid-looking path"
    );
    assert_eq!(
        highlight_code_html("(@core/io)", CodeLanguage::Moth),
        "<span class='moth-code-delimiter'>(</span><span class='moth-code-string'>@core/io</span><span class='moth-code-delimiter'>)</span>",
        "a path after a delimiter must highlight"
    );
    assert_eq!(
        highlight_code_html("@core/io", CodeLanguage::Moth),
        "<span class='moth-code-string'>@core/io</span>",
        "a path after whitespace must highlight"
    );
}

/// Removes highlighter role spans, returning the escaped text written by the scanner.
///
/// WHY: source preservation is measured by comparing the span-free output with an
///      independent escape of the input.
fn strip_role_spans(highlighted: &str) -> String {
    let mut stripped = String::with_capacity(highlighted.len());
    let mut rest = highlighted;

    while let Some(open_start) = rest.find("<span class='moth-code-") {
        stripped.push_str(&rest[..open_start]);
        let open_end = rest[open_start..]
            .find("'>")
            .expect("role span always closes its opening tag")
            + open_start
            + 2;
        let after_open = &rest[open_end..];
        let close_start = after_open
            .find("</span>")
            .expect("role span always has a closing tag");
        stripped.push_str(&after_open[..close_start]);
        rest = &after_open[close_start + "</span>".len()..];
    }

    stripped.push_str(rest);
    stripped
}

/// Independent oracle for the five HTML escapes used by the highlighter.
fn escape_source_for_comparison(source: &str) -> String {
    let mut escaped = String::with_capacity(source.len());

    for ch in source.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }

    escaped
}
