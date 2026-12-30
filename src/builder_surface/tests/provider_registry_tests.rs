//! Unit tests for the external import provider registry and cache.
//!
//! WHAT: proves that `BuilderSurface` initializes the registry correctly, providers can be
//!       registered and discovered, the registry clones correctly, and cache keys behave
//!       as expected.

use crate::builder_surface::BuilderSurface;
use crate::builder_surface::external_import_providers::cache::{
    ExternalImportCacheKey, ExternalImportProviderCache,
};
use crate::builder_surface::external_import_providers::provider::{
    ExternalFileExtension, ExternalImportProvider, ExternalImportProviderContext,
    ExternalImportProviderKind, ExternalImportRequest, RequiredRuntimeImport,
    ResolvedExternalImport, RuntimeAssetIdentity,
};
use crate::builder_surface::external_import_providers::registry::ExternalImportProviderRegistry;
use crate::builder_surface::external_import_providers::resolution_table::{
    ExternalImportResolutionTable, ExternalImportSourceOwner,
};
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::external_packages::{
    ExternalFunctionId, ExternalPackageId, ExternalPackageRegistry, ExternalTypeId,
};
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableProviderResourceOwnerId, StableResourceOriginId,
    StableResourceOwnerId,
};
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug)]
struct DummyProvider {
    kind: ExternalImportProviderKind,
    extensions: Vec<ExternalFileExtension>,
}

impl ExternalImportProvider for DummyProvider {
    fn kind(&self) -> ExternalImportProviderKind {
        self.kind.clone()
    }

    fn supported_extensions(&self) -> &[ExternalFileExtension] {
        &self.extensions
    }

    fn resolve_external_import(
        &self,
        _request: ExternalImportRequest,
        context: &mut ExternalImportProviderContext,
    ) -> Result<Option<ResolvedExternalImport>, PreparedFailure> {
        let package_id = context
            .package_registry
            .register_package(
                "@builder/test/dummy",
                crate::builder_surface::PackageOrigin::Builder,
            )
            .expect("test package registration should succeed");

        Ok(Some(ResolvedExternalImport {
            package_id,
            exported_types: vec![ExternalTypeId(1)],
            exported_free_functions: vec![ExternalFunctionId::Synthetic(2)],
            runtime_asset: Some(fixture_js_runtime_asset(
                PathBuf::from("/test/asset.js"),
                "registry",
            )),
            required_runtime_imports: vec![RequiredRuntimeImport {
                module_name: "@moth/runtime".to_owned(),
                imported_names: vec!["mothOk".to_owned(), "mothErr".to_owned()],
            }],
        }))
    }
}

// ------------------------------
//  BuilderSurface initialization
// ------------------------------

/// Build one JS runtime asset fixture whose origin carries a stable provider owner.
fn fixture_js_runtime_asset(
    canonical_source_path: PathBuf,
    destination_stem: &str,
) -> RuntimeAssetIdentity {
    let owner = StableResourceOwnerId::Provider(StableProviderResourceOwnerId::new(
        "html-js",
        StablePackageIdentity::binding(
            crate::builder_surface::PackageOrigin::ProjectLocal,
            "@test/fixtures",
        ),
    ));

    RuntimeAssetIdentity {
        origin: StableResourceOriginId::new(
            owner,
            PortableResourcePath::from_relative_logical_path(std::path::Path::new(&format!(
                "_moth/js/{destination_stem}.js"
            )))
            .expect("fixture asset logical path should be valid"),
        ),
        canonical_source_path,
        package_set_membership:
            crate::builder_surface::package_metadata::PackageSetMembership::Ordinary,
        asset_kind: "js".to_owned(),
        wasm: None,
        source_domain: None,
        source_span: None,
    }
}

#[test]
fn builder_surface_with_mandatory_core_has_no_external_import_providers() {
    let builder_surface = BuilderSurface::with_mandatory_core();

    assert!(builder_surface.external_import_providers.is_empty());
}

// ------------------------------
//  Provider registration
// ------------------------------

#[test]
fn registering_provider_makes_extension_discoverable() {
    let mut registry = ExternalImportProviderRegistry::empty();
    let provider = Arc::new(DummyProvider {
        kind: "js".into(),
        extensions: vec!["js".into()],
    });

    registry.register(provider);

    assert!(registry.supports_extension("js"));
    assert!(!registry.supports_extension("wit"));
}

#[test]
fn find_by_extension_returns_matching_provider() {
    let mut registry = ExternalImportProviderRegistry::empty();
    let provider = Arc::new(DummyProvider {
        kind: "js".into(),
        extensions: vec!["js".into(), "mjs".into()],
    });

    registry.register(provider);

    let found = registry.find_by_extension("mjs");
    assert!(found.is_some());
    assert_eq!(found.unwrap().kind(), ExternalImportProviderKind::new("js"));
}

// ------------------------------
//  Clone behavior
// ------------------------------

#[test]
fn provider_registry_is_cloneable() {
    let mut registry = ExternalImportProviderRegistry::empty();
    let provider = Arc::new(DummyProvider {
        kind: "js".into(),
        extensions: vec!["js".into()],
    });

    registry.register(provider);
    let cloned = registry.clone();

    assert_eq!(cloned.len(), 1);
    assert!(cloned.supports_extension("js"));
}

#[test]
fn builder_surface_with_providers_is_cloneable() {
    let mut builder_surface = BuilderSurface::with_mandatory_core();
    let provider = Arc::new(DummyProvider {
        kind: "js".into(),
        extensions: vec!["js".into()],
    });

    builder_surface.external_import_providers.register(provider);
    let cloned = builder_surface.clone();

    assert!(cloned.external_import_providers.supports_extension("js"));
}

