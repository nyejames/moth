//! Compiled package identity tests for SDK builds.
//!
//! WHAT: compares compiler-owned package identities when an SDK registration is installed in
//! different physical directories and checks that an in-tree installation has one compile owner.

use crate::builder::{
    BuildArtifacts, BuildContext, BuildRequest, BuilderDefinition, CompiledProject, Error,
    ErrorKind, ProjectBuilder, SourcePackage, build_project,
};
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};

/// Supplies only the mandatory `project_name` setting because the test builder registers no others.
const CONFIG_SOURCE: &str = "[in project_name:docs]\n";

/// The project's only page, importing `greet` from the `@builder/test/ui` package.
const PAGE_SOURCE: &str = "@builder/test/ui greet\nmessage = greet()\n";

/// The `@builder/test/ui` package's only module, exporting `greet`.
const UI_MODULE_SOURCE: &str = "$export\ngreet {  -> I32:\n    return 1\n}\n";

/// Records the compiler-owned package identities that `build` observes.
struct IdentityRecordingBuilder {
    ui_root: PathBuf,
    extra_package_root: Option<PathBuf>,
    observed_entry_count: Cell<usize>,
    observed_identities: RefCell<Vec<Option<StablePackageIdentity>>>,
}

impl IdentityRecordingBuilder {
    fn new(ui_root: &Path) -> Self {
        Self {
            ui_root: fs::canonicalize(ui_root).expect("package root should canonicalize"),
            extra_package_root: None,
            observed_entry_count: Cell::new(0),
            observed_identities: RefCell::default(),
        }
    }
}

impl ProjectBuilder for IdentityRecordingBuilder {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        let mut definition = BuilderDefinition::new("game")
            .source_package(SourcePackage::new("@builder/test/ui").from_dir(&self.ui_root));
        if let Some(root) = &self.extra_package_root {
            definition =
                definition.source_package(SourcePackage::new("@builder/other").from_dir(root));
        }
        definition.finish()
    }

    fn validate(&self, _: &CompiledProject) -> Result<(), Error> {
        Ok(())
    }

    fn build(
        &self,
        project: &CompiledProject,
        (): Self::Validated,
        _context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        let mut identities = Vec::new();
        let entries = project.compilation.entries();
        self.observed_entry_count.set(entries.len());
        for entry in entries {
            identities.push(entry.source_domain.cloned());
            for linked_module in entry.linked_modules {
                identities.push(linked_module.source_domain.cloned());
            }
        }
        *self.observed_identities.borrow_mut() = identities;
        Ok(BuildArtifacts::new())
    }
}

#[test]
fn compiled_package_identities_do_not_depend_on_package_install_directory() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path());
    let first_install = tempfile::tempdir().expect("should create first package directory");
    write_ui_package(first_install.path());
    let second_install = tempfile::tempdir().expect("should create second package directory");
    write_ui_package(second_install.path());

    let first = observe_package_identities(project_dir.path(), first_install.path());
    let second = observe_package_identities(project_dir.path(), second_install.path());

    assert!(
        first.iter().any(|identity| {
            matches!(identity, Some(identity) if identity.name() == "builder/test/ui")
        }),
        "the compiler-owned @builder/test/ui package identity should be observed: {first:?}"
    );
    assert_eq!(first, second);
}

