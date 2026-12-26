use super::create_project_modules_tests::{diagnosed_reports, successful_compilation_value};
use super::project_structure_diagnostics::{
    entry_root_package_prefix_collision_error, invalid_module_root_file_name_error,
    reserved_package_namespace_root_claim_error,
};
use super::*;
use crate::build_system::build::build_project;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;

use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports::{
    ExplicitMothExtensionView, ExplicitSourceExtensionView, MissingImportTargetView,
    UnsupportedExternalExtensionView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    InvalidConfigCode, InvalidConfigView, InvalidDependencyClauseView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::{DiagnosticSeverity, PreparedFailure};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::semantic_identity::{ModuleRootRole, PublicExportRoute};

fn prepared_failure_reports(
    failure: PreparedFailure,
) -> crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet {
    let PreparedFailure::Diagnosed(batch) = failure else {
        panic!("expected diagnosed reports, got {failure:?}");
    };
    assert!(
        batch.has_errors(),
        "expected a user-facing error diagnostic"
    );
    let mut accumulator = BoundaryAccumulator::new();
    accumulator.append_prepared(batch, None);
    accumulator
        .finish(InstallMode::Unfrozen)
        .expect("diagnosed reports should freeze")
}

fn assert_config_failure(failure: PreparedFailure, expected_reason: InvalidConfigCode) {
    let reports = prepared_failure_reports(failure);
    assert!(
        reports
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, diagnostic)| {
                diagnostic.descriptor().code == "MOTH-CONFIG-0001"
                    && diagnostic
                        .family_view::<InvalidConfigView>()
                        .is_some_and(|facts| facts.reason == expected_reason)
            }),
        "expected the typed config failure {expected_reason:?}",
    );
}

fn assert_reserved_project_dependency_failure(failure: PreparedFailure) {
    let reports = prepared_failure_reports(failure);
    assert!(
        reports
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, diagnostic)| {
                diagnostic
                    .family_view::<InvalidDependencyClauseView>()
                    .is_some_and(|facts| {
                        facts.clause_kind == DependencyClauseKind::Namespace
                            && facts.reason
                                == InvalidDependencyClauseReason::ProjectGlobalsPathReserved
                    })
            }),
        "expected the typed reserved project dependency failure",
    );
}

/// Assert one structure failure carries the exact typed reason and literal string facts.
///
/// Expected facts stay literal instead of being derived through the formatter under test: a raw
/// `Path::display()` producer would still match on Windows but exposes `\` on Unix.
fn assert_literal_config_facts(
    failure: PreparedFailure,
    expected_reason: InvalidConfigCode,
    expected_reason_key: &str,
    expected_facts: &[&str],
) {
    let reports = prepared_failure_reports(failure);
    let (report, diagnostic) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("structure failure should retain one diagnostic");
    assert_eq!(diagnostic.descriptor().code, "MOTH-CONFIG-0001");
    assert_eq!(diagnostic.reason_key(), Some(expected_reason_key));

    let facts = diagnostic
        .family_view::<InvalidConfigView>()
        .expect("structure failure should retain typed config facts");
    assert_eq!(facts.reason, expected_reason);

    let strings = report.context().strings();
    let resolved_facts: Vec<&str> = diagnostic
        .string_ids()
        .iter()
        .map(|id| strings.resolve(*id))
        .collect();
    assert_eq!(resolved_facts.as_slice(), expected_facts);
}

// ── Project-structure collision tests ─────────────────────────────────────────

/// Build the project resolver after `claim` adds one reserved-name candidate and require the typed
/// `@project` reservation failure. Each call gets a fresh project, so case variants never meet on
/// case-insensitive filesystems.
fn assert_claims_reserved_project_name(claim: impl FnOnce(&Path), reason: &str) {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    fs::write(root.join("@entry.moth"), "x ~= 1\n").expect("should write entry");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");
    claim(&root);

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let mut string_table = StringTable::new();
    let failure = super::build_project_path_resolver(
        &config,
        &crate::builder_surface::SourcePackageRegistry::default(),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        &mut string_table,
    )
    .expect_err(reason);

    assert_config_failure(failure, InvalidConfigCode::ProjectGlobalsNameReserved);
}

#[test]
fn rejects_reserved_project_globals_module_folder_at_entry_root() {
    for folder in ["project", "Project"] {
        assert_claims_reserved_project_name(
            |root| {
                fs::create_dir(root.join(folder)).expect("should create project module folder");
            },
            "entry-root project folder must not claim @project",
        );
    }
}

#[test]
fn rejects_reserved_project_globals_source_file_at_entry_root() {
    for file in ["project.moth", "Project.moth", "PROJECT.moth"] {
        assert_claims_reserved_project_name(
            |root| {
                fs::write(root.join(file), "x ~= 1\n").expect("should write reserved source file");
            },
            "entry-root project source file must not claim @project",
        );
    }
}

#[test]
fn rejects_nested_reserved_project_globals_dependency() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    fs::create_dir_all(root.join("src")).expect("should create src");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let resolver = configured_resolver(&config);
    for (source, expected_kind) in [
        (
            "@project/details\nx ~= 1\n",
            DependencyClauseKind::Namespace,
        ),
        (
            "@project/details value\nx ~= 1\n",
            DependencyClauseKind::DirectSelection,
        ),
        (
            "@project/details as project_details\nx ~= 1\n",
            DependencyClauseKind::NamespaceAlias,
        ),
    ] {
        fs::write(root.join("src/@entry.moth"), source).expect("should write entry");
        let failure = discover_modules_for_test(&config, &resolver, &style_directives);
        let diagnostic = first_error_diagnostic(&failure);
        let facts = diagnostic
            .family_view::<InvalidDependencyClauseView>()
            .expect("reserved project dependency should retain typed clause facts");
        assert_eq!(facts.clause_kind, expected_kind);
        assert_eq!(
            facts.reason,
            InvalidDependencyClauseReason::ProjectGlobalsPathReserved,
            "unexpected reserved project dependency reason"
        );
    }
}

