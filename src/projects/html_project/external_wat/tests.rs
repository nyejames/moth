//! Publication and invalidation at the provider boundary, independently of WAT syntax tests.

use super::{
    SCALAR_HELPER,
    math::validate_exports,
    prepare::prepare,
    provider::{function_spec, implementation_fingerprint, into_asset, prepare_helper},
};
use crate::builder_surface::core_packages::scalar_files::{NumericKernel, ScalarWatAdapter};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use std::sync::Arc;

const ROOT: &str = r#"(module
  (import "@moth/scalar" "min_i32" (func $min (param i32 i32) (result i32)))
  ;; @moth.sig select_min {left I32, right I32 -> I32}
  (func (export "minimum") (param i32 i32) (result i32)
    local.get 0 local.get 1 call $min))"#;

#[test]
fn core_math_rejects_valid_wat_that_does_not_match_its_adapters() {
    let adapter = ScalarWatAdapter::new(NumericKernel::Min, FixedScalar::I32).unwrap();
    let source = adapter.source();
    let original = prepare(source, None).unwrap();
    validate_exports(&original, adapter).unwrap();

    for candidate in [
        source.replacen("left I32", "left U32", 1),
        source.replacen("-> I32", "-> U32", 1),
        source.replacen("@moth.sig min ", "@moth.sig minimum ", 1),
    ] {
        let module = prepare(&candidate, None).unwrap();
        assert_eq!(original.bytes, module.bytes);
        assert!(validate_exports(&module, adapter).is_err());
    }

    let renamed = source.replacen("(export \"min\")", "(export \"minimum\")", 1);
    let module = prepare(&renamed, None).unwrap();
    assert!(validate_exports(&module, adapter).is_err());

    let module_body = source.trim_end().strip_suffix(')').unwrap();
    let extra_export = format!("{module_body}\n  (func (export \"extra\")))");
    let module = prepare(&extra_export, None).unwrap();
    assert!(validate_exports(&module, adapter).is_err());
}

#[test]
fn helper_only_changes_invalidate_consumers_even_when_their_assembly_is_identical() {
    let source = include_str!("scalar.wat");
    let original = prepare_helper(source);
    let changed = prepare_helper(&source.replace("i32.lt_s", "i32.gt_s"));
    assert_ne!(original.bytes, changed.bytes);
    let link = |helper| {
        into_asset(
            prepare(ROOT, Some(&SCALAR_HELPER)).unwrap(),
            ROOT,
            crate::compiler_frontend::paths::resource_identity::PortableResourcePath::from_relative_logical_path(std::path::Path::new("binding.wat")).unwrap(),
            "binding.wasm".into(),
            Some(helper),
        )
        .0
    };
    let before = link(Arc::clone(&original));
    let after = link(changed);
    assert_eq!(before.bytes, after.bytes);
    assert_ne!(before.fingerprint, after.fingerprint);
    let site = &before.source_map[0];
    assert_eq!(site.export, "minimum");
    assert_eq!((site.line, site.column), (3, 6));
    assert!(ROOT[site.annotation.clone()].contains("select_min"));
    assert!(ROOT[site.declaration.clone()].contains("func"));
    let signedness = ROOT.replace("I32", "U32");
    assert_eq!(
        before.bytes,
        prepare(&signedness, Some(&SCALAR_HELPER)).unwrap().bytes
    );
    let fingerprint =
        |version, source| implementation_fingerprint(version, source, Some(&original));
    assert_ne!(fingerprint(1, ROOT), fingerprint(1, &signedness));
    assert_ne!(fingerprint(1, ROOT), fingerprint(2, ROOT));
}

#[test]
fn vanished_wat_source_is_an_operational_read_failure_not_a_signature_error() {
    use crate::builder_surface::external_import_providers::cache::ExternalImportProviderCache;
    use crate::builder_surface::external_import_providers::provider::{
        ExternalImportProvider, ExternalImportProviderContext, ExternalImportRequest,
    };
    use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
    use crate::compiler_frontend::compiler_messages::{CompilerStage, PreparedFailure};
    use crate::compiler_frontend::paths::resource_identity::PortableResourcePath;
    use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
    use crate::compiler_frontend::symbols::string_interning::StringTable;

    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("vanished.wat");
    let result = super::WatExternalImportProvider.resolve_external_import(
        ExternalImportRequest {
            import_path: "@vanished.wat".into(),
            logical_source_path: PortableResourcePath::from_relative_logical_path(
                std::path::Path::new("vanished.wat"),
            )
            .unwrap(),
            canonical_source_path: missing.clone(),
            binding_scope: None,
            source_span: None,
        },
        &mut ExternalImportProviderContext {
            package_registry: &mut ExternalPackageRegistry::new(),
            cache: &mut ExternalImportProviderCache::new(),
            path_fork: &mut PathInternerFork::empty(),
            string_table: &mut StringTable::new(),
            provider_sources: None,
        },
    );
    let Err(PreparedFailure::Infrastructure(errors)) = result else {
        panic!("missing file should stop preparation with a filesystem error")
    };
    assert_eq!(errors.primary.kind, InfrastructureFailureKind::Filesystem);
    assert_eq!(errors.primary.stage, CompilerStage::SourceLoading);
    assert_eq!(errors.primary.host_path.as_deref(), Some(missing.as_path()));
}

#[test]
fn failed_provider_admission_does_not_publish_earlier_symbols_or_consume_ids() {
    let mut registry = ExternalPackageRegistry::new();
    let path = "@html-wat/example.wat";
    let spec = || {
        function_spec(
            prepare(ROOT, Some(&SCALAR_HELPER))
                .unwrap()
                .functions
                .pop()
                .unwrap(),
        )
    };
    assert!(
        registry
            .register_provider_functions(path.into(), [spec(), spec()].into_iter())
            .is_err()
    );
    assert!(registry.resolve_package_id(path).is_none());
    let register = |registry: &mut ExternalPackageRegistry| {
        registry
            .register_provider_functions(path.into(), std::iter::once(spec()))
            .unwrap()
    };
    assert_eq!(
        register(&mut registry),
        register(&mut ExternalPackageRegistry::new())
    );
}
