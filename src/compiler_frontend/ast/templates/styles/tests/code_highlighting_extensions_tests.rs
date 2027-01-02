//! Presentation regressions for final Moth syntax and foreign-language extensions.
//!
//! Incomplete and deferred snippets exercise highlighting, not compiler acceptance.

use crate::compiler_frontend::ast::templates::styles::code::{CodeLanguage, highlight_code_html};

#[test]
fn final_moth_placement_and_decimal_names_have_distinct_roles() {
    assert_eq!(
        highlight_code_html("into", CodeLanguage::Moth),
        "<span class='moth-code-keyword'>into</span>"
    );
    for name in
        std::iter::once("Dec".to_owned()).chain((0..=256).map(|scale| format!("Dec{scale}")))
    {
        assert_eq!(
            highlight_code_html(&name, CodeLanguage::Moth),
            format!("<span class='moth-code-type'>{name}</span>")
        );
    }
    for name in [
        "Dec01",
        "Dec257",
        "Decimal",
        "dec2",
        "Dec２",
        "Dec999999999999",
    ] {
        assert!(!highlight_code_html(name, CodeLanguage::Moth).contains("moth-code-type"));
    }
    assert_eq!(
        highlight_code_html(
            "block group region into_value case_count",
            CodeLanguage::Moth
        ),
        "block group region into_value case_count"
    );
}

#[test]
fn moth_error_bangs_are_separate_from_keywords_types_and_delimiters() {
    let highlighted =
        highlight_code_html("return! cast! Error! read()! !: -> !", CodeLanguage::Moth);
    assert_eq!(
        highlighted
            .matches("<span class='moth-code-error'>!</span>")
            .count(),
        6
    );
    for keyword in ["return", "cast"] {
        assert!(highlighted.contains(&format!(
            "<span class='moth-code-keyword'>{keyword}</span><span class='moth-code-error'>!</span>"
        )));
    }
    assert!(highlighted.contains(
        "<span class='moth-code-type'>Error</span><span class='moth-code-error'>!</span>"
    ));
    assert!(highlighted.contains(
        "<span class='moth-code-error'>!</span><span class='moth-code-delimiter'>:</span>"
    ));
}

#[test]
fn moth_dependency_names_keep_their_presentation_roles() {
    let highlighted = highlight_code_html(
        "@core/tool input as placement, Dec2 as Money",
        CodeLanguage::Moth,
    );
    for name in ["input", "placement", "Dec2", "Money"] {
        assert!(highlighted.contains(&format!("<span class='moth-code-nominal'>{name}</span>")));
    }
}

#[test]
fn strings_comments_and_paths_shield_moth_error_markers() {
    let highlighted = highlight_code_html(
        "\"return! into Dec2 <&>\" -- cast! into Dec2\n@core/into",
        CodeLanguage::Moth,
    );
    assert!(highlighted.contains(
        "<span class='moth-code-string'>&quot;return! into Dec2 &lt;&amp;&gt;&quot;</span>"
    ));
    assert!(highlighted.contains("<span class='moth-code-comment'>-- cast! into Dec2</span>"));
    assert!(highlighted.contains("<span class='moth-code-string'>@core/into</span>"));
    for role in ["error", "keyword", "type"] {
        assert!(!highlighted.contains(&format!("moth-code-{role}")));
    }
}

#[test]
fn final_moth_directives_channels_and_numeric_families_keep_their_roles() {
    let highlighted = highlight_code_html(
        "$fast_math $region must NOT_FAIL, must NOT_USE_FAST_MATH, of U64 F16 Byte Wire Route Channel ChannelReader ChannelWriter",
        CodeLanguage::Moth,
    );
    for name in ["$fast_math", "$region"] {
        assert!(highlighted.contains(&format!("<span class='moth-code-directive'>{name}</span>")));
    }
    for name in ["NOT_FAIL", "NOT_USE_FAST_MATH"] {
        assert!(highlighted.contains(&format!("<span class='moth-code-contract'>{name}</span>")));
    }
    assert!(highlighted.contains("<span class='moth-code-keyword'>of</span>"));
    for name in [
        "U64",
        "F16",
        "Byte",
        "Channel",
        "ChannelReader",
        "ChannelWriter",
    ] {
        assert!(highlighted.contains(&format!("<span class='moth-code-type'>{name}</span>")));
    }
    for name in ["Wire", "Route"] {
        assert!(highlighted.contains(&format!("<span class='moth-code-nominal'>{name}</span>")));
    }
}

