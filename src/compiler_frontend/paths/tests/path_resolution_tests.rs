//! Unit tests for compile-time path resolution.

use crate::builder_surface::PackageOrigin;
use crate::builder_surface::external_import_providers::registry::ExternalImportProviderRegistry;
use crate::builder_surface::{
    OptionalSourceKind, SourceFileKind, SourceFileKindRegistry, SourcePackageRegistry,
};
#[cfg(unix)]
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports::{
    AmbiguousImportTargetView, ExplicitSourceExtensionView, InvalidImportPathCode,
    InvalidImportPathView, MissingImportTargetView, UnsupportedSourceFileKindView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::{
    CompactDiagnosticBagForTest, compact_bag_for_test,
};
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::render::{
    DiagnosticRenderContext, terse::format_terse_diagnostic_view,
};
use crate::compiler_frontend::paths::compile_time_paths::CompileTimePathBase;
use crate::compiler_frontend::paths::dependency_resolution::{
    DependencyPathBase, DependencyPathResolutionError,
};
use crate::compiler_frontend::paths::module_roots::{ModuleRootRecord, ModuleRootTable};
use crate::compiler_frontend::paths::path_resolution::{
    ProjectPathResolver, explicit_dependency_source_kind,
};
use crate::compiler_frontend::source_packages::root_file::PreparedSourcePackageRoots;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use std::fs;
use std::path::{Path, PathBuf};

/// Creates a temp directory tree and a resolver for testing.
struct TestHarness {
    project_root: PathBuf,
    resolver: ProjectPathResolver,
    string_table: StringTable,
    path_fork: PathInternerFork,
    _temp_dir: tempfile::TempDir,
}

fn prepared_source_package_roots(
    source_packages: &SourcePackageRegistry,
) -> PreparedSourcePackageRoots {
    let mut prep_string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    crate::build_system::create_project_modules::source_package_discovery::
        build_source_package_boundary_indexes(
            source_packages,
            None,
            &SourceFileKindRegistry::default(),
            &ExternalImportProviderRegistry::default(),
            &mut prep_string_table,
        )
        .expect("test source package boundary indexes should build")
        .prepared_source_package_roots()
}

impl TestHarness {
    fn new() -> Self {
        Self::with_source_packages(&SourcePackageRegistry::default())
    }

    fn with_source_packages(
        source_packages: &crate::builder_surface::SourcePackageRegistry,
    ) -> Self {
        Self::with_packages_and_source_file_kinds(
            source_packages,
            &SourceFileKindRegistry::default(),
        )
    }

    fn with_source_file_kinds(source_file_kinds: &SourceFileKindRegistry) -> Self {
        Self::with_packages_and_source_file_kinds(
            &SourcePackageRegistry::default(),
            source_file_kinds,
        )
    }

    fn with_packages_and_source_file_kinds(
        source_packages: &crate::builder_surface::SourcePackageRegistry,
        source_file_kinds: &SourceFileKindRegistry,
    ) -> Self {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let project_root = temp_dir.path().to_path_buf();
        let entry_root = project_root.join("src");

        fs::create_dir_all(&entry_root).unwrap();
        fs::create_dir_all(entry_root.join("assets/images")).unwrap();
        fs::create_dir_all(entry_root.join("pages")).unwrap();
        fs::create_dir_all(project_root.join("docs")).unwrap();
        fs::write(entry_root.join("assets/images/logo.png"), b"").unwrap();
        fs::write(entry_root.join("pages/about.moth"), b"").unwrap();
        fs::write(entry_root.join("index.moth"), b"").unwrap();
        fs::write(project_root.join("docs/readme.txt"), b"").unwrap();

        let resolver = ProjectPathResolver::new_with_module_roots(
            project_root.clone(),
            entry_root,
            prepared_source_package_roots(source_packages),
            source_file_kinds,
            ModuleRootTable::empty(),
        );

        TestHarness {
            project_root,
            resolver,
            string_table: StringTable::new(),
            path_fork: PathInternerFork::empty(),
            _temp_dir: temp_dir,
        }
    }

    fn make_path(&mut self, components: &[&str]) -> PathId {
        let mut path = PathId::ROOT;
        for component in components {
            let component_id = self.string_table.intern(component);
            path = self
                .path_fork
                .try_intern_child(path, component_id)
                .expect("test path fits");
        }
        path
    }

    fn declaring_source(&self) -> PathBuf {
        self.project_root.join("src/index.moth")
    }
}

fn rendered_error_msg(
    diagnostic: DiagnosticView<'_>,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> String {
    format_terse_diagnostic_view(
        diagnostic,
        DiagnosticRenderContext::new(string_table).with_path_fork(path_fork),
    )
}

fn typed_dependency_diagnostic(
    error: DependencyPathResolutionError,
) -> CompactDiagnosticBagForTest {
    let DependencyPathResolutionError::Diagnostic(diagnostic) = error else {
        panic!("expected typed dependency diagnostic, got infrastructure error");
    };
    compact_bag_for_test(DiagnosticBag::from(diagnostic), None)
}

fn dependency_view(diagnostics: &CompactDiagnosticBagForTest) -> DiagnosticView<'_> {
    diagnostics
        .first()
        .expect("the dependency diagnostic bag contains one record")
}

