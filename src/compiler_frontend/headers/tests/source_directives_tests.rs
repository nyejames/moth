//! Source-directive recognition and attachment tests.
//!
//! WHAT: covers source-modifier recognition, attachment and placement diagnostics, including the
//!       prepared-file exclusion of `$export` operands that AST rejects.
//! WHY: directive attachment spans header parsing and AST body dispatch; these cases keep the
//!       authored spans and the recorded attachment fact on one focused owner.

use super::*;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    CaseConflictingPublicExportRouteView, InvalidReceiverDeclarationCode,
    InvalidReceiverDeclarationView, InvalidTraitKeywordUsageView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateDirectiveCode, InvalidTemplateDirectiveView,
};
use crate::compiler_frontend::compiler_messages::{InvalidTraitKeywordUsageReason, PathKind};
use crate::compiler_frontend::declaration_syntax::declaration_shell::DeclarationSyntax;
use crate::compiler_frontend::execution_constraints::ExecutionConstraint;
use crate::compiler_frontend::headers::parse_file_headers::parse_file_headers_with_table;
use crate::compiler_frontend::module_metadata::DocumentationTarget;
use crate::compiler_frontend::tests::parse_support::URL_FILE;
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, assert_ast_diagnostic, ast_error_label_spans, ast_error_primary_span,
    ast_first_error_rendered_message, parse_single_file_ast_diagnostic,
};

fn assert_directive_reason<'a>(
    errors: &'a HeaderTestDiagnostics,
    expected: InvalidTemplateDirectiveCode,
) -> DiagnosticView<'a> {
    let diagnostic = errors
        .diagnostics
        .first()
        .expect("the directive failure should compact to one record");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0021");
    let facts = diagnostic
        .family_view::<InvalidTemplateDirectiveView>()
        .expect("the failure should retain typed directive facts");
    assert_eq!(facts.reason, expected);
    diagnostic
}

fn earlier_directive_span(diagnostic: DiagnosticView<'_>) -> Option<SourceSpan> {
    diagnostic.durable_labels().find_map(|label| {
        matches!(label.message, DurableLabelMessage::EarlierDirective).then_some(())?;
        durable_label_span(label.site)
    })
}

fn previous_declaration_span(diagnostic: DiagnosticView<'_>) -> Option<SourceSpan> {
    diagnostic.durable_labels().find_map(|label| {
        matches!(label.message, DurableLabelMessage::PreviousDeclaration).then_some(())?;
        durable_label_span(label.site)
    })
}

fn durable_label_span(site: SiteRef<'_>) -> Option<SourceSpan> {
    match site {
        SiteRef::Absent => None,
        SiteRef::Local(span) | SiteRef::Foreign { span, .. } => Some(span),
    }
}

fn config_header(headers: &BoundModuleHeaders) -> &Header {
    headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Constant { .. }))
        .expect("the marked compile-time binding should produce a constant header")
}

fn config_declaration(headers: &BoundModuleHeaders) -> &DeclarationSyntax {
    let HeaderKind::Constant { declaration } = &config_header(headers).kind else {
        panic!("expected a compile-time constant header");
    };
    declaration
}

fn config_header_from(headers: &[Header]) -> &Header {
    headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Constant { .. }))
        .expect("the marked compile-time binding should produce a constant header")
}

#[test]
fn config_modifier_attaches_to_a_typed_compile_time_binding() {
    // The modifier attaches to the declaration shell at the header stage; source contract
    // normalization reads that shell's own type annotation and initializer.
    let source = "$config\napi_url #String = \"https://example.test\"\n";
    let mut string_table = StringTable::new();
    let (output, _span_builder) = prepare_single_file(
        source,
        std::path::Path::new("src/@entry.moth"),
        std::path::Path::new("src/@entry.moth"),
        &mut string_table,
    );

    let header = config_header_from(&output.headers);
    let HeaderKind::Constant { declaration } = &header.kind else {
        panic!("expected a compile-time constant header");
    };
    assert!(declaration.binding_mode.is_compile_time());
    assert!(
        !matches!(declaration.type_annotation, ParsedTypeRef::Inferred),
        "the attachment requires an explicitly typed binding"
    );
    assert!(
        declaration.config_contract.is_some(),
        "the attached modifier must be recorded on the declaration shell"
    );
}

#[test]
fn config_modifier_attaches_across_comment_only_lines() {
    let source = "$config\n-- endpoint\n-- deployed per environment\napi_url #String = \"x\"\n";
    let headers = expect_header_success(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "comment-only lines must not break attachment",
    );

    assert!(
        !matches!(
            config_declaration(&headers).type_annotation,
            ParsedTypeRef::Inferred
        ),
        "the declaration keeps the authored explicit annotation"
    );
}

#[test]
fn blank_line_breaks_config_attachment() {
    let source = "$config\n\napi_url #String = \"x\"\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "a blank line must break attachment",
    );

    let diagnostic =
        assert_directive_reason(&errors, InvalidTemplateDirectiveCode::DanglingModifier);
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "$config", 0)),
        "the dangling modifier is reported at its own authored span"
    );
}

#[test]
fn blank_line_between_comment_lines_breaks_config_attachment() {
    let source = "$config\n-- first\n\n-- second\napi_url #String = \"x\"\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "a blank line inside a comment run must break attachment",
    );

    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::DanglingModifier);
}

#[test]
fn config_modifier_at_eof_is_dangling() {
    let source = "$config\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "a modifier at end of file has no target",
    );

    let diagnostic =
        assert_directive_reason(&errors, InvalidTemplateDirectiveCode::DanglingModifier);
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "$config", 0))
    );
}

#[test]
fn config_modifier_before_a_non_declaration_is_wrong_target() {
    let source = "$config\nvalue = 1\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "a runtime statement is a present ineligible directive target",
    );

    let diagnostic = assert_directive_reason(&errors, InvalidTemplateDirectiveCode::WrongTarget);
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "$config", 0))
    );
}

#[test]
fn config_followed_directive_matrix_orders_context_before_duplicate() {
    // Name resolution precedes the pending-modifier comparison. A known template-only name is a
    // wrong-context use, while the same source-modifier name is the duplicate case.
    let cases = [
        (
            "$config\n$html\nvalue #= 1\n",
            InvalidTemplateDirectiveCode::WrongContext,
            "$html",
            0,
        ),
        (
            "$config\n$config\nvalue #= 1\n",
            InvalidTemplateDirectiveCode::DuplicateModifier,
            "$config",
            1,
        ),
    ];

    for (source, expected, directive, occurrence) in cases {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
            "the second directive must be classified before attachment",
        );
        let diagnostic = assert_directive_reason(&errors, expected);
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, directive, occurrence)),
            "the diagnostic is reported at the incoming directive's authored span"
        );
    }
}

#[test]
fn duplicate_config_modifiers_cite_both_authored_spans() {
    let source = "$config\n$config\napi_url #String = \"x\"\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "a repeated source modifier must be rejected",
    );

    let diagnostic =
        assert_directive_reason(&errors, InvalidTemplateDirectiveCode::DuplicateModifier);
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "$config", 1))
    );
    assert_eq!(
        earlier_directive_span(diagnostic),
        Some(source_span_for(source, "$config", 0)),
        "the diagnostic labels the first authored modifier"
    );
}

#[test]
fn config_modifier_operand_is_a_malformed_operand() {
    let source = "$config(\"x\")\napi_url #String = \"x\"\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "a source modifier accepts no operand",
    );

    let diagnostic =
        assert_directive_reason(&errors, InvalidTemplateDirectiveCode::UnexpectedArguments);
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "(", 0)),
        "the malformed operand is reported at the operand span"
    );
}

#[test]
fn config_attachment_observes_crlf_boundaries() {
    let attached = "$config\r\napi_url #String = \"x\"\r\n";
    let headers = expect_header_success(
        parse_single_file_headers_with_entry(attached, "src/@entry.moth", "src/@entry.moth"),
        "CRLF after a source modifier should attach like LF",
    );
    assert!(
        !matches!(
            config_declaration(&headers).type_annotation,
            ParsedTypeRef::Inferred
        ),
        "the declaration keeps the authored explicit annotation"
    );

    let broken = "$config\r\n\r\napi_url #String = \"x\"\r\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(broken, "src/@entry.moth", "src/@entry.moth"),
        "a CRLF blank line should break attachment like LF",
    );
    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::DanglingModifier);
}

