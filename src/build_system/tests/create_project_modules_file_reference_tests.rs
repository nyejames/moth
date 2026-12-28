use super::super::file_reference_resolution::{
    FileReferenceResolver, SingleFileReferenceResolver, SingleFileResolvedReference,
    stable_case_mismatch,
};
use super::super::resource_inputs::ResourceInputRegistry;
use super::super::source_loading::SelectedSourceTextMap;
use super::super::source_tree_index::{SourceTreeIndex, SourceTreeProjectContext};
use crate::builder_surface::SourcePackageRegistry;
use crate::builder_surface::external_import_providers::registry::ExternalImportProviderRegistry;
use crate::builder_surface::package_metadata::PackageSetMembership;
use crate::builder_surface::{PackageOrigin, SourceFileKindRegistry};
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    InvalidCompileTimePathCode, InvalidCompileTimePathView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_resolved_failure_for_test;
use crate::compiler_frontend::paths::file_references::{
    PreparedFileReference, PreparedFileReferenceClass, ResolvedFileReferenceFailure,
    ResolvedFileReferenceOutcome,
};
use crate::compiler_frontend::paths::file_selection::{FileSelection, FileView, FileViewSet};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxTable;
use crate::compiler_frontend::paths::resource_identity::StableResourceOwnerId;
use crate::compiler_frontend::semantic_identity::{ModuleRootRole, StablePackageIdentity};
use crate::compiler_frontend::source::{LocalSpan, SourceDatabase, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::parse_support::{CONTENT_FILE, URL_FILE, url_source};
use crate::projects::settings::Config;

use std::fs;

impl SingleFileReferenceResolver<'_> {
    fn resolve_one(
        &mut self,
        source: &std::path::Path,
        syntax: &PathSyntaxTable,
        reference: &PreparedFileReference,
        strings: &mut StringTable,
        paths: &mut PathInternerFork,
    ) -> Result<
        SingleFileResolvedReference,
        crate::compiler_frontend::compiler_errors::InfrastructureFailure,
    > {
        let selected =
            self.select_source(syntax, std::slice::from_ref(reference), strings, paths)?;
        let [resolved] = self
            .load_source(source, selected)?
            .try_into()
            .expect("one outcome per occurrence");
        Ok(resolved)
    }
}

fn invalid_path_reason(
    failure: ResolvedFileReferenceFailure,
) -> Option<InvalidCompileTimePathCode> {
    let compact = compact_resolved_failure_for_test(failure);
    compact
        .views()
        .next()?
        .family_view::<InvalidCompileTimePathView>()
        .map(|facts| facts.reason)
}

fn has_invalid_path_reason<Content>(
    outcome: ResolvedFileReferenceOutcome<Content>,
    expected: InvalidCompileTimePathCode,
) -> bool {
    match outcome {
        ResolvedFileReferenceOutcome::Diagnostic(diagnostic) => {
            invalid_path_reason(diagnostic) == Some(expected)
        }
        _ => false,
    }
}

#[cfg(unix)]
#[test]
fn directory_file_values_respect_registered_package_and_library_boundaries_and_resource_roots() {
    use super::super::source_tree_index::ProjectSourcePackageFacts;
    use crate::build_system::package_libraries::validate_package_libraries;
    use crate::compiler_frontend::source_packages::root_file::PreparedSourcePackageRoots;
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let project = fs::canonicalize(temp.path()).expect("project root should canonicalize");
    let package = project.join("vendor/sdk_ui");
    fs::create_dir_all(&package).expect("package directory should be created");
    fs::write(project.join("@entry.moth"), "").expect("entry root should be created");
    fs::write(package.join("@package.moth"), "").expect("package facade should be created");
    fs::write(package.join("notes.mtf"), "package content").expect("content should be created");
    symlink("vendor/sdk_ui", project.join("alias")).expect("package directory alias");
    fs::create_dir(project.join("raw")).unwrap();
    fs::write(project.join("raw/@resources.moth"), "").unwrap();
    fs::write(project.join("raw/example.mtf"), "[").unwrap();
    symlink("raw", project.join("raw-alias")).unwrap();
    symlink("raw/example.mtf", project.join("alias.mtf")).unwrap();
    fs::create_dir_all(project.join("physical/installed")).expect("library directory");
    fs::write(
        project.join("physical/installed/notes.mtf"),
        "library content",
    )
    .expect("library content");
    symlink("physical/installed", project.join("local_library")).expect("configured library alias");
    symlink("physical/installed", project.join("sneak")).expect("another alias into the library");
    symlink("physical", project.join("sneak_parent")).expect("alias to a library ancestor");
    symlink(
        "physical/installed/notes.mtf/subdir",
        project.join("blocked-library"),
    )
    .expect("alias through a file inside the library");
    fs::create_dir_all(project.join("target/installed")).unwrap();
    fs::write(project.join("target/installed/notes.mtf"), "").unwrap();
    // A library denial wins even outside the resource scope or inside a tool directory.
    for (parent, alias) in [
        ("physical", "alternate-library"),
        ("physical", "raw/alternate-library"),
        ("target", "raw/tool-library"),
    ] {
        let directory = project.join(parent);
        let library = if directory.join("INSTALLED").is_dir() {
            "INSTALLED"
        } else {
            "installed"
        };
        symlink(
            directory.join(library).join("notes.mtf/subdir"),
            project.join(alias),
        )
        .expect("alias to the blocked library path");
    }
    symlink(
        "physical/uncreated/nested/notes.mtf",
        project.join("dangling.mtf"),
    )
    .expect("alias through a missing library boundary");
    let packages = PreparedSourcePackageRoots::from_entries([(
        "builder/test/ui".to_owned(),
        package.clone(),
        package.join("@package.moth"),
    )]);
    let mut config = Config::new(project.clone());
    config.validated_package_libraries = validate_package_libraries(
        &project,
        Some(&[
            "local_library".to_owned(),
            "physical/uncreated/nested".to_owned(),
            "target/installed".to_owned(),
        ]),
        None,
        None,
        &mut StringTable::new(),
    )
    .expect("package library roots should validate");
    let index = SourceTreeIndex::discover(
        project.clone(),
        SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &config,
        ProjectSourcePackageFacts::Prepared(&packages),
        &SourceFileKindRegistry::default(),
        &ExternalImportProviderRegistry::default(),
        &mut StringTable::new(),
    )
    .expect("project source tree should build");
    let consumer_module = index
        .module_identities()
        .module_id_for_directory(&project)
        .expect("project entry should have a module");

    let mut resources = ResourceInputRegistry::new();
    let source_files = SourceDatabase::empty();
    let mut source_texts = SelectedSourceTextMap::default();
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let mut discovered_content_sources = Vec::new();
    let mut resolver = FileReferenceResolver::new(&index, &mut resources);
    let module_boundary = InvalidCompileTimePathCode::EscapesModuleBoundary;
    let library_boundary = InvalidCompileTimePathCode::PackageLibraryPath;
    for (path, class, expected) in [
        ("vendor/sdk_ui/notes.mtf", CONTENT_FILE, module_boundary),
        (
            "raw/example.mtf",
            CONTENT_FILE,
            InvalidCompileTimePathCode::SharedResourceContent,
        ),
        ("raw-alias/example.mtf", URL_FILE, module_boundary),
        ("raw-alias/EXAMPLE.mtf", CONTENT_FILE, module_boundary),
        ("alias.mtf", CONTENT_FILE, module_boundary),
        ("alias/notes.mtf", CONTENT_FILE, module_boundary),
        ("alias/missing.svg", URL_FILE, module_boundary),
        ("local_library/notes.mtf", CONTENT_FILE, library_boundary),
        ("sneak/notes.mtf", CONTENT_FILE, library_boundary),
        ("sneak/NOTES.mtf", CONTENT_FILE, library_boundary),
        (
            "sneak_parent/installed/NOTES.mtf",
            CONTENT_FILE,
            library_boundary,
        ),
        ("sneak/missing.svg", URL_FILE, library_boundary),
        ("blocked-library/logo.svg", URL_FILE, library_boundary),
        ("alternate-library/logo.svg", URL_FILE, library_boundary),
        ("raw/alternate-library/logo.svg", URL_FILE, library_boundary),
        ("raw/tool-library/logo.svg", URL_FILE, library_boundary),
        ("physical/installed/missing.svg", URL_FILE, library_boundary),
        ("dangling.mtf", CONTENT_FILE, library_boundary),
    ] {
        let path_id = path_fork
            .try_intern_portable_path(path, &mut strings)
            .expect("test path should fit");
        let source = SourceId::COMPILATION_ROOT;
        let span = LocalSpan::source_start();
        let path_syntax_id = path_syntax
            .try_push_for_source(path_id, source, span)
            .expect("test path syntax should fit");
        let reference = PreparedFileReference {
            span: SourceSpan::new(source, span),
            source_file: source,
            path_syntax: path_syntax_id,
            class,
        };
        let resolved = resolver
            .resolve(
                consumer_module,
                ModuleRootRole::Entry,
                &path_syntax,
                &reference,
                &source_files,
                &mut source_texts,
                &mut strings,
                &mut path_fork,
                &mut discovered_content_sources,
            )
            .expect("a package boundary must produce an authored diagnostic");
        assert!(
            has_invalid_path_reason(resolved.outcome, expected),
            "expected a package-boundary rejection for {path}"
        );
    }
    assert!(discovered_content_sources.is_empty());
    assert!(resources.records().is_empty());
    assert!(resources.missing_watch_interests().is_empty());
}

#[test]
fn resource_root_scope_precedes_local_lookup_in_both_role_orders() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("blog/Δata")).unwrap();
    fs::create_dir(root.join("Δata")).unwrap();
    for file in [
        "@entry.moth",
        "Δata/@resources.moth",
        "Δata/logo.svg",
        "blog/@mod.moth",
        "blog/@package.moth",
        "blog/Δata/logo.svg",
        "blog/Δata/missing.svg",
    ] {
        fs::write(root.join(file), "").unwrap();
    }
    let mut strings = StringTable::new();
    let index = SourceTreeIndex::discover(
        root.clone(),
        SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &Config::new(root.clone()),
        &SourcePackageRegistry::default(),
        &SourceFileKindRegistry::default(),
        &ExternalImportProviderRegistry::default(),
        &mut strings,
    )
    .unwrap();
    let consumer = index
        .module_identities()
        .module_id_for_directory(&root.join("blog"))
        .unwrap();
    let mut paths = PathInternerFork::empty();
    let mut syntax = PathSyntaxTable::new();
    let files = SourceDatabase::empty();
    let mut texts = SelectedSourceTextMap::default();
    for roles in [
        [
            ModuleRootRole::Support,
            ModuleRootRole::Normal,
            ModuleRootRole::Shared,
        ],
        [
            ModuleRootRole::Normal,
            ModuleRootRole::Shared,
            ModuleRootRole::Support,
        ],
    ] {
        let mut resources = ResourceInputRegistry::new();
        let mut resolver = FileReferenceResolver::new(&index, &mut resources);
        for role in roles {
            for (authored, expected) in [
                ("Δata/logo.svg", None),
                (
                    "Δata/missing.svg",
                    Some(InvalidCompileTimePathCode::MissingTarget),
                ),
                (
                    "δata/logo.svg",
                    Some(InvalidCompileTimePathCode::CaseMismatch),
                ),
            ] {
                let reference =
                    prepared_reference(authored, URL_FILE, &mut syntax, &mut strings, &mut paths);
                let outcome = resolver
                    .resolve(
                        consumer,
                        role,
                        &syntax,
                        &reference,
                        &files,
                        &mut texts,
                        &mut strings,
                        &mut paths,
                        &mut Vec::new(),
                    )
                    .unwrap()
                    .outcome;
                if role != ModuleRootRole::Normal {
                    assert!(
                        has_invalid_path_reason(
                            outcome,
                            InvalidCompileTimePathCode::EscapesModuleBoundary
                        ),
                        "{role:?}: {authored}"
                    );
                } else if let Some(expected) = expected {
                    assert!(has_invalid_path_reason(outcome, expected), "{authored}");
                } else {
                    assert!(matches!(
                        outcome,
                        ResolvedFileReferenceOutcome::Files(members)
                            if members[0].owner_relative_path.as_str() == "logo.svg"
                                && members[0].scoped_owner.is_some()
                    ));
                }
            }
        }
        assert_eq!(resources.records().len(), 1);
        assert_eq!(resources.missing_watch_interests().len(), 1);
        assert_eq!(
            resources.missing_watch_interests()[0].canonical_path(),
            root.join("Δata/missing.svg")
        );
    }
}

