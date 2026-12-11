use super::discovery_provider_imports::{
    ProviderBackedImportRequest, provider_logical_source_path, resolve_provider_backed_import,
};
use super::*;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceOwner;
use crate::builder_surface::package_metadata::PackageSetMembership;
use crate::builder_surface::{
    BuilderSurface, PackageOrigin, SourceFileKind, SourceFileKindRegistry,
};
use crate::compiler_frontend::paths::module_roots::ModuleRootTable;
use crate::compiler_frontend::semantic_identity::{ExactPackageBuild, StablePackageIdentity};
use crate::projects::html_project::external_js::js_import_provider::JsExternalImportProvider;
use std::sync::Arc;

/// Build the synthetic Stage 0 boundary services for one entry file without running the
/// semantic pipeline.
#[allow(
    clippy::too_many_arguments,
    reason = "the synthetic traversal fixture keeps the surface, resolver, namespace set and mutable external-import state separate for the caller"
)]
fn synthetic_traversal_fixture(
    entry: &Path,
    surface: &mut BuilderSurface,
    string_table: &mut StringTable,
) -> (
    ProjectPathResolver,
    ModuleNamespaceSet,
    PathInternerFork,
    ResourceInputRegistry,
    ExternalImportProviderCache,
    ExternalImportResolutionTable,
    ExternalPackageRegistry,
) {
    let entry = fs::canonicalize(entry).expect("entry should canonicalize");
    let source_root = entry
        .parent()
        .expect("entry has a containing directory")
        .to_path_buf();
    let source_package_indexes =
        super::super::source_package_discovery::build_source_package_boundary_indexes(
            &surface.source_packages,
            None,
            &surface.source_file_kinds,
            &surface.external_import_providers,
            string_table,
        )
        .expect("source package indexes should build");
    let prepared_roots = source_package_indexes.prepared_source_package_roots();
    let resolver = ProjectPathResolver::new_with_module_roots(
        source_root.clone(),
        source_root,
        prepared_roots,
        &surface.source_file_kinds,
        ModuleRootTable::empty(),
    );
    let namespace_set = ModuleNamespaceSet::for_single_file(
        source_package_indexes,
        &surface.binding_packages,
        &resolver,
        None,
        string_table,
    )
    .expect("synthetic namespace set should build");
    (
        resolver,
        namespace_set,
        PathInternerFork::empty(),
        ResourceInputRegistry::new(),
        ExternalImportProviderCache::new(),
        ExternalImportResolutionTable::new(),
        ExternalPackageRegistry::new(),
    )
}

#[test]
fn provider_identity_distinguishes_exact_builds_not_library_locations() {
    let kinds = SourceFileKindRegistry::new();
    let logical_path = |owner, root: &str| {
        let root = PathBuf::from(root);
        let source = root.join("scripts/draw.js");
        let resolver = ProjectPathResolver::new_with_module_roots(
            root.clone(),
            root,
            Default::default(),
            &kinds,
            ModuleRootTable::empty(),
        );
        provider_logical_source_path(owner, &resolver, &source).unwrap()
    };
    let renderer = |build| {
        StablePackageIdentity::external_package(
            "renderer".to_owned(),
            ExactPackageBuild::parse(build).unwrap(),
        )
    };
    let release = renderer("2027.2");
    let debug = renderer("2027.2-debug");
    let release_owner = ExternalImportSourceOwner::RegisteredPackage(&release);
    let debug_owner = ExternalImportSourceOwner::RegisteredPackage(&debug);
    let release_path = logical_path(release_owner, "packages/renderer/2027.2");
    let debug_path = logical_path(debug_owner, "packages/renderer/2027.2-debug");
    assert_ne!(release_path, debug_path);
    assert_eq!(
        debug_path,
        logical_path(debug_owner, "different-library/renderer/2027.2-debug")
    );
    assert!(debug_path.as_str().ends_with("/scripts/draw.js"));
    assert!(!debug_path.as_str().contains(':'));

    let builder = StablePackageIdentity::source_package(PackageOrigin::Builder, "builder/drawing");
    for owner in [
        ExternalImportSourceOwner::MainProject,
        ExternalImportSourceOwner::RegisteredPackage(&builder),
    ] {
        assert_eq!(logical_path(owner, "source").as_str(), "scripts/draw.js");
    }
}