#[test]
fn template_head_directive_in_source_is_wrong_context() {
    let source = "$html\nvalue #= 1\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "a template-head directive is not a source modifier",
    );

    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::WrongContext);
}

#[test]
fn config_modifier_rejects_an_inferred_compile_time_binding() {
    let source = "$config\nvalue #= 1\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "`$config` requires an explicit type annotation",
    );

    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::WrongTarget);
}

#[test]
fn config_modifier_rejects_a_non_binding_declaration() {
    let source = "$config\nload {input Bool  -> Bool:\n    return input\n}\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "`$config` cannot modify a function declaration",
    );

    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::WrongTarget);
}

#[test]
fn config_modifier_inside_a_function_body_is_wrong_target() {
    let source = "load {input Bool  -> Bool:\n    $config\n    return input\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.wrong_target"),
    );
    let facts = diagnostic
        .family_view::<InvalidTemplateDirectiveView>()
        .expect("the nested directive keeps its typed facts");
    assert_eq!(facts.reason, InvalidTemplateDirectiveCode::WrongTarget);
}

#[test]
fn config_modifier_inside_an_ordinary_map_value_is_wrong_target() {
    let source = "f #= [\"key\" ->\n    $config\n]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.wrong_target"),
    );
    let facts = diagnostic
        .family_view::<InvalidTemplateDirectiveView>()
        .expect("the map-value directive keeps its typed facts");
    assert_eq!(facts.reason, InvalidTemplateDirectiveCode::WrongTarget);
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "$config", 0)),
        "the map-value directive is reported at its own span"
    );
}

#[test]
fn export_modifier_marks_only_its_next_declaration_public() {
    let source =
        "$export\nButton = ( label String )\nprivate_helper {  -> String:\n    return \"x\"\n}\n";
    let headers = expect_header_success(
        parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
        "a facade should accept per-declaration `$export`",
    );

    let public_headers: Vec<_> = headers
        .headers
        .iter()
        .filter(|header| header.export_mode.is_public())
        .collect();
    assert_eq!(public_headers.len(), 1, "only the marked struct is public");
    assert!(
        public_headers[0].export_mode.route().is_none(),
        "an operand-free `$export` keeps the root destination"
    );
    assert!(
        matches!(public_headers[0].kind, HeaderKind::Custom { ref members, .. } if members.variants.is_empty())
    );

    let private_helper = headers
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Function { .. }))
        .expect("the unmarked helper should still parse");
    assert_eq!(private_helper.export_mode, HeaderExportMode::Private);
}

#[test]
fn export_modifier_marks_a_direct_selection_dependency_public() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let output = prepare_active_root_with_role(
        "$export\n@button Button, render as render_button\n",
        &PathBuf::from("src/@mod.moth"),
        ModuleRootRole::Normal,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("a facade should accept an exported direct-selection clause");

    assert_eq!(output.file_dependency_clauses.len(), 1);
    assert_eq!(
        output.file_dependency_clauses[0].export_mode,
        HeaderExportMode::Public { route: None }
    );
    let selections = output.file_dependency_clauses[0]
        .selections(&output.dependency_selections)
        .expect("the exported clause retains its selections");
    assert_eq!(selections.len(), 2);
    assert_eq!(
        string_table.resolve(selections[0].source_name),
        "Button",
        "an unaliased selection keeps its source name"
    );
    assert_eq!(
        string_table.resolve(selections[1].source_name),
        "render",
        "an aliased selection keeps its authored source name"
    );
    assert_eq!(
        string_table.resolve(selections[1].local_name()),
        "render_button"
    );
}

#[test]
fn facade_method_selections_keep_names_and_exact_spans_through_aggregation() {
    let source = "$export\r\n-- Publish the operations\r\nMeter.measure, Dial.read,\r\n\
                  -- Continue the list\r\n    Meter.reset\r\n\
                  $export\r\nvisible #= 1\r\n";
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut spans = ExtendedSpanBuilder::new();
    let provisional_id = SourceId::from_index(0);
    let provisional_path = path_fork
        .try_intern_portable_path("src/@package.moth", &mut strings)
        .expect("logical path should intern");
    let options = HeaderParseOptions {
        selected_file: Some((
            provisional_id,
            FileRole::ActiveApiOnlyModuleRoot(ModuleRootRole::Support),
        )),
        ..Default::default()
    };
    let tokens = tokenize(
        source,
        provisional_path,
        TokenizerEntryMode::SourceFile,
        &StyleDirectiveRegistry::built_ins(),
        &mut strings,
        &mut path_fork,
        provisional_id,
        &mut spans,
    )
    .expect("the support facade should tokenize");
    let (owner, path_syntax) = canonical_handoff(tokens);
    let mut output = parse_file_headers_with_table(
        owner,
        provisional_path,
        path_syntax,
        &options,
        &mut strings,
        &mut path_fork,
        0,
        0,
        &mut spans,
    )
    .expect("the support facade should retain selections before file identity is finalized");

    assert!(output.authored_dependencies().next().is_none());
    assert!(output.structural_file_references.references().is_empty());
    assert!(
        output
            .headers
            .iter()
            .all(|header| header.local_ordering_hints.is_empty())
    );

    let mut merged_strings = StringTable::new();
    merged_strings.intern("earlier_symbol");
    let remap = merged_strings.merge_from(&strings);
    let mut merged_paths = PathInternerFork::empty();
    let path_remap = merged_paths
        .merge_delta_from(&path_fork, &remap)
        .expect("prepared paths should remap");
    output.remap_string_ids(&remap).expect("names should remap");
    output
        .remap_path_ids(&path_remap)
        .expect("paths should remap");

    let final_id = SourceId::from_index(1);
    let final_path = merged_paths
        .try_intern_portable_path("lib/@package.moth", &mut merged_strings)
        .expect("logical path should intern");
    output
        .rebind_source_identity(final_id, final_path, &mut merged_paths)
        .expect("selection spans should rebind with the facade");
    output
        .freeze_path_syntax(&merged_strings, &mut merged_paths)
        .expect("final facade spans should use the final source identity");

    let headers = prepare_and_bind_headers_result(
        vec![output],
        std::slice::from_mut(&mut spans),
        &ExternalPackageRegistry::new(),
        ExternalImportSourceResolutions::default(),
        None,
        &mut merged_strings,
        &mut merged_paths,
    )
    .expect("binding should not treat selections as dependencies or declarations");
    let symbols = headers.module_symbols;
    let selections = &symbols.receiver_method_selections_by_source[&final_path];
    let expected = [
        ("Meter", 0, "measure"),
        ("Dial", 0, "read"),
        ("Meter", 1, "reset"),
    ];
    assert_eq!(selections.len(), expected.len());
    for (selection, (receiver, occurrence, method)) in selections.iter().zip(expected) {
        assert_eq!(merged_strings.resolve(selection.receiver), receiver);
        assert_eq!(merged_strings.resolve(selection.method), method);
        assert_eq!(
            selection.receiver_span,
            SourceSpan::new(
                final_id,
                source_span_for(source, receiver, occurrence).local(),
            )
        );
        assert_eq!(
            selection.method_span,
            SourceSpan::new(final_id, source_span_for(source, method, 0).local())
        );
    }

    let [ordinary_header] = headers.headers.as_slice() else {
        panic!("only the ordinary public declaration should create a header");
    };
    let name = merged_paths
        .component(ordinary_header.declaration_path)
        .expect("the declaration should have a name");
    assert_eq!(merged_strings.resolve(name), "visible");
    assert_eq!(
        ordinary_header.export_mode,
        HeaderExportMode::Public { route: None }
    );
}

#[test]
fn facade_method_selections_reject_non_pair_list_syntax() {
    for (source, unexpected, code) in [
        ("$export\nMeter.read as get\n", "as", "MOTH-SYNTAX-0001"),
        ("$export\nMeter. *\n", "*", "MOTH-SYNTAX-0002"),
        ("$export\nMeter.read,\n", ",", "MOTH-SYNTAX-0003"),
        (
            "$export\nMeter.read Dial.read\n",
            "Dial",
            "MOTH-SYNTAX-0001",
        ),
        (
            "$export\nMeter.read, Dial as Alias\n",
            "as",
            "MOTH-SYNTAX-0001",
        ),
        (
            "$export\nMeter.read,\n@provider Dial\n",
            "@provider",
            "MOTH-SYNTAX-0002",
        ),
    ] {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
            "method selections require comma-separated receiver and method pairs",
        );
        let diagnostic = errors
            .diagnostics
            .first()
            .expect("expected list syntax error");
        assert_eq!(diagnostic.descriptor().code, code, "{source}");
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, unexpected, 0)),
            "{source}"
        );
    }
}

