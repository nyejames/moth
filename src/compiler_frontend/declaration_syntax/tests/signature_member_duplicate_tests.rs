//! Focused member-name tests for braced callable heads and pipe-delimited shells.
//!
//! WHAT: verifies that duplicate function parameters, struct fields, choice payload fields
//! and trait-requirement parameters are rejected with `DuplicateDeclaration`
//! (`MOTH-RULE-0002`), and that reserved words in member position are rejected with
//! `ReservedNameCollision` (`MOTH-RULE-0039`), before any HIR or infrastructure invariant
//! can fire.
//! WHY: the shared parser is the single owner of member-name uniqueness and name-position
//! validation. Function-, struct- and choice-specific validators would duplicate that ownership.

use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::{
    DuplicateDeclarationView, ReservedNameCollisionView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateStructureCode, InvalidTemplateStructureView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::UnexpectedEndOfFileView;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::render::{DiagnosticRenderContext, terminal};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticCategory, ReservedNameOwner,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::declaration_syntax::DeclarationCursor;
use crate::compiler_frontend::declaration_syntax::custom_type::parse_custom_type_shell;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    parse_function_signature_syntax_with_evaluation, parse_trait_requirement_signature_syntax,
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

fn tokenize_signature_source(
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

fn duplicate_member_spans(
    token_stream: &LexedSource,
    string_table: &mut StringTable,
    expected_name: &str,
) -> (SourceSpan, SourceSpan) {
    let name = string_table.intern(expected_name);
    let spans = (0..token_stream.tokens.len())
        .filter_map(|index| {
            let index = TokenIndex::try_from_index(index)?;
            let token = token_stream.tokens.token(index).ok()?;
            (token.tag() == TokenTag::SYMBOL && token.string_id() == Some(name))
                .then_some(SourceSpan::new(token_stream.file_id, token.span()))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        spans.len(),
        2,
        "test source should contain exactly two `{expected_name}` members",
    );
    (spans[0], spans[1])
}

fn owner_path(path_fork: &mut PathInternerFork, string_table: &mut StringTable) -> PathId {
    path_fork
        .try_intern_portable_path("test.moth", string_table)
        .expect("test path fits")
}

/// Asserts `error` is the shared-parser duplicate-member diagnostic for `expected_name`:
/// stable `MOTH-RULE-0002` kind, current member primary, first member secondary, and the
/// scope-neutral rendered message.
fn assert_shared_duplicate_diagnostic(
    failure: HeaderParseFailure,
    string_table: &StringTable,
    expected_name: &str,
    expected_first_span: SourceSpan,
    expected_duplicate_span: SourceSpan,
) {
    let draft = match failure {
        HeaderParseFailure::Diagnostic(diagnostic) => diagnostic,
        HeaderParseFailure::Infrastructure(error) => {
            panic!("duplicate-member parser infrastructure failure: {error:?}")
        }
    };
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = diagnostics
        .first()
        .expect("duplicate-member diagnostic should compact");
    assert_eq!(
        diagnostic.category(),
        DiagnosticCategory::Rule,
        "duplicate members must use the Rule diagnostic category",
    );
    assert_eq!(
        diagnostic.descriptor().code,
        "MOTH-RULE-0002",
        "duplicate members must use MOTH-RULE-0002 DuplicateDeclaration",
    );

    let facts = diagnostic
        .family_view::<DuplicateDeclarationView>()
        .expect("duplicate members must retain DuplicateDeclaration facts");
    assert_eq!(string_table.resolve(facts.name), expected_name);

    let primary_span = match diagnostic.primary_site() {
        SiteRef::Local(span) => span,
        site => panic!("duplicate member primary must be local, got {site:?}"),
    };
    assert_eq!(
        primary_span, expected_duplicate_span,
        "duplicate member must be the primary exact source span",
    );
    let labels = diagnostic.durable_labels().collect::<Vec<_>>();
    assert_eq!(
        labels.len(),
        1,
        "only the secondary (first) member label remains",
    );
    let secondary = labels[0];
    let secondary_span = match secondary.site {
        SiteRef::Local(span) => span,
        site => panic!("previous-declaration label must be local, got {site:?}"),
    };
    assert!(secondary.spanned);
    assert_eq!(
        secondary_span, expected_first_span,
        "secondary label must retain the first member's exact source span",
    );
    assert_ne!(
        primary_span, secondary_span,
        "primary and secondary member spans must differ",
    );
    assert!(matches!(
        secondary.message,
        DurableLabelMessage::PreviousDeclaration
    ));

    let render_context = DiagnosticRenderContext::new(string_table);
    let guidance = terminal::format_guidance_view(diagnostic, render_context);
    let expected_fragment = format!(
        "Cannot declare '{expected_name}' because that name is already visible in this scope"
    );
    assert!(
        guidance
            .iter()
            .any(|line| line.contains(&expected_fragment)),
        "expected scope-neutral duplicate message, got {guidance:?}",
    );
}

#[test]
fn duplicate_function_parameters_rejected_by_shared_parser() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let token_stream = tokenize_signature_source(
        "fn { value I32, value I32   -> I32 :",
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let function_path = owner_path(&mut path_fork, &mut string_table);
    let mut warnings = DiagnosticBag::new();
    let (expected_first_span, expected_duplicate_span) =
        duplicate_member_spans(&token_stream, &mut string_table, "value");
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_CURLY));
    let error = parse_function_signature_syntax_with_evaluation(
        &mut declaration_cursor,
        &mut warnings,
        &mut string_table,
        function_path,
        &mut path_fork,
        CallableEvaluation::Runtime,
        &mut Vec::new(),
    )
    .expect_err("duplicate function parameters must be rejected by the shared parser");

    assert_shared_duplicate_diagnostic(
        error,
        &string_table,
        "value",
        expected_first_span,
        expected_duplicate_span,
    );
}

#[test]
fn duplicate_struct_fields_rejected_by_shared_parser() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let token_stream = tokenize_signature_source(
        "(value I32, value I32)",
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let struct_path = owner_path(&mut path_fork, &mut string_table);
    let mut warnings = DiagnosticBag::new();
    let (expected_first_span, expected_duplicate_span) =
        duplicate_member_spans(&token_stream, &mut string_table, "value");
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_PARENTHESIS));
    let error = parse_custom_type_shell(
        &mut declaration_cursor,
        &mut string_table,
        &mut warnings,
        struct_path,
        &mut path_fork,
        &mut Vec::new(),
    )
    .expect_err("duplicate struct fields must be rejected by the shared parser");

    assert_shared_duplicate_diagnostic(
        error,
        &string_table,
        "value",
        expected_first_span,
        expected_duplicate_span,
    );
}