#[test]
fn source_package_dependency_resolves_to_package_root() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");
    let package_root = project_root.join("lib/helper");

    fs::create_dir_all(&entry_root).unwrap();
    fs::create_dir_all(&package_root).unwrap();
    fs::write(package_root.join("@package.moth"), b"").unwrap();
    fs::write(package_root.join("utils.moth"), b"").unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let mut source_packages = SourcePackageRegistry::new();
    source_packages
        .register_filesystem_root(
            "builder/test/helper",
            package_root.clone(),
            PackageOrigin::Builder,
        )
        .expect("test source root should register");

    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("builder/test/helper/utils", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let result = resolver
        .resolve_dependency_as_compile_time_path(
            path,
            &path_fork,
            &declaring_source,
            &mut DiagnosticStringBuilder::new(&mut string_table),
        )
        .expect("source-backed package dependency should resolve");

    assert_eq!(result.0, CompileTimePathBase::SourcePackageRoot);
    assert_eq!(
        result.1,
        fs::canonicalize(package_root.join("utils.moth")).unwrap(),
        "should resolve to source-backed package root file"
    );
}

#[test]
fn nested_source_package_prefix_matches_whole_components_and_strips_them() {
    let temp = tempfile::tempdir().unwrap();
    let entry = temp.path().join("src");
    let nested = temp.path().join("nested");
    fs::create_dir_all(&entry).unwrap();
    fs::create_dir_all(nested.join("assets")).unwrap();
    fs::write(nested.join("assets/logo.moth"), "").unwrap();
    let resolver = ProjectPathResolver::new_with_module_roots(
        temp.path().to_path_buf(),
        entry.clone(),
        PreparedSourcePackageRoots::from_entries(vec![(
            "builder/web/site".into(),
            nested.clone(),
            nested.join("@package.moth"),
        )]),
        &SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let nested_base = DependencyPathBase {
        kind: CompileTimePathBase::SourcePackageRoot,
        root: nested.clone(),
        matched_components: 3,
    };
    for (name, expected) in [
        ("builder/web/site", Some(&nested_base)),
        ("builder/web/site/assets/logo", Some(&nested_base)),
        ("builder/web/sites", None),
        ("builder", None),
    ] {
        let path = paths.try_intern_portable_path(name, &mut strings).unwrap();
        let mut components = Vec::new();
        let components = paths.resolve_components(path, &mut components);
        assert_eq!(
            resolver
                .source_package_root_for_dependency(components, &strings)
                .as_ref(),
            expected,
            "{name}"
        );
    }
    let path = paths
        .try_intern_portable_path("builder/web/site/assets/logo", &mut strings)
        .unwrap();
    let (base, resolved) = resolver
        .resolve_dependency_as_compile_time_path(
            path,
            &paths,
            &entry.join("index.moth"),
            &mut DiagnosticStringBuilder::new(&mut strings),
        )
        .expect("nested package dependency should resolve");
    assert_eq!(base, CompileTimePathBase::SourcePackageRoot);
    assert_eq!(
        resolved,
        fs::canonicalize(nested.join("assets/logo.moth")).unwrap()
    );

    // Case validation must skip every matched prefix component, not only the first.
    let path = paths
        .try_intern_portable_path("builder/web/site/Assets/logo", &mut strings)
        .unwrap();
    let result = resolver.resolve_dependency_as_compile_time_path(
        path,
        &paths,
        &entry.join("index.moth"),
        &mut DiagnosticStringBuilder::new(&mut strings),
    );
    #[cfg(target_os = "macos")]
    {
        let diagnostics = typed_dependency_diagnostic(
            result.expect_err("nested package case mismatch should be rejected on macOS"),
        );
        let facts = dependency_view(&diagnostics)
            .family_view::<InvalidImportPathView>()
            .expect("the diagnostic is an invalid import path");
        assert_eq!(facts.reason, InvalidImportPathCode::CaseMismatch);
    }
    #[cfg(not(target_os = "macos"))]
    assert!(
        result.is_err(),
        "case-sensitive filesystems can't find the file"
    );
}

#[test]
fn source_package_prefix_takes_priority_over_entry_root() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");
    let package_root = project_root.join("lib/helper");

    fs::create_dir_all(&entry_root).unwrap();
    fs::create_dir_all(&package_root).unwrap();
    fs::write(package_root.join("@package.moth"), b"").unwrap();
    fs::write(package_root.join("utils.moth"), b"").unwrap();
    // Also create a conflicting file under entry root.
    fs::create_dir_all(entry_root.join("builder/test/helper")).unwrap();
    fs::write(entry_root.join("builder/test/helper/utils.moth"), b"").unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let mut source_packages = SourcePackageRegistry::new();
    source_packages
        .register_filesystem_root(
            "builder/test/helper",
            package_root.clone(),
            PackageOrigin::Builder,
        )
        .expect("test source root should register");

    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("builder/test/helper/utils", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let result = resolver
        .resolve_dependency_as_compile_time_path(
            path,
            &path_fork,
            &declaring_source,
            &mut DiagnosticStringBuilder::new(&mut string_table),
        )
        .expect("source-backed package dependency should resolve");

    assert_eq!(result.0, CompileTimePathBase::SourcePackageRoot);
    assert_eq!(
        result.1,
        fs::canonicalize(package_root.join("utils.moth")).unwrap()
    );
}

#[test]
fn extensionless_dependency_resolves_compiler_supported_moth_template_candidate() {
    let mut h = TestHarness::new();
    fs::create_dir_all(h.project_root.join("src/docs")).unwrap();
    fs::write(h.project_root.join("src/docs/intro.mtf"), "hello").unwrap();

    let path = h.make_path(&["docs", "intro"]);
    let declaring_source = h.declaring_source();

    let result = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect("supported .mtf dependency should resolve");

    assert_eq!(result.kind, SourceFileKind::MothTemplate);
    assert!(result.path.ends_with("src/docs/intro.mtf"));
}

#[test]
fn single_file_dependencies_do_not_select_config_as_a_source_candidate() {
    let mut h = TestHarness::new();
    let root = h.project_root.join("src");
    fs::create_dir_all(root.join("docs/@config.moth")).unwrap();
    fs::write(root.join("docs/@config.moth/@config.moth"), "value #= 1").unwrap();
    fs::write(root.join("docs/@config.mtf"), "unrelated content").unwrap();
    fs::write(root.join("@config.moth"), "value #= 2").unwrap();
    let declaring_source = h.declaring_source();

    for components in [
        ["docs", "@config.moth", "@config"].as_slice(),
        ["docs", "@config.moth", "missing"].as_slice(),
        ["@config.moth", "value"].as_slice(),
    ] {
        let path = h.make_path(components);
        let error = h
            .resolver
            .resolve_dependency_to_source_file(
                path,
                &h.path_fork,
                &declaring_source,
                &mut h.string_table,
            )
            .expect_err("reserved config is not a dependency candidate");
        let diagnostics = typed_dependency_diagnostic(error);
        assert_eq!(
            dependency_view(&diagnostics).descriptor().code,
            "MOTH-IMPORT-0005"
        );
    }

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            "../../@config.moth",
            root.join("docs/@config.moth/alias.moth"),
        )
        .unwrap();
        let path = h.make_path(&["docs", "@config.moth", "alias"]);
        let error = h
            .resolver
            .resolve_dependency_to_source_file(
                path,
                &h.path_fork,
                &declaring_source,
                &mut h.string_table,
            )
            .expect_err("a symlink must not import the reserved config source");
        let diagnostics = typed_dependency_diagnostic(error);
        assert_eq!(
            dependency_view(&diagnostics).descriptor().code,
            "MOTH-IMPORT-0008"
        );
    }
}