#[test]
fn facade_method_selections_require_an_attached_bare_export() {
    for (source, offending, reason) in [
        (
            "$export\nMeter.read()\n",
            "$export",
            InvalidTemplateDirectiveCode::WrongTarget,
        ),
        (
            "$export\nMeter.value = 1\n",
            "$export",
            InvalidTemplateDirectiveCode::WrongTarget,
        ),
        (
            "$export @route\nMeter.read\n",
            "$export",
            InvalidTemplateDirectiveCode::WrongTarget,
        ),
        (
            "$export @route\nThis.read\n",
            "$export",
            InvalidTemplateDirectiveCode::WrongTarget,
        ),
        (
            "$export $fast_math\nMeter.read\n",
            "$fast_math",
            InvalidTemplateDirectiveCode::WrongTarget,
        ),
        (
            "$export $fast_math\nThis.read\n",
            "$export",
            InvalidTemplateDirectiveCode::WrongTarget,
        ),
        (
            "$export\nThis\n",
            "$export",
            InvalidTemplateDirectiveCode::WrongTarget,
        ),
        (
            "$export\n\nMeter.read\n",
            "$export",
            InvalidTemplateDirectiveCode::DanglingModifier,
        ),
        (
            "$export Meter.read\n",
            "Meter",
            InvalidTemplateDirectiveCode::InvalidExportRouteOperand,
        ),
    ] {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
            "method selections require bare `$export` on the preceding line",
        );
        let diagnostic = assert_directive_reason(&errors, reason);
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, offending, 0)),
            "{source}"
        );
    }

    let source = "$export\nMeter.read\nDial.read\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
        "a newline without a comma ends the export; the next dotted name is unannotated",
    );
    let diagnostic = errors
        .diagnostics
        .first()
        .expect("expected facade runtime error");
    assert!(diagnostic_has_family::<
        names_declarations::InvalidTopLevelRuntimeStatementView,
    >(&diagnostic,));
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "Dial", 0))
    );
}

#[test]
fn facade_method_selections_do_not_accept_reserved_trait_keywords() {
    use InvalidTraitKeywordUsageReason::{MustOutsideTraitSyntax, ThisOutsideTraitSyntax};

    for (source, keyword, reason) in [
        ("$export\nThis.read\n", "This", ThisOutsideTraitSyntax),
        (
            "$export\nMeter.read,\n    This.read\n",
            "This",
            ThisOutsideTraitSyntax,
        ),
        ("$export\nMeter.This\n", "This", ThisOutsideTraitSyntax),
        ("$export\nmust.read\n", "must", MustOutsideTraitSyntax),
    ] {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
            "reserved trait keywords cannot name a selection",
        );
        let diagnostic = errors
            .diagnostics
            .first()
            .expect("expected reserved keyword error");
        assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0076", "{source}");
        assert_eq!(
            diagnostic
                .family_view::<InvalidTraitKeywordUsageView>()
                .expect("the diagnostic should retain the keyword reason")
                .reason,
            reason,
            "{source}"
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, keyword, 0)),
            "{source}"
        );
    }
}

#[test]
fn export_modifier_rejects_a_namespace_dependency() {
    let source = "$export\n@button\n";
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let failure = match prepare_active_root_with_role(
        source,
        &PathBuf::from("src/@mod.moth"),
        ModuleRootRole::Normal,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    ) {
        Ok(_) => panic!("a public dependency needs explicit direct selections"),
        Err(failure) => failure,
    };

    let FileFrontendPrepareFailure::Diagnosed(error) = failure else {
        panic!("the extra fixture should diagnose the namespace export");
    };
    let diagnostics = diagnostic_view_for_test(error.diagnostic);
    assert!(diagnostics.views().any(|diagnostic| {
        diagnostic_has_family::<generics_traits_api::InvalidExportTargetView>(&diagnostic)
    }));
}

#[test]
fn export_modifier_is_rejected_outside_api_facade_roots() {
    let source = "$export\nvalue #= 1\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "entry roots have no public export surface",
    );

    let diagnostic = assert_directive_reason(
        &errors,
        InvalidTemplateDirectiveCode::DirectiveNotAllowedHere,
    );
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "$export", 0))
    );
}

#[test]
fn export_modifier_does_not_create_a_config_contract() {
    let source = "$export\napi_url #String = \"https://example.test\"\n";
    let mut string_table = StringTable::new();
    let (output, _span_builder) = prepare_api_root_with_fork(
        source,
        std::path::Path::new("src/@mod.moth"),
        &mut string_table,
        &mut PathInternerFork::empty(),
    );

    let header = output
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Constant { .. }))
        .expect("the exported typed constant should parse");
    let HeaderKind::Constant { declaration } = &header.kind else {
        panic!("expected a compile-time constant header");
    };
    assert!(
        declaration.config_contract.is_none(),
        "`$export` must not turn the constant into a build-input contract"
    );
    assert!(
        declaration.initializer_range.is_some(),
        "the exported typed constant keeps its required initializer"
    );
}

#[test]
fn export_modifier_typed_constant_still_requires_an_initializer() {
    let source = "$export\napi_url #String\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
        "`$export` must not admit a missing initializer",
    );

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<names_declarations::MissingDeclarationInitializerView>()
            .is_some()
    }));
}

#[test]
fn config_modifier_before_a_dependency_is_wrong_target() {
    let source = "$config\n@button Button\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "`$config` cannot modify a dependency clause",
    );

    let diagnostic = assert_directive_reason(&errors, InvalidTemplateDirectiveCode::WrongTarget);
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "$config", 0))
    );
}

#[test]
fn export_modifier_before_executable_syntax_is_wrong_target() {
    let source = "$export\nvalue = 1\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
        "`$export` must not skip an executable statement",
    );

    let diagnostic = assert_directive_reason(&errors, InvalidTemplateDirectiveCode::WrongTarget);
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "$export", 0))
    );
}

#[test]
fn facade_export_does_not_permit_runtime_fragment() {
    let source = "$export\n$runtime\n[: hello ]\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
        "`$export` must not leak past a runtime template",
    );

    let diagnostic = assert_directive_reason(
        &errors,
        InvalidTemplateDirectiveCode::DirectiveNotAllowedHere,
    );
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "$runtime", 0))
    );
}

#[test]
fn statement_documentation_keeps_its_file_references() {
    // Only `$export` is impossible inside a retained body, so its operand row is consumed while
    // the AST owns that rejection. Documentation stays an ordinary expression and its content
    // path remains graph-active.
    let source =
        "load {  -> Bool:\n    --[:[@docs/intro.mtf]]\n    value = true\n    return value\n}\n";
    let mut string_table = StringTable::new();
    let (output, _span_builder) = prepare_api_root_with_fork(
        source,
        std::path::Path::new("src/@mod.moth"),
        &mut string_table,
        &mut PathInternerFork::empty(),
    );

    let references = output.structural_file_references.references();
    assert_eq!(
        references.len(),
        1,
        "a documentation path must stay an ordinary file reference"
    );
    assert_eq!(references[0].class, URL_FILE);
    assert_eq!(
        references[0].span,
        source_span_for(source, "@docs/intro.mtf", 0)
    );
}

#[test]
fn valid_top_level_export_route_stays_a_namespace_operand() {
    // The accepted route surface is namespace-only, so preparation must not queue a provider or
    // content source for the route path itself.
    let source = "$export @forms\nButton = ( label String )\n";
    let mut string_table = StringTable::new();
    let (output, _span_builder) = prepare_api_root_with_fork(
        source,
        std::path::Path::new("src/@mod.moth"),
        &mut string_table,
        &mut PathInternerFork::empty(),
    );

    assert!(
        output.structural_file_references.references().is_empty(),
        "a legal export route must not become a structural file reference"
    );
}

fn assert_export_operand_left_no_path_facts(output: &FileFrontendPrepareOutput, source: &str) {
    assert!(
        output.qualified_references.is_empty(),
        "an export operand must not become a qualified occurrence: {source}"
    );
    assert!(
        output.structural_file_references.references().is_empty(),
        "an export operand must not become a structural file reference: {source}"
    );
}

