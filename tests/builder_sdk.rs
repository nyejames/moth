//! Proves a separate crate can describe a builder through public SDK names only.

use moth::builder::{
    BuildArtifacts, BuildContext, BuildProfile, BuildRequest, BuilderDefinition,
    BuilderDefinitionDraft, CompiledProject, EntryDestination, EntryType, Error, ErrorKind,
    FixedScalar, HostPackage, ProjectBuilder, ResourceOrigin, Settings, SourcePackage,
    StaticTypeKind, StaticValue, StaticValueKind, TextPiece, build_project, check_project,
};
use moth::host::{HostFunction, HostType};
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};

/// The smallest page that compiles without diagnostics.
const PAGE_SOURCE: &str = "[:<h1>About</h1>]\n";

/// A record literal that is never closed, so the frontend rejects the project before any builder
/// runs.
const UNTERMINATED_RECORD_PAGE_SOURCE: &str = "stats #= (a = 1\n";

/// Repeated literal patterns that make later arms unreachable. The frontend reports three warnings
/// and the project still builds.
const DUPLICATE_LITERAL_PAGE_SOURCE: &str = r#"value ~= "hello"
result ~= "unset"

if value {
    case "hello": ~result = "one"
    case "hello": ~result = "two"
    case "hello": ~result = "three"
    case "hello": ~result = "four"
    else: ~result = "other"
}

$runtime
[:pattern_unreachable_after_duplicate_literal_warning result=[result]]
"#;

/// Imports `greet` from the `@builder/game/ui` package that only one test builder registers.
const UI_IMPORT_PAGE_SOURCE: &str = "@builder/game/ui greet\nvalue = greet()\n";

/// Imports a shared helper constant and a shared nominal with a receiver method from `@builder/game/ui`.
const UI_SUPPORT_HELPER_IMPORT_PAGE_SOURCE: &str = "@builder/game/ui value, Message\nmessage = Message(\"hello\")\nio.line([: [value] [message.label()]])\n";

/// A `Byte` value passed to a host function that takes `Byte`.
const HOST_BYTE_PAGE_SOURCE: &str =
    "@builder/game/platform takes_byte\noctet Byte = 42\ntakes_byte(octet)\n";

/// A `U8` value passed where the host function takes `Byte`.
const HOST_U8_PAGE_SOURCE: &str =
    "@builder/game/platform takes_byte\noctet U8 = 42\ntakes_byte(octet)\n";

#[test]
fn external_crate_defines_source_and_host_packages() {
    let ui_dir = tempfile::tempdir().expect("should create package directory");
    let definition = BuilderDefinition::new("game")
        .source_package(SourcePackage::new("@builder/game/ui").from_dir(ui_dir.path()))
        .host_package(
            HostPackage::new("@builder/game/platform").function(
                HostFunction::new("has_prefix")
                    .parameter(HostType::String)
                    .parameter(HostType::String)
                    .returns(HostType::Bool),
            ),
        )
        .markdown()
        .finish()
        .expect("public definition should finish without the standard template prelude");

    assert_eq!(definition.identity(), "game");
}

#[test]
fn external_crate_cannot_replace_official_core_source_packages() {
    let package_dir = tempfile::tempdir().expect("should create package directory");

    for (case, path) in [
        ("html", "@core/html"),
        ("html nested", "@core/html/docs"),
        ("css", "@core/css"),
        ("css nested", "@core/css/docs"),
        ("html case variant", "@Core/HTML"),
        ("css case variant", "@Core/CSS"),
    ] {
        let error = BuilderDefinition::new("game")
            .source_package(SourcePackage::new(path).from_dir(package_dir.path()))
            .finish()
            .expect_err("SDK builders cannot replace an official Core source package");
        assert_eq!(error.kind(), ErrorKind::InvalidDefinition, "{case}");
        assert!(
            error
                .to_string()
                .contains("reserved for official Core packages"),
            "{case}: {error}"
        );
    }
}

#[test]
fn external_crate_receives_typed_definition_errors() {
    let draft: BuilderDefinitionDraft =
        BuilderDefinition::new("game").host_package(HostPackage::new("@core/game"));
    let error: Error = draft
        .finish()
        .expect_err("builders cannot claim the Core namespace");

    assert_eq!(error.kind(), ErrorKind::InvalidDefinition);
    assert!(error.to_string().contains("@core/game"), "{error}");
}

#[test]
fn external_crate_must_register_packages_below_the_builder_namespace_root() {
    let package_dir = tempfile::tempdir().expect("should create package directory");

    // A flat builder name, the bare reserved root and the Core namespace are rejected, so a
    // custom builder group such as `game` is the only place its packages can live.
    for (path, expected) in [
        ("@ui", "below the 'builder' namespace root"),
        ("@builder", "reserved namespace root"),
        ("@core/extra", "reserved for official Core packages"),
    ] {
        let error = BuilderDefinition::new("game")
            .source_package(SourcePackage::new(path).from_dir(package_dir.path()))
            .finish()
            .expect_err(&format!("source package {path} must be rejected"));
        assert_eq!(error.kind(), ErrorKind::InvalidDefinition, "{path}");
        let message = error.to_string();
        assert!(message.contains(expected), "{path}: {message}");
    }

    BuilderDefinition::new("game")
        .source_package(SourcePackage::new("@builder/game/ui").from_dir(package_dir.path()))
        .finish()
        .expect("an explicit custom builder group is a valid source package location");

    for (path, expected) in [
        ("@platform", "below the 'builder' namespace root"),
        ("@builder", "reserved namespace root"),
        ("@Core/extra", "reserved for official Core packages"),
    ] {
        let error = BuilderDefinition::new("game")
            .host_package(HostPackage::new(path))
            .finish()
            .expect_err(&format!("host package {path} must be rejected"));
        assert_eq!(error.kind(), ErrorKind::InvalidDefinition, "{path}");
        let message = error.to_string();
        assert!(message.contains(expected), "{path}: {message}");
    }

    BuilderDefinition::new("game")
        .host_package(HostPackage::new("@builder/game/platform"))
        .finish()
        .expect("an explicit custom builder group is a valid host package location");
}

/// Requires a package facade even when the project has no entry.
struct PackageFacadeBuilder {
    build_ran: Cell<bool>,
}

impl ProjectBuilder for PackageFacadeBuilder {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        BuilderDefinition::new("game").finish()
    }

    fn validate(&self, project: &CompiledProject) -> Result<(), Error> {
        project.require_package()?;
        Ok(())
    }

    fn build(
        &self,
        _: &CompiledProject,
        (): Self::Validated,
        _context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        self.build_ran.set(true);
        Ok(BuildArtifacts::new())
    }
}

/// Writes the project config shared by the SDK fixtures.
fn write_config(project_root: &Path) {
    fs::write(
        project_root.join("@config.moth"),
        "[in project_name:docs]\n",
    )
    .expect("should write config");
}

/// Writes the project-root `@package.moth` facade.
fn write_package_facade(project_root: &Path) {
    fs::write(
        project_root.join("@package.moth"),
        "$export\nlabel #= \"facade\"\n",
    )
    .expect("should write package facade");
}

/// Writes a one-page project whose page holds `page_source` and, when requested, its
/// `@package.moth` facade beside `@config.moth`.
fn write_project(project_root: &Path, page_source: &str, with_facade: bool) {
    write_config(project_root);
    fs::write(project_root.join("@entry.moth"), page_source).expect("should write page");
    if with_facade {
        write_package_facade(project_root);
    }
}

/// Keeps borrowed values inside the SDK callback and returns only owned artefacts.
struct ContentBuilder<F>(F);

impl<F: Fn(&CompiledProject) -> BuildArtifacts> ProjectBuilder for ContentBuilder<F> {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        let integer = EntryType::FixedScalar(FixedScalar::I32);
        BuilderDefinition::new("game")
            .entry_destination(
                "rows",
                EntryDestination::sequence(EntryType::Collection(Box::new(integer.clone()))),
            )
            .entry_destination(
                "groups",
                EntryDestination::sequence(EntryType::Collection(Box::new(EntryType::Collection(
                    Box::new(integer.clone()),
                )))),
            )
            .entry_destination("scores", EntryDestination::sequence(integer.clone()))
            .entry_destination("start", EntryDestination::value(integer))
            .entry_destination("unused", EntryDestination::collected_text())
            .finish()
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
        Ok((self.0)(project))
    }
}

fn read_content(source: &str, read: impl Fn(&CompiledProject)) {
    let directory = tempfile::tempdir().unwrap();
    write_project(directory.path(), source, false);
    let builder = ContentBuilder(|project: &CompiledProject| {
        read(project);
        BuildArtifacts::new()
    });
    build_project(&builder, BuildRequest::new(directory.path())).unwrap();
}

fn read_integer(value: StaticValue<'_>) -> i64 {
    let StaticValueKind::FixedScalar(number) = value.kind() else {
        panic!("expected a fixed-width integer");
    };
    assert_eq!(number.scalar(), FixedScalar::I32);
    number.as_i64().unwrap()
}

#[test]
fn matching_paths_and_ranges_do_not_authorise_cross_compilation_diagnostics() {
    let directory = tempfile::tempdir().unwrap();
    write_project(directory.path(), PAGE_SOURCE, false);
    let request = BuildRequest::new(directory.path());

    // Keep both compilations alive so the same file and span have distinct owners.
    let outer = ContentBuilder(|first: &CompiledProject| {
        let primary = first.entries().next().unwrap().fragments().next().unwrap();
        let primary = primary.site().unwrap();
        let inner = ContentBuilder(|second: &CompiledProject| {
            let related = second.entries().next().unwrap().fragments().next().unwrap();
            let related = related.site().unwrap();
            assert_eq!(primary.path(), related.path());
            assert_eq!(primary.byte_range(), related.byte_range());

            let error = Error::build_with_related("conflict", primary, [related]);
            assert_eq!(error.kind(), ErrorKind::Build);
            assert!(error.primary_site().is_none());
            assert!(error.related_sites().is_empty());
            BuildArtifacts::new()
        });
        build_project(&inner, request.clone()).unwrap();
        BuildArtifacts::new()
    });
    build_project(&outer, request.clone()).unwrap();
}

#[test]
fn ordered_contributions_keep_the_wrapper_empty_sequence_and_runtime_position() {
    read_content(
        r#"panel #= [:Heading: [from start]]
caption #= [in start:Local heading]
rounds #= [9, 4]
[panel, caption]
[in scores, []]
$runtime
[:between]
[in scores, loop rounds |score|: [score]]
[in start, 3]
"#,
        |project| {
            let mut entries = project.entries();
            assert_eq!(entries.len(), 1);
            let entry = entries.next().unwrap();
            assert!(entry.source_path().ends_with("@entry.moth"));
            assert_eq!(entry.runtime_fragment_count(), 1);
            let fragments = entry.fragments().collect::<Vec<_>>();
            assert_eq!(
                fragments
                    .iter()
                    .map(|part| (part.destination(), part.runtime_insertion_index()))
                    .collect::<Vec<_>>(),
                [
                    (None, 0),
                    (Some("scores"), 0),
                    (Some("scores"), 1),
                    (Some("start"), 1)
                ]
            );
            assert!(
                fragments[0]
                    .text()
                    .unwrap()
                    .pieces()
                    .eq([TextPiece::Text("Heading: Local heading")])
            );
            assert_eq!(
                fragments[1]
                    .typed_value()
                    .unwrap()
                    .elements()
                    .unwrap()
                    .len(),
                0
            );
            assert!(
                fragments[2]
                    .typed_value()
                    .unwrap()
                    .elements()
                    .unwrap()
                    .map(read_integer)
                    .eq([9, 4])
            );
            assert_eq!(read_integer(fragments[3].typed_value().unwrap()), 3);
        },
    );
}

#[test]
fn aliasing_parents_reach_the_same_inline_collection_but_not_a_scalar_allocation() {
    read_content(
        r#"groups_of_rows #{  -> [[[I32]]]:
    parent ~= [[5]]
    return [parent, parent, [[5]]]
}
[in groups, groups_of_rows()]
"#,
        |project| {
            let fragment = project
                .entries()
                .next()
                .unwrap()
                .fragments()
                .next()
                .unwrap();
            let mut groups = fragment.typed_value().unwrap().elements().unwrap();
            let parent = groups.next().unwrap();
            let alias = groups.next().unwrap();
            let independent = groups.next().unwrap();
            assert!(parent.shares_allocation(alias).unwrap());
            let left = parent.elements().unwrap().next().unwrap();
            let right = alias.elements().unwrap().next().unwrap();
            let equal = independent.elements().unwrap().next().unwrap();
            assert!(left.shares_allocation(right).unwrap());
            assert!(!left.shares_allocation(equal).unwrap());
            let scalar = left.elements().unwrap().next().unwrap();
            assert!(
                !scalar
                    .shares_allocation(right.elements().unwrap().next().unwrap())
                    .unwrap()
            );
        },
    );
}