#[test]
fn resource_root_access_table_applies_before_patterns_and_preserves_local_content() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    for directory in [
        "examples/views",
        "paired",
        "entry_only",
        "support_only",
        "configured",
        "empty",
    ] {
        fs::create_dir_all(root.join(directory)).unwrap();
    }
    for path in [
        "@entry.moth",
        "examples/@resources.moth",
        "empty/@resources.moth",
        "paired/@resources.moth",
        "paired/@mod.moth",
        "entry_only/@resources.moth",
        "entry_only/@entry.moth",
        "support_only/@resources.moth",
        "support_only/@package.moth",
        "configured/@resources.moth",
        "configured/@config.moth",
    ] {
        fs::write(root.join(path), "").unwrap();
    }
    const CARD: &str = "[$html:[@missing symbol]]";
    fs::write(root.join("examples/views/card.mtf"), CARD).unwrap();
    fs::write(root.join("examples/broken.moth"), "{").unwrap();
    fs::write(root.join("examples/views/readme.md"), "# Example").unwrap();
    fs::write(root.join("examples/image.bin"), [0xff, 0x02]).unwrap();
    fs::write(root.join("examples/header.bin"), b"valid bytes").unwrap();
    fs::write(root.join("paired/card.mtf"), CARD).unwrap();
    fs::write(root.join("paired/logo.svg"), "logo").unwrap();
    fs::write(root.join("configured/logo.svg"), "logo").unwrap();

    let mut strings = StringTable::new();
    let index = SourceTreeIndex::discover(
        root.clone(),
        SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &Config::new(root.clone()),
        &SourcePackageRegistry::default(),
        &SourceFileKindRegistry::default(),
        &ExternalImportProviderRegistry::default(),
        &mut strings,
    )
    .unwrap();
    let module_for = |directory| {
        index
            .module_identities()
            .module_id_for_directory(&root.join(directory))
            .unwrap()
    };
    let parent = module_for("");
    let paired = module_for("paired");
    let paired_owner = StableResourceOwnerId::Module(
        index
            .module_identities()
            .record(paired)
            .stable_origin()
            .clone(),
    );
    let files = SourceDatabase::from_ordered_registration_index(
        &index.source_registration_index(),
        &root.join("@entry.moth"),
        None,
        &mut strings,
    )
    .unwrap();
    let mut resources = ResourceInputRegistry::new();
    let mut paths = PathInternerFork::empty();
    let mut syntax = PathSyntaxTable::new();
    let mut texts = SelectedSourceTextMap::default();
    let mut content_sources = Vec::new();
    let mut resolver = FileReferenceResolver::new(&index, &mut resources);
    let mut resolve = |consumer, authored: &str, class| {
        let reference = prepared_reference(authored, class, &mut syntax, &mut strings, &mut paths);
        resolver
            .resolve(
                consumer,
                ModuleRootRole::Normal,
                &syntax,
                &reference,
                &files,
                &mut texts,
                &mut strings,
                &mut paths,
                &mut content_sources,
            )
            .unwrap()
            .outcome
    };
    let metadata = FileSelection::Record(FileViewSet::default());
    let utf8 = FileSelection::Direct(FileView::Utf8);
    let mut mixed = FileViewSet::single(FileView::Url);
    mixed.insert(FileView::Content);

    for directory in ["paired", "entry_only", "support_only", "configured"] {
        for extension in ["moth", "mtf", "md"] {
            let pattern = format!("{directory}/*.{extension}");
            assert!(
                has_invalid_path_reason(
                    resolve(
                        parent,
                        &pattern,
                        PreparedFileReferenceClass::Files(metadata)
                    ),
                    InvalidCompileTimePathCode::ProtectedResourceSource,
                ),
                "{pattern}"
            );
        }
    }
    for (authored, class, reason) in [
        (
            "paired/card.mtf",
            PreparedFileReferenceClass::File(metadata),
            InvalidCompileTimePathCode::ProtectedResourceSource,
        ),
        (
            "configured/@config.moth",
            URL_FILE,
            InvalidCompileTimePathCode::ReservedConfigFile,
        ),
        (
            "examples/@resources.moth",
            URL_FILE,
            InvalidCompileTimePathCode::ReservedResourceMarker,
        ),
        (
            "examples/views/card.mtf",
            PreparedFileReferenceClass::File(FileSelection::Record(mixed)),
            InvalidCompileTimePathCode::SharedResourceContent,
        ),
        (
            "examples/missing/*.svg",
            PreparedFileReferenceClass::Files(FileSelection::Record(mixed)),
            InvalidCompileTimePathCode::SharedResourceContent,
        ),
        (
            "examples/missing/one.svg",
            URL_FILE,
            InvalidCompileTimePathCode::MissingTarget,
        ),
    ] {
        assert!(
            has_invalid_path_reason(resolve(parent, authored, class), reason),
            "{authored}"
        );
    }

    let ResolvedFileReferenceOutcome::Files(samples) = resolve(
        parent,
        "examples/*.moth",
        PreparedFileReferenceClass::Files(utf8),
    ) else {
        panic!("raw pattern should select its sample, not the marker")
    };
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].owner_relative_path.as_str(), "broken.moth");
    assert_eq!(samples[0].snapshot.as_ref().unwrap().as_bytes(), b"{");
    assert!(matches!(
        resolve(parent, "empty/*.moth", PreparedFileReferenceClass::Files(utf8)),
        ResolvedFileReferenceOutcome::Files(members) if members.is_empty()
    ));
    for (path, relative, bytes) in [
        ("examples/views/card.mtf", "views/card.mtf", CARD.as_bytes()),
        ("examples/views/readme.md", "views/readme.md", b"# Example"),
    ] {
        let ResolvedFileReferenceOutcome::Files(members) =
            resolve(parent, path, PreparedFileReferenceClass::File(utf8))
        else {
            panic!("raw text should resolve: {path}")
        };
        assert_eq!(members[0].owner_relative_path.as_str(), relative);
        assert_eq!(members[0].snapshot.as_ref().unwrap().as_bytes(), bytes);
        assert!(members[0].content.is_none());
        assert!(members[0].scoped_owner.is_none());
    }

    // A scoped URL retains the selected owner, not the consumer's module identity.
    for (path, expected_directory) in [
        ("examples/views/card.mtf", "examples"),
        ("configured/logo.svg", "configured"),
    ] {
        let ResolvedFileReferenceOutcome::Files(members) = resolve(parent, path, URL_FILE) else {
            panic!("shared download should resolve: {path}")
        };
        assert!(matches!(
            members[0].scoped_owner.as_deref(),
            Some(StableResourceOwnerId::ResourceRoot { package, directory })
                if package == index.stable_package_identity() && directory == expected_directory
        ));
    }
    let ResolvedFileReferenceOutcome::Files(members) = resolve(parent, "paired/logo.svg", URL_FILE)
    else {
        panic!("paired asset download should resolve")
    };
    assert_eq!(members[0].scoped_owner.as_deref(), Some(&paired_owner));

    let ResolvedFileReferenceOutcome::Files(members) = resolve(paired, "card.mtf", CONTENT_FILE)
    else {
        panic!("local paired content must retain semantic admission")
    };
    assert_eq!(
        members[0].content,
        files
            .get_by_canonical_path(&root.join("paired/card.mtf"))
            .map(|source| source.id)
    );
    assert!(matches!(
        resolve(
            paired,
            "missing/*.moth",
            PreparedFileReferenceClass::Files(metadata)
        ),
        ResolvedFileReferenceOutcome::Diagnostic(
            ResolvedFileReferenceFailure::MothTargetHasNoValue { .. }
        )
    ));

    let ResolvedFileReferenceOutcome::Files(members) = resolve(
        parent,
        "examples/image.bin",
        PreparedFileReferenceClass::File(metadata),
    ) else {
        panic!("binary metadata does not require decoding")
    };
    assert_eq!(members[0].owner_relative_path.as_str(), "image.bin");
    assert!(members[0].snapshot.is_none());
    let ResolvedFileReferenceOutcome::Files(members) = resolve(
        parent,
        "examples/image.bin",
        PreparedFileReferenceClass::File(FileSelection::Direct(FileView::Bytes)),
    ) else {
        panic!("binary bytes should resolve")
    };
    assert_eq!(
        members[0].snapshot.as_ref().unwrap().as_bytes(),
        &[0xff, 0x02]
    );
    let mut mixed = FileViewSet::single(FileView::Bytes);
    mixed.insert(FileView::Utf8);
    assert!(has_invalid_path_reason(
        resolve(
            parent,
            "examples/*.bin",
            PreparedFileReferenceClass::Files(FileSelection::Record(mixed))
        ),
        InvalidCompileTimePathCode::InvalidUtf8,
    ));

    assert_eq!(content_sources.len(), 1);
    assert_eq!(resources.missing_watch_interests().len(), 1);
    assert_eq!(
        resources.missing_watch_interests()[0].canonical_path(),
        root.join("examples/missing")
    );
}