#[test]
fn source_package_rejects_exact_reserved_project_globals_dependency() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    let src = root.join("src");
    let package_root = root.join("packages/builder/helper");
    fs::create_dir_all(&src).expect("should create src");
    fs::create_dir_all(&package_root).expect("should create helper package");
    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");
    fs::write(src.join("@entry.moth"), "[:entry]\n").expect("should write project entry");
    fs::write(package_root.join("@package.moth"), "value #= 1\n")
        .expect("should write helper package root");

    let mut source_packages = crate::builder_surface::SourcePackageRegistry::default();
    source_packages
        .register_filesystem_root("builder/helper", package_root, PackageOrigin::Builder)
        .expect("test source root should register");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");
    let resolver = configured_resolver(&config);
    let declaring_source = fs::canonicalize(root.join("packages/builder/helper/@package.moth"))
        .expect("package source should canonicalize");

    with_namespace_resolution(
        &config,
        &source_packages,
        Some("builder/helper"),
        |namespace_set,
         _source_tree_index,
         package_prefix,
         string_table,
         provider_paths,
         path_fork| {
            let package_source_tree_index = namespace_set
                .source_package_boundaries()
                .find(|(prefix, _)| *prefix == package_prefix.expect("package boundary prefix"))
                .map(|(_, index)| index)
                .expect("requested source package boundary should be indexed");
            // The resolution's fork is rebound to the caller-owned discovery fork inside
            // `handle_provider_capable_dependency`, so a throwaway interner is sufficient here.
            let throwaway_fork = PathInternerFork::empty();
            let resolution = DirectoryDependencyResolution::package(
                namespace_set,
                package_prefix.expect("package boundary prefix"),
                package_source_tree_index,
                &throwaway_fork,
            );
            let provider = provider_root(&["project"], provider_paths);
            let mut external_packages = ExternalPackageRegistry::new();
            let providers = ExternalImportProviderRegistry::empty();
            let mut cache =
                crate::builder_surface::external_import_providers::cache::ExternalImportProviderCache::new();
            let mut resolution_table =
                crate::builder_surface::external_import_providers::resolution_table::ExternalImportResolutionTable::new();
            let mut external_imports = super::source_discovery::ExternalImportDiscoveryState {
                external_packages: &mut external_packages,
                providers: &providers,
                cache: &mut cache,
                resolution_table: &mut resolution_table,
            };

            let mut provider_sources = super::source_discovery::ProviderOwnedSourceStaging::new();
            let Err(error) = super::source_discovery::resolve_structural_provider_reference(
                &provider,
                DependencyClauseKind::Namespace,
                &declaring_source,
                &resolver,
                path_fork,
                &mut provider_sources,
                &mut external_imports,
                resolution,
                string_table,
            ) else {
                panic!("source-package @project dependency must be rejected");
            };
            let failure = error.into_failure(
                string_table,
                std::sync::Arc::new(path_fork.snapshot_table()),
            );
            assert_reserved_project_dependency_failure(failure);
        },
    );
}

#[test]
fn rejects_moth_file_and_folder_collision_in_same_directory() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    fs::create_dir_all(root.join("src/UI")).expect("should create src/UI");
    fs::write(root.join("src/UI/@entry.moth"), "x ~= 1\n").expect("should write entry");
    fs::write(root.join("src/ui.moth"), "y ~= 2\n").expect("should write colliding file");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let mut string_table = StringTable::new();
    let result = super::build_project_path_resolver(
        &config,
        &crate::builder_surface::SourcePackageRegistry::default(),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        &mut string_table,
    );

    assert!(
        result.is_err(),
        "ui.moth + UI/ collision should be rejected"
    );
    let failure = result.expect_err("checked above");
    assert_config_failure(failure, InvalidConfigCode::SourceFileFolderCollision);
}

#[test]
fn allows_same_stem_in_different_directories() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    fs::create_dir_all(root.join("src/components")).expect("should create src/components");
    fs::create_dir_all(root.join("src/pages")).expect("should create src/pages");
    fs::write(root.join("src/components/card.moth"), "x ~= 1\n").expect("should write card");
    fs::write(root.join("src/pages/card.moth"), "y ~= 2\n").expect("should write another card");
    fs::write(root.join("src/@entry.moth"), "z ~= 3\n").expect("should write entry");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let mut string_table = StringTable::new();
    super::build_project_path_resolver(
        &config,
        &crate::builder_surface::SourcePackageRegistry::default(),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        &mut string_table,
    )
    .expect("same stem in different directories should be allowed");
}

#[test]
fn rejects_collision_with_empty_folder() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    fs::create_dir_all(root.join("src/helper")).expect("should create src/helper");
    fs::write(root.join("src/helper.moth"), "x ~= 1\n").expect("should write colliding file");
    fs::write(root.join("src/@entry.moth"), "y ~= 2\n").expect("should write entry");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let mut string_table = StringTable::new();
    let result = super::build_project_path_resolver(
        &config,
        &crate::builder_surface::SourcePackageRegistry::default(),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        &mut string_table,
    );

    assert!(
        result.is_err(),
        "collision with an empty folder should be rejected"
    );
    let failure = result.expect_err("checked above");
    assert_config_failure(failure, InvalidConfigCode::SourceFileFolderCollision);
}

#[test]
fn js_file_with_same_stem_as_folder_does_not_trigger_collision() {
    let _temp = tempfile::tempdir().expect("should create temp dir");
    let root = _temp.path().to_path_buf();
    fs::create_dir_all(root.join("src/helper")).expect("should create src/helper");
    fs::write(root.join("src/helper.js"), "// js\n").expect("should write js file");
    fs::write(root.join("src/@entry.moth"), "x ~= 1\n").expect("should write entry");
    fs::write(root.join("@config.moth"), "[in project_name:docs]\n").expect("should write config");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let mut string_table = StringTable::new();
    super::build_project_path_resolver(
        &config,
        &crate::builder_surface::SourcePackageRegistry::default(),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        &mut string_table,
    )
    .expect(".js file with same stem as folder should not trigger collision");
}