#[test]
fn provider_cache_reuses_results_within_each_logical_boundary() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let provider_file = root.join("draw.js");
    fs::write(
        &provider_file,
        "/** @moth.sig draw || -> I32 */\nexport function draw() { return 7; }\n",
    )
    .unwrap();

    let resolver = ProjectPathResolver::new_with_module_roots(
        root.clone(),
        root.clone(),
        Default::default(),
        &SourceFileKindRegistry::new(),
        ModuleRootTable::empty(),
    );
    let shared = StablePackageIdentity::source_package(PackageOrigin::Builder, "builder/renderer");
    let exact = StablePackageIdentity::external_package(
        "renderer".to_owned(),
        ExactPackageBuild::parse("2027.2-debug").unwrap(),
    );
    let provider: Arc<dyn ExternalImportProvider> = Arc::new(JsExternalImportProvider::new());
    let providers = ExternalImportProviderRegistry::empty();
    let mut registry = ExternalPackageRegistry::new();
    let mut cache = ExternalImportProviderCache::new();
    let mut resolutions = ExternalImportResolutionTable::new();
    let mut discovery = ExternalImportDiscoveryState {
        external_packages: &mut registry,
        providers: &providers,
        cache: &mut cache,
        resolution_table: &mut resolutions,
    };
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let import_path = path_fork
        .try_intern_portable_path("draw.js", &mut string_table)
        .unwrap();
    let mut admit = |package, consumer_name| {
        let owner = ExternalImportSourceOwner::RegisteredPackage(package);
        let consumer = root.join(consumer_name);
        resolve_provider_backed_import(
            ProviderBackedImportRequest {
                consumer_canonical_path: &consumer,
                source_owner: owner,
                import_path,
                source_span: None,
                prefix_path: import_path,
                raw_prefix: "draw.js",
                provider: &provider,
                project_path_resolver: &resolver,
                package_set_membership: PackageSetMembership::Ordinary,
                path_fork: &mut path_fork,
                provider_sources: &mut ProviderOwnedSourceStaging::new(),
            },
            Some(provider_file.clone()),
            &mut discovery,
            &mut string_table,
        )
        .unwrap();
        let scope = discovery.resolution_table.for_owner(owner);
        let resolved = scope.get(&consumer, "draw.js").unwrap();
        let asset = resolved.runtime_asset.as_ref().unwrap();
        (resolved.package_id, asset.origin.clone())
    };

    let shared_binding = admit(&shared, "first.moth");
    let exact_binding = admit(&exact, "first.moth");
    assert_ne!(shared_binding.0, exact_binding.0);
    assert_ne!(
        shared_binding.1.logical_path(),
        exact_binding.1.logical_path()
    );
    assert_eq!(admit(&shared, "second.moth"), shared_binding);
    assert_eq!(admit(&exact, "second.moth"), exact_binding);
}

#[test]
fn synthetic_traversal_follows_qualified_occurrence_to_same_module_source() {
    let temp = tempfile::tempdir().expect("should create temporary source root");
    let directory = temp.path();
    let entry = directory.join("entry.moth");
    fs::write(
        &entry,
        "message = @helper answer
",
    )
    .expect("should write entry");
    fs::write(
        directory.join("helper.moth"),
        "answer #= 42
",
    )
    .expect("should write helper");

    let mut surface = BuilderSurface::with_mandatory_core();
    let mut string_table = StringTable::new();
    let (
        resolver,
        namespace_set,
        mut path_fork,
        mut resource_inputs,
        mut cache,
        mut resolution_table,
        mut packages,
    ) = synthetic_traversal_fixture(&entry, &mut surface, &mut string_table);
    let mut external_imports = ExternalImportDiscoveryState {
        external_packages: &mut packages,
        providers: &surface.external_import_providers,
        cache: &mut cache,
        resolution_table: &mut resolution_table,
    };
    let mut provider_sources = ProviderOwnedSourceStaging::new();
    let canonical_entry = fs::canonicalize(&entry).expect("entry should canonicalize");
    let outcome = discover_reachable_source_files(
        &canonical_entry,
        &namespace_set,
        &resolver,
        &StyleDirectiveRegistry::built_ins(),
        &mut external_imports,
        &mut provider_sources,
        &surface.source_file_kinds,
        &mut resource_inputs,
        &mut path_fork,
        &mut string_table,
    )
    .expect("synthetic traversal should follow the qualified occurrence");

    assert_eq!(
        outcome.input_files.len(),
        2,
        "the same-module helper is reachable only through the qualified occurrence"
    );
}

#[test]
fn synthetic_traversal_follows_moth_template_occurrence_to_helper_source() {
    let temp = tempfile::tempdir().expect("should create temporary source root");
    let directory = temp.path();
    let entry = directory.join("entry.moth");
    fs::write(&entry, "title #= @intro.mtf\n").expect("should write entry");
    fs::write(directory.join("intro.mtf"), "# [@settings site_name]\n")
        .expect("should write template");
    fs::write(directory.join("settings.moth"), "site_name #= \"Moth\"\n")
        .expect("should write helper");

    let mut surface = BuilderSurface::with_mandatory_core();
    let mut string_table = StringTable::new();
    let (
        resolver,
        namespace_set,
        mut path_fork,
        mut resource_inputs,
        mut cache,
        mut resolution_table,
        mut packages,
    ) = synthetic_traversal_fixture(&entry, &mut surface, &mut string_table);
    let mut external_imports = ExternalImportDiscoveryState {
        external_packages: &mut packages,
        providers: &surface.external_import_providers,
        cache: &mut cache,
        resolution_table: &mut resolution_table,
    };
    let mut provider_sources = ProviderOwnedSourceStaging::new();
    let canonical_entry = fs::canonicalize(&entry).expect("entry should canonicalize");
    let outcome = discover_reachable_source_files(
        &canonical_entry,
        &namespace_set,
        &resolver,
        &StyleDirectiveRegistry::built_ins(),
        &mut external_imports,
        &mut provider_sources,
        &surface.source_file_kinds,
        &mut resource_inputs,
        &mut path_fork,
        &mut string_table,
    )
    .expect("synthetic traversal should follow the template-head occurrence");

    assert_eq!(
        outcome.input_files.len(),
        3,
        "the template content source and the helper it selects must both be reachable"
    );
}