#[test]
fn config_spelling_never_counts_as_an_explicit_source_extension() {
    let mut h = TestHarness::new();

    let config_directory = h.make_path(&["docs", "@config.moth"]);
    assert_eq!(
        explicit_dependency_source_kind(config_directory, &h.path_fork, &h.string_table),
        None
    );

    // An earlier explicit source extension stays invalid on the way to that surface.
    let extended_prefix = h.make_path(&["docs.mtf", "@config.moth"]);
    assert_eq!(
        explicit_dependency_source_kind(extended_prefix, &h.path_fork, &h.string_table),
        Some(SourceFileKind::MothTemplate)
    );
}

#[cfg(unix)]
#[test]
fn synthetic_dependencies_reject_hidden_canonical_ancestry_behind_config_directory_alias() {
    // `@config.moth` is an ordinary directory spelling, so a visible directory alias may point at
    // a hidden physical subtree. The lexical hidden check sees only the authored components and
    // the final file name, so canonical ancestry must be checked before the hidden source is
    // queued.
    use std::os::unix::fs::symlink;

    let mut h = TestHarness::new();
    let root = h.project_root.join("src");
    let hidden_directory = root.join("_private/@config.moth");
    fs::create_dir_all(&hidden_directory).expect("hidden directory should be created");
    fs::write(hidden_directory.join("helper.moth"), "").expect("hidden helper should be created");
    symlink("_private/@config.moth", root.join("@config.moth"))
        .expect("visible config-directory alias should be created");

    let declaring_source = h.declaring_source();
    let path = h.make_path(&["@config.moth", "helper"]);
    let error = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect_err("a visible alias must not import a hidden helper");

    let diagnostics = typed_dependency_diagnostic(error);
    let diagnostic = dependency_view(&diagnostics);
    let facts = diagnostic
        .family_view::<InvalidImportPathView>()
        .expect("the diagnostic is an invalid import path");
    assert_eq!(facts.reason, InvalidImportPathCode::HiddenDirectory);
    let rendered = rendered_error_msg(diagnostic, &h.string_table, &h.path_fork);
    assert!(
        rendered.contains("starts with '_'"),
        "expected a hidden-directory diagnostic, got: {rendered}"
    );
}

#[cfg(unix)]
#[test]
fn canonical_hidden_ancestry_check_exempts_the_selected_base_directory() {
    let mut h = TestHarness::new();
    let selected_root = h.project_root.join("src/_prototype");
    fs::create_dir_all(&selected_root).expect("selected root should be created");
    let declaring_source = selected_root.join("index.moth");
    fs::write(&declaring_source, "").expect("declaring source should be created");
    fs::write(selected_root.join("helper.moth"), "").expect("helper should be created");

    let path = h.make_path(&[".", "helper"]);
    let resolved = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect("the explicitly selected hidden base is exempt");

    assert_eq!(
        resolved.path,
        fs::canonicalize(selected_root.join("helper.moth"))
            .expect("helper path should canonicalize")
    );
}

#[test]
fn direct_moth_template_extension_dependency_is_rejected_as_source_extension() {
    let mut h = TestHarness::new();
    fs::create_dir_all(h.project_root.join("src/docs")).unwrap();
    fs::write(h.project_root.join("src/docs/intro.mtf"), "hello").unwrap();

    let path = h.make_path(&["docs", "intro.mtf"]);
    let declaring_source = h.declaring_source();

    let error = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect_err("direct .mtf dependency should fail");
    let diagnostics = typed_dependency_diagnostic(error);
    let diagnostic = dependency_view(&diagnostics);

    assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0024");
    assert!(
        diagnostic
            .family_view::<ExplicitSourceExtensionView>()
            .is_some(),
    );
}

