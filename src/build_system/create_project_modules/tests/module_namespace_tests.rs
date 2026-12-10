use super::*;
use crate::build_system::create_project_modules::module_identity::{
    ModuleIdentityRecord, ModuleIdentityTable,
};
use crate::build_system::create_project_modules::source_package_discovery::build_source_package_boundary_indexes;
use crate::build_system::create_project_modules::source_tree_index::SourceTreeProjectContext;
use crate::build_system::package_selection::{
    PackageRootBinding, SelectedSourcePackage, SelectedSourcePackages,
};
use crate::builder_surface::external_import_providers::registry::ExternalImportProviderRegistry;
use crate::builder_surface::{
    PackageOrigin, SourceFileKind, SourceFileKindRegistry, SourcePackageRegistry,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::compiler_messages::DiagnosticSeverity;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::headers::dependency_target::DependencyTargetKind;
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::semantic_identity::{
    ExactPackageBuild, ModuleRootFiles, ModuleRootRole, StablePackageIdentity,
};
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceKind};
use crate::compiler_frontend::symbols::identity::DependencyShellId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::settings::Config;
use std::path::PathBuf;

fn record(
    root: &str,
    logical: &str,
    normal: bool,
    support: bool,
    package: &StablePackageIdentity,
) -> ModuleIdentityRecord {
    ModuleIdentityRecord::new(
        PathBuf::from(root),
        ModuleRootFiles::new(
            normal.then(|| PathBuf::from(format!("{root}/@root.moth"))),
            support.then(|| PathBuf::from(format!("{root}/@package.moth"))),
            None,
        ),
        PathBuf::from(logical),
        package,
    )
    .expect("synthetic structural record should be valid")
}

fn cross_module_surface(namespace: &ModuleNamespace, key: &str) -> Option<ModuleRootRole> {
    match namespace.entries.get(key) {
        Some(NamespaceEntry::CrossModule { surface, .. }) => Some(*surface),
        _ => None,
    }
}

fn cross_module_entry(module_index: usize) -> NamespaceEntry {
    NamespaceEntry::CrossModule {
        target_module_id: ModuleId::from_index(module_index),
        surface: ModuleRootRole::Normal,
    }
}

#[test]
fn paired_root_surface_is_selected_by_consumer_position() {
    let package = StablePackageIdentity::project_local("docs");
    let records = vec![
        record("/app", "", true, false, &package),
        record("/app/engine", "engine", true, true, &package),
        record("/app/ui", "ui", true, false, &package),
    ];
    let identities = ModuleIdentityTable::from_records(records);

    let parent = identities
        .module_id_for_directory(std::path::Path::new("/app"))
        .expect("parent module should exist");
    let engine = identities
        .module_id_for_directory(std::path::Path::new("/app/engine"))
        .expect("engine module should exist");
    let sibling = identities
        .module_id_for_directory(std::path::Path::new("/app/ui"))
        .expect("sibling module should exist");

    let mut parent_namespace = ModuleNamespace::new();
    populate_package_cross_module_targets(&mut parent_namespace, &identities, parent);
    assert_eq!(
        cross_module_surface(&parent_namespace, "engine"),
        Some(ModuleRootRole::Normal),
        "the parent must select the paired normal surface"
    );

    let mut sibling_namespace = ModuleNamespace::new();
    populate_package_cross_module_targets(&mut sibling_namespace, &identities, sibling);
    assert_eq!(
        cross_module_surface(&sibling_namespace, "engine"),
        Some(ModuleRootRole::Support),
        "a sibling branch must select the paired support surface"
    );

    let mut engine_namespace = ModuleNamespace::new();
    populate_package_cross_module_targets(&mut engine_namespace, &identities, engine);
    assert_eq!(
        cross_module_surface(&engine_namespace, "engine"),
        None,
        "a paired module must not import its own support surface"
    );
}

#[test]
fn paired_support_is_suppressed_for_parent_even_through_an_unrooted_directory() {
    let package = StablePackageIdentity::project_local("docs");
    let records = vec![
        record("/app", "", true, false, &package),
        record("/app/group/engine", "group/engine", true, true, &package),
        record("/app/ui", "ui", true, false, &package),
    ];
    let identities = ModuleIdentityTable::from_records(records);
    let parent = identities
        .module_id_for_directory(std::path::Path::new("/app"))
        .expect("parent module should exist");

    let mut parent_namespace = ModuleNamespace::new();
    populate_package_cross_module_targets(&mut parent_namespace, &identities, parent);
    assert_eq!(
        cross_module_surface(&parent_namespace, "group/engine"),
        Some(ModuleRootRole::Normal),
        "the parent still imports the paired normal surface through the unrooted directory"
    );
    assert_eq!(
        cross_module_surface(&parent_namespace, "engine"),
        None,
        "the support surface must not be added under a basename for the parent"
    );
}