#[test]
fn moth_callback_signatures_keep_nested_parameters_and_defaults_plain() {
    for source in [
        "render {label [Char] = [:Text], handler {text [Char] = fallback -> [Char]}, done {}: }",
        "render {owner ~Editor, handler {text [Char]} into owner: }",
        "Editor = (on_edit {model ~Draft, text [Char] = fallback}, on_save {})\nrender {: }",
        "render {handler { -- callback inputs\n text [Char] = fallback}, done {}: }",
        "render {\n    handler -- signature\n    {text [Char] = fallback}, done { -- no inputs\n    }\n: }",
    ] {
        let highlighted = highlight_code_html(source, CodeLanguage::Moth);
        assert!(highlighted.contains("<span class='moth-code-function'>render</span>"));
        assert_eq!(
            highlighted.matches("moth-code-function").count(),
            1,
            "only the function declaration takes a function role: {highlighted}"
        );
        assert!(highlighted.contains("<span class='moth-code-type'>Char</span>"));
    }
}

#[test]
fn moth_closure_literals_and_captures_leave_following_declarations_intact() {
    for source in [
        "label(\"Save\", {caption: return [..prefix, ..caption]})",
        "twice({: increment(~count) })",
        "if maybe is |value| then value else fallback",
        "if maybe {\ncase |value| if ready: show(value)\ncase none: skip()\n}",
        "read() catch |error| { then error.message }",
        "[loop names |name|: [:Hello, [name]]]",
    ] {
        let highlighted = highlight_code_html(
            &format!("{source}\nrender {{text [Char]: }}"),
            CodeLanguage::Moth,
        );
        assert!(highlighted.contains("<span class='moth-code-function'>render</span>"));
        for name in ["caption", "value", "error", "name", "names", "text"] {
            assert!(
                !highlighted.contains(&format!("<span class='moth-code-function'>{name}</span>")),
                "a closure parameter or capture must stay plain: {highlighted}"
            );
        }
    }
}

#[test]
fn moth_bracket_construction_highlights_heads_and_keeps_raw_bodies_plain() {
    let highlighted = highlight_code_html(
        "labels [[Char]] = [:[[:case; [name]]][ [:else: [other]]]]\n\
         fixed [3 I32] = [1, 2]\n\
         nested = [[8], [9]]\n\
         scores [[Char] -> I32] = [\"Priya\" -> 10]\n\
         empty [[Char] -> I32] = [->]\n\
         text [Char] = [..first, ..second: ..plain]\n\
         status Status = ::Ready\n\
         preview = [render({value: value}, key = Status::Ready), $raw: if raw: text]",
        CodeLanguage::Moth,
    );
    assert!(highlighted.contains("<span class='moth-code-delimiter'>:</span>case; "));
    assert!(highlighted.contains("<span class='moth-code-delimiter'>:</span>else: "));
    assert!(!highlighted.contains("moth-code-keyword"));
    for name in ["Char", "I32"] {
        assert!(highlighted.contains(&format!("<span class='moth-code-type'>{name}</span>")));
    }
    assert!(highlighted.contains(
        "<span class='moth-code-delimiter'>[</span><span class='moth-code-operator'>-&gt;</span><span class='moth-code-delimiter'>]</span>"
    ));
    assert!(highlighted.contains("<span class='moth-code-operator'>::</span>"));
    assert_eq!(
        highlighted.matches("moth-code-operator'>..</span>").count(),
        2
    );
    assert!(highlighted.contains(" ..plain"));
    assert!(highlighted.contains("</span> if raw: text"));
    assert!(highlighted.contains("<span class='moth-code-string'>&quot;Priya&quot;</span>"));
}

#[test]
fn moth_highlighter_keeps_braced_catch_handlers_in_the_bracket_head() {
    let highlighted = highlight_code_html(
        "preview = [read() catch |err| {\n\
             if true { then 1\nelse: then 0 }\n\
         }: catch then if 123]",
        CodeLanguage::Moth,
    );
    for word in ["catch", "if", "else", "then"] {
        assert!(highlighted.contains(&format!("<span class='moth-code-keyword'>{word}</span>")));
    }
    assert!(highlighted.contains("<span class='moth-code-number'>0</span>"));
    assert!(highlighted.contains("</span> catch then if 123"));
}