#[test]
fn moth_template_and_moth_same_stem_are_ambiguous() {
    let mut h = TestHarness::new();
    fs::create_dir_all(h.project_root.join("src/docs")).unwrap();
    fs::write(h.project_root.join("src/docs/intro.moth"), "").unwrap();
    fs::write(h.project_root.join("src/docs/intro.mtf"), "hello").unwrap();

    let path = h.make_path(&["docs", "intro"]);
    let declaring_source = h.declaring_source();

    let error = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect_err("same-stem .moth and .mtf should be ambiguous");
    let diagnostics = typed_dependency_diagnostic(error);
    let diagnostic = dependency_view(&diagnostics);

    assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0006");
    assert!(
        diagnostic
            .family_view::<AmbiguousImportTargetView>()
            .is_some()
    );
}

#[test]
fn moth_template_and_folder_same_stem_are_ambiguous() {
    let mut h = TestHarness::new();
    fs::create_dir_all(h.project_root.join("src/docs/intro")).unwrap();
    fs::write(h.project_root.join("src/docs/intro.mtf"), "hello").unwrap();

    let path = h.make_path(&["docs", "intro"]);
    let declaring_source = h.declaring_source();

    let error = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect_err(".mtf and folder with same stem should be ambiguous");
    let diagnostics = typed_dependency_diagnostic(error);
    let diagnostic = dependency_view(&diagnostics);

    assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0006");
    assert!(
        diagnostic
            .family_view::<AmbiguousImportTargetView>()
            .is_some()
    );
}

#[test]
fn source_dependency_resolution_preserves_moth_template_folder_ambiguity() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");

    fs::create_dir_all(entry_root.join("docs/intro")).unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();
    fs::write(entry_root.join("docs/intro.mtf"), b"hello").unwrap();
    fs::write(entry_root.join("docs/intro/@entry.moth"), b"").unwrap();

    let registry = SourceFileKindRegistry::new();
    let source_packages = SourcePackageRegistry::new();
    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &registry,
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("docs/intro", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let error = resolver
        .resolve_dependency_to_source_file(path, &path_fork, &declaring_source, &mut string_table)
        .expect_err("source resolution must not hide .mtf/folder ambiguity");
    let diagnostics = typed_dependency_diagnostic(error);
    let diagnostic = dependency_view(&diagnostics);

    assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0006");
    assert!(
        diagnostic
            .family_view::<AmbiguousImportTargetView>()
            .is_some()
    );
}

#[cfg(windows)]
#[test]
fn canonicalized_source_package_file_resolves_to_package_prefixed_logical_path() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");
    let package_root = project_root.join("lib/html");

    fs::create_dir_all(&entry_root).unwrap();
    fs::create_dir_all(&package_root).unwrap();
    fs::write(package_root.join("@package.moth"), b"").unwrap();
    fs::write(package_root.join("helpers.moth"), b"").unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let mut source_packages = SourcePackageRegistry::new();
    source_packages
        .register_filesystem_root(
            "builder/test/html",
            package_root.clone(),
            PackageOrigin::Builder,
        )
        .expect("test source root should register");

    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root,
        entry_root,
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let canonical_root = fs::canonicalize(&package_root).expect("should canonicalize package root");
    assert_eq!(
        resolver.source_package_roots().get("builder/test/html"),
        Some(&canonical_root)
    );

    let canonical_file = fs::canonicalize(package_root.join("helpers.moth"))
        .expect("should canonicalize source-backed package file");
    let logical_path = resolver
        .logical_path_for_canonical_file(&canonical_file)
        .expect("canonical source-backed package file should resolve");

    assert_eq!(
        logical_path,
        PathBuf::from("builder/test/html").join("helpers.moth")
    );
}

#[test]
fn direct_template_entry_keeps_lexical_identity_when_roots_overlap() {
    let physical_root = PathBuf::from("physical");
    let lexical_root = physical_root.join("alias");
    let entry = lexical_root.join("page.mtf");
    let kinds = SourceFileKindRegistry::new();
    let resolver = ProjectPathResolver::new_with_module_roots(
        lexical_root,
        physical_root.clone(),
        PreparedSourcePackageRoots::default(),
        &kinds,
        ModuleRootTable::empty(),
    )
    .with_direct_template_entry(entry.clone(), PathBuf::from("page.mtf"));

    assert_eq!(
        resolver.logical_path_for_canonical_file(&entry).unwrap(),
        PathBuf::from("page.mtf")
    );
    assert_eq!(
        resolver
            .logical_path_for_canonical_file(&physical_root.join("content.mtf"))
            .unwrap(),
        PathBuf::from("content.mtf")
    );
}

// -----------------------------------------------------------------------
// Scan-root vs package-prefix behavior
// -----------------------------------------------------------------------

#[test]
fn package_scan_root_name_is_not_package_prefix() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");
    let package_root = project_root.join("lib/helper");

    fs::create_dir_all(&entry_root).unwrap();
    fs::create_dir_all(&package_root).unwrap();
    fs::write(package_root.join("@package.moth"), b"").unwrap();
    fs::write(package_root.join("utils.moth"), b"").unwrap();
    fs::create_dir_all(entry_root.join("lib")).unwrap();
    fs::write(entry_root.join("lib/thing.moth"), b"").unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let mut source_packages = SourcePackageRegistry::new();
    source_packages
        .register_filesystem_root(
            "builder/test/helper",
            package_root.clone(),
            PackageOrigin::Builder,
        )
        .expect("test source root should register");

    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("lib/thing", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let result = resolver
        .resolve_dependency_as_compile_time_path(
            path,
            &path_fork,
            &declaring_source,
            &mut DiagnosticStringBuilder::new(&mut string_table),
        )
        .expect("entry-root fallback dependency should resolve");

    assert_eq!(
        result.0,
        CompileTimePathBase::EntryRoot,
        "scan root name 'lib' must not be treated as a package prefix"
    );
}