#[test]
fn entry_root_file_is_not_a_same_module_namespace_entry() {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let root = std::fs::canonicalize(temp.path()).expect("project root should canonicalize");
    for root_file in ["@entry.moth", "@mod.moth", "@package.moth", "shared.moth"] {
        std::fs::write(root.join(root_file), "").expect("should write fixture source");
    }

    let config = Config::new(root.clone());
    let mut string_table = StringTable::new();
    let index = SourceTreeIndex::discover(
        root.clone(),
        SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &config,
        &SourcePackageRegistry::default(),
        &SourceFileKindRegistry::default(),
        &ExternalImportProviderRegistry::default(),
        &mut string_table,
    )
    .expect("source tree index should build");
    let module_id = index
        .module_identities()
        .module_ids()
        .next()
        .expect("the root directory should be one structural module");
    assert_eq!(
        index.owned_source_indices(module_id).len(),
        4,
        "all three roots and the helper must be owned sources before namespace filtering"
    );

    let mut namespace = ModuleNamespace::new();
    populate_same_module_entries(&mut namespace, &index, module_id);

    for root_key in ["@entry", "@mod", "@package"] {
        assert!(
            !namespace.entries.contains_key(root_key),
            "a special root file must not become a same-module namespace entry: {root_key}"
        );
    }
    assert!(
        matches!(
            namespace.entries.get("shared"),
            Some(NamespaceEntry::SameModuleSource { .. })
        ),
        "ordinary helper sources remain same-module namespace entries"
    );
    assert_eq!(
        namespace.entries.len(),
        1,
        "only the helper source should enter the same-module namespace"
    );
}

#[test]
fn config_named_template_publishes_reserved_key_as_same_module_source() {
    let temp = tempfile::tempdir().expect("should create temp dir");
    let root = std::fs::canonicalize(temp.path()).expect("project root should canonicalize");
    std::fs::write(root.join("@entry.moth"), "").expect("should write entry root");
    std::fs::write(root.join("@config.moth.mtf"), "reserved key fixture")
        .expect("should write config-named template");

    let config = Config::new(root.clone());
    let mut string_table = StringTable::new();
    let index = SourceTreeIndex::discover(
        root.clone(),
        SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &config,
        &SourcePackageRegistry::default(),
        &SourceFileKindRegistry::default(),
        &ExternalImportProviderRegistry::default(),
        &mut string_table,
    )
    .expect("source tree index should build");
    let module_id = index
        .module_identities()
        .module_ids()
        .next()
        .expect("the root directory should be one structural module");

    let mut namespace = ModuleNamespace::new();
    populate_same_module_entries(&mut namespace, &index, module_id);

    assert!(
        matches!(
            namespace.entries.get("@config.moth"),
            Some(NamespaceEntry::SameModuleSource {
                source_kind: SourceFileKind::MothTemplate,
                ..
            })
        ),
        "the ordinary template must publish the reserved spelling as a same-module source key"
    );
    assert!(
        !matches!(
            namespace.entries.get("@config.moth"),
            Some(NamespaceEntry::CrossModule { .. })
        ),
        "a same-module template must never masquerade as a cross-module facade"
    );
}

#[test]
fn extensionless_portable_path_strips_only_the_final_component_extension() {
    assert_eq!(extensionless_portable_path("src/a.moth"), "src/a");
    assert_eq!(extensionless_portable_path("src/a.b.moth"), "src/a.b");
    assert_eq!(extensionless_portable_path("src/a"), "src/a");
    assert_eq!(extensionless_portable_path("src.d/a.moth"), "src.d/a");
    assert_eq!(extensionless_portable_path(".moth"), ".moth");
    assert_eq!(extensionless_portable_path("src/.moth"), "src/.moth");
}

/// A literal backslash is an ordinary Unix filename byte, not a module separator.
///
/// WHY: the key is derived from an already-portable logical spelling without a native-path or
/// display round trip, so `a\b` stays distinct from a real nested `a/b`. A display conversion
/// here collapsed both under `src/a/b` and falsely marked their namespace ambiguous.
#[cfg(unix)]
#[test]
fn literal_backslash_source_names_keep_distinct_namespace_keys() {
    let backslash_key = extensionless_portable_path("src/a\\b.moth");
    let nested_key = extensionless_portable_path("src/a/b.moth");

    assert_eq!(backslash_key, "src/a\\b");
    assert_eq!(nested_key, "src/a/b");

    let mut namespace = ModuleNamespace::new();
    namespace.insert(backslash_key, cross_module_entry(0));
    namespace.insert(nested_key, cross_module_entry(1));

    assert_eq!(
        namespace.entries.len(),
        2,
        "distinct native names must not collapse into one namespace key"
    );
    assert!(!namespace.is_ambiguous("src/a\\b"));
    assert!(!namespace.is_ambiguous("src/a/b"));
}

