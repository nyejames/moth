use super::create_project_modules_tests::diagnosed_reports;
use super::*;
use crate::build_system::build::build_project;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_messages::compiler_bug::CompilerBugReport;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::CircularDependencyView;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::{CompilerStage, DiagnosticDiscoveryStops};
use crate::compiler_frontend::semantic_identity::{ExactPackageBuild, StablePackageIdentity};
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;

fn assert_compiler_bug(payload: Box<dyn std::any::Any + Send>, expected_message: &str) {
    let report = payload
        .downcast::<CompilerBugReport>()
        .unwrap_or_else(|_| panic!("expected a CompilerBugReport payload"));
    assert_eq!(report.stage, CompilerStage::ProjectBuildAssembly);
    assert_eq!(report.message.as_ref(), expected_message);
}
#[test]
fn package_ordering_invariant_failures_raise_compiler_bugs() {
    let package_prefixes = vec!["a".to_owned()];
    let dependency_entries = Vec::new();
    let payload = std::panic::catch_unwind(|| {
        super::compilation::order_packages_by_dependency(&package_prefixes, &dependency_entries)
    })
    .expect_err("dependency entry count mismatch must raise a compiler bug");
    assert_compiler_bug(
        payload,
        "package dependency schedule received 1 packages but 0 dependency entries",
    );

    let package_prefixes = vec!["a".to_owned(), "a".to_owned()];
    let dependency_entries = vec![Vec::new(), Vec::new()];
    let payload = std::panic::catch_unwind(|| {
        super::compilation::order_packages_by_dependency(&package_prefixes, &dependency_entries)
    })
    .expect_err("duplicate package inventory rows must raise a compiler bug");
    assert_compiler_bug(
        payload,
        "source package @a appears more than once in the package inventory",
    );

    let package_prefixes = vec!["a".to_owned()];
    let dependency_entries = dependency_prefixes(&[&["missing"]]);
    let payload = std::panic::catch_unwind(|| {
        super::compilation::order_packages_by_dependency(&package_prefixes, &dependency_entries)
    })
    .expect_err("an unindexed package dependency must raise a compiler bug");
    assert_compiler_bug(
        payload,
        "Source package @a depends on unindexed source package @missing",
    );
}
// ---------------------------------------------------------------------------
// Package ordering and registry invariants
// ---------------------------------------------------------------------------

#[test]
fn package_ordering_is_deterministic_across_reversed_discovery_order() {
    let prefixes = vec!["a".to_owned(), "b".to_owned()];
    let dependencies = dependency_prefixes(&[&[], &["a"]]);
    let order = super::compilation::order_packages_by_dependency(&prefixes, &dependencies)
        .expect("acyclic package graph orders");
    assert_eq!(order, vec![0, 1]);
    let prefixes_in_order = order
        .iter()
        .map(|index| prefixes[*index].as_str())
        .collect::<Vec<_>>();
    assert_eq!(prefixes_in_order, vec!["a", "b"]);

    // The same graph presented in reversed discovery order must yield the same prefix sequence.
    let prefixes = vec!["b".to_owned(), "a".to_owned()];
    let dependencies = dependency_prefixes(&[&["a"], &[]]);
    let order = super::compilation::order_packages_by_dependency(&prefixes, &dependencies)
        .expect("acyclic package graph orders");
    assert_eq!(order, vec![1, 0]);
    let prefixes_in_order = order
        .iter()
        .map(|index| prefixes[*index].as_str())
        .collect::<Vec<_>>();
    assert_eq!(prefixes_in_order, vec!["a", "b"]);

    // Independent packages tie-break by prefix, so reversed discovery order still yields the
    // same prefix sequence.
    let prefixes = vec!["a".to_owned(), "b".to_owned()];
    let dependencies = dependency_prefixes(&[&[], &[]]);
    let order = super::compilation::order_packages_by_dependency(&prefixes, &dependencies)
        .expect("independent package graph orders");
    assert_eq!(order, vec![0, 1]);

    let prefixes = vec!["b".to_owned(), "a".to_owned()];
    let dependencies = dependency_prefixes(&[&[], &[]]);
    let order = super::compilation::order_packages_by_dependency(&prefixes, &dependencies)
        .expect("independent package graph orders");
    assert_eq!(order, vec![1, 0]);
}

