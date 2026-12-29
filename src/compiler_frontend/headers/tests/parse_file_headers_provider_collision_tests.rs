use super::*;

// ---------------------------------------------------------------------------
//  Provider-independent preparation vs provider-dependent prelude collisions
// ---------------------------------------------------------------------------
#[test]
fn prelude_symbol_declaration_prepared_without_registry_then_collides_at_binding() {
    let mut string_table = StringTable::new();
    let file_path = PathBuf::from("src/@entry.moth");
    let mut path_fork = PathInternerFork::empty();
    // Preparation takes no registry input, so a declaration that reuses a prelude symbol name
    // still parses into a retained declaration shell during provider-independent preparation.
    let (output, mut span_builder) = prepare_single_file_with_fork(
        "prelude_fn {x I32  -> I32:\n    return x\n}\n",
        &file_path,
        &file_path,
        &mut string_table,
        &mut path_fork,
    );
    assert!(
        output
            .headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Function { .. })),
        "provider-independent preparation should retain the prelude-named declaration shell"
    );
    let expected_span = output
        .headers
        .iter()
        .find(|header| matches!(header.kind, HeaderKind::Function { .. }))
        .expect("expected retained prelude-named function shell")
        .name_span
        .expect("retained declaration should keep its authored name span");

    let registry = registry_with_prelude_function_symbol("prelude_fn");
    let result = prepare_and_bind_headers_result(
        vec![output],
        std::slice::from_mut(&mut span_builder),
        &registry,
        ExternalImportSourceResolutions::default(),
        None,
        &mut string_table,
        &mut path_fork,
    );
    let binding_error = match result {
        Ok(_) => panic!("binding should reject a declaration that collides with a prelude symbol"),
        Err(bag) => bag,
    };
    let diagnostics = compact_bag_for_test(binding_error, None);
    let diagnostic =
        find_diagnostic_family::<names_declarations::ReservedBuiltinNameView>(&diagnostics)
            .expect("binding should preserve the reserved builtin-name diagnostic");
    assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0027");
    assert_eq!(diagnostic_primary_span(diagnostic), Some(expected_span));
}

#[test]
fn prelude_type_reusable_generic_prepared_without_registry_then_collides_at_binding() {
    let mut string_table = StringTable::new();
    let file_path = PathBuf::from("src/@entry.moth");
    let mut path_fork = PathInternerFork::empty();
    // The nominal shell and candidate prepare without the prelude registry.
    let source = "Box of PreludeType = (value PreludeType)\nPreludeType = {}\n";
    let (output, mut span_builder) = prepare_single_file_with_fork(
        source,
        &file_path,
        &file_path,
        &mut string_table,
        &mut path_fork,
    );
    assert!(
        output
            .headers
            .iter()
            .any(|header| matches!(header.kind, HeaderKind::Custom { ref members, .. } if members.variants.is_empty())),
        "provider-independent preparation should retain the generic declaration shell"
    );

    let registry = registry_with_prelude_type_symbol("PreludeType");
    let result = prepare_and_bind_headers_result(
        vec![output],
        std::slice::from_mut(&mut span_builder),
        &registry,
        ExternalImportSourceResolutions::default(),
        None,
        &mut string_table,
        &mut path_fork,
    );
    let binding_error = result
        .err()
        .expect("binding should reject a reusable declaration shadowing a prelude type");
    let diagnostics = compact_bag_for_test(binding_error, None);
    let diagnostic = find_diagnostic_family::<imports::ImportNameCollisionView>(&diagnostics)
        .expect("the prelude collides with the reusable declaration, not the nominal list");
    assert_eq!(
        diagnostic_primary_span(diagnostic),
        Some(source_span_for(source, "PreludeType", 2))
    );
}

/// `文字` is uncased: it is legal both as a namespace/value alias and as a generic name.
/// Exercise the completed provider registry rather than rejecting an unresolved spelling.
fn bind_with_provider(source: &str, provider: &str) -> Result<BoundModuleHeaders, DiagnosticBag> {
    let mut registry = ExternalPackageRegistry::new();
    let package = registry
        .register_package(provider, crate::builder_surface::PackageOrigin::Builder)
        .expect("test provider");
    registry
        .register_function_at_path(
            package,
            ExternalSymbolPath::from_single("add"),
            ExternalFunctionId::Synthetic(7001),
            empty_void_function_def("add"),
        )
        .expect("provider selection");
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let path = PathBuf::from("src/@entry.moth");
    let (output, mut spans) =
        prepare_single_file_with_fork(source, &path, &path, &mut strings, &mut paths);
    prepare_and_bind_headers_result(
        vec![output],
        std::slice::from_mut(&mut spans),
        &registry,
        ExternalImportSourceResolutions::default(),
        None,
        &mut strings,
        &mut paths,
    )
}

#[test]
fn direct_selection_does_not_reserve_provider_basename_for_generic_parameter() {
    let headers = bind_with_provider(
        "@builder/test/文字 add\n文字 = {}\nidentity {value 文字 -> 文字: return value}\n",
        "@builder/test/文字",
    )
    .expect("direct selection reserves only the selected name");
    assert!(headers.headers.iter().any(|header| matches!(&header.kind, HeaderKind::Function {generic_parameters, ..} if generic_parameters.parameters.len() == 1)));
}

#[test]
fn effective_provider_names_collide_with_generics_in_either_source_order() {
    for (provider, clause) in [
        ("@builder/test/math", "@builder/test/math add as 文字"),
        ("@builder/test/文字", "@builder/test/文字"),
        (
            "@builder/test/drawing.js",
            "@builder/test/drawing.js as 文字",
        ),
    ] {
        for (source, occurrence) in [
            (format!("{clause}\n文字 = {{}}\n"), 1),
            (format!("文字 = {{}}\n{clause}\n"), 0),
        ] {
            let errors = bind_with_provider(&source, provider)
                .err()
                .expect("an effective provider name cannot also be a generic");
            let diagnostics = compact_bag_for_test(errors, None);
            let diagnostic =
                find_diagnostic_family::<imports::ImportNameCollisionView>(&diagnostics)
                    .unwrap_or_else(|| panic!("missing import collision for {source}"));
            assert_eq!(
                diagnostic_primary_span(diagnostic),
                Some(source_span_for(&source, "文字", occurrence))
            );
        }
    }
}
