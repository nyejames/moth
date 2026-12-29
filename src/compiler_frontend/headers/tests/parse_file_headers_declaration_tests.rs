use super::*;
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    CallbackRetentionDestination, CallbackRetentionSyntax, SignatureDefaultTokens,
    SignatureMemberKind,
};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::tokenizer::tokens::{TokenCursor, TokenTag};

fn cursor_has_tag(mut cursor: TokenCursor<'_>, expected: TokenTag) -> bool {
    while let Some(token) = cursor.advance() {
        if token.tag() == expected {
            return true;
        }
        if token.is_eof() {
            break;
        }
    }
    false
}

fn cursor_first_tag(mut cursor: TokenCursor<'_>) -> Option<TokenTag> {
    cursor.advance().map(|token| token.tag())
}

fn cursor_last_tag(mut cursor: TokenCursor<'_>) -> Option<TokenTag> {
    let mut last = None;
    while let Some(token) = cursor.advance() {
        last = Some(token.tag());
        if token.is_eof() {
            break;
        }
    }
    last
}

fn cursor_has_string(
    mut cursor: TokenCursor<'_>,
    expected_tag: TokenTag,
    string_table: &StringTable,
    expected: &str,
) -> bool {
    while let Some(token) = cursor.advance() {
        if token.tag() == expected_tag
            && token
                .string_id()
                .is_some_and(|id| string_table.resolve(id) == expected)
        {
            return true;
        }
        if token.is_eof() {
            break;
        }
    }
    false
}

fn cursor_find_path(mut cursor: TokenCursor<'_>) -> Option<PathSyntaxId> {
    while let Some(token) = cursor.advance() {
        if token.tag() == TokenTag::PATH {
            return token.path_syntax_id();
        }
        if token.is_eof() {
            break;
        }
    }
    None
}

#[test]
fn exported_untyped_constant_has_no_header_provided_dependencies() {
    let headers = parse_single_file_headers("theme #= navbar\n");
    let constant_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Constant { .. }))
        .expect("expected constant header");

    assert!(
        constant_header.local_ordering_hints.is_empty(),
        "header-provided constant dependencies come from declared type syntax only"
    );
}

#[test]
fn exported_typed_constant_headers_are_parsed_and_follow_on_constant_stays_header() {
    let headers = parse_single_file_headers("page #String = [: world]\n\ntest #= [page: Hello ]\n");

    assert!(
        matches!(
            headers.headers.first().map(|header| &header.kind),
            Some(HeaderKind::Constant { .. })
        ),
        "first header should be parsed as a constant"
    );
    assert!(
        matches!(
            headers.headers.get(1).map(|header| &header.kind),
            Some(HeaderKind::Constant { .. })
        ),
        "follow-on 'test #= ...' should remain a constant header"
    );
}

#[test]
fn non_generic_headers_keep_generic_parameter_lists_empty() {
    let headers = parse_single_file_headers(
        "identity {value I32  -> I32:\n\
             return value\n\
         }\n\
         Box = (\n\
             value I32,\n\
         )\n\
         Status = (: Ready,)\n\
         Alias as I32\n",
    );

    for header in &headers.headers {
        match &header.kind {
            HeaderKind::Function {
                generic_parameters, ..
            }
            | HeaderKind::Custom {
                generic_parameters, ..
            } => {
                assert!(
                    generic_parameters.parameters.is_empty(),
                    "non-generic declarations should keep generic parameter lists empty"
                );
            }
            _ => {}
        }
    }
}

#[test]
fn generic_custom_header_requires_its_opening_parenthesis() {
    for (source, offending) in [
        ("Item of T = junk value T)\n", "junk"),
        ("Item of T = value T)\n", "value"),
    ] {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, "@entry.moth", "@entry.moth"),
            "a generic Custom Type requires an opening parenthesis",
        );
        let diagnostic = errors.diagnostics.first().expect("syntax diagnostic");
        assert!(diagnostic_has_family::<token_lexical::ExpectedTokenView>(
            &diagnostic
        ));
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, offending, 0))
        );
    }
}

#[test]
fn grouped_defaults_preserve_multi_argument_types_in_callable_heads() {
    let headers = parse_single_file_headers(
        "work {pair Pair of I32, Label = (default_pair), callback {item Pair of I32, Label = (default_pair)}:\n}\n",
    );
    let signature = first_function_signature(&headers);
    assert_eq!(signature.parameters.len(), 2);
    let SignatureMemberKind::DeclaredType(ParsedTypeRef::Applied { arguments, .. }) =
        &signature.parameters[0].kind
    else {
        panic!("function parameter must retain its applied type");
    };
    assert_eq!(arguments.len(), 2);
    assert!(signature.parameters[0].default.is_some());
    let SignatureMemberKind::Callback(callback) = &signature.parameters[1].kind else {
        panic!("callback parameter must retain its signature");
    };
    assert_eq!(callback.parameters.len(), 1);
    let SignatureMemberKind::DeclaredType(ParsedTypeRef::Applied { arguments, .. }) =
        &callback.parameters[0].kind
    else {
        panic!("callback parameter must retain its applied type");
    };
    assert_eq!(arguments.len(), 2);
    assert!(callback.parameters[0].default.is_some());
}