#[test]
fn unsupported_js_import_without_provider_reports_moth_import_0021() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create src dir");

    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    // Entry file imports a .js file explicitly.
    fs::write(
        src.join("@entry.moth"),
        "-- é🦋\n@drawing.js as drawing\n[:ok]\n",
    )
    .expect("should write entry");

    fs::write(src.join("drawing.js"), "export function draw() {}\n").expect("should write js file");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");
    let resolver = configured_resolver(&config);

    let failure = discover_modules_for_test(&config, &resolver, &style_directives);

    let diagnostic = first_error_diagnostic(&failure);
    assert_eq!(
        diagnostic.descriptor().code,
        "MOTH-IMPORT-0021",
        "expected unsupported external extension diagnostic, got {}",
        diagnostic.descriptor().code
    );
    let facts = diagnostic
        .family_view::<UnsupportedExternalExtensionView>()
        .expect("unsupported external extension should retain typed path facts");
    let (report, _) = diagnosed_reports(&failure)
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("unsupported external extension should retain its error report");
    let context = DiagnosticRenderContext::for_report(report);
    assert_eq!(
        context.render_path(facts.path),
        "drawing.js",
        "unexpected path in diagnostic"
    );
    assert_eq!(
        context.string_table.resolve(facts.extension),
        "js",
        "unexpected extension in diagnostic"
    );
    assert_primary_span_text(&failure, &src.join("@entry.moth"), "@drawing.js");

    let mut source_string_table = StringTable::new();
    let project_root = fs::canonicalize(&config.entry_dir).expect("project root should resolve");
    let entry_root = project_root.clone();
    let empty_providers = ExternalImportProviderRegistry::empty();
    let source_tree_index = super::source_tree_index::SourceTreeIndex::discover(
        entry_root,
        super::source_tree_index::SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &config,
        &crate::builder_surface::SourcePackageRegistry::default(),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        &empty_providers,
        &mut source_string_table,
    )
    .expect("source tree index should rebuild for span assertions");
    let mut source_files =
        source_database_for_test(&source_tree_index, &resolver, &mut source_string_table);
    let entry_path =
        fs::canonicalize(src.join("@entry.moth")).expect("entry source path should canonicalize");
    let mut selected_source_texts = super::source_loading::SelectedSourceTextMap::default();
    selected_source_texts
        .load(&entry_path)
        .expect("entry source snapshot should load");
    let mut path_fork = source_files.fork_path_interner();
    selected_source_texts
        .retain_into(&mut source_files, &mut path_fork)
        .expect("entry source snapshot should retain");
    let source_id = source_files
        .get_by_canonical_path(&entry_path)
        .expect("entry source should remain in the source database")
        .id;
    let span = match diagnostic.primary_site() {
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Local(span)
        | crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Foreign {
            span,
            ..
        } => span,
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Absent => {
            panic!("provider diagnostic should retain its authored path span")
        }
    };
    assert_eq!(span.source(), source_id);
    let range = span.byte_range(&source_files);
    let source_text = source_files
        .retained_text(source_id)
        .expect("entry source snapshot should remain available");
    let expected_start = source_text
        .find("@drawing.js")
        .expect("fixture should contain the provider path") as u32;
    assert_eq!(range.start(), expected_start);
    assert_eq!(
        range.end(),
        expected_start + "@drawing.js".len() as u32,
        "provider span should cover the full UTF-8 path token"
    );
}

#[test]
fn explicit_moth_extension_still_reports_moth_import_0020() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create src dir");

    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    fs::write(src.join("@entry.moth"), "@helper.moth\n[:ok]\n").expect("should write entry");

    fs::write(
        src.join("helper.moth"),
        "greet {  -> String:\n    return \"hi\"\n}\n",
    )
    .expect("should write helper");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");
    let resolver = configured_resolver(&config);

    let failure = discover_modules_for_test(&config, &resolver, &style_directives);

    let diagnostic = first_error_diagnostic(&failure);
    assert_eq!(
        diagnostic.descriptor().code,
        "MOTH-IMPORT-0020",
        "expected explicit .moth extension diagnostic, got {}",
        diagnostic.descriptor().code
    );
    diagnostic
        .family_view::<ExplicitMothExtensionView>()
        .expect("explicit .moth extension should retain typed path facts");
}

#[test]
fn direct_moth_template_extension_dependency_reports_moth_import_0024() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create src dir");

    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    fs::write(src.join("@entry.moth"), "@intro.mtf\n[:ok]\n").expect("should write entry");
    fs::write(src.join("intro.mtf"), "hello\n").expect("should write moth template file");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let resolver = configured_resolver(&config);

    let failure = discover_modules_for_test(&config, &resolver, &style_directives);

    let diagnostic = first_error_diagnostic(&failure);
    assert_eq!(
        diagnostic.descriptor().code,
        "MOTH-IMPORT-0024",
        "expected explicit source extension diagnostic, got {}",
        diagnostic.descriptor().code
    );
    diagnostic
        .family_view::<ExplicitSourceExtensionView>()
        .expect("explicit source extension should retain typed path facts");
}

#[test]
fn moth_template_files_are_reachable_without_dependency_scanning() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create src dir");

    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    fs::write(
        src.join("@entry.moth"),
        "title #= @intro.mtf::Content\n[:ok]\n",
    )
    .expect("should write entry");
    fs::write(src.join("intro.mtf"), "@missing\n").expect("should write moth template file");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let resolver = configured_resolver(&config);

    let modules = successful_compilation_value(discover_modules_for_test(
        &config,
        &resolver,
        &style_directives,
    ));
    let modules: Vec<_> = modules.waves().iter().flatten().collect();

    let input_paths: HashSet<_> = module_prepared_source_names(modules[0])
        .into_iter()
        .collect();
    assert!(input_paths.contains("@entry.moth"));
    assert!(input_paths.contains("intro.mtf"));
    assert!(modules[0].prepared.contains_moth_template);
}

#[test]
fn unreferenced_moth_template_file_under_entry_root_is_ignored() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create src dir");

    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    fs::write(src.join("@entry.moth"), "[:ok]\n").expect("should write entry");
    fs::write(src.join("intro.mtf"), "hello\n").expect("should write moth template file");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let resolver = configured_resolver(&config);

    let modules = successful_compilation_value(discover_modules_for_test(
        &config,
        &resolver,
        &style_directives,
    ));
    let modules: Vec<_> = modules.waves().iter().flatten().collect();

    assert_eq!(
        module_prepared_source_names(modules[0]),
        vec!["@entry.moth"]
    );
    assert!(!modules[0].prepared.contains_moth_template);
}

#[test]
fn extensionless_moth_dependency_and_virtual_package_dependency_still_work() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create src dir");

    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    // Normal extensionless dependencies still resolve as Moth source files, while virtual package
    // dependencies continue to stay out of Stage 0 filesystem traversal.
    fs::write(src.join("@entry.moth"), "@helper\n@core/io line\n[:ok]\n")
        .expect("should write entry");

    fs::write(
        src.join("helper.moth"),
        "greet {  -> String:\n    return \"hi\"\n}\n",
    )
    .expect("should write helper");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");
    let resolver = configured_resolver(&config);

    let modules = successful_compilation_value(discover_modules_for_test(
        &config,
        &resolver,
        &style_directives,
    ));
    let modules: Vec<_> = modules.waves().iter().flatten().collect();
    assert_eq!(modules.len(), 1);

    let discovered: HashSet<_> = module_prepared_source_names(modules[0])
        .into_iter()
        .collect();

    assert!(discovered.contains("@entry.moth"));
    assert!(discovered.contains("helper.moth"));
}