#[test]
fn nested_package_prefix_resolves_below_reserved_builder_root() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");
    let package_root = project_root.join("lib/helper");

    fs::create_dir_all(&entry_root).unwrap();
    fs::create_dir_all(&package_root).unwrap();
    fs::write(package_root.join("@package.moth"), b"").unwrap();
    fs::write(package_root.join("utils.moth"), b"").unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let mut source_packages = SourcePackageRegistry::new();
    source_packages
        .register_filesystem_root(
            "builder/test/helper",
            package_root.clone(),
            PackageOrigin::Builder,
        )
        .expect("test source root should register");

    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("builder/test/helper/utils", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let result = resolver
        .resolve_dependency_as_compile_time_path(
            path,
            &path_fork,
            &declaring_source,
            &mut DiagnosticStringBuilder::new(&mut string_table),
        )
        .expect("source-backed package dependency should resolve");

    assert_eq!(
        result.0,
        CompileTimePathBase::SourcePackageRoot,
        "the full nested package prefix must resolve to the source package root"
    );
}

#[test]
fn entry_root_dependency_fallback_success() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");

    fs::create_dir_all(&entry_root).unwrap();
    fs::create_dir_all(entry_root.join("pages")).unwrap();
    fs::write(entry_root.join("pages/about.moth"), b"").unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let source_packages = SourcePackageRegistry::new();
    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("pages/about", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let result = resolver
        .resolve_dependency_as_compile_time_path(
            path,
            &path_fork,
            &declaring_source,
            &mut DiagnosticStringBuilder::new(&mut string_table),
        )
        .expect("entry-root fallback dependency should resolve");

    assert_eq!(
        result.0,
        CompileTimePathBase::EntryRoot,
        "non-relative dependencies without a package prefix must fall back to entry root"
    );
}

#[test]
fn source_package_prefix_wins_consistently() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");
    let package_root = project_root.join("lib/helper");

    fs::create_dir_all(&entry_root).unwrap();
    fs::create_dir_all(&package_root).unwrap();
    fs::write(package_root.join("@package.moth"), b"").unwrap();
    fs::write(package_root.join("utils.moth"), b"").unwrap();
    // Also create a conflicting file under entry root.
    fs::create_dir_all(entry_root.join("builder/test/helper")).unwrap();
    fs::write(entry_root.join("builder/test/helper/utils.moth"), b"").unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let mut source_packages = SourcePackageRegistry::new();
    source_packages
        .register_filesystem_root(
            "builder/test/helper",
            package_root.clone(),
            PackageOrigin::Builder,
        )
        .expect("test source root should register");

    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("builder/test/helper/utils", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let result = resolver
        .resolve_dependency_as_compile_time_path(
            path,
            &path_fork,
            &declaring_source,
            &mut DiagnosticStringBuilder::new(&mut string_table),
        )
        .expect("source-backed package dependency should resolve");

    assert_eq!(
        result.0,
        CompileTimePathBase::SourcePackageRoot,
        "source-backed package prefix must consistently win over entry-root collision"
    );
    assert_eq!(
        result.1,
        fs::canonicalize(package_root.join("utils.moth")).unwrap()
    );
}

// -----------------------------------------------------------------------
// Dependency path restrictions and canonicalisation
// -----------------------------------------------------------------------

#[test]
fn dependency_dotdot_rejected() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");

    fs::create_dir_all(&entry_root).unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let source_packages = SourcePackageRegistry::new();
    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("../shared/math", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let err = resolver
        .resolve_dependency_as_compile_time_path(
            path,
            &path_fork,
            &declaring_source,
            &mut DiagnosticStringBuilder::new(&mut string_table),
        )
        .expect_err("'..' in dependencies should be rejected");
    let diagnostics = typed_dependency_diagnostic(err);
    let diagnostic = dependency_view(&diagnostics);
    let rendered_msg = rendered_error_msg(diagnostic, &string_table, &path_fork);

    assert!(
        rendered_msg.contains("'..' are not supported"),
        "expected '..' rejection, got: {}",
        rendered_msg
    );
}

#[test]
fn missing_dependency_target_is_typed_diagnostic() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");

    fs::create_dir_all(&entry_root).unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let source_packages = SourcePackageRegistry::new();
    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("missing/target", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let err = resolver
        .resolve_dependency_as_compile_time_path(
            path,
            &path_fork,
            &declaring_source,
            &mut DiagnosticStringBuilder::new(&mut string_table),
        )
        .expect_err("missing dependency should be rejected");
    let diagnostics = typed_dependency_diagnostic(err);
    let diagnostic = dependency_view(&diagnostics);

    assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0005");
    assert!(
        diagnostic
            .family_view::<MissingImportTargetView>()
            .is_some()
    );
}

#[test]
fn dependency_escape_project_root_rejected() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");

    fs::create_dir_all(&entry_root).unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let source_packages = SourcePackageRegistry::new();
    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("./../../escape", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let err = resolver
        .resolve_dependency_as_compile_time_path(
            path,
            &path_fork,
            &declaring_source,
            &mut DiagnosticStringBuilder::new(&mut string_table),
        )
        .expect_err("dependency escaping project root should be rejected");
    let diagnostics = typed_dependency_diagnostic(err);
    let diagnostic = dependency_view(&diagnostics);
    let facts = diagnostic
        .family_view::<InvalidImportPathView>()
        .expect("the diagnostic is an invalid import path");
    assert_eq!(facts.reason, InvalidImportPathCode::ParentDirectorySegment);
    let rendered_msg = rendered_error_msg(diagnostic, &string_table, &path_fork);
    assert!(
        rendered_msg.contains("'..' are not supported"),
        "expected '..' rejection, got: {}",
        rendered_msg
    );
}