#[test]
fn generic_declaration_headers_parse_parameter_lists() {
    let (headers, string_table) = parse_single_file_headers_with_table(
        "identity {value T -> T:\n\
             return value\n\
         }\n\
         Box of Item = (\n\
             value Item,\n\
         )\n\
         ResultShape of OkType, ErrType = (:\n\
             Err = (error ErrType),\n\
             Ok = (payload = (value OkType)),\n\
         )\n\
         T = {}\n\
         Item = {}\n\
         OkType = NUMERIC\n\
         ErrType = {}\n",
    );

    let mut generic_parameter_counts = Vec::new();
    for header in &headers.headers {
        match &header.kind {
            HeaderKind::Function {
                generic_parameters, ..
            }
            | HeaderKind::Custom {
                generic_parameters, ..
            } => generic_parameter_counts.push(generic_parameters.parameters.len()),
            _ => {}
        }
    }

    assert_eq!(generic_parameter_counts, vec![1, 1, 2]);
    assert_eq!(
        headers.module_symbols.generic_declarations_by_path.len(),
        3,
        "only declarations with generic parameters should be registered as generic declarations"
    );

    let generic_declarations = &headers.module_symbols.generic_declarations_by_path;
    assert_eq!(
        generic_declarations
            .values()
            .filter(|kind| matches!(kind, GenericDeclarationKind::Function))
            .count(),
        1,
        "the generic function must be registered by declaration kind"
    );
    assert_eq!(
        generic_declarations
            .values()
            .filter(|kind| matches!(kind, GenericDeclarationKind::Custom))
            .count(),
        2,
        "both generic Custom Types must be registered"
    );

    let parsed_generic_names = headers
        .headers
        .iter()
        .filter_map(|header| match &header.kind {
            HeaderKind::Function {
                generic_parameters, ..
            }
            | HeaderKind::Custom {
                generic_parameters, ..
            } => Some(generic_parameters),
            _ => None,
        })
        .flat_map(|generic_parameters| {
            generic_parameters
                .parameters
                .iter()
                .map(|parameter| string_table.resolve(parameter.name).to_owned())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        parsed_generic_names,
        vec!["T", "Item", "OkType", "ErrType"],
        "parameter names remain owned by the parsed HeaderKind lists"
    );
}

#[test]
fn nominal_generic_list_requires_exactly_the_generics_used_in_its_contract() {
    for (source, parameter, occurrence, reason) in [
        (
            "Box of Unknown = (value I32)\n",
            "Unknown",
            0,
            "expected_reusable_generic_parameter",
        ),
        (
            "Concrete = ()\nBox of Concrete = (value Concrete)\n",
            "Concrete",
            1,
            "expected_reusable_generic_parameter",
        ),
        (
            "Item = {}\nBox of Item, Item = (value Item)\n",
            "Item",
            2,
            "duplicate_generic_parameter",
        ),
        (
            "Item = {}\nBox of Item = (value I32)\n",
            "Item",
            1,
            "unused_generic_parameter",
        ),
        (
            "Item = {}\nBox = (child = (values [Item]))\n",
            "Item",
            1,
            "unlisted_nominal_generic_parameter",
        ),
        (
            "First = {}\nSecond = {}\nBox of First = (a First : Some = (b Second))\n",
            "Second",
            1,
            "unlisted_nominal_generic_parameter",
        ),
    ] {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
            "an invalid nominal parameter list must fail before ordering",
        );
        let diagnostic = errors.diagnostics.first().expect("nominal list diagnostic");
        let expected_reason = format!("invalid_declaration.{reason}");
        assert_eq!(
            diagnostic.reason_key(),
            Some(expected_reason.as_str()),
            "{source}"
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, parameter, occurrence)),
            "{source}",
        );
    }
}

#[test]
fn malformed_generic_parameter_retains_exact_multibyte_extended_span() {
    let long_parameter = format!("d{}", "é".repeat(600));
    let source = format!("-- é🦋\n{long_parameter} = {{}}\n");
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let options = HeaderParseOptions::default();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let file_path = Path::new("src/@entry.moth");
    let source_id = SourceId::from_index(12);
    let context = HeaderTestPrepareContext {
        source_id,
        options: &options,
        style_directives: &style_directives,
    };

    let output = prepare_test_source_file(
        &source,
        file_path,
        &context,
        &mut string_table,
        0,
        0,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("generic candidate should prepare before naming is validated");
    let diagnostics = prepare_and_bind_headers_result(
        vec![output],
        std::slice::from_mut(&mut span_builder),
        &ExternalPackageRegistry::new(),
        ExternalImportSourceResolutions::default(),
        None,
        &mut string_table,
        &mut path_fork,
    )
    .err()
    .expect("a lowercase reusable generic should be rejected once bound");
    let diagnostic_bag = compact_bag_for_test(diagnostics, None);
    let diagnostic = diagnostic_bag
        .first()
        .expect("generic-parameter diagnostic should compact");
    assert!(
        diagnostic
            .family_view::<names_declarations::IdentifierNamingConventionView>()
            .is_some()
    );
    let span = diagnostic_primary_span(diagnostic)
        .expect("generic-parameter diagnostics should retain their token span");
    assert_eq!(span.source(), source_id);
    let range = span.resolve_with(span_builder.resolver_for(source_id));
    assert_eq!(
        &source[range.start() as usize..range.end() as usize],
        long_parameter
    );
    assert!(
        range.end() - range.start() > 1023,
        "the multibyte parameter should exercise the extended span table"
    );
}

#[test]
fn top_level_const_template_outside_entry_file_errors() {
    let result = parse_single_file_headers_with_entry(
        "[html.head: [\"x\"]]\n",
        "src/lib.moth",
        "src/@entry.moth",
    );

    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "const templates outside the entry file should error"
    );
    let _errors = expect_header_error(
        result,
        "const templates outside the entry file should error",
    );
}