// ------------------------------
//  Cache key behavior
// ------------------------------

#[test]
fn cache_key_distinguishes_provider_kinds_and_matches_identical_keys() {
    let path = PathBuf::from("/project/lib/helper.js");
    let logical_source_path =
        PortableResourcePath::from_relative_logical_path(Path::new("lib/helper.js")).unwrap();

    let key_js = ExternalImportCacheKey {
        canonical_source_path: path.clone(),
        logical_source_path: logical_source_path.clone(),
        provider_kind: "js".into(),
        binding_scope: None,
    };
    let key_wit = ExternalImportCacheKey {
        canonical_source_path: path.clone(),
        logical_source_path: logical_source_path.clone(),
        provider_kind: "wit".into(),
        binding_scope: None,
    };

    assert_ne!(key_js, key_wit);

    // Repeated imports reuse the result when physical path, logical path and provider agree.
    let key_js_again = ExternalImportCacheKey {
        canonical_source_path: path,
        logical_source_path,
        provider_kind: "js".into(),
        binding_scope: None,
    };
    assert_eq!(key_js, key_js_again);
}

// ------------------------------
//  Provider resolution result
// ------------------------------

#[test]
fn dummy_provider_resolves_import_with_all_fields() {
    let provider = Arc::new(DummyProvider {
        kind: "js".into(),
        extensions: vec!["js".into()],
    });
    let mut registry = ExternalPackageRegistry::default();
    let mut cache = ExternalImportProviderCache::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut context = ExternalImportProviderContext {
        package_registry: &mut registry,
        cache: &mut cache,
        path_fork: &mut path_fork,
        string_table: &mut string_table,
        provider_sources: None,
    };

    let request = ExternalImportRequest {
        import_path: "@builder/test/dummy".to_owned(),
        binding_scope: None,
        logical_source_path: PortableResourcePath::from_relative_logical_path(
            std::path::Path::new("dummy.js"),
        )
        .expect("fixture logical path should be portable"),
        canonical_source_path: PathBuf::from("/test/dummy.js"),
        source_span: None,
    };

    let result = provider.resolve_external_import(request, &mut context);

    let resolved = result
        .expect("resolution should succeed")
        .expect("resolution should return Some");

    assert_eq!(resolved.exported_types.len(), 1);
    assert_eq!(resolved.exported_free_functions.len(), 1);
    assert!(resolved.runtime_asset.is_some());
    assert_eq!(resolved.required_runtime_imports.len(), 1);
}

// ------------------------------
//  Resolution table indexing
// ------------------------------

fn resolution_table_import(package_id: u32) -> ResolvedExternalImport {
    ResolvedExternalImport {
        package_id: ExternalPackageId(package_id),
        exported_types: vec![ExternalTypeId(package_id)],
        exported_free_functions: vec![ExternalFunctionId::Synthetic(package_id)],
        runtime_asset: None,
        required_runtime_imports: vec![],
    }
}

#[test]
fn resolution_table_replacing_same_source_prefix_updates_collected_package() {
    let mut table = ExternalImportResolutionTable::new();

    let source = Path::new("/project/src/main.moth");
    let owner = ExternalImportSourceOwner::MainProject;
    table.insert(owner, source, "helper.js", resolution_table_import(1));
    table.insert(owner, source, "helper.js", resolution_table_import(2));

    let source_files = [source];
    let imports = table.for_owner(owner);
    let result = imports
        .package_ids_for_paths(&source_files)
        .collect::<Vec<_>>();

    assert_eq!(result, [ExternalPackageId(2)]);

    let retrieved = imports
        .get(source, "helper.js")
        .expect("replacement should keep exact lookup available");
    assert_eq!(retrieved.package_id, ExternalPackageId(2));
    assert_eq!(retrieved.exported_types, vec![ExternalTypeId(2)]);
    assert_eq!(
        retrieved.exported_free_functions,
        vec![ExternalFunctionId::Synthetic(2)]
    );
}

#[test]
fn resolution_table_collects_different_packages_from_different_source_files() {
    let mut table = ExternalImportResolutionTable::new();

    // Same module-relative prefix in different owning modules may resolve to distinct packages.
    let owner = ExternalImportSourceOwner::MainProject;
    let entry = Path::new("/project/src/@entry.moth");
    let feature = Path::new("/project/src/feature/@entry.moth");
    table.insert(owner, entry, "lib.js", resolution_table_import(1));
    table.insert(owner, feature, "lib.js", resolution_table_import(2));

    let source_files = [entry, feature];
    let package_ids: Vec<_> = table
        .for_owner(owner)
        .package_ids_for_paths(&source_files)
        .collect();

    assert_eq!(package_ids, [ExternalPackageId(1), ExternalPackageId(2)]);
}

// ------------------------------
//  Cache operations
// ------------------------------

#[test]
fn cache_stores_and_retrieves_resolved_import() {
    let mut cache = ExternalImportProviderCache::new();
    let key = ExternalImportCacheKey {
        canonical_source_path: PathBuf::from("/test/lib.js"),
        logical_source_path: PortableResourcePath::from_relative_logical_path(Path::new("lib.js"))
            .unwrap(),
        provider_kind: "js".into(),
        binding_scope: None,
    };
    let resolved = ResolvedExternalImport {
        package_id: ExternalPackageId(1),
        exported_types: vec![],
        exported_free_functions: vec![],
        runtime_asset: None,
        required_runtime_imports: vec![],
    };

    assert!(!cache.contains_key(&key));
    cache.insert(key.clone(), resolved.clone());
    assert!(cache.contains_key(&key));

    let retrieved = cache.get(&key).expect("should retrieve cached entry");
    assert_eq!(retrieved.package_id, ExternalPackageId(1));
}