#[cfg(unix)]
#[test]
fn resource_root_checks_canonical_aliases_and_boundaries_without_publishing_denied_inputs() {
    use std::os::unix::fs::symlink;
    use std::sync::Arc;

    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    for directory in [
        "raw/raw_child",
        "raw/bridges",
        "raw/_generated",
        "raw/semantic_child",
        "raw/_hidden",
        "raw/target",
        "raw/assets",
        "paired",
        "configured",
    ] {
        fs::create_dir_all(root.join(directory)).unwrap();
    }
    for file in [
        "@entry.moth",
        "raw/@resources.moth",
        "raw/raw_child/@resources.moth",
        "raw/raw_child/picture.svg",
        "raw/semantic_child/@entry.moth",
        "raw/_hidden/picture.svg",
        "raw/target/picture.svg",
        "raw/assets/picture.svg",
        "raw/_generated/picture.svg",
        "paired/@resources.moth",
        "paired/facade.txt",
        "paired/notes.md",
        "configured/@resources.moth",
        "configured/bootstrap.txt",
        "parent.svg",
    ] {
        fs::write(root.join(file), "").unwrap();
    }
    fs::write(outside.path().join("picture.svg"), "").unwrap();
    for (target, alias) in [
        ("@resources.moth", "raw/marker.svg"),
        ("picture.svg", "raw/assets/second.svg"),
        ("_hidden", "raw/hidden-alias"),
        ("target", "raw/tool-alias"),
        ("raw_child", "raw/child-alias"),
        ("raw_child/picture.svg/..", "raw/blocked-alias"),
        ("../raw_child/bounce.svg", "raw/bridges/bridge.svg"),
        ("_hidden/../assets/picture.svg", "raw/hidden-hop.svg"),
        ("_hidden/../assets/missing.svg", "raw/missing-hop.svg"),
        ("_generated", "raw/output-alias"),
        ("raw_child/missing.svg", "raw/dangling-child.svg"),
        ("missing/nested/@resources.moth", "raw/dangling-marker.svg"),
        ("../parent.svg", "raw/escape.svg"),
        ("facade.txt", "paired/@mod.moth"),
        ("notes.md", "paired/notes.svg"),
        ("not_here/private.mtf", "paired/dangling.svg"),
        ("bootstrap.txt", "configured/@config.moth"),
        ("bootstrap.txt", "configured/config.svg"),
    ] {
        symlink(target, root.join(alias)).unwrap();
    }
    symlink(outside.path(), root.join("raw/external")).unwrap();
    // This alias first crosses another owner, then links back to the shared root.
    symlink(
        "../assets/picture.svg",
        root.join("raw/raw_child/bounce.svg"),
    )
    .unwrap();

    use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
    let mut strings = StringTable::new();
    let mut config = Config::new(root.clone());
    config.output_roots.dev_output = Some("raw/_generated".to_owned());
    let settings = crate::build_system::project_config::validate_directory_output_settings(
        &config,
        &mut DiagnosticStringBuilder::new(&mut strings),
    )
    .unwrap();
    let index = SourceTreeIndex::discover(
        root.clone(),
        SourceTreeProjectContext {
            validated_output_settings: Some(&settings),
            config_source: None,
        },
        &config,
        &SourcePackageRegistry::default(),
        &SourceFileKindRegistry::default(),
        &ExternalImportProviderRegistry::default(),
        &mut strings,
    )
    .unwrap();
    let parent = index
        .module_identities()
        .module_id_for_directory(&root)
        .unwrap();
    let paired = index
        .module_identities()
        .module_id_for_directory(&root.join("paired"))
        .unwrap();
    let mut paths = PathInternerFork::empty();
    let mut syntax = PathSyntaxTable::new();
    let mut texts = SelectedSourceTextMap::default();
    let files = SourceDatabase::empty();

    // Same physical cache key, different permissions. Neither ordering may share a verdict.
    for consumers in [[paired, parent], [parent, paired]] {
        let mut resources = ResourceInputRegistry::new();
        let mut resolver = FileReferenceResolver::new(&index, &mut resources);
        let mut resolve = |consumer, authored, class| {
            let reference =
                prepared_reference(authored, class, &mut syntax, &mut strings, &mut paths);
            resolver
                .resolve(
                    consumer,
                    ModuleRootRole::Entry,
                    &syntax,
                    &reference,
                    &files,
                    &mut texts,
                    &mut strings,
                    &mut paths,
                    &mut Vec::new(),
                )
                .unwrap()
                .outcome
        };
        for consumer in consumers {
            if consumer == paired {
                assert!(matches!(
                    resolve(consumer, "notes.svg", URL_FILE),
                    ResolvedFileReferenceOutcome::Files(members) if members[0].scoped_owner.is_none()
                ));
            } else {
                assert!(has_invalid_path_reason(
                    resolve(consumer, "paired/notes.svg", URL_FILE),
                    InvalidCompileTimePathCode::ProtectedResourceSource,
                ));
            }
        }

        use InvalidCompileTimePathCode as Code;
        for (path, reason) in [
            ("raw/_hidden/picture.svg", Code::HiddenPath),
            ("raw/hidden-alias/PICTURE.svg", Code::HiddenPath),
            ("raw/tool-alias/PICTURE.svg", Code::ExcludedDirectory),
            ("raw/raw_child/picture.svg", Code::EscapesModuleBoundary),
            (
                "raw/semantic_child/missing.svg",
                Code::EscapesModuleBoundary,
            ),
            ("raw/child-alias/bounce.svg", Code::EscapesModuleBoundary),
            ("raw/blocked-alias/logo.svg", Code::EscapesModuleBoundary),
            ("raw/bridges/bridge.svg", Code::EscapesModuleBoundary),
            ("raw/hidden-hop.svg", Code::HiddenPath),
            ("raw/missing-hop.svg", Code::HiddenPath),
            ("raw/_generated/picture.svg", Code::HiddenPath),
            ("raw/_generated/missing.svg", Code::HiddenPath),
            ("raw/output-alias/picture.svg", Code::HiddenPath),
            ("raw/output-alias/missing.svg", Code::HiddenPath),
            ("raw/dangling-child.svg", Code::EscapesModuleBoundary),
            ("raw/marker.svg", Code::ReservedResourceMarker),
            ("raw/dangling-marker.svg", Code::ReservedResourceMarker),
            ("raw/escape.svg", Code::EscapesModuleBoundary),
            ("raw/external/PICTURE.svg", Code::EscapesSymlink),
            ("configured/config.svg", Code::ReservedConfigFile),
            ("paired/facade.txt", Code::ProtectedResourceSource),
            ("paired/dangling.svg", Code::ProtectedResourceSource),
        ] {
            assert!(
                has_invalid_path_reason(resolve(parent, path, URL_FILE), reason),
                "{path}"
            );
        }
        assert!(has_invalid_path_reason(
            resolve(
                parent,
                "raw/*.svg",
                PreparedFileReferenceClass::Files(FileSelection::Direct(FileView::Url))
            ),
            Code::EscapesModuleBoundary,
        ));

        assert!(has_invalid_path_reason(
            resolve(
                parent,
                "raw/bridges/*.svg",
                PreparedFileReferenceClass::Files(FileSelection::Direct(FileView::Url))
            ),
            Code::EscapesModuleBoundary,
        ));
        let ResolvedFileReferenceOutcome::Files(members) = resolve(
            parent,
            "raw/assets/*.svg",
            PreparedFileReferenceClass::Files(FileSelection::Direct(FileView::Url)),
        ) else {
            panic!("an ordinary in-owner alias should remain selectable")
        };
        let [picture, alias] = members.as_slice() else {
            panic!("picture and alias must both be selected")
        };
        assert_eq!(picture.owner_relative_path.as_str(), "assets/picture.svg");
        assert_eq!(alias.owner_relative_path.as_str(), "assets/second.svg");
        assert_eq!(picture.resource, alias.resource);
        assert!(Arc::ptr_eq(
            picture.scoped_owner.as_ref().unwrap(),
            alias.scoped_owner.as_ref().unwrap()
        ));
        assert_eq!(resources.records().len(), 2);
        assert!(resources.missing_watch_interests().is_empty());
    }
}

fn prepared_reference(
    authored: &str,
    class: PreparedFileReferenceClass,
    syntax: &mut PathSyntaxTable,
    strings: &mut StringTable,
    paths: &mut PathInternerFork,
) -> PreparedFileReference {
    let source = SourceId::COMPILATION_ROOT;
    let span = LocalSpan::source_start();
    let path = paths.try_intern_portable_path(authored, strings).unwrap();
    PreparedFileReference {
        source_file: source,
        span: SourceSpan::new(source, span),
        path_syntax: syntax.try_push_for_source(path, source, span).unwrap(),
        class,
    }
}

#[test]
fn case_mismatch_evidence_is_sorted_and_unicode_lowercased() {
    let mut ambiguous = vec!["data".to_owned(), "Data".to_owned()];
    assert_eq!(
        stable_case_mismatch("DATA", &mut ambiguous),
        Some("Data".to_owned())
    );

    let mut unicode = vec!["Éclair".to_owned()];
    assert_eq!(
        stable_case_mismatch("éCLAIR", &mut unicode),
        Some("Éclair".to_owned())
    );
}

#[test]
fn synthetic_physical_resolution_cache_reuses_settled_outcome() {
    let temp = tempfile::tempdir().expect("test root should be created");
    let resource_directory = temp.path().join("assets");
    fs::create_dir_all(&resource_directory).expect("resource directory should be created");
    let resource_path = resource_directory.join("logo.svg");
    fs::write(&resource_path, "resource").expect("resource should be created");

    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut resource_inputs = ResourceInputRegistry::new();
    let canonical_root = fs::canonicalize(temp.path()).expect("test root should canonicalize");
    let mut resolver = SingleFileReferenceResolver::new(
        canonical_root.clone(),
        &source_file_kinds,
        &mut resource_inputs,
    );
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let path = path_fork
        .try_intern_portable_path("assets/logo.svg", &mut strings)
        .expect("test path fits");
    let path_syntax_id = path_syntax
        .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
        .expect("test path syntax row should fit");
    let reference = PreparedFileReference {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        source_file: SourceId::COMPILATION_ROOT,
        path_syntax: path_syntax_id,
        class: URL_FILE,
    };

    let owner = canonical_root.join("main.moth");
    let first = resolver
        .resolve_one(
            &owner,
            &path_syntax,
            &reference,
            &mut strings,
            &mut path_fork,
        )
        .expect("first resource reference should resolve");
    let second = resolver
        .resolve_one(
            &owner,
            &path_syntax,
            &reference,
            &mut strings,
            &mut path_fork,
        )
        .expect("repeated resource reference should resolve");

    assert!(
        matches!(first.outcome, ResolvedFileReferenceOutcome::Files(_)),
        "first outcome: {:?}",
        first.outcome
    );
    assert!(matches!(
        second.outcome,
        ResolvedFileReferenceOutcome::Files(_)
    ));
    assert_eq!(resource_inputs.records().len(), 1);
}