#[test]
fn reverse_graph_reads_resolve_local_sharing_but_not_equal_keys_in_other_roots() {
    const GRAPH: &str = r#"paired #{item I32  -> [[I32]]:
    child ~= [item]
    return [child, child, [item]]
}
[in rows, paired(7)]
[in rows, paired(8)]
"#;
    read_content(GRAPH, |project| {
        let mut fragments = project.entries().next().unwrap().fragments();
        let first = fragments.next().unwrap();
        let second = fragments.next().unwrap();
        let mut rows = first.typed_value().unwrap().elements().unwrap().rev();
        let distinct = rows.next().unwrap();
        let alias = rows.next().unwrap();
        assert!(alias.elements().unwrap().map(read_integer).eq([7]));
        let original = rows.next().unwrap();
        assert!(alias.shares_allocation(original).unwrap());
        assert!(!alias.shares_allocation(distinct).unwrap());

        let next = second
            .typed_value()
            .unwrap()
            .elements()
            .unwrap()
            .nth(1)
            .unwrap();
        assert!(next.elements().unwrap().map(read_integer).eq([8]));
        assert!(!alias.shares_allocation(next).unwrap());

        read_content(GRAPH, |other| {
            let fragment = other.entries().next().unwrap().fragments().next().unwrap();
            let foreign = fragment
                .typed_value()
                .unwrap()
                .elements()
                .unwrap()
                .next()
                .unwrap();
            let error = alias.shares_allocation(foreign).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Build);
            assert!(error.to_string().contains("different compilations"));
        });
    });
}

/// Records the profile observed when the public driver reaches `build`.
///
/// WHAT: stores the profile provided through `BuildContext`.
/// WHY: the external SDK tests verify request selection crosses the build adapter.
struct ProfileRecordingBuilder {
    observed_profile: Cell<Option<BuildProfile>>,
}

impl ProjectBuilder for ProfileRecordingBuilder {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        BuilderDefinition::new("game").finish()
    }

    fn validate(&self, _: &CompiledProject) -> Result<(), Error> {
        Ok(())
    }

    fn build(
        &self,
        _project: &CompiledProject,
        (): Self::Validated,
        context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        self.observed_profile.set(Some(context.profile()));
        Ok(BuildArtifacts::new())
    }
}

#[test]
fn external_builder_observes_requested_release_profile() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = ProfileRecordingBuilder {
        observed_profile: Cell::new(None),
    };

    let request = BuildRequest::new(project_dir.path()).profile(BuildProfile::Release);
    build_project(&builder, request).expect("release profile project should build");

    assert_eq!(builder.observed_profile.get(), Some(BuildProfile::Release));
}

#[test]
fn external_builder_observes_default_dev_profile() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = ProfileRecordingBuilder {
        observed_profile: Cell::new(None),
    };

    build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("default profile project should build");

    assert_eq!(builder.observed_profile.get(), Some(BuildProfile::Dev));
}

#[test]
fn external_builder_receives_package_facade() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, true);
    let builder = PackageFacadeBuilder {
        build_ran: Cell::new(false),
    };

    let built = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("project with a package facade should build");

    assert!(
        builder.build_ran.get(),
        "a package facade project must reach ProjectBuilder::build"
    );
    assert!(
        built
            .into_warnings()
            .expect("warning finalisation")
            .is_empty()
    );
}

#[test]
fn external_builder_builds_facade_only_project_without_entry() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_config(project_dir.path());
    write_package_facade(project_dir.path());
    let builder = PackageFacadeBuilder {
        build_ran: Cell::new(false),
    };

    let request = BuildRequest::new(project_dir.path());
    check_project(&builder, request.clone()).expect("a package facade alone should check");
    assert!(!builder.build_ran.get());
    build_project(&builder, request)
        .expect("a project with only a package facade should build through the SDK");

    assert!(
        builder.build_ran.get(),
        "an entryless package build must reach ProjectBuilder::build"
    );
}

#[test]
fn external_builder_without_facade_returns_build_error() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_config(project_dir.path());
    let builder = PackageFacadeBuilder {
        build_ran: Cell::new(false),
    };

    let request = BuildRequest::new(project_dir.path());
    let checked = check_project(&builder, request.clone()).expect_err("missing package facade");
    let error = build_project(&builder, request).expect_err("missing package facade");

    assert_eq!(checked, error);
    assert!(!builder.build_ran.get());
    assert_eq!(error.kind(), ErrorKind::Build);
    assert!(error.to_string().contains("@package.moth"), "{error}");
}

#[test]
fn external_builder_requires_a_package_facade_for_entry_projects() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = PackageFacadeBuilder {
        build_ran: Cell::new(false),
    };

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("an entry-only project should fail require_package");

    assert!(!builder.build_ran.get());
    assert_eq!(error.kind(), ErrorKind::Build);
    assert!(error.to_string().contains("@package.moth"), "{error}");
}

#[test]
fn entryless_package_facade_source_error_returns_compilation_error_without_building() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_config(project_dir.path());
    fs::write(
        project_dir.path().join("@package.moth"),
        "stats #= (a = 1\n",
    )
    .expect("should write the failing package facade");
    let builder = RecordingBuildBuilder {
        build_ran: Cell::new(false),
    };

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("a source error in an entryless package facade should fail compilation");

    assert_eq!(error.kind(), ErrorKind::Compilation);
    assert!(
        !builder.build_ran.get(),
        "the builder must not run when compilation fails"
    );
    let rendered_lines = error.messages().join("\n");
    assert!(
        rendered_lines.contains("@package.moth"),
        "the failure must come from the compiled package facade: {rendered_lines}"
    );
    assert!(
        !rendered_lines.contains("No executable entry root"),
        "the facade must be compiled instead of rejected for lacking an entry: {rendered_lines}"
    );
}

/// Records whether `build` ran, so a compilation failure can prove it never did.
struct RecordingBuildBuilder {
    build_ran: Cell<bool>,
}

impl ProjectBuilder for RecordingBuildBuilder {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        BuilderDefinition::new("game").finish()
    }

    fn validate(&self, _: &CompiledProject) -> Result<(), Error> {
        Ok(())
    }

    fn build(
        &self,
        _project: &CompiledProject,
        (): Self::Validated,
        _context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        self.build_ran.set(true);
        Ok(BuildArtifacts::new())
    }
}

/// Registers the `@builder/game/ui` source package installed in `ui_root`.
struct UiPackageBuilder {
    ui_root: PathBuf,
}

impl ProjectBuilder for UiPackageBuilder {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        BuilderDefinition::new("game")
            .source_package(SourcePackage::new("@builder/game/ui").from_dir(&self.ui_root))
            .entry_destination("title", EntryDestination::collected_text())
            .entry_destination(
                "scores",
                EntryDestination::sequence(EntryType::FixedScalar(FixedScalar::I32)),
            )
            .entry_destination(
                "whole_scores",
                EntryDestination::value(EntryType::Collection(Box::new(EntryType::FixedScalar(
                    FixedScalar::I32,
                )))),
            )
            .entry_destination(
                "badge",
                EntryDestination::value(EntryType::exported("@builder/game/ui", "Badge")?),
            )
            .entry_destination(
                "messages",
                EntryDestination::sequence(EntryType::exported("@builder/game/ui", "Message")?),
            )
            .entry_destination(
                "ordinary",
                EntryDestination::value(EntryType::exported("@builder/game/ui", "MaybeMessage")?),
            )
            .entry_destination(
                "notice",
                EntryDestination::value(EntryType::Optional(Box::new(EntryType::exported(
                    "@builder/game/ui",
                    "MaybeMessage",
                )?))),
            )
            .finish()
    }

    fn validate(&self, _: &CompiledProject) -> Result<(), Error> {
        Ok(())
    }

    fn build(
        &self,
        _project: &CompiledProject,
        (): Self::Validated,
        _context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        Ok(BuildArtifacts::new())
    }
}

/// Registers no packages, so a project importing `@builder/game/ui` cannot resolve it.
struct NoPackageBuilder;

impl ProjectBuilder for NoPackageBuilder {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        BuilderDefinition::new("game").finish()
    }

    fn validate(&self, _: &CompiledProject) -> Result<(), Error> {
        Ok(())
    }

    fn build(
        &self,
        _project: &CompiledProject,
        (): Self::Validated,
        _context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        Ok(BuildArtifacts::new())
    }
}

/// Imports official Core source packages without any builder-selected web package.
const CORE_SOURCE_IMPORT_PAGE: &str =
    "@core/html p\n@core/css center\nvalue = [p, center: Hello]\n";

#[test]
fn minimal_sdk_builder_imports_official_core_html_and_css_without_web_packages() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), CORE_SOURCE_IMPORT_PAGE, false);
    let builder = RecordingBuildBuilder {
        build_ran: Cell::new(false),
    };

    build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("official @core/html and @core/css must import without @builder/web/canvas");
    assert!(
        builder.build_ran.get(),
        "compilation of the official Core imports must reach the builder"
    );
}

#[test]
fn minimal_sdk_builder_rejects_removed_flat_core_package_names() {
    for (case, page_source, removed_name) in [
        ("html", "@html p\nvalue = p\n", "html"),
        ("styles", "@styles center\nvalue = center\n", "styles"),
    ] {
        let project_dir = tempfile::tempdir().expect("should create project directory");
        write_project(project_dir.path(), page_source, false);
        let builder = RecordingBuildBuilder {
            build_ran: Cell::new(false),
        };

        let error = build_project(&builder, BuildRequest::new(project_dir.path()))
            .expect_err("the removed flat Core package name must not resolve");
        assert_eq!(error.kind(), ErrorKind::Compilation, "{case}");
        let messages = error.messages().join("\n");
        assert!(
            messages.contains(&format!("dependency '{removed_name}'")),
            "the missing-import diagnostic must name the removed @{removed_name} package: {messages}"
        );
        assert!(
            !builder.build_ran.get(),
            "{case}: a rejected import must not reach the builder"
        );
    }
}

/// A page holding an explicit `.mtf` file value and a qualified `content` constant reference.
const MTF_FILE_VALUE_PAGE: &str =
    "intro #= @intro.mtf::Content\nbody = @intro.mtf::Content\n$runtime\n[: [intro] [body] ]\n";

/// A template body that imports a nested `.mtf` and uses bare `@core/html` and `@core/css`
/// prelude names.
const INTRO_TEMPLATE_SOURCE: &str = "[: intro [p, center: nested [@nested.mtf::Content] ] ]\n";

/// The nested template body reached from `intro.mtf`.
const NESTED_TEMPLATE_SOURCE: &str = "nested template body\n";

/// Proves the public SDK build path compiles `.mtf` content when the builder selects no optional
/// source kinds. The exact folded text is asserted by the crate-internal
/// `compiler_supported_mtf_file_value_and_qualified_content_fold_identically` test, which reads
/// the published constant values.
#[test]
fn minimal_sdk_builder_compiles_mtf_file_values_without_kind_selection() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), MTF_FILE_VALUE_PAGE, false);
    fs::write(project_dir.path().join("intro.mtf"), INTRO_TEMPLATE_SOURCE)
        .expect("should write intro template");
    fs::write(
        project_dir.path().join("nested.mtf"),
        NESTED_TEMPLATE_SOURCE,
    )
    .expect("should write nested template");
    // The minimal SDK builder selects no optional source kinds, so this project proves `.mtf`
    // support is compiler-owned rather than builder-registered.
    let builder = RecordingBuildBuilder {
        build_ran: Cell::new(false),
    };

    let built = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("`.mtf` file values must compile under a builder that selects no source kinds");
    assert!(
        builder.build_ran.get(),
        "a successful template compilation must reach the builder"
    );
    let warnings = built
        .into_warnings()
        .expect("warning finalisation should succeed");
    assert!(
        warnings.is_empty(),
        "the nested template fixture should compile without warnings: {warnings:?}"
    );
}

/// Exposes one host function that takes a `Byte`.
struct ByteParameterBuilder;

impl ProjectBuilder for ByteParameterBuilder {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        BuilderDefinition::new("game")
            .host_package(
                HostPackage::new("@builder/game/platform")
                    .function(HostFunction::new("takes_byte").parameter(HostType::Byte)),
            )
            .finish()
    }

    fn validate(&self, _: &CompiledProject) -> Result<(), Error> {
        Ok(())
    }

    fn build(
        &self,
        _project: &CompiledProject,
        (): Self::Validated,
        _context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        Ok(BuildArtifacts::new())
    }
}

/// Writes a paired `@builder/game/ui` source package whose external surface is its support root.
fn write_ui_paired_package(package_root: &Path) {
    fs::write(
        package_root.join("@mod.moth"),
        "$export\nnormal_value #= \"normal\"\n",
    )
    .expect("should write normal package root");
    fs::write(
        package_root.join("@package.moth"),
        "$export\n@impl greeting\n",
    )
    .expect("should write support package facade");
    fs::write(package_root.join("impl.moth"), "greeting #= \"support\"\n")
        .expect("should write shared package helper");
}

/// Writes a support-only `@builder/game/ui` package root that re-exports shared helper declarations.
fn write_ui_support_package(package_root: &Path) {
    fs::write(
        package_root.join("@package.moth"),
        "$export\n@impl value, Message\n\n$export\nMessage.label\n",
    )
    .expect("should write support package facade");
    fs::write(
        package_root.join("impl.moth"),
        "value #= 7\n\nMessage = ( text String )\n\nlabel {this Message  -> String:\n    return this.text\n}\n",
    )
    .expect("should write shared package helpers");
}

/// Writes a `@builder/game/ui` package root whose only module publishes `greet` through its support facade.
fn write_ui_package(package_root: &Path) {
    fs::write(
        package_root.join("@package.moth"),
        "$export\ngreet {  -> I32:\n    return 1\n}\n",
    )
    .expect("should write package module");
}