#[test]
fn top_level_const_template_tokens_keep_close_and_eof_for_ast_parser() {
    let headers = parse_single_file_headers("[3]\n");

    let const_template_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::ConstTemplate { .. }))
        .expect("expected top-level const template header");

    assert_eq!(
        cursor_first_tag(header_body_tokens(&headers, const_template_header)),
        Some(TokenTag::TEMPLATE_HEAD),
        "const template token stream should start with template opener"
    );
    assert!(
        cursor_has_tag(
            header_body_tokens(&headers, const_template_header),
            TokenTag::TEMPLATE_CLOSE,
        ),
        "const template token stream should preserve template close token"
    );
    assert_eq!(
        cursor_last_tag(header_body_tokens(&headers, const_template_header)),
        Some(TokenTag::EOF),
        "const template token stream should end with EOF sentinel"
    );
}

#[test]
fn header_const_fragment_and_source_contract_spans_keep_authored_ranges() {
    let long_fragment_name = "fragment_".to_owned() + &"x".repeat(1300);
    let source = format!("$config\nvalue #I32 = 1\n[{long_fragment_name}]\n");
    let mut source_context = TestSourceContext::new("src/@entry.moth");
    let mut path_fork = PathInternerFork::empty();
    let source_id = source_context.source_id();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let file_tokens = source_context
        .tokenize(
            &source,
            &mut path_fork,
            &style_directives,
            TokenizerEntryMode::SourceFile,
        )
        .expect("source should tokenize");
    let interned_path = file_tokens.logical_path;
    let (owner, path_syntax) = super::owner_from_lexed_source(file_tokens);
    let tokenizer_span_count = {
        let (string_table, span_builder) = source_context.preparation_parts();
        let count = span_builder.len();
        let options =
            crate::compiler_frontend::tests::parse_support::synthetic_entry_options(source_id);
        let output = prepare_file_from_tokens(
            owner,
            interned_path,
            path_syntax,
            &options,
            string_table,
            0,
            0,
            span_builder,
            &mut path_fork,
        )
        .expect("headers should prepare");
        let header_name_span = output
            .headers
            .iter()
            .find_map(|header| {
                matches!(header.kind, HeaderKind::Constant { .. }).then_some(header.name_span)
            })
            .expect("source config header");
        let fragment_span = output
            .top_level_const_fragments
            .first()
            .expect("const fragment metadata")
            .span;
        let mut outputs = [output];
        let prepared = prepare_header_syntax(
            &mut outputs,
            string_table,
            &mut |source, diagnostic| crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(diagnostic, source),
            &mut path_fork,
        )
        .expect("header syntax should aggregate");

        let resolver = span_builder.resolver_for(source_id);
        let header_range = header_name_span
            .expect("source config header must retain its declaration-name span")
            .resolve_with(resolver);
        assert_eq!(
            source.get(header_range.start() as usize..header_range.end() as usize),
            Some("value"),
            "header name span should retain the declaration-name token"
        );

        let fragment_range = fragment_span.resolve_with(resolver);
        assert_eq!(fragment_span.source(), SourceId::COMPILATION_ROOT);
        assert_eq!(
            fragment_range.start() as usize,
            source.find(&long_fragment_name).expect("fragment name")
        );
        assert_eq!(fragment_range.end() as usize, source.len());
        let expected_fragment = format!("{long_fragment_name}]\n");
        assert_eq!(
            source.get(fragment_range.start() as usize..fragment_range.end() as usize),
            Some(expected_fragment.as_str()),
            "const fragment span should include the post-close source boundary"
        );

        let contract = prepared
            .source_build_config_contracts
            .first()
            .expect("source config contract");
        let contract_range = contract.span.resolve_with(resolver);
        assert_eq!(contract.span.source(), SourceId::COMPILATION_ROOT);
        assert_eq!(
            source.get(contract_range.start() as usize..contract_range.end() as usize),
            Some("$config"),
            "source config contract span should use the authored `$config` marker"
        );

        count
    };

    assert_eq!(
        source_context.span_builder().len(),
        tokenizer_span_count + 1,
        "joining the long const fragment should append exactly one source-owned row"
    );
}

