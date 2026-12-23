//! Return-contract and constraint-prefix syntax tests for the shared signature parser.
//!
//! WHAT: verifies that a bare `!` immediately after `->` becomes `Never` for both a function
//!       body signature and a bodyless trait requirement, preserving the `!` source span.
//! WHY: the signature shell is the only syntax owner allowed to consume a bare `!`; every later
//!       layer must receive the whole-contract enum instead of re-deriving Never from slots.
//!       Functions, callback signatures and closure literals also share its one constraint prefix.

use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    InvalidFunctionSignatureCode, InvalidFunctionSignatureView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::render::{DiagnosticRenderContext, terminal};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::declaration_syntax::DeclarationCursor;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    CallbackRetentionDestination, CallbackSlotSyntax, FunctionReturnContractSyntax,
    FunctionSignatureSyntax, ReturnChannelSyntax, SignatureDefaultTokens, SignatureMemberKind,
    SignatureMemberSyntax, parse_function_signature_syntax_with_evaluation,
    parse_trait_requirement_signature_syntax,
};
use crate::compiler_frontend::declaration_syntax::type_syntax::{
    TypeAnnotationContext, TypeLineBreaks, parse_type_annotation_cursor,
};
use crate::compiler_frontend::execution_constraints::{ExecutionConstraint, RequiredConstraints};
use crate::compiler_frontend::headers::HeaderParseFailure;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceSpan};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, assert_ast_diagnostic, ast_error_label_spans, ast_error_primary_span,
    parse_single_file_ast_diagnostic,
};
use crate::compiler_frontend::tokenizer::lexer::{LexedSource, tokenize};
use crate::compiler_frontend::tokenizer::tokens::{
    TokenCursor, TokenIndex, TokenTag, TokenizerEntryMode,
};
use crate::compiler_frontend::value_mode::ValueMode;

fn stream_positioned_at_open_bracket(
    source: &str,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
    span_builder: &mut ExtendedSpanBuilder,
) -> LexedSource {
    let source_path = path_fork
        .try_intern_portable_path("test.moth", string_table)
        .expect("test path fits");
    let style_directives = StyleDirectiveRegistry::built_ins();
    tokenize(
        source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        string_table,
        path_fork,
        crate::compiler_frontend::source::SourceId::COMPILATION_ROOT,
        span_builder,
    )
    .expect("tokenization should succeed")
}

fn cursor_at_head(tokens: &LexedSource, delimiter: TokenTag) -> TokenCursor<'_> {
    let range = tokens
        .tokens
        .full_range()
        .expect("test source must expose a checked token range");
    let mut cursor = tokens
        .tokens
        .cursor(range)
        .expect("test source must expose a canonical cursor");
    let open_index = (0..tokens.tokens.len())
        .find_map(|index| {
            let index = TokenIndex::try_from_index(index)?;
            let token = tokens.tokens.token(index).ok()?;
            (token.tag() == delimiter).then_some(index)
        })
        .expect("test source must contain the signature opener");
    cursor
        .set_position(open_index)
        .expect("test cursor must seek to the signature opener");
    cursor
}

fn parse_function_contract(source: &str) -> FunctionSignatureSyntax {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let token_stream = stream_positioned_at_open_bracket(
        source,
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let function_path: PathId = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_CURLY));
    parse_function_signature_syntax_with_evaluation(
        &mut declaration_cursor,
        &mut string_table,
        function_path,
        &mut path_fork,
        CallableEvaluation::Runtime,
        &mut Vec::new(),
    )
    .expect("the signature should parse")
}

fn parse_trait_contract(source: &str) -> FunctionSignatureSyntax {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let token_stream = stream_positioned_at_open_bracket(
        source,
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let method_path: PathId = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_CURLY));
    parse_trait_requirement_signature_syntax(
        &mut declaration_cursor,
        &mut string_table,
        method_path,
        &mut path_fork,
        &mut Vec::new(),
    )
    .expect("the trait requirement signature should parse")
}

#[test]
fn function_never_return_contract_is_a_whole_contract() {
    let signature = parse_function_contract("fn { ->\n !\n :");

    assert!(signature.parameters.is_empty());
    assert!(
        matches!(
            signature.return_contract,
            FunctionReturnContractSyntax::Never
        ),
        "`-> !` must not parse as an ordinary return list: {:?}",
        signature.return_contract
    );
}