/// Writes a `@builder/game/ui` package root that publishes only a normal `@mod.moth` facade.
///
/// A registered Moth-source package must publish its external API through `@package.moth`, so the
/// normal root alone is insufficient even though ordinary modules may use it.
fn write_ui_normal_only_package(package_root: &Path) {
    fs::write(
        package_root.join("@mod.moth"),
        "$export\ngreet {  -> I32:\n    return 1\n}\n",
    )
    .expect("should write normal-only package root");
}

#[test]
fn invalid_source_returns_compilation_error_without_building() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), UNTERMINATED_RECORD_PAGE_SOURCE, false);
    let builder = RecordingBuildBuilder {
        build_ran: Cell::new(false),
    };

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("source with diagnostics should fail the build");

    assert_eq!(error.kind(), ErrorKind::Compilation);
    assert!(
        !builder.build_ran.get(),
        "the builder must not run when compilation fails"
    );
    let rendered_lines = error.messages().join("\n");
    assert!(rendered_lines.contains("@entry.moth"), "{rendered_lines}");
}

#[test]
fn independent_definitions_do_not_share_source_packages() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), UI_IMPORT_PAGE_SOURCE, false);
    let ui_dir = tempfile::tempdir().expect("should create package directory");
    write_ui_package(ui_dir.path());
    let ui_builder = UiPackageBuilder {
        ui_root: ui_dir.path().to_path_buf(),
    };
    let no_package_builder = NoPackageBuilder;

    build_project(&ui_builder, BuildRequest::new(project_dir.path()))
        .expect("the registered @builder/game/ui package should satisfy the import");
    let error = build_project(&no_package_builder, BuildRequest::new(project_dir.path()))
        .expect_err("a builder without @builder/game/ui must not resolve the import");
    assert_eq!(error.kind(), ErrorKind::Compilation);
    build_project(&ui_builder, BuildRequest::new(project_dir.path()))
        .expect("the first builder should still resolve @builder/game/ui after the failing build");
}

#[test]
fn builder_registered_support_only_source_package_publishes_its_support_interface() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(
        project_dir.path(),
        UI_SUPPORT_HELPER_IMPORT_PAGE_SOURCE,
        false,
    );
    let ui_dir = tempfile::tempdir().expect("should create package directory");
    write_ui_support_package(ui_dir.path());
    let builder = UiPackageBuilder {
        ui_root: ui_dir.path().to_path_buf(),
    };

    build_project(&builder, BuildRequest::new(project_dir.path())).expect(
        "a builder-registered support-only package should publish its support interface and import",
    );
}

struct UiInspector<F>(UiPackageBuilder, F);

impl<F: Fn(&CompiledProject) -> Result<(), Error>> ProjectBuilder for UiInspector<F> {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        self.0.definition()
    }

    fn validate(&self, project: &CompiledProject) -> Result<(), Error> {
        (self.1)(project)
    }

    fn build(
        &self,
        _: &CompiledProject,
        (): Self::Validated,
        _: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        Ok(BuildArtifacts::new())
    }
}

fn inspect_ui(ui: &Path, source: &str, inspect: impl Fn(&CompiledProject) -> Result<(), Error>) {
    let project = tempfile::tempdir().unwrap();
    write_project(project.path(), source, false);
    let builder = UiInspector(
        UiPackageBuilder {
            ui_root: ui.to_owned(),
        },
        inspect,
    );
    build_project(&builder, BuildRequest::new(project.path())).unwrap();
}

#[test]
fn child_module_sites_survive_a_shared_aggregate_return() {
    let project = tempfile::tempdir().unwrap();
    write_project(
        project.path(),
        "@child scores, rows\n[in scores, scores]\n[in rows, rows()]\n",
        false,
    );
    let child = project.path().join("child");
    fs::create_dir(&child).unwrap();
    let module = child.join("@mod.moth");
    let source = r#"$export
scores #= [71]

$export
rows #{ -> [[I32]]:
    row ~= [81, 83]
    return [row, row]
}
"#;
    fs::write(&module, source).unwrap();
    let module = module.canonicalize().unwrap();
    let reader = ContentBuilder(|project: &CompiledProject| {
        let mut fragments = project.entries().next().unwrap().fragments();
        let scores = fragments.next().unwrap();
        let score = scores
            .typed_value()
            .unwrap()
            .elements()
            .unwrap()
            .next()
            .unwrap();
        assert_eq!(read_integer(score), 71);
        let site = score.site().expect("child constant");
        assert_eq!(site.path(), Some(module.as_path()));
        assert_eq!(&source[site.byte_range()], "71");
        assert!(site.same_site(scores.element_site(0).unwrap()).unwrap());
        let rows = fragments.next().unwrap();
        let mut items = rows.typed_value().unwrap().elements().unwrap();
        assert_eq!(items.len(), 2);
        let first = items.next().unwrap();
        let second = items.next().unwrap();
        assert!(first.shares_allocation(second).unwrap());
        for (index, row) in [first, second].into_iter().enumerate() {
            let site = row.site().expect("row returned from the child helper");
            assert_eq!(site.path(), Some(module.as_path()));
            assert!(site.same_site(rows.element_site(index).unwrap()).unwrap());
            assert!(row.elements().unwrap().map(read_integer).eq([81, 83]));
        }
        BuildArtifacts::new()
    });
    build_project(&reader, BuildRequest::new(project.path())).unwrap();
}

#[test]
fn folded_entry_elements_keep_their_producing_source() {
    let ui = tempfile::tempdir().unwrap();
    let provider = r#"$export
captured #= [17, 29]

$export
score_table #= (scores = [41, 43])

$export
scores_from_helper #{
    -> [I32]
:
    return captured
}

$export
constructed_scores #{
    -> [I32]
:
    return [53, 59]
}

$export
defaulted #[I32] = [:[from items [I32] = [61, 67]]]

$export
supplied #{values [I32] = [73, 79] -> [I32]:
    return values
}

$export
selected #{enabled Bool, item I32 -> [I32]:
    chosen = if enabled then item else 0
    return [chosen]
}
"#;
    let provider_path = ui.path().join("@package.moth");
    fs::write(&provider_path, provider).unwrap();
    let provider_path = provider_path.canonicalize().unwrap();
    let source = r#"@builder/game/ui captured, score_table, scores_from_helper, constructed_scores, defaulted, supplied, selected
$config
enabled #Bool = true
[in scores, scores_from_helper()]
[in scores, [17, 29]]
[in scores, captured]
[in scores, score_table.scores]
[in scores, constructed_scores()]
[in scores, [defaulted:]]
[in scores, supplied()]
[in scores, selected(enabled, 89)]
"#;
    inspect_ui(ui.path(), source, |project| {
        let entry = project.entries().next().unwrap();
        let expected = [
            (true, [17, 29]),
            (false, [17, 29]),
            (true, [17, 29]),
            (true, [41, 43]),
            (true, [53, 59]),
            (true, [61, 67]),
            (true, [73, 79]),
        ];
        let mut fragments = entry.fragments();
        let selected = fragments.next_back().unwrap();
        let mut values = selected.typed_value().unwrap().elements().unwrap();
        assert_eq!(values.len(), 1);
        let selected = values.next().unwrap();
        assert_eq!(read_integer(selected), 89);
        let site = selected.site().expect("the caller supplied this argument");
        assert_eq!(site.path(), Some(entry.source_path()));
        assert_eq!(&source[site.byte_range()], "89");
        assert_eq!(fragments.len(), expected.len());
        for ((is_provider, expected), fragment) in expected.into_iter().zip(fragments) {
            let (path, text) = if is_provider {
                (provider_path.as_path(), provider)
            } else {
                (entry.source_path(), source)
            };
            let insert = fragment.site().expect("consumer insert");
            assert_eq!(insert.path(), Some(entry.source_path()));
            let sequence = fragment.typed_value().unwrap();
            let site = sequence.site().expect("composed sequence site");
            assert_eq!(site.path(), Some(entry.source_path()));
            assert_eq!(&source[site.byte_range()], "[");
            assert_eq!(site.byte_range().end, insert.byte_range().start);
            let values = sequence.elements().unwrap();
            assert_eq!(values.len(), expected.len());
            for (index, (value, expected)) in values.zip(expected).enumerate().rev() {
                assert_eq!(read_integer(value), expected);
                let site = value.site().expect("folded occurrence site");
                assert_eq!(site.path(), Some(path));
                assert_eq!(&text[site.byte_range()], expected.to_string());
                let element_site = fragment.element_site(index).expect("sequence element site");
                assert!(site.same_site(element_site)?);
            }
            assert!(fragment.element_site(expected.len()).is_none());
        }
        Ok(())
    });
}

#[test]
fn whole_fixed_text_keeps_the_declaring_package_site() {
    let ui = tempfile::tempdir().unwrap();
    let provider = "$export\nBadge as [4 Char]\n$export\ncode #Badge = \"AB\"\n";
    let file = ui.path().join("@package.moth");
    fs::write(&file, provider).unwrap();
    let provider_path = file.canonicalize().unwrap();
    inspect_ui(
        ui.path(),
        "@builder/game/ui code\n[in badge, code]\n",
        |project| {
            let entry = project.entries().next().unwrap();
            let fragment = entry.fragments().next().unwrap();
            let value = fragment.typed_value().unwrap();
            let site = value.site().expect("fixed collection origin");
            assert_eq!(site.path(), Some(provider_path.as_path()));
            let chars: String = value
                .elements()
                .unwrap()
                .map(|element| {
                    let StaticValueKind::Char(character) = element.kind() else {
                        panic!("expected a fixed-capacity character collection");
                    };
                    character
                })
                .collect();
            assert_eq!(chars, "AB");
            Ok(())
        },
    );
}

#[test]
fn whole_entry_collections_keep_their_producing_source() {
    let ui = tempfile::tempdir().unwrap();
    let provider = "$export\ncaptured #= [17, 29]\n\n$export\nempty_scores #[I32] = []\n";
    let provider_path = ui.path().join("@package.moth");
    fs::write(&provider_path, provider).unwrap();
    let provider_path = provider_path.canonicalize().unwrap();

    let cases: [(&str, &[i64], Option<&str>); 3] = [
        ("[in whole_scores, captured]", &[17, 29], Some("[17, 29]")),
        ("[in whole_scores, empty_scores]", &[], Some("[]")),
        ("[in whole_scores:[captured]]", &[17, 29], None),
    ];
    for (insert, expected, literal) in cases {
        let source = format!("@builder/game/ui captured, empty_scores\n{insert}\n");
        inspect_ui(ui.path(), &source, |project| {
            let entry = project.entries().next().unwrap();
            let mut fragments = entry.fragments();
            let fragment = fragments
                .next()
                .expect("one supplied value, even when empty");
            assert_eq!(fragment.destination(), Some("whole_scores"));
            assert!(fragments.next().is_none());
            let insert_site = fragment.site().expect("consumer insert site");
            assert_eq!(insert_site.path(), Some(entry.source_path()));

            let value = fragment.typed_value().expect("single collection value");
            let site = value.site().expect("root collection site");
            let (path, opening) = if let Some(literal) = literal {
                (provider_path.as_path(), provider.find(literal).unwrap())
            } else {
                (entry.source_path(), source.find(insert).unwrap())
            };
            assert_eq!(site.path(), Some(path));
            assert_eq!(site.byte_range(), opening..opening + 1);

            let elements = value.elements().expect("ordered collection");
            assert_eq!(elements.len(), expected.len());
            for (index, (member, &score)) in elements.zip(expected).enumerate() {
                assert_eq!(read_integer(member), score);
                let member_site = member.site().expect("donor element site");
                assert_eq!(member_site.path(), Some(provider_path.as_path()));
                assert_eq!(&provider[member_site.byte_range()], score.to_string());
                assert!(member_site.same_site(fragment.element_site(index).unwrap())?);
            }
            assert!(fragment.element_site(expected.len()).is_none());
            Ok(())
        });
    }
}