#[test]
fn const_fragment_selection_failure_stays_in_the_infrastructure_lane() {
    let source = "[value]\n";
    let mut source_context = TestSourceContext::new("src/@entry.moth");
    let mut path_fork = PathInternerFork::empty();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let token_stream = source_context
        .tokenize(
            source,
            &mut path_fork,
            &style_directives,
            TokenizerEntryMode::SourceFile,
        )
        .expect("source should tokenize");
    let lexed = token_stream;
    let scope = lexed.logical_path;
    let owner = SourceTokenOwner::new(lexed.tokens);
    let (string_table, span_builder) = source_context.preparation_parts();
    let mut cursor = owner
        .cursor(
            owner
                .full_range()
                .expect("canonical source range should fit"),
        )
        .expect("tokenized source must expose canonical tokens");
    let opening = loop {
        let token = cursor.current().expect("template opener");
        if token.tag() == TokenTag::TEMPLATE_HEAD {
            break token;
        }
        assert!(!token.is_eof(), "template opener must be present");
        cursor.advance();
    };
    cursor.advance();
    let malformed_clause =
        super::malformed_direct_selection_clause(DependencySelectionRange::new(0, 1));
    let mut context = HeaderBuildContext {
        pending_defaults: &mut Vec::new(),
        source_file: scope,
        file_dependency_clauses: std::slice::from_ref(&malformed_clause),
        dependency_selections: &[],
        string_table,
        path_fork: &mut path_fork,
        file_role: FileRole::ActiveEntryRoot,
    };
    let failure =
        create_top_level_const_template(scope, opening, 0, &mut cursor, &mut context, span_builder)
            .expect_err("malformed retained selection should fail");

    match failure {
        HeaderParseFailure::Infrastructure(error) => {
            assert!(
                error.message.contains("outside a table"),
                "unexpected error: {error:?}"
            );
        }
        HeaderParseFailure::Diagnostic(diagnostic) => {
            panic!("retained-data corruption must not become a source diagnostic: {diagnostic:?}");
        }
    }
}

#[test]
fn top_level_const_template_uses_selected_dependency_alias_path() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let (output, _span_builder) = prepare_single_file_with_fork(
        "@widgets content as panel\n[panel]\n",
        &file_path,
        &file_path,
        &mut string_table,
        &mut path_fork,
    );

    let const_template_header = output
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::ConstTemplate { .. }))
        .expect("expected top-level const template header");
    let mut path_scratch = Vec::new();
    let hint_paths = const_template_header
        .local_ordering_hints
        .iter()
        .map(|hint| path_fork.render_portable(hint.path(), &string_table, &mut path_scratch))
        .collect::<Vec<_>>();

    assert_eq!(hint_paths, vec!["widgets/content"]);
}

#[test]
fn top_level_const_template_orders_control_operands_but_not_capture_names() {
    let (headers, string_table) = parse_single_file_headers_with_table(
        "[if show_banner:
            [if maybe_name is |name|:
                [name]
            ]
            [loop lower to upper by stride |item, ordinal|:[item]]
            [loop palette |colour|:[colour]]
            [if state is ready:ready]
        ]\n",
    );

    let const_template_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::ConstTemplate { .. }))
        .expect("expected top-level const template header");
    let HeaderKind::ConstTemplate {
        control_references, ..
    } = &const_template_header.kind
    else {
        panic!("expected const template header");
    };

    let names = control_references
        .iter()
        .map(|reference| string_table.resolve(reference.name))
        .collect::<Vec<_>>();

    assert_eq!(
        names,
        [
            "show_banner",
            "maybe_name",
            "lower",
            "upper",
            "stride",
            "palette",
            "state",
            "ready"
        ]
    );
}

#[test]
fn start_function_local_references_do_not_create_module_dependencies() {
    let headers = parse_single_file_headers(
        "value = 1\n\
         another = value + 1\n\
         io.line([: [another]])\n",
    );

    let start_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::StartFunction { .. }))
        .expect("expected start function header");

    assert!(
        start_header.local_ordering_hints.is_empty(),
        "local start-function symbols must not be tracked as inter-header/module dependencies"
    );
}

