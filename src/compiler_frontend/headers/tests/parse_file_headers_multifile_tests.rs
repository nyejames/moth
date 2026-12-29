use super::*;
use crate::compiler_frontend::compiler_messages::NamingConvention;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateDirectiveCode, InvalidTemplateDirectiveView,
};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;

#[test]
fn multi_file_parsing_aggregates_headers_const_fragments_and_runtime_count() {
    let sources = vec![
        (
            "$runtime\n[runtime1]\n[const1]\n$runtime\n[runtime2]\n".to_owned(),
            "src/@entry.moth".to_owned(),
        ),
        (
            "helper_func {  -> I32:\n    return 1\n}\n".to_owned(),
            "src/helper.moth".to_owned(),
        ),
    ];

    let headers = parse_multi_file_headers(&sources, "src/@entry.moth");

    // Entry file: 2 runtime templates + 1 const template + 1 start function = 2 headers
    // (const template + start function; runtime templates are inside start function)
    // Non-entry file: 1 function header
    assert!(
        headers.headers.len() >= 2,
        "expected headers from both files to be aggregated"
    );

    // Verify const fragment from entry file is preserved.
    assert_eq!(
        headers.top_level_const_fragments.len(),
        1,
        "expected one const fragment from entry file"
    );
    assert_eq!(
        headers.top_level_const_fragments[0].runtime_insertion_index, 1,
        "const fragment should be inserted after 1 runtime fragment (the one before it)"
    );

    // Verify runtime fragment count is correct for entry file.
    assert_eq!(
        headers.entry_runtime_fragment_count, 2,
        "expected 2 runtime fragments from entry file"
    );
}

#[test]
fn multi_file_parsing_aggregates_naming_errors_from_all_files() {
    let sources = vec![
        (
            "Status_type = (: bad_variant)\n".to_owned(),
            "src/@entry.moth".to_owned(),
        ),
        (
            "Helper_type = (: other_variant)\n".to_owned(),
            "src/helper.moth".to_owned(),
        ),
    ];

    let (result, _string_table) = parse_multi_file_headers_with_result(&sources, "src/@entry.moth");

    let errors = compact_bag_for_test(result.err().expect("both files must fail"), None);
    assert_eq!(errors.len(), 2);
    assert!(errors.views().all(|error| {
        diagnostic_has_family::<names_declarations::IdentifierNamingConventionView>(&error)
    }));
}

#[test]
fn multi_file_parsing_stops_at_the_first_naming_error_in_a_file() {
    let sources = vec![
        (
            "io.line([: [\"hello\"]])\n".to_owned(),
            "src/@entry.moth".to_owned(),
        ),
        (
            "Status_type = (: bad_variant)\ndup { :\n}\ndup { :\n}\n".to_owned(),
            "src/helper.moth".to_owned(),
        ),
    ];

    let (result, _string_table) = parse_multi_file_headers_with_result(&sources, "src/@entry.moth");

    assert!(
        result.is_err(),
        "expected header parsing to fail due to duplicate declaration"
    );

    let errors = compact_bag_for_test(result.err().expect("invalid name"), None);
    assert!(errors.views().any(|error| {
        diagnostic_has_family::<names_declarations::IdentifierNamingConventionView>(&error)
    }));
}

#[test]
fn namespace_binding_rejects_private_prefix_without_restricting_provider_path() {
    let entry_path = "src/@entry.moth";
    let mut sources = [
        (String::new(), entry_path.to_owned()),
        ("value #= 1\n".to_owned(), "src/_helper.moth".to_owned()),
    ];
    for (source, site) in [("@_helper\n", "@_helper"), ("@_helper as _util\n", "_util")] {
        sources[0].0 = source.to_owned();
        let (result, _) = parse_multi_file_headers_with_result(&sources, entry_path);
        let errors = compact_bag_for_test(result.err().expect("invalid namespace name"), None);
        let diagnostic = errors.first().expect("expected a naming error");
        let facts = diagnostic
            .family_view::<names_declarations::IdentifierNamingConventionView>()
            .expect("expected naming error after provider resolution");
        assert_eq!(
            facts.expected_style,
            NamingConvention::LeadingUnderscoreReservedForFields
        );
        assert_eq!(
            diagnostic_primary_span(diagnostic),
            Some(source_span_for(source, site, 0))
        );
    }

    sources[0].0 = "@_helper as util\n".to_owned();
    let (result, mut strings) = parse_multi_file_headers_with_result(&sources, entry_path);
    let headers = result.expect("an explicit valid alias can bind the same provider");
    let source_file = headers.module_symbols.source_paths_by_source_id[&SourceId::COMPILATION_ROOT];
    let visibility = headers
        .binding_environment
        .visibility_for(&source_file)
        .expect("entry file visibility");
    let namespace = &visibility.visible_namespace_records[&strings.intern("util")];
    assert!(
        namespace
            .value_members
            .contains_key(&strings.intern("value"))
    );
}