#[test]
fn foreign_profiles_share_error_keywords_without_reclassifying_negation() {
    for (language, words) in [
        (CodeLanguage::JavaScript, "throw catch"),
        (CodeLanguage::TypeScript, "throw catch"),
        (CodeLanguage::Python, "raise except"),
    ] {
        for word in words.split_whitespace() {
            assert_eq!(
                highlight_code_html(word, language),
                format!("<span class='moth-code-error'>{word}</span>")
            );
        }
    }
    for language in [
        CodeLanguage::JavaScript,
        CodeLanguage::TypeScript,
        CodeLanguage::Rust,
        CodeLanguage::C,
        CodeLanguage::Shell,
    ] {
        let highlighted = highlight_code_html("!ready", language);
        assert!(!highlighted.contains("moth-code-error"));
        assert!(highlighted.contains("<span class='moth-code-operator'>!</span>"));
    }
    assert!(
        !highlight_code_html("println!(\"hi\")", CodeLanguage::Rust).contains("moth-code-error")
    );
}

#[test]
fn foreign_profiles_cover_missing_control_and_declaration_words() {
    for (language, words) in [
        (
            CodeLanguage::JavaScript,
            "async await class extends import export switch try finally",
        ),
        (
            CodeLanguage::TypeScript,
            "async await class implements readonly keyof infer satisfies",
        ),
        (
            CodeLanguage::Python,
            "async await with yield lambda pass try finally",
        ),
        (CodeLanguage::Rust, "loop as"),
        (CodeLanguage::Shell, "case esac until select"),
    ] {
        for word in words.split_whitespace() {
            assert_eq!(
                highlight_code_html(word, language),
                format!("<span class='moth-code-keyword'>{word}</span>"),
                "{language:?}: {word}"
            );
        }
    }
}

#[test]
fn class_name_lookahead_skips_reserved_words_and_typescript_words_stay_isolated() {
    assert_eq!(
        highlight_code_html("class point extends Base", CodeLanguage::JavaScript),
        "<span class='moth-code-keyword'>class</span> <span class='moth-code-nominal'>point</span> \
         <span class='moth-code-keyword'>extends</span> <span class='moth-code-nominal'>Base</span>"
    );
    assert_eq!(
        highlight_code_html("class extends base", CodeLanguage::JavaScript),
        "<span class='moth-code-keyword'>class</span> <span class='moth-code-keyword'>extends</span> base"
    );
    assert_eq!(
        highlight_code_html(
            "type interface readonly number is",
            CodeLanguage::JavaScript
        ),
        "type interface readonly number is"
    );
}

#[test]
fn block_comments_shield_keywords_and_html_in_c_style_profiles() {
    for language in [
        CodeLanguage::JavaScript,
        CodeLanguage::TypeScript,
        CodeLanguage::Rust,
        CodeLanguage::C,
        CodeLanguage::Css,
        CodeLanguage::Sql,
    ] {
        assert_eq!(
            highlight_code_html("/* throw ! <&>\r\nreturn */", language),
            "<span class='moth-code-comment'>/* throw ! &lt;&amp;&gt;\r\nreturn */</span>",
            "{language:?}"
        );
        assert_eq!(
            highlight_code_html("/* unfinished ! π", language),
            "<span class='moth-code-comment'>/* unfinished ! π</span>",
            "{language:?}"
        );
    }
}

#[test]
fn rust_comments_nest_while_javascript_closes_at_the_first_terminator() {
    let source = "/* outer /* inner */ tail */";
    assert_eq!(
        highlight_code_html(source, CodeLanguage::Rust),
        "<span class='moth-code-comment'>/* outer /* inner */ tail */</span>"
    );
    let javascript = highlight_code_html(source, CodeLanguage::JavaScript);
    assert!(
        javascript.starts_with("<span class='moth-code-comment'>/* outer /* inner */</span> tail ")
    );
    assert_eq!(
        highlight_code_html("/* outer /* inner */", CodeLanguage::Rust),
        "<span class='moth-code-comment'>/* outer /* inner */</span>"
    );
}

#[test]
fn moth_template_bodies_are_plain_text_around_highlighted_interpolations() {
    assert_eq!(
        highlight_code_html(
            "[: Hello, [name]! Don't -- stop \"now\"]",
            CodeLanguage::Moth
        ),
        "<span class='moth-code-delimiter'>[</span><span class='moth-code-delimiter'>:</span> \
         Hello, <span class='moth-code-delimiter'>[</span>name<span class='moth-code-delimiter'>]</span>\
         ! Don&#39;t -- stop &quot;now&quot;<span class='moth-code-delimiter'>]</span>"
    );

    // Heads keep code roles, including nested templates inside head arguments,
    // while body markup and quotes stay plain.
    let highlighted = highlight_code_html(
        "[$md [:<li>[from style]]: <ul class=\"x\">[from]</ul>]",
        CodeLanguage::Moth,
    );
    assert_eq!(
        highlighted
            .matches("<span class='moth-code-keyword'>from</span>")
            .count(),
        2
    );
    assert!(highlighted.contains("<span class='moth-code-directive'>$md</span>"));
    assert!(highlighted.contains(
        "<span class='moth-code-delimiter'>:</span> &lt;ul class=&quot;x&quot;&gt;<span class='moth-code-delimiter'>[</span>"
    ));
    assert!(!highlighted.contains("moth-code-string"));
}