#[test]
fn identically_named_bounds_in_separate_modules_are_distinct() {
    let ui = tempfile::tempdir().unwrap();
    for module in ["left", "right"] {
        let root = ui.path().join(module);
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("@mod.moth"),
            r#"$export
DISPLAY_TEXT = {
    display {This -> String}
}

$export
Label = (text String)

display {this Label  -> String:
    return this.text
}


T = DISPLAY_TEXT
$export
Box of T = (value T)

$export
Label.display
"#,
        )
        .unwrap();
    }
    fs::write(
        ui.path().join("@package.moth"),
        r#"$export
@left Box as LeftBox, Label as LeftLabel, DISPLAY_TEXT as LEFT_TEXT
$export
@right Box as RightBox, Label as RightLabel, DISPLAY_TEXT as RIGHT_TEXT

Whole = INTEGER
$export
Count of Whole = (value Whole)

$export
Message = (left LeftBox of LeftLabel, right RightBox of RightLabel, count Count of I32)
"#,
    )
    .unwrap();
    inspect_ui(ui.path(), "[in messages, []]\n", |project| {
        let fragment = project
            .entries()
            .next()
            .unwrap()
            .fragments()
            .next()
            .unwrap();
        let StaticTypeKind::Collection { element, .. } = fragment.value_type().unwrap().kind()
        else {
            panic!("sequence")
        };
        let StaticTypeKind::Custom(schema) = element.kind() else {
            panic!("message")
        };
        let mut bounds = schema.fields().map(|field| {
            let StaticTypeKind::Custom(container) = field.field_type().kind() else {
                panic!("box")
            };
            container
                .parameters()
                .next()
                .unwrap()
                .bounds()
                .next()
                .unwrap()
        });
        let left = bounds.next().unwrap();
        let right = bounds.next().unwrap();
        let numeric = bounds.next().unwrap();
        assert_eq!(numeric.name(), Some("INTEGER"));
        assert_eq!(numeric.module_path(), None);
        assert!(!numeric.same_bound(left)?);
        assert_eq!(left.name(), Some("DISPLAY_TEXT"));
        assert_eq!(left.name(), right.name());
        assert_eq!(left.package_name(), right.package_name());
        assert_ne!(left.module_path(), right.module_path());
        assert!(!left.same_bound(right)?);
        inspect_ui(ui.path(), "[in messages, []]\n", |other| {
            let part = other.entries().next().unwrap().fragments().next().unwrap();
            let StaticTypeKind::Collection { element, .. } = part.value_type().unwrap().kind()
            else {
                panic!("sequence")
            };
            let StaticTypeKind::Custom(schema) = element.kind() else {
                panic!("message")
            };
            let field = schema.fields().next().unwrap();
            let StaticTypeKind::Custom(container) = field.field_type().kind() else {
                panic!("box")
            };
            let foreign = container
                .parameters()
                .next()
                .unwrap()
                .bounds()
                .next()
                .unwrap();
            assert_eq!(
                left.same_bound(foreign).unwrap_err().kind(),
                ErrorKind::Build
            );
            Ok(())
        });
        Ok(())
    });
}

/// The field name and the insert belong to different source databases, even if both files
/// received the same local ID. An unselected alternative has a schema but no value.
#[test]
fn schema_keeps_declared_alternatives_defaults_and_the_defining_package_site() {
    let ui = tempfile::tempdir().unwrap();
    fs::write(ui.path().join("@package.moth"), "$export\n@impl Message\n").unwrap();
    fs::write(
        ui.path().join("impl.moth"),
        r#"shared_rows #{  -> [[I32]]:
    row ~= [3]
    return [row, row]
}

Message = (: Heading = (title String = "Default"), Other = (code I32, rows [[I32]] = shared_rows()))
"#,
    )
    .unwrap();
    inspect_ui(
        ui.path(),
        r#"@builder/game/ui Message as Note
[in messages, []]
[in messages, [Note::Heading("Override"), Note::Heading()]]
"#,
        |project| {
            let entry = project.entries().next().unwrap();
            let mut fragments = entry.fragments();
            let empty = fragments.next().unwrap();
            let full = fragments.next().unwrap();
            let ty = empty.value_type().unwrap();
            assert!(ty.same_type(full.value_type().unwrap())?);
            let StaticTypeKind::Collection {
                element,
                capacity: None,
            } = ty.kind()
            else {
                panic!("expected a growable collection");
            };
            let StaticTypeKind::Custom(schema) = element.kind() else {
                panic!("expected a published choice");
            };
            assert_eq!(schema.name(), Some("Message"));
            assert_eq!(schema.package_name(), "builder/game/ui");
            assert!(
                schema
                    .variants()
                    .map(|variant| variant.name())
                    .eq(["Heading", "Other"])
            );
            let title = schema.variants().next().unwrap().fields().next().unwrap();
            assert_eq!(title.name(), "title");
            assert!(matches!(title.field_type().kind(), StaticTypeKind::Text));
            let default = title.default_value().unwrap();
            let StaticValueKind::Text(text) = default.kind() else {
                panic!("expected a string default");
            };
            assert!(text.pieces().eq([TextPiece::Text("Default")]));
            let declaration = title.declaration_site().expect("provider binding");
            let path = declaration.path().unwrap();
            assert_eq!(path, ui.path().join("impl.moth").canonicalize().unwrap());
            let provider = fs::read_to_string(path).unwrap();
            assert_eq!(&provider[declaration.byte_range()], "title");
            let default_site = default.site().expect("provider default expression");
            assert_eq!(default_site.path(), Some(path));
            assert_eq!(&provider[default_site.byte_range()], r#""Default""#);
            let insert = full.site().expect("consumer insert");
            assert_eq!(insert.path(), Some(entry.source_path()));
            assert!(!insert.same_site(declaration)?);
            let error =
                Error::build_with_related("unsupported field", insert, [declaration, default_site]);
            let primary = error.primary_site().unwrap();
            assert_eq!(primary.path(), insert.path());
            assert_eq!(primary.byte_range(), insert.byte_range());
            let [field, expression] = error.related_sites() else {
                panic!("expected the declaration followed by its default");
            };
            assert_eq!(field.path(), Some(path));
            assert_eq!(field.byte_range(), declaration.byte_range());
            assert_eq!(expression.path(), Some(path));
            assert_eq!(expression.byte_range(), default_site.byte_range());
            assert!(empty.element_site(0).is_none());
            let rows = schema.variants().nth(1).unwrap().fields().nth(1).unwrap();
            let mut defaults = rows.default_value().unwrap().elements().unwrap().rev();
            let last = defaults.next().unwrap();
            let first = defaults.next().unwrap();
            assert!(last.shares_allocation(first)?);
            assert!(defaults.next().is_none());
            for row in [last, first] {
                let mut values = row.elements().unwrap();
                assert_eq!(values.len(), 1);
                let value = values.next().unwrap();
                assert_eq!(read_integer(value), 3);
                let site = value.site().expect("producer of shared row member");
                assert_eq!(site.path(), Some(path));
                assert_eq!(&provider[site.byte_range()], "3");
            }
            let mut messages = full.typed_value().unwrap().elements().unwrap();
            let message = messages.next().unwrap();
            assert!(matches!(message.kind(), StaticValueKind::Choice("Heading")));
            let (concrete, value) = message.field("title").unwrap();
            assert!(concrete.same_type(title.field_type())?);
            let StaticValueKind::Text(text) = value.kind() else {
                panic!("expected title");
            };
            assert!(text.pieces().eq([TextPiece::Text("Override")]));
            assert!(message.field("code").is_none());
            let (_, applied) = messages.next().unwrap().field("title").unwrap();
            let StaticValueKind::Text(text) = applied.kind() else {
                panic!("applied title")
            };
            assert!(text.pieces().eq([TextPiece::Text("Default")]));
            assert!(default_site.same_site(applied.site().expect("applied default expression"))?);
            Ok(())
        },
    );
}

#[test]
fn entry_receivers_use_the_reexported_nominal_without_importing_its_name() {
    let project = tempfile::tempdir().expect("project");
    let ui = tempfile::tempdir().expect("UI package");
    write_ui_support_package(ui.path());
    let builder = UiPackageBuilder {
        ui_root: ui.path().to_owned(),
    };
    write_project(
        project.path(),
        concat!(
            "@builder/game/ui Message as Note\n\n",
            "Caption as Note\n",
            "caption #Caption = Note(\"first\")\n",
            "[in title:Messages]\n[in title:]\n",
            "[in messages:[caption]]\n[in messages, [Note(\"second\")]]\n",
        ),
        false,
    );
    build_project(&builder, BuildRequest::new(project.path()))
        .expect("the same nominal reaches the receiver through a re-export and an alias");

    for (source, code) in [
        (
            "[in messages, [Message(\"not imported\")]]\n",
            "MOTH-RULE-0034",
        ),
        (
            "Message = (text String)\n[in messages, [Message(\"local\")]]\n",
            "MOTH-TYPE-0001",
        ),
    ] {
        write_project(project.path(), source, false);
        let error = build_project(&builder, BuildRequest::new(project.path()))
            .expect_err("a receiver neither imports its name nor accepts a local lookalike");
        assert_eq!(error.kind(), ErrorKind::Compilation, "{error}");
        assert!(
            error.messages().iter().any(|line| line.contains(code)),
            "{error}"
        );
    }
}

#[test]
fn a_demanded_optional_alias_can_invalidate_the_definition_not_the_source() {
    let project = tempfile::tempdir().expect("project");
    let ui = tempfile::tempdir().expect("UI package");
    fs::write(
        ui.path().join("@package.moth"),
        "$export\nMessage = (text String)\n$export\nMaybeMessage as Message?\n",
    )
    .expect("write the facade");
    let builder = UiPackageBuilder {
        ui_root: ui.path().to_owned(),
    };
    write_project(project.path(), "[in ordinary, none]\n", false);
    build_project(&builder, BuildRequest::new(project.path()))
        .expect("using the alias directly does not demand notice's additional optional layer");
    write_project(project.path(), "[in notice, none]\n", false);
    let request = BuildRequest::new(project.path());
    let checked = check_project(&builder, request.clone()).expect_err("invalid demanded alias");
    let error = build_project(&builder, request)
        .expect_err("a builder cannot wrap an already optional export in another optional");
    assert_eq!(checked, error);
    assert_eq!(error.kind(), ErrorKind::InvalidDefinition, "{error}");
    assert!(error.to_string().contains("notice"), "{error}");
}

#[test]
fn only_the_insert_demands_a_missing_or_private_receiver_export() {
    let project = tempfile::tempdir().expect("project");
    let ui = tempfile::tempdir().expect("UI package");
    let builder = UiPackageBuilder {
        ui_root: ui.path().to_owned(),
    };
    for private in ["", "Message = (text String)\n"] {
        fs::write(
            ui.path().join("@package.moth"),
            format!("$export\nsize #= 1\n{private}"),
        )
        .expect("write the facade");
        write_project(project.path(), "[in title:No messages]\n", false);
        build_project(&builder, BuildRequest::new(project.path()))
            .expect("a different insert does not demand Message");

        write_project(
            project.path(),
            "[in title:Messages]\n[in messages, []]\n",
            false,
        );
        let error = build_project(&builder, BuildRequest::new(project.path()))
            .expect_err("even an empty sequence needs a public receiving type");
        assert_eq!(error.kind(), ErrorKind::Compilation, "{error}");
        assert!(
            error.messages().iter().any(|line| {
                line.contains("MOTH-IMPORT-0011|@entry.moth|2:5|") && line.contains("Message")
            }),
            "{error}"
        );
    }
}

#[test]
fn builder_registered_paired_source_package_publishes_its_support_interface() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(
        project_dir.path(),
        "@builder/game/ui greeting\nio.line([: [greeting]])\n",
        false,
    );
    let ui_dir = tempfile::tempdir().expect("should create package directory");
    write_ui_paired_package(ui_dir.path());
    let builder = UiPackageBuilder {
        ui_root: ui_dir.path().to_path_buf(),
    };

    build_project(&builder, BuildRequest::new(project_dir.path())).expect(
        "external consumers must receive the paired package support interface, not its normal root",
    );
}

#[test]
fn builder_registered_normal_only_source_package_is_rejected() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), UI_IMPORT_PAGE_SOURCE, false);
    let ui_dir = tempfile::tempdir().expect("should create package directory");
    write_ui_normal_only_package(ui_dir.path());
    let builder = UiPackageBuilder {
        ui_root: ui_dir.path().to_path_buf(),
    };

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("a registered package with only @mod.moth must not publish a package surface");
    assert_eq!(error.kind(), ErrorKind::Compilation);
    let messages = error.messages().join("\n");
    assert!(
        messages.contains("@package.moth"),
        "the missing-facade diagnostic must name @package.moth: {messages}"
    );
}

#[test]
fn builder_registered_paired_source_package_does_not_expose_its_normal_root() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(
        project_dir.path(),
        "@builder/game/ui normal_value\nvalue = normal_value\n",
        false,
    );
    let ui_dir = tempfile::tempdir().expect("should create package directory");
    write_ui_paired_package(ui_dir.path());
    let builder = UiPackageBuilder {
        ui_root: ui_dir.path().to_path_buf(),
    };

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("external consumers must never observe a paired package's normal root");
    assert_eq!(error.kind(), ErrorKind::Compilation);
    let messages = error.messages().join("\n");
    assert!(
        messages.contains("normal_value"),
        "the diagnostic must name the unexposed declaration: {messages}"
    );
}

#[test]
fn project_local_support_folder_is_visible_without_registration() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(
        project_dir.path(),
        "@markup greeting\nvalue = greeting()\n",
        false,
    );
    // A project copying a package folder gains ordinary project-local support visibility. It is
    // not registered as a Builder or Core package and needs no builder definition entry.
    let markup_root = project_dir.path().join("markup");
    fs::create_dir_all(&markup_root).expect("should create copied support folder");
    fs::write(
        markup_root.join("@package.moth"),
        "$export\n@impl greeting\n",
    )
    .expect("should write copied support facade");
    fs::write(
        markup_root.join("impl.moth"),
        "greeting {  -> String:\n    return \"local\"\n}\n",
    )
    .expect("should write copied support helper");

    let builder = RecordingBuildBuilder {
        build_ran: Cell::new(false),
    };
    build_project(&builder, BuildRequest::new(project_dir.path())).expect(
        "a copied project-local support folder must resolve as an ordinary support package",
    );
    assert!(
        builder.build_ran.get(),
        "a project-local support import must not prevent the build step"
    );
}