/// Same-stem `.moth` and `.mtf` sources still share one extensionless lookup key.
#[test]
fn same_stem_moth_and_mtf_sources_remain_ambiguous() {
    let moth_key = extensionless_portable_path("src/part.moth");
    let mtf_key = extensionless_portable_path("src/part.mtf");
    assert_eq!(moth_key, "src/part");
    assert_eq!(mtf_key, "src/part");

    let mut namespace = ModuleNamespace::new();
    namespace.insert(moth_key, cross_module_entry(0));
    namespace.insert(mtf_key, cross_module_entry(1));

    assert_eq!(namespace.entries.len(), 1);
    assert!(namespace.is_ambiguous("src/part"));
}

fn planned_route(key: &str, facade: usize, surface: ModuleRootRole) -> PlannedRouteEntry {
    let base_key = key.rsplit_once('/').map_or("", |(base, _)| base);
    planned_route_with_base(key, base_key, facade, surface)
}

fn planned_route_with_base(
    key: &str,
    base_key: &str,
    facade: usize,
    surface: ModuleRootRole,
) -> PlannedRouteEntry {
    PlannedRouteEntry {
        key: key.to_owned(),
        base_key: base_key.to_owned(),
        facade_module_id: ModuleId::from_index(facade),
        surface,
        route: PublicExportRoute::from_canonical_spelling(
            key.rsplit_once('/')
                .map(|(_, route)| route)
                .unwrap_or(key)
                .to_owned(),
        ),
        span: SourceSpan::new(SourceId::from_index(facade + 1), LocalSpan::source_start()),
    }
}

/// Fail the test when route planning reports an internal invariant failure instead of a collision.
fn route_planning_result(
    result: Result<Option<RouteCollision>, RoutePublicationFailure>,
) -> Option<RouteCollision> {
    result.unwrap_or_else(|_| panic!("route planning must not report an invariant failure"))
}

#[test]
fn route_planning_rejects_exact_and_case_only_entry_collisions() {
    let mut entries = BTreeMap::new();
    entries.insert("child/forms".to_owned(), cross_module_entry(1));

    for route_key in ["child/forms", "child/Forms"] {
        let collision = route_planning_result(first_route_collision(
            &[planned_route(route_key, 0, ModuleRootRole::Normal)],
            &BTreeMap::new(),
            &entries,
            &[],
            &BTreeSet::new(),
            None,
            None,
        ))
        .expect("a route folding onto a namespace entry must collide");
        assert_eq!(collision.route_key, route_key);
        assert_eq!(collision.span.source(), SourceId::from_index(1));
        assert!(collision.related_span.is_none());
    }
}

#[test]
fn route_planning_rejects_distinct_facade_collisions() {
    let collision = route_planning_result(first_route_collision(
        &[
            planned_route("a/b/c", 0, ModuleRootRole::Normal),
            planned_route("a/b/c", 1, ModuleRootRole::Normal),
        ],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &[],
        &BTreeSet::new(),
        None,
        None,
    ))
    .expect("two facades publishing one folded route must collide");
    assert_eq!(collision.route_key, "a/b/c");
    assert_eq!(collision.span.source(), SourceId::from_index(2));
    assert_eq!(
        collision
            .related_span
            .expect("the competing facade keeps its authored site")
            .source(),
        SourceId::from_index(1)
    );
}

