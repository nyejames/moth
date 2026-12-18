//! Whole `-> !` return-contract syntax tests for the shared signature parser.
//!
//! WHAT: verifies that a bare `!` immediately after `->` becomes `Never` for both a function
//!       body signature and a bodyless trait requirement, preserving the `!` source span.
//! WHY: the signature shell is the only syntax owner allowed to consume a bare `!`; every later
//!       layer must receive the whole-contract enum instead of re-deriving Never from slots.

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
use crate::compiler_frontend::headers::HeaderParseFailure;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceSpan};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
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
    let mut warnings = DiagnosticBag::new();
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_CURLY));
    parse_function_signature_syntax_with_evaluation(
        &mut declaration_cursor,
        &mut warnings,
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
    let mut warnings = DiagnosticBag::new();
    let mut declaration_cursor = DeclarationCursor::new(cursor_at_head(
        &token_stream,
        TokenTag::TYPE_PARAMETER_BRACKET,
    ));
    parse_trait_requirement_signature_syntax(
        &mut declaration_cursor,
        &mut warnings,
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
    let signature = parse_trait_contract("fn || -> !");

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
    let mut warnings = DiagnosticBag::new();
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_CURLY));
    let failure = parse_function_signature_syntax_with_evaluation(
        &mut declaration_cursor,
        &mut warnings,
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
        "fn || -> !?",
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let method_path: PathId = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let mut warnings = DiagnosticBag::new();
    let mut declaration_cursor = DeclarationCursor::new(cursor_at_head(
        &token_stream,
        TokenTag::TYPE_PARAMETER_BRACKET,
    ));
    let failure = parse_trait_requirement_signature_syntax(
        &mut declaration_cursor,
        &mut warnings,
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
        &mut DiagnosticBag::new(),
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
    let source = "host {\n    on_click {} into this,\n    format {text String -> String} into return,\n    action {\n        read {limit ~I32 = 2, -> !} into owner,\n        owner I32,\n        -> String, I32, Error!,\n    },\n    into I32, -> I32,\n: }";
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut spans = ExtendedSpanBuilder::new();
    let signature = parse_callback_control(source, &mut strings, &mut paths, &mut spans)
        .expect("valid callback heads");
    let source_text = |span: SourceSpan| {
        let range = span.resolve_with(spans.resolver_for(span.source()));
        &source[range.start() as usize..range.end() as usize]
    };
    let [click_member, format_member, action_member, into_member] = signature.parameters.as_slice()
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
        strings.resolve(paths.component(into_member.id).unwrap()),
        "into"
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
        ("f {cb {}, into return: }", "return", "MOTH-SYNTAX-0014"),
        ("f {value I32 into return: }", "into", "MOTH-SYNTAX-0001"),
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
                Some("invalid_signature_member.expected_callback_member_boundary")
            );
            assert_eq!(range.start() as usize, source.rfind(token).unwrap());
            let guidance =
                terminal::format_guidance_view(diagnostic, DiagnosticRenderContext::new(&strings));
            assert!(guidance.iter().any(|line| {
                line.contains("Expected `,`, `->` or `}` after the callback parameter.")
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
        "f {callback {x I32 = (cast \"4\") catch |failure|:\n then 4\n , extra String = [:text]}, later I32: }",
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