#[test]
fn indexed_module_inventory_includes_referenced_markdown_without_scanning_its_body() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create src dir");

    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    fs::write(
        src.join("@entry.moth"),
        "title #= @intro.md::Content\n[:ok]\n",
    )
    .expect("should write entry");
    fs::write(src.join("intro.md"), "@missing\n").expect("should write markdown file");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let resolver = configured_resolver(&config);

    let modules = successful_compilation_value(discover_modules_for_test(
        &config,
        &resolver,
        &style_directives,
    ));
    let modules: Vec<_> = modules.waves().iter().flatten().collect();

    let input_paths: HashSet<_> = module_prepared_source_names(modules[0])
        .into_iter()
        .collect();
    assert!(input_paths.contains("@entry.moth"));
    assert!(input_paths.contains("intro.md"));

    assert!(!modules[0].prepared.contains_moth_template);
}

#[test]
fn indexed_module_inventory_excludes_unrelated_module_root_from_markdown_owner() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(src.join("other")).expect("should create other module dir");

    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    fs::write(
        src.join("@entry.moth"),
        "title #= @intro.md::Content\n[:ok]\n",
    )
    .expect("should write entry");
    fs::write(src.join("intro.md"), "hello\n").expect("should write markdown file");
    fs::write(src.join("other/@mod.moth"), "$export\nx #= 1\n")
        .expect("should write other module root");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let resolver = configured_resolver(&config);

    let modules = successful_compilation_value(discover_modules_for_test(
        &config,
        &resolver,
        &style_directives,
    ));
    let modules: Vec<_> = modules.waves().iter().flatten().collect();

    let input_paths: HashSet<_> = module_prepared_source_names(modules[0])
        .into_iter()
        .collect();
    assert!(input_paths.contains("@entry.moth"));
    assert!(input_paths.contains("intro.md"));
    assert!(!input_paths.contains("other/@mod.moth"));

    assert!(!modules[0].prepared.contains_moth_template);
}

#[test]
fn indexed_module_inventory_ignores_unreferenced_markdown_file() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create src dir");

    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    fs::write(src.join("@entry.moth"), "[:ok]\n").expect("should write entry");
    fs::write(src.join("intro.md"), "hello\n").expect("should write markdown file");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let resolver = configured_resolver(&config);

    let modules = successful_compilation_value(discover_modules_for_test(
        &config,
        &resolver,
        &style_directives,
    ));
    let modules: Vec<_> = modules.waves().iter().flatten().collect();

    assert_eq!(
        module_prepared_source_names(modules[0]),
        vec!["@entry.moth"]
    );
    assert!(!modules[0].prepared.contains_moth_template);
}

#[test]
fn indexed_module_inventory_rejects_direct_markdown_extension_dependency() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create src dir");

    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    fs::write(src.join("@entry.moth"), "@intro.md\n[:ok]\n").expect("should write entry");
    fs::write(src.join("intro.md"), "hello\n").expect("should write markdown file");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let resolver = configured_resolver(&config);

    let failure = discover_modules_for_test(&config, &resolver, &style_directives);

    let diagnostic = first_error_diagnostic(&failure);
    assert_eq!(
        diagnostic.descriptor().code,
        "MOTH-IMPORT-0024",
        "expected explicit source extension diagnostic, got {}",
        diagnostic.descriptor().code
    );
    let facts = diagnostic
        .family_view::<ExplicitSourceExtensionView>()
        .expect("explicit source extension should retain typed path facts");
    let (report, _) = diagnosed_reports(&failure)
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("explicit source extension should retain its error report");
    let context = DiagnosticRenderContext::for_report(report);
    assert_eq!(
        context.render_path(facts.path),
        "intro.md",
        "unexpected dependency path in explicit source extension diagnostic"
    );
    assert_eq!(
        context.string_table.resolve(facts.extension),
        "md",
        "unexpected extension in explicit source extension diagnostic"
    );
}

#[test]
fn extensionless_dependency_ignores_same_stem_content_files() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create src dir");

    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");

    fs::write(src.join("@entry.moth"), "@intro\n[:ok]\n").expect("should write entry");
    fs::write(src.join("intro.md"), "hello\n").expect("should write markdown file");
    fs::write(src.join("intro.mtf"), "hello\n").expect("should write moth template file");

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");
    let resolver = configured_resolver(&config);

    let failure = discover_modules_for_test(&config, &resolver, &style_directives);

    first_error_diagnostic(&failure)
        .family_view::<MissingImportTargetView>()
        .expect("content files declare no names to depend on");
    assert_primary_span_text(&failure, &src.join("@entry.moth"), "@intro");
}

/// Build the Stage 0 namespace set for one parsed project and its registered source packages.
///
/// The namespace owner consumes the same project index, graph and retained package boundary
/// indexes as production, so reserved-claim validation is exercised without a second traversal.
fn build_namespace_set_for_test(
    config: &Config,
    source_packages: &crate::builder_surface::SourcePackageRegistry,
) -> Result<ModuleNamespaceSet, PreparedFailure> {
    build_namespace_set_with_routes_for_test(
        config,
        source_packages,
        &ExternalPackageRegistry::new(),
        &[],
    )
}