#[test]
fn route_planning_rejects_source_package_prefix_collisions() {
    let collision = route_planning_result(first_route_collision(
        &[planned_route("a/b", 0, ModuleRootRole::Normal)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &["a"],
        &BTreeSet::new(),
        None,
        None,
    ))
    .expect("a route overlapping a source-package prefix must collide");
    assert_eq!(collision.route_key, "a/b");
    assert_eq!(collision.span.source(), SourceId::from_index(1));
    assert!(collision.related_span.is_none());
    assert_eq!(
        collision.registered_package_prefix.as_deref(),
        Some("a"),
        "a source-package overlap must retain the prefix its deferred report resolves"
    );
}

#[test]
fn route_planning_keeps_binding_package_prefix_collisions_single_site() {
    let binding_packages = BTreeSet::from(["a".to_owned()]);
    let collision = route_planning_result(first_route_collision(
        &[planned_route("a/b", 0, ModuleRootRole::Normal)],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &[],
        &binding_packages,
        None,
        None,
    ))
    .expect("a route overlapping a binding-package prefix must collide");
    assert_eq!(collision.route_key, "a/b");
    assert!(
        collision.related_span.is_none(),
        "a binding package owns no authored content site"
    );
    assert!(
        collision.registered_package_prefix.is_none(),
        "a binding package collision must not enter the deferred package report path"
    );
}

#[test]
fn route_planning_validates_ambiguous_claims_against_visible_providers() {
    let ambiguous = BTreeMap::from([(
        "forms/cards".to_owned(),
        vec![planned_route("forms/cards", 2, ModuleRootRole::Support)],
    )]);
    let mut entries = BTreeMap::new();
    entries.insert("forms/cards".to_owned(), cross_module_entry(1));

    let collision = route_planning_result(first_route_collision(
        &[],
        &ambiguous,
        &entries,
        &[],
        &BTreeSet::new(),
        None,
        None,
    ))
    .expect("a visible child facade must reject an ambiguous-base route eagerly");
    assert_eq!(collision.route_key, "forms/cards");
    assert_eq!(collision.span.source(), SourceId::from_index(3));

    let prefix_collision = route_planning_result(first_route_collision(
        &[],
        &ambiguous,
        &BTreeMap::new(),
        &["forms"],
        &BTreeSet::new(),
        None,
        None,
    ))
    .expect("a registered package prefix must reject an ambiguous-base route eagerly");
    assert_eq!(prefix_collision.route_key, "forms/cards");

    assert!(
        route_planning_result(first_route_collision(
            &[],
            &ambiguous,
            &BTreeMap::new(),
            &[],
            &BTreeSet::new(),
            None,
            None,
        ))
        .is_none(),
        "duplicate identical claims behind one ambiguous base must stay latent until selected"
    );
}

#[test]
fn route_planning_rejects_mixed_ambiguous_and_selectable_claims() {
    let selectable = planned_route("forms/cards/detail", 1, ModuleRootRole::Normal);
    let ambiguous = BTreeMap::from([(
        "forms/cards/detail".to_owned(),
        vec![planned_route(
            "forms/cards/detail",
            3,
            ModuleRootRole::Support,
        )],
    )]);

    let collision = route_planning_result(first_route_collision(
        &[selectable],
        &ambiguous,
        &BTreeMap::new(),
        &[],
        &BTreeSet::new(),
        None,
        None,
    ))
    .expect("a healthy child route must not be shadowed by an unrelated ambiguous base");
    assert_eq!(collision.route_key, "forms/cards/detail");
    assert_eq!(
        collision.span.source(),
        SourceId::from_index(4),
        "the ambiguous-base route operand is the primary site"
    );
    assert_eq!(
        collision
            .related_span
            .expect("the selectable child route keeps its authored site")
            .source(),
        SourceId::from_index(2)
    );
}

#[test]
fn route_planning_rejects_colliding_claims_behind_distinct_ambiguous_bases() {
    // `forms` and `forms/cards` are independently ambiguous bases. Their routes produce one
    // consumer key, but neither base owns the other, so the duplicate must not stay latent.
    let ambiguous = BTreeMap::from([(
        "forms/cards/detail".to_owned(),
        vec![
            planned_route_with_base(
                "forms/cards/detail",
                "forms/cards",
                1,
                ModuleRootRole::Normal,
            ),
            planned_route_with_base("forms/cards/detail", "forms", 2, ModuleRootRole::Support),
        ],
    )]);

    let collision = route_planning_result(first_route_collision(
        &[],
        &ambiguous,
        &BTreeMap::new(),
        &[],
        &BTreeSet::new(),
        None,
        None,
    ))
    .expect("routes behind distinct ambiguous bases must collide eagerly");
    assert_eq!(collision.route_key, "forms/cards/detail");
    let mut sources = [
        collision.span.source().index(),
        collision
            .related_span
            .expect("the competing ambiguous base keeps its authored site")
            .source()
            .index(),
    ];
    sources.sort_unstable();
    assert_eq!(sources, [2, 3], "both route operands must be named");

    let same_base = BTreeMap::from([(
        "forms/cards/detail".to_owned(),
        vec![
            planned_route_with_base(
                "forms/cards/detail",
                "forms/cards",
                1,
                ModuleRootRole::Normal,
            ),
            planned_route_with_base(
                "forms/Cards/detail",
                "forms/cards",
                2,
                ModuleRootRole::Support,
            ),
        ],
    )]);
    assert!(
        route_planning_result(first_route_collision(
            &[],
            &same_base,
            &BTreeMap::new(),
            &[],
            &BTreeSet::new(),
            None,
            None,
        ))
        .is_none(),
        "case variants of one folded ambiguous base keep identical route claims latent"
    );
}

#[test]
fn route_planning_keeps_each_distinct_facade_claim_before_collision_checks() {
    let mut namespace = ModuleNamespace::new();
    namespace.insert("a".to_owned(), cross_module_entry(0));
    namespace.insert("a/b".to_owned(), cross_module_entry(1));
    let routes = FacadeRouteIndex::from_claims([
        (
            ModuleId::from_index(0),
            ModuleRootRole::Normal,
            PublicExportRoute::from_canonical_spelling("b/x".to_owned()),
        ),
        (
            ModuleId::from_index(1),
            ModuleRootRole::Normal,
            PublicExportRoute::from_canonical_spelling("x".to_owned()),
        ),
    ]);

    let (planned, ambiguous) = planned_route_entries(&namespace, &routes);
    assert!(ambiguous.is_empty());
    assert_eq!(
        planned.len(),
        2,
        "two distinct facades claiming one consumer key must both reach collision validation"
    );
    assert_eq!(planned[0].key, "a/b/x");
    assert_eq!(planned[1].key, "a/b/x");
}

#[test]
fn route_planning_marks_route_keys_under_an_ambiguous_base_as_ambiguous() {
    let mut namespace = ModuleNamespace::new();
    namespace.insert("forms".to_owned(), cross_module_entry(0));
    namespace.insert("forms".to_owned(), cross_module_entry(1));
    let routes = FacadeRouteIndex::from_claims([
        (
            ModuleId::from_index(0),
            ModuleRootRole::Normal,
            PublicExportRoute::from_canonical_spelling("x".to_owned()),
        ),
        (
            ModuleId::from_index(1),
            ModuleRootRole::Normal,
            PublicExportRoute::from_canonical_spelling("y".to_owned()),
        ),
    ]);

    let (planned, ambiguous) = planned_route_entries(&namespace, &routes);
    assert!(
        planned.is_empty(),
        "no route under an ambiguous base may publish a selectable entry"
    );
    assert_eq!(
        ambiguous.keys().map(String::as_str).collect::<Vec<_>>(),
        ["forms/x", "forms/y"],
        "the discarded claimant's route must stay ambiguous too"
    );
}

/// Index one project module with a local provider row and build its namespace and source database.
///
/// `drop_provider_slot` skews the database against the index, which no valid compilation can
/// produce. It is the only way a collision's `matched_local` entry fails to resolve a span.
fn route_claim_fixture(
    drop_provider_slot: bool,
) -> (
    tempfile::TempDir,
    SourceTreeIndex,
    SourcePackageBoundaryIndexes,
    ModuleNamespace,
    SourceDatabase,
) {
    let temporary_directory = tempfile::tempdir().expect("should create temp dir");
    let root = std::fs::canonicalize(temporary_directory.path())
        .expect("project root should canonicalize");
    std::fs::write(root.join("@mod.moth"), "$export\nroot_label #= 1\n")
        .expect("should write normal facade");
    std::fs::write(root.join("@package.moth"), "$export\npackage_label #= 1\n")
        .expect("should write package facade");
    std::fs::create_dir_all(root.join("forms")).expect("should create provider folder");
    std::fs::write(root.join("forms/x.moth"), "value #= 1\n").expect("should write provider");
    let config = Config::new(root.clone());
    let mut string_table = StringTable::new();
    let index = SourceTreeIndex::discover(
        root.clone(),
        SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &config,
        &SourcePackageRegistry::default(),
        &SourceFileKindRegistry::default(),
        &ExternalImportProviderRegistry::default(),
        &mut string_table,
    )
    .expect("source tree index should build");
    let module_id = index
        .module_identities()
        .module_ids()
        .next()
        .expect("the root directory is one structural module");
    let mut namespace = ModuleNamespace::new();
    populate_same_module_entries(&mut namespace, &index, module_id);
    assert!(
        matches!(
            namespace.entries.get("forms/x"),
            Some(NamespaceEntry::SameModuleSource { .. })
        ),
        "the provider must be an indexed same-module namespace entry"
    );
    let mut source_files = SourceDatabase::from_ordered_registration_index(
        &index.source_registration_index(),
        &root,
        None,
        &mut string_table,
    )
    .expect("indexed inventory should register");
    if drop_provider_slot {
        let provider = root.join("forms/x.moth");
        source_files
            .remove_for_test_reuse(&provider)
            .expect("the indexed provider slot should exist before skew");
        assert!(
            source_files.get_by_canonical_path(&provider).is_none(),
            "the fixture must leave the collision site unavailable"
        );
    }
    let mut packages = SourcePackageRegistry::default();
    packages
        .register_filesystem_root("forms", root, PackageOrigin::ProjectLocal)
        .expect("the fixture package should register");
    let package_indexes = build_source_package_boundary_indexes(
        &packages,
        None,
        &SourceFileKindRegistry::default(),
        &ExternalImportProviderRegistry::default(),
        &mut string_table,
    )
    .expect("the fixture package boundary should index");
    (
        temporary_directory,
        index,
        package_indexes,
        namespace,
        source_files,
    )
}

fn assert_unavailable_collision_site_failure(
    failure: RoutePublicationFailure,
    expected_route: &str,
) {
    let PreparedFailure::Infrastructure(errors) = failure.failure else {
        panic!("a detected collision with an unavailable site must not return Ok or diagnosed");
    };
    let causes = errors.iter().collect::<Vec<_>>();
    assert_eq!(causes.len(), 1, "the invariant lane reports one cause");
    assert_eq!(causes[0].kind, InfrastructureFailureKind::Internal);
    assert_eq!(causes[0].stage, CompilerStage::ProjectBuildAssembly);
    assert!(
        causes[0].message.contains(expected_route),
        "the invariant failure must name the lost route: {}",
        causes[0].message
    );
    assert!(
        failure.package_donors.is_none(),
        "an unresolved site cannot request a package report domain"
    );
}

#[test]
fn exhausted_route_spelling_does_not_attach_a_label_to_the_capacity_diagnostic() {
    use crate::compiler_frontend::symbols::path_interner::ForcedExhaustionGuard;

    let _gate = ForcedExhaustionGuard::new();
    let primary = StablePackageIdentity::project_local("route-capacity-primary");
    let related = StablePackageIdentity::project_local("route-capacity-related");
    let failure = prepared_route_collision_failure(
        RouteCollision {
            route_key: "forms/x".to_owned(),
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            related_span: Some(SourceSpan::new(
                SourceId::COMPILATION_ROOT,
                LocalSpan::source_start(),
            )),
            related_package: None,
            registered_package_prefix: None,
        },
        Some(&primary),
        Some(&related),
        false,
    );
    assert!(
        matches!(failure, PreparedFailure::Diagnosed(_)),
        "path-table exhaustion must stay a capacity diagnostic, not a panic or dropped collision"
    );
}

#[test]
fn package_local_route_collision_with_an_unavailable_site_fails_closed() {
    let (_temporary_directory, index, package_indexes, namespace, source_files) =
        route_claim_fixture(true);
    let published = SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start());
    let result = validate_package_route_claims(
        std::iter::once(&namespace),
        "forms",
        &package_indexes,
        std::iter::once(("x", published)),
        ProjectRouteClaimSite::PackageLocal {
            source_tree_index: &index,
            source_files: &source_files,
        },
        None,
    );
    let failure = result.expect_err("a detected collision must never be skipped");
    assert_unavailable_collision_site_failure(failure, "forms/x");
}