#[test]
fn trait_requirement_never_return_contract_is_parsed_without_a_body() {
    let signature = parse_trait_contract("fn { -> !}");

    assert!(signature.parameters.is_empty());
    assert!(
        matches!(
            signature.return_contract,
            FunctionReturnContractSyntax::Never
        ),
        "`-> !` must not parse as an ordinary trait return list: {:?}",
        signature.return_contract
    );
}

#[test]
fn ordinary_function_returns_remain_an_ordinary_contract() {
    let signature = parse_function_contract("fn { -> String :");

    let FunctionReturnContractSyntax::Returns(return_slots) = signature.return_contract else {
        panic!("an authored type after `->` must remain an ordinary return contract");
    };
    assert_eq!(return_slots.len(), 1);
}

#[test]
fn no_arrow_function_has_an_empty_ordinary_contract() {
    let signature = parse_function_contract("fn {:");

    let FunctionReturnContractSyntax::Returns(return_slots) = signature.return_contract else {
        panic!("a signature without `->` must be an ordinary no-value contract");
    };
    assert!(return_slots.is_empty());
}

/// Malformed combinations are reported by the shared signature diagnostic family.
fn assert_never_cannot_combine(failure: HeaderParseFailure) {
    let draft = match failure {
        HeaderParseFailure::Diagnostic(diagnostic) => diagnostic,
        HeaderParseFailure::Infrastructure(error) => {
            panic!("malformed Never syntax must be a source diagnostic, got {error:?}")
        }
    };
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = diagnostics
        .first()
        .expect("the malformed Never signature should compact one diagnostic");
    assert_eq!(
        diagnostic.descriptor().code,
        "MOTH-RULE-0062",
        "malformed Never syntax must use the invalid function signature family",
    );
    let facts = diagnostic
        .family_view::<InvalidFunctionSignatureView>()
        .expect("malformed Never syntax must retain its signature facts");
    assert_eq!(
        facts.code,
        InvalidFunctionSignatureCode::NeverCannotCombine,
        "malformed Never syntax must report the targeted combination reason",
    );
}

#[test]
fn function_never_with_following_type_is_rejected() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let token_stream = stream_positioned_at_open_bracket(
        "fn { -> ! I32 :",
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let function_path: PathId = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_CURLY));
    let failure = parse_function_signature_syntax_with_evaluation(
        &mut declaration_cursor,
        &mut string_table,
        function_path,
        &mut path_fork,
        CallableEvaluation::Runtime,
        &mut Vec::new(),
    )
    .expect_err("a type after `-> !` must be rejected");
    assert_never_cannot_combine(failure);
}

#[test]
fn trait_never_with_optional_suffix_is_rejected() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let token_stream = stream_positioned_at_open_bracket(
        "fn { -> !?}",
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let method_path: PathId = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_CURLY));
    let failure = parse_trait_requirement_signature_syntax(
        &mut declaration_cursor,
        &mut string_table,
        method_path,
        &mut path_fork,
        &mut Vec::new(),
    )
    .expect_err("an optional suffix after `-> !` must be rejected");
    assert_never_cannot_combine(failure);
}

fn parse_callback_control(
    source: &str,
    strings: &mut StringTable,
    paths: &mut PathInternerFork,
    spans: &mut ExtendedSpanBuilder,
) -> Result<FunctionSignatureSyntax, HeaderParseFailure> {
    let tokens = stream_positioned_at_open_bracket(source, paths, strings, spans);
    let source_path = paths
        .try_intern_portable_path("test.moth", strings)
        .expect("test path fits");
    let mut cursor = DeclarationCursor::new(cursor_at_head(&tokens, TokenTag::OPEN_CURLY));
    parse_function_signature_syntax_with_evaluation(
        &mut cursor,
        strings,
        source_path,
        paths,
        CallableEvaluation::Runtime,
        &mut Vec::new(),
    )
}

fn callback(member: &SignatureMemberSyntax) -> &CallbackSlotSyntax {
    let SignatureMemberKind::Callback(slot) = &member.kind else {
        panic!("expected a retained callback, got {:?}", member.kind);
    };
    assert!(member.default.is_none());
    slot
}