#[test]
fn loop_binding_symbols_remain_in_start_function_body() {
    let (headers, string_table) = parse_single_file_headers_with_table(
        "items = [1, 2, 3]\n\
         \n\
         loop items |item, index| {\n\
             io.line([: [item]])\n\
         }\n",
    );

    assert_eq!(
        headers.headers.len(),
        1,
        "loop-only top-level files should emit only the entry header"
    );
    assert!(matches!(
        headers.headers[0].kind,
        HeaderKind::StartFunction { .. }
    ));

    let start_header = start_function_header(&headers);
    let start_symbols = symbol_tokens_in_header_body(&headers, start_header, &string_table);

    assert!(
        start_symbols.iter().any(|symbol| symbol == "item"),
        "loop item binding should stay in the entry body token stream"
    );
    assert!(
        start_symbols.iter().any(|symbol| symbol == "index"),
        "loop index binding should stay in the entry body token stream"
    );
    assert!(
        cursor_has_tag(header_body_tokens(&headers, start_header), TokenTag::LOOP),
        "start header should preserve the top-level loop statement tokens"
    );
}
#[test]
fn top_level_expression_symbols_stay_in_implicit_start_body() {
    let (headers, string_table) = parse_single_file_headers_with_table(
        "func basic()\n\
         items = [1, 2, 3]\n\
         loop items |item, index| {\n\
             io.line([: [item]])\n\
         }\n\
         $runtime\n[basic]\n\
         basic()\n\
         items\n",
    );

    assert_eq!(
        headers.headers.len(),
        1,
        "dependency clauses and top-level expressions should still collapse into one start header here"
    );
    assert!(matches!(
        headers.headers[0].kind,
        HeaderKind::StartFunction { .. }
    ));

    let start_header = start_function_header(&headers);
    let start_symbols = symbol_tokens_in_header_body(&headers, start_header, &string_table);
    let header_names = declared_header_names(&headers, &string_table);

    assert!(
        start_symbols.iter().any(|symbol| symbol == "basic"),
        "imported symbol usage in expression/template position should stay in entry body"
    );
    assert!(
        start_symbols.iter().any(|symbol| symbol == "item")
            && start_symbols.iter().any(|symbol| symbol == "index"),
        "loop binding symbols inside top-level loops should remain start-body tokens"
    );
    assert!(
        cursor_has_tag(
            header_body_tokens(&headers, start_header),
            TokenTag::TEMPLATE_HEAD,
        ),
        "runtime top-level templates should remain in the start-function token stream"
    );
    assert!(
        !header_names
            .iter()
            .any(|name| name == "basic" || name == "items" || name == "item" || name == "index"),
        "expression-position symbols must not be misclassified as top-level declaration headers"
    );
}

#[test]
fn compile_time_declarations_parse_as_headers_without_elevating_body_symbols() {
    let (headers, string_table) = parse_single_file_headers_with_table(
        "theme #= \"dark\"\n\
         items = [theme]\n\
         loop items |item, index| {\n\
             io.line([: [item]])\n\
         }\n\
         $runtime\n[:[theme]]\n\
         theme\n",
    );

    let header_names = declared_header_names(&headers, &string_table);
    assert_eq!(
        header_names,
        vec![String::from("theme")],
        "the `theme #= ...` declaration should remain a real top-level constant header"
    );
    assert_eq!(
        headers.headers.len(),
        2,
        "expected one compile-time constant header plus the entry header"
    );
    assert!(
        headers
            .headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Constant { .. })),
        "compile-time binding syntax should classify as a constant header"
    );

    let start_header = start_function_header(&headers);
    let start_symbols = symbol_tokens_in_header_body(&headers, start_header, &string_table);

    assert!(
        start_symbols.iter().any(|symbol| symbol == "theme"),
        "same-name symbol uses later in top-level expressions should stay in entry body"
    );
    assert!(
        start_symbols.iter().any(|symbol| symbol == "item")
            && start_symbols.iter().any(|symbol| symbol == "index"),
        "loop-binding symbols in start-body statements must not become headers"
    );
    assert!(
        !header_names
            .iter()
            .any(|name| name == "items" || name == "item" || name == "index"),
        "only legitimate postfix constant declarations should become headers"
    );
}

#[test]
fn const_function_marker_classifies_the_callable() {
    let headers =
        parse_single_file_headers("square #{value I32  -> I32:\n    return value * value\n}\n");
    let signature = first_function_signature(&headers);

    assert_eq!(signature.evaluation, CallableEvaluation::Const);
    assert_eq!(signature.parameters.len(), 1);
}

#[test]
fn ordinary_function_stays_runtime_evaluated() {
    let headers =
        parse_single_file_headers("square {value I32  -> I32:\n    return value * value\n}\n");
    let signature = first_function_signature(&headers);

    assert_eq!(signature.evaluation, CallableEvaluation::Runtime);
}

#[test]
fn function_without_arrow_has_zero_return_slots() {
    let headers = parse_single_file_headers("f{ :\n}\n");
    let signature = first_function_signature(&headers);

    assert!(signature.ordinary_return_slots().is_empty());
}

#[test]
fn function_value_return_is_preserved_as_return_syntax_shell() {
    let headers = parse_single_file_headers("f{  -> I32:\n}\n");
    let signature = first_function_signature(&headers);

    assert!(matches!(
        signature.ordinary_return_slots(),
        [ReturnSlotSyntax {
            value: FunctionReturnSyntax {
                type_annotation: ParsedTypeRef::BuiltinFixedScalar { .. },
                ..
            },
            channel: ReturnChannelSyntax::Success,
            ..
        }]
    ));
}