/// Build one Stage 0 namespace set from authored route claims.
///
/// Claims name a project-relative facade directory, the surface declaring the route and its
/// canonical spelling. The helper resolves each directory to its boundary-local `ModuleId` from
/// the same index production consumes, so the test never invents an identity.
fn build_namespace_set_with_routes_for_test(
    config: &Config,
    source_packages: &crate::builder_surface::SourcePackageRegistry,
    external_packages: &ExternalPackageRegistry,
    claims: &[(&str, ModuleRootRole, &str)],
) -> Result<ModuleNamespaceSet, PreparedFailure> {
    let mut string_table = StringTable::new();
    let entry_root = fs::canonicalize(config.entry_dir.clone()).expect("entry root should resolve");
    let external_import_providers = ExternalImportProviderRegistry::default();
    let source_tree_index = super::source_tree_index::SourceTreeIndex::discover(
        entry_root,
        super::source_tree_index::SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        config,
        source_packages,
        &crate::builder_surface::SourceFileKindRegistry::default(),
        &external_import_providers,
        &mut string_table,
    )
    .expect("project source tree index should build");
    let project_module_graph =
        super::project_module_graph::ProjectModuleGraph::from_source_tree_index(&source_tree_index);
    let package_boundary_indexes =
        super::source_package_discovery::build_source_package_boundary_indexes(
            source_packages,
            None,
            &crate::builder_surface::SourceFileKindRegistry::default(),
            &external_import_providers,
            &mut string_table,
        )
        .expect("source-package boundary indexes should build");
    let route_claims = claims.iter().map(|(directory, surface, route)| {
        let directory = std::path::Path::new(directory);
        let module_id = source_tree_index
            .module_identities()
            .module_ids()
            .find(|module_id| {
                source_tree_index
                    .module_identities()
                    .record(*module_id)
                    .root_directory()
                    .ends_with(directory)
            })
            .expect("claim facade directory should carry a structural module");
        (
            module_id,
            *surface,
            PublicExportRoute::from_canonical_spelling((*route).to_owned()),
        )
    });
    let facade_routes = super::facade_route_prepass::FacadeRouteIndex::from_claims(route_claims);
    ModuleNamespaceSet::build(
        &source_tree_index,
        &project_module_graph,
        package_boundary_indexes,
        external_packages,
        &facade_routes,
        &mut string_table,
    )
}

fn assert_reserved_package_claim_failure(
    failure: PreparedFailure,
    expected_root: &str,
    claim_suffix: &str,
) {
    let reports = prepared_failure_reports(failure);
    let (report, diagnostic) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("expected one reserved package namespace diagnostic");
    assert_eq!(
        diagnostic.descriptor().code,
        "MOTH-CONFIG-0001",
        "unexpected diagnostic code"
    );
    let facts = diagnostic
        .family_view::<InvalidConfigView>()
        .expect("reserved package namespace failure should retain typed config facts");
    assert_eq!(
        facts.reason,
        InvalidConfigCode::ReservedPackageNamespaceRootClaim
    );
    let strings = report.context().strings();
    assert_eq!(
        strings.resolve(diagnostic.string_ids()[0]),
        expected_root,
        "the diagnostic must name the claimed reserved root as authored"
    );
    assert!(
        strings
            .resolve(diagnostic.string_ids()[1])
            .ends_with(claim_suffix),
        "the diagnostic must name the local source claim: {}",
        strings.resolve(diagnostic.string_ids()[1])
    );
}

#[test]
fn registered_source_package_rejects_importable_claims_below_reserved_package_roots() {
    // A registered package boundary owns its own module namespaces. An importable helper or
    // facade below `@core`/`@builder` must fail there exactly as it does in project namespaces.
    for (case, claim_path, claim_source, expected_root, expected_source_suffix) in [
        (
            "package-root helper",
            "core.moth",
            "value #= 1\n",
            "core",
            "core.moth",
        ),
        (
            "nested normal facade",
            "Builder/@mod.moth",
            "$export\nvalue #= 1\n",
            "Builder",
            "Builder",
        ),
        (
            "nested support facade",
            "core/@package.moth",
            "$export\nvalue #= 1\n",
            "core",
            "core",
        ),
    ] {
        let _tmp_root = tempfile::tempdir().expect("should create temp dir");
        let root = _tmp_root.path().to_path_buf();
        let src = root.join("src");
        let package_root = root.join("packages/local/widgets");
        fs::create_dir_all(&src).expect("should create src dir");
        fs::create_dir_all(&package_root).expect("should create package dir");
        fs::write(
            root.join(settings::CONFIG_FILE_NAME),
            "[in project_name:docs]\n",
        )
        .expect("should write config");
        fs::write(src.join("@entry.moth"), "[:entry]\n").expect("should write entry");
        fs::write(package_root.join("@package.moth"), "$export\nvalue #= 1\n")
            .expect("should write package facade");
        // A paired internal normal root makes the package root a normal-position consumer, so a
        // nested support module is visible to it. A support-only root would publish no such
        // importable entry and correctly stay legal.
        fs::write(package_root.join("@mod.moth"), "$export\nvalue #= 1\n")
            .expect("should write internal normal root");
        let claim = package_root.join(claim_path);
        fs::create_dir_all(claim.parent().expect("claim has a parent"))
            .expect("should create claim parent");
        fs::write(&claim, claim_source).expect("should write claim source");

        let mut source_packages = crate::builder_surface::SourcePackageRegistry::default();
        source_packages
            .register_filesystem_root("widgets", package_root, PackageOrigin::ProjectLocal)
            .expect("test source root should register");
        let mut config = Config::new(root.clone());
        let style_directives = test_style_directives();
        parse_project_config_for_test(
            &mut config,
            &root.join(settings::CONFIG_FILE_NAME),
            &style_directives,
        )
        .expect("config should parse");

        let failure = build_namespace_set_for_test(&config, &source_packages)
            .err()
            .unwrap_or_else(|| panic!("{case}: package reserved-root claim must be rejected"));
        assert_reserved_package_claim_failure(failure, expected_root, expected_source_suffix);
    }
}

#[test]
fn compiler_shipped_package_reserved_claim_reports_a_damaged_set() {
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    let package_root = root.join("elsewhere/packages/core/html");
    fs::create_dir_all(&src).expect("should create src dir");
    fs::create_dir_all(&package_root).expect("should create package dir");
    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");
    fs::write(src.join("@entry.moth"), "[:entry]\n").expect("should write entry");
    fs::write(package_root.join("@package.moth"), "$export\nvalue #= 1\n")
        .expect("should write package facade");
    fs::write(package_root.join("@mod.moth"), "$export\nvalue #= 1\n")
        .expect("should write internal normal root");
    fs::write(package_root.join("core.moth"), "value #= 1\n")
        .expect("should write reserved-root claim");

    let mut source_packages = crate::builder_surface::SourcePackageRegistry::default();
    source_packages
        .register_compiler_shipped_filesystem_root("core/html", package_root, PackageOrigin::Core)
        .expect("test shipped source root should register");
    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    let result = build_namespace_set_for_test(&config, &source_packages);
    let Err(failure) = result else {
        panic!("a shipped registration's reserved-root claim must fail");
    };
    let PreparedFailure::Infrastructure(errors) = failure else {
        panic!("a shipped package claim must use the infrastructure lane: {failure:?}");
    };
    assert_eq!(
        errors.primary.kind,
        crate::compiler_frontend::compiler_errors::InfrastructureFailureKind::Filesystem
    );
    assert!(
        errors
            .primary
            .message
            .contains("Source package publishes an importable claim")
            && errors.primary.message.contains("incomplete"),
        "the shipped claim must report its damaged package set: {}",
        errors.primary.message
    );
}