#[test]
fn callback_slots_retain_nested_members_results_defaults_and_retention_spans() {
    let source = "host {\n    on_click {} into this,\n    format {text String -> String} into return,\n    action {\n        read {limit ~I32 = 2, -> !} into owner,\n        owner I32,\n        -> String, I32, Error!,\n    },\n    target I32, -> I32,\n: }";
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut spans = ExtendedSpanBuilder::new();
    let signature = parse_callback_control(source, &mut strings, &mut paths, &mut spans)
        .expect("valid callback heads");
    let source_text = |span: SourceSpan| {
        let range = span.resolve_with(spans.resolver_for(span.source()));
        &source[range.start() as usize..range.end() as usize]
    };
    let [click_member, format_member, action_member, target_member] =
        signature.parameters.as_slice()
    else {
        panic!("callback heads must not consume later parameters");
    };
    let click = callback(click_member);
    let format = callback(format_member);
    let action = callback(action_member);
    let read_member = &action.parameters[0];
    let read = callback(read_member);
    assert!(click.parameters.is_empty());
    assert!(
        matches!(&click.return_contract, FunctionReturnContractSyntax::Returns(slots) if slots.is_empty())
    );
    assert_eq!(format.parameters.len(), 1);
    assert!(
        matches!(&format.return_contract, FunctionReturnContractSyntax::Returns(slots) if slots.len() == 1)
    );
    assert!(matches!(
        read.return_contract,
        FunctionReturnContractSyntax::Never
    ));
    assert_eq!(read.parameters[0].value_mode, ValueMode::MutableOwned);
    assert!(matches!(
        read.parameters[0].default,
        Some(SignatureDefaultTokens::Range(_))
    ));
    assert!(paths.starts_with(read.parameters[0].id, read_member.id));
    assert!(paths.starts_with(read_member.id, action_member.id));
    assert!(
        matches!(&action.return_contract, FunctionReturnContractSyntax::Returns(slots)
        if slots.iter().map(|slot| slot.channel).eq([ReturnChannelSyntax::Success, ReturnChannelSyntax::Success, ReturnChannelSyntax::Error]))
    );
    assert!(action.retention.is_none());
    assert_eq!(
        strings.resolve(paths.component(target_member.id).unwrap()),
        "target"
    );
    assert_eq!(signature.ordinary_return_slots().len(), 1);
    for (slot, expected, spelling) in [
        (click, CallbackRetentionDestination::This, "this"),
        (format, CallbackRetentionDestination::Return, "return"),
        (
            read,
            CallbackRetentionDestination::Parameter(strings.intern("owner")),
            "owner",
        ),
    ] {
        let retention = slot
            .retention
            .expect("callback retention is retained on its receiving slot");
        assert_eq!(retention.destination, expected);
        assert_eq!(source_text(retention.keyword_span), "into");
        assert_eq!(source_text(retention.destination_span), spelling);
        assert_eq!(source_text(slot.opening), "{");
        assert_eq!(source_text(slot.closing), "}");
    }
}

#[test]
fn callback_slots_reject_non_member_positions_suffixes_and_bodies() {
    for (source, token, code) in [
        ("f {cb {} = 1: }", "=", "MOTH-SYNTAX-0002"),
        ("f {cb {}?: }", "?", "MOTH-SYNTAX-0002"),
        ("f {value [{}]: }", "{", "MOTH-SYNTAX-0014"),
        ("f {value [{} = I32]: }", "{", "MOTH-SYNTAX-0014"),
        ("f {value [I32 = {}]: }", "{", "MOTH-SYNTAX-0014"),
        ("f {value Box of {}: }", "{", "MOTH-SYNTAX-0014"),
        ("f {-> {}: }", "{", "MOTH-SYNTAX-0014"),
        ("f {cb {x I32:} : }", ":", "MOTH-SYNTAX-0002"),
        ("f {cb {x I32 = 2:} : }", ":", "MOTH-SYNTAX-0002"),
        ("f {cb {}\n later I32: }", "later", "MOTH-SYNTAX-0001"),
        ("f {cb {}, into return: }", "into", "MOTH-RULE-0039"),
        ("f {value I32 into return: }", "into", "MOTH-SYNTAX-0002"),
        ("f {cb {} into : }", ":", "MOTH-SYNTAX-0002"),
        ("f {cb {x I32 I32}: }", "I32", "MOTH-RULE-0028"),
        ("f {cb {-> I32:} : }", ":", "MOTH-SYNTAX-0002"),
        ("f {cb {-> !:} : }", ":", "MOTH-SYNTAX-0002"),
        ("f {cb {-> !,} : }", ",", "MOTH-RULE-0062"),
    ] {
        let mut strings = StringTable::new();
        let mut paths = PathInternerFork::empty();
        let mut spans = ExtendedSpanBuilder::new();
        let Err(HeaderParseFailure::Diagnostic(draft)) =
            parse_callback_control(source, &mut strings, &mut paths, &mut spans)
        else {
            panic!("expected callback syntax diagnostic: {source}");
        };
        let span = draft.primary_span().expect("authored invalid token");
        let range = span.resolve_with(spans.resolver_for(span.source()));
        assert_eq!(
            &source[range.start() as usize..range.end() as usize],
            token,
            "{source}"
        );
        if token == "{" {
            let type_opener = source.match_indices('{').nth(1).unwrap().0;
            assert_eq!(range.start() as usize, type_opener, "{source}");
        }
        let diagnostics = compact_bag_for_test(DiagnosticBag::from(draft), None);
        let diagnostic = diagnostics.first().expect("one authored syntax diagnostic");
        assert_eq!(diagnostic.descriptor().code, code, "{source}");
        if code == "MOTH-RULE-0028" {
            assert_eq!(
                diagnostic.reason_key(),
                Some("invalid_signature_member.expected_head_member_boundary")
            );
            assert_eq!(range.start() as usize, source.rfind(token).unwrap());
            let guidance =
                terminal::format_guidance_view(diagnostic, DiagnosticRenderContext::new(&strings));
            assert!(guidance.iter().any(|line| {
                line.contains("Expected `,`, `->` or `}` after the parameter or receiver.")
            }));
        }
    }
}