#[test]
fn per_file_fork_merge_produces_correct_headers_for_multiple_files() {
    let sources = [
        (
            "foo_a #= \"a\"\nbar_a #= \"b\"\n".to_owned(),
            "src/@entry.moth".to_owned(),
        ),
        (
            "foo_b #= \"c\"\nbar_b #= \"d\"\n".to_owned(),
            "src/helper.moth".to_owned(),
        ),
    ];

    let (result, string_table, path_fork) =
        parse_multi_file_headers_with_path(&sources, "src/@entry.moth");

    let headers = result.expect("headers should parse");

    // 4 constant headers + 1 start header = 5 headers
    assert_eq!(headers.headers.len(), 5, "expected 4 constants + 1 start");

    let mut path_scratch = Vec::new();
    let constant_names: Vec<String> = headers
        .headers
        .iter()
        .filter_map(|header| match &header.kind {
            HeaderKind::Constant { .. } => Some(path_fork.render_portable(
                header.declaration_path,
                &string_table,
                &mut path_scratch,
            )),
            _ => None,
        })
        .collect();

    assert!(constant_names.contains(&"src/@entry.moth/foo_a".to_owned()));
    assert!(constant_names.contains(&"src/@entry.moth/bar_a".to_owned()));
    assert!(constant_names.contains(&"src/helper.moth/foo_b".to_owned()));
    assert!(constant_names.contains(&"src/helper.moth/bar_b".to_owned()));
}

#[test]
fn per_file_fork_merge_remaps_non_identity_strings_across_multiple_files() {
    // Both files intern generated deferred-feature strings into their local suffixes.
    // Because the fork source is shared and frozen before the loop, the second merge must remap
    // that local ID past the first file's generated string in the module table.
    let sources = [
        (
            "foo #= \"a\"\n[:[public_surface_fragment]]\n".to_owned(),
            "src/helper_a.moth".to_owned(),
        ),
        (
            "bar #= \"b\"\n[:[const_fragment]]\n".to_owned(),
            "src/helper.moth".to_owned(),
        ),
    ];

    let (result, string_table) = parse_multi_file_headers_with_result(&sources, "src/@entry.moth");

    assert!(
        result.is_err(),
        "expected header parsing to fail due to deferred header features"
    );

    let errors = result.err().expect("expected errors");
    let errors = compact_bag_for_test(errors, None);
    assert_eq!(errors.len(), 2, "expected two deferred feature errors");

    let mut feature_names = Vec::new();
    for error in errors.views() {
        let facts = error
            .family_view::<names_declarations::DeferredFeatureView>()
            .expect("expected DeferredFeature family");
        assert_eq!(
            facts.code,
            names_declarations::DeferredFeatureCode::NamedFeature
        );
        let feature = facts.feature.expect("NamedFeature retains its text");
        feature_names.push(string_table.resolve(feature).to_owned());
    }

    assert!(
        feature_names
            .iter()
            .all(|feature| { feature == "top-level const templates in ordinary source files" })
    );
}