#[test]
fn dependency_escape_package_root_rejected() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");
    let package_root = project_root.join("lib/helper");

    fs::create_dir_all(&entry_root).unwrap();
    fs::create_dir_all(&package_root).unwrap();
    fs::write(package_root.join("@package.moth"), b"").unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let mut source_packages = SourcePackageRegistry::new();
    source_packages
        .register_filesystem_root(
            "builder/test/helper",
            package_root.clone(),
            PackageOrigin::Builder,
        )
        .expect("test source root should register");

    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("builder/test/helper/../escape", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let err = resolver
        .resolve_dependency_as_compile_time_path(
            path,
            &path_fork,
            &declaring_source,
            &mut DiagnosticStringBuilder::new(&mut string_table),
        )
        .expect_err("dependency escaping package root should be rejected");
    let diagnostics = typed_dependency_diagnostic(err);
    let diagnostic = dependency_view(&diagnostics);
    let facts = diagnostic
        .family_view::<InvalidImportPathView>()
        .expect("the diagnostic is an invalid import path");
    assert_eq!(facts.reason, InvalidImportPathCode::ParentDirectorySegment);
    let rendered_msg = rendered_error_msg(diagnostic, &string_table, &path_fork);
    assert!(
        rendered_msg.contains("'..' are not supported"),
        "expected '..' rejection, got: {}",
        rendered_msg
    );
}

#[test]
fn concrete_file_dependency_inside_module_root_is_accepted() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");

    fs::create_dir_all(&entry_root).unwrap();
    fs::create_dir_all(entry_root.join("helper")).unwrap();
    fs::write(entry_root.join("helper/@entry.moth"), b"").unwrap();
    fs::write(entry_root.join("helper/thing.moth"), b"").unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let source_packages = SourcePackageRegistry::new();
    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("helper/thing", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let result = resolver.resolve_dependency_to_source_file(
        path,
        &path_fork,
        &declaring_source,
        &mut string_table,
    );

    assert!(
        result.is_ok(),
        "concrete file dependency inside a module root should resolve at Stage 0"
    );
}

#[test]
fn nearest_root_parent_walk_chooses_nested_module_root_over_ancestor() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let entry_root = temp_dir.path().join("src");

    fs::create_dir_all(entry_root.join("outer/inner/deep")).unwrap();
    fs::write(entry_root.join("outer/@entry.moth"), b"").unwrap();
    fs::write(entry_root.join("outer/inner/@entry.moth"), b"").unwrap();
    fs::write(entry_root.join("outer/inner/deep/page.moth"), b"").unwrap();

    let outer_root_file = fs::canonicalize(entry_root.join("outer/@entry.moth"))
        .expect("outer root file should canonicalize");
    let inner_root_file = fs::canonicalize(entry_root.join("outer/inner/@entry.moth"))
        .expect("inner root file should canonicalize");
    let outer_root_dir = outer_root_file
        .parent()
        .expect("outer root file should have a parent")
        .to_path_buf();
    let inner_root_dir = inner_root_file
        .parent()
        .expect("inner root file should have a parent")
        .to_path_buf();

    let table = ModuleRootTable::from_records(vec![
        ModuleRootRecord::new(outer_root_dir, outer_root_file),
        ModuleRootRecord::new(inner_root_dir.clone(), inner_root_file),
    ]);

    let deep_file = fs::canonicalize(entry_root.join("outer/inner/deep/page.moth"))
        .expect("deep file should canonicalize");

    let resolved = table
        .module_root_for_file(&deep_file)
        .expect("deep file should resolve to a module root");

    assert_eq!(
        resolved, inner_root_dir,
        "nearest-root parent-walk should choose the nested module root over its ancestor"
    );
}

#[test]
fn dependency_case_sensitive_symbol_mismatch_rejected() {
    let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
    let project_root = temp_dir.path().to_path_buf();
    let entry_root = project_root.join("src");

    fs::create_dir_all(&entry_root).unwrap();
    fs::create_dir_all(entry_root.join("pages")).unwrap();
    fs::write(entry_root.join("pages/about.moth"), b"").unwrap();
    fs::write(entry_root.join("index.moth"), b"").unwrap();

    let source_packages = SourcePackageRegistry::new();
    let resolver = ProjectPathResolver::new_with_module_roots(
        project_root.clone(),
        entry_root.clone(),
        prepared_source_package_roots(&source_packages),
        &crate::builder_surface::SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    );

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let path = path_fork
        .try_intern_portable_path("pages/About", &mut string_table)
        .expect("test path fits");

    let declaring_source = entry_root.join("index.moth");
    let result = resolver.resolve_dependency_as_compile_time_path(
        path,
        &path_fork,
        &declaring_source,
        &mut DiagnosticStringBuilder::new(&mut string_table),
    );

    #[cfg(target_os = "macos")]
    {
        let err = result.expect_err("case mismatch should be rejected on macOS");
        let diagnostics = typed_dependency_diagnostic(err);
        let diagnostic = dependency_view(&diagnostics);
        let facts = diagnostic
            .family_view::<InvalidImportPathView>()
            .expect("the diagnostic is an invalid import path");
        assert_eq!(facts.reason, InvalidImportPathCode::CaseMismatch);
        let rendered_msg = rendered_error_msg(diagnostic, &string_table, &path_fork);
        assert!(
            rendered_msg.contains("case mismatch"),
            "expected case mismatch error, got: {}",
            rendered_msg
        );
    }
    #[cfg(not(target_os = "macos"))]
    {
        // On case-sensitive filesystems the file simply won't be found.
        assert!(
            result.is_err(),
            "case mismatch should fail on case-sensitive filesystems"
        );
    }
}

