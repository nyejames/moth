//! Documentation comment attachment, folding and placement tests.
//!
//! WHAT: covers what each `--[...]` describes, the text it folds to and every rejected use.
//! WHY: header parsing and AST body dispatch share one attachment rule, so one table per outcome
//!      keeps the two stages in step.

use super::*;
use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::module_metadata::DocumentationTarget;
use crate::compiler_frontend::tests::parse_support::{
    assert_ast_diagnostic, ast_error_label_spans, ast_error_primary_span, parse_single_file_ast,
    parse_single_file_ast_diagnostic,
};

/// Marks the source file itself in the expected targets below.
const FILE: &str = "<file>";

/// Returns each document's target name and text in publication order.
fn documents(source: &str) -> Vec<(String, String)> {
    let (ast, path_fork, string_table) = parse_single_file_ast(source);
    ast.doc_fragments
        .iter()
        .map(|fragment| {
            assert!(fragment.span.is_some(), "{source}");
            let target = match fragment.target {
                DocumentationTarget::File(_) => FILE,
                DocumentationTarget::Declaration(path) => string_table.resolve(
                    path_fork
                        .try_component(path)
                        .expect("a documented declaration has a name"),
                ),
            };
            (
                target.to_owned(),
                string_table.resolve(fragment.value).to_owned(),
            )
        })
        .collect()
}

#[track_caller]
fn assert_documents(source: &str, expected: &[(&str, &str)]) {
    let actual = documents(source);
    let actual: Vec<_> = actual
        .iter()
        .map(|(target, text)| (target.as_str(), text.as_str()))
        .collect();
    assert_eq!(actual, expected, "{source}");
}

#[test]
fn documentation_attaches_to_the_declaration_below_it() {
    for (source, target) in [
        ("--[:text]\nlabel #= \"x\"\n", "label"),
        ("--[:text]\nBox = (value I32)\n", "Box"),
        ("--[:text]\nadd #{-> I32: return 1}\n", "add"),
        ("--[:text]\nadd {must NOT_FAIL -> I32: return 1}\n", "add"),
        (
            "--[:text]\r\n$fast_math\r\nadd {-> I32: return 1}\r\n",
            "add",
        ),
        ("$fast_math\n--[:text]\nadd {-> I32: return 1}\n", "add"),
        ("--[:text] -- note\n-- another\nlabel #= \"x\"\n", "label"),
        ("--[:text]\nvalue = 1\n", "value"),
        ("--[:text]\nvalues [I32] = [1]\n", "values"),
        ("run {:\n    --[:text]\n    value = 1\n}\n", "value"),
        ("run {:\n    --[:text]\n    value ~I32 = 1\n}\n", "value"),
        (
            "run {:\n    --[:text]\n    values [I32] = [1]\n}\n",
            "values",
        ),
        (
            "run {:\n    --[:text]\n    values [String -> I32] = [-> ]\n}\n",
            "values",
        ),
        (
            "run {:\n    --[:text]\n    $fast_math\n    value = 1\n}\n",
            "value",
        ),
        (
            "Box = (value I32)\nrun {:\n    --[:text]\n    box Box = Box(1)\n}\n",
            "box",
        ),
        (
            "if false {\n    --[:text]\n    value #String = \"x\"\n}\n",
            "value",
        ),
    ] {
        assert_documents(source, &[(target, "text")]);
    }
}

#[test]
fn same_name_methods_and_a_function_keep_their_own_documentation() {
    let source = "Left = (value I32)\nRight = (value I32)\n\
                  --[:left]\nread {this Left -> I32: return this.value}\n\
                  --[:right]\nread {this Right -> I32: return this.value}\n\
                  --[:free]\nread { -> I32: return 0}\n";
    assert_documents(
        source,
        &[("read", "left"), ("read", "right"), ("read", "free")],
    );

    // The names match, so only the authored span proves which declaration each target means.
    let (ast, _, _) = parse_single_file_ast(source);
    for (occurrence, fragment) in ast.doc_fragments.iter().enumerate() {
        let documented = ast
            .nodes
            .iter()
            .filter(|node| {
                matches!(node.kind, NodeKind::Function(path, ..)
                    if fragment.target == DocumentationTarget::Declaration(path))
            })
            .map(|node| node.span)
            .collect::<Vec<_>>();
        assert_eq!(
            documented,
            [Some(source_span_for(source, "read", occurrence))]
        );
    }
}