#[test]
fn project_local_route_collision_with_an_unavailable_site_fails_closed() {
    let (_temporary_directory, index, package_indexes, namespace, source_files) =
        route_claim_fixture(true);
    let published = SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start());
    let result = validate_package_route_claims(
        std::iter::once(&namespace),
        "forms",
        &package_indexes,
        std::iter::once(("x", published)),
        ProjectRouteClaimSite::ProjectLocal {
            source_tree_index: &index,
            source_files: &source_files,
        },
        None,
    );
    let failure = result.expect_err("a detected collision must never be skipped");
    assert_unavailable_collision_site_failure(failure, "forms/x");
}

#[test]
fn route_planning_with_an_unavailable_competing_site_fails_closed() {
    let (_temporary_directory, index, package_indexes, namespace, source_files) =
        route_claim_fixture(true);
    let planned = [planned_route("forms/x", 0, ModuleRootRole::Normal)];
    let Err(failure) = first_route_collision(
        &planned,
        &BTreeMap::new(),
        &namespace.entries,
        &[],
        &BTreeSet::new(),
        Some(RouteCollisionSite {
            source_tree_index: &index,
            source_files: &source_files,
            package_root_facades: None,
            package_public_routes: None,
        }),
        None,
    ) else {
        panic!("a detected collision with an unavailable site must fail closed");
    };
    assert_unavailable_collision_site_failure(failure, "forms/x");
    // The package index only exists to keep the fixture's identity table realistic.
    assert!(package_indexes.get("forms").is_some());
}