#[test]
fn callback_slot_cannot_be_a_type_alias_target() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut spans = ExtendedSpanBuilder::new();
    let source = "Handler as {}";
    let tokens = stream_positioned_at_open_bracket(source, &mut paths, &mut strings, &mut spans);
    let mut cursor = DeclarationCursor::new(cursor_at_head(&tokens, TokenTag::OPEN_CURLY));
    let Err(HeaderParseFailure::Diagnostic(draft)) = parse_type_annotation_cursor(
        &mut cursor,
        TypeAnnotationContext::TypeAliasTarget,
        &mut strings,
        TypeLineBreaks::Significant,
    ) else {
        panic!("a callback is not a type alias target");
    };
    let span = draft.primary_span().expect("authored brace");
    let range = span.resolve_with(spans.resolver_for(span.source()));
    assert_eq!(range.start() as usize, source.find('{').unwrap());
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(draft), None);
    assert_eq!(
        diagnostics.first().unwrap().descriptor().code,
        "MOTH-SYNTAX-0014"
    );
}

#[test]
fn callback_missing_closer_labels_the_innermost_callback_opener() {
    let source = "f {outer {inner {-> I32";
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut spans = ExtendedSpanBuilder::new();
    let Err(HeaderParseFailure::Diagnostic(draft)) =
        parse_callback_control(source, &mut strings, &mut paths, &mut spans)
    else {
        panic!("truncated callback must report a source diagnostic");
    };
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = diagnostics.first().expect("missing closer diagnostic");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0017");
    let expected = source.rfind('{').unwrap();
    assert!(diagnostic.durable_labels().any(|label| match label.site {
        SiteRef::Local(span) =>
            span.resolve_with(spans.resolver_for(span.source())).start() as usize == expected,
        _ => false,
    }));
}

#[test]
fn callback_nesting_limit_rejects_the_first_excess_opener() {
    for count in [32, 33] {
        let source = format!("f {{{}{}: }}", "cb {".repeat(count), "}".repeat(count));
        let mut strings = StringTable::new();
        let mut paths = PathInternerFork::empty();
        let mut spans = ExtendedSpanBuilder::new();
        let result = parse_callback_control(&source, &mut strings, &mut paths, &mut spans);
        if count == 32 {
            assert!(result.is_ok(), "the last admitted nesting level parses");
        } else {
            let Err(HeaderParseFailure::Diagnostic(draft)) = result else {
                panic!("excessive nesting must diagnose");
            };
            let span = draft.primary_span().expect("excessive opener span");
            assert_eq!(
                span.resolve_with(spans.resolver_for(span.source())).start() as usize,
                source.rfind('{').unwrap()
            );
            let diagnostics = compact_bag_for_test(DiagnosticBag::from(draft), None);
            assert_eq!(
                diagnostics.first().unwrap().descriptor().code,
                "MOTH-RULE-0028"
            );
        }
    }
}