#[test]
fn duplicate_choice_payload_fields_rejected_by_shared_parser() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let token_stream = tokenize_signature_source(
        "(: Failed = (message String, message I32))",
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let choice_path = owner_path(&mut path_fork, &mut string_table);
    let mut warnings = DiagnosticBag::new();
    let (expected_first_span, expected_duplicate_span) =
        duplicate_member_spans(&token_stream, &mut string_table, "message");
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_PARENTHESIS));
    let error = parse_custom_type_shell(
        &mut declaration_cursor,
        &mut string_table,
        &mut warnings,
        choice_path,
        &mut path_fork,
        &mut Vec::new(),
    )
    .expect_err("duplicate choice payload fields must be rejected by the shared parser");

    assert_shared_duplicate_diagnostic(
        error,
        &string_table,
        "message",
        expected_first_span,
        expected_duplicate_span,
    );
}

#[test]
fn duplicate_trait_requirement_parameters_rejected_by_shared_parser() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let token_stream = tokenize_signature_source(
        "{ This, value I32, value I32 -> I32 }",
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let method_path = owner_path(&mut path_fork, &mut string_table);
    let mut warnings = DiagnosticBag::new();
    let (expected_first_span, expected_duplicate_span) =
        duplicate_member_spans(&token_stream, &mut string_table, "value");
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_CURLY));
    let error = parse_trait_requirement_signature_syntax(
        &mut declaration_cursor,
        &mut warnings,
        &mut string_table,
        method_path,
        &mut path_fork,
        &mut Vec::new(),
    )
    .expect_err("duplicate trait-requirement parameters must be rejected by the shared parser");

    assert_shared_duplicate_diagnostic(
        error,
        &string_table,
        "value",
        expected_first_span,
        expected_duplicate_span,
    );
}