#[test]
fn package_local_route_collision_keeps_both_boundary_local_sites() {
    let (_temporary_directory, index, package_indexes, namespace, source_files) =
        route_claim_fixture(false);
    let published = SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start());
    let result = validate_package_route_claims(
        std::iter::once(&namespace),
        "forms",
        &package_indexes,
        std::iter::once(("x", published)),
        ProjectRouteClaimSite::PackageLocal {
            source_tree_index: &index,
            source_files: &source_files,
        },
        None,
    );
    let failure = result.expect_err("the package route collides with its local provider");
    assert!(
        matches!(failure.failure, PreparedFailure::Diagnosed(_)),
        "both sites resolving must stay a user diagnostic"
    );
    assert!(
        failure.package_donors.is_none(),
        "a package-local collision resolves both sites in its own database"
    );
}

#[test]
fn project_local_route_collision_requests_the_package_report_domain() {
    let (_temporary_directory, index, package_indexes, namespace, source_files) =
        route_claim_fixture(false);
    let published = SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start());
    let package_identity = package_indexes
        .get("forms")
        .expect("the fixture registered package `forms`")
        .stable_package_identity()
        .clone();
    let result = validate_package_route_claims(
        std::iter::once(&namespace),
        "forms",
        &package_indexes,
        std::iter::once(("x", published)),
        ProjectRouteClaimSite::ProjectLocal {
            source_tree_index: &index,
            source_files: &source_files,
        },
        None,
    );
    let failure = result.expect_err("the local provider and package route collide");
    assert!(
        matches!(failure.failure, PreparedFailure::Diagnosed(_)),
        "both sites resolving must stay a user diagnostic"
    );
    let donors = failure
        .package_donors
        .expect("the package operand needs its own report domain");
    assert!(donors.primary.is_none());
    let donor = donors
        .related
        .expect("the package operand is the related site");
    assert_eq!(donor.dependency_prefix, "forms");
    assert_eq!(donor.identity, package_identity);
}