#[test]
fn function_named_return_is_preserved_for_ast_resolution() {
    let headers = parse_single_file_headers("f{  -> Point:\n}\n");
    let signature = first_function_signature(&headers);

    assert!(matches!(
        signature.ordinary_return_slots(),
        [ReturnSlotSyntax {
            value: FunctionReturnSyntax {
                type_annotation: ParsedTypeRef::Named { .. },
                ..
            },
            channel: ReturnChannelSyntax::Success,
            ..
        }]
    ));
}

#[test]
fn function_parameter_default_stays_in_header_syntax_tokens() {
    let (headers, string_table) =
        parse_single_file_headers_with_table("label {prefix String = \"item\"  -> String:\n}\n");
    let signature = first_function_signature(&headers);

    let parameter = signature
        .parameters
        .first()
        .expect("expected one parameter shell");
    assert!(matches!(
        parameter.kind,
        SignatureMemberKind::DeclaredType(ParsedTypeRef::Named { name, .. })
            if string_table.resolve(name) == "String"
    ));
    assert!(
        cursor_has_string(
            default_tokens(&headers, parameter),
            TokenTag::STRING_SLICE_LITERAL,
            &string_table,
            "item",
        ),
        "header should capture default expression tokens without building an AST expression"
    );
}

#[test]
fn struct_field_default_stays_in_header_syntax_tokens() {
    let (headers, string_table) = parse_single_file_headers_with_table(
        "default_width #= 80\nOptions = (\n    width I32 = default_width,\n)\n",
    );
    let struct_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Custom { ref members, .. } if members.variants.is_empty()))
        .expect("expected struct header");

    let HeaderKind::Custom { members, .. } = &struct_header.kind else {
        panic!("expected Custom header kind");
    };
    let field = members.fields.first().expect("expected width field shell");

    assert!(matches!(
        field.kind,
        SignatureMemberKind::DeclaredType(ParsedTypeRef::BuiltinFixedScalar { .. })
    ));
    assert!(
        cursor_has_string(
            default_tokens(&headers, field),
            TokenTag::SYMBOL,
            &string_table,
            "default_width",
        ),
        "header should preserve struct default tokens for AST-time constant resolution"
    );
}

#[test]
fn function_parameter_default_path_rows_use_the_file_owned_table() {
    let (headers, _string_table) = parse_single_file_headers_with_table(
        "label {prefix String = [: [@docs/intro.md] ]  -> String:\n}\n",
    );
    let function_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Function { .. }))
        .expect("expected function header");

    let HeaderKind::Function { signature, .. } = &function_header.kind else {
        panic!("expected Function header kind");
    };
    let parameter = signature
        .parameters
        .first()
        .expect("expected one parameter shell");

    let path_id = cursor_find_path(default_tokens(&headers, parameter))
        .expect("expected a path token in the default");
    assert_ne!(path_id, PathSyntaxId::NONE);
}

#[test]
fn struct_field_default_path_rows_use_the_file_owned_table() {
    let (headers, _string_table) = parse_single_file_headers_with_table(
        "Options = (\n    path String = [: [@docs/intro.md] ],\n)\n",
    );
    let struct_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Custom { ref members, .. } if members.variants.is_empty()))
        .expect("expected struct header");

    let HeaderKind::Custom { members, .. } = &struct_header.kind else {
        panic!("expected Custom header kind");
    };
    let field = members.fields.first().expect("expected one field shell");

    let path_id = cursor_find_path(default_tokens(&headers, field))
        .expect("expected a path token in the default");
    assert_ne!(path_id, PathSyntaxId::NONE);
}

#[test]
fn function_default_and_body_path_rows_stay_distinct() {
    let (headers, _string_table) = parse_single_file_headers_with_table(
        "label {prefix String = [: [@docs/intro.md] ]  -> String:\n    io.line([: [@docs/body.md]])\n}\n",
    );
    let function_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Function { .. }))
        .expect("expected function header");

    let HeaderKind::Function { signature, .. } = &function_header.kind else {
        panic!("expected Function header kind");
    };
    let parameter = signature
        .parameters
        .first()
        .expect("expected one parameter shell");

    let default_path_id = cursor_find_path(default_tokens(&headers, parameter))
        .expect("expected a path token in the default");
    assert_ne!(default_path_id, PathSyntaxId::NONE);

    let body_path_id = cursor_find_path(header_body_tokens(&headers, function_header))
        .expect("expected a path token in the body");
    assert_ne!(body_path_id, PathSyntaxId::NONE);
}

