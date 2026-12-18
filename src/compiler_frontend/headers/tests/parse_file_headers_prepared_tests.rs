use super::*;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::tokenizer::tokens::{TokenCursor, TokenTag};

fn prepared_header_body_range<'a>(
    prepared: &'a PreparedHeaderSyntax,
    header: &Header,
) -> TokenCursor<'a> {
    let source = prepared
        .source_token_owners
        .get(&header.tokens.source())
        .expect("header body range has no prepared source token owner")
        .tokens_ref();
    if let Some(sequence) = header.token_sequence {
        return source
            .token_sequence(sequence)
            .expect("header sequence should resolve through its source owner")
            .cursor()
            .expect("header sequence cursor should be valid");
    }
    source
        .cursor(header.tokens)
        .expect("header range should resolve through its source owner")
}

fn output_header_body_range<'a>(
    output: &'a FileFrontendPrepareOutput,
    header: &Header,
) -> TokenCursor<'a> {
    let source = output
        .source_token_stream
        .as_ref()
        .expect("prepared source retains its token owner");
    if let Some(sequence) = header.token_sequence {
        return source
            .token_sequence(sequence)
            .expect("header sequence should resolve through its source owner")
            .cursor()
            .expect("header sequence cursor should be valid");
    }
    source
        .cursor(header.tokens)
        .expect("header range should resolve through its source owner")
}