#[test]
fn callback_default_keeps_group_closer_and_catch_capture_pipes() {
    let signature = parse_function_contract(
        "f {callback {x I32 = (cast \"4\") catch |failure| {\n then 4\n }, extra String = [:text]}, later I32: }",
    );
    let slot = callback(&signature.parameters[0]);
    assert_eq!(slot.parameters.len(), 2);
    assert!(
        slot.parameters
            .iter()
            .all(|parameter| parameter.default.is_some())
    );
    assert_eq!(signature.parameters.len(), 2);
}

/// The constraints one head requires, in declaration order of the enum.
fn declared(required: &RequiredConstraints) -> Vec<ExecutionConstraint> {
    ExecutionConstraint::ALL
        .into_iter()
        .filter(|constraint| required.span(*constraint).is_some())
        .collect()
}

#[test]
fn a_constraint_prefix_accepts_every_head_layout() {
    use ExecutionConstraint::{NotFail, NotUseFastMath};

    for (head, constraints, parameters) in [
        ("{must NOT_FAIL: }", &[NotFail][..], 0),
        ("{must NOT_FAIL,: }", &[NotFail], 0),
        ("{must NOT_FAIL -> I32: }", &[NotFail], 0),
        ("{must NOT_FAIL, -> I32: }", &[NotFail], 0),
        ("{must NOT_FAIL, value I32: }", &[NotFail], 1),
        (
            "{must NOT_FAIL, must NOT_USE_FAST_MATH, left I32, right I32 -> I32: }",
            &[NotUseFastMath, NotFail],
            2,
        ),
        (
            "{\n    must NOT_USE_FAST_MATH,\n    must NOT_FAIL,\n    value I32,\n    -> I32\n: }",
            &[NotUseFastMath, NotFail],
            1,
        ),
        (
            "{\n    must\n        NOT_FAIL\n    ,\n    -> I32\n: }",
            &[NotFail],
            0,
        ),
        ("{\n    value I32,\n: }", &[], 1),
    ] {
        let signature = parse_function_contract(&format!("run {head}"));
        assert_eq!(declared(&signature.constraints), constraints, "{head}");
        assert_eq!(signature.parameters.len(), parameters, "{head}");
    }
}

#[test]
fn nested_callback_heads_keep_their_own_constraints() {
    use ExecutionConstraint::{NotFail, NotUseFastMath};

    let source = "host {\n    must NOT_FAIL,\n    action {must NOT_USE_FAST_MATH, read {must NOT_FAIL} -> I32},\n    done {}\n: }";
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut spans = ExtendedSpanBuilder::new();
    let signature = parse_callback_control(source, &mut strings, &mut paths, &mut spans)
        .expect("valid constrained callback heads");
    let [action, done] = signature.parameters.as_slice() else {
        panic!("a callback constraint must not consume later parameters");
    };
    let action = callback(action);
    assert_eq!(declared(&signature.constraints), [NotFail]);
    assert_eq!(declared(&action.constraints), [NotUseFastMath]);
    assert_eq!(
        declared(&callback(&action.parameters[0]).constraints),
        [NotFail]
    );
    assert!(callback(done).constraints.is_empty());
}