#[test]
fn export_operands_inside_retained_ranges_are_consumed() {
    // An export that can never attach to an eligible target is rejected by AST, but its authored
    // operand row must never become a Stage 0 provider, content or ordering fact first.
    let sources = [
        "render {  -> String:\n    $export @docs.mtf\n    return \"x\"\n}\n",
        "render {  -> String:\n    $export @missing symbol\n    return \"x\"\n}\n",
        "render {  -> String:\n    if true {\n        $export @missing symbol\n        return \"x\"\n    }\n    return \"y\"\n}\n",
        "load #{  -> Bool:\n    $export @helper value\n    return true\n}\n",
        "count #I32 = cast \"0\" catch {\n    $export @missing extra\n    then 0\n}\n",
        "load {value I32 = cast \"0\" catch {\n    $export @missing extra\n    then 0\n  }\n  -> I32:\n    return value\n}\n",
        "helper #= 1\n\nrender {  -> String:\n    return $export @helper value\n}\n",
        "render {  -> String:\n    return ($export @missing symbol)\n}\n",
        "classify {value I32  -> I32:\n    if value {\n        case 1: return 1\n        $export @forms\n        case 2: return 2\n    }\n}\n",
        "classify {value I32  -> I32:\n    if value {\n        case 1: return 1\n        $export @forms\n        case 2\n    }\n}\n",
        "render {flag Bool  -> String:\n    if flag { return \"yes\"\n    else: $export @forms\n    }\n    return \"no\"\n}\n",
        "render {  -> String:\n    $export @forms\n    $export @forms\n    return \"x\"\n}\n",
        "render {  -> String:\n    $export\n    return \"x\"\n}\n",
        "load {  -> Bool:\n    $fast_math$export @forms\n    return true\n}\n",
        "render {  -> String:\n    return [: [$export @missing symbol: body] ]\n}\n",
    ];
    for source in sources {
        let mut string_table = StringTable::new();
        let mut span_builder = ExtendedSpanBuilder::new();
        let output = prepare_active_root_with_role(
            source,
            std::path::Path::new("src/@mod.moth"),
            ModuleRootRole::Normal,
            &mut string_table,
            &mut span_builder,
            &mut PathInternerFork::empty(),
        )
        .unwrap_or_else(|failure| panic!("source failed preparation: {source}\n{failure:?}"));
        assert_export_operand_left_no_path_facts(&output, source);
    }
}

#[test]
fn export_operand_inside_the_entry_start_body_is_consumed() {
    let source = "value = 1\n\nif value is 1 {\n    $export @docs.mtf\n    value = 2\n}\n";
    let mut string_table = StringTable::new();
    let (output, _span_builder) = prepare_single_file_with_fork(
        source,
        std::path::Path::new("src/@entry.moth"),
        std::path::Path::new("src/@entry.moth"),
        &mut string_table,
        &mut PathInternerFork::empty(),
    );
    assert_export_operand_left_no_path_facts(&output, source);
}

#[test]
fn export_operand_only_leaves_trailing_paths_to_ordinary_discovery() {
    // Only the immediate route operand is directive-owned. Later path tokens on the malformed
    // line keep ordinary conservative discovery, so their provider occurrence survives.
    let source =
        "render {  -> String:\n    $export @route leaf as @missing symbol\n    return \"x\"\n}\n";
    let mut string_table = StringTable::new();
    let mut span_builder = ExtendedSpanBuilder::new();
    let output = prepare_active_root_with_role(
        source,
        std::path::Path::new("src/@mod.moth"),
        ModuleRootRole::Normal,
        &mut string_table,
        &mut span_builder,
        &mut PathInternerFork::empty(),
    )
    .unwrap_or_else(|failure| panic!("source failed preparation: {source}\n{failure:?}"));

    assert_eq!(output.qualified_references.len(), 1);
    assert_eq!(
        output.qualified_references[0].dependency.span,
        source_span_for(source, "@missing", 0),
        "the trailing provider selection keeps its authored span"
    );
    assert!(
        output.structural_file_references.references().is_empty(),
        "the route operand must not become a file value and `leaf` is not a path"
    );
}

#[test]
fn export_modifier_attaches_across_comments_and_crlf() {
    let source = "$export\n-- public name\nlabel #= \"x\"\n";
    let headers = expect_header_success(
        parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
        "comment-only lines must not break `$export` attachment",
    );
    assert!(headers.headers.iter().any(|header| {
        matches!(header.kind, HeaderKind::Constant { .. }) && header.export_mode.is_public()
    }));

    let crlf = "$export\r\nlabel #= \"x\"\r\n";
    let headers = expect_header_success(
        parse_single_file_headers_with_entry(crlf, "src/@mod.moth", "src/@entry.moth"),
        "CRLF after `$export` should attach like LF",
    );
    assert!(headers.headers.iter().any(|header| {
        matches!(header.kind, HeaderKind::Constant { .. }) && header.export_mode.is_public()
    }));
}

#[test]
fn blank_line_breaks_export_attachment() {
    let source = "$export\n\nlabel #= \"x\"\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
        "a blank physical line has no eligible target",
    );

    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::DanglingModifier);
}

#[test]
fn export_modifier_rejects_operands() {
    let cases = [
        ("$export(\"x\")\nvalue #= 1\n", "(", 0),
        ("$export:\nvalue #= 1\n", ":", 0),
        ("$export value #= 1\n", "value", 0),
    ];

    for (source, needle, occurrence) in cases {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
            "`$export` accepts at most one bare route operand",
        );
        let diagnostic = assert_directive_reason(
            &errors,
            InvalidTemplateDirectiveCode::InvalidExportRouteOperand,
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, needle, occurrence)),
            "the operand or block-colon spelling is reported at its own span"
        );
    }
}

#[test]
fn duplicate_export_modifiers_cite_both_authored_spans() {
    let source = "$export\n$export\nvalue #= 1\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
        "a repeated source modifier must be rejected",
    );

    let diagnostic =
        assert_directive_reason(&errors, InvalidTemplateDirectiveCode::DuplicateModifier);
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "$export", 1))
    );
    assert_eq!(
        earlier_directive_span(diagnostic),
        Some(source_span_for(source, "$export", 0)),
        "the diagnostic labels the first authored modifier"
    );
}

#[test]
fn config_and_export_cannot_share_a_constant_target() {
    for source in [
        "$config\n$export\napi_url #String = \"https://example.test\"\n",
        "$export\n$config\napi_url #String = \"https://example.test\"\n",
    ] {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
            "an exported constant cannot also carry a config contract",
        );
        let diagnostic =
            assert_directive_reason(&errors, InvalidTemplateDirectiveCode::WrongTarget);
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, "$export", 0)),
            "$export is the directive whose own target requirement fails"
        );
    }
}

#[test]
fn export_modifier_at_eof_is_dangling() {
    for source in ["$export", "$export\n"] {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
            "a modifier at end of file has no target",
        );
        let diagnostic =
            assert_directive_reason(&errors, InvalidTemplateDirectiveCode::DanglingModifier);
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, "$export", 0))
        );
    }
}

#[test]
fn export_modifier_marks_every_eligible_declaration_kind_public() {
    let source = "$export\nrender {  -> String:\n    return \"x\"\n}\n\n\
$export\nButton = ( label String )\n\n\
$export\nStatus = (: Ready, Failed)\n\n\
$export\nUserId as I32\n\n\
$export\nDISPLAY = {\n    show {This -> String}\n}\n\n\
$export\ninferred #= 1\n\n\
$export\ntyped #I32 = 2\n";
    let headers = expect_header_success(
        parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
        "every eligible declaration kind should accept `$export`",
    );

    let public_headers: Vec<_> = headers
        .headers
        .iter()
        .filter(|header| header.export_mode.is_public())
        .collect();
    assert_eq!(
        public_headers.len(),
        7,
        "function, struct, choice, alias, trait and both constant shapes are public"
    );
    assert!(
        public_headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Function { .. })),
        "the exported function must be public"
    );
    assert!(
        public_headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Custom { ref members, .. } if members.variants.is_empty())),
        "the exported struct must be public"
    );
    assert!(
        public_headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Custom { ref members, .. } if !members.variants.is_empty())),
        "the exported choice must be public"
    );
    assert!(
        public_headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::TypeAlias { .. })),
        "the exported transparent alias must be public"
    );
    assert!(
        public_headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Trait { .. })),
        "the exported trait must be public"
    );
    assert_eq!(
        public_headers
            .iter()
            .filter(|header| matches!(header.kind, HeaderKind::Constant { .. }))
            .count(),
        2,
        "both exported constant shapes must be public"
    );
}