#[test]
fn synthetic_lexical_root_uses_physical_root_for_targets_and_boundaries() {
    let temp = tempfile::tempdir().expect("test root should be created");
    let canonical_root = fs::canonicalize(temp.path()).expect("root should canonicalize");
    // On Windows this deliberately removes the canonical verbatim prefix, as an in-memory
    // display name may use the ordinary spelling. Other hosts exercise the same ownership path.
    let root = crate::compiler_frontend::utilities::basic::normalize_windows_verbatim_path(
        &canonical_root,
    );
    fs::create_dir_all(root.join("child")).expect("child directory should exist");
    fs::write(root.join("child/@entry.moth"), "").expect("module root should exist");
    fs::write(root.join("logo.svg"), "resource").expect("resource should exist");
    fs::write(root.join("child/logo.svg"), "resource").expect("child resource should exist");

    let kinds = SourceFileKindRegistry::new();
    let mut inputs = ResourceInputRegistry::new();
    let mut resolver = SingleFileReferenceResolver::new(root.clone(), &kinds, &mut inputs);
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut syntax = PathSyntaxTable::new();
    let owner = root.join("page.mtf");
    let mut resolve = |authored: &str| {
        let path = paths
            .try_intern_portable_path(authored, &mut strings)
            .unwrap();
        let path_syntax = syntax
            .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
            .unwrap();
        let reference = PreparedFileReference {
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            source_file: SourceId::COMPILATION_ROOT,
            path_syntax,
            class: URL_FILE,
        };
        resolver
            .resolve_one(&owner, &syntax, &reference, &mut strings, &mut paths)
            .unwrap()
            .outcome
    };
    assert!(matches!(
        resolve("logo.svg"),
        ResolvedFileReferenceOutcome::Files(_)
    ));
    assert!(has_invalid_path_reason(
        resolve("missing.svg"),
        InvalidCompileTimePathCode::MissingTarget
    ));
    assert!(has_invalid_path_reason(
        resolve("child/logo.svg"),
        InvalidCompileTimePathCode::EscapesModuleBoundary
    ));
    assert!(has_invalid_path_reason(
        resolve("child/missing.svg"),
        InvalidCompileTimePathCode::EscapesModuleBoundary
    ));
    assert!(has_invalid_path_reason(
        resolve("_hidden/missing.svg"),
        InvalidCompileTimePathCode::HiddenPath
    ));
    assert_eq!(inputs.records().len(), 1);
    assert_eq!(inputs.missing_watch_interests().len(), 1);
}

#[test]
fn synthetic_moth_value_skips_physical_resolution() {
    // Synthetic consumers have no shared root claim. Even a nonexistent .moth target
    // must produce a typed denial without probing the synthetic root.
    let temp = tempfile::tempdir().expect("test root should be created");
    let root = fs::canonicalize(temp.path()).expect("test root should canonicalize");
    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut resource_inputs = ResourceInputRegistry::new();
    let mut resolver =
        SingleFileReferenceResolver::new(root.clone(), &source_file_kinds, &mut resource_inputs);
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let owner = root.join("main.moth");

    for authored in ["missing.moth", "@config.moth"] {
        let path = path_fork
            .try_intern_portable_path(authored, &mut strings)
            .expect("test path fits");
        let path_syntax_id = path_syntax
            .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
            .expect("test path syntax row should fit");
        let reference = PreparedFileReference {
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            source_file: SourceId::COMPILATION_ROOT,
            path_syntax: path_syntax_id,
            class: URL_FILE,
        };

        let resolved = resolver
            .resolve_one(
                &owner,
                &path_syntax,
                &reference,
                &mut strings,
                &mut path_fork,
            )
            .expect("a .moth value should be denied without a physical target");

        assert!(
            matches!(
                resolved.outcome,
                ResolvedFileReferenceOutcome::Diagnostic(
                    ResolvedFileReferenceFailure::MothTargetHasNoValue { .. }
                )
            ),
            "{authored} outcome: {:?}",
            resolved.outcome
        );
    }
    assert!(resolver.physical_root().is_none());
    assert!(resource_inputs.records().is_empty());
    assert!(resource_inputs.missing_watch_interests().is_empty());
}

#[test]
fn synthetic_config_named_directory_resolves_resources_and_content() {
    let temp = tempfile::tempdir().expect("test root should be created");
    let root = fs::canonicalize(temp.path()).expect("test root should canonicalize");
    let config_directory = root.join("@config.moth");
    fs::create_dir_all(&config_directory).expect("config-named directory should be created");
    fs::write(config_directory.join("logo.svg"), "resource")
        .expect("resource inside the config-named directory should be created");
    fs::write(config_directory.join("notes.mtf"), "# Notes")
        .expect("content inside the config-named directory should be created");

    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut resource_inputs = ResourceInputRegistry::new();
    let mut resolver =
        SingleFileReferenceResolver::new(root.clone(), &source_file_kinds, &mut resource_inputs);
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let owner = root.join("main.moth");

    let mut resolve = |authored: &str, class: PreparedFileReferenceClass| {
        let path = path_fork
            .try_intern_portable_path(authored, &mut strings)
            .expect("test path fits");
        let path_syntax_id = path_syntax
            .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
            .expect("test path syntax row should fit");
        let reference = PreparedFileReference {
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            source_file: SourceId::COMPILATION_ROOT,
            path_syntax: path_syntax_id,
            class,
        };
        resolver
            .resolve_one(
                &owner,
                &path_syntax,
                &reference,
                &mut strings,
                &mut path_fork,
            )
            .expect("config-directory references should stay a typed outcome")
    };

    assert!(matches!(
        resolve("@config.moth/logo.svg", URL_FILE).outcome,
        ResolvedFileReferenceOutcome::Files(_)
    ));
    assert!(matches!(
        resolve("@config.moth/notes.mtf", CONTENT_FILE).outcome,
        ResolvedFileReferenceOutcome::Files(members)
            if members[0].content.as_ref().unwrap().path == config_directory.join("notes.mtf")
    ));
    assert!(has_invalid_path_reason(
        resolve("@config.moth/missing.svg", URL_FILE).outcome,
        InvalidCompileTimePathCode::MissingTarget,
    ));
    assert_eq!(resource_inputs.records().len(), 1);
    assert_eq!(resource_inputs.missing_watch_interests().len(), 1);
}

#[test]
fn directory_resolution_accepts_targets_inside_a_config_named_directory() {
    let temp = tempfile::tempdir().expect("test root should be created");
    let root = temp.path().to_path_buf();
    let src = root.join("src");
    let config_directory = src.join("@config.moth");
    fs::create_dir_all(&config_directory).expect("config-named directory should be created");
    fs::write(src.join("@entry.moth"), "").expect("entry root should be created");
    fs::write(config_directory.join("logo.png"), "not source")
        .expect("resource file should be created");
    #[cfg(unix)]
    std::os::unix::fs::symlink("@config.moth", src.join("alias"))
        .expect("the config-named directory should also be reachable under an alias");

    let canonical_root = fs::canonicalize(&root).expect("project root should canonicalize");
    let canonical_src = fs::canonicalize(&src).expect("entry root should canonicalize");
    let mut discovery_strings = StringTable::new();
    let mut config = Config::new(canonical_root.clone());
    config.project_name = String::from("config_directory_fixture");
    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let source_packages = SourcePackageRegistry::default();
    let external_import_providers = ExternalImportProviderRegistry::default();
    let index = SourceTreeIndex::discover(
        canonical_src.clone(),
        SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &config,
        &source_packages,
        &source_file_kinds,
        &external_import_providers,
        &mut discovery_strings,
    )
    .expect("source tree index should build");
    let consumer_module = index
        .module_identities()
        .module_id_for_directory(&canonical_src)
        .expect("the selected entry root should be a module");

    let mut resource_inputs = ResourceInputRegistry::new();
    let source_files = SourceDatabase::empty();
    let mut source_texts = SelectedSourceTextMap::default();
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let mut discovered_content_sources = Vec::new();

    let mut resolve = |authored: &str, class: PreparedFileReferenceClass| {
        let path = path_fork
            .try_intern_portable_path(authored, &mut strings)
            .expect("test path fits");
        let path_syntax_id = path_syntax
            .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
            .expect("test path syntax row should fit");
        let reference = PreparedFileReference {
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            source_file: SourceId::COMPILATION_ROOT,
            path_syntax: path_syntax_id,
            class,
        };
        FileReferenceResolver::new(&index, &mut resource_inputs)
            .resolve(
                consumer_module,
                ModuleRootRole::Entry,
                &path_syntax,
                &reference,
                &source_files,
                &mut source_texts,
                &mut strings,
                &mut path_fork,
                &mut discovered_content_sources,
            )
            .expect("config-directory references should stay a typed outcome")
    };

    let resource = resolve("@config.moth/logo.png", URL_FILE);
    let Some(resource_source) = url_source(&resource.outcome) else {
        panic!("expected a resource target, got {:?}", resource.outcome);
    };
    #[cfg(unix)]
    {
        let alias_resource = resolve("alias/logo.png", URL_FILE);
        assert_eq!(url_source(&alias_resource.outcome), Some(resource_source));
    }
    assert_eq!(
        resource_inputs
            .read_source(resource_source)
            .expect("resource should be readable"),
        b"not source",
    );
    assert_eq!(resource_inputs.records().len(), 1);
    assert!(discovered_content_sources.is_empty());
}

#[cfg(unix)]
#[test]
fn directory_physical_aliases_to_config_file_are_rejected_before_dispatch() {
    // Discovery omits the canonical config target, so dispatch would report an internal failure
    // for content and publish the config file as a resource. The shared physical resolver must
    // reject the canonical name first.
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let root = temp.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("source root should be created");
    fs::write(src.join("@entry.moth"), "").expect("entry root should be created");
    fs::write(src.join("@config.moth"), "value #= 1").expect("config should be created");
    symlink("@config.moth", src.join("alias.md")).expect("content alias should be created");
    symlink("@config.moth", src.join("alias.svg")).expect("resource alias should be created");

    let canonical_root = fs::canonicalize(&root).expect("project root should canonicalize");
    let canonical_src = fs::canonicalize(&src).expect("entry root should canonicalize");
    let mut discovery_strings = StringTable::new();
    let mut config = Config::new(canonical_root.clone());
    config.project_name = String::from("config_file_alias_fixture");
    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let source_packages = SourcePackageRegistry::default();
    let external_import_providers = ExternalImportProviderRegistry::default();
    let index = SourceTreeIndex::discover(
        canonical_src.clone(),
        SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &config,
        &source_packages,
        &source_file_kinds,
        &external_import_providers,
        &mut discovery_strings,
    )
    .expect("source tree index should build");
    let consumer_module = index
        .module_identities()
        .module_id_for_directory(&canonical_src)
        .expect("the selected entry root should be a module");

    let mut resource_inputs = ResourceInputRegistry::new();
    let source_files = SourceDatabase::empty();
    let mut source_texts = SelectedSourceTextMap::default();
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let mut discovered_content_sources = Vec::new();

    let mut resolve = |authored: &str, class: PreparedFileReferenceClass| {
        let path = path_fork
            .try_intern_portable_path(authored, &mut strings)
            .expect("test path fits");
        let path_syntax_id = path_syntax
            .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
            .expect("test path syntax row should fit");
        let reference = PreparedFileReference {
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            source_file: SourceId::COMPILATION_ROOT,
            path_syntax: path_syntax_id,
            class,
        };
        FileReferenceResolver::new(&index, &mut resource_inputs)
            .resolve(
                consumer_module,
                ModuleRootRole::Entry,
                &path_syntax,
                &reference,
                &source_files,
                &mut source_texts,
                &mut strings,
                &mut path_fork,
                &mut discovered_content_sources,
            )
            .expect("a config-file alias should stay a typed outcome")
    };

    for (authored, class) in [("alias.md", CONTENT_FILE), ("alias.svg", URL_FILE)] {
        assert!(
            has_invalid_path_reason(
                resolve(authored, class).outcome,
                InvalidCompileTimePathCode::ReservedConfigFile
            ),
            "{authored} must not dispatch to its authored extension"
        );
    }

    assert!(resource_inputs.records().is_empty());
    assert!(resource_inputs.missing_watch_interests().is_empty());
    assert!(discovered_content_sources.is_empty());
}