#[test]
fn registered_source_package_keeps_entry_only_reserved_directory_legal() {
    // An entry-only module publishes no importable namespace entry, so its reserved-name
    // directory, private helper and asset stay legal inside a registered package boundary.
    let _tmp_root = tempfile::tempdir().expect("should create temp dir");
    let root = _tmp_root.path().to_path_buf();
    let src = root.join("src");
    let package_root = root.join("packages/local/widgets");
    fs::create_dir_all(&src).expect("should create src dir");
    fs::create_dir_all(package_root.join("core")).expect("should create package core directory");
    fs::create_dir_all(package_root.join("builder/assets"))
        .expect("should create package asset directory");
    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");
    fs::write(src.join("@entry.moth"), "[:entry]\n").expect("should write entry");
    fs::write(package_root.join("@package.moth"), "$export\nvalue #= 1\n")
        .expect("should write package facade");
    fs::write(package_root.join("core/@entry.moth"), "[:core entry]\n")
        .expect("should write entry-only core module");
    fs::write(package_root.join("core/helper.moth"), "value #= 1\n")
        .expect("should write private helper");
    fs::write(package_root.join("builder/assets/logo.png"), "not source")
        .expect("should write inert asset");

    let mut source_packages = crate::builder_surface::SourcePackageRegistry::default();
    source_packages
        .register_filesystem_root("widgets", package_root, PackageOrigin::ProjectLocal)
        .expect("test source root should register");
    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");

    build_namespace_set_for_test(&config, &source_packages)
        .expect("entry-only reserved-name modules publish no importable claim");
}

#[test]
fn prefix_collision_fact_renders_the_authored_folder_portably() {
    // A synthetic backslash-separated path is one authored folder on Unix and is already native
    // spelling on Windows. The diagnostic fact must render `/` on every host, so a raw
    // `Path::display()` producer is detectably wrong on Unix.
    let colliding_folder = Path::new(r"src\builder\web");
    let mut string_table = StringTable::new();
    let failure = entry_root_package_prefix_collision_error(
        "builder/web",
        colliding_folder,
        &mut string_table,
    );

    assert_literal_config_facts(
        failure,
        InvalidConfigCode::EntryRootPackagePrefixCollision,
        "invalid_config.entry_root_package_prefix_collision",
        &["builder/web", "src/builder/web"],
    );
}

#[test]
fn reserved_namespace_claim_fact_renders_the_authored_source_portably() {
    let claiming_source = Path::new(r"src\core\widget.moth");
    let mut string_table = StringTable::new();
    let failure =
        reserved_package_namespace_root_claim_error("core", claiming_source, &mut string_table);

    assert_literal_config_facts(
        failure,
        InvalidConfigCode::ReservedPackageNamespaceRootClaim,
        "invalid_config.reserved_package_namespace_root_claim",
        &["core", "src/core/widget.moth"],
    );
}

#[test]
fn invalid_root_file_name_fact_renders_the_authored_directory_portably() {
    let directory = Path::new(r"src\docs");
    let mut string_table = StringTable::new();
    let failure = invalid_module_root_file_name_error(directory, "@page.moth", &mut string_table);

    assert_literal_config_facts(
        failure,
        InvalidConfigCode::InvalidModuleRootFileName,
        "invalid_config.invalid_module_root_file_name",
        &["@page.moth", "src/docs"],
    );
}

struct RouteNamespaceFixture {
    _temporary_directory: tempfile::TempDir,
    root: PathBuf,
    config: Config,
}

/// Write one project tree and parse its config for route-namespace tests.
fn route_namespace_fixture(files: &[(&str, &str)]) -> RouteNamespaceFixture {
    let temporary_directory = tempfile::tempdir().expect("should create temp dir");
    let root = temporary_directory.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("should create src dir");
    fs::write(
        root.join(settings::CONFIG_FILE_NAME),
        "[in project_name:docs]\n",
    )
    .expect("should write config");
    for (relative_path, contents) in files {
        let path = src.join(relative_path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("should create fixture parent");
        }
        fs::write(path, contents).expect("should write fixture source");
    }

    let mut config = Config::new(root.clone());
    let style_directives = test_style_directives();
    parse_project_config_for_test(
        &mut config,
        &root.join(settings::CONFIG_FILE_NAME),
        &style_directives,
    )
    .expect("config should parse");
    RouteNamespaceFixture {
        _temporary_directory: temporary_directory,
        root,
        config,
    }
}

fn assert_resource_root_collision(reports: &DiagnosticReportSet, marker: &Path, other: &Path) {
    let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
    let (report, diagnostic) = errors.next().expect("expected a scoped claim collision");
    assert_eq!(diagnostic.descriptor().code, "MOTH-CONFIG-0001");
    assert_eq!(
        diagnostic
            .family_view::<InvalidConfigView>()
            .unwrap()
            .reason,
        InvalidConfigCode::ResourceRootCollision,
    );
    let strings = report.context().strings();
    let claims = diagnostic
        .string_ids()
        .iter()
        .map(|id| strings.resolve(*id))
        .collect::<Vec<_>>();
    assert_eq!(
        claims,
        [portable_path_text(marker), portable_path_text(other)]
    );
    assert!(
        errors.next().is_none(),
        "a collision should be reported once"
    );
}

#[test]
fn resource_root_rejects_distinct_visible_claimants_in_stable_order() {
    for (first, second) in [
        ("a/examples/@resources.moth", "b/examples/@resources.moth"),
        ("a/examples/@resources.moth", "b/Examples/@resources.moth"),
        ("a/Δata/@resources.moth", "b/δata/@resources.moth"),
        ("a/Δata/@resources.moth", "δata.moth"),
        ("a/examples/@resources.moth", "Examples.moth"),
        ("a/examples/@resources.moth", "Examples/helpers.moth"),
        ("a/examples/@resources.moth", "Examples/@mod.moth"),
        ("a/examples/@resources.moth", "b/Examples/@package.moth"),
    ] {
        for order in [[first, second], [second, first]] {
            let fixture =
                route_namespace_fixture(&[("@entry.moth", ""), (order[0], ""), (order[1], "")]);
            let failure =
                build_namespace_set_for_test(&fixture.config, &SourcePackageRegistry::default())
                    .err()
                    .unwrap_or_else(|| panic!("expected overlapping identities for {order:?}"));
            let src = fixture.root.join("src").canonicalize().unwrap();
            assert_resource_root_collision(
                &prepared_failure_reports(failure),
                &src.join(first),
                &src.join(second),
            );
        }
    }
}