#[test]
fn an_export_prefix_does_not_mask_retired_trait_syntax() {
    for (source, reason) in [
        (
            "$export\nBox must DISPLAY\n",
            "invalid_declaration.removed_trait_claim",
        ),
        (
            "$export @forms\nDISPLAY must not OTHER\n",
            "invalid_declaration.removed_trait_exclusion",
        ),
    ] {
        let errors = export_route_diagnostics(source);
        let diagnostic = errors
            .diagnostics
            .first()
            .expect("removed syntax diagnostic");
        assert_eq!(diagnostic.reason_key(), Some(reason), "{source}");
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, "must", 0)),
            "{source}"
        );
    }
}

#[test]
fn export_modifier_rejects_a_const_template() {
    let source = "$export\n[if true: hello]\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
        "const templates are not exportable declarations",
    );

    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::WrongTarget);
}

#[test]
fn export_modifier_rejects_a_receiver_method() {
    let source = "Box = ( x I32 )\n\n$export\nvalue {this Box  -> I32:\n    return this.x\n}\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@mod.moth", "src/@entry.moth"),
        "receiver methods are not exported independently",
    );

    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic_has_family::<generics_traits_api::InvalidReceiverDeclarationView>(&diagnostic)
    }));
}

#[test]
fn export_modifier_is_rejected_in_helper_config_and_entry_files() {
    for (file_path, source) in [
        ("src/impl.moth", "$export\nvalue #= 1\n"),
        ("src/impl.moth", "$export\nMeter.read\n"),
        ("src/@config.moth", "$export\nvalue #= 1\n"),
        ("src/@config.moth", "$export\nMeter.read\n"),
        ("src/@entry.moth", "$export\nMeter.read\n"),
    ] {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, file_path, "src/@entry.moth"),
            "only an API facade root may author `$export`",
        );
        assert_directive_reason(
            &errors,
            InvalidTemplateDirectiveCode::DirectiveNotAllowedHere,
        );
    }
}

#[test]
fn export_modifier_is_allowed_in_a_reached_facade() {
    let source = "$export\nMeter.read\n$export\nvalue #= 1\n";
    let headers = expect_header_success(
        parse_single_file_headers_with_reached_role(
            source,
            "src/plugin/@mod.moth",
            FileRole::ReachedApiFacadeRoot(ModuleRootRole::Normal),
        ),
        "a reached facade keeps its export surface",
    );

    let public_header = headers
        .headers
        .iter()
        .find(|header| {
            matches!(header.kind, HeaderKind::Constant { .. }) && header.export_mode.is_public()
        })
        .expect("the reached facade should keep its declaration export");
    let facade = headers
        .module_symbols
        .source_path_for_header(public_header)
        .expect("the declaration should belong to the reached facade");
    let selections = &headers.module_symbols.receiver_method_selections_by_source[&facade];
    let [selection] = selections.as_slice() else {
        panic!("the reached facade should also retain its method selection");
    };
    assert_eq!(selection.method_span, source_span_for(source, "read", 0));
}

#[test]
fn export_modifier_rejects_invalid_dependency_shapes() {
    let cases = [
        (
            "$export\n@impl as impl_ns\n",
            InvalidDependencyCode::InvalidExportTarget,
        ),
        (
            "$export\n@impl Box,\n",
            InvalidDependencyCode::MissingSelectionAfterComma,
        ),
    ];

    for (source, expected) in cases {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let mut span_builder = ExtendedSpanBuilder::new();
        let failure = match prepare_active_root_with_role(
            source,
            &PathBuf::from("src/@mod.moth"),
            ModuleRootRole::Normal,
            &mut string_table,
            &mut span_builder,
            &mut path_fork,
        ) {
            Ok(_) => panic!("an invalid public dependency must be rejected"),
            Err(failure) => failure,
        };
        let FileFrontendPrepareFailure::Diagnosed(error) = failure else {
            panic!("the fixture should diagnose the invalid dependency");
        };
        let diagnostics = diagnostic_view_for_test(error.diagnostic);
        let diagnostic = diagnostics
            .first()
            .expect("the dependency failure should compact to one record");
        match expected {
            InvalidDependencyCode::InvalidExportTarget => assert!(diagnostic_has_family::<
                generics_traits_api::InvalidExportTargetView,
            >(&diagnostic)),
            InvalidDependencyCode::MissingSelectionAfterComma => {
                let facts = diagnostic
                    .family_view::<project_config::InvalidDependencyClauseView>()
                    .expect("trailing comma keeps its dependency-clause diagnostic");
                assert_eq!(
                    facts.reason,
                    InvalidDependencyClauseReason::MissingSelectionAfterComma
                );
            }
        }
    }
}

#[test]
fn exported_namespace_dependencies_report_public_target_before_provider_binding() {
    let cases = [
        ("$export\n@impl\n", "@impl"),
        ("$export\n@impl as impl_ns\n", "@impl"),
        ("$export\n@core/math\n", "@core/math"),
        ("$export\n@drawing.js\n", "@drawing.js"),
        ("$export\n@drawing.js as drawing\n", "@drawing.js"),
    ];

    for (source, path) in cases {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let mut span_builder = ExtendedSpanBuilder::new();
        let failure = match prepare_active_root_with_role(
            source,
            &PathBuf::from("src/@mod.moth"),
            ModuleRootRole::Normal,
            &mut string_table,
            &mut span_builder,
            &mut path_fork,
        ) {
            Ok(_) => panic!("a public namespace dependency must be rejected"),
            Err(failure) => failure,
        };
        let FileFrontendPrepareFailure::Diagnosed(error) = failure else {
            panic!("the fixture should diagnose the public namespace dependency");
        };
        let diagnostics = diagnostic_view_for_test(error.diagnostic);
        let diagnostic = diagnostics
            .first()
            .expect("the dependency failure should compact to one record");
        assert!(
            diagnostic_has_family::<generics_traits_api::InvalidExportTargetView>(&diagnostic),
            "`{source}` must report an invalid public export target"
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, path, 0)),
            "the public-target failure must point at the namespace path for `{source}`"
        );
    }
}

fn export_route_diagnostics(source: &str) -> HeaderTestDiagnostics {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    match prepare_active_root_with_role(
        source,
        &PathBuf::from("src/@mod.moth"),
        ModuleRootRole::Normal,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    ) {
        Ok(_) => panic!("the export route should be rejected"),
        Err(FileFrontendPrepareFailure::Diagnosed(error)) => HeaderTestDiagnostics {
            diagnostics: diagnostic_view_for_test(error.diagnostic),
        },
        Err(FileFrontendPrepareFailure::Infrastructure(error)) => {
            panic!("the export route fixture should diagnose source, not infrastructure: {error:?}")
        }
    }
}

fn rendered_public_route(
    output: &FileFrontendPrepareOutput,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
) -> String {
    let route = output
        .headers
        .iter()
        .find_map(|header| header.export_mode.route())
        .expect("the exported declaration should retain a public route");
    path_fork.render_portable(route.path, string_table, &mut Vec::new())
}

#[test]
fn export_route_is_retained_on_a_declaration() {
    let source = "$export @tables\nButton = ( label String )\n";
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (output, _span_builder) = prepare_api_root_with_fork(
        source,
        std::path::Path::new("src/@mod.moth"),
        &mut string_table,
        &mut path_fork,
    );

    let header = output
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Custom { ref members, .. } if members.variants.is_empty()))
        .expect("the exported struct should parse");
    let route = header
        .export_mode
        .route()
        .expect("`$export @tables` should retain its route");
    assert_eq!(route.span, source_span_for(source, "@tables", 0));
    assert_eq!(
        path_fork.render_portable(route.path, &string_table, &mut Vec::new()),
        "tables"
    );
    assert!(
        output.structural_file_references.references().is_empty(),
        "a route path row must not become a structural file reference"
    );
    assert!(
        output.qualified_references.is_empty(),
        "a route path row must not become a qualified provider reference"
    );
    assert!(
        output.file_dependency_clauses.is_empty(),
        "a declaration route must not create a dependency clause"
    );
}