#[test]
fn project_local_html_styles_and_css_folders_coexist_with_core_packages() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(
        project_dir.path(),
        "@core/html p\n\
         @core/css center\n\
         @html local_html\n\
         @styles local_style\n\
         @css local_css\n\
         combined #= [: [local_html] [local_style] [local_css]]\n\
         value = [p, center: [combined]]\n\
         $runtime\n[:[value]]\n",
        false,
    );

    // Ordinary project-local folders keep their own ordinary support identity. They neither
    // replace the mandatory Core packages nor inherit Core registration from a copied layout.
    for (folder, export_name, value) in [
        ("html", "local_html", "local html"),
        ("styles", "local_style", "local style"),
        ("css", "local_css", "local css"),
    ] {
        let package_root = project_dir.path().join(folder);
        fs::create_dir_all(&package_root).expect("should create copied support folder");
        fs::write(
            package_root.join("@package.moth"),
            format!("$export\n{export_name} #= \"{value}\"\n"),
        )
        .expect("should write copied support facade");
    }

    let builder = RecordingBuildBuilder {
        build_ran: Cell::new(false),
    };
    build_project(&builder, BuildRequest::new(project_dir.path())).expect(
        "project-local html, styles and css support facades must coexist with Core packages",
    );
    assert!(
        builder.build_ran.get(),
        "a successful mixed local/Core import must reach the builder"
    );
}

#[test]
fn registered_package_private_helper_stays_private() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(
        project_dir.path(),
        "@builder/game/ui hidden\nvalue = hidden\n",
        false,
    );
    let ui_dir = tempfile::tempdir().expect("should create package directory");
    fs::write(
        ui_dir.path().join("@package.moth"),
        "$export\n@impl greeting\n",
    )
    .expect("should write support facade");
    fs::write(
        ui_dir.path().join("impl.moth"),
        "hidden #= \"private\"\n\ngreeting #= hidden\n",
    )
    .expect("should write referenced private helper");
    let builder = UiPackageBuilder {
        ui_root: ui_dir.path().to_path_buf(),
    };

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("a package's private helper must not join its public facade");
    assert_eq!(error.kind(), ErrorKind::Compilation);
    let messages = error.messages().join("\n");
    assert!(
        messages.contains("hidden"),
        "the unexported-helper diagnostic must name the private declaration: {messages}"
    );
}

#[test]
fn project_local_support_folder_private_helper_stays_private() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(
        project_dir.path(),
        "@markup hidden\nvalue = hidden\n",
        false,
    );
    let markup_root = project_dir.path().join("markup");
    fs::create_dir_all(&markup_root).expect("should create copied support folder");
    fs::write(
        markup_root.join("@package.moth"),
        "$export\n@impl greeting\n",
    )
    .expect("should write copied support facade");
    fs::write(
        markup_root.join("impl.moth"),
        "hidden #= \"private\"\n\ngreeting #= hidden\n",
    )
    .expect("should write referenced copied private helper");
    let builder = RecordingBuildBuilder {
        build_ran: Cell::new(false),
    };

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("a copied support folder must not expose private helpers");
    assert_eq!(error.kind(), ErrorKind::Compilation);
    let messages = error.messages().join("\n");
    assert!(
        messages.contains("hidden"),
        "the unexported-helper diagnostic must name the private declaration: {messages}"
    );
}

#[test]
fn host_byte_parameter_accepts_byte_and_rejects_u8() {
    let byte_dir = tempfile::tempdir().expect("should create project directory");
    write_project(byte_dir.path(), HOST_BYTE_PAGE_SOURCE, false);
    let builder = ByteParameterBuilder;

    build_project(&builder, BuildRequest::new(byte_dir.path()))
        .expect("a Byte value should satisfy a Byte parameter");

    let u8_dir = tempfile::tempdir().expect("should create project directory");
    write_project(u8_dir.path(), HOST_U8_PAGE_SOURCE, false);

    let error = build_project(&builder, BuildRequest::new(u8_dir.path()))
        .expect_err("a U8 value must not convert to Byte");

    assert_eq!(error.kind(), ErrorKind::Compilation);
}

/// The values one builder reads through `CompiledProject::settings`.
#[derive(Debug, Default, PartialEq, Eq)]
struct ObservedSettings {
    asset_root: Option<String>,
    debug_overlay: Option<bool>,
    dev_output: Option<String>,
    release_output: Option<String>,
    asset_root_as_bool: Option<bool>,
    debug_overlay_as_string: Option<String>,
}

/// Reads the declared section fields and the reserved output roots through one settings view.
///
/// The wrong-accessor reads pin that a declared field is only visible through its declared type.
fn observe_settings(project: &CompiledProject) -> ObservedSettings {
    let settings: Settings<'_> = project.settings();
    ObservedSettings {
        asset_root: settings.string("asset_root").map(str::to_owned),
        debug_overlay: settings.bool("debug_overlay"),
        dev_output: settings.string("dev_output").map(str::to_owned),
        release_output: settings.string("release_output").map(str::to_owned),
        asset_root_as_bool: settings.bool("asset_root"),
        debug_overlay_as_string: settings.string("debug_overlay").map(str::to_owned),
    }
}

/// Records the resolved settings passed from validation to emission.
#[derive(Default)]
struct SettingsRecordingBuilder {
    observed: RefCell<Option<ObservedSettings>>,
}

impl ProjectBuilder for SettingsRecordingBuilder {
    type Validated = ObservedSettings;

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        BuilderDefinition::new("game")
            .config("game", |config| {
                config.string("asset_root").default("assets");
                config.bool("debug_overlay").default(true);
            })
            .finish()
    }

    fn validate(&self, project: &CompiledProject) -> Result<Self::Validated, Error> {
        Ok(observe_settings(project))
    }

    fn build(
        &self,
        _: &CompiledProject,
        settings: Self::Validated,
        _context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        self.observed.replace(Some(settings));
        Ok(BuildArtifacts::new())
    }
}

/// Declares no config section and records what `build` reads.
#[derive(Default)]
struct SectionlessSettingsBuilder {
    observed: RefCell<Option<ObservedSettings>>,
}

impl ProjectBuilder for SectionlessSettingsBuilder {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        BuilderDefinition::new("game").finish()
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
        self.observed.replace(Some(observe_settings(project)));
        Ok(BuildArtifacts::new())
    }
}

/// Declares a required `game` field and records whether `build` ran.
struct RequiredSectionBuilder {
    build_ran: Cell<bool>,
}

impl ProjectBuilder for RequiredSectionBuilder {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        BuilderDefinition::new("game")
            .config("game", |config| {
                config.string("mode").required();
            })
            .finish()
    }

    fn validate(&self, _: &CompiledProject) -> Result<(), Error> {
        Ok(())
    }

    fn build(
        &self,
        _project: &CompiledProject,
        (): Self::Validated,
        _context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        self.build_ran.set(true);
        Ok(BuildArtifacts::new())
    }
}

/// Writes a one-page project whose config supplies the builder `settings`.
fn write_project_with_builder_settings(project_root: &Path, settings: &str) {
    write_project_with_builder_settings_and_source(project_root, settings, PAGE_SOURCE);
}

fn write_project_with_builder_settings_and_source(
    project_root: &Path,
    settings: &str,
    page_source: &str,
) {
    fs::write(
        project_root.join("@config.moth"),
        format!("[in project_name:docs]\n{settings}"),
    )
    .expect("should write config");
    fs::write(project_root.join("@entry.moth"), page_source).expect("should write page");
}

#[test]
fn builder_section_defaults_apply_when_the_project_omits_the_section() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = SettingsRecordingBuilder::default();

    build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("an omitted optional section should build with its declared defaults");

    assert_eq!(
        builder.observed.borrow().as_ref(),
        Some(&ObservedSettings {
            asset_root: Some("assets".to_owned()),
            debug_overlay: Some(true),
            dev_output: None,
            release_output: None,
            asset_root_as_bool: None,
            debug_overlay_as_string: None,
        })
    );
}

#[test]
fn builder_reads_authored_section_values_and_declared_defaults() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project_with_builder_settings(project_dir.path(), "[in debug_overlay, false]\n");
    let builder = SettingsRecordingBuilder::default();

    build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("an authored section should build");

    let observed = builder.observed.borrow();
    let observed = observed
        .as_ref()
        .expect("the builder should record its settings");
    assert_eq!(
        observed.asset_root_as_bool, None,
        "a string field must not read through the bool accessor"
    );
    assert_eq!(
        observed.debug_overlay_as_string, None,
        "a bool field must not read through the string accessor"
    );

    assert_eq!(
        builder.observed.borrow().as_ref(),
        Some(&ObservedSettings {
            asset_root: Some("assets".to_owned()),
            debug_overlay: Some(false),
            dev_output: None,
            release_output: None,
            asset_root_as_bool: None,
            debug_overlay_as_string: None,
        })
    );
}

#[test]
fn builder_section_accepts_the_builder_own_output_roots() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project_with_builder_settings(
        project_dir.path(),
        "[in dev_output:_custom/dev]\n[in release_output:_custom/release]\n[in asset_root:content]\n",
    );
    let builder = SettingsRecordingBuilder::default();

    build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("a section should accept the automatic output roots");

    assert_eq!(
        builder.observed.borrow().as_ref(),
        Some(&ObservedSettings {
            asset_root: Some("content".to_owned()),
            debug_overlay: Some(true),
            dev_output: None,
            release_output: None,
            asset_root_as_bool: None,
            debug_overlay_as_string: None,
        })
    );
}

#[test]
fn builder_without_a_section_reads_no_settings() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = SectionlessSettingsBuilder::default();

    build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("a builder without a section should build");

    assert_eq!(
        builder.observed.borrow().as_ref(),
        Some(&ObservedSettings::default()),
        "a builder without a section has no readable fields"
    );
}

#[test]
fn builder_section_missing_required_field_is_a_compilation_error() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project_with_builder_settings(project_dir.path(), "");
    let builder = RequiredSectionBuilder {
        build_ran: Cell::new(false),
    };

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("an authored section without its required field should fail compilation");

    assert_eq!(error.kind(), ErrorKind::Compilation);
    assert!(
        !builder.build_ran.get(),
        "the builder must not run when config validation fails"
    );
    assert!(
        error
            .messages()
            .join("\n")
            .contains("requires the setting 'mode'"),
        "{error}"
    );
}

#[test]
fn a_dependency_missing_a_required_setting_is_located_in_its_own_config() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let package = project_dir.path().join("packages/dep/2027.1");
    fs::create_dir_all(&package).expect("should create package directory");
    for (path, source) in [
        (
            project_dir.path().join("@config.moth"),
            "@dep::2027.1\n\n[in project_name:app]\n[in mode:fast]\n",
        ),
        (
            package.join("@config.moth"),
            "[in project_name:dep]\n[in version:2027.1]\n",
        ),
        (package.join("@package.moth"), "$export\nname #= \"dep\"\n"),
    ] {
        fs::write(path, source).expect("should write source");
    }
    let builder = RequiredSectionBuilder {
        build_ran: Cell::new(false),
    };

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("the dependency omits a required setting");

    let messages = error.messages().join("\n");
    assert!(
        messages.contains("packages/dep/2027.1/@config.moth")
            && messages.contains("requires the setting 'mode'"),
        "{messages}"
    );
}

#[test]
fn omitted_required_builder_section_is_a_compilation_error() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = RequiredSectionBuilder {
        build_ran: Cell::new(false),
    };

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("a project that omits a required section should fail compilation");

    assert_eq!(error.kind(), ErrorKind::Compilation);
    assert!(
        !builder.build_ran.get(),
        "the builder must not run when config validation fails"
    );
    assert!(
        error
            .messages()
            .join("\n")
            .contains("requires the setting 'mode'"),
        "{error}"
    );
}

#[test]
fn builder_section_unknown_field_is_a_compilation_error() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project_with_builder_settings(project_dir.path(), "[in font:serif]\n");
    let builder = SettingsRecordingBuilder::default();

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("an undeclared section field should fail compilation");

    assert_eq!(error.kind(), ErrorKind::Compilation);
    assert!(
        builder.observed.borrow().is_none(),
        "the builder must not run when config validation fails"
    );
    assert!(
        error
            .messages()
            .join("\n")
            .contains("Unknown setting 'font'"),
        "{error}"
    );
}

#[test]
fn builder_section_wrong_value_type_is_a_compilation_error() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project_with_builder_settings(project_dir.path(), "[in asset_root, 3]\n");
    let builder = SettingsRecordingBuilder::default();

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("a non-string value for a string field should fail compilation");

    assert_eq!(error.kind(), ErrorKind::Compilation);
    assert!(
        builder.observed.borrow().is_none(),
        "the builder must not run when config validation fails"
    );
    assert!(
        error.messages().join("\n").contains("Expected `String`"),
        "{error}"
    );
}

/// Requests the native Wasm capability, records the failure and publishes a fallback artefact.
struct NativeWasmProbeBuilder {
    observed: RefCell<Option<Error>>,
}