#[test]
fn package_ordering_tie_breaks_by_discovery_prefix_order() {
    let prefixes = vec!["z".to_owned(), "a".to_owned(), "m".to_owned()];
    let dependencies = dependency_prefixes(&[&[], &[], &[]]);
    let order = super::compilation::order_packages_by_dependency(&prefixes, &dependencies)
        .expect("independent packages order");
    assert_eq!(order, vec![1, 2, 0], "ready packages leave in prefix order");
}

#[test]
fn package_ordering_orders_diamond_dependencies_once() {
    let prefixes = vec![
        "a".to_owned(),
        "b".to_owned(),
        "c".to_owned(),
        "d".to_owned(),
    ];
    let dependencies = dependency_prefixes(&[&[], &["a"], &["a"], &["b", "c"]]);
    let order = super::compilation::order_packages_by_dependency(&prefixes, &dependencies)
        .expect("diamond package graph orders");
    assert_eq!(order, vec![0, 1, 2, 3]);
}

#[test]
fn config_only_package_cycle_points_to_its_installed_declaration() {
    let directory = tempfile::tempdir().expect("create a project directory");
    let root = directory
        .path()
        .canonicalize()
        .expect("canonical project root");
    fs::write(
        root.join("@config.moth"),
        "@a_bystander::2027.2\n\n[in project_name:cycle_app]\n",
    )
    .expect("write app config");
    fs::write(root.join("@entry.moth"), "[:site]\n").expect("write a dependency-free entry");
    let installations = [
        ("a_bystander", "@cycle_a::2027.2 as blocked", "blocked"),
        (
            "cycle_a",
            "@cycle_b::2027.2 as step_forward",
            "step_forward",
        ),
        ("cycle_b", "@cycle_a::2027.2 as step_back", "step_back"),
    ];
    let installation_root = root.join("packages");
    for (name, declaration, _) in installations {
        let package = installation_root.join(name).join("2027.2");
        fs::create_dir_all(&package).expect("create installed package");
        fs::write(
            package.join("@config.moth"),
            format!("{declaration}\n\n[in project_name, \"{name}\"]\n[in version:2027.2]\n"),
        )
        .expect("write package config");
        fs::write(package.join("@package.moth"), "$export\nvalue #= 1\n")
            .expect("write a dependency-free package facade");
    }

    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let result = build_project(
        &HtmlProjectBuilder::new(),
        root.to_str().expect("UTF-8 project root"),
        &[],
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});
    let reports = diagnosed_reports(&result);
    assert_eq!(reports.counts().errors, 1);
    let (report, diagnostic) = reports.iter().next().expect("expected package cycle");
    let facts = diagnostic
        .family_view::<CircularDependencyView>()
        .expect("config-only cycle must use the circular dependency family");
    let context = DiagnosticRenderContext::for_report(report);
    let position = context
        .site_position(diagnostic.primary_site())
        .expect("cycle should resolve an authored dependency declaration");
    let (config_path, expected_line, alias) = installations[1..]
        .iter()
        .find_map(|(name, declaration, alias)| {
            let path = installation_root.join(name).join("2027.2/@config.moth");
            (position.host_path == Some(path.as_path())).then_some((path, *declaration, *alias))
        })
        .expect("primary site must belong to a cycle member's installed config");
    assert_eq!(position.line, expected_line);
    assert_eq!(context.render_path(facts.path), alias);
    let config = fs::read_to_string(config_path).expect("read the diagnosed config");
    assert_eq!(
        &config[position.byte_range.start as usize..position.byte_range.end as usize],
        alias,
        "the diagnostic must underline the authored alias on the cycle edge"
    );
}

#[test]
fn package_ordering_returns_a_cycle_edge_not_a_blocked_bystander() {
    let prefixes = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
    let dependencies = dependency_prefixes(&[&["b"], &["c"], &["b"]]);
    let edge = super::compilation::order_packages_by_dependency(&prefixes, &dependencies)
        .expect_err("the package dependency cycle must stall ordering");
    assert!(
        matches!((edge.consumer, edge.provider), (1, 2) | (2, 1)),
        "witness must belong to b <-> c, not the blocked bystander: {edge:?}"
    );
}