/// A file name that cannot be represented as UTF-8.
///
/// APFS rejects such names, so only other Unix hosts can create the fixture.
#[cfg(all(unix, not(target_vendor = "apple")))]
fn non_utf8_file_name() -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(b"invalid-\xFF".to_vec())
}

#[cfg(all(unix, not(target_vendor = "apple")))]
#[test]
fn non_utf8_canonical_component_reports_the_typed_identity_failure() {
    let mut h = TestHarness::new();
    let target_dir = h.project_root.join("src/nested").join(non_utf8_file_name());
    fs::create_dir_all(&target_dir).expect("non-UTF-8 directory should be created");
    let target = target_dir.join("page.moth");
    fs::write(&target, b"").expect("target should be written");
    let canonical_target = fs::canonicalize(&target).expect("target should canonicalize");

    // The authored alias is UTF-8, so resolution only reaches the non-UTF-8 component after
    // canonicalization. The target is deeper than the alias, which made the pre-fix component
    // lists differ in length and silently skip the case check.
    let alias = h.project_root.join("src/alias.moth");
    std::os::unix::fs::symlink(&target, &alias).expect("alias symlink should be created");
    let declaring_source = h.declaring_source();
    let path = h.make_path(&["alias"]);

    let error = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect_err("a non-UTF-8 canonical component cannot enter Moth identity");
    let DependencyPathResolutionError::Infrastructure(error) = error else {
        panic!("a non-UTF-8 canonical component must stay on the infrastructure lane");
    };

    assert_eq!(error.kind, InfrastructureFailureKind::Filesystem);
    assert_eq!(
        error.stage,
        crate::compiler_frontend::compiler_messages::CompilerStage::DependencyResolution
    );
    assert_eq!(error.host_path.as_deref(), Some(canonical_target.as_path()));
    assert_eq!(
        error.message(),
        format!(
            "Resolved dependency target {canonical_target:?} contains a non-UTF-8 component; Moth identity requires UTF-8 paths."
        )
    );
}

// -----------------------------------------------------------------------
// Plain Markdown dependency discovery
// -----------------------------------------------------------------------

#[test]
fn markdown_dependency_resolves_when_selected() {
    let mut registry = SourceFileKindRegistry::new();
    registry.register(OptionalSourceKind::PlainMarkdown);
    let mut h = TestHarness::with_source_file_kinds(&registry);
    fs::create_dir_all(h.project_root.join("src/docs")).unwrap();
    fs::write(h.project_root.join("src/docs/intro.md"), "# Hello").unwrap();

    let path = h.make_path(&["docs", "intro"]);
    let declaring_source = h.declaring_source();

    let result = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect("registered .md dependency should resolve");

    assert_eq!(result.kind, SourceFileKind::PlainMarkdown);
    assert!(result.path.ends_with("src/docs/intro.md"));
}

#[test]
fn markdown_dependency_rejected_when_unsupported() {
    let mut h = TestHarness::new();
    fs::create_dir_all(h.project_root.join("src/docs")).unwrap();
    fs::write(h.project_root.join("src/docs/intro.md"), "# Hello").unwrap();

    let path = h.make_path(&["docs", "intro"]);
    let declaring_source = h.declaring_source();

    let error = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect_err("unregistered .md dependency should be rejected");
    let diagnostics = typed_dependency_diagnostic(error);
    let diagnostic = dependency_view(&diagnostics);
    assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0025");
    assert!(
        diagnostic
            .family_view::<UnsupportedSourceFileKindView>()
            .is_some()
    );
}

#[test]
fn markdown_and_moth_same_stem_are_ambiguous() {
    let mut registry = SourceFileKindRegistry::new();
    registry.register(OptionalSourceKind::PlainMarkdown);
    let mut h = TestHarness::with_source_file_kinds(&registry);
    fs::create_dir_all(h.project_root.join("src/docs")).unwrap();
    fs::write(h.project_root.join("src/docs/intro.moth"), "").unwrap();
    fs::write(h.project_root.join("src/docs/intro.md"), "# Hello").unwrap();

    let path = h.make_path(&["docs", "intro"]);
    let declaring_source = h.declaring_source();

    let error = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect_err("same-stem .moth and .md should be ambiguous");
    let diagnostics = typed_dependency_diagnostic(error);
    let diagnostic = dependency_view(&diagnostics);
    assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0006");
    assert!(
        diagnostic
            .family_view::<AmbiguousImportTargetView>()
            .is_some()
    );
}

#[test]
fn markdown_and_folder_same_stem_are_ambiguous() {
    let mut registry = SourceFileKindRegistry::new();
    registry.register(OptionalSourceKind::PlainMarkdown);
    let mut h = TestHarness::with_source_file_kinds(&registry);
    fs::create_dir_all(h.project_root.join("src/docs/intro")).unwrap();
    fs::write(h.project_root.join("src/docs/intro.md"), "# Hello").unwrap();

    let path = h.make_path(&["docs", "intro"]);
    let declaring_source = h.declaring_source();

    let error = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect_err(".md and folder with same stem should be ambiguous");
    let diagnostics = typed_dependency_diagnostic(error);
    let diagnostic = dependency_view(&diagnostics);
    assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0006");
    assert!(
        diagnostic
            .family_view::<AmbiguousImportTargetView>()
            .is_some()
    );
}