#[cfg(unix)]
#[test]
fn directory_content_aliases_to_moth_sources_are_rejected_before_admission() {
    // A visible alias can give a Moth source an authored `.mtf` spelling. Admitting it as content
    // would publish a `content` lookup against the root file's own declarations, so the shared
    // physical resolver must reject the kind mismatch before any target or worklist entry exists.
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let root = temp.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("source root should be created");
    fs::write(src.join("@entry.moth"), "content #= \"private\"\n")
        .expect("entry root should be created");
    symlink("@entry.moth", src.join("alias.mtf")).expect("content alias should be created");

    let canonical_root = fs::canonicalize(&root).expect("project root should canonicalize");
    let canonical_src = fs::canonicalize(&src).expect("entry root should canonicalize");
    let mut discovery_strings = StringTable::new();
    let mut config = Config::new(canonical_root);
    config.project_name = String::from("moth_content_alias_fixture");
    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let source_packages = SourcePackageRegistry::default();
    let external_import_providers = ExternalImportProviderRegistry::default();
    let index = SourceTreeIndex::discover(
        canonical_src.clone(),
        SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &config,
        &source_packages,
        &source_file_kinds,
        &external_import_providers,
        &mut discovery_strings,
    )
    .expect("source tree index should build");
    let consumer_module = index
        .module_identities()
        .module_id_for_directory(&canonical_src)
        .expect("the selected entry root should be a module");

    let mut resource_inputs = ResourceInputRegistry::new();
    let source_files = SourceDatabase::empty();
    let mut source_texts = SelectedSourceTextMap::default();
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let path = path_fork
        .try_intern_portable_path("alias.mtf", &mut strings)
        .expect("test path fits");
    let path_syntax_id = path_syntax
        .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
        .expect("test path syntax row should fit");
    let reference = PreparedFileReference {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        source_file: SourceId::COMPILATION_ROOT,
        path_syntax: path_syntax_id,
        class: CONTENT_FILE,
    };
    let mut discovered_content_sources = Vec::new();
    let resolved = FileReferenceResolver::new(&index, &mut resource_inputs)
        .resolve(
            consumer_module,
            ModuleRootRole::Entry,
            &path_syntax,
            &reference,
            &source_files,
            &mut source_texts,
            &mut strings,
            &mut path_fork,
            &mut discovered_content_sources,
        )
        .expect("a Moth content alias should stay a typed outcome");

    assert!(
        matches!(
            resolved.outcome,
            ResolvedFileReferenceOutcome::Diagnostic(
                ResolvedFileReferenceFailure::MothTargetHasNoValue { .. }
            )
        ),
        "a `.mtf` alias to a Moth source must report the Moth-file value diagnostic, got {:?}",
        resolved.outcome
    );
    assert!(
        discovered_content_sources.is_empty(),
        "a rejected kind mismatch must not enter the content worklist"
    );
    assert!(resource_inputs.records().is_empty());
}

#[cfg(unix)]
#[test]
fn conflicting_content_aliases_follow_the_physical_source_kind() {
    // Two visible spellings can resolve to one physical file with different extensions. The
    // retained record must follow the recognised physical entry, not whichever alias sorts
    // first, so a template helper stays content and a Moth helper stays a non-content source.
    use super::super::source_tree_index::SourceClassification;
    use crate::builder_surface::SourceFileKind;
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let root = temp.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("source root should be created");
    fs::write(src.join("@entry.moth"), "value = 1\n").expect("entry root should be created");
    fs::write(src.join("helper.moth"), "helper #= 1\n").expect("Moth helper should be created");
    fs::write(src.join("template.mtf"), "[:template]\n")
        .expect("template helper should be created");
    symlink("helper.moth", src.join("alias.mtf")).expect("Moth content alias should be created");
    symlink("template.mtf", src.join("alias.moth")).expect("template Moth alias should be created");

    let canonical_root = fs::canonicalize(&root).expect("project root should canonicalize");
    let canonical_src = fs::canonicalize(&src).expect("entry root should canonicalize");
    let mut discovery_strings = StringTable::new();
    let mut config = Config::new(canonical_root);
    config.project_name = String::from("moth_conflicting_alias_fixture");
    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let source_packages = SourcePackageRegistry::default();
    let external_import_providers = ExternalImportProviderRegistry::default();
    let index = SourceTreeIndex::discover(
        canonical_src.clone(),
        SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &config,
        &source_packages,
        &source_file_kinds,
        &external_import_providers,
        &mut discovery_strings,
    )
    .expect("source tree index should build");
    let consumer_module = index
        .module_identities()
        .module_id_for_directory(&canonical_src)
        .expect("the selected entry root should be a module");

    let canonical_helper = fs::canonicalize(src.join("helper.moth")).expect("helper should exist");
    let canonical_template =
        fs::canonicalize(src.join("template.mtf")).expect("template should exist");
    let helper_index = index
        .source_index_for_canonical_path(&canonical_helper)
        .expect("the Moth helper should be indexed");
    assert!(
        matches!(
            index.source(helper_index).classification(),
            SourceClassification::CompilerSemantic(SourceFileKind::Moth)
        ),
        "the physical `.moth` entry must decide the retained kind"
    );
    let template_index = index
        .source_index_for_canonical_path(&canonical_template)
        .expect("the template helper should be indexed");
    assert!(
        matches!(
            index.source(template_index).classification(),
            SourceClassification::CompilerSemantic(SourceFileKind::MothTemplate)
        ),
        "a visible `.moth` alias must not disguise the physical `.mtf` entry"
    );

    let mut resource_inputs = ResourceInputRegistry::new();
    let source_files = SourceDatabase::empty();
    let mut source_texts = SelectedSourceTextMap::default();
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let path = path_fork
        .try_intern_portable_path("alias.mtf", &mut strings)
        .expect("test path fits");
    let path_syntax_id = path_syntax
        .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
        .expect("test path syntax row should fit");
    let reference = PreparedFileReference {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        source_file: SourceId::COMPILATION_ROOT,
        path_syntax: path_syntax_id,
        class: CONTENT_FILE,
    };
    let mut discovered_content_sources = Vec::new();
    let resolved = FileReferenceResolver::new(&index, &mut resource_inputs)
        .resolve(
            consumer_module,
            ModuleRootRole::Entry,
            &path_syntax,
            &reference,
            &source_files,
            &mut source_texts,
            &mut strings,
            &mut path_fork,
            &mut discovered_content_sources,
        )
        .expect("a conflicting-kind alias should stay a typed outcome");

    let ResolvedFileReferenceOutcome::Diagnostic(failure) = resolved.outcome else {
        panic!(
            "the physical Moth helper must not be admitted as content, got {:?}",
            resolved.outcome
        );
    };
    assert!(matches!(
        failure,
        ResolvedFileReferenceFailure::MothTargetHasNoValue { .. }
    ));
    assert_eq!(
        compact_resolved_failure_for_test(failure)
            .views()
            .next()
            .and_then(|view| view.reason_key()),
        Some("invalid_expression.moth_file_has_no_value")
    );
    assert!(discovered_content_sources.is_empty());
    assert!(resource_inputs.records().is_empty());
}

#[cfg(unix)]
#[test]
fn physical_root_surfaces_keep_their_authored_moth_kind() {
    // A symlinked root surface has a differently named canonical target. The authored root role
    // must keep the record's Moth kind so a direct content reference to the physical target is
    // still rejected as a Moth file.
    use super::super::source_tree_index::SourceClassification;
    use crate::builder_surface::SourceFileKind;
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let root = temp.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("source root should be created");
    fs::write(src.join("entry.mtf"), "[:entry]\n").expect("entry target should be created");
    symlink("entry.mtf", src.join("@entry.moth")).expect("entry root should be created");

    let canonical_root = fs::canonicalize(&root).expect("project root should canonicalize");
    let canonical_src = fs::canonicalize(&src).expect("entry root should canonicalize");
    let mut discovery_strings = StringTable::new();
    let mut config = Config::new(canonical_root);
    config.project_name = String::from("moth_root_alias_fixture");
    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let source_packages = SourcePackageRegistry::default();
    let external_import_providers = ExternalImportProviderRegistry::default();
    let index = SourceTreeIndex::discover(
        canonical_src.clone(),
        SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &config,
        &source_packages,
        &source_file_kinds,
        &external_import_providers,
        &mut discovery_strings,
    )
    .expect("source tree index should build");
    let consumer_module = index
        .module_identities()
        .module_id_for_directory(&canonical_src)
        .expect("the selected entry root should be a module");

    let canonical_entry = fs::canonicalize(src.join("entry.mtf")).expect("entry should exist");
    let entry_index = index
        .source_index_for_canonical_path(&canonical_entry)
        .expect("the entry surface should be indexed");
    let entry_record = index.source(entry_index);
    assert!(
        matches!(
            entry_record.classification(),
            SourceClassification::CompilerSemantic(SourceFileKind::Moth)
        ),
        "the authored root role must keep the Moth kind"
    );

    let mut resource_inputs = ResourceInputRegistry::new();
    let source_files = SourceDatabase::empty();
    let mut source_texts = SelectedSourceTextMap::default();
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let path = path_fork
        .try_intern_portable_path("entry.mtf", &mut strings)
        .expect("test path fits");
    let path_syntax_id = path_syntax
        .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
        .expect("test path syntax row should fit");
    let reference = PreparedFileReference {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        source_file: SourceId::COMPILATION_ROOT,
        path_syntax: path_syntax_id,
        class: CONTENT_FILE,
    };
    let mut discovered_content_sources = Vec::new();
    let resolved = FileReferenceResolver::new(&index, &mut resource_inputs)
        .resolve(
            consumer_module,
            ModuleRootRole::Entry,
            &path_syntax,
            &reference,
            &source_files,
            &mut source_texts,
            &mut strings,
            &mut path_fork,
            &mut discovered_content_sources,
        )
        .expect("a root-surface alias should stay a typed outcome");

    assert!(
        matches!(
            resolved.outcome,
            ResolvedFileReferenceOutcome::Diagnostic(
                ResolvedFileReferenceFailure::MothTargetHasNoValue { .. }
            )
        ),
        "the root surface must keep Moth semantics, got {:?}",
        resolved.outcome
    );
    assert!(discovered_content_sources.is_empty());
}