#[test]
fn moth_slot_types_whole_inserts_and_predicates_highlight_like_code() {
    let cases: [(&str, &[(&str, &str)]); 5] = [
        (
            "[from title String?]",
            &[("keyword", "from"), ("type", "String")],
        ),
        (
            "[from, U32 = 0]",
            &[("keyword", "from"), ("type", "U32"), ("number", "0")],
        ),
        ("[in title, value]", &[("keyword", "in")]),
        (
            "[if from on is true: is true]",
            &[
                ("keyword", "if"),
                ("keyword", "from"),
                ("operator", "is"),
                ("literal", "true"),
            ],
        ),
        (
            "[if from t String? is |text|: is String]",
            &[
                ("keyword", "if"),
                ("keyword", "from"),
                ("type", "String"),
                ("operator", "is"),
            ],
        ),
    ];
    for (source, expected) in cases {
        let highlighted = highlight_code_html(source, CodeLanguage::Moth);
        // Both predicate bodies repeat head words, so one span each keeps the body plain.
        for (class, word) in expected {
            let span = format!("<span class='moth-code-{class}'>{word}</span>");
            assert_eq!(highlighted.matches(&span).count(), 1, "{highlighted}");
        }
        // Slot keys, operands and captures are ordinary names.
        for name in ["title", "value", "on", "t", "text"] {
            assert!(
                !highlighted.contains(&format!("'>{name}</span>")),
                "{highlighted}"
            );
        }
    }
}

#[test]
fn moth_template_heads_keep_control_flow_strings_and_code_resumes_after_close() {
    let highlighted = highlight_code_html(
        "[loop items |item, index|:\n    [index]: [item] if ready!\n]\n[\"[literal]\"]\nreturn! value",
        CodeLanguage::Moth,
    );
    assert!(highlighted.contains("<span class='moth-code-keyword'>loop</span>"));
    assert!(highlighted.contains(
        "<span class='moth-code-delimiter'>]</span>: <span class='moth-code-delimiter'>[</span>"
    ));
    assert!(highlighted.contains("</span> if ready!\n<span class='moth-code-delimiter'>]</span>"));
    assert!(highlighted.contains("<span class='moth-code-string'>&quot;[literal]&quot;</span>"));
    assert!(highlighted.ends_with(
        "<span class='moth-code-keyword'>return</span><span class='moth-code-error'>!</span> value"
    ));
    assert_eq!(highlighted.matches("moth-code-error").count(), 1);
}

#[test]
fn moth_balanced_directive_payloads_keep_inner_brackets_and_quotes_plain() {
    for source in [
        "snippet #= [$code \"text\": [(}: ']]\nok #= true",
        "snippet #= [$css: [(}: ']]\nok #= true",
    ] {
        let highlighted = highlight_code_html(source, CodeLanguage::Moth);
        assert!(
            highlighted.contains(">:</span> [(}: &#39;]<span"),
            "{highlighted}"
        );
        assert!(
            highlighted.ends_with("<span class='moth-code-literal'>true</span>"),
            "{highlighted}"
        );
    }
}

#[test]
fn moth_head_comments_end_at_the_bracket_the_lexer_closes() {
    let comment = |text: &str| format!("<span class='moth-code-comment'>{text}</span>");
    for (source, expected) in [
        (
            "ok = [:a[-- see [b] and \"c]d]",
            comment("-- see [b] and &quot;c"),
        ),
        ("ok = [:a[--\rb]d]", comment("--")),
        ("-- outside ] a head", comment("-- outside ] a head")),
    ] {
        let highlighted = highlight_code_html(source, CodeLanguage::Moth);
        assert!(highlighted.contains(&expected), "{source}: {highlighted}");
    }

    let after_comment = highlight_code_html("[:a[-- note]b] return", CodeLanguage::Moth);
    assert!(
        after_comment.contains("-- note</span><span class='moth-code-delimiter'>]</span>b"),
        "{after_comment}"
    );
    assert!(
        after_comment.ends_with("<span class='moth-code-keyword'>return</span>"),
        "{after_comment}"
    );
}