#[test]
fn export_route_retains_a_multi_component_suffix() {
    let source = "$export @tables/layout\nTableLayout = ( columns I32 )\n";
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (output, _span_builder) = prepare_api_root_with_fork(
        source,
        std::path::Path::new("src/@mod.moth"),
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(
        rendered_public_route(&output, &path_fork, &string_table),
        "tables/layout"
    );
    assert!(output.structural_file_references.references().is_empty());
}

#[test]
fn export_route_is_retained_on_a_support_package_facade() {
    let source = "$export @forms\nButton = ( label String )\n";
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let output = prepare_active_root_with_role(
        source,
        &PathBuf::from("src/@package.moth"),
        ModuleRootRole::Support,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("a support facade should accept a routed export");

    assert_eq!(
        rendered_public_route(&output, &path_fork, &string_table),
        "forms"
    );
}

#[test]
fn export_route_survives_crlf_and_a_comment_only_line() {
    let source = "$export @forms\r\n-- public form\r\nButton = ( label String )\r\n";
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let output = prepare_active_root_with_role(
        source,
        &PathBuf::from("src/@mod.moth"),
        ModuleRootRole::Normal,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("CRLF and a comment-only line must not break route attachment");

    assert_eq!(
        rendered_public_route(&output, &path_fork, &string_table),
        "forms"
    );
}

#[test]
fn documentation_and_route_stack_on_one_target() {
    let source = "--[: Public docs.]\n$export @forms\nButton = ( label String )\n";
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (output, _span_builder) = prepare_api_root_with_fork(
        source,
        std::path::Path::new("src/@mod.moth"),
        &mut string_table,
        &mut path_fork,
    );

    let header = output
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Custom { ref members, .. } if members.variants.is_empty()))
        .expect("the documented exported struct should parse");
    assert!(
        header.source_directives.is_empty(),
        "`export_mode` owns the route and `documents` owns the text"
    );
    assert_eq!(output.documents.len(), 1);
    assert_eq!(
        rendered_public_route(&output, &path_fork, &string_table),
        "forms"
    );
}

#[test]
fn export_route_is_retained_on_a_multi_selection_clause() {
    let source = "$export @forms\n@button Button, render as render_button\n";
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let output = prepare_active_root_with_role(
        source,
        &PathBuf::from("src/@mod.moth"),
        ModuleRootRole::Normal,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("a facade should accept a routed multi-selection export");

    assert_eq!(output.file_dependency_clauses.len(), 1);
    let clause = &output.file_dependency_clauses[0];
    let route = clause
        .export_mode
        .route()
        .expect("the clause should retain its route");
    assert_eq!(route.span, source_span_for(source, "@forms", 0));
    assert_eq!(
        path_fork.render_portable(route.path, &string_table, &mut Vec::new()),
        "forms"
    );
    let selections = clause
        .selections(&output.dependency_selections)
        .expect("the exported clause retains its selections");
    assert_eq!(selections.len(), 2);
    assert_eq!(string_table.resolve(selections[0].source_name), "Button");
    assert!(selections[0].local_alias.is_none());
    assert_eq!(string_table.resolve(selections[1].source_name), "render");
    let alias = selections[1]
        .local_alias
        .as_ref()
        .expect("the second selection carries its authored alias");
    assert_eq!(string_table.resolve(alias.name), "render_button");
    assert_eq!(alias.span, source_span_for(source, "render_button", 0));
    assert!(
        output.structural_file_references.references().is_empty(),
        "neither the provider path nor the route path is a structural file value"
    );
    assert!(output.qualified_references.is_empty());
}

#[test]
fn same_leaf_may_publish_under_distinct_routes() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    prepare_active_root_with_role(
        "$export @forms\n@button Button as Control\n$export @forms/validation\n@widget Button as Control\n",
        &PathBuf::from("src/@mod.moth"),
        ModuleRootRole::Normal,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("one leaf under two distinct routes is two public identities");
}

#[test]
fn two_symbols_may_share_one_route() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    prepare_active_root_with_role(
        "$export @forms\ncells #= 1\n$export @forms\nheading #= 2\n",
        &PathBuf::from("src/@mod.moth"),
        ModuleRootRole::Normal,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("one route is shared by several exported leaves");
}

#[test]
fn case_only_route_conflict_cites_both_route_operands() {
    for (source, earlier, later) in [
        (
            "$export @forms\nButton = ( label String )\n$export @Forms\nLabel = ( text String )\n",
            "@forms",
            "@Forms",
        ),
        (
            "$export @forms/Validation\nButton = ( label String )\n$export @Forms/validation\nLabel = ( text String )\n",
            "@forms/Validation",
            "@Forms/validation",
        ),
    ] {
        let diagnostics = export_route_diagnostics(source);
        let diagnostic = diagnostics
            .diagnostics
            .first()
            .expect("the route conflict should compact to one record");
        assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0092");
        assert!(
            diagnostic
                .family_view::<CaseConflictingPublicExportRouteView>()
                .is_some()
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, later, 0))
        );
        assert_eq!(
            previous_declaration_span(diagnostic),
            Some(source_span_for(source, earlier, 0)),
            "the earlier authored route operand should be the related site"
        );
    }
}

#[test]
fn route_conflict_labels_the_authored_order_across_collection_passes() {
    // The re-export clause comes first in source but is collected after declaration routes, so the
    // diagnostic must order claims by authored source, not by collection pass.
    let source = "$export @Forms\n@button Button\n$export @forms\nLabel = ( text String )\n";
    let diagnostics = export_route_diagnostics(source);
    let diagnostic = diagnostics
        .diagnostics
        .first()
        .expect("the cross-pass route conflict should compact to one record");
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "@forms", 0)),
        "the later authored declaration route is the duplicate"
    );
    assert_eq!(
        previous_declaration_span(diagnostic),
        Some(source_span_for(source, "@Forms", 0)),
        "the earlier authored clause route should be the related site"
    );
}

#[test]
fn parent_and_child_export_routes_remain_legal() {
    let source = "$export @forms\ncells #= 1\n$export @forms/validation\nvalidate #= 2\n";
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    prepare_active_root_with_role(
        source,
        &PathBuf::from("src/@mod.moth"),
        ModuleRootRole::Normal,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("a parent route and its child are distinct public routes");
}

#[test]
fn duplicate_export_routes_cite_both_authored_spans() {
    for source in [
        "$export @a\n$export @b\nButton = ( label String )\n",
        "$export @a $export @b\nButton = ( label String )\n",
    ] {
        let diagnostics = export_route_diagnostics(source);
        let diagnostic = assert_directive_reason(
            &diagnostics,
            InvalidTemplateDirectiveCode::DuplicateModifier,
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, "$export", 1))
        );
        assert_eq!(
            earlier_directive_span(diagnostic),
            Some(source_span_for(source, "$export", 0)),
            "the diagnostic labels the first authored modifier"
        );
    }
}

#[test]
fn export_route_rejects_trailing_tokens_and_second_operands() {
    for (source, needle) in [
        (
            "$export @tables forms\nButton = ( label String )\n",
            "forms",
        ),
        ("$export @a @b\nButton = ( label String )\n", "@b"),
        ("$export @tables(\"x\")\nButton = ( label String )\n", "("),
    ] {
        let diagnostics = export_route_diagnostics(source);
        let diagnostic = assert_directive_reason(
            &diagnostics,
            InvalidTemplateDirectiveCode::InvalidExportRouteOperand,
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, needle, 0)),
            "the offending token owns the operand diagnostic for `{source}`"
        );
    }
}

#[test]
fn export_route_rejects_invalid_path_spellings() {
    for (source, needle, expected) in [
        (
            "$export @/\nButton = ( label String )\n",
            "@/",
            InvalidTemplateDirectiveCode::InvalidExportRoutePublicRoot,
        ),
        (
            "$export @./forms\nButton = ( label String )\n",
            "@./forms",
            InvalidTemplateDirectiveCode::InvalidExportRouteCurrentDirectorySegment,
        ),
        (
            "$export @tables.js\nButton = ( label String )\n",
            "@tables.js",
            InvalidTemplateDirectiveCode::InvalidExportRouteExtensionSegment,
        ),
        (
            "$export @..\nButton = ( label String )\n",
            "@..",
            InvalidTemplateDirectiveCode::InvalidExportRouteParentDirectorySegment,
        ),
        (
            "$export @../forms\nButton = ( label String )\n",
            "@../forms",
            InvalidTemplateDirectiveCode::InvalidExportRouteParentDirectorySegment,
        ),
        (
            "$export @tables.moth\nButton = ( label String )\n",
            "@tables.moth",
            InvalidTemplateDirectiveCode::InvalidExportRouteExtensionSegment,
        ),
        (
            "$export @tables.moth/layout\nButton = ( label String )\n",
            "@tables.moth/layout",
            InvalidTemplateDirectiveCode::InvalidExportRouteExtensionSegment,
        ),
    ] {
        let diagnostics = export_route_diagnostics(source);
        let diagnostic = assert_directive_reason(&diagnostics, expected);
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, needle, 0)),
            "the route operand owns the spelling diagnostic for `{source}`"
        );
    }
}