#[test]
fn documentation_folds_like_any_other_compile_time_template() {
    for (document, text) in [
        ("[:a [name] [:b [name]]]", "a é b é"),
        ("[:[\"]\"]]", "]"),
        ("[:first\n\nlast]", "first\n\nlast"),
        ("[$md:a *b*]", "<p>a <em>b</em></p>"),
        ("[:[shout(name)]]", "é!"),
    ] {
        let declarations = "name #= \"é\"\nshout #{text String -> String: return [:[text]!]}\n";
        assert_documents(
            &format!("{declarations}--{document}\nlabel #= 1\n"),
            &[("label", text)],
        );
        // File documentation may use every constant in the file, however late it is declared.
        assert_documents(&format!("--{document}\n\n{declarations}"), &[(FILE, text)]);
    }
}

#[test]
fn detached_first_documentation_describes_the_file() {
    for source in [
        "--[:file]",
        "--[:file]\n",
        "--[:file]\n\nvalue = 1\n",
        "--[:file] -- note\n\nvalue = 1\n",
        "-- before\n\n--[:file]\n-- between\n\nvalue = 1\n",
        "--[:file]\n\n[:body]\n",
        "--[:file]\r\n\r\nvalue = 1\r\n",
    ] {
        assert_documents(source, &[(FILE, "file")]);
    }
    assert_documents(
        "--[:file]\n\n--[:label]\nlabel #= 1\n",
        &[(FILE, "file"), ("label", "label")],
    );
}

#[test]
fn file_documentation_adds_no_header_or_start_statement() {
    let (documented, _, _) = parse_single_file_ast("--[:file]\n\nlabel #= 1\n");
    let (plain, _, _) = parse_single_file_ast("label #= 1\n");
    assert_eq!(documented.nodes.len(), plain.nodes.len());
    assert_eq!(
        documented.const_top_level_fragments.len(),
        plain.const_top_level_fragments.len()
    );
}

#[test]
fn every_module_root_accepts_file_documentation() {
    for role in [ModuleRootRole::Normal, ModuleRootRole::Support] {
        let output = prepare_active_root_with_role(
            "--[:file]\n\nlabel #= 1\n",
            std::path::Path::new("src/root.moth"),
            role,
            &mut StringTable::new(),
            &mut ExtendedSpanBuilder::new(),
            &mut PathInternerFork::empty(),
        )
        .unwrap_or_else(|failure| panic!("{role:?} root failed preparation: {failure:?}"));
        assert_eq!(output.documents.len(), 1);
        assert_eq!(output.headers.len(), 1);
    }
}

#[track_caller]
fn assert_rejected(source: &str, reason: &str, at: SourceSpan, labels: &[SourceSpan]) {
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0094",
        Some(&format!("invalid_documentation.{reason}")),
    );
    assert_eq!(ast_error_primary_span(diagnostic), Some(at), "{source}");
    let actual: Vec<_> = ast_error_label_spans(diagnostic)
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(actual, labels, "{source}");
}

#[test]
fn documentation_without_a_declaration_is_rejected() {
    for source in [
        "value = 1\n--[:x]\n\nother = 2\n",
        "value = 1\n--[:x]\n",
        "@core/math\n--[:x]\n\nother = 2\n",
        "run {:\n    --[:x]\n}\n",
        "run {:\n    --[:x]\n\n    value = 1\n}\n",
    ] {
        assert_rejected(source, "no_target", source_span_for(source, "--", 0), &[]);
    }
}