/// Documentation is a template behind a comment marker, so only the marker is a comment.
#[test]
fn moth_documentation_highlights_its_template() {
    let documented = highlight_code_html("\n  --[$md: text [name]]\nreturn", CodeLanguage::Moth);
    assert!(
        documented.contains(
            "<span class='moth-code-comment'>--</span><span class='moth-code-delimiter'>["
        ),
        "{documented}"
    );
    assert!(
        documented.ends_with("<span class='moth-code-keyword'>return</span>"),
        "{documented}"
    );

    for ordinary in ["-- [: text]", "x --[: text]"] {
        let highlighted = highlight_code_html(ordinary, CodeLanguage::Moth);
        let comment = &ordinary[ordinary.find("--").expect("a comment marker")..];
        assert!(
            highlighted.ends_with(&format!("<span class='moth-code-comment'>{comment}</span>")),
            "{highlighted}"
        );
    }
}

#[test]
fn moth_backticks_shield_head_delimiters_without_escaping_the_closer() {
    for raw_text in ["(}", "(}\\"] {
        let source = format!("[`{raw_text}`:don't]\nok = true");
        let highlighted = highlight_code_html(&source, CodeLanguage::Moth);
        assert!(
            highlighted.contains(">:</span>don&#39;t<span"),
            "{highlighted}"
        );
        assert!(
            highlighted.ends_with("<span class='moth-code-literal'>true</span>"),
            "{highlighted}"
        );
    }
}

#[test]
fn moth_char_literals_leave_the_call_closer_and_template_body_visible() {
    let highlighted = highlight_code_html(
        concat!(
            r"[take('π', '\\'), loop {'\''} |mark|: true -- body]",
            "\nok = true"
        ),
        CodeLanguage::Moth,
    );
    for literal in ["&#39;π&#39;", r"&#39;\\&#39;", r"&#39;\&#39;&#39;"] {
        assert!(
            highlighted.contains(&format!("<span class='moth-code-string'>{literal}</span>")),
            "{highlighted}"
        );
    }
    assert!(
        highlighted.contains(">:</span> true -- body<span"),
        "{highlighted}"
    );
    assert!(
        highlighted.ends_with("<span class='moth-code-literal'>true</span>"),
        "{highlighted}"
    );
}

#[test]
fn moth_mismatched_closers_outside_brackets_do_not_hide_later_declarations() {
    for source in ["f(}\nlater {: }", "f(]\nlater {: }"] {
        let highlighted = highlight_code_html(source, CodeLanguage::Moth);
        assert!(
            highlighted.contains("\n<span class='moth-code-function'>later</span>"),
            "{highlighted}"
        );
    }
}

#[test]
fn unfinished_moth_template_body_stays_plain_to_the_end_of_the_snippet() {
    assert_eq!(
        highlight_code_html("[: unfinished ! π <&>", CodeLanguage::Moth),
        "<span class='moth-code-delimiter'>[</span><span class='moth-code-delimiter'>:</span> \
         unfinished ! π &lt;&amp;&gt;"
    );
}

#[test]
fn rust_lifetimes_stay_plain_while_character_literals_are_strings() {
    let highlighted = highlight_code_html(
        "fn first<'a>(x: &'a str) -> &'static str { let c = 'x'; let n = '\\n'; let p = 'π'; }",
        CodeLanguage::Rust,
    );
    for literal in ["'x'", "'\\n'", "'π'"] {
        assert!(
            highlighted.contains(&format!(
                "<span class='moth-code-string'>{}</span>",
                literal.replace('\'', "&#39;")
            )),
            "{literal} in: {highlighted}"
        );
    }
    assert_eq!(highlighted.matches("moth-code-string").count(), 3);
    assert!(highlighted.contains("&#39;static <span class='moth-code-type'>str</span>"));
    assert!(!highlighted.contains("<span class='moth-code-keyword'>static</span>"));
}

#[test]
fn javascript_template_literals_are_single_string_runs() {
    for language in [CodeLanguage::JavaScript, CodeLanguage::TypeScript] {
        assert_eq!(
            highlight_code_html("`Hi ${name}! <&> \\` done`", language),
            "<span class='moth-code-string'>`Hi ${name}! &lt;&amp;&gt; \\` done`</span>",
            "{language:?}"
        );
    }
    assert!(highlight_code_html("`ls`", CodeLanguage::Shell).contains("moth-code-operator"));
}