#[test]
fn completed_package_registry_rejects_duplicate_prefix() {
    let mut registry = CompletedSourcePackageRegistry::new();
    registry
        .publish(compiled_package("markdown"), &[])
        .expect("first package publishes");

    let error = registry
        .publish(compiled_package("markdown"), &[])
        .expect_err("one prefix must index exactly one completed package");
    assert!(error.message.contains("completed more than once"));
}

#[test]
fn completed_package_registry_distinguishes_exact_builds_of_one_package() {
    let renderer = |build| {
        compiled_package_with_identity(StablePackageIdentity::external_package(
            "renderer".to_owned(),
            ExactPackageBuild::parse(build).unwrap(),
        ))
    };
    let mut registry = CompletedSourcePackageRegistry::new();
    let shared = registry
        .publish(compiled_package("renderer::2027.2"), &[])
        .unwrap();
    let wrong_origin = StablePackageIdentity::source_package(
        crate::builder_surface::PackageOrigin::Dependency,
        "renderer::2027.2",
    );
    assert_eq!(registry.by_identity(&wrong_origin), None);
    let release = registry.publish(renderer("2027.2"), &[]).unwrap();
    let debug = registry.publish(renderer("2027.2-debug"), &[]).unwrap();
    let consumer = registry
        .publish(
            compiled_package("site"),
            &["#renderer::2027.2-debug".to_owned()],
        )
        .unwrap();

    assert_eq!(registry.by_prefix("renderer::2027.2"), Some(shared));
    assert_eq!(registry.by_prefix("#renderer::2027.2"), Some(release));
    assert_eq!(registry.by_prefix("#renderer::2027.2-debug"), Some(debug));
    assert_eq!(registry.by_prefix("renderer"), None);
    assert_eq!(
        registry.package(debug).unwrap().package_prefix(),
        "renderer"
    );
    assert_eq!(registry.provider_packages(consumer).unwrap(), &[debug]);
    assert!(
        registry
            .publish(renderer("2027.2.0-debug"), &[])
            .expect_err("the normalised request names the already published exact build")
            .message
            .contains("renderer::2027.2-debug completed more than once")
    );
}

#[test]
fn completed_package_registry_records_direct_dependency_edges_once() {
    let mut registry = CompletedSourcePackageRegistry::new();
    let a = registry
        .publish(compiled_package("a"), &[])
        .expect("provider package publishes");
    let b = registry
        .publish(compiled_package("b"), &["a".to_owned()])
        .expect("consumer package publishes");

    registry
        .validate_dependency_edges()
        .expect("dependency-first publication order is valid");
    assert_eq!(
        registry.provider_packages(b).expect("b has provider edges"),
        &[a]
    );
    assert_eq!(
        registry.consumer_packages(a).expect("a has consumer edges"),
        &[b]
    );
    assert_eq!(registry.by_prefix("a"), Some(a));
    assert_eq!(registry.by_prefix("b"), Some(b));
    assert_eq!(registry.by_prefix("missing"), None);
}

#[test]
fn completed_package_registry_rejects_duplicate_dependency_input_without_mutation() {
    let mut registry = CompletedSourcePackageRegistry::new();
    let provider = registry
        .publish(compiled_package("provider"), &[])
        .expect("provider package publishes");

    let error = registry
        .publish(
            compiled_package("consumer"),
            &["provider".to_owned(), "provider".to_owned()],
        )
        .expect_err("duplicate provider input must be rejected before publication");

    assert!(error.message.contains("more than once"));
    assert_eq!(registry.len(), 1);
    assert_eq!(registry.by_prefix("consumer"), None);
    assert!(
        registry
            .consumer_packages(provider)
            .expect("provider has a consumer lane")
            .is_empty()
    );
}

#[test]
fn completed_package_registry_rejects_self_dependency_before_publication() {
    let mut registry = CompletedSourcePackageRegistry::new();
    let error = registry
        .publish(compiled_package("a"), &["a".to_owned()])
        .expect_err("a package must never depend on its own not-yet-published prefix");
    assert!(error.message.contains("unindexed source package @a"));
}