#[test]
fn documentation_of_an_unsuitable_item_is_rejected() {
    for source in [
        // Items that are not declarations.
        "--[:x]\n[:body]\n",
        "--[:x]\n$runtime\n[: [1]]\n",
        "--[:x]\n@core/math\n",
        "value ~= 1\n--[:x]\n~value = 2\n",
        // Declaration shells.
        "Box = (\n    --[:x]\n    value I32\n)\n",
        "State = (:\n    Ready,\n    --[:x]\n    Done\n)\n",
        "run {\n    --[:x]\n    value I32:\n    return\n}\n",
        "run {value\n    --[:x]\n    I32:\n    return\n}\n",
        "run {value I32 =\n    --[:x]\n    1:\n    return\n}\n",
        "run {->\n    --[:x]\n    I32: return 1}\n",
        "SHOW = {\n    --[:x]\n    show {This}\n}\n",
        // Decision arms.
        "value = 1\nif value {\n    --[:x]\n    case 1: other = 2\n    else: other = 3\n}\n",
        "value = 1\nif value {\n    case 1: other = 2\n    --[:x]\n    else: other = 3\n}\n",
        "value = 1\nif {\n    --[:x]\n    case value is 1: other = 2\n    else: other = 3\n}\n",
        "run {value I32:\n    if value {\n        --[:x]\n        case 1: other = 2\n        else: other = 3\n    }\n}\n",
        "State = (: Ready, Done)\nrun {value State:\n    if value {\n        --[:x]\n        $fast_math\n        case Ready: other = 2\n        else: other = 3\n    }\n}\n",
        "run {value I32, -> I32:\n    return if value {\n        --[:x]\n        case 1: then 2\n        else: then 3\n    }\n}\n",
        "if {\n    --[:x]\n    when value = <<input: other = 2\n}\n",
        "if true {\n    value = 1\n}\n--[:x]\nelse {\n    value = 2\n}\n",
        // Continued expressions, calls and binding lists.
        "value = 1 +\n--[:x]\n2\n",
        "value = 1 + (\n--[:x]\n2)\n",
        "run {value I32: return}\nrun(\n--[:x]\n1)\n",
        "run {first I32, second I32: return}\nrun(\nfirst = 1,\n--[:x]\nsecond = 2)\n",
        "value #= (\nfirst = 1,\n--[:x]\nsecond = 2)\n",
        "value = (\n--[:x]\n1 + 2)\n",
        "run {:\n    value = (\n    --[:x]\n    1 + 2)\n}\n",
        "run {-> I32\n--[:x]\n: return 1}\n",
        "run {:\n    first ~I32,\n    --[:x]\n    second ~I32 = 1, 2\n}\n",
        "run {-> I32, I32:\n    return 1,\n    --[:x]\n    2\n}\n",
    ] {
        assert_rejected(
            source,
            "unsuitable_target",
            source_span_for(source, "--", 0),
            &[],
        );
    }
}

#[test]
fn a_directive_above_the_first_match_arm_reports_itself() {
    let source = "run {value I32:\n    if value {\n        $fast_math\n        case 1: other = 2\n        else: other = 3\n    }\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.dangling_modifier"),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(source_span_for(source, "$fast_math", 0))
    );
}

#[test]
fn documentation_may_start_a_boolean_branch() {
    parse_single_file_ast(
        "run {flag Bool:\n    if flag {\n        --[:x]\n        value = 1\n    }\n}\n",
    );
}

#[test]
fn repeated_documentation_cites_the_earlier_comment() {
    for (source, reason) in [
        ("--[:a]\n--[:b]\nlabel #= 1\n", "repeated"),
        ("--[:a]\n$fast_math\n--[:b]\nrun {: return}\n", "repeated"),
        (
            "run {:\n    --[:a]\n    --[:b]\n    value = 1\n}\n",
            "repeated",
        ),
        ("--[:a]\n\n--[:b]\n\nlabel #= 1\n", "repeated_for_file"),
        ("--[:a]\n\n--[:b]\n", "repeated_for_file"),
    ] {
        assert_rejected(
            source,
            reason,
            source_span_for(source, "--", 1),
            &[source_span_for(source, "--", 0)],
        );
    }
}

#[test]
fn only_an_ordinary_comment_may_follow_documentation() {
    for (source, extra) in [
        ("--[:a] label #= 1\n", "label"),
        ("--[:a] $fast_math\nrun {: return}\n", "$fast_math"),
        ("--[:a] [:b]\nlabel #= 1\n", "["),
        ("run {:\n    --[:a] value = 1\n}\n", "value"),
    ] {
        let occurrence = usize::from(extra == "[");
        assert_rejected(
            source,
            "code_after_closer",
            source_span_for(source, extra, occurrence),
            &[],
        );
    }
}

#[test]
fn documentation_without_compile_time_text_is_rejected() {
    // An ordinary constant reports the same runtime reference, at the name that caused it.
    for (source, code, reason) in [
        (
            "run {name I32:\n    --[:a [name]]\n    other = 1\n}\n",
            "MOTH-RULE-0053",
            "compile_time_evaluation_error.non_constant_reference_in_constant",
        ),
        (
            "name = \"x\"\n--[:a [name]]\nother #= 1\n",
            "MOTH-RULE-0053",
            "compile_time_evaluation_error.non_constant_reference_in_constant",
        ),
        // The type of `name` is still being inferred when the document needs it.
        (
            "name = 1\n--[:a [name]]\nother = 2\n",
            "MOTH-SYNTAX-0022",
            "invalid_template_structure.runtime_value_in_const_template_head",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, code, Some(reason));
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(source_span_for(source, "name", 1)),
            "{source}"
        );
    }

    let failure = parse_single_file_ast_diagnostic("--[:a [from]]\nlabel #= 1\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.open_head_wrapper_not_applied"),
    );
}