#[test]
fn resource_root_rejects_a_second_facade_behind_its_own_ambiguous_base() {
    let fixture = route_namespace_fixture(&[
        ("@mod.moth", ""),
        ("a/forms/@resources.moth", ""),
        ("a/forms/@package.moth", ""),
        ("b/forms/@package.moth", ""),
    ]);
    let failure = build_namespace_set_for_test(&fixture.config, &SourcePackageRegistry::default())
        .err()
        .expect("the retained paired facade must not hide the other claimant");
    let src = fixture.root.join("src").canonicalize().unwrap();
    assert_resource_root_collision(
        &prepared_failure_reports(failure),
        &src.join("a/forms/@resources.moth"),
        &src.join("b/forms/@package.moth"),
    );
}

#[test]
fn resource_root_preserves_paired_routes_nested_normal_paths_and_disjoint_scopes() {
    let fixture = route_namespace_fixture(&[
        ("@entry.moth", ""),
        ("core/icon.png", ""),
        (
            "left/@entry.moth",
            "@forms/private/forms label\n[:[label]]\n",
        ),
        ("left/forms/@resources.moth", ""),
        (
            "left/forms/@mod.moth",
            "$export @private/forms\nlabel #= \"left\"\n",
        ),
        ("left/forms/@package.moth", ""),
        ("left/forms/private/forms.moth", ""),
        (
            "right/@mod.moth",
            "@forms/nested/detail label\n$export\nname #= label\n",
        ),
        ("right/forms/@resources.moth", ""),
        (
            "right/forms/nested/@mod.moth",
            "$export @detail\nlabel #= \"right\"\n",
        ),
    ]);
    let mut stops = DiagnosticDiscoveryStops::NONE;
    successful_compilation_value(
        build_project(
            &HtmlProjectBuilder::new(),
            fixture.root.to_str().unwrap(),
            &[],
            &BuildConfigInputSet::new(),
            &mut stops,
        )
        .unwrap_or_else(|never| match never {}),
    );
}

#[test]
fn resource_root_rejects_reserved_names_and_registered_package_prefixes() {
    for root in ["Core", "builder"] {
        let marker = format!("nested/{root}/@resources.moth");
        let fixture = route_namespace_fixture(&[("@entry.moth", ""), (&marker, "")]);
        let failure =
            build_namespace_set_for_test(&fixture.config, &SourcePackageRegistry::default())
                .err()
                .expect("reserved names are not available for scoped files");
        assert_reserved_package_claim_failure(failure, root, &marker);
    }

    let fixture =
        route_namespace_fixture(&[("@mod.moth", ""), ("nested/Tools/@resources.moth", "")]);
    let marker = fixture
        .root
        .join("src/nested/Tools/@resources.moth")
        .canonicalize()
        .unwrap();
    let package = fixture.root.join("packages/local/widgets");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("@package.moth"), "").unwrap();
    let mut sources = SourcePackageRegistry::default();
    sources
        .register_filesystem_root(
            "tools/widgets",
            package.clone(),
            PackageOrigin::ProjectLocal,
        )
        .unwrap();
    let failure = build_namespace_set_for_test(&fixture.config, &sources)
        .err()
        .expect("a scoped root cannot cover a source package prefix");
    assert_resource_root_collision(
        &prepared_failure_reports(failure),
        &marker,
        &package.join("@package.moth").canonicalize().unwrap(),
    );

    let mut bindings = ExternalPackageRegistry::new();
    bindings
        .register_package("@tools/widgets", PackageOrigin::ProjectLocal)
        .unwrap();
    let failure = build_namespace_set_with_routes_for_test(
        &fixture.config,
        &SourcePackageRegistry::default(),
        &bindings,
        &[],
    )
    .err()
    .expect("a scoped root cannot cover a binding package prefix");
    assert_resource_root_collision(
        &prepared_failure_reports(failure),
        &marker,
        Path::new("tools/widgets"),
    );
}

#[test]
fn resource_root_rejects_provider_identity_before_provider_execution() {
    let fixture = route_namespace_fixture(&[
        ("@entry.moth", "@forms.js as forms\n[:entry]\n"),
        ("shared/Forms.js/@resources.moth", ""),
        ("forms.js", ""),
    ]);
    let mut providers = ExternalImportProviderRegistry::empty();
    let calls = Arc::new(AtomicUsize::new(0));
    providers.register(Arc::new(ResolvingCountingProvider::new(Arc::clone(&calls))));
    let result = discover_modules_for_test_with_providers(
        &fixture.config,
        &configured_resolver(&fixture.config),
        &test_style_directives(),
        &providers,
    );
    let src = fixture.root.join("src").canonicalize().unwrap();
    assert_resource_root_collision(
        diagnosed_reports(&result),
        &src.join("shared/Forms.js/@resources.moth"),
        &src.join("forms.js"),
    );
    assert_eq!(calls.load(Ordering::Relaxed), 0);
}