#[test]
fn distinct_members_parse_successfully_through_shared_parser() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let token_stream = tokenize_signature_source(
        "(first I32, second String)",
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let struct_path = owner_path(&mut path_fork, &mut string_table);
    let mut warnings = DiagnosticBag::new();
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_PARENTHESIS));
    let fields = parse_custom_type_shell(
        &mut declaration_cursor,
        &mut string_table,
        &mut warnings,
        struct_path,
        &mut path_fork,
        &mut Vec::new(),
    )
    .expect("distinct member names must parse successfully")
    .fields;

    assert_eq!(fields.len(), 2, "both distinct members must be retained");
    assert_eq!(
        string_table.resolve(
            path_fork
                .component(fields[0].id)
                .expect("first field has a name"),
        ),
        "first",
    );
    assert_eq!(
        string_table.resolve(
            path_fork
                .component(fields[1].id)
                .expect("second field has a name"),
        ),
        "second",
    );
}

#[test]
fn generic_field_arguments_and_following_inline_members_keep_their_boundaries() {
    use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
    use crate::compiler_frontend::declaration_syntax::signature_members::SignatureMemberKind;

    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut spans = ExtendedSpanBuilder::new();
    let tokens = tokenize_signature_source(
        "(pair Pair of I32, Label = (default_pair), one Box of I32, child = (value I32), : Selected = (payload Pair of I32, Label = (default_pair), other Box of I32, nested = (value I32)))",
        &mut paths,
        &mut strings,
        &mut spans,
    );
    let owner = owner_path(&mut paths, &mut strings);
    let mut cursor = DeclarationCursor::new(cursor_at_head(&tokens, TokenTag::OPEN_PARENTHESIS));
    let custom = parse_custom_type_shell(
        &mut cursor,
        &mut strings,
        &mut DiagnosticBag::new(),
        owner,
        &mut paths,
        &mut Vec::new(),
    )
    .expect("generic field types and inline children must parse");

    for fields in [&custom.fields, &custom.variants[0].fields] {
        assert_eq!(fields.len(), 3);
        let SignatureMemberKind::DeclaredType(ParsedTypeRef::Applied { arguments, .. }) =
            &fields[0].kind
        else {
            panic!("first field must retain its applied type");
        };
        assert_eq!(arguments.len(), 2);
        let ParsedTypeRef::Named { name, .. } = &arguments[1] else {
            panic!("last generic argument must be the named type");
        };
        assert_eq!(strings.resolve(*name), "Label");
        assert!(fields[0].default.is_some());
        let SignatureMemberKind::DeclaredType(ParsedTypeRef::Applied { arguments, .. }) =
            &fields[1].kind
        else {
            panic!("second field must retain its applied type");
        };
        assert_eq!(arguments.len(), 1);
        assert!(matches!(&fields[2].kind, SignatureMemberKind::Inline(_)));
    }
}