/// Extended token spans keep their source-owned table through aggregation. Later span producers
/// may append to that same builder without invalidating the retained header's earlier handles.
#[test]
fn prepared_output_keeps_the_span_table_its_retained_tokens_index() {
    let quoted = "x".repeat(1500);
    let source = format!("value = \"{quoted}\"\n");
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let mut span_builder = ExtendedSpanBuilder::new();
    let options = crate::compiler_frontend::tests::parse_support::synthetic_entry_options(
        SourceId::COMPILATION_ROOT,
    );
    let style_directives = StyleDirectiveRegistry::built_ins();
    let interned_path = path_fork
        .try_intern_filesystem_path(&file_path, &mut string_table)
        .expect("test path should be UTF-8");
    let file_tokens = tokenize(
        &source,
        interned_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("tokenization should succeed");
    let (owner, path_syntax) = super::canonical_handoff(file_tokens);
    let mut outputs = [prepare_file_from_tokens(
        owner,
        interned_path,
        path_syntax,
        &options,
        &mut string_table,
        0,
        0,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("preparation should succeed")];
    let prepared = prepare_header_syntax(
        &mut outputs,
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .expect("header syntax should aggregate");
    let whole_source = LocalSpan::exact(0, source.len() as u32, &mut span_builder)
        .expect("a later source span should fit");
    let resolver = span_builder.resolver();
    let literal_span = prepared
        .headers
        .iter()
        .find_map(|header| {
            let mut cursor = prepared_header_body_range(&prepared, header);
            while let Some(token) = cursor.advance() {
                if token.tag() == TokenTag::STRING_SLICE_LITERAL {
                    return Some(token.span());
                }
                if token.is_eof() {
                    break;
                }
            }
            None
        })
        .expect("the retained header must keep its long string literal");
    let resolved = literal_span.resolve_with(resolver);

    assert_eq!(
        source.get(resolved.start() as usize..resolved.end() as usize),
        Some(format!("\"{quoted}\"").as_str()),
        "the retained token's span must resolve through the prepared output's own table"
    );
    let whole_range = whole_source.resolve_with(resolver);
    assert_eq!(whole_range.start(), 0);
    assert_eq!(whole_range.end(), source.len() as u32);
}

#[test]
fn diagnosed_aggregation_preserves_the_source_span_builder() {
    let quoted = "é".repeat(2 * 1024 * 1024);
    // The function keeps the large retained literal; the invalid `$config` default makes
    // aggregation diagnose the source after the file itself prepared successfully.
    let source = format!(
        "helper {{ :\n    value = \"{quoted}\"\n    setting #I32 = 1\n}}\n$config\nbad #Bool = other\n"
    );
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let mut span_builder = ExtendedSpanBuilder::new();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let interned_path = path_fork
        .try_intern_filesystem_path(&file_path, &mut string_table)
        .expect("test path should be UTF-8");
    let file_tokens = tokenize(
        &source,
        interned_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("tokenization should succeed");
    let (owner, path_syntax) = super::canonical_handoff(file_tokens);
    let mut outputs = [prepare_file_from_tokens(
        owner,
        interned_path,
        path_syntax,
        &HeaderParseOptions::default(),
        &mut string_table,
        0,
        0,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("preparation should succeed")];
    let output = &outputs[0];
    let literal_span = output
        .headers
        .iter()
        .find_map(|header| {
            let mut cursor = output_header_body_range(output, header);
            while let Some(token) = cursor.advance() {
                if token.tag() == TokenTag::STRING_SLICE_LITERAL {
                    return Some(token.span());
                }
                if token.is_eof() {
                    break;
                }
            }
            None
        })
        .expect("the function body should retain its long literal");

    let diagnostics = match prepare_header_syntax(
        &mut outputs,
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    ) {
        Err(failure) => expect_aggregation_diagnostics(failure),
        Ok(_) => panic!("an invalid source contract should fail aggregation"),
    };
    let diagnostics = compact_bag_for_test(diagnostics, None);
    let primary_span = diagnostics
        .first()
        .and_then(diagnostic_primary_span)
        .expect("aggregation captures its primary span");
    assert_eq!(primary_span.source(), SourceId::COMPILATION_ROOT);
    let primary_range =
        primary_span.resolve_with(span_builder.resolver_for(SourceId::COMPILATION_ROOT));
    assert!(primary_range.start() >= 4 * 1024 * 1024);
    assert_eq!(
        &source[primary_range.start() as usize..primary_range.end() as usize],
        "other"
    );
    let marker_span = outputs[0]
        .headers
        .iter()
        .find_map(|header| match &header.kind {
            HeaderKind::Constant { declaration } => declaration
                .config_contract
                .as_ref()
                .map(|contract| contract.marker_span),
            _ => None,
        })
        .expect("the invalid contract should retain its `$config` marker");
    let marker_range =
        marker_span.resolve_with(span_builder.resolver_for(SourceId::COMPILATION_ROOT));
    assert_eq!(
        &source[marker_range.start() as usize..marker_range.end() as usize],
        "$config"
    );
    let whole_source = LocalSpan::exact(0, source.len() as u32, &mut span_builder)
        .expect("the diagnosed source builder should remain live");
    let resolver = span_builder.resolver();
    let literal_range = literal_span.resolve_with(resolver);
    assert_eq!(
        source.get(literal_range.start() as usize..literal_range.end() as usize),
        Some(format!("\"{quoted}\"").as_str())
    );
    let whole_range = whole_source.resolve_with(resolver);
    assert_eq!(whole_range.start(), 0);
    assert_eq!(whole_range.end(), source.len() as u32);
}

#[test]
fn aggregation_diagnostics_keep_distinct_source_ids_in_authored_order() {
    // Each source prepares on its own; contract normalisation during aggregation diagnoses both
    // in authored order while retaining their distinct source identities.
    let sources = [
        "$config\nbad_one #Bool = other\n",
        "$config\nbad_two #Bool = other\n",
    ];
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let options = HeaderParseOptions::default();
    let styles = StyleDirectiveRegistry::built_ins();
    let context = HeaderTestPrepareContext {
        source_id: SourceId::COMPILATION_ROOT,
        options: &options,
        style_directives: &styles,
    };
    let mut builders = [ExtendedSpanBuilder::new(), ExtendedSpanBuilder::new()];
    let mut outputs = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        outputs.push(
            prepare_test_source_file(
                source,
                Path::new(if index == 0 {
                    "src/@entry.moth"
                } else {
                    "src/helper.moth"
                }),
                &HeaderTestPrepareContext {
                    source_id: SourceId::from_index(index + 1),
                    ..context
                },
                &mut string_table,
                0,
                0,
                &mut builders[index],
                &mut path_fork,
            )
            .expect("declaration shells prepare"),
        );
    }
    let failure = prepare_header_syntax(
        &mut outputs,
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .err()
    .expect("invalid source contracts fail aggregation");
    let diagnostics = compact_bag_for_test(expect_aggregation_diagnostics(failure), None);
    assert_eq!(diagnostics.len(), 2);
    for (index, diagnostic) in diagnostics.views().enumerate() {
        let span =
            diagnostic_primary_span(diagnostic).expect("aggregation retains primary source span");
        assert_eq!(span.source(), SourceId::from_index(index + 1));
        let range = span.resolve_with(builders[index].resolver_for(span.source()));
        assert_eq!(
            &sources[index][range.start() as usize..range.end() as usize],
            "other"
        );
    }
}

#[test]
fn preparation_related_labels_keep_the_continuation_comma_and_name() {
    let source = "-- é🦋\n@core/math sin,\nvalue = 1\n";
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut spans = ExtendedSpanBuilder::new();
    let options = HeaderParseOptions::default();
    let styles = StyleDirectiveRegistry::built_ins();
    let path = Path::new("src/@entry.moth");
    let context = HeaderTestPrepareContext {
        source_id: SourceId::from_index(4),
        options: &options,
        style_directives: &styles,
    };
    let failure = prepare_test_source_file(
        source,
        path,
        &context,
        &mut strings,
        0,
        0,
        &mut spans,
        &mut path_fork,
    )
    .err()
    .expect("continued clause must diagnose statement");
    let FileFrontendPrepareFailure::Diagnosed(error) = failure else {
        panic!("expected source diagnostic");
    };
    let diagnostic_bag = diagnostic_view_for_test(error.diagnostic);
    let diagnostic = diagnostic_bag
        .first()
        .expect("per-file preparation diagnostic should compact");
    let primary_span = diagnostic_primary_span(diagnostic)
        .expect("per-file preparation captures the primary name span");
    assert_eq!(primary_span.source(), context.source_id);
    let primary_range = primary_span.resolve_with(spans.resolver_for(primary_span.source()));
    assert_eq!(
        &source[primary_range.start() as usize..primary_range.end() as usize],
        "value"
    );
    assert_eq!(diagnostic.durable_labels().count(), 1);
    let span =
        diagnostic_label_span(diagnostic, 0).expect("per-file preparation captures related labels");
    assert_eq!(span.source(), context.source_id);
    let range = span.resolve_with(spans.resolver_for(span.source()));
    assert_eq!(&source[range.start() as usize..range.end() as usize], ",");
}

#[test]
fn diagnosed_header_failure_keeps_source_identity_and_extended_span_owner() {
    let quoted = "x".repeat(1500);
    let source = format!("value = \"{quoted}\"\n$export\n");
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let interned_path = path_fork
        .try_intern_filesystem_path(&file_path, &mut string_table)
        .expect("test path should be UTF-8");
    let source_id = SourceId::from_index(7);
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = tokenize(
        &source,
        interned_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        source_id,
        &mut span_builder,
    )
    .expect("source should tokenize");
    let (owner, path_syntax) = super::canonical_handoff(file_tokens);
    let long_span = {
        let range = owner
            .full_range()
            .expect("canonical source range should fit");
        let mut cursor = owner
            .cursor(range)
            .expect("canonical source cursor should fit");
        loop {
            let token = cursor
                .advance()
                .expect("source should contain a string literal");
            if token.tag() == TokenTag::STRING_SLICE_LITERAL {
                break token.span();
            }
            assert!(!token.is_eof(), "source should contain a string literal");
        }
    };
    let expected_range = long_span.resolve_with(span_builder.resolver_for(source_id));

    let error = match parse_file_headers_with_table(
        owner,
        interned_path,
        path_syntax,
        &HeaderParseOptions::default(),
        &mut string_table,
        &mut path_fork,
        0,
        0,
        &mut span_builder,
    ) {
        Err(FileFrontendPrepareFailure::Diagnosed(error)) => error,
        Ok(_) => panic!("a dangling `$export` should diagnose during header preparation"),
        Err(FileFrontendPrepareFailure::Infrastructure(error)) => {
            panic!("header syntax should diagnose, not fail infrastructure: {error:?}")
        }
    };

    assert!(
        error.warnings.as_slice().is_empty(),
        "a dangling `$export` should not emit preparation warnings"
    );
    let diagnostic_bag = diagnostic_view_for_test(error.diagnostic);
    let diagnostic = diagnostic_bag
        .first()
        .expect("dangling `$export` diagnostic should compact");
    let diagnostic_span = diagnostic_primary_span(diagnostic)
        .expect("a dangling `$export` should retain its source span");
    assert_eq!(diagnostic_span.source(), source_id);
    let diagnostic_range =
        diagnostic_span.resolve_with(span_builder.resolver_for(diagnostic_span.source()));
    assert_eq!(
        source.get(diagnostic_range.start() as usize..diagnostic_range.end() as usize),
        Some("$export"),
        "the dangling export diagnostic should cover the authored directive keyword"
    );
    let retained_range = long_span.resolve_with(span_builder.resolver_for(source_id));
    assert_eq!(retained_range, expected_range);
    assert_eq!(
        source.get(retained_range.start() as usize..retained_range.end() as usize),
        Some(format!("\"{quoted}\"").as_str()),
        "the diagnosed header must retain the builder that owns its extended token span"
    );
}

#[test]
fn dependency_shell_with_compilation_root_identity_prepares() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let interned_path = path_fork
        .try_intern_filesystem_path(&file_path, &mut string_table)
        .expect("test path should be UTF-8");
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = tokenize(
        "@core/math\n",
        interned_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("tokenization should succeed");

    let (owner, path_syntax) = super::canonical_handoff(file_tokens);
    let output = prepare_file_from_tokens(
        owner,
        interned_path,
        path_syntax,
        &HeaderParseOptions::default(),
        &mut string_table,
        0,
        0,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("a dependency shell with a compilation-root identity should prepare");

    assert_eq!(output.file_id, SourceId::COMPILATION_ROOT);
    assert_eq!(
        output.file_dependency_clauses[0]
            .dependency
            .dependency_shell_id
            .source,
        SourceId::COMPILATION_ROOT
    );
}