impl ProjectBuilder for NativeWasmProbeBuilder {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        BuilderDefinition::new("game").finish()
    }

    fn validate(&self, _: &CompiledProject) -> Result<(), Error> {
        Ok(())
    }

    fn build(
        &self,
        project: &CompiledProject,
        (): Self::Validated,
        context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        let package = project.require_package()?;
        let error = context
            .compile_wasm(package)
            .expect_err("the test builder expected native Wasm compilation to be unavailable");
        self.observed.replace(Some(error));

        // A missing capability is not a failed build, so the builder still publishes its own
        // artefact.
        let mut artifacts = BuildArtifacts::new();
        artifacts.add("game.report", "native wasm unavailable")?;
        Ok(artifacts)
    }
}

#[test]
fn compile_wasm_reports_the_unavailable_capability_and_the_build_still_publishes() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, true);
    let builder = NativeWasmProbeBuilder {
        observed: RefCell::new(None),
    };

    let request = BuildRequest::new(project_dir.path()).profile(BuildProfile::Release);
    let output_root = project_dir.path().join("_release");
    check_project(&builder, request.clone()).expect("checking needs no Wasm capability");
    assert!(builder.observed.borrow().is_none());
    assert_path_missing(&output_root);
    assert_path_missing(&project_dir.path().join("_dev"));

    let built = build_project(&builder, request)
        .expect("the project should still build when native Wasm is unavailable");
    built
        .write_outputs()
        .expect("a build that handled the capability error should still publish");
    assert_eq!(
        fs::read_to_string(output_root.join("game.report")).unwrap(),
        "native wasm unavailable"
    );

    let error = builder
        .observed
        .borrow()
        .clone()
        .expect("build must reach compile_wasm");
    assert_eq!(error.kind(), ErrorKind::UnsupportedCapability);
    let rendered = error.to_string();
    assert!(
        rendered.contains("Wasm compilation of a project package"),
        "the error must name the missing capability: {rendered}"
    );
    assert!(
        rendered.contains("not available in this compiler yet"),
        "the error must state the capability is unavailable: {rendered}"
    );
}

/// The artefacts one SDK test build records and whether its `build` step fails.
#[derive(Default)]
struct ArtefactPlan {
    artefacts: Vec<(String, Vec<u8>)>,
    fail_build: bool,
}

/// Publishes a test-selected artefact set through `BuildArtifacts`.
struct ArtefactBuilder {
    plan: RefCell<ArtefactPlan>,
}

impl ArtefactBuilder {
    fn new(artefacts: &[(&str, &[u8])]) -> Self {
        let builder = Self {
            plan: RefCell::new(ArtefactPlan::default()),
        };
        builder.set(artefacts);
        builder
    }

    fn set(&self, artefacts: &[(&str, &[u8])]) {
        self.plan.borrow_mut().artefacts = artefacts
            .iter()
            .map(|(path, bytes)| ((*path).to_owned(), bytes.to_vec()))
            .collect();
    }

    fn fail_build(&self) {
        self.plan.borrow_mut().fail_build = true;
    }
}

impl ProjectBuilder for ArtefactBuilder {
    type Validated = ();

    fn definition(&self) -> Result<BuilderDefinition, Error> {
        BuilderDefinition::new("game")
            .config("game", |config| {
                config.string("asset_root").default("assets");
            })
            .finish()
    }

    fn validate(&self, _: &CompiledProject) -> Result<(), Error> {
        Ok(())
    }

    fn build(
        &self,
        _project: &CompiledProject,
        (): Self::Validated,
        _context: &mut BuildContext,
    ) -> Result<BuildArtifacts, Error> {
        let plan = self.plan.borrow();
        if plan.fail_build {
            return Err(Error::build("The test builder was told to fail."));
        }

        let mut artifacts = BuildArtifacts::new();
        for (path, bytes) in &plan.artefacts {
            artifacts.add(path, bytes.clone())?;
        }
        Ok(artifacts)
    }
}

/// The compiler's output manifest filename, observed as an ordinary emitted file by an SDK
/// consumer that has no access to the crate-private constant.
const MANIFEST_FILENAME: &str = ".moth_manifest";

fn read_manifest(output_root: &Path) -> String {
    fs::read_to_string(output_root.join(MANIFEST_FILENAME)).expect("manifest should exist")
}

fn assert_path_missing(path: &Path) {
    assert!(!path.exists(), "{} should not exist", path.display());
}

/// Replaces the project root's authored and canonical spellings with `<project>`.
///
/// Temporary directories can have two spellings for one location: macOS resolves `/var` through
/// `/private/var`, and Windows renders the same path with backslashes. Normalise both spellings
/// and both separators so the diagnostic comparison covers the location and message parts, not
/// the host's spelling. Longer spellings are replaced first so a canonical prefix cannot be
/// shortened into a broken partial match.
fn normalize_project_paths(rendered: &str, project_root: &Path) -> String {
    // Both sides drop Windows' verbatim prefix so a canonical `\\?\C:\...` spelling and an
    // authored `C:\...` spelling compare as the same location.
    let mut normalized = rendered.replace('\\', "/").replace("//?/", "");
    let mut spellings = vec![project_root.to_path_buf()];
    if let Ok(canonical) = fs::canonicalize(project_root) {
        spellings.push(canonical);
    }
    spellings.sort_by_key(|spelling| std::cmp::Reverse(spelling.as_os_str().len()));
    for spelling in spellings {
        let spelling = spelling
            .to_string_lossy()
            .replace('\\', "/")
            .replace("//?/", "");
        normalized = normalized.replace(&spelling, "<project>");
    }
    normalized
}

/// Renders the ownership-conflict error for a project whose builder authors `_custom/dev`.
///
/// The first publication creates the manifest under the authored root, then a foreign builder
/// manifest forces the second publication to fail against that retained output.
fn ownership_conflict_message(page_source: &str) -> String {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project_with_builder_settings_and_source(
        project_dir.path(),
        "[in dev_output:_custom/dev]\n",
        page_source,
    );
    let builder = ArtefactBuilder::new(&[("game.wasm", b"bytes")]);

    let first = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the first build should succeed");
    first
        .write_outputs()
        .expect("the first build should publish");
    let output_root = project_dir.path().join("_custom/dev");
    fs::write(
        output_root.join(MANIFEST_FILENAME),
        "# moth-manifest v4\n# builder: html\n# profile: dev\n# managed_extensions: .html,.js,.wasm\nindex.html\n",
    )
    .expect("should write a foreign builder manifest");

    let second = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the second build should compile");
    let error = second
        .write_outputs()
        .expect_err("a foreign manifest owner should fail publication");

    assert_eq!(error.kind(), ErrorKind::Build, "{error}");
    let rendered = error.messages().join("\n");
    normalize_project_paths(&rendered, project_dir.path())
}

#[test]
fn compiler_warnings_return_from_successful_publication() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), DUPLICATE_LITERAL_PAGE_SOURCE, false);
    let builder = ArtefactBuilder::new(&[("game.wasm", b"bytes")]);

    let built = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("warning-only project should build");
    let outputs = built.write_outputs().expect("the build should publish");

    assert_eq!(
        outputs.warnings().len(),
        3,
        "a successful publication must return the frozen compiler warnings"
    );
    assert!(
        outputs.warnings().iter().all(|warning| {
            warning.starts_with("W|MOTH-RULE-0022|")
                && warning.split('|').nth(2) == Some("@entry.moth")
        }),
        "frozen warnings must retain their stable code and authored source path"
    );
    assert!(project_dir.path().join("_dev/game.wasm").is_file());
}

#[test]
fn into_warnings_returns_warnings_without_writing_output() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), DUPLICATE_LITERAL_PAGE_SOURCE, false);
    let builder = ArtefactBuilder::new(&[("game.wasm", b"published")]);

    let first = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the first build should succeed");
    first
        .write_outputs()
        .expect("the first build should publish");
    let output_root = project_dir.path().join("_dev");
    let published = fs::read(output_root.join("game.wasm")).expect("artefact should exist");
    let manifest = read_manifest(&output_root);

    builder.set(&[("new.wasm", b"new")]);
    let second = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the second build should compile");
    let warnings = second
        .into_warnings()
        .expect("warning finalisation should succeed");

    assert_eq!(warnings.len(), 3);
    assert!(warnings.iter().all(|warning| {
        warning.starts_with("W|MOTH-RULE-0022|") && warning.split('|').nth(2) == Some("@entry.moth")
    }));
    assert_path_missing(&output_root.join("new.wasm"));
    assert_eq!(
        fs::read(output_root.join("game.wasm")).expect("previous artefact should remain"),
        published
    );
    assert_eq!(read_manifest(&output_root), manifest);
}

#[test]
fn located_output_diagnostics_match_with_and_without_compiler_warnings() {
    let without_warnings = ownership_conflict_message(PAGE_SOURCE);
    let with_warnings = ownership_conflict_message(DUPLICATE_LITERAL_PAGE_SOURCE);

    assert_eq!(
        with_warnings, without_warnings,
        "staged compiler warnings must not change the located output diagnostic"
    );
    assert!(
        with_warnings.contains("@config.moth"),
        "the late output diagnostic must retain its authored source location: {with_warnings}"
    );
    assert!(
        with_warnings.contains("_custom/dev"),
        "the late output diagnostic must name the authored output root: {with_warnings}"
    );
    assert!(
        !with_warnings.contains("MOTH-RULE-0022"),
        "a failed publication must discard staged compiler warnings: {with_warnings}"
    );
}

#[test]
fn external_builder_publishes_artefacts_under_the_default_dev_root() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = ArtefactBuilder::new(&[
        ("game.wasm", b"\0asm-test-bytes"),
        ("a/b.bin", b"nested-bytes"),
    ]);

    let built = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("a project with an artefact should build");
    let outputs = built.write_outputs().expect("outputs should publish");
    assert!(outputs.warnings().is_empty());

    let output_root = project_dir.path().join("_dev");
    assert_eq!(outputs.output_root(), output_root);
    assert_eq!(
        outputs.written_paths(),
        &[PathBuf::from("game.wasm"), PathBuf::from("a/b.bin")],
        "written paths are relative to the output root, including nested artefacts"
    );
    assert_eq!(
        fs::read(output_root.join("game.wasm")).expect("artefact should be written"),
        b"\0asm-test-bytes".to_vec()
    );
    assert_eq!(
        fs::read(output_root.join("a/b.bin")).expect("nested artefact should be written"),
        b"nested-bytes".to_vec()
    );
    assert!(outputs.output_warnings().is_empty());
}

#[test]
fn external_builder_publishes_under_the_release_root_for_a_release_request() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = ArtefactBuilder::new(&[("game.wasm", b"release-bytes")]);

    let request = BuildRequest::new(project_dir.path()).profile(BuildProfile::Release);
    let built = build_project(&builder, request).expect("release project should build");
    let outputs = built
        .write_outputs()
        .expect("release outputs should publish");

    let output_root = project_dir.path().join("_release");
    assert_eq!(outputs.output_root(), output_root);
    assert_eq!(
        fs::read(output_root.join("game.wasm")).expect("artefact should be written"),
        b"release-bytes".to_vec()
    );
    assert_path_missing(&project_dir.path().join("_dev"));
}

#[test]
fn builder_authored_output_root_is_honoured() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project_with_builder_settings(project_dir.path(), "[in dev_output:_custom/dev]\n");
    let builder = ArtefactBuilder::new(&[("game.wasm", b"custom-root-bytes")]);

    let built = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("a project with a custom output root should build");
    let outputs = built.write_outputs().expect("outputs should publish");

    let output_root = project_dir.path().join("_custom/dev");
    assert_eq!(outputs.output_root(), output_root);
    assert_eq!(
        fs::read(output_root.join("game.wasm")).expect("artefact should be written"),
        b"custom-root-bytes".to_vec()
    );
    assert_path_missing(&project_dir.path().join("_dev"));
}

#[test]
fn failed_compilation_and_failed_build_leave_published_outputs_untouched() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = ArtefactBuilder::new(&[("game.wasm", b"first-build")]);

    let first = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the first build should succeed");
    first
        .write_outputs()
        .expect("the first build should publish");
    let output_root = project_dir.path().join("_dev");
    let published = fs::read(output_root.join("game.wasm")).expect("artefact should exist");
    let manifest = read_manifest(&output_root);

    fs::write(
        project_dir.path().join("@entry.moth"),
        UNTERMINATED_RECORD_PAGE_SOURCE,
    )
    .expect("should write invalid source");
    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("invalid source should fail compilation");
    assert_eq!(error.kind(), ErrorKind::Compilation);
    assert_eq!(
        fs::read(output_root.join("game.wasm")).expect("artefact should remain"),
        published
    );
    assert_eq!(read_manifest(&output_root), manifest);

    write_project(project_dir.path(), PAGE_SOURCE, false);
    builder.fail_build();
    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("a failing builder should fail the build");
    assert_eq!(error.kind(), ErrorKind::Build);
    assert_eq!(
        fs::read(output_root.join("game.wasm")).expect("artefact should remain"),
        published
    );
    assert_eq!(read_manifest(&output_root), manifest);
}

fn write_logo_project(root: &Path) {
    write_project(
        root,
        "[:[@assets/logo.svg]]\n[:[@assets/logo.svg]]\n[:[@other/logo.svg]]\n",
        false,
    );
    for folder in ["assets", "other"] {
        fs::create_dir(root.join(folder)).unwrap();
        fs::write(root.join(folder).join("logo.svg"), b"original").unwrap();
    }
}