#[test]
fn custom_type_mixed_fields_variants_and_nested_children() {
    use crate::compiler_frontend::declaration_syntax::signature_members::SignatureMemberKind;

    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut spans = ExtendedSpanBuilder::new();
    let tokens = tokenize_signature_source(
        "(common I32 = 1, child = (: Ready, Busy), callback {value I32}, : Hit = (payload I32 = 2), Miss,)",
        &mut paths,
        &mut strings,
        &mut spans,
    );
    let owner = owner_path(&mut paths, &mut strings);
    let mut cursor = DeclarationCursor::new(cursor_at_head(&tokens, TokenTag::OPEN_PARENTHESIS));
    let custom = parse_custom_type_shell(
        &mut cursor,
        &mut strings,
        &mut DiagnosticBag::new(),
        owner,
        &mut paths,
        &mut Vec::new(),
    )
    .expect("mixed custom type should parse");
    assert_eq!(custom.fields.len(), 3);
    assert_eq!(custom.variants.len(), 2);
    assert!(custom.fields[0].default.is_some());
    let SignatureMemberKind::Inline(child) = &custom.fields[1].kind else {
        panic!("child must retain its own custom type");
    };
    assert_eq!(child.variants.len(), 2);
    assert!(matches!(
        &custom.fields[2].kind,
        SignatureMemberKind::Callback(_)
    ));
    assert!(custom.variants[0].fields[0].default.is_some());
    assert!(custom.variants[1].fields.is_empty());

    let common_name = strings.intern("common");
    let expected_common = paths
        .try_intern_child(owner, common_name)
        .expect("common path fits");
    assert_eq!(custom.fields[0].id, expected_common);
    let namespace = paths
        .try_intern_child(owner, strings.intern("::"))
        .expect("payload namespace");
    let variant = paths
        .try_intern_child(namespace, custom.variants[0].id)
        .expect("variant path fits");
    let payload_name = strings.intern("payload");
    let expected_payload = paths
        .try_intern_child(variant, payload_name)
        .expect("payload path fits");
    assert_eq!(custom.variants[0].fields[0].id, expected_payload);
}

#[test]
fn custom_type_rejects_invalid_sections_collisions_and_retired_fields() {
    for source in [
        "(:)",
        "(: Ready = ())",
        "(: Ready = (: Nested))",
        "(x I32 : Ready = (x I32))",
        "(x ~I32)",
        "(x = 1)",
        "(x I32 y I32)",
        "(: Ready Busy)",
        "(x I32 |)",
    ] {
        let mut strings = StringTable::new();
        let mut paths = PathInternerFork::empty();
        let mut spans = ExtendedSpanBuilder::new();
        let tokens = tokenize_signature_source(source, &mut paths, &mut strings, &mut spans);
        let owner = owner_path(&mut paths, &mut strings);
        let mut cursor =
            DeclarationCursor::new(cursor_at_head(&tokens, TokenTag::OPEN_PARENTHESIS));
        let result = parse_custom_type_shell(
            &mut cursor,
            &mut strings,
            &mut DiagnosticBag::new(),
            owner,
            &mut paths,
            &mut Vec::new(),
        );
        assert!(
            matches!(result, Err(HeaderParseFailure::Diagnostic(_))),
            "must diagnose {source}"
        );
    }
}

#[test]
fn unclosed_inline_custom_type_labels_its_own_opener() {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut spans = ExtendedSpanBuilder::new();
    let tokens =
        tokenize_signature_source("(child = (value I32", &mut paths, &mut strings, &mut spans);
    let openers = (0..tokens.tokens.len())
        .filter_map(|index| {
            let token = tokens
                .tokens
                .token(TokenIndex::try_from_index(index)?)
                .ok()?;
            (token.tag() == TokenTag::OPEN_PARENTHESIS)
                .then_some(SourceSpan::new(tokens.file_id, token.span()))
        })
        .collect::<Vec<_>>();
    let owner = owner_path(&mut paths, &mut strings);
    let mut cursor = DeclarationCursor::new(cursor_at_head(&tokens, TokenTag::OPEN_PARENTHESIS));
    let error = parse_custom_type_shell(
        &mut cursor,
        &mut strings,
        &mut DiagnosticBag::new(),
        owner,
        &mut paths,
        &mut Vec::new(),
    )
    .expect_err("unclosed child must diagnose");
    let HeaderParseFailure::Diagnostic(draft) = error else {
        panic!("unclosed child must not be an infrastructure failure");
    };
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = diagnostics.first().expect("diagnostic is retained");
    let labels = diagnostic.durable_labels().collect::<Vec<_>>();
    assert_eq!(labels.len(), 1);
    assert!(matches!(
        labels[0].message,
        DurableLabelMessage::UnclosedDelimiterStartsHere
    ));
    assert!(matches!(labels[0].site, SiteRef::Local(span) if span == openers[1]));
}