#[cfg(unix)]
#[test]
fn directory_rejects_content_aliases_to_provider_owned_files() {
    // A content-spelled alias can resolve to an ordinary provider-owned input. Reaching the index
    // invariant with an InfrastructureFailure would blame the compiler for authored source; the
    // resolver must instead publish a typed user diagnostic before admission.
    use std::os::unix::fs::symlink;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    let temp = tempfile::tempdir().expect("test root should be created");
    let root = temp.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir_all(&src).expect("source root should be created");
    fs::write(src.join("@entry.moth"), "value = 1\n").expect("entry root should be created");
    fs::write(src.join("drawing.js"), "export const drawing = 1;\n")
        .expect("provider source should be created");
    symlink("drawing.js", src.join("alias.mtf")).expect("provider content alias should be created");

    let canonical_root = fs::canonicalize(&root).expect("project root should canonicalize");
    let canonical_src = fs::canonicalize(&src).expect("entry root should canonicalize");
    let mut discovery_strings = StringTable::new();
    let mut config = Config::new(canonical_root);
    config.project_name = String::from("moth_provider_alias_fixture");
    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let source_packages = SourcePackageRegistry::default();
    let mut external_import_providers = ExternalImportProviderRegistry::default();
    external_import_providers.register(Arc::new(super::ResolvingCountingProvider::new(Arc::new(
        AtomicUsize::new(0),
    ))));
    let index = SourceTreeIndex::discover(
        canonical_src.clone(),
        SourceTreeProjectContext {
            validated_output_settings: None,
            config_source: None,
        },
        &config,
        &source_packages,
        &source_file_kinds,
        &external_import_providers,
        &mut discovery_strings,
    )
    .expect("source tree index should build");
    let consumer_module = index
        .module_identities()
        .module_id_for_directory(&canonical_src)
        .expect("the selected entry root should be a module");

    let canonical_drawing =
        fs::canonicalize(src.join("drawing.js")).expect("the provider source should exist");
    let drawing_index = index
        .source_index_for_canonical_path(&canonical_drawing)
        .expect("the provider source should be indexed");
    assert!(
        matches!(
            index.source(drawing_index).classification(),
            super::super::source_tree_index::SourceClassification::ProviderOwned(_)
        ),
        "the physical provider entry must keep provider ownership"
    );

    let mut resource_inputs = ResourceInputRegistry::new();
    let source_files = SourceDatabase::empty();
    let mut source_texts = SelectedSourceTextMap::default();
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let path = path_fork
        .try_intern_portable_path("alias.mtf", &mut strings)
        .expect("test path fits");
    let path_syntax_id = path_syntax
        .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
        .expect("test path syntax row should fit");
    let reference = PreparedFileReference {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        source_file: SourceId::COMPILATION_ROOT,
        path_syntax: path_syntax_id,
        class: CONTENT_FILE,
    };
    let mut discovered_content_sources = Vec::new();
    let resolved = FileReferenceResolver::new(&index, &mut resource_inputs)
        .resolve(
            consumer_module,
            ModuleRootRole::Entry,
            &path_syntax,
            &reference,
            &source_files,
            &mut source_texts,
            &mut strings,
            &mut path_fork,
            &mut discovered_content_sources,
        )
        .expect("a provider-owned alias should stay a typed outcome");

    let ResolvedFileReferenceOutcome::Diagnostic(failure) = resolved.outcome else {
        panic!(
            "a provider-owned target must not resolve as content, got {:?}",
            resolved.outcome
        );
    };
    assert_eq!(
        invalid_path_reason(failure),
        Some(InvalidCompileTimePathCode::ContentKindMismatch)
    );
    assert_eq!(
        compact_resolved_failure_for_test(failure)
            .views()
            .next()
            .and_then(|view| view.reason_key()),
        Some("invalid_compile_time_path.content_kind_mismatch")
    );
    assert!(discovered_content_sources.is_empty());
    assert!(resource_inputs.records().is_empty());
}

#[cfg(unix)]
#[test]
fn synthetic_content_alias_to_a_moth_helper_is_rejected() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let root = fs::canonicalize(temp.path()).expect("test root should canonicalize");
    fs::write(root.join("helper.moth"), "helper #= 1\n").expect("Moth helper should be created");
    symlink("helper.moth", root.join("alias.mtf")).expect("content alias should be created");

    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut resource_inputs = ResourceInputRegistry::new();
    let mut resolver =
        SingleFileReferenceResolver::new(root.clone(), &source_file_kinds, &mut resource_inputs);
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let owner = root.join("main.moth");
    let path = path_fork
        .try_intern_portable_path("alias.mtf", &mut strings)
        .expect("test path fits");
    let path_syntax_id = path_syntax
        .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
        .expect("test path syntax row should fit");
    let reference = PreparedFileReference {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        source_file: SourceId::COMPILATION_ROOT,
        path_syntax: path_syntax_id,
        class: CONTENT_FILE,
    };

    let resolved = resolver
        .resolve_one(
            &owner,
            &path_syntax,
            &reference,
            &mut strings,
            &mut path_fork,
        )
        .expect("a Moth alias should stay a typed outcome");
    let ResolvedFileReferenceOutcome::Diagnostic(failure) = resolved.outcome else {
        panic!(
            "a `.mtf` alias to a Moth helper must not resolve as content, got {:?}",
            resolved.outcome
        );
    };
    assert!(matches!(
        failure,
        ResolvedFileReferenceFailure::MothTargetHasNoValue { .. }
    ));
    assert_eq!(
        compact_resolved_failure_for_test(failure)
            .views()
            .next()
            .and_then(|view| view.reason_key()),
        Some("invalid_expression.moth_file_has_no_value")
    );
    assert!(resource_inputs.records().is_empty());
    assert!(resource_inputs.missing_watch_interests().is_empty());
}

#[cfg(unix)]
#[test]
fn synthetic_content_alias_to_a_provider_owned_file_stays_typed() {
    // Single-file resolution has no provider registry. The kind the path names still has to match
    // its physical target, with no resource record or watch interest.
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let root = fs::canonicalize(temp.path()).expect("test root should canonicalize");
    fs::write(root.join("drawing.js"), "export const drawing = 1;\n")
        .expect("provider source should be created");
    symlink("drawing.js", root.join("alias.mtf")).expect("content alias should be created");

    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut resource_inputs = ResourceInputRegistry::new();
    let mut resolver =
        SingleFileReferenceResolver::new(root.clone(), &source_file_kinds, &mut resource_inputs);
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let owner = root.join("main.moth");
    let path = path_fork
        .try_intern_portable_path("alias.mtf", &mut strings)
        .expect("test path fits");
    let path_syntax_id = path_syntax
        .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
        .expect("test path syntax row should fit");
    let reference = PreparedFileReference {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        source_file: SourceId::COMPILATION_ROOT,
        path_syntax: path_syntax_id,
        class: CONTENT_FILE,
    };

    let resolved = resolver
        .resolve_one(
            &owner,
            &path_syntax,
            &reference,
            &mut strings,
            &mut path_fork,
        )
        .expect("a provider-owned alias should stay a typed outcome");
    assert!(has_invalid_path_reason(
        resolved.outcome,
        InvalidCompileTimePathCode::ContentKindMismatch,
    ));
    assert!(resource_inputs.records().is_empty());
    assert!(resource_inputs.missing_watch_interests().is_empty());
}

#[cfg(unix)]
#[test]
fn synthetic_physical_aliases_to_config_file_are_rejected_before_dispatch() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let root = fs::canonicalize(temp.path()).expect("test root should canonicalize");
    fs::write(root.join("bootstrap.txt"), "value #= 1").unwrap();
    symlink("bootstrap.txt", root.join("@config.moth")).unwrap();
    symlink("bootstrap.txt", root.join("alias.svg")).unwrap();
    fs::create_dir(root.join("other")).unwrap();
    fs::write(root.join("other/child.txt"), "value #= 1").unwrap();
    symlink("child.txt", root.join("other/@config.moth")).unwrap();
    symlink("other/child.txt", root.join("child.svg")).unwrap();
    fs::create_dir(root.join("regular")).unwrap();
    fs::write(root.join("regular/@config.moth"), "").unwrap();
    symlink("regular/@config.moth", root.join("alias.md")).unwrap();
    fs::create_dir(root.join("linked")).unwrap();
    fs::write(root.join("other-config.txt"), "not public").unwrap();
    symlink("../other-config.txt", root.join("linked/@config.moth")).unwrap();
    symlink("linked/@config.moth", root.join("chained.svg")).unwrap();
    // A dangling alias to a reserved file must not record an interest in its missing parent.
    symlink("other/missing/@config.moth", root.join("alias-missing.md")).unwrap();

    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut resource_inputs = ResourceInputRegistry::new();
    let mut resolver =
        SingleFileReferenceResolver::new(root.clone(), &source_file_kinds, &mut resource_inputs);
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let owner = root.join("main.moth");

    let mut resolve = |authored: &str, class: PreparedFileReferenceClass| {
        let path = path_fork
            .try_intern_portable_path(authored, &mut strings)
            .expect("test path fits");
        let path_syntax_id = path_syntax
            .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
            .expect("test path syntax row should fit");
        let reference = PreparedFileReference {
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            source_file: SourceId::COMPILATION_ROOT,
            path_syntax: path_syntax_id,
            class,
        };
        resolver
            .resolve_one(
                &owner,
                &path_syntax,
                &reference,
                &mut strings,
                &mut path_fork,
            )
            .expect("a config-file alias should stay a typed outcome")
    };

    for (authored, class) in [
        ("chained.svg", URL_FILE),
        ("bootstrap.txt", URL_FILE),
        ("alias.md", CONTENT_FILE),
        ("alias.svg", URL_FILE),
        ("other/child.txt", URL_FILE),
        ("child.svg", URL_FILE),
        ("alias-missing.md", CONTENT_FILE),
    ] {
        assert!(
            has_invalid_path_reason(
                resolve(authored, class).outcome,
                InvalidCompileTimePathCode::ReservedConfigFile
            ),
            "{authored} must not dispatch to its authored extension"
        );
    }

    assert!(resource_inputs.records().is_empty());
    assert!(resource_inputs.missing_watch_interests().is_empty());
}