fn logo_origins(project: &CompiledProject) -> impl Iterator<Item = ResourceOrigin<'_>> {
    project
        .entries()
        .next()
        .unwrap()
        .fragments()
        .flat_map(|fragment| fragment.text().unwrap().pieces())
        .filter_map(|piece| match piece {
            TextPiece::Resource(origin, _) => Some(origin),
            _ => None,
        })
}

#[test]
fn placed_urls_use_the_escape_depth_of_each_occurrence() {
    let project = tempfile::tempdir().unwrap();
    write_project(
        project.path(),
        "[:[@logo.svg]|[$escape_html:[@logo.svg]]|[$escape_html:[$escape_html:[@logo.svg]]]]\n",
        false,
    );
    fs::write(project.path().join("logo.svg"), b"original").unwrap();
    let builder = ContentBuilder(|project: &CompiledProject| {
        let mut rendered = String::new();
        let mut outputs = BuildArtifacts::new();
        let first = logo_origins(project).next().unwrap();
        for fragment in project.entries().next().unwrap().fragments() {
            for piece in fragment.text().unwrap().pieces() {
                match piece {
                    TextPiece::Text(text) => rendered.push_str(text),
                    TextPiece::Resource(origin, depth) => {
                        assert!(origin == first);
                        TextPiece::append_placed_url(&mut rendered, "a&b.svg", depth);
                    }
                    _ => panic!("unexpected URL kind"),
                }
            }
        }
        assert_eq!(rendered, "a&b.svg|a&amp;b.svg|a&amp;amp;b.svg");
        outputs.add_resource("a&b.svg", first).unwrap();
        outputs
    });
    let built = build_project(&builder, BuildRequest::new(project.path())).unwrap();
    let output = built.write_outputs().unwrap();
    assert_eq!(
        fs::read(output.output_root().join("a&b.svg")).unwrap(),
        b"original"
    );
}

#[test]
fn resource_root_sdk_preserves_owner_directories_without_fabricating_modules() {
    let project = tempfile::tempdir().unwrap();
    write_logo_project(project.path());
    for name in ["assets", "other"] {
        fs::write(project.path().join(name).join("@resources.moth"), "").unwrap();
    }
    let builder = ContentBuilder(|project: &CompiledProject| {
        let mut origins = logo_origins(project);
        let first = origins.next().unwrap();
        assert!(first == origins.next().unwrap());
        let second = origins.next().unwrap();
        assert!(first != second);
        for (origin, directory) in [(first, "assets"), (second, "other")] {
            assert_eq!(origin.package_name(), "docs");
            assert_eq!(origin.owner_directory(), Some(directory));
            assert_eq!(origin.logical_path(), "logo.svg");
            assert_eq!(origin.module_path(), None);
            assert_eq!(origin.provider_kind(), None);
        }
        let mut outputs = BuildArtifacts::new();
        outputs.add_resource("logo.svg", first).unwrap();
        let error = outputs.add_resource("logo.svg", second).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Build);
        let [related] = error.related_sites() else {
            panic!("{error}");
        };
        let primary = error.primary_site().unwrap();
        assert_eq!(primary.path(), related.path());
        let entry = primary.path().unwrap();
        assert!(entry.ends_with("@entry.moth"));
        let source = fs::read_to_string(entry).unwrap();
        let line = "[:[@assets/logo.svg]]\n".len();
        assert!(related.byte_range().start < line);
        assert!((2 * line..source.len()).contains(&primary.byte_range().start));
        for path in ["assets/logo.svg", "other/logo.svg"] {
            assert!(error.to_string().contains(path), "{error}");
        }
        outputs.add_resource("second.svg", second).unwrap();
        outputs
    });
    let built = build_project(&builder, BuildRequest::new(project.path())).unwrap();
    fs::write(
        project.path().join("other/@resources.moth"),
        "-- valid edit",
    )
    .unwrap();
    fs::write(project.path().join("other/logo.svg"), b"updated").unwrap();
    let output = built.write_outputs().unwrap();
    assert_eq!(
        fs::read(output.output_root().join("second.svg")).unwrap(),
        b"updated"
    );
    assert_eq!(
        fs::read(output.output_root().join("logo.svg")).unwrap(),
        b"original"
    );
}

#[test]
fn resource_root_sdk_rejects_changed_authority_before_writing_outputs() {
    for change in [
        "root module",
        "root config",
        "nested module",
        "nested resource marker",
        "new normal ancestor",
        "new entry ancestor",
        "removed granting entry",
        #[cfg(unix)]
        "redirected granting entry",
        #[cfg(unix)]
        "linked ancestor config",
        #[cfg(unix)]
        "linked config above grant",
        "invalid marker",
        "removed marker",
        "non-regular marker",
        "non-regular target",
        #[cfg(unix)]
        "substituted target",
    ] {
        let project = tempfile::tempdir().unwrap();
        let mut owner = project.path().to_path_buf();
        if change == "linked config above grant" {
            owner.push("site");
            fs::create_dir(&owner).unwrap();
        }
        write_config(project.path());
        fs::write(
            owner.join("@entry.moth"),
            "[:[@examples/nested/hello.moth]]\n",
        )
        .unwrap();
        let group = owner.join("group");
        let examples = group.join("examples");
        let nested = examples.join("nested");
        fs::create_dir_all(&nested).unwrap();
        let marker = examples.join("@resources.moth");
        let target = nested.join("hello.moth");
        fs::write(&marker, "-- note").unwrap();
        fs::write(&target, b"original example").unwrap();

        let page_bytes = Cell::new(&b"last page"[..]);
        let builder = ContentBuilder(|project: &CompiledProject| {
            let example = logo_origins(project).next().unwrap();
            let mut outputs = BuildArtifacts::new();
            outputs.add("index.html", page_bytes.get()).unwrap();
            outputs.add_resource("example.moth", example).unwrap();
            outputs
        });
        let request = BuildRequest::new(project.path());
        let built = build_project(&builder, request.clone()).unwrap();
        fs::write(&target, b"public example").unwrap();
        let published = built.write_outputs().unwrap();
        let output_root = published.output_root();
        let manifest = read_manifest(output_root);
        assert_eq!(
            fs::read(output_root.join("example.moth")).unwrap(),
            b"public example"
        );

        page_bytes.set(b"new page");
        let built = build_project(&builder, request).unwrap();
        fs::write(&target, b"private replacement").unwrap();
        match change {
            "root module" => fs::write(examples.join("@mod.moth"), "").unwrap(),
            "root config" => fs::write(examples.join("@config.moth"), "").unwrap(),
            "nested module" => fs::write(nested.join("@package.moth"), "").unwrap(),
            "nested resource marker" => fs::write(nested.join("@resources.moth"), "").unwrap(),
            "new normal ancestor" => fs::write(group.join("@mod.moth"), "").unwrap(),
            "new entry ancestor" => fs::write(group.join("@entry.moth"), "").unwrap(),
            "removed granting entry" => {
                fs::remove_file(project.path().join("@entry.moth")).unwrap()
            }
            #[cfg(unix)]
            "redirected granting entry" => {
                let entry = project.path().join("@entry.moth");
                fs::remove_file(&entry).unwrap();
                std::os::unix::fs::symlink(std::env::current_exe().unwrap(), entry).unwrap();
            }
            #[cfg(unix)]
            "linked ancestor config" => {
                std::os::unix::fs::symlink(&target, group.join("@config.moth")).unwrap();
            }
            #[cfg(unix)]
            "linked config above grant" => {
                let config = project.path().join("@config.moth");
                fs::remove_file(&config).unwrap();
                std::os::unix::fs::symlink(&target, config).unwrap();
            }
            "invalid marker" => fs::write(&marker, "invalid").unwrap(),
            "removed marker" => fs::remove_file(&marker).unwrap(),
            "non-regular marker" => {
                fs::remove_file(&marker).unwrap();
                fs::create_dir(&marker).unwrap();
            }
            "non-regular target" => {
                fs::remove_file(&target).unwrap();
                fs::create_dir(&target).unwrap();
            }
            #[cfg(unix)]
            "substituted target" => {
                fs::remove_file(&target).unwrap();
                std::os::unix::fs::symlink(project.path().join("@entry.moth"), &target).unwrap();
            }
            _ => unreachable!(),
        }

        let error = built
            .write_outputs()
            .expect_err("a stale build must not write any output");
        assert_eq!(error.kind(), ErrorKind::Infrastructure, "{change}: {error}");
        assert!(
            error.to_string().contains("hello.moth"),
            "{change}: {error}"
        );
        assert_eq!(
            fs::read(output_root.join("index.html")).unwrap(),
            b"last page",
            "{change}"
        );
        assert_eq!(
            fs::read(output_root.join("example.moth")).unwrap(),
            b"public example",
            "{change}"
        );
        assert_eq!(read_manifest(output_root), manifest, "{change}");
    }
}

#[test]
fn resource_reservations_share_artefact_path_checks_and_defer_reads_until_publication() {
    let directory = tempfile::tempdir().unwrap();
    write_logo_project(directory.path());
    let marker = directory.path().join("assets/@resources.moth");
    fs::write(&marker, "").unwrap();
    let request = BuildRequest::new(directory.path());
    let builder = ContentBuilder(|project: &CompiledProject| {
        let mut origins = logo_origins(project);
        let logo = origins.next().unwrap();
        let repeated = origins.next().unwrap();
        let other = origins.next().unwrap();

        let mut outputs = BuildArtifacts::new();
        outputs.add_resource("icons/logo.svg", repeated).unwrap();
        outputs.add_resource("icons/logo.svg", logo).unwrap();
        let conflict = outputs.add_resource("icons/logo.svg", other).unwrap_err();
        for path in ["icons/logo.svg", "assets/logo.svg", "other/logo.svg"] {
            assert!(conflict.to_string().contains(path), "{conflict}");
        }
        let [first] = conflict.related_sites() else {
            panic!("{conflict}")
        };
        let second = conflict.primary_site().unwrap();
        assert_eq!(first.path(), second.path());
        let line = "[:[@assets/logo.svg]]\n".len();
        assert!((line..2 * line).contains(&first.byte_range().start));
        assert!(second.byte_range().start >= 2 * line);
        assert!(first.byte_range().end <= second.byte_range().start);
        let folded = outputs.add_resource("icons/LOGO.svg", other).unwrap_err();
        assert_eq!(folded.primary_site(), Some(second));
        assert_eq!(folded.related_sites(), conflict.related_sites());
        for (path, origin) in [
            ("ICONS/other.svg", other),
            ("icons/LOGO.svg", logo),
            (MANIFEST_FILENAME, logo),
        ] {
            let error = outputs.add_resource(path, origin).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Build, "{path}: {error}");
            assert!(error.to_string().contains(path), "{error}");
        }

        let mut reverse = BuildArtifacts::new();
        reverse.add_resource("ICONS/other.svg", other).unwrap();
        assert_eq!(
            reverse
                .add_resource("icons/logo.svg", logo)
                .unwrap_err()
                .kind(),
            ErrorKind::Build
        );
        for path in [
            "icons/LOGO.svg",
            "ICONS",
            "icons/logo.svg/child",
            "ICONS/data.bin",
        ] {
            let error = outputs.add(path, b"bytes").unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Build, "{path}: {error}");
            assert!(error.to_string().contains(path), "{error}");

            let mut bytes_first = BuildArtifacts::new();
            bytes_first.add(path, b"bytes").unwrap();
            let error = bytes_first
                .add_resource("icons/logo.svg", logo)
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Build, "{path}: {error}");
            assert!(error.to_string().contains(path), "{error}");
        }
        outputs
    });

    let built = build_project(&builder, request.clone()).unwrap();
    // A bare URL has no compile-time byte snapshot. Only the writer needs its contents.
    fs::write(directory.path().join("assets/logo.svg"), b"updated").unwrap();
    let outputs = built.write_outputs().unwrap();
    assert_eq!(outputs.written_paths(), &[PathBuf::from("icons/logo.svg")]);
    let published = outputs.output_root().join("icons/logo.svg");
    assert_eq!(fs::read(&published).unwrap(), b"updated");

    let empty = ContentBuilder(|_: &CompiledProject| BuildArtifacts::new());
    let built = build_project(&empty, request).unwrap();
    fs::write(&marker, "invalid").unwrap();
    fs::remove_file(directory.path().join("assets/logo.svg")).unwrap();
    built.write_outputs().unwrap();
    assert_path_missing(&published);
    assert!(!read_manifest(outputs.output_root()).contains("logo.svg"));
}

#[test]
fn equal_logical_paths_do_not_authorise_foreign_resource_reservations() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    write_logo_project(first.path());
    write_logo_project(second.path());

    let retained = RefCell::new(BuildArtifacts::new());
    let reserve = ContentBuilder(|project: &CompiledProject| {
        let logo = logo_origins(project).next().unwrap();
        retained
            .borrow_mut()
            .add_resource("logo.svg", logo)
            .unwrap();
        BuildArtifacts::new()
    });
    build_project(&reserve, BuildRequest::new(first.path())).unwrap();

    // The first compilation is gone. The second has the same project name, module and asset.
    let reuse = ContentBuilder(|project: &CompiledProject| {
        let logo = logo_origins(project).next().unwrap();
        let mut stale = retained.take();
        for path in ["logo.svg", "another.svg"] {
            let error = stale.add_resource(path, logo).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Build);
            assert!(
                error.to_string().contains("different compilations"),
                "{error}"
            );
        }
        stale
    });
    let error = build_project(&reuse, BuildRequest::new(second.path())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Build);
    assert!(
        error.to_string().contains("different compilations"),
        "{error}"
    );
    assert_path_missing(&second.path().join("_dev"));
}