#[test]
fn sdk_registered_source_package_has_one_owner_at_every_installation_path() {
    let outside = tempfile::tempdir().expect("should create an outside installation root");
    for relative_package_root in [None, Some("vendor/sdk_ui"), Some("builder/test/ui")] {
        let project = tempfile::tempdir().expect("should create project directory");
        write_project(project.path());
        fs::write(
            project.path().join("@entry.moth"),
            "@builder/test/ui/labels greet\nmessage = greet(1)\n",
        )
        .expect("should write a project entry that reaches the package route");

        let package_root = relative_package_root
            .map(|relative| project.path().join(relative))
            .unwrap_or_else(|| outside.path().to_path_buf());
        fs::create_dir_all(package_root.join("preview"))
            .expect("should create package directories");
        fs::write(
            package_root.join("@package.moth"),
            "\n\n$export @labels\ngreet {value I32  -> I32:\n    matched ~= 0\n    if value {\n        case 1: ~matched = 11\n        case 1: ~matched = 12\n        else: ~matched = 13\n    }\n    return matched\n}\n",
        )
        .expect("should write routed facade with one warning");
        for entry in ["@entry.moth", "preview/@entry.moth"] {
            fs::write(package_root.join(entry), "value = 1\n").expect("should write package entry");
        }

        let builder = IdentityRecordingBuilder::new(&package_root);
        let warnings = build_project(&builder, BuildRequest::new(project.path()))
            .expect("the package route should build")
            .into_warnings()
            .expect("should collect the completed compiler warnings");
        assert_eq!(warnings.len(), 1, "{relative_package_root:?}: {warnings:?}");
        assert!(
            warnings[0].starts_with("W|MOTH-RULE-0022|@package.moth|8:14|"),
            "{relative_package_root:?}: {warnings:?}",
        );
        assert_eq!(
            builder.observed_entry_count.get(),
            1,
            "{relative_package_root:?}"
        );
        assert_eq!(
            *builder.observed_identities.borrow(),
            [
                None,
                Some(StablePackageIdentity::source_package(
                    crate::builder_surface::PackageOrigin::Builder,
                    "builder/test/ui",
                )),
            ],
            "{relative_package_root:?}",
        );
    }
}