#[test]
fn retained_header_substreams_share_one_frozen_file_path_table() {
    let (headers, _string_table) = parse_single_file_headers_with_table(
        "label {prefix String = [: [@docs/default.md] ]  -> String:\n}\nio.line([: [@docs/start.md]])\n",
    );
    let function_header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Function { .. }))
        .expect("expected function header");
    let start_header = start_function_header(&headers);

    let function_owner = headers
        .source_token_owners
        .get(&function_header.tokens.source())
        .expect("function header source owner");
    let start_owner = headers
        .source_token_owners
        .get(&start_header.tokens.source())
        .expect("start header source owner");
    let function_table = function_owner
        .tokens_ref()
        .path_syntax_arc()
        .expect("prepared function source should receive the frozen file table");
    let start_table = start_owner
        .tokens_ref()
        .path_syntax_arc()
        .expect("prepared start source should receive the frozen file table");
    assert!(
        Arc::ptr_eq(&function_table, &start_table),
        "ordinary retained header substreams must share one immutable file-owned path table"
    );

    let HeaderKind::Function { signature, .. } = &function_header.kind else {
        panic!("expected Function header kind");
    };
    let default_path_id = cursor_find_path(default_tokens(&headers, &signature.parameters[0]))
        .expect("expected a default path token");
    let start_path_id = cursor_find_path(header_body_tokens(&headers, start_header))
        .expect("expected a start-body path token");

    assert_ne!(default_path_id, PathSyntaxId::NONE);
    assert_ne!(start_path_id, PathSyntaxId::NONE);
}

#[cfg(all(feature = "timers", feature = "benchmark_counters"))]
#[test]
fn retained_header_substreams_do_not_count_copied_path_rows() {
    use crate::compiler_frontend::instrumentation::{
        capture_counters_for_test, log_frontend_counters, reset_frontend_counters,
    };
    use crate::timing::start_benchmark_collection;

    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _counter_capture = capture_counters_for_test();
    reset_frontend_counters();
    let timing_session = start_benchmark_collection(true).expect("timing session should start");

    parse_single_file_headers_with_table(
        "label {prefix String = [: [@docs/default.md] ]  -> String:\n}\nio.line([: [@docs/start.md]])\n",
    );

    log_frontend_counters();
    let observations = timing_session.finish();
    let counter_value = |name: &str| {
        observations
            .counters
            .iter()
            .find(|counter| counter.name == name)
            .map(|counter| counter.value)
            .unwrap_or(-1.0)
    };

    assert_eq!(counter_value("path_syntax_row_count"), 2.0);
    assert_eq!(counter_value("token_rescan_count"), 0.0);
}

#[test]
fn function_signature_rejects_void_return_syntax() {
    let source = "f {-> Void:\n}\n";
    let result = parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "void return syntax must be rejected"
    );
    let errors = expect_header_error(result, "expected parse errors");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<generics_traits_api::InvalidFunctionSignatureView>()
            .is_some_and(|_| {
                diagnostic.reason_key() == Some("invalid_function_signature.void_not_allowed")
            })
    }));
}

#[test]
fn function_signature_rejects_none_return_syntax() {
    let source = "f {-> None:\n}\n";
    let result = parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth");
    assert!(
        matches!(&result, HeaderTestOutcome::Diagnostics(_)),
        "none return syntax must be rejected"
    );
    let errors = expect_header_error(result, "expected parse errors");

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::InvalidTypeAnnotationView>()
            .is_some_and(|_| {
                diagnostic.reason_key() == Some("invalid_type_annotation.none_not_allowed")
            })
    }));
}

#[test]
fn function_signature_preserves_unknown_symbolic_return_for_ast_resolution() {
    let headers = parse_single_file_headers("f{  -> MissingType:\n}\n");
    let signature = first_function_signature(&headers);

    assert!(matches!(
        signature.ordinary_return_slots(),
        [ReturnSlotSyntax {
            value: FunctionReturnSyntax {
                type_annotation: ParsedTypeRef::Named { .. },
                ..
            },
            channel: ReturnChannelSyntax::Success,
            ..
        }]
    ));
}

#[test]
fn import_is_an_ordinary_identifier() {
    let headers = parse_single_file_headers("import = 1\n");
    assert!(
        headers
            .headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::StartFunction { .. })),
        "import remains an ordinary runtime binding name"
    );
}

/// A `;` inside a call does not close the function block, so capture keeps it and every later
/// body token; the AST then reports the authored semicolon at its own span.
#[test]
fn semicolon_inside_call_stays_in_captured_function_body() {
    let (headers, string_table) = parse_single_file_headers_with_table(
        "show { :\n    io.line(\"x\"; \"y\")\n    io.line(seen)\n}\n",
    );

    let function = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Function { .. }))
        .expect("expected function header");

    let mut cursor = header_body_tokens(&headers, function);
    let mut captured_semicolons = 0usize;
    let mut last_non_newline_tag = None;
    let mut symbols_after_semicolon = Vec::new();
    let mut saw_semicolon = false;
    while let Some(token) = cursor.advance() {
        let tag = token.tag();
        if tag == TokenTag::END {
            captured_semicolons += 1;
            saw_semicolon = true;
        }
        if tag != TokenTag::NEWLINE {
            last_non_newline_tag = Some(tag);
        }
        if saw_semicolon
            && tag == TokenTag::SYMBOL
            && let Some(symbol) = token.string_id()
        {
            symbols_after_semicolon.push(string_table.resolve(symbol).to_owned());
        }
        if token.is_eof() {
            break;
        }
    }

    assert_eq!(
        captured_semicolons, 1,
        "the captured body must keep the illegal `;` instead of ending its range there"
    );
    assert_eq!(
        last_non_newline_tag,
        Some(TokenTag::CLOSE_PARENTHESIS),
        "the captured body must extend through the statement after the illegal `;`, up to the \
         function's own closer"
    );
    assert!(
        symbols_after_semicolon
            .iter()
            .any(|symbol| symbol == "seen"),
        "a statement after the illegal `;` must stay inside the captured body"
    );
}