#[test]
fn exact_package_aliases_scope_root_routes_and_failure_to_their_declaring_boundary() {
    let (temporary_directory, project_index, mut indexes, _, _) = route_claim_fixture(false);
    let mut selected = SelectedSourcePackages::default();
    let declaration_span = SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start());
    let binding = |boundary_key: &str| PackageRootBinding {
        boundary_key: boundary_key.to_owned(),
        span: declaration_span,
        declaration_index: 0,
    };
    let renderer_key = "#renderer::2027.2-debug";
    let widgets_key = "#widgets::2027.2";
    selected
        .project_bindings
        .insert("kit".to_owned(), binding(widgets_key));
    for (name, build, direct_bindings) in [
        ("renderer", "2027.2-debug", BTreeMap::new()),
        (
            "widgets",
            "2027.2",
            BTreeMap::from([("paint".to_owned(), binding(renderer_key))]),
        ),
    ] {
        let root = temporary_directory.path().join(name);
        std::fs::create_dir(&root).expect("create selected package boundary");
        let root = root
            .canonicalize()
            .expect("canonical selected package boundary");
        std::fs::write(root.join("@package.moth"), "$export\nvalue #= 1\n")
            .expect("write the external facade");
        let identity = StablePackageIdentity::external_package(
            name.to_owned(),
            ExactPackageBuild::parse(build).expect("valid exact build"),
        );
        selected.packages.insert(
            identity.source_package_key().into_owned(),
            SelectedSourcePackage {
                identity,
                config: Config::new(root.clone()),
                root,
                sources: SourceDatabaseBuilder::new(SourceDatabase::empty()),
                bindings: direct_bindings,
            },
        );
    }
    let mut strings = StringTable::new();
    indexes
        .attach_selected_packages(
            selected,
            &SourceFileKindRegistry::default(),
            &ExternalImportProviderRegistry::default(),
            &mut strings,
        )
        .expect("index the selected package boundaries");
    let mut namespaces = ModuleNamespaceSet::build(
        &project_index,
        &ProjectModuleGraph::from_source_tree_index(&project_index),
        indexes,
        &ExternalPackageRegistry::default(),
        &FacadeRouteIndex::default(),
        &mut strings,
    )
    .expect("build consumer namespaces");
    let renderer_index = namespaces
        .source_package_boundary(renderer_key)
        .expect("indexed selected renderer");
    let renderer_root_module = renderer_index
        .module_identities()
        .module_id_for_directory(renderer_index.entry_root())
        .expect("the package facade roots one module");
    let sources = SourceDatabase::from_ordered_registration_index(
        &renderer_index.source_registration_index(),
        renderer_index.entry_root(),
        None,
        &mut strings,
    )
    .expect("register the renderer's sources");
    let routes = FacadeRouteIndex::from_claims([(
        renderer_root_module,
        ModuleRootRole::Support,
        PublicExportRoute::from_canonical_spelling("forms/detail".to_owned()),
    )]);
    namespaces
        .attach_package_facade_routes(
            renderer_key,
            &routes,
            &sources,
            &mut SelectedSourceTextMap::default(),
        )
        .expect("publish the renderer's root routes");

    let resolve = |namespaces: &ModuleNamespaceSet, consumer: Option<&str>, key: &str| {
        let mut strings = StringTable::new();
        let mut paths = PathInternerFork::empty();
        let path = key.split('/').fold(PathId::ROOT, |parent, component| {
            paths
                .try_intern_child(parent, strings.intern(component))
                .expect("test path fits")
        });
        let provider = RetainedDependencyPath {
            path,
            span: declaration_span,
            path_syntax: PathSyntaxId::NONE,
            target: DependencyTargetKind::Source,
            provider_target: None,
            local_source_id: None,
            dependency_shell_id: DependencyShellId::new(SourceId::COMPILATION_ROOT, 0),
        };
        let declaring_file;
        let context = if let Some(consumer) = consumer {
            let index = namespaces
                .source_package_boundary(consumer)
                .expect("selected consumer");
            declaring_file = index.entry_root().join("@package.moth");
            DirectoryDependencyResolution::package(namespaces, consumer, index, &paths)
        } else {
            declaring_file = project_index.entry_root().join("@mod.moth");
            DirectoryDependencyResolution::project(namespaces, &project_index, &paths)
        };
        context.resolve_dependency(&provider, &declaring_file, &mut strings)
    };
    for (consumer, import, expected_key, expected_route) in [
        (None, "kit", widgets_key, ""),
        (Some(widgets_key), "paint", renderer_key, ""),
        (
            Some(widgets_key),
            "paint/forms/detail",
            renderer_key,
            "forms/detail",
        ),
        (Some(widgets_key), "forms", "forms", ""),
    ] {
        let Ok(ResolvedDependency::SourcePackageSurface {
            dependency_prefix,
            route,
            ..
        }) = resolve(&namespaces, consumer, import)
        else {
            panic!("expected a visible package surface at @{import}");
        };
        assert_eq!(dependency_prefix, expected_key);
        assert_eq!(route.as_str(), expected_route);
    }
    for (consumer, import, code) in [
        (None, "paint/forms/detail", "MOTH-IMPORT-0005"),
        (Some(widgets_key), "kit", "MOTH-IMPORT-0005"),
        (Some(widgets_key), "renderer", "MOTH-IMPORT-0005"),
        (Some(widgets_key), renderer_key, "MOTH-IMPORT-0005"),
        (Some(widgets_key), "Paint/forms/detail", "MOTH-IMPORT-0005"),
        (
            Some(widgets_key),
            "paint/forms/internal",
            "MOTH-IMPORT-0015",
        ),
    ] {
        assert_eq!(
            resolve(&namespaces, consumer, import)
                .expect_err("import must not resolve")
                .code(),
            code,
            "@{import} in {consumer:?}"
        );
    }
    namespaces.mark_source_package_unavailable(renderer_key);
    assert!(matches!(
        resolve(&namespaces, Some(widgets_key), "paint/forms/internal"),
        Ok(ResolvedDependency::UnavailableSourcePackage)
    ));
    for import in [
        "paint/forms/internal",
        "renderer::2027.2-debug/forms/internal",
    ] {
        assert_eq!(
            resolve(&namespaces, None, import)
                .expect_err("a private transitive failure must not change the app lookup")
                .code(),
            "MOTH-IMPORT-0005",
            "@{import}"
        );
    }
}