#[test]
fn synthetic_traversal_follows_moth_occurrence_to_template_content_source() {
    let temp = tempfile::tempdir().expect("should create temporary source root");
    let directory = temp.path();
    let entry = directory.join("entry.moth");
    fs::write(&entry, "message = @intro content\n").expect("should write entry");
    fs::write(directory.join("intro.mtf"), "hello\n").expect("should write template");

    let mut surface = BuilderSurface::with_mandatory_core();
    let mut string_table = StringTable::new();
    let (
        resolver,
        namespace_set,
        mut path_fork,
        mut resource_inputs,
        mut cache,
        mut resolution_table,
        mut packages,
    ) = synthetic_traversal_fixture(&entry, &mut surface, &mut string_table);
    let mut external_imports = ExternalImportDiscoveryState {
        external_packages: &mut packages,
        providers: &surface.external_import_providers,
        cache: &mut cache,
        resolution_table: &mut resolution_table,
    };
    let mut provider_sources = ProviderOwnedSourceStaging::new();
    let canonical_entry = fs::canonicalize(&entry).expect("entry should canonicalize");
    let outcome = discover_reachable_source_files(
        &canonical_entry,
        &namespace_set,
        &resolver,
        &StyleDirectiveRegistry::built_ins(),
        &mut external_imports,
        &mut provider_sources,
        &surface.source_file_kinds,
        &mut resource_inputs,
        &mut path_fork,
        &mut string_table,
    )
    .expect("synthetic traversal should follow the .moth occurrence to the template source");

    assert_eq!(
        outcome.input_files.len(),
        2,
        "the `.mtf` content source is reachable only through the `.moth` occurrence"
    );
}

#[test]
fn deferred_source_infrastructure_failure_dominates_diagnostic_in_both_orders() {
    let temp = tempfile::tempdir().expect("should create temporary source root");
    let invalid_utf8_path = temp.path().join("invalid.md");
    fs::write(&invalid_utf8_path, [0xff]).expect("should write invalid UTF-8 source");
    let directory_path = temp.path().join("directory.md");
    fs::create_dir(&directory_path).expect("should create directory where file is expected");
    let invalid_utf8_path =
        fs::canonicalize(invalid_utf8_path).expect("invalid UTF-8 source should canonicalize");
    let directory_path =
        fs::canonicalize(directory_path).expect("directory source should canonicalize");

    for ordered_paths in [
        [invalid_utf8_path.clone(), directory_path.clone()],
        [directory_path.clone(), invalid_utf8_path.clone()],
    ] {
        let files = ordered_paths
            .into_iter()
            .map(|path| ReachableSourceFile {
                path,
                kind: SourceFileKind::PlainMarkdown,
            })
            .collect::<Vec<_>>();
        let registration_index = SourceRegistrationIndex::from_rows(
            files
                .iter()
                .map(|file| (file.path.as_path(), SourceKind::Compiler(file.kind))),
        );
        let mut string_table = StringTable::new();
        let source_files = SourceDatabase::from_registration_index_sorted_by_logical_path(
            &registration_index,
            &files[0].path,
            None,
            &mut string_table,
        )
        .expect("deferred sources should register");
        let mut source_builder = SourceDatabaseBuilder::new(source_files);
        let missing_sources = files
            .iter()
            .enumerate()
            .map(|(input_index, source_file)| MissingSourceFile {
                input_index,
                source_file: source_file.clone(),
            })
            .collect();
        let load_results = discovery_missing_source_load::load_missing_sources(missing_sources);
        let mut path_fork = source_builder.sources().fork_path_interner();

        let error = discovery_finalization::finalize_missing_source_loads(
            &files,
            load_results,
            &mut source_builder,
            &mut string_table,
            &mut path_fork,
        )
        .expect_err("the deferred directory read should fail");

        assert!(
            matches!(
                &error,
                SourceDiscoveryError::Premerge(PreparedFailure::Infrastructure(_))
            ),
            "infrastructure failure should dominate regardless of load order: {error:?}"
        );
    }
}