#[cfg(unix)]
#[test]
fn resource_root_synthetic_closure_protects_encountered_configs_in_either_order() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir(root.join("regular")).unwrap();
    fs::write(root.join("regular/logo.svg"), "asset").unwrap();
    fs::write(root.join("bootstrap.txt"), [0xff]).unwrap();
    std::os::unix::fs::symlink("../bootstrap.txt", root.join("regular/@config.moth")).unwrap();
    let kinds = SourceFileKindRegistry::new();
    for config_first in [true, false] {
        let mut resources = ResourceInputRegistry::new();
        let mut resolver = SingleFileReferenceResolver::new(root.clone(), &kinds, &mut resources);
        let mut syntax = PathSyntaxTable::new();
        let mut strings = StringTable::new();
        let mut paths = PathInternerFork::empty();
        let mut names = ["bootstrap.txt", "regular/logo.svg"];
        if !config_first {
            names.reverse();
        }
        let references = names.map(|name| {
            let class = if name == "bootstrap.txt" {
                PreparedFileReferenceClass::File(FileSelection::Direct(FileView::Utf8))
            } else {
                URL_FILE
            };
            prepared_reference(name, class, &mut syntax, &mut strings, &mut paths)
        });
        let selected = resolver
            .select_source(&syntax, &references, &mut strings, &mut paths)
            .unwrap();
        let mut resolved = resolver
            .load_source(&root.join("main.moth"), selected)
            .unwrap();
        resolver.close_selections(&mut resolved);
        assert!(
            resources
                .snapshot_for_path(&root.join("bootstrap.txt"))
                .is_none()
        );
        if !config_first {
            resolved.reverse();
        }
        let [config, logo] = resolved.try_into().unwrap();
        assert!(has_invalid_path_reason(
            config.outcome,
            InvalidCompileTimePathCode::ReservedConfigFile
        ));
        assert!(matches!(
            logo.outcome,
            ResolvedFileReferenceOutcome::Files(_)
        ));
    }
}

#[test]
fn package_boundary_resources_inherit_registration_provenance() {
    for (membership, origin, prefix, expects_damaged_set) in [
        (
            PackageSetMembership::CompilerShipped,
            PackageOrigin::Core,
            "core/html",
            true,
        ),
        (
            PackageSetMembership::Ordinary,
            PackageOrigin::ProjectLocal,
            "fixture",
            false,
        ),
    ] {
        let temp = tempfile::tempdir().expect("test root should be created");
        let package_root = temp.path().join("pkg");
        fs::create_dir_all(&package_root).expect("package root should be created");
        fs::write(package_root.join("@package.moth"), "$export\nvalue #= 1\n")
            .expect("support facade should be created");
        let resource_path = package_root.join("logo.svg");
        fs::write(&resource_path, "resource").expect("resource should be created");

        let canonical_root =
            fs::canonicalize(&package_root).expect("package root should canonicalize");
        let mut discovery_strings = StringTable::new();
        let index = SourceTreeIndex::discover_package(
            canonical_root.clone(),
            StablePackageIdentity::source_package(origin, prefix),
            prefix,
            membership,
            None,
            &SourceFileKindRegistry::new(),
            &ExternalImportProviderRegistry::default(),
            &mut discovery_strings,
        )
        .expect("package boundary index should build");
        let consumer_module = index
            .module_identities()
            .module_id_for_directory(&canonical_root)
            .expect("the package root should own a module");

        let mut resource_inputs = ResourceInputRegistry::new();
        let source_files = SourceDatabase::empty();
        let mut source_texts = SelectedSourceTextMap::default();
        let mut strings = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let mut path_syntax = PathSyntaxTable::new();
        let mut discovered_content_sources = Vec::new();
        let path = path_fork
            .try_intern_portable_path("logo.svg", &mut strings)
            .expect("test path fits");
        let path_syntax_id = path_syntax
            .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
            .expect("test path syntax row should fit");
        let reference = PreparedFileReference {
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            source_file: SourceId::COMPILATION_ROOT,
            path_syntax: path_syntax_id,
            class: URL_FILE,
        };
        let resolved = FileReferenceResolver::new(&index, &mut resource_inputs)
            .resolve(
                consumer_module,
                ModuleRootRole::Support,
                &path_syntax,
                &reference,
                &source_files,
                &mut source_texts,
                &mut strings,
                &mut path_fork,
                &mut discovered_content_sources,
            )
            .expect("a package resource should resolve");
        let Some(source) = url_source(&resolved.outcome) else {
            panic!(
                "expected a package resource target, got {:?}",
                resolved.outcome
            );
        };

        fs::remove_file(&resource_path)
            .expect("the resource should be removable before the deferred read");
        let failure = resource_inputs
            .hash_source(source)
            .expect_err("the deferred resource read should fail");
        assert_eq!(
            failure.message.contains("incomplete"),
            expects_damaged_set,
            "resource provenance must decide the read-failure lane: {}",
            failure.message
        );
    }
}

#[test]
fn synthetic_not_a_directory_is_a_typed_path_failure() {
    let temp = tempfile::tempdir().expect("test root should be created");
    let blocker = temp.path().join("not_a_directory");
    fs::write(&blocker, "regular file").expect("blocker file should be created");

    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut resource_inputs = ResourceInputRegistry::new();
    let mut resolver = SingleFileReferenceResolver::new(
        fs::canonicalize(temp.path()).expect("test root should canonicalize"),
        &source_file_kinds,
        &mut resource_inputs,
    );
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let path = path_fork
        .try_intern_portable_path("not_a_directory/value.mtf", &mut strings)
        .expect("test path fits");
    let path_syntax_id = path_syntax
        .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
        .expect("test path syntax row should fit");
    let reference = PreparedFileReference {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        source_file: SourceId::COMPILATION_ROOT,
        path_syntax: path_syntax_id,
        class: CONTENT_FILE,
    };
    let resolved = resolver
        .resolve_one(
            &temp.path().join("main.moth"),
            &path_syntax,
            &reference,
            &mut strings,
            &mut path_fork,
        )
        .expect("NotADirectory should remain a typed path outcome");
    let ResolvedFileReferenceOutcome::Diagnostic(diagnostic) = resolved.outcome else {
        panic!("NotADirectory should remain a typed path diagnostic");
    };
    let compact = compact_resolved_failure_for_test(diagnostic);
    let diagnostic = compact
        .first()
        .expect("file-reference diagnostic should have a compact view");
    let primary_span = match diagnostic.primary_site() {
        SiteRef::Absent => panic!("file-reference diagnostic should retain its authored span"),
        SiteRef::Local(span) | SiteRef::Foreign { span, .. } => span,
    };
    assert_eq!(
        primary_span, reference.span,
        "synthetic file-reference diagnostics must retain the authored source span"
    );
    assert_eq!(
        diagnostic
            .family_view::<InvalidCompileTimePathView>()
            .expect("file-reference diagnostic should retain typed path facts")
            .reason,
        InvalidCompileTimePathCode::TargetNotRegular,
    );
    assert!(resource_inputs.missing_watch_interests().is_empty());
}

#[cfg(unix)]
#[test]
fn synthetic_in_owner_dangling_alias_watches_resolved_physical_prefix() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let root = fs::canonicalize(temp.path()).expect("test root should canonicalize");
    let real = root.join("real");
    fs::create_dir_all(&real).expect("real directory should be created");
    symlink(real.join("missing-target"), root.join("alias"))
        .expect("dangling in-owner alias should be created");

    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut resource_inputs = ResourceInputRegistry::new();
    let mut resolver =
        SingleFileReferenceResolver::new(root.clone(), &source_file_kinds, &mut resource_inputs);
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let path = path_fork
        .try_intern_portable_path("alias/leaf.svg", &mut strings)
        .expect("test path fits");
    let path_syntax_id = path_syntax
        .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
        .expect("test path syntax row should fit");
    let reference = PreparedFileReference {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        source_file: SourceId::COMPILATION_ROOT,
        path_syntax: path_syntax_id,
        class: URL_FILE,
    };

    let owner = root.join("main.moth");
    for _ in 0..2 {
        let resolved = resolver
            .resolve_one(
                &owner,
                &path_syntax,
                &reference,
                &mut strings,
                &mut path_fork,
            )
            .expect("in-owner dangling alias should settle");
        assert!(has_invalid_path_reason(
            resolved.outcome,
            InvalidCompileTimePathCode::MissingTarget,
        ));
    }

    assert_eq!(resource_inputs.missing_watch_interests().len(), 1);
    assert_eq!(
        resource_inputs.missing_watch_interests()[0].canonical_path(),
        real.join("missing-target")
    );
}

#[cfg(unix)]
#[test]
fn synthetic_dangling_alias_resolves_nested_symlink_targets_before_parent_segments() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let outside_temp = tempfile::tempdir().expect("outside root should be created");
    let root = fs::canonicalize(temp.path()).expect("test root should canonicalize");
    let outside_root =
        fs::canonicalize(outside_temp.path()).expect("outside root should canonicalize");
    fs::create_dir_all(root.join("inside")).expect("inside directory should be created");
    symlink(&outside_root, root.join("inside/redirect"))
        .expect("nested external target should be created");
    symlink("inside/redirect/..", root.join("alias"))
        .expect("nested dangling alias should be created");

    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut resource_inputs = ResourceInputRegistry::new();
    let mut resolver =
        SingleFileReferenceResolver::new(root.clone(), &source_file_kinds, &mut resource_inputs);
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let path = path_fork
        .try_intern_portable_path("alias/missing.svg", &mut strings)
        .expect("test path fits");
    let path_syntax_id = path_syntax
        .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
        .expect("test path syntax row should fit");
    let reference = PreparedFileReference {
        span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
        source_file: SourceId::COMPILATION_ROOT,
        path_syntax: path_syntax_id,
        class: URL_FILE,
    };

    let resolved = resolver
        .resolve_one(
            &root.join("main.moth"),
            &path_syntax,
            &reference,
            &mut strings,
            &mut path_fork,
        )
        .expect("nested dangling alias should settle");
    assert!(has_invalid_path_reason(
        resolved.outcome,
        InvalidCompileTimePathCode::EscapesSymlink,
    ));
    assert!(resource_inputs.missing_watch_interests().is_empty());
}

#[cfg(unix)]
#[test]
fn synthetic_dangling_symlink_cycles_and_excessive_depth_are_infrastructure_errors() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let root = fs::canonicalize(temp.path()).expect("test root should canonicalize");
    symlink(root.join("cycle-b"), root.join("cycle-a"))
        .expect("first cycle link should be created");
    symlink(root.join("cycle-a"), root.join("cycle-b"))
        .expect("second cycle link should be created");
    for index in 0..=41 {
        let target = if index == 41 {
            root.join("missing-target")
        } else {
            root.join(format!("deep-{}", index + 1))
        };
        symlink(target, root.join(format!("deep-{index}")))
            .expect("deep symlink should be created");
    }

    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut resource_inputs = ResourceInputRegistry::new();
    let mut resolver =
        SingleFileReferenceResolver::new(root.clone(), &source_file_kinds, &mut resource_inputs);
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();

    let mut resolve = |resolver: &mut SingleFileReferenceResolver<'_>,
                       path: &str,
                       strings: &mut StringTable,
                       path_syntax: &mut PathSyntaxTable| {
        let authored_path = path_fork
            .try_intern_portable_path(path, strings)
            .expect("test path fits");
        let path_syntax_id = path_syntax
            .try_push_for_source(
                authored_path,
                SourceId::COMPILATION_ROOT,
                LocalSpan::source_start(),
            )
            .expect("test path syntax row should fit");
        let reference = PreparedFileReference {
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            source_file: SourceId::COMPILATION_ROOT,
            path_syntax: path_syntax_id,
            class: URL_FILE,
        };
        resolver.resolve_one(
            &root.join("main.moth"),
            path_syntax,
            &reference,
            strings,
            &mut path_fork,
        )
    };

    assert!(
        resolve(
            &mut resolver,
            "cycle-a/leaf.svg",
            &mut strings,
            &mut path_syntax
        )
        .is_err()
    );
    assert!(
        resolve(
            &mut resolver,
            "deep-0/leaf.svg",
            &mut strings,
            &mut path_syntax
        )
        .is_err()
    );
    assert!(resource_inputs.missing_watch_interests().is_empty());
}