#[test]
fn resource_root_preserves_authored_route_and_exact_alias_sites_across_boundaries() {
    for case in [
        "project route",
        "package route",
        "alias",
        "paired alias",
        "bounded entry",
    ] {
        let fixture = route_namespace_fixture(&[("@entry.moth", "[:entry]\n")]);
        let root = fixture.root.canonicalize().unwrap();
        let package = root.join("packages/renderer/2027.2");
        if matches!(case, "alias" | "paired alias" | "package route") {
            fs::create_dir_all(&package).unwrap();
            fs::write(
                root.join("@config.moth"),
                "@renderer::2027.2 as forms\n\n[in project_name:docs]\n",
            )
            .unwrap();
            fs::write(
                package.join("@config.moth"),
                "[in project_name:renderer]\n[in version:2027.2]\n",
            )
            .unwrap();
            fs::write(package.join("@package.moth"), "").unwrap();
            fs::write(package.join("@mod.moth"), "").unwrap();
        }
        let owner = if case == "package route" {
            package
        } else {
            root.join("src")
        };
        let marker = owner.join(if case == "paired alias" {
            "forms/@resources.moth"
        } else {
            "shared/Forms/@resources.moth"
        });
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::write(&marker, "").unwrap();
        let other = match case {
            "alias" => PathBuf::from("forms"),
            "bounded entry" => {
                let helper = owner.join("forms.moth");
                fs::write(&helper, "").unwrap();
                helper
            }
            _ => {
                let facade = owner.join("forms/@mod.moth");
                fs::create_dir_all(facade.parent().unwrap()).unwrap();
                fs::write(&facade, "$export @details/item\nvalue #= 1\n").unwrap();
                facade
            }
        };
        let selection = if case == "bounded entry" {
            owner.join("@entry.moth")
        } else {
            root.clone()
        };
        let mut stops = DiagnosticDiscoveryStops::NONE;
        let result = build_project(
            &HtmlProjectBuilder::new(),
            selection.to_str().unwrap(),
            &[],
            &BuildConfigInputSet::new(),
            &mut stops,
        )
        .unwrap_or_else(|never| match never {});
        if case == "paired alias" {
            let reports = diagnosed_reports(&result);
            let (report, diagnostic) = reports
                .iter()
                .find(|(_, diagnostic)| diagnostic.descriptor().code == "MOTH-IMPORT-0006")
                .expect("alias and facade still conflict");
            assert_primary_span_text(&result, &root.join("@config.moth"), "forms");
            let related = diagnostic
                .durable_labels()
                .next()
                .expect("related facade site");
            let position = DiagnosticRenderContext::for_report(report)
                .site_position(related.site)
                .expect("facade source");
            assert_eq!(position.host_path, Some(other.as_path()));
            continue;
        }
        assert_resource_root_collision(diagnosed_reports(&result), &marker, &other);
        match case {
            "alias" => assert_primary_span_text(&result, &root.join("@config.moth"), "forms"),
            "bounded entry" => assert!(matches!(
                first_error_diagnostic(&result).primary_site(),
                SiteRef::Absent
            )),
            _ => assert_primary_span_text(&result, &other, "@details/item"),
        }
    }
}

fn assert_route_collision_failure(failure: PreparedFailure) {
    let reports = prepared_failure_reports(failure);
    assert!(
        reports
            .iter_severity(DiagnosticSeverity::Error)
            .any(|(_, diagnostic)| diagnostic.descriptor().code == "MOTH-IMPORT-0006"),
        "expected the eager route collision diagnostic"
    );
}

#[test]
fn unreferenced_facade_route_colliding_with_a_same_module_source_is_rejected() {
    // The support facade at `vendor/forms` is visible as `forms`; its route `x` publishes
    // `forms/x`, which is already a root-owned source key. No file references either, so the
    // rejection must be eager.
    let fixture = route_namespace_fixture(&[
        ("@mod.moth", ""),
        ("forms/x.moth", "value #= 1\n"),
        ("vendor/forms/@package.moth", "$export\nvalue #= 1\n"),
    ]);
    let result = build_namespace_set_with_routes_for_test(
        &fixture.config,
        &crate::builder_surface::SourcePackageRegistry::default(),
        &ExternalPackageRegistry::new(),
        &[("vendor/forms", ModuleRootRole::Support, "x")],
    );
    let Err(failure) = result else {
        panic!("an unreferenced route/source collision must fail namespace construction");
    };
    assert_route_collision_failure(failure);
}

#[test]
fn facade_route_colliding_case_only_with_a_same_module_source_is_rejected() {
    let fixture = route_namespace_fixture(&[
        ("@mod.moth", ""),
        ("forms/x.moth", "value #= 1\n"),
        ("vendor/forms/@package.moth", "$export\nvalue #= 1\n"),
    ]);
    let result = build_namespace_set_with_routes_for_test(
        &fixture.config,
        &crate::builder_surface::SourcePackageRegistry::default(),
        &ExternalPackageRegistry::new(),
        &[("vendor/forms", ModuleRootRole::Support, "X")],
    );
    let Err(failure) = result else {
        panic!("a case-only route/source collision is ambiguous");
    };
    assert_route_collision_failure(failure);
}

#[test]
fn ambiguous_support_basenames_do_not_publish_route_entries() {
    // Two support facades sharing one case-folded basename already make the base key ambiguous.
    // Neither facade may publish `x` beneath that base; resolution rejects both the base and any
    // attempted route under it (covered by the focused namespace-resolution test).
    let fixture = route_namespace_fixture(&[
        ("@mod.moth", ""),
        ("a/Ford/@package.moth", "$export\nvalue #= 1\n"),
        ("b/ford/@package.moth", "$export\nvalue #= 2\n"),
    ]);
    build_namespace_set_with_routes_for_test(
        &fixture.config,
        &crate::builder_surface::SourcePackageRegistry::default(),
        &ExternalPackageRegistry::new(),
        &[
            ("a/Ford", ModuleRootRole::Support, "x"),
            ("b/ford", ModuleRootRole::Support, "x"),
        ],
    )
    .expect("an ambiguous support base keeps its existing ambiguity and publishes no routes");
}

#[test]
fn facade_route_overlapping_a_source_package_prefix_is_rejected() {
    let fixture = route_namespace_fixture(&[
        ("@mod.moth", ""),
        ("a/@mod.moth", ""),
        ("a/@package.moth", "$export\nvalue #= 1\n"),
    ]);
    let package_root = fixture.root.join("packages/local/shared");
    fs::create_dir_all(&package_root).expect("should create source package root");
    fs::write(package_root.join("@package.moth"), "$export\nvalue #= 1\n")
        .expect("should write source package facade");
    let mut source_packages = crate::builder_surface::SourcePackageRegistry::default();
    source_packages
        .register_filesystem_root("a/shared", package_root, PackageOrigin::ProjectLocal)
        .expect("source package should register");
    let result = build_namespace_set_with_routes_for_test(
        &fixture.config,
        &source_packages,
        &ExternalPackageRegistry::new(),
        &[("a", ModuleRootRole::Normal, "shared")],
    );
    let Err(failure) = result else {
        panic!("a route cannot shadow a registered source-package prefix");
    };
    assert_route_collision_failure(failure);
}

#[test]
fn facade_route_sharing_a_private_folder_spelling_stays_legal() {
    // The private folder has no importable namespace entry in any consumer, so it cannot
    // collide with the route spelling.
    let fixture = route_namespace_fixture(&[
        ("@mod.moth", ""),
        ("child/@mod.moth", ""),
        ("child/forms/@entry.moth", ""),
    ]);
    build_namespace_set_with_routes_for_test(
        &fixture.config,
        &crate::builder_surface::SourcePackageRegistry::default(),
        &ExternalPackageRegistry::new(),
        &[("child", ModuleRootRole::Normal, "forms")],
    )
    .expect("a private physical folder with no namespace identity must stay legal");
}