#[test]
fn exact_package_root_collisions_keep_the_declaring_config_site() {
    let (_temporary_directory, index, shared_packages, namespace, _) = route_claim_fixture(false);
    let config_path = index.entry_root().join("@config.moth");
    let mut sources = SourceDatabase::empty();
    let mut strings = StringTable::new();
    let source = sources
        .insert(
            config_path.clone(),
            SourceKind::Compiler(SourceFileKind::Moth),
            &config_path,
            None,
            &mut strings,
        )
        .expect("register the consumer's config");
    sources
        .append_ordered_registration_index(
            &index.source_registration_index(),
            index.entry_root(),
            None,
            &mut strings,
        )
        .expect("append the consumer's local inventory");
    let declaration_span = SourceSpan::new(source, LocalSpan::source_start());
    let local_source = sources
        .get_by_canonical_path(&index.entry_root().join("forms/x.moth"))
        .expect("the local provider was registered")
        .id;
    let bindings = BTreeMap::from([(
        "Forms".to_owned(),
        PackageRootBinding {
            boundary_key: "#renderer::2027.2".to_owned(),
            span: declaration_span,
            declaration_index: 0,
        },
    )]);
    let no_source_packages = SourcePackageBoundaryIndexes::default();
    let no_binding_packages = BTreeSet::new();
    let sdk_binding_packages = BTreeSet::from(["forms/runtime".to_owned()]);
    for (namespaces, shared_packages, binding_packages, has_local_label) in [
        (
            std::slice::from_ref(&namespace),
            &no_source_packages,
            &no_binding_packages,
            true,
        ),
        (&[], &shared_packages, &no_binding_packages, false),
        (&[], &no_source_packages, &sdk_binding_packages, false),
    ] {
        let failure = validate_package_root_bindings(
            namespaces,
            Some(&bindings),
            shared_packages,
            binding_packages,
            Some(RouteCollisionSite {
                source_tree_index: &index,
                source_files: &sources,
                package_root_facades: None,
                package_public_routes: None,
            }),
            None,
        )
        .expect_err("case-insensitive root overlap must fail before any import");
        let PreparedFailure::Diagnosed(batch) = failure.into_single_domain_prepared() else {
            panic!("the collision must stay in the consumer's own source domain");
        };
        let mut accumulator = BoundaryAccumulator::new();
        accumulator.append_prepared(batch, None);
        let reports = accumulator
            .finish(InstallMode::Unfrozen)
            .expect("freeze the binding collision report");
        let (_, diagnostic) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .expect("expected an ambiguity diagnostic");
        assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0006");
        assert!(matches!(
            diagnostic.primary_site(),
            SiteRef::Local(span) if span == declaration_span
        ));
        let related = diagnostic.durable_labels().next();
        if has_local_label {
            assert!(matches!(
                related.map(|label| label.site),
                Some(SiteRef::Local(span)) if span.source() == local_source
            ));
        } else {
            assert!(related.is_none());
        }
    }
}