#[test]
fn head_constraint_mistakes_share_one_family_across_callables_and_closures() {
    // Each head is written for a function, a callback signature, a trait requirement and a closure
    // literal. The last column says whether the closure grammar can spell it.
    let run = |head: &str| format!("run {{{head}: }}\n");
    let callback = |head: &str| format!("run {{action {{{head}}}: }}\n");
    let requirement = |head: &str| format!("SAFE = {{\n    run {{{head}}}\n}}\n");
    let closure =
        |head: &str| format!("apply {{value I32: }}\nrun {{:\n    apply({{{head}: return}})\n}}\n");
    for (head, reason, site, in_closure) in [
        ("must", "name_expected", "must", true),
        ("must 1", "name_expected", "must", true),
        (
            "must NOT_CRASH",
            "unknown_constraint",
            "must NOT_CRASH",
            true,
        ),
        (
            "must NOT_CRASH, value I32",
            "unknown_constraint",
            "must NOT_CRASH",
            false,
        ),
        (
            "item I32, must NOT_FAIL",
            "after_parameters",
            "must NOT_FAIL",
            false,
        ),
        (
            "item I32 must NOT_FAIL",
            "after_parameters",
            "must NOT_FAIL",
            false,
        ),
        (
            "item Box of I32, must NOT_FAIL",
            "after_parameters",
            "must NOT_FAIL",
            false,
        ),
        (
            "item Box of I32 must NOT_FAIL",
            "after_parameters",
            "must NOT_FAIL",
            false,
        ),
        (
            "-> Box of I32, must NOT_FAIL",
            "after_parameters",
            "must NOT_FAIL",
            false,
        ),
        (
            "-> Box of I32 must NOT_FAIL",
            "after_parameters",
            "must NOT_FAIL",
            false,
        ),
        (
            "-> I32, must NOT_FAIL",
            "after_parameters",
            "must NOT_FAIL",
            false,
        ),
    ] {
        let mut sources = vec![run(head), callback(head), requirement(head)];
        if in_closure {
            sources.push(closure(head));
        }
        for source in sources {
            assert_head_constraint_rejected(&source, reason, LayoutSite::first(site));
        }
    }
    assert_head_constraint_rejected(
        &run("item I32 = 3 must NOT_FAIL"),
        "after_parameters",
        LayoutSite::first("must NOT_FAIL"),
    );
    for head in ["item, must NOT_FAIL", "item must NOT_FAIL"] {
        assert_head_constraint_rejected(
            &closure(head),
            "after_parameters",
            LayoutSite::first("must NOT_FAIL"),
        );
    }

    let repeated = "must NOT_FAIL, must NOT_USE_FAST_MATH, must NOT_FAIL";
    for source in [
        run(repeated),
        callback(repeated),
        requirement(repeated),
        closure(repeated),
    ] {
        let labels = assert_head_constraint_rejected(
            &source,
            "duplicate",
            LayoutSite::nth("must NOT_FAIL", 1),
        );
        assert_eq!(
            labels,
            [Some(LayoutSite::first("must NOT_FAIL").span_in(&source))],
            "{source}"
        );
    }

    assert_head_constraint_rejected(
        "square #{must NOT_FAIL, value I32 -> I32:\n    return value\n}\n",
        "compile_time_target",
        LayoutSite::first("must NOT_FAIL"),
    );
}

/// Assert one rejected head constraint and return the spans of its other labels.
fn assert_head_constraint_rejected(
    source: &str,
    reason: &str,
    site: LayoutSite<'_>,
) -> Vec<Option<SourceSpan>> {
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0093",
        Some(&format!("invalid_constraint_use.{reason}")),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(site.span_in(source)),
        "{source}"
    );
    ast_error_label_spans(diagnostic)
}

#[test]
fn a_missing_comma_after_a_head_constraint_is_an_ordinary_token_error() {
    for source in [
        "run {must NOT_FAIL value I32: }\n",
        "run {must NOT_FAIL must NOT_USE_FAST_MATH: }\n",
        "run {action {must NOT_FAIL value I32}: }\n",
        "apply {value I32: }\nrun {:\n    apply({must NOT_FAIL item: return})\n}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0001", None);
    }
}

#[test]
fn suspension_constraints_defer_on_every_head_and_trait() {
    for source in [
        "run {must NOT_SUSPEND: }\n",
        "same type T {must NOT_SUSPEND, value T -> T:\n    return value\n}\n",
        "run {action {must NOT_SUSPEND}: }\n",
        "SAFE = {\n    must NOT_SUSPEND,\n    run {This}\n}\n",
        "SAFE = {\n    must NOT_FAIL,\n    run {must NOT_SUSPEND, This}\n}\n",
        "apply {value I32: }\nrun {:\n    apply({must NOT_SUSPEND, item: return})\n}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-DEFERRED-0001",
            Some("deferred_feature.not_suspend_constraint"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first("must NOT_SUSPEND").span_in(source)),
            "{source}"
        );
    }
}

#[test]
fn constrained_closure_literals_reach_the_callback_deferral() {
    for head in [
        "must NOT_FAIL",
        "must NOT_FAIL,",
        "\n        must NOT_FAIL,\n        must NOT_USE_FAST_MATH,\n        first,\n        second,\n    ",
        "first, second",
    ] {
        let source = format!("apply {{value I32: }}\nrun {{:\n    apply({{{head}: return}})\n}}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-DEFERRED-0001",
            Some("deferred_feature.callback_slot"),
        );
    }
}