#[test]
fn sdk_registered_source_prefix_rejects_a_distinct_project_folder() {
    let project = tempfile::tempdir().expect("should create project directory");
    let outside = tempfile::tempdir().expect("should create package directory");
    write_project(project.path());
    write_ui_package(outside.path());
    let parent = project.path().join("builder/test");
    let lower = parent.join("ui");
    fs::create_dir_all(&lower).expect("should create a distinct local folder");

    let builder = IdentityRecordingBuilder::new(outside.path());
    let failure = build_project(&builder, BuildRequest::new(project.path()))
        .expect_err("a distinct folder at the registered prefix should collide");
    assert_eq!(failure.kind(), ErrorKind::Compilation);
    assert!(
        failure
            .messages()
            .iter()
            .any(|line| line.contains("MOTH-CONFIG-0001")),
        "{failure}"
    );

    let same_name_source = parent.join("ui.moth");
    fs::write(&same_name_source, "value #= 1\n").expect("should write a sibling source");
    let failure = build_project(&builder, BuildRequest::new(project.path()))
        .expect_err("the sibling name collision should take precedence at the same directory");
    assert_eq!(failure.kind(), ErrorKind::Compilation);
    assert!(
        failure.messages().first().is_some_and(|line| {
            line.contains("MOTH-CONFIG-0001")
                && line.contains("'ui.moth' and folder 'ui' share the same dependency name")
        }),
        "{failure}"
    );
    fs::remove_file(same_name_source)
        .expect("should remove the sibling source before the next probe");

    // Place the registered physical directory before its case-equivalent sibling in discovery
    // order. Skipping the self-match must leave the sibling's independent claim visible.
    let upper = parent.join("UI");
    match fs::create_dir(&upper) {
        Ok(()) => {
            write_ui_package(&upper);
            let builder = IdentityRecordingBuilder::new(&upper);
            let failure = build_project(&builder, BuildRequest::new(project.path()))
                .expect_err("an own-prefix installation must not hide a distinct case sibling");
            assert_eq!(failure.kind(), ErrorKind::Compilation);
            let listed_lower = fs::canonicalize(&lower).expect("should resolve the local folder");
            let listed_lower =
                crate::compiler_frontend::utilities::portable_path_display::portable_path_text(
                    listed_lower,
                );
            assert!(
                failure.messages().iter().any(|line| {
                    line.contains("MOTH-CONFIG-0001") && line.contains(&listed_lower)
                }),
                "{failure}"
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => panic!("could not create the case-distinct test folder: {error}"),
    }
}

#[test]
fn sdk_registered_source_prefix_rejects_a_distinct_folder_under_another_package() {
    let project = tempfile::tempdir().expect("should create project directory");
    let outside = tempfile::tempdir().expect("should create package directory");
    write_project(project.path());
    write_ui_package(outside.path());

    let package_ancestor = project.path().join("builder");
    let distinct_folder = package_ancestor.join("test/ui");
    fs::create_dir_all(&distinct_folder).expect("should create the distinct folder");
    write_ui_package(&package_ancestor);

    let mut builder = IdentityRecordingBuilder::new(outside.path());
    builder.extra_package_root = Some(package_ancestor);
    let failure = build_project(&builder, BuildRequest::new(project.path()))
        .expect_err("the distinct folder still claims the outside package prefix");
    assert_eq!(failure.kind(), ErrorKind::Compilation);
    let distinct_folder =
        fs::canonicalize(distinct_folder).expect("should resolve the local folder");
    let distinct_folder =
        crate::compiler_frontend::utilities::portable_path_display::portable_path_text(
            distinct_folder,
        );
    assert!(
        failure
            .messages()
            .iter()
            .any(|line| { line.contains("MOTH-CONFIG-0001") && line.contains(&distinct_folder) }),
        "{failure}"
    );
}

#[cfg(unix)]
#[test]
fn sdk_registered_source_package_alias_preserves_first_project_error() {
    let project = tempfile::tempdir().expect("should create project directory");
    write_project(project.path());
    let package = project.path().join("aaa");
    fs::create_dir(&package).expect("should create the package directory");
    write_ui_package(&package);
    for (directory, name) in [
        ("bbb/sub", "@WrongSibling.moth"),
        ("zzz/one/late", "@WrongAlias.moth"),
    ] {
        let directory = project.path().join(directory);
        fs::create_dir_all(&directory).expect("should create the project directory");
        fs::write(directory.join(name), "").expect("should create an invalid root marker");
    }

    std::os::unix::fs::symlink("zzz/one/late", project.path().join("_early"))
        .expect("an excluded alias must not influence first-error order");
    let builder = IdentityRecordingBuilder::new(&package);
    let failure = build_project(&builder, BuildRequest::new(project.path()))
        .expect_err("the shallower directory should be visited first");
    assert_eq!(failure.kind(), ErrorKind::Compilation);
    assert!(
        failure.messages().first().is_some_and(|line| {
            line.contains("MOTH-CONFIG-0001") && line.contains("@WrongSibling.moth")
        }),
        "{failure}"
    );

    // Traversal reaches the same project-owned directory through this earlier authored edge.
    std::os::unix::fs::symlink("../zzz/one/late", package.join("early"))
        .expect("should create an ordinary alias to a project directory");
    let failure = build_project(&builder, BuildRequest::new(project.path()))
        .expect_err("the earlier alias should determine which project error is reported");
    assert_eq!(failure.kind(), ErrorKind::Compilation);
    assert!(
        failure.messages().first().is_some_and(|line| {
            line.contains("MOTH-CONFIG-0001") && line.contains("@WrongAlias.moth")
        }),
        "{failure}"
    );
}

/// Builds `project_root` with `ui_root` installed as `@builder/test/ui` and returns compiler-owned identities
/// in entry order, with each entry preceding its linked modules.
fn observe_package_identities(
    project_root: &Path,
    ui_root: &Path,
) -> Vec<Option<StablePackageIdentity>> {
    let builder = IdentityRecordingBuilder::new(ui_root);
    build_project(&builder, BuildRequest::new(project_root)).expect("project should build");
    builder.observed_identities.into_inner()
}

/// Writes a project whose only page imports `greet` from `@builder/test/ui`.
fn write_project(project_root: &Path) {
    let src_dir = project_root.to_path_buf();
    fs::create_dir_all(&src_dir).expect("should create source directory");
    fs::write(project_root.join("@config.moth"), CONFIG_SOURCE).expect("should write config");
    fs::write(src_dir.join("@entry.moth"), PAGE_SOURCE).expect("should write page");
}

/// Writes a `@builder/test/ui` package root whose only module publishes `greet` through its support facade.
fn write_ui_package(package_root: &Path) {
    fs::write(package_root.join("@package.moth"), UI_MODULE_SOURCE)
        .expect("should write package module");
}