#[cfg(unix)]
#[test]
fn synthetic_rejects_resource_root_support_and_missing_symlink_boundaries_without_watches() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let outside_temp = tempfile::tempdir().expect("outside root should be created");
    let root = fs::canonicalize(temp.path()).expect("test root should canonicalize");
    let support_root = root.join("support");
    let child_root = root.join("child");
    let outside_root =
        fs::canonicalize(outside_temp.path()).expect("outside root should canonicalize");
    fs::create_dir_all(&support_root).expect("support root should be created");
    fs::create_dir_all(&child_root).expect("child root should be created");
    fs::write(support_root.join("@package.moth"), "support root")
        .expect("support root file should be created");
    fs::write(child_root.join("@mod.moth"), "child root")
        .expect("child root file should be created");
    fs::write(support_root.join("existing.mtf"), "template")
        .expect("support content should be created");
    fs::write(support_root.join("existing.svg"), "resource")
        .expect("support resource should be created");
    symlink(&support_root, root.join("support-alias")).expect("support alias should be created");
    fs::create_dir(root.join("raw")).unwrap();
    fs::write(root.join("raw/@resources.moth"), "").unwrap();
    fs::write(root.join("raw/example.mtf"), "[").unwrap();
    fs::create_dir(root.join("target")).unwrap();
    fs::write(root.join("target/logo.svg"), "generated").unwrap();
    symlink("target/logo.svg", root.join("tool.svg")).unwrap();
    symlink("missing/../child/private.svg", root.join("return.svg")).unwrap();
    symlink("support/existing.svg/..", root.join("blocked-alias")).unwrap();
    symlink("raw", root.join("raw-alias")).unwrap();
    symlink(&child_root, root.join("child-alias")).expect("child alias should be created");
    symlink(&outside_root, root.join("outside-alias")).expect("outside alias should be created");
    symlink(
        outside_root.join("missing-target"),
        root.join("dangling-external"),
    )
    .expect("dangling external alias should be created");
    symlink(
        child_root.join("missing-target"),
        root.join("dangling-child"),
    )
    .expect("dangling child alias should be created");
    symlink(
        support_root.join("missing-target"),
        root.join("dangling-support"),
    )
    .expect("dangling support alias should be created");

    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut resource_inputs = ResourceInputRegistry::new();
    let mut resolver =
        SingleFileReferenceResolver::new(root.clone(), &source_file_kinds, &mut resource_inputs);
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();

    let mut resolve = |resolver: &mut SingleFileReferenceResolver<'_>,
                       path: &str,
                       class: PreparedFileReferenceClass,
                       strings: &mut StringTable,
                       path_syntax: &mut PathSyntaxTable| {
        let authored_path = path_fork
            .try_intern_portable_path(path, strings)
            .expect("test path fits");
        let path_syntax_id = path_syntax
            .try_push_for_source(
                authored_path,
                SourceId::COMPILATION_ROOT,
                LocalSpan::source_start(),
            )
            .expect("test path syntax row should fit");
        let reference = PreparedFileReference {
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            source_file: SourceId::COMPILATION_ROOT,
            path_syntax: path_syntax_id,
            class,
        };
        resolver
            .resolve_one(
                &root.join("main.moth"),
                path_syntax,
                &reference,
                strings,
                &mut path_fork,
            )
            .expect("synthetic reference should settle")
    };

    for (path, class) in [
        ("raw/example.mtf", CONTENT_FILE),
        ("raw-alias/missing.svg", URL_FILE),
        ("return.svg", URL_FILE),
        ("support/existing.mtf", CONTENT_FILE),
        ("support/existing.svg", URL_FILE),
        ("support/missing.mtf", CONTENT_FILE),
        ("support/missing.svg", URL_FILE),
        ("support-alias/missing.mtf", CONTENT_FILE),
        ("blocked-alias/logo.svg", URL_FILE),
        ("child-alias/missing.svg", URL_FILE),
        ("dangling-child/missing.svg", URL_FILE),
        ("dangling-support/missing.mtf", CONTENT_FILE),
    ] {
        let resolved = resolve(&mut resolver, path, class, &mut strings, &mut path_syntax);
        assert!(
            has_invalid_path_reason(
                resolved.outcome,
                InvalidCompileTimePathCode::EscapesModuleBoundary,
            ),
            "expected module-boundary rejection for {path}"
        );
    }
    for path in ["target/logo.svg", "target/missing.svg", "tool.svg"] {
        assert!(has_invalid_path_reason(
            resolve(
                &mut resolver,
                path,
                URL_FILE,
                &mut strings,
                &mut path_syntax
            )
            .outcome,
            InvalidCompileTimePathCode::ExcludedDirectory
        ));
    }

    let marker = resolve(
        &mut resolver,
        "raw/@resources.moth",
        URL_FILE,
        &mut strings,
        &mut path_syntax,
    );
    assert!(has_invalid_path_reason(
        marker.outcome,
        InvalidCompileTimePathCode::ReservedResourceMarker,
    ));

    for path in [
        "outside-alias/missing.mtf",
        "outside-alias/missing.svg",
        "dangling-external/missing.mtf",
        "dangling-external/missing.svg",
    ] {
        let resolved = resolve(
            &mut resolver,
            path,
            URL_FILE,
            &mut strings,
            &mut path_syntax,
        );
        assert!(
            has_invalid_path_reason(resolved.outcome, InvalidCompileTimePathCode::EscapesSymlink,),
            "expected symlink escape rejection for {path}"
        );
    }
    assert!(resource_inputs.missing_watch_interests().is_empty());
}

#[cfg(unix)]
#[test]
fn underscore_files_resolve_but_hidden_directories_and_aliases_do_not() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("test root should be created");
    let root = fs::canonicalize(temp.path()).expect("test root should canonicalize");
    fs::write(root.join("_logo.svg"), "resource").expect("underscore resource should exist");
    fs::create_dir_all(root.join("_private")).expect("hidden directory should exist");
    symlink(root.join("_private"), root.join("visible"))
        .expect("visible alias to hidden directory should exist");
    symlink(root.join("_missing"), root.join("dangling"))
        .expect("dangling alias to a missing hidden directory should exist");
    symlink(root.join("missing/_private"), root.join("deeper"))
        .expect("dangling alias through a visible missing directory should exist");

    let source_file_kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut resource_inputs = ResourceInputRegistry::new();
    let mut resolver =
        SingleFileReferenceResolver::new(root.clone(), &source_file_kinds, &mut resource_inputs);
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::new();
    let owner = root.join("main.moth");

    let mut resolve = |authored: &str| {
        let path = path_fork
            .try_intern_portable_path(authored, &mut strings)
            .expect("test path fits");
        let path_syntax_id = path_syntax
            .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
            .expect("test path syntax row should fit");
        let reference = PreparedFileReference {
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            source_file: SourceId::COMPILATION_ROOT,
            path_syntax: path_syntax_id,
            class: URL_FILE,
        };
        resolver
            .resolve_one(
                &owner,
                &path_syntax,
                &reference,
                &mut strings,
                &mut path_fork,
            )
            .expect("resource reference should resolve")
    };

    assert!(
        matches!(
            resolve("_logo.svg").outcome,
            ResolvedFileReferenceOutcome::Files(_)
        ),
        "underscore-prefixed files remain valid resources"
    );
    assert!(
        has_invalid_path_reason(
            resolve("_private/logo.svg").outcome,
            InvalidCompileTimePathCode::HiddenPath
        ),
        "hidden directories are rejected for resources"
    );
    assert!(
        has_invalid_path_reason(
            resolve("visible/missing.svg").outcome,
            InvalidCompileTimePathCode::HiddenPath
        ),
        "a missing target behind an alias into a hidden directory is diagnosed as hidden"
    );
    assert!(
        has_invalid_path_reason(
            resolve("dangling/missing.svg").outcome,
            InvalidCompileTimePathCode::HiddenPath
        ),
        "a dangling alias whose first missing component is a hidden directory is diagnosed as hidden"
    );
    assert!(
        has_invalid_path_reason(
            resolve("deeper/logo.svg").outcome,
            InvalidCompileTimePathCode::HiddenPath
        ),
        "a hidden directory later in a dangling alias target is still diagnosed as hidden"
    );
    assert!(
        resource_inputs.missing_watch_interests().is_empty(),
        "excluded missing targets gain no watcher edge"
    );
}

/// Two names of one physical file stay two values that share one content source.
#[cfg(unix)]
#[test]
fn directory_pattern_keeps_logical_names_of_one_file() {
    let temp = tempfile::tempdir().expect("test root should be created");
    let root = fs::canonicalize(temp.path()).expect("root should canonicalize");
    fs::create_dir(root.join("posts")).expect("directory should exist");
    fs::write(root.join("posts/b.mtf"), "body").expect("template should exist");
    std::os::unix::fs::symlink("b.mtf", root.join("posts/a.mtf")).expect("link should exist");

    let kinds = crate::builder_surface::SourceFileKindRegistry::new();
    let mut inputs = ResourceInputRegistry::new();
    let mut resolver = SingleFileReferenceResolver::new(root.clone(), &kinds, &mut inputs);
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut syntax = PathSyntaxTable::new();
    let owner = root.join("main.moth");
    let mut names = |view| {
        let path = paths
            .try_intern_portable_path("posts/*.mtf", &mut strings)
            .expect("test path fits");
        let path_syntax = syntax
            .try_push_for_source(path, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
            .expect("test path syntax fits");
        let reference = PreparedFileReference {
            span: SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start()),
            source_file: SourceId::COMPILATION_ROOT,
            path_syntax,
            class: PreparedFileReferenceClass::Files(FileSelection::Direct(view)),
        };
        let outcome = resolver
            .resolve_one(&owner, &syntax, &reference, &mut strings, &mut paths)
            .expect("pattern should settle")
            .outcome;
        let ResolvedFileReferenceOutcome::Files(members) = outcome else {
            panic!("pattern should select files");
        };
        members
            .iter()
            .map(|member| {
                (
                    member.owner_relative_path.as_str().to_owned(),
                    member.content.as_ref().map(|content| content.path.clone()),
                )
            })
            .collect::<Vec<_>>()
    };

    let canonical = root.join("posts/b.mtf");
    assert_eq!(
        names(FileView::Content),
        [
            ("posts/a.mtf".to_owned(), Some(canonical.clone())),
            ("posts/b.mtf".to_owned(), Some(canonical)),
        ]
    );
    // Every selection in one build sees the same members.
    fs::write(root.join("posts/late.mtf"), "late").expect("late file should exist");
    assert_eq!(
        names(FileView::Utf8),
        [
            ("posts/a.mtf".to_owned(), None),
            ("posts/b.mtf".to_owned(), None)
        ]
    );
}