#[test]
fn dependency_only_file_contributes_file_dependency_clauses_and_module_file_paths() {
    use crate::compiler_frontend::headers::symbol_collection::build_module_symbols;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/helper.moth");
    let entry_file_path = PathBuf::from("src/@entry.moth");
    let (helper_output, _) = prepare_single_file_with_fork(
        "@core/math\n",
        &file_path,
        &entry_file_path,
        &mut string_table,
        &mut path_fork,
    );

    let options = HeaderParseOptions::default();
    let styles = StyleDirectiveRegistry::built_ins();
    let context = HeaderTestPrepareContext {
        source_id: SourceId::from_index(1),
        options: &options,
        style_directives: &styles,
    };
    let mut page_spans = ExtendedSpanBuilder::new();
    let page_output = prepare_test_source_file(
        "value #= 1\n",
        &entry_file_path,
        &context,
        &mut string_table,
        0,
        0,
        &mut page_spans,
        &mut path_fork,
    )
    .expect("entry source should prepare");

    let mut prepared_files = vec![helper_output, page_output];
    let module_symbols = build_module_symbols(
        &mut prepared_files,
        &mut string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut path_fork,
    )
    .expect("module symbols should build");

    let helper_path = path_fork
        .try_intern_filesystem_path(&PathBuf::from("src/helper.moth"), &mut string_table)
        .expect("test path should be UTF-8");
    let page_path = path_fork
        .try_intern_filesystem_path(&PathBuf::from("src/@entry.moth"), &mut string_table)
        .expect("test path should be UTF-8");

    assert!(
        module_symbols.module_file_paths.contains(&helper_path),
        "dependency-only files must contribute to module_file_paths"
    );
    assert!(
        module_symbols.module_file_paths.contains(&page_path),
        "entry files must contribute to module_file_paths"
    );

    let helper_dependencies = module_symbols
        .file_dependency_clauses_by_source
        .get(&helper_path)
        .expect("dependency-only file clauses must be registered");

    assert_eq!(helper_dependencies.len(), 1);
    assert_ne!(helper_dependencies[0].dependency.path, PathId::ROOT);
    assert_eq!(
        helper_dependencies[0].export_mode,
        crate::compiler_frontend::headers::types::HeaderExportMode::Private
    );
}

#[test]
fn per_file_prepare_output_preserves_file_role_and_dependencies_on_output() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/helper.moth");
    let entry_file_path = PathBuf::from("src/@entry.moth");
    let (output, _span_builder) = prepare_single_file_with_fork(
        "@core/math\n",
        &file_path,
        &entry_file_path,
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(output.file_role, FileRole::Normal);
    assert_eq!(output.file_dependency_clauses.len(), 1);
    assert_ne!(
        output.file_dependency_clauses[0].dependency.path,
        PathId::ROOT
    );
}

#[test]
fn retained_js_provider_path_records_external_target() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (output, _span_builder) = prepare_single_file_with_fork(
        "@drawing.js as drawing\n",
        &PathBuf::from("src/@entry.moth"),
        &PathBuf::from("src/@entry.moth"),
        &mut string_table,
        &mut path_fork,
    );
    assert_eq!(output.file_dependency_clauses.len(), 1);
    match &output.file_dependency_clauses[0].dependency.target {
        crate::compiler_frontend::headers::dependency_target::DependencyTargetKind::ExternalProvider {
            prefix_component_count,
            extension,
        } => {
            assert_eq!(*prefix_component_count, 1);
            assert_eq!(string_table.resolve(*extension), "js");
        }
        other => panic!("expected an external provider target, got {other:?}"),
    }
    let provider_target = output.file_dependency_clauses[0]
        .dependency
        .provider_target
        .as_ref()
        .expect("provider classification should retain a checked target fact");
    assert_eq!(provider_target.raw_prefix(), "drawing.js");
    assert!(provider_target.remaining_components().is_empty());
}

#[test]
fn explicit_extension_provider_requires_alias_or_selection() {
    let result =
        parse_single_file_headers_with_entry("@drawing.js\n", "src/@entry.moth", "src/@entry.moth");
    let errors = expect_header_error(result, "bare provider clauses should be rejected");
    assert!(errors.diagnostics.views().any(|diagnostic| {
        diagnostic
            .family_view::<project_config::InvalidDependencyClauseView>()
            .is_some_and(|facts| {
                facts.reason == InvalidDependencyClauseReason::ProviderRequiresBinding
            })
    }));
}

#[test]
fn dependency_clause_is_rejected_in_config_source() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("@config.moth");
    let options = HeaderParseOptions {
        selected_file: None,
        ..Default::default()
    };
    let style_directives = StyleDirectiveRegistry::built_ins();
    let context = HeaderTestPrepareContext {
        source_id: SourceId::COMPILATION_ROOT,
        options: &options,
        style_directives: &style_directives,
    };
    let mut span_builder = ExtendedSpanBuilder::new();
    let error = match prepare_test_source_file(
        "@core/math sin\n",
        &file_path,
        &context,
        &mut string_table,
        0,
        0,
        &mut span_builder,
        &mut path_fork,
    ) {
        Ok(_) => panic!("config dependency clause should be rejected"),
        Err(error) => error,
    };
    let FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError { diagnostic, .. }) = error
    else {
        panic!("config dependency rejection must use a source diagnostic");
    };
    let diagnostic_bag = diagnostic_view_for_test(diagnostic);
    let diagnostic = diagnostic_bag
        .first()
        .expect("config dependency diagnostic should compact");
    assert!(
        diagnostic
            .family_view::<project_config::InvalidDependencyClauseView>()
            .is_some_and(|facts| {
                facts.reason == InvalidDependencyClauseReason::DependencyClauseNotAllowed
            })
    );
}