#[test]
fn module_package_dependency_index_walks_only_direct_dependencies() {
    let mut registry = CompletedSourcePackageRegistry::new();
    let a = registry
        .publish(compiled_package("a"), &[])
        .expect("provider package publishes");
    let b = registry
        .publish(compiled_package("b"), &["a".to_owned()])
        .expect("consumer package publishes");

    let consumer_module_id = ModuleId::from_index(5);
    let shell = DependencyShellId::new(SourceId::from_index(0), 0);
    let dependencies = vec![ResolvedSourcePackageDependency {
        consumer_module_id,
        dependency_prefix: "b".to_owned(),
        dependency_shell_id: shell,
        route: crate::compiler_frontend::semantic_identity::PublicExportRoute::ROOT,
    }];

    let index = super::compilation::build_module_package_dependency_index(
        &dependencies,
        &[],
        &registry,
        &Default::default(),
    )
    .expect("an authored dependency over a completed package must index");
    assert_eq!(
        index.len(),
        1,
        "readiness must only visit direct package dependencies"
    );
    assert_eq!(
        index.get(&consumer_module_id),
        Some(&vec![b]),
        "the module depends on package b, not on transitive provider a"
    );
    assert!(a != b);
    assert!(
        !index.contains_key(&ModuleId::from_index(6)),
        "modules without package dependencies must not appear in the readiness index"
    );
}

#[test]
fn template_bearing_packages_order_after_both_prelude_packages() {
    let package_prefixes = vec![
        "docs".to_owned(),
        "core/html".to_owned(),
        "core/css".to_owned(),
        "core/bytes".to_owned(),
    ];
    let mut dependencies = vec![Vec::new(); package_prefixes.len()];
    super::compilation::add_template_prelude_ordering_dependencies(
        &package_prefixes,
        &[true, false, false, false],
        &mut dependencies,
    );
    assert_eq!(
        dependencies[0],
        vec!["core/html".to_owned(), "core/css".to_owned()],
        "a template-bearing package must wait for both fixed prelude providers"
    );
    assert!(
        dependencies[1].is_empty(),
        "the @core/html package must not depend on itself"
    );
    assert!(
        dependencies[2].is_empty(),
        "the fixed prelude packages must not depend on each other"
    );

    let order = super::compilation::order_packages_by_dependency(&package_prefixes, &dependencies)
        .expect("the template edges order both prelude packages before their consumer");
    assert_eq!(package_prefixes[order[0]], "core/bytes");
    assert_eq!(package_prefixes[order[1]], "core/css");
    assert_eq!(package_prefixes[order[2]], "core/html");
    assert_eq!(package_prefixes[order[3]], "docs");

    // A `.mtf` authored inside a prelude package adds no self or sibling prelude edge. The
    // compiler-owned prelude set has no ordering relation of its own.
    let mut dependencies = vec![Vec::new(); package_prefixes.len()];
    super::compilation::add_template_prelude_ordering_dependencies(
        &package_prefixes,
        &[false, true, true, false],
        &mut dependencies,
    );
    assert!(
        dependencies.iter().all(Vec::is_empty),
        "prelude packages must stay free of self and each-other edges: {dependencies:?}"
    );
}

#[test]
fn template_prelude_readiness_blocks_a_consumer_of_the_diagnosed_provider() {
    // A `.mtf` consumer's implicit prelude providers go through the same readiness rule as its
    // authored package dependencies: a failed provider blocks the consumer so the provider's
    // diagnostic stays primary, instead of the consumer failing while resolving the facade.
    let mut registry = CompletedSourcePackageRegistry::new();
    let html = registry
        .publish(compiled_package("html"), &[])
        .expect("the html provider should publish");
    let styles = registry
        .publish(diagnosed_package("styles"), &[])
        .expect("a diagnosed styles provider should publish");
    let consumer = ModuleId::from_index(3);

    assert_eq!(
        super::compilation::classify_blocked_package_provider(&registry, consumer, [html])
            .expect("a successful provider must classify without a blocker"),
        None,
        "a successful prelude provider must keep the consumer ready"
    );

    let styles_identity = registry
        .package(styles)
        .expect("the styles package should be indexed")
        .package_identity
        .clone();
    assert_eq!(
        super::compilation::classify_blocked_package_provider(&registry, consumer, [html, styles])
            .expect("a diagnosed provider must block, not raise an infrastructure failure"),
        Some(super::compiled_boundary::BlockedProvider::SourcePackage(
            styles_identity
        ))
    );
}