#[test]
fn artefact_paths_are_validated_when_recorded() {
    for (path, expected_fragment) in [
        ("/absolute.bin", "/absolute.bin"),
        ("../escape.bin", "../escape.bin"),
        ("", "empty"),
    ] {
        let mut artifacts = BuildArtifacts::new();
        let error = artifacts
            .add(path, b"bytes")
            .expect_err("an invalid artefact path should be rejected");

        assert_eq!(error.kind(), ErrorKind::Build, "{path:?}");
        assert!(
            error.to_string().contains(expected_fragment),
            "{path:?}: {error}"
        );
    }
}

#[test]
fn artefact_paths_cannot_claim_the_build_manifest() {
    let mut artifacts = BuildArtifacts::new();
    let error = artifacts
        .add(MANIFEST_FILENAME, b"bytes")
        .expect_err("the build manifest path is reserved");

    assert_eq!(error.kind(), ErrorKind::Build);
    assert!(error.to_string().contains(MANIFEST_FILENAME), "{error}");
}

#[test]
fn duplicate_artefact_paths_collide_by_case_folded_identity() {
    let mut artifacts = BuildArtifacts::new();
    artifacts
        .add("game.wasm", b"first")
        .expect("the first artefact should be recorded");

    let error = artifacts
        .add("GAME.WASM", b"second")
        .expect_err("a case-only duplicate should collide");

    assert_eq!(error.kind(), ErrorKind::Build);
    assert!(error.to_string().contains("GAME.WASM"), "{error}");
}

#[test]
fn file_and_descendant_artefacts_conflict_in_both_orders() {
    let mut file_first = BuildArtifacts::new();
    file_first
        .add("asset", b"file")
        .expect("the parent artefact should be recorded");
    let error = file_first
        .add("asset/child.bin", b"child")
        .expect_err("a descendant of a file artefact should conflict");
    assert_eq!(error.kind(), ErrorKind::Build);
    assert!(error.to_string().contains("'asset'"), "{error}");
    assert!(error.to_string().contains("'asset/child.bin'"), "{error}");

    let mut descendant_first = BuildArtifacts::new();
    descendant_first
        .add("asset/child.bin", b"child")
        .expect("the descendant artefact should be recorded");
    let error = descendant_first
        .add("ASSET", b"file")
        .expect_err("a case-folded parent of a recorded descendant should conflict");
    assert_eq!(error.kind(), ErrorKind::Build);
    assert!(error.to_string().contains("'ASSET'"), "{error}");
    assert!(error.to_string().contains("'asset/child.bin'"), "{error}");

    let mut nested_ancestor = BuildArtifacts::new();
    nested_ancestor
        .add("asset/icons/logo.bin", b"logo")
        .expect("the nested artefact should be recorded");
    let error = nested_ancestor
        .add("asset/icons", b"icons")
        .expect_err("a multi-component ancestor should conflict");
    assert_eq!(error.kind(), ErrorKind::Build);
}

#[test]
fn write_failure_is_reported_without_cleaning_stale_output() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = ArtefactBuilder::new(&[("old.bin", b"old"), ("stale.bin", b"stale")]);

    let first = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the first build should succeed");
    first
        .write_outputs()
        .expect("the first build should publish");
    let output_root = project_dir.path().join("_dev");
    let old_bytes = fs::read(output_root.join("old.bin")).expect("old artefact should exist");
    let stale_bytes = fs::read(output_root.join("stale.bin")).expect("stale artefact should exist");
    let manifest = read_manifest(&output_root);

    fs::create_dir_all(output_root.join("blocked.bin"))
        .expect("should occupy the next artefact destination with a directory");
    builder.set(&[("blocked.bin", b"new")]);

    let second = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the replacement build should compile");
    let error = second
        .write_outputs()
        .expect_err("a destination occupied by a directory should fail the write");

    assert_eq!(error.kind(), ErrorKind::Infrastructure, "{error}");
    assert_eq!(
        fs::read(output_root.join("old.bin")).expect("old artefact should remain"),
        old_bytes,
        "a preflight failure happens before any output mutation"
    );
    assert_eq!(
        fs::read(output_root.join("stale.bin")).expect("stale artefact should remain"),
        stale_bytes,
        "a preflight failure must not run stale cleanup"
    );
    assert!(!output_root.join("blocked.bin").is_file());
    assert_eq!(read_manifest(&output_root), manifest);
}

#[test]
fn repeated_builds_clean_removed_artefacts_and_keep_unchanged_ones() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = ArtefactBuilder::new(&[("keep.bin", b"keep"), ("stale.bin", b"stale")]);

    let first = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the first build should succeed");
    first
        .write_outputs()
        .expect("the first build should publish");
    let output_root = project_dir.path().join("_dev");

    builder.set(&[("keep.bin", b"keep")]);
    let second = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the second build should succeed");
    let outputs = second
        .write_outputs()
        .expect("the second build should publish");

    assert_eq!(outputs.written_paths(), &[PathBuf::from("keep.bin")]);
    assert_eq!(
        fs::read(output_root.join("keep.bin")).expect("unchanged artefact should remain"),
        b"keep".to_vec()
    );
    assert_path_missing(&output_root.join("stale.bin"));
    assert!(!read_manifest(&output_root).contains("stale.bin"));
}

#[test]
fn conflicting_manifest_owner_is_a_build_error() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = ArtefactBuilder::new(&[("old.bin", b"old"), ("stale.bin", b"stale")]);

    let first = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the first build should succeed");
    first
        .write_outputs()
        .expect("the first build should publish");
    let output_root = project_dir.path().join("_dev");
    let old_bytes = fs::read(output_root.join("old.bin")).expect("old artefact should exist");
    let stale_bytes = fs::read(output_root.join("stale.bin")).expect("stale artefact should exist");

    fs::write(
        output_root.join(MANIFEST_FILENAME),
        "# moth-manifest v4\n# builder: html\n# profile: dev\n# managed_extensions: .html,.js,.wasm\nindex.html\nold.bin\nstale.bin\n",
    )
    .expect("should write a foreign builder manifest");
    let foreign_manifest = read_manifest(&output_root);

    builder.set(&[("new.bin", b"new")]);
    let second = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the project should compile");
    let error = second
        .write_outputs()
        .expect_err("a foreign manifest owner should fail publication");

    assert_eq!(error.kind(), ErrorKind::Build, "{error}");
    assert!(
        !error.messages().is_empty(),
        "the writer's user diagnostic must be rendered: {error}"
    );
    assert_eq!(
        fs::read(output_root.join("old.bin")).expect("old artefact should remain"),
        old_bytes,
        "ownership preparation happens before any output mutation"
    );
    assert_eq!(
        fs::read(output_root.join("stale.bin")).expect("stale artefact should remain"),
        stale_bytes,
        "ownership preparation must not run stale cleanup"
    );
    assert_path_missing(&output_root.join("new.bin"));
    assert_eq!(read_manifest(&output_root), foreign_manifest);
}

#[test]
fn conflicting_manifest_owner_reports_the_authored_output_root() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project_with_builder_settings(project_dir.path(), "[in dev_output:_custom/dev]\n");
    let builder = ArtefactBuilder::new(&[("old.bin", b"old")]);

    let first = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the first build should succeed");
    first
        .write_outputs()
        .expect("the first build should publish");
    let output_root = project_dir.path().join("_custom/dev");
    fs::write(
        output_root.join(MANIFEST_FILENAME),
        "# moth-manifest v4\n# builder: html\n# profile: dev\n# managed_extensions: .html,.js,.wasm\nindex.html\n",
    )
    .expect("should write a foreign builder manifest");

    let second = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the project should compile");
    let error = second
        .write_outputs()
        .expect_err("a foreign manifest owner should fail publication");

    assert_eq!(error.kind(), ErrorKind::Build, "{error}");
    let rendered = error.messages().join("\n");
    assert!(rendered.contains("_custom/dev"), "{rendered}");
    assert!(rendered.contains("html"), "{rendered}");
}

#[test]
fn empty_artefact_build_cleans_the_previous_manifest_outputs() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(project_dir.path(), PAGE_SOURCE, false);
    let builder = ArtefactBuilder::new(&[("game.wasm", b"bytes")]);

    let first = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("the first build should succeed");
    first
        .write_outputs()
        .expect("the first build should publish");
    let output_root = project_dir.path().join("_dev");

    builder.set(&[]);
    let second = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect("an artefact-free build should succeed");
    let outputs = second
        .write_outputs()
        .expect("an artefact-free build should still publish its manifest");

    assert!(outputs.written_paths().is_empty());
    assert_path_missing(&output_root.join("game.wasm"));
    let manifest = read_manifest(&output_root);
    assert!(!manifest.contains("game.wasm"), "{manifest}");
    assert!(
        output_root.join(MANIFEST_FILENAME).is_file(),
        "the empty build must still own its manifest"
    );
}

#[test]
fn single_file_project_root_is_a_build_error_before_building() {
    let project_dir = tempfile::tempdir().expect("should create source directory");
    let entry = project_dir.path().join("@entry.moth");
    // Invalid source proves the rejection happens before compilation: a compile-first path would
    // return a `Compilation` error instead.
    fs::write(&entry, UNTERMINATED_RECORD_PAGE_SOURCE).expect("should write single-file source");
    let builder = RecordingBuildBuilder {
        build_ran: Cell::new(false),
    };

    let error = build_project(&builder, BuildRequest::new(&entry))
        .expect_err("the SDK accepts project directories only");

    assert_eq!(error.kind(), ErrorKind::Build, "{error}");
    assert!(
        error
            .to_string()
            .contains("Point `BuildRequest` at the project directory"),
        "{error}"
    );
    assert!(
        !builder.build_ran.get(),
        "a single-file request must not reach ProjectBuilder::build"
    );
    assert_path_missing(&project_dir.path().join("_dev"));
}

#[test]
fn missing_source_file_root_keeps_the_path_infrastructure_error() {
    let project_dir = tempfile::tempdir().expect("should create source directory");
    let missing = project_dir.path().join("missing.moth");
    let builder = RecordingBuildBuilder {
        build_ran: Cell::new(false),
    };

    let error = build_project(&builder, BuildRequest::new(&missing))
        .expect_err("a missing source file is not a buildable root");

    assert_eq!(
        error.kind(),
        ErrorKind::Infrastructure,
        "a missing root keeps the shared path-validation error: {error}"
    );
    assert!(!builder.build_ran.get());
}

#[test]
fn registered_package_generic_runtime_helper_diagnostic_names_donor_site() {
    let project_dir = tempfile::tempdir().expect("should create project directory");
    write_project(
        project_dir.path(),
        "@builder/game/ui render\nresult = render(\"Priya\", 1)\n$runtime\n[:[result]]\n",
        false,
    );
    let ui_dir = tempfile::tempdir().expect("should create package directory");
    fs::write(
        ui_dir.path().join("@package.moth"),
        "T = {}\n$export\nrender {x String, value T  -> String:\n    return [\n        in style: [x]\n    ]\n}\n",
    )
    .expect("should write package source");
    let builder = UiPackageBuilder {
        ui_root: ui_dir.path().to_path_buf(),
    };

    let error = build_project(&builder, BuildRequest::new(project_dir.path()))
        .expect_err("a runtime-dependent helper in a replayed generic must be rejected");
    let messages = error.messages().join("\n");
    assert!(messages.contains("MOTH-SYNTAX-0022"), "{messages}");
    assert!(
        messages.contains("|@package.moth|5:9|"),
        "the diagnostic must name the authored `in` in the donor package: {messages}"
    );
}

#[test]
fn registered_package_generic_late_template_diagnostics_name_donor_site() {
    for (shape, package_source, code, site) in [
        (
            "nested insert",
            "T = {}\n$export\nrender {text String, value T  -> String:\n    return [:[in style:[text]]]\n}\n",
            "MOTH-RULE-0052",
            "|@package.moth|4:12|",
        ),
        (
            "const return",
            "T = {}\n$export\nrender {text String, value T  -> String:\n    return [\n        in style: [: red]\n    ]\n}\n",
            "MOTH-SYNTAX-0022",
            "|@package.moth|5:9|",
        ),
    ] {
        let project_dir = tempfile::tempdir().expect("should create project directory");
        write_project(
            project_dir.path(),
            "@builder/game/ui render\nresult = render(\"Priya\", 1)\n$runtime\n[:[result]]\n",
            false,
        );
        let ui_dir = tempfile::tempdir().expect("should create package directory");
        fs::write(ui_dir.path().join("@package.moth"), package_source)
            .expect("should write package source");
        let builder = UiPackageBuilder {
            ui_root: ui_dir.path().to_path_buf(),
        };

        let error = build_project(&builder, BuildRequest::new(project_dir.path()))
            .expect_err("an invalid template in a replayed generic must be rejected");
        let messages = error.messages().join("\n");
        assert!(messages.contains(code), "{shape}: {messages}");
        assert!(
            messages.contains(site),
            "{shape}: the diagnostic must name the donor package site: {messages}"
        );
    }
}