#[test]
fn retained_dependency_shells_get_deterministic_ordinals_per_authored_clause() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@mod.moth");
    let (output, _span_builder) = prepare_api_root_with_fork(
        "@one a\n@two\n$export\n@one a\n",
        &file_path,
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(
        output.file_dependency_clauses.len(),
        3,
        "every authored clause must keep its own retained shell even when it repeats a path"
    );

    let direct_selection = &output.file_dependency_clauses[0];
    let direct_selections = direct_selection
        .selections(&output.dependency_selections)
        .expect("direct-selection clause range should be valid");
    assert_eq!(direct_selection.dependency.dependency_shell_id.ordinal, 0);
    assert_eq!(direct_selections.len(), 1);
    assert_eq!(direct_selection.export_mode, HeaderExportMode::Private);

    let bare = &output.file_dependency_clauses[1];
    assert_eq!(bare.dependency.dependency_shell_id.ordinal, 1);
    assert!(
        bare.selections(&output.dependency_selections)
            .expect("bare clause range should be valid")
            .is_empty()
    );
    assert_eq!(bare.export_mode, HeaderExportMode::Private);

    let public = &output.file_dependency_clauses[2];
    let public_selections = public
        .selections(&output.dependency_selections)
        .expect("public clause range should be valid");
    assert_eq!(public.dependency.dependency_shell_id.ordinal, 2);
    assert_eq!(public_selections.len(), 1);
    assert_eq!(
        public.export_mode,
        HeaderExportMode::Public { route: None },
        "the repeated public re-export keeps its own retained shell and visibility"
    );
}

#[test]
fn direct_selection_and_namespace_clauses_keep_provider_root_and_selection_shape() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let (output, _span_builder) = prepare_single_file_with_fork(
        "@one a\n@one/a\n",
        &file_path,
        &file_path,
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(
        output.file_dependency_clauses.len(),
        2,
        "direct-selection and namespace clauses that flatten to the same path must both be retained"
    );

    let direct_selection = &output.file_dependency_clauses[0];
    let direct_selections = direct_selection
        .selections(&output.dependency_selections)
        .expect("direct-selection clause range should be valid");
    assert_eq!(direct_selection.dependency.dependency_shell_id.ordinal, 0);
    assert_ne!(direct_selection.dependency.path, PathId::ROOT);
    assert_eq!(string_table.resolve(direct_selections[0].source_name), "a");

    let bare = &output.file_dependency_clauses[1];
    assert!(
        bare.selections(&output.dependency_selections)
            .expect("bare clause range should be valid")
            .is_empty(),
        "the bare clause is a namespace binding"
    );
    assert_ne!(bare.dependency.path, PathId::ROOT);
    assert_ne!(
        direct_selection.dependency.span, bare.dependency.span,
        "each authored occurrence keeps its own source span"
    );
}

#[test]
fn non_selected_module_root_prepare_output_has_normal_role() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@mod.moth");
    let entry_file_path = PathBuf::from("src/@entry.moth");
    let (output, _span_builder) = prepare_single_file_with_fork(
        "Button = ( label String )\n",
        &file_path,
        &entry_file_path,
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(output.file_role, FileRole::Normal);
    assert!(output.file_dependency_clauses.is_empty());
}

#[test]
fn entry_normal_module_root_file_is_assigned_the_entry_root_role() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/@entry.moth");
    let entry_file_path = PathBuf::from("src/@entry.moth");
    let (output, _span_builder) = prepare_single_file_with_fork(
        "greeting #= \"hello\"\n",
        &file_path,
        &entry_file_path,
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(output.file_role, FileRole::ActiveEntryRoot);
}