#[test]
fn inline_custom_type_nesting_limit_is_bounded() {
    for (wrappers, accepted) in [(31, true), (32, false), (128, false)] {
        let mut source = String::new();
        for _ in 0..wrappers {
            source.push_str("(child = ");
        }
        source.push_str("()");
        for _ in 0..wrappers {
            source.push(')');
        }
        let mut strings = StringTable::new();
        let mut paths = PathInternerFork::empty();
        let mut spans = ExtendedSpanBuilder::new();
        let tokens = tokenize_signature_source(&source, &mut paths, &mut strings, &mut spans);
        let owner = owner_path(&mut paths, &mut strings);
        let mut cursor =
            DeclarationCursor::new(cursor_at_head(&tokens, TokenTag::OPEN_PARENTHESIS));
        let result = parse_custom_type_shell(
            &mut cursor,
            &mut strings,
            &mut DiagnosticBag::new(),
            owner,
            &mut paths,
            &mut Vec::new(),
        );
        if accepted {
            assert!(result.is_ok(), "depth at the limit must be accepted");
        } else {
            assert!(
                matches!(result, Err(HeaderParseFailure::Diagnostic(_))),
                "depth above the limit must diagnose"
            );
        }
    }
}

fn token_span_with_tag(token_stream: &LexedSource, tag: TokenTag) -> SourceSpan {
    (0..token_stream.tokens.len())
        .find_map(|index| {
            let index = TokenIndex::try_from_index(index)?;
            let token = token_stream.tokens.token(index).ok()?;
            (token.tag() == tag).then_some(SourceSpan::new(token_stream.file_id, token.span()))
        })
        .unwrap_or_else(|| panic!("test source should contain a {tag:?} token"))
}

#[test]
fn parameter_default_unclosed_template_uses_missing_closing_bracket() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let token_stream = tokenize_signature_source(
        "fn {prefix String = [: hi",
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let opening_span = token_span_with_tag(&token_stream, TokenTag::TEMPLATE_HEAD);
    let eof_span = token_span_with_tag(&token_stream, TokenTag::EOF);
    let function_path = owner_path(&mut path_fork, &mut string_table);
    let mut warnings = DiagnosticBag::new();
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_CURLY));

    let error = parse_function_signature_syntax_with_evaluation(
        &mut declaration_cursor,
        &mut warnings,
        &mut string_table,
        function_path,
        &mut path_fork,
        CallableEvaluation::Runtime,
        &mut Vec::new(),
    )
    .expect_err("an unclosed template default must fail signature parsing");

    let draft = match error {
        HeaderParseFailure::Diagnostic(diagnostic) => diagnostic,
        HeaderParseFailure::Infrastructure(error) => {
            panic!("unclosed-default parser infrastructure failure: {error:?}")
        }
    };
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = diagnostics
        .first()
        .expect("unclosed default diagnostic should compact");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0022");
    let facts = diagnostic
        .family_view::<InvalidTemplateStructureView>()
        .expect("unclosed default should retain template-structure facts");
    assert_eq!(
        facts.reason,
        InvalidTemplateStructureCode::MissingClosingBracket
    );
    assert_eq!(
        match diagnostic.primary_site() {
            SiteRef::Local(span) => span,
            site => panic!("unclosed-default primary must be local, got {site:?}"),
        },
        eof_span,
        "the missing bracket must point at EOF"
    );
    let labels = diagnostic.durable_labels().collect::<Vec<_>>();
    assert_eq!(labels.len(), 1, "the opening bracket should carry a label");
    assert!(matches!(
        labels[0].message,
        DurableLabelMessage::TemplateStartsHere
    ));
    assert_eq!(
        match labels[0].site {
            SiteRef::Local(span) => span,
            site => panic!("opening-bracket label must be local, got {site:?}"),
        },
        opening_span,
        "the label must point at the parameter default's opening bracket"
    );
}