#[test]
fn import_is_a_valid_struct_identifier() {
    let (headers, string_table) =
        parse_single_file_headers_with_table("Import = ( source String )\n");
    let names = declared_header_names(&headers, &string_table);
    assert!(
        names.iter().any(|name| name == "Import"),
        "Import remains available as an ordinary struct identifier"
    );
}

#[test]
fn nested_callback_defaults_publish_segmented_tokens_in_each_header_kind() {
    let source = "seed #= 40\nEditor = (handler {inner {value I32 = seed +\n    1}})\nJob = (: Ready = (handler {inner {value I32 = seed +\n    2}}), Failed = (handler {inner {value I32 = seed +\n    7}}),\n)\nRENDERABLE = {\n    render {This, handler {inner {value I32 = seed +\n        3}}}\n}\napply {handler {inner {value I32 = seed +\n    4} into owner, owner ~I32}, value I32 = seed +\n    5: }\n";
    let (headers, strings) = parse_single_file_headers_with_table(source);
    let mut callback_defaults = 0;
    let mut ordinary_defaults = 0;
    let mut previous_variant_callback = None;
    for header in &headers.headers {
        header
            .kind
            .visit_member_lists(|members| {
                for member in members {
                    let default_member = match &member.kind {
                        SignatureMemberKind::DeclaredType(_) if member.default.is_some() => {
                            ordinary_defaults += 1;
                            member
                        }
                        SignatureMemberKind::DeclaredType(_) | SignatureMemberKind::Inline(_) => continue,
                        SignatureMemberKind::Callback(outer) => {
                            callback_defaults += 1;
                            if matches!(header.kind, HeaderKind::Custom { ref members, .. } if !members.variants.is_empty())
                                && let Some(previous) = previous_variant_callback.replace(member.id)
                            {
                                assert_ne!(
                                    previous, member.id,
                                    "same field name in different variants has different routes"
                                );
                            }
                            let SignatureMemberKind::Callback(inner) = &outer.parameters[0].kind
                            else {
                                panic!("expected nested callback in {outer:?}");
                            };
                            if matches!(header.kind, HeaderKind::Function { .. }) {
                                let Some(CallbackRetentionSyntax {
                                    destination: CallbackRetentionDestination::Parameter(owner),
                                    ..
                                }) = inner.retention
                                else {
                                    panic!("expected retained destination");
                                };
                                assert_eq!(strings.resolve(owner), "owner");
                            }
                            &inner.parameters[0]
                        }
                    };
                    assert!(matches!(
                        default_member.default,
                        Some(SignatureDefaultTokens::Sequence(_))
                    ));
                    let tokens = default_tokens(&headers, default_member);
                    assert!(cursor_has_tag(tokens, TokenTag::ADD));
                    assert!(!cursor_has_tag(tokens, TokenTag::NEWLINE));
                    assert!(cursor_has_string(
                        tokens,
                        TokenTag::SYMBOL,
                        &strings,
                        "seed"
                    ));
                }
                Ok::<_, std::convert::Infallible>(())
            })
            .unwrap_or_else(|never| match never {});
    }
    assert_eq!(callback_defaults, 5);
    assert_eq!(ordinary_defaults, 1);
}

#[test]
fn inline_and_payload_callback_defaults_keep_source_owned_sequences() {
    let source = "seed #= 1\nEditor = (child = (value I32 = seed +\n  2, cb {input I32 = seed +\n  3}) : Ready = (nested = (cb {input I32 = seed +\n  4})))\n";
    let (headers, strings) = parse_single_file_headers_with_table(source);
    let header = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Custom { .. }))
        .expect("custom header");
    let HeaderKind::Custom { members, .. } = &header.kind else {
        panic!("custom header");
    };
    let SignatureMemberKind::Inline(child) = &members.fields[0].kind else {
        panic!("inline common field");
    };
    let SignatureMemberKind::Callback(callback) = &child.fields[1].kind else {
        panic!("inline callback");
    };
    let SignatureMemberKind::Inline(payload_child) = &members.variants[0].fields[0].kind else {
        panic!("inline payload field");
    };
    let SignatureMemberKind::Callback(payload_callback) = &payload_child.fields[0].kind else {
        panic!("payload callback");
    };
    for member in [
        &child.fields[0],
        &callback.parameters[0],
        &payload_callback.parameters[0],
    ] {
        assert!(matches!(
            member.default,
            Some(SignatureDefaultTokens::Sequence(_))
        ));
        let tokens = default_tokens(&headers, member);
        assert!(cursor_has_tag(tokens, TokenTag::ADD));
        assert!(!cursor_has_tag(tokens, TokenTag::NEWLINE));
        assert!(cursor_has_string(
            tokens,
            TokenTag::SYMBOL,
            &strings,
            "seed"
        ));
    }
}