#[test]
fn api_only_support_root_exports_declarations_without_synthesizing_start() {
    let root_role = ModuleRootRole::Support;
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/styles/@package.moth");
    let mut span_builder = ExtendedSpanBuilder::new();
    let output = prepare_active_root_with_role(
        "$export\ntheme #= \"dark\"\n",
        &file_path,
        root_role,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    )
    .expect("API-only roots should accept public declarations");

    assert_eq!(
        output.file_role,
        FileRole::ActiveApiOnlyModuleRoot(root_role)
    );
    assert!(output.headers.iter().any(|header| {
        matches!(header.kind, HeaderKind::Constant { .. }) && header.export_mode.is_public()
    }));
    assert!(
        output
            .headers
            .iter()
            .all(|header| !matches!(header.kind, HeaderKind::StartFunction { .. })),
        "API-only roots must not synthesize start"
    );
    assert_eq!(output.runtime_fragment_count, 0);
    assert_eq!(output.const_template_count, 0);
}

#[test]
fn synthetic_project_context_root_rejects_export_surfaces() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/styles/@package.moth");
    let mut span_builder = ExtendedSpanBuilder::new();
    let diagnostic = match prepare_active_root_with_role(
        "$export\ntheme #= \"dark\"\n",
        &file_path,
        ModuleRootRole::SyntheticProjectContext,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    ) {
        Ok(_) => panic!("a synthetic project-context root owns no export surface"),
        Err(FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError {
            diagnostic, ..
        })) => diagnostic,
        Err(FileFrontendPrepareFailure::Infrastructure(error)) => {
            panic!("synthetic project-context export rejection became infrastructure: {error:?}")
        }
    };

    let diagnostics = diagnostic_view_for_test(diagnostic);
    let diagnostic = diagnostics.first().expect("the export rejection compacts");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0021");
}

#[test]
fn api_only_active_roots_reject_every_root_activity_form() {
    for root_role in [
        ModuleRootRole::Support,
        ModuleRootRole::SyntheticProjectContext,
    ] {
        for source in ["value = 1\n", "[3]\n", "$runtime\n[3]\n"] {
            let mut string_table = StringTable::new();
            let mut path_fork = PathInternerFork::empty();
            let file_path = PathBuf::from("src/styles/@package.moth");
            let mut span_builder = ExtendedSpanBuilder::new();
            let diagnostic = match prepare_active_root_with_role(
                source,
                &file_path,
                root_role,
                &mut string_table,
                &mut span_builder,
                &mut path_fork,
            ) {
                Ok(_) => panic!("API-only root activity should be rejected"),
                Err(FileFrontendPrepareFailure::Diagnosed(FileFrontendPrepareError {
                    diagnostic,
                    ..
                })) => diagnostic,
                Err(FileFrontendPrepareFailure::Infrastructure(error)) => {
                    panic!(
                        "API-only root source rejection became infrastructure failure: {error:?}"
                    )
                }
            };

            let diagnostic_bag = diagnostic_view_for_test(diagnostic);
            let diagnostic = diagnostic_bag
                .first()
                .expect("API-only root diagnostic should compact");
            if source.starts_with("$runtime") {
                let facts = diagnostic
                    .family_view::<InvalidTemplateDirectiveView>()
                    .expect("expected runtime directive placement facts");
                assert_eq!(
                    facts.reason,
                    InvalidTemplateDirectiveCode::DirectiveNotAllowedHere
                );
            } else {
                assert!(diagnostic_has_family::<
                    names_declarations::InvalidTopLevelRuntimeStatementView,
                >(&diagnostic));
            }
        }
    }
}

#[test]
fn support_package_root_file_outside_the_selection_has_normal_role() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/styles/@package.moth");
    let entry_file_path = PathBuf::from("src/@entry.moth");
    let (output, _span_builder) = prepare_single_file_with_fork(
        "theme #= \"dark\"\n",
        &file_path,
        &entry_file_path,
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(output.file_role, FileRole::Normal);
}

#[test]
fn ordinary_source_file_is_assigned_normal_role() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = PathBuf::from("src/helper.moth");
    let entry_file_path = PathBuf::from("src/@entry.moth");
    let (output, _span_builder) = prepare_single_file_with_fork(
        "value #= 1\n",
        &file_path,
        &entry_file_path,
        &mut string_table,
        &mut path_fork,
    );

    assert_eq!(output.file_role, FileRole::Normal);
}

#[test]
fn support_package_root_file_accepts_export_directives() {
    let headers = expect_header_success(
        parse_single_file_headers_with_entry(
            "$export\nButton = ( label String )\n",
            "src/styles/@package.moth",
            "src/@entry.moth",
        ),
        "a `+*.moth` support-package root should be export-capable",
    );

    assert!(headers.headers.iter().any(|header| {
        matches!(header.kind, HeaderKind::Custom { ref members, .. } if members.variants.is_empty())
            && header.export_mode.is_public()
    }));
}