#[test]
fn parameter_default_unclosed_parenthesis_reports_expected_delimiter() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let token_stream = tokenize_signature_source(
        "fn {prefix String = [(1 + 2",
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let eof_span = token_span_with_tag(&token_stream, TokenTag::EOF);
    let function_path = owner_path(&mut path_fork, &mut string_table);
    let mut warnings = DiagnosticBag::new();
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_CURLY));

    let error = parse_function_signature_syntax_with_evaluation(
        &mut declaration_cursor,
        &mut warnings,
        &mut string_table,
        function_path,
        &mut path_fork,
        CallableEvaluation::Runtime,
        &mut Vec::new(),
    )
    .expect_err("an unclosed call in a default must fail signature parsing");

    let draft = match error {
        HeaderParseFailure::Diagnostic(diagnostic) => diagnostic,
        HeaderParseFailure::Infrastructure(error) => {
            panic!("unclosed-default parser infrastructure failure: {error:?}")
        }
    };
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = diagnostics
        .first()
        .expect("unclosed default diagnostic should compact");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0017");
    let facts = diagnostic
        .family_view::<UnexpectedEndOfFileView>()
        .expect("the innermost missing delimiter is a parenthesis");
    let expected = facts
        .expected_delimiter
        .expect("the diagnostic should name the expected delimiter");
    assert_eq!(string_table.resolve(expected), ")");
    assert_eq!(
        match diagnostic.primary_site() {
            SiteRef::Local(span) => span,
            site => panic!("unexpected-EOF primary must be local, got {site:?}"),
        },
        eof_span,
        "the missing parenthesis must point at EOF"
    );
}

/// Returns the exact source span of the first token with `tag`.
fn token_span(token_stream: &LexedSource, tag: TokenTag) -> SourceSpan {
    for index in 0..token_stream.tokens.len() {
        let Some(index) = TokenIndex::try_from_index(index) else {
            continue;
        };
        let Some(token) = token_stream.tokens.token(index).ok() else {
            continue;
        };
        if token.tag() == tag {
            return SourceSpan::new(token_stream.file_id, token.span());
        }
    }
    panic!("test source should contain {tag:?}");
}

#[test]
fn reserved_keyword_parameter_rejected_by_shared_parser() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let token_stream = tokenize_signature_source(
        "fn { by I32   -> I32 :",
        &mut path_fork,
        &mut string_table,
        &mut span_builder,
    );
    let keyword_span = token_span(&token_stream, TokenTag::BY);
    let function_path = owner_path(&mut path_fork, &mut string_table);
    let mut warnings = DiagnosticBag::new();
    let mut declaration_cursor =
        DeclarationCursor::new(cursor_at_head(&token_stream, TokenTag::OPEN_CURLY));

    let error = parse_function_signature_syntax_with_evaluation(
        &mut declaration_cursor,
        &mut warnings,
        &mut string_table,
        function_path,
        &mut path_fork,
        CallableEvaluation::Runtime,
        &mut Vec::new(),
    )
    .expect_err("a reserved keyword parameter must be rejected by the shared parser");

    let draft = match error {
        HeaderParseFailure::Diagnostic(diagnostic) => diagnostic,
        HeaderParseFailure::Infrastructure(error) => {
            panic!("reserved-parameter parser infrastructure failure: {error:?}")
        }
    };
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = diagnostics
        .first()
        .expect("reserved-parameter diagnostic should compact");
    assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0039");
    let facts = diagnostic
        .family_view::<ReservedNameCollisionView>()
        .expect("the reserved parameter must retain reserved-name facts");
    assert_eq!(string_table.resolve(facts.name), "by");
    assert_eq!(facts.reserved_by, ReservedNameOwner::Keyword);
    assert_eq!(
        match diagnostic.primary_site() {
            SiteRef::Local(span) => span,
            site => panic!("reserved-parameter primary must be local, got {site:?}"),
        },
        keyword_span,
        "the collision must point at the keyword rather than the pipe or type",
    );

    let guidance =
        terminal::format_guidance_view(diagnostic, DiagnosticRenderContext::new(&string_table));
    assert!(
        guidance
            .iter()
            .any(|line| line
                .contains("Choose a different name that does not reuse the keyword 'by'")),
        "expected a rename suggestion, got {guidance:?}",
    );
}