#[test]
fn export_route_rejects_lexically_invalid_path_components() {
    for (source, expected_prefix, expected_kind) in [
        (
            "$export @forms/../x\nButton = ( label String )\n",
            "@forms/..",
            PathKind::InvalidComponent,
        ),
        (
            "$export @forms/./x\nButton = ( label String )\n",
            "@forms/.",
            PathKind::InvalidComponent,
        ),
        (
            "$export @forms/\nButton = ( label String )\n",
            "@forms/",
            PathKind::TrailingSeparator,
        ),
    ] {
        let diagnostics = export_route_diagnostics(source);
        let diagnostic = diagnostics
            .diagnostics
            .first()
            .expect("the invalid component should compact to one record");
        assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0018");
        let facts = diagnostic
            .family_view::<token_lexical::InvalidPathView>()
            .expect("the invalid component keeps its typed invalid-path facts");
        assert_eq!(facts.path_kind, expected_kind);
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, expected_prefix, 0)),
            "the path prefix through the offending component owns its lexical diagnostic"
        );
    }
}

#[test]
fn blank_line_dangles_a_routed_export() {
    let source = "$export @x\n\nButton = ( label String )\n";
    let diagnostics = export_route_diagnostics(source);
    let diagnostic =
        assert_directive_reason(&diagnostics, InvalidTemplateDirectiveCode::DanglingModifier);
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "$export", 0))
    );
}

#[test]
fn routed_export_keeps_existing_target_eligibility() {
    let runtime_statement = "$export @forms\nvalue = 1\n";
    let diagnostics = export_route_diagnostics(runtime_statement);
    let diagnostic =
        assert_directive_reason(&diagnostics, InvalidTemplateDirectiveCode::WrongTarget);
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(runtime_statement, "$export", 0))
    );

    let receiver_method =
        "Box = ( x I32 )\n\n$export @forms\nvalue {this Box  -> I32:\n    return this.x\n}\n";
    let diagnostics = export_route_diagnostics(receiver_method);
    let diagnostic = diagnostics
        .diagnostics
        .views()
        .find(|diagnostic| diagnostic_has_family::<InvalidReceiverDeclarationView>(diagnostic))
        .expect("the routed receiver method should keep its receiver diagnostic");
    let facts = diagnostic
        .family_view::<InvalidReceiverDeclarationView>()
        .expect("the receiver diagnostic retains its typed facts");
    assert_eq!(
        facts.code,
        InvalidReceiverDeclarationCode::ReceiverMethodImportOrExportNotAllowed,
        "a routed export still cannot publish a receiver method"
    );
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(receiver_method, "value", 0)),
        "the receiver declaration owns the rejection span"
    );
}

#[test]
fn routed_export_rejects_namespace_clauses() {
    for source in [
        "$export @forms\n@impl\n",
        "$export @forms\n@impl as impl_ns\n",
    ] {
        let diagnostics = export_route_diagnostics(source);
        let diagnostic = diagnostics
            .diagnostics
            .first()
            .expect("the invalid export target should compact to one record");
        assert!(
            diagnostic_has_family::<generics_traits_api::InvalidExportTargetView>(&diagnostic),
            "`{source}` must keep the invalid public export target diagnostic"
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, "@impl", 0))
        );
    }
}

#[test]
fn routed_export_keeps_placement_rejections() {
    for (file_path, entry_path) in [
        ("src/@entry.moth", "src/@entry.moth"),
        ("src/impl.moth", "src/@entry.moth"),
        ("src/@config.moth", "src/@entry.moth"),
    ] {
        let source = "$export @forms\nvalue #= 1\n";
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, file_path, entry_path),
            "only an API facade root may author a routed `$export`",
        );
        let diagnostic = assert_directive_reason(
            &errors,
            InvalidTemplateDirectiveCode::DirectiveNotAllowedHere,
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, "$export", 0))
        );
    }
}

enum InvalidDependencyCode {
    InvalidExportTarget,
    MissingSelectionAfterComma,
}

#[test]
fn region_rejects_declaration_headers() {
    for declaration in ["run {:}", "Shape = (value I32)", "DISPLAY = {value I32}"] {
        let source = format!("$region scratch\n{declaration}\n");
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(&source, "src/@entry.moth", "src/@entry.moth"),
            "a region cannot attach to a declaration header",
        );
        let diagnostic =
            assert_directive_reason(&errors, InvalidTemplateDirectiveCode::WrongTarget);
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(&source, "$region", 0)),
            "{declaration}"
        );
    }
}

#[test]
fn runtime_and_region_placement_guidance_identifies_their_targets() {
    for (name, operand, target, guidance) in [
        ("runtime", "", "[:body]", "direct unnamed entry fragment"),
        (
            "region",
            " scratch",
            "{ value = 1 }",
            "standalone runtime scope, loop or statement `if`",
        ),
    ] {
        let directive = format!("${name}");
        for (source, reason) in [
            (format!("value = [${name}: body]\n"), "wrong_context"),
            (
                format!("${name}{operand}\n\n{target}\n"),
                "dangling_modifier",
            ),
        ] {
            let failure = parse_single_file_ast_diagnostic(&source);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-SYNTAX-0021",
                Some(&format!("invalid_template_directive.{reason}")),
            );
            assert_eq!(
                ast_error_primary_span(diagnostic),
                Some(source_span_for(&source, &directive, 0)),
                "{source}"
            );
            let message = ast_first_error_rendered_message(&failure);
            assert!(message.contains(guidance), "{source}: {message}");
            assert!(
                message.contains("no intervening blank line"),
                "{source}: {message}"
            );
        }
    }
}

#[test]
fn template_head_rejects_export_source_modifier() {
    for source in ["[: [$export: body] ]", "[: [$export @forms: body] ]"] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0021",
            Some("invalid_template_directive.wrong_context"),
        );
        let facts = diagnostic
            .family_view::<InvalidTemplateDirectiveView>()
            .expect("the template-head directive keeps its typed facts");
        assert_eq!(facts.reason, InvalidTemplateDirectiveCode::WrongContext);
    }
}

#[test]
fn documentation_and_fast_math_stack_before_a_declaration() {
    let source =
        "$fast_math\n--[: Public docs.]\ncalculate {value I32  -> I32:\n    return value\n}\n";
    let headers = expect_header_success(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "stacked source directives should attach to one declaration",
    );
    let header = headers
        .headers
        .iter()
        .find(|header| !header.source_directives.is_empty())
        .expect("the declaration should retain its source directive run");
    assert!(header.selects_fast_math());
    let [document] = headers.documents.as_slice() else {
        panic!("the declaration keeps one document")
    };
    assert_eq!(
        document.target,
        DocumentationTarget::Declaration(header.declaration_path)
    );
}

#[test]
fn adjacent_same_line_directives_require_whitespace() {
    let source = "$config$fast_math\ncalculate {  -> I32:\n    return 1\n}\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "two directives on one line must be separated by whitespace",
    );

    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::MissingSeparator);
}

#[test]
fn adjacent_directives_after_an_earlier_line_break_require_whitespace() {
    let source = "$config\n$runtime$fast_math\ngreeting #= \"hello\"\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "an earlier newline must not hide adjacency between later directives",
    );

    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::MissingSeparator);
}

#[test]
fn adjacent_statement_directives_require_whitespace() {
    let failure = parse_single_file_ast_diagnostic(
        "greeting {  -> String:\n    $runtime$fast_math\n    name #String = \"hello\"\n    return name\n}\n",
    );
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.missing_separator"),
    );
    let facts = diagnostic
        .family_view::<InvalidTemplateDirectiveView>()
        .expect("the statement directive keeps its typed facts");
    assert_eq!(facts.reason, InvalidTemplateDirectiveCode::MissingSeparator);
}