#[test]
fn markdown_and_moth_template_same_stem_are_ambiguous() {
    let mut registry = SourceFileKindRegistry::new();
    registry.register(OptionalSourceKind::PlainMarkdown);
    let mut h = TestHarness::with_source_file_kinds(&registry);
    fs::create_dir_all(h.project_root.join("src/docs")).unwrap();
    fs::write(h.project_root.join("src/docs/intro.mtf"), "hello").unwrap();
    fs::write(h.project_root.join("src/docs/intro.md"), "# Hello").unwrap();

    let path = h.make_path(&["docs", "intro"]);
    let declaring_source = h.declaring_source();

    let error = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect_err("same-stem .mtf and .md should be ambiguous");
    let diagnostics = typed_dependency_diagnostic(error);
    let diagnostic = dependency_view(&diagnostics);
    assert_eq!(diagnostic.descriptor().code, "MOTH-IMPORT-0006");
    assert!(
        diagnostic
            .family_view::<AmbiguousImportTargetView>()
            .is_some()
    );
}

fn resolver_with_prepared_source_package_roots(roots: &[(&str, &str)]) -> ProjectPathResolver {
    let entries = roots.iter().map(|(prefix, root)| {
        (
            (*prefix).to_owned(),
            PathBuf::from(root),
            PathBuf::from(root).join("@package.moth"),
        )
    });

    ProjectPathResolver::new_with_module_roots(
        PathBuf::from("/project"),
        PathBuf::from("/project/src"),
        PreparedSourcePackageRoots::from_entries(entries),
        &SourceFileKindRegistry::default(),
        ModuleRootTable::empty(),
    )
}

#[test]
fn source_package_for_file_chooses_the_deepest_matching_root() {
    let resolver = resolver_with_prepared_source_package_roots(&[
        ("outer", "/packages/outer"),
        ("inner", "/packages/outer/inner"),
    ]);

    let selected = resolver
        .source_package_for_file(std::path::Path::new("/packages/outer/inner/file.moth"))
        .expect("nested source-backed package file should have a boundary");

    assert_eq!(selected.0, "inner");
    assert_eq!(selected.1, std::path::Path::new("/packages/outer/inner"));
}

#[test]
fn source_package_for_file_breaks_equal_root_ties_by_prefix() {
    let resolver = resolver_with_prepared_source_package_roots(&[
        ("zeta", "/packages/shared"),
        ("alpha", "/packages/shared"),
    ]);

    let selected = resolver
        .source_package_for_file(std::path::Path::new("/packages/shared/file.moth"))
        .expect("shared source-backed package file should have a boundary");

    assert_eq!(selected.0, "alpha");
}

#[test]
fn source_package_logical_paths_use_the_deepest_matching_root() {
    let resolver = resolver_with_prepared_source_package_roots(&[
        ("outer", "/packages/outer"),
        ("inner", "/packages/outer/inner"),
    ]);

    let logical_path = resolver
        .logical_path_for_canonical_file(std::path::Path::new("/packages/outer/inner/file.moth"))
        .expect("nested source-backed package file should have a logical path");

    assert_eq!(logical_path, PathBuf::from("inner/file.moth"));
}

#[test]
fn logical_path_outside_roots_reports_portable_host_paths() {
    let h = TestHarness::new();
    let outside = Path::new("/moth-test-outside/back-slash.moth");

    let error = h
        .resolver
        .logical_path_for_canonical_file(outside)
        .expect_err("a file outside both configured roots must not gain a logical path");

    assert_eq!(error.host_path.as_deref(), Some(outside));
    assert_eq!(
        error.message(),
        format!(
            "Source file '{}' is outside both entry root '{}' and project root '{}'",
            portable_path_text(outside),
            portable_path_text(h.resolver.entry_root()),
            portable_path_text(&h.project_root),
        )
    );
}

#[cfg(unix)]
#[test]
fn unrecognized_resolved_source_kind_reports_the_canonical_target() {
    let mut h = TestHarness::new();
    fs::create_dir_all(h.project_root.join("src/pages/deep")).expect("target folder should exist");
    let target = h.project_root.join("src/pages/deep/back-slash.txt");
    fs::write(&target, "content").expect("target should be written");
    // A different relative depth keeps case validation from reporting the rename first, so the
    // resolution reaches the canonical source-kind check under test.
    let alias = h.project_root.join("src/pages/alias.moth");
    std::os::unix::fs::symlink(&target, &alias).expect("alias symlink should be created");
    let canonical_target = fs::canonicalize(&target).expect("target should canonicalize");
    let declaring_source = h.declaring_source();
    let path = h.make_path(&["pages", "alias"]);

    let error = h
        .resolver
        .resolve_dependency_to_source_file(
            path,
            &h.path_fork,
            &declaring_source,
            &mut h.string_table,
        )
        .expect_err("a canonical target whose extension names no source kind must fail");
    let DependencyPathResolutionError::Infrastructure(error) = error else {
        panic!("an unrecognized canonical target kind must stay on the infrastructure lane");
    };

    assert_eq!(error.kind, InfrastructureFailureKind::Filesystem);
    assert_eq!(error.host_path.as_deref(), Some(canonical_target.as_path()));
    assert_eq!(
        error.message(),
        format!(
            "Resolved dependency 'pages/alias' to '{}' but could not determine its source kind.",
            portable_path_text(&canonical_target)
        )
    );
}