#[test]
fn duplicate_directive_on_one_line_cites_the_first_directive() {
    let source = "$fast_math $fast_math\ncalculate {value I32  -> I32:\n    return value\n}\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "a repeated directive name must fail even on one line",
    );
    let diagnostic =
        assert_directive_reason(&errors, InvalidTemplateDirectiveCode::DuplicateModifier);
    assert!(
        earlier_directive_span(diagnostic).is_some(),
        "the duplicate must cite the earlier authored directive"
    );
}

#[test]
fn target_on_the_directive_line_is_rejected() {
    let source = "$config api_url #String = \"https://example.test\"\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "the target must start on a later source line",
    );
    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::UnexpectedArguments);
}

#[test]
fn fast_math_and_head_constraints_stay_separate_on_every_callable_header() {
    let source = "\
$fast_math
calculate {must NOT_FAIL, value I32  -> I32:
    return value
}

Box = ( value I32 )

read {must NOT_USE_FAST_MATH, this Box  -> I32:
    return this.value
}

T = {}
$fast_math
identity {must NOT_USE_FAST_MATH, must NOT_FAIL, value T -> T:
    return value
}
";
    let headers = expect_header_success(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "fast mode and constraints must reach every callable header shape",
    );

    let facts = headers
        .headers
        .iter()
        .filter(|header| matches!(header.kind, HeaderKind::Function { .. }))
        .map(|header| {
            let required = header.required_constraints();
            let requires = |constraint| required.span(constraint).is_some();
            (
                header.selects_fast_math(),
                requires(ExecutionConstraint::NotUseFastMath),
                requires(ExecutionConstraint::NotFail),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        facts,
        [
            (true, false, true),
            (false, true, false),
            (true, true, true)
        ],
        "each row is fast mode, NOT_USE_FAST_MATH and NOT_FAIL in declaration order"
    );
}

#[test]
fn a_constraint_above_a_declaration_names_its_correct_home() {
    for (target, reason) in [
        ("run {  -> I32:\n    return 1\n}\n", "belongs_in_head"),
        (
            "same {value T -> T:\n    return value\n}\nT = {}\n",
            "belongs_in_head",
        ),
        (
            "square #{  -> I32:\n    return 1\n}\n",
            "compile_time_target",
        ),
        ("Button = ( label String )\n", "wrong_target"),
        ("Status = (: Ready, Failed)\n", "wrong_target"),
        ("UserId as I32\n", "wrong_target"),
        (
            "DISPLAY = {\n    show {This -> String}\n}\n",
            "wrong_target",
        ),
        ("typed #I32 = 2\n", "wrong_target"),
        ("[if true: hello]\n", "wrong_target"),
        ("@impl Box,\n", "wrong_target"),
    ] {
        for name in ["NOT_USE_FAST_MATH", "NOT_FAIL", "NOT_SUSPEND"] {
            let prefix = format!("must {name}");
            let source = format!("{prefix}\n{target}");
            let failure = parse_single_file_ast_diagnostic(&source);
            let diagnostic = assert_ast_diagnostic(
                &failure,
                "MOTH-RULE-0093",
                Some(&format!("invalid_constraint_use.{reason}")),
            );
            assert_eq!(
                ast_error_primary_span(diagnostic),
                Some(LayoutSite::first(&prefix).span_in(&source)),
                "{source}"
            );
        }
    }
}

#[test]
fn a_top_level_constraint_prefix_needs_one_known_name_on_its_own_line() {
    for (prefix, reason, site) in [
        ("must", "name_expected", "must"),
        ("must\nNOT_FAIL", "name_expected", "must"),
        ("must = 1", "name_expected", "must"),
        ("must NOT_CRASH", "unknown_constraint", "must NOT_CRASH"),
        ("must not_fail", "unknown_constraint", "must not_fail"),
        ("must NOT_FAIL,", "not_on_own_line", "must NOT_FAIL"),
        ("must NOT_FAIL()", "not_on_own_line", "must NOT_FAIL"),
        (
            "must NOT_FAIL entry = 1",
            "not_on_own_line",
            "must NOT_FAIL",
        ),
        (
            "$fast_math must NOT_FAIL",
            "not_on_own_line",
            "must NOT_FAIL",
        ),
        (
            "must NOT_FAIL $fast_math",
            "not_on_own_line",
            "must NOT_FAIL",
        ),
        (
            "must NOT_FAIL must NOT_USE_FAST_MATH",
            "not_on_own_line",
            "must NOT_FAIL",
        ),
    ] {
        let source = format!("{prefix}\nvalue = 1\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0093",
            Some(&format!("invalid_constraint_use.{reason}")),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first(site).span_in(&source)),
            "{source}"
        );
    }
}

#[test]
fn a_repeated_top_level_constraint_cites_both_spans() {
    let source = "must NOT_FAIL\n$fast_math\nmust NOT_FAIL\nvalue = 1\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0093",
        Some("invalid_constraint_use.duplicate"),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::nth("must NOT_FAIL", 1).span_in(source))
    );
    assert_eq!(
        ast_error_label_spans(diagnostic),
        [Some(LayoutSite::first("must NOT_FAIL").span_in(source))]
    );
}

#[test]
fn a_blank_line_or_eof_after_a_top_level_constraint_leaves_it_dangling() {
    for source in [
        "must NOT_FAIL\n\nvalue = 1\n",
        "must NOT_FAIL\n",
        "must NOT_FAIL",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0093",
            Some("invalid_constraint_use.dangling"),
        );
    }
}

#[test]
fn the_first_prefix_decides_the_family_of_a_dangling_run() {
    let failure = parse_single_file_ast_diagnostic("$fast_math\nmust NOT_FAIL\n\nvalue = 1\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.dangling_modifier"),
    );
}

#[test]
fn fast_math_rejects_non_function_headers() {
    let cases = [
        "$fast_math\nButton = ( label String )\n",
        "$fast_math\nStatus = (: Ready, Failed)\n",
        "$fast_math\nUserId as I32\n",
        "$fast_math\nDISPLAY = {\n    show {This -> String}\n}\n",
        "$fast_math\ninferred #= 1\n",
        "$fast_math\ntyped #I32 = 2\n",
        "$fast_math\n[if true: hello]\n",
    ];

    for source in cases {
        let errors = expect_header_error(
            parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
            "fast mode targets callables only",
        );
        assert_directive_reason(&errors, InvalidTemplateDirectiveCode::WrongTarget);
    }
}

#[test]
fn fast_math_rejects_const_function_headers() {
    let source = "$fast_math\nsquare #{value I32  -> I32:\n    return value * value\n}\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "const functions execute only at compile time and cannot select a runtime numeric mode",
    );
    assert_directive_reason(
        &errors,
        InvalidTemplateDirectiveCode::CompileTimeFunctionTarget,
    );
}

#[test]
fn fast_math_rejects_dependency_targets() {
    let source = "$fast_math\n@impl Box,\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "dependency clauses never select a numeric mode",
    );
    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::WrongTarget);
}

#[test]
fn fast_math_parentheses_are_rejected() {
    let source = "$fast_math()\ncalculate {  -> I32:\n    return 1\n}\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "a parameterless modifier must not use call spelling",
    );
    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::UnexpectedArguments);
}

#[test]
fn duplicate_fast_math_modifiers_cite_both_authored_spans() {
    let source = "$fast_math $fast_math\ncalculate {  -> I32:\n    return 1\n}\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(source, "src/@entry.moth", "src/@entry.moth"),
        "repeating one modifier name on one target is a duplicate",
    );
    let diagnostic =
        assert_directive_reason(&errors, InvalidTemplateDirectiveCode::DuplicateModifier);
    assert_eq!(
        earlier_directive_span(diagnostic),
        Some(source_span_for(source, "$fast_math", 0)),
        "the duplicate must cite the earlier authored directive"
    );
}

#[test]
fn blank_line_and_eof_break_fast_math_attachment() {
    let blank = "$fast_math\n\ncalculate {  -> I32:\n    return 1\n}\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(blank, "src/@entry.moth", "src/@entry.moth"),
        "a blank line must break fast mode attachment",
    );
    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::DanglingModifier);

    let eof = "$fast_math\n";
    let errors = expect_header_error(
        parse_single_file_headers_with_entry(eof, "src/@entry.moth", "src/@entry.moth"),
        "a modifier with no following target is dangling",
    );
    assert_directive_reason(&errors, InvalidTemplateDirectiveCode::DanglingModifier);
}
