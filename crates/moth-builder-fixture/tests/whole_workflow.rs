//! Acceptance test: a crate outside the compiler runs the whole builder workflow.
//!
//! WHAT: compiles the committed Moth project fixture with `GameBuilder`, publishes its artefact and
//! observes the typed native-Wasm capability error.
//! WHY: the milestone is complete only when a real external crate runs the workflow end to end.
//! Each step asserts on an observable result, so broken package registration, configuration,
//! compilation, capability reporting or output publication fails here.

use moth::builder::{BuildRequest, DiagnosticSite, Error, ErrorKind, build_project, check_project};
use moth_builder_fixture::{GameBuilder, ResourceId, STATUS_ARTEFACT, ScenarioId};
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The Moth source package directory the fixture builder installs.
const SOURCE_PACKAGE_DIR: &str = "moth/builder/game/core";

/// The project fixture directory, copied out so publication never writes into this crate.
const PROJECT_FIXTURE_DIR: &str = "moth/project";

/// Entry projects add the catalogue to this facade-only base.
const CATALOGUE: &str = include_str!("../moth/project/@entry.moth");

/// A facade-only project is a valid SDK target.
const PROJECT_FILES: &[&str] = &[
    "@config.moth",
    "@package.moth",
    "packages/renderer/2027.2-debug/@config.moth",
    "packages/renderer/2027.2-debug/@package.moth",
];

/// The exact artefact the fixture publishes while native Wasm compilation is unavailable.
const EXPECTED_STATUS_ARTEFACT: &str = concat!(
    "native_wasm = unavailable\n",
    "title = native handoff\n",
    "cause = Native Wasm compilation of a project package is not available in this compiler yet.\n",
);

fn fixture_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

/// A unique per-invocation copy of the committed project fixture.
///
/// WHAT: copies the fixture files under Cargo's target temporary directory and removes the copy
/// when the value drops, including on panic.
/// WHY: two test processes can share one target directory, so a fixed path would race. The
/// process id, clock value and in-process counter keep each copy distinct without a new
/// dependency.
struct ProjectFixture {
    root: PathBuf,
}

impl ProjectFixture {
    fn empty() -> Self {
        static NEXT_COPY: AtomicU64 = AtomicU64::new(0);
        let unique = NEXT_COPY.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock should be after the Unix epoch")
            .as_nanos();
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "native-handoff-project-{}-{nanos}-{unique}",
            process::id()
        ));
        // Construct the guard before any fallible filesystem work, so a failed copy still removes
        // the partial directory.
        let fixture = Self { root };
        fs::create_dir_all(fixture.path()).expect("should create the fixture directory");
        fixture
    }

    fn create() -> Self {
        let fixture = Self::empty();
        for file in PROJECT_FILES {
            let destination = fixture.path().join(file);
            fs::create_dir_all(destination.parent().expect("fixture file has a parent"))
                .expect("should create the fixture file's parent directory");
            fs::copy(fixture_path(PROJECT_FIXTURE_DIR).join(file), destination)
                .unwrap_or_else(|error| panic!("should copy fixture file '{file}': {error}"));
        }

        fixture
    }

    fn write_entry(&self, directory: &str, source: &str) {
        let directory = self.path().join(directory);
        fs::create_dir_all(&directory).expect("create entry directory");
        fs::write(directory.join("@entry.moth"), source).expect("write entry");
    }

    /// Both entry points must retain the same diagnostic after their compilations are dropped.
    fn rejected(&self, builder: &GameBuilder) -> Error {
        let previous = builder.observation().catalogue;
        let checked = check_project(builder, BuildRequest::new(self.path())).expect_err("check");
        assert_eq!(builder.observation().catalogue, previous);
        let built = build_project(builder, BuildRequest::new(self.path())).expect_err("build");
        assert_eq!(checked, built);
        assert_eq!(builder.observation().catalogue, previous);
        checked
    }

    fn publication(&self) -> (Vec<u8>, Vec<u8>) {
        let output = self.path().join("_dev");
        (
            fs::read(output.join(STATUS_ARTEFACT)).expect("published catalogue"),
            fs::read(output.join(".moth_manifest")).expect("published manifest"),
        )
    }

    fn path(&self) -> &Path {
        &self.root
    }
}

impl Drop for ProjectFixture {
    fn drop(&mut self) {
        // A failed cleanup must not turn a test result into a double panic.
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn one_catalogue_is_selected_even_when_an_imported_package_has_an_entry() {
    let project = ProjectFixture::create();
    project.write_entry("", CATALOGUE);
    // This dependency is imported by the project facade. Its own entry owes no launch.
    project.write_entry("packages/renderer/2027.2-debug", "[in actors, []]\n");
    let builder = GameBuilder::new(fixture_path(SOURCE_PACKAGE_DIR));
    build_project(&builder, BuildRequest::new(project.path()))
        .expect("only the project catalogue is selected");
    assert_eq!(
        builder
            .observation()
            .wasm_error
            .expect("native request")
            .kind(),
        ErrorKind::UnsupportedCapability
    );

    project.write_entry("second", CATALOGUE);
    let error = project.rejected(&builder);
    assert_eq!(error.kind(), ErrorKind::Build, "{error}");
    assert!(error.to_string().contains("only one catalogue"), "{error}");

    fs::remove_file(project.path().join("second/@entry.moth")).expect("remove second entry");
    fs::remove_file(project.path().join("@package.moth")).expect("remove project facade");
    let error = project.rejected(&builder);
    assert_eq!(error.kind(), ErrorKind::Build, "{error}");
    assert!(error.to_string().contains("no package facade"), "{error}");
}

#[test]
fn scalar_launch_resolves_by_included_key_not_sequence_position_or_constant_scope() {
    let project = ProjectFixture::create();
    let builder = GameBuilder::new(fixture_path(SOURCE_PACKAGE_DIR));
    let battle = ScenarioId("battle".to_owned());
    let tutorial = ScenarioId("tutorial".to_owned());
    let reversed = CATALOGUE.replace("[tutorial][battle]", "[battle][tutorial]");
    for (source, order) in [
        (CATALOGUE, [&tutorial, &battle]),
        (reversed.as_str(), [&battle, &tutorial]),
    ] {
        project.write_entry("", source);
        let previous = builder.observation().catalogue;
        check_project(&builder, BuildRequest::new(project.path())).expect("valid launch");
        assert_eq!(builder.observation().catalogue, previous);
        build_project(&builder, BuildRequest::new(project.path()))
            .expect("valid launch")
            .write_outputs()
            .expect("publish valid catalogue");
        let catalogue = builder.observation().catalogue.expect("selected catalogue");
        assert!(catalogue.included.iter().eq(order));
        let power = ResourceId("power".to_owned());
        assert!(catalogue.resources.iter().eq([&power]));
        assert!(
            catalogue
                .actors
                .iter()
                .map(|actor| (actor.id.as_str(), &actor.resource))
                .eq([("generator", &power), ("vehicles", &power)])
        );
        assert_eq!(catalogue.launch, battle);
        assert_eq!(catalogue.selected(), Some(&battle));
    }

    let published = project.publication();
    assert!(published.0.ends_with(b"launch = battle\n"));
    // Both constants and the scalar launch remain in scope. Only membership changes.
    for (source, reason) in [
        (
            CATALOGUE.replace("[tutorial][battle]", "[tutorial]"),
            "Unresolved launch scenario `battle`",
        ),
        (
            CATALOGUE.replace("[in resources:[power]]", ""),
            "Actor `generator` requires resource `power`",
        ),
    ] {
        project.write_entry("", &source);
        let error = project.rejected(&builder);
        assert_eq!(error.kind(), ErrorKind::Build, "{error}");
        assert!(error.to_string().contains(reason), "{error}");
        let site = error.primary_site().expect("unresolved reference");
        assert!(site.path().unwrap().ends_with("@entry.moth"));
        assert_eq!(project.publication(), published);
    }
}

#[test]
fn reexported_factory_preserves_catalogue_defaults_and_shared_icons_across_rebuilds() {
    let project = ProjectFixture::create();
    let core = ProjectFixture::empty();
    let schema = include_str!("../moth/builder/game/core/@package.moth");
    let package = core.path().join("@package.moth");
    fs::write(&package, schema).unwrap();
    let builder = GameBuilder::new(core.path());

    let renderer = project.path().join("packages/renderer/2027.2-debug");
    let facade = renderer.join("@package.moth");
    let exports = concat!(
        include_str!("../moth/project/packages/renderer/2027.2-debug/@package.moth"),
        "\n$export\n@builder/game/core ActorDef, ResourceId, Scenario, ScenarioId\n",
        "$export\n@factory make_actor, emblem, reserve\n",
        "$export\nbattle #= Scenario(ScenarioId(\"battle\"))\n",
    );
    fs::write(&facade, exports).unwrap();
    fs::write(
        renderer.join("factory.moth"),
        r#"@builder/game/core ActorDef, ResourceId

emblem #= @emblem.bin
reserve #= ActorDef("reserve", ResourceId("offline"), icon = @reserve.bin)

make_actor #{
    name String, fuel ResourceId -> ActorDef
:
    return ActorDef(name, fuel, icon = emblem)
}
"#,
    )
    .unwrap();
    // Importing reserve doesn't include it, and the package entry must stay dormant.
    project.write_entry(
        "packages/renderer/2027.2-debug",
        "@factory reserve\n[in actors:[reserve]]\n",
    );
    fs::write(renderer.join("reserve.bin"), b"unused").unwrap();
    let asset = renderer.join("emblem.bin");
    let original = b"\x00\xfficon";
    fs::write(&asset, original).unwrap();

    let direct = r#"@builder/game/core Resource, ResourceId, ActorDef, Launch
@graphics battle, emblem, make_actor, reserve

power #= Resource(ResourceId("power"))
generator #= ActorDef("generator", power.id, icon = emblem)
vehicles #= ActorDef("vehicles", power.id, icon = emblem)
fleet #= [generator, vehicles]
empty #[String] = []

[in actors, fleet]
[in actors, loop empty |name|:[reserve]]
[in resources:[power]]
[in scenarios:[battle]]
[in start, Launch::Scenario(battle.id)]
"#;
    let mixed = direct.replace(
        "ActorDef(\"generator\", power.id, icon = emblem)",
        "make_actor(\"generator\", power.id)",
    );
    let factory = mixed.replace(
        "ActorDef(\"vehicles\", power.id, icon = emblem)",
        "make_actor(\"vehicles\", power.id)",
    );
    let icon = |catalogue: &moth_builder_fixture::ScenarioCatalogue| {
        let path = catalogue.actors[0].icon.as_ref().unwrap();
        assert!(path.starts_with("icons") && path.ends_with("emblem.bin"));
        path.clone()
    };
    let output = project.path().join("_dev");
    let publish = |expected_role: &str, expected_launch: &str, bytes: &[u8]| {
        let previous = builder.observation().catalogue;
        check_project(&builder, BuildRequest::new(project.path())).expect("check catalogue");
        assert_eq!(builder.observation().catalogue, previous);
        if previous.is_none() {
            assert!(!output.exists());
        }
        let written = build_project(&builder, BuildRequest::new(project.path()))
            .expect("build catalogue")
            .write_outputs()
            .expect("publish catalogue");
        let catalogue = builder.observation().catalogue.unwrap();
        let icon = icon(&catalogue);
        if previous.is_none() {
            assert_eq!(written.written_paths().len(), 2);
            assert!(written.written_paths().contains(&icon));
            assert!(
                written
                    .written_paths()
                    .contains(&PathBuf::from(STATUS_ARTEFACT))
            );
        }
        let (status, manifest) = project.publication();
        assert!(status.ends_with(format!("launch = {expected_launch}\n").as_bytes()));
        let manifest = std::str::from_utf8(&manifest).unwrap();
        assert!(
            manifest
                .lines()
                .filter(|line| !line.starts_with('#'))
                .eq([STATUS_ARTEFACT, &icon.to_str().unwrap().replace('\\', "/")]),
            "{manifest}"
        );
        assert_eq!(fs::read(output.join(&icon)).unwrap(), bytes);
        assert_eq!(catalogue.selected().unwrap().0, expected_launch);
        let [power] = &catalogue.resources[..] else {
            panic!("expected only power");
        };
        assert_eq!(power.0, "power");
        let [generator, vehicles] = &catalogue.actors[..] else {
            panic!("only the prebuilt fleet belongs in the catalogue");
        };
        assert_eq!(generator.id, "generator");
        assert_eq!(vehicles.id, "vehicles");
        for actor in [generator, vehicles] {
            assert_eq!(&actor.resource, power);
            assert_eq!(actor.role, expected_role);
            assert_eq!(actor.icon.as_ref(), Some(&icon));
        }
        catalogue
    };

    project.write_entry("", direct);
    let baseline = publish("unit", "battle", original);
    // A mixed pair can share the output only if both have exactly the same semantic origin.
    for source in [&mixed, &factory] {
        project.write_entry("", source);
        assert_eq!(publish("unit", "battle", original), baseline);
    }

    fs::write(&package, schema.replace("\"unit\"", "\"machine\"")).unwrap();
    let updated = publish("machine", "battle", original);
    let changed = b"\x00\xfeicon";
    fs::write(&asset, changed).unwrap();
    assert_eq!(publish("machine", "battle", changed), updated);
    fs::write(&facade, exports.replace("\"battle\"", "\"siege\"")).unwrap();
    publish("machine", "siege", changed);

    let published = project.publication();
    project.write_entry("", &factory.replace("[in scenarios:[battle]]", ""));
    let error = project.rejected(&builder);
    assert_eq!(error.kind(), ErrorKind::Build, "{error}");
    assert!(
        error
            .to_string()
            .contains("Unresolved launch scenario `siege`"),
        "{error}"
    );
    assert_eq!(project.publication(), published);
    assert_eq!(fs::read(output.join(icon(&updated))).unwrap(), changed);

    for (replacement, reason) in [
        (
            "role = emblem",
            "Actor roles cannot contain output locations",
        ),
        (
            "icon = \"untracked\"",
            "An actor icon needs one tracked resource",
        ),
    ] {
        project.write_entry("", &direct.replacen("icon = emblem", replacement, 1));
        let error = project.rejected(&builder);
        assert!(error.to_string().contains(reason), "{error}");
        assert!(error.primary_site().is_some(), "{error}");
    }

    // Another module in this package owns a different file with the same leaf name.
    let alternate = renderer.join("alternate");
    fs::create_dir(&alternate).unwrap();
    fs::write(
        alternate.join("@mod.moth"),
        "$export\nbadge #= @emblem.bin\n",
    )
    .unwrap();
    fs::write(alternate.join("emblem.bin"), b"alternate").unwrap();
    fs::write(&facade, format!("$export\n@alternate badge\n{exports}")).unwrap();
    let distinct = direct
        .replace("@graphics battle", "@graphics badge, battle")
        .replacen("icon = emblem", "icon = badge", 1);
    project.write_entry("", &distinct);
    check_project(&builder, BuildRequest::new(project.path())).unwrap();
    build_project(&builder, BuildRequest::new(project.path()))
        .unwrap()
        .write_outputs()
        .unwrap();
    let catalogue = builder.observation().catalogue.unwrap();
    let second = icon(&catalogue);
    assert_eq!(
        second,
        icon(&updated)
            .parent()
            .unwrap()
            .join("alternate/emblem.bin")
    );
    assert_eq!(fs::read(output.join(&second)).unwrap(), b"alternate");
    assert_eq!(fs::read(output.join(icon(&updated))).unwrap(), changed);

    // A package facade can return a resource from a separate, non-module owner.
    let examples = renderer.join("examples");
    fs::create_dir(&examples).unwrap();
    fs::write(examples.join("@resources.moth"), "").unwrap();
    fs::write(examples.join("emblem.bin"), b"shared").unwrap();
    fs::write(
        alternate.join("@mod.moth"),
        "$export\nbadge #= @examples/emblem.bin\n",
    )
    .unwrap();
    check_project(&builder, BuildRequest::new(project.path())).unwrap();
    build_project(&builder, BuildRequest::new(project.path()))
        .unwrap()
        .write_outputs()
        .unwrap();
    let catalogue = builder.observation().catalogue.unwrap();
    let placed = icon(&catalogue);
    assert_eq!(
        placed,
        icon(&updated).parent().unwrap().join("examples/emblem.bin")
    );
    let retained = icon(&updated);
    assert_eq!(catalogue.actors[1].icon.as_ref(), Some(&retained));
    assert_eq!(fs::read(output.join(&placed)).unwrap(), b"shared");
    assert_eq!(fs::read(output.join(&retained)).unwrap(), changed);
    assert!(!output.join(second).try_exists().unwrap());
    let mut expected = [
        STATUS_ARTEFACT.to_owned(),
        placed.to_str().unwrap().replace('\\', "/"),
        retained.to_str().unwrap().replace('\\', "/"),
    ];
    expected.sort();
    let manifest = String::from_utf8(project.publication().1).unwrap();
    assert!(
        manifest
            .lines()
            .filter(|line| !line.starts_with('#'))
            .eq(expected),
        "{manifest}"
    );
}

fn assert_producer(site: &DiagnosticSite, file: &Path, source: &str) {
    let path = file.canonicalize().unwrap();
    assert_eq!(site.path(), Some(path.as_path()));
    let start = source.find("Scenario(ScenarioId(").expect("constructor");
    assert_eq!(site.byte_range(), start..start + "Scenario".len());
}

#[test]
fn duplicate_keys_retain_both_loop_occurrences_and_both_package_producers() {
    let project = ProjectFixture::create();
    let builder = GameBuilder::new(fixture_path(SOURCE_PACKAGE_DIR));
    project.write_entry("", CATALOGUE);
    build_project(&builder, BuildRequest::new(project.path()))
        .expect("valid catalogue")
        .write_outputs()
        .expect("publish valid catalogue");
    let published = project.publication();

    let repeated = concat!(
        "@builder/game/core Scenario, ScenarioId, Launch\n",
        "names #= [\"battle\", \"battle\"]\n",
        "[in scenarios, loop names |name|:[Scenario(ScenarioId(name))]]\n",
        "[in start, Launch::Scenario(ScenarioId(\"missing\"))]\n",
    );
    project.write_entry("", repeated);
    let duplicate = project.rejected(&builder);
    assert_eq!(duplicate.kind(), ErrorKind::Build, "{duplicate}");
    assert!(
        duplicate
            .to_string()
            .contains("Duplicate scenario key `battle` at occurrence 2 (first occurrence 1)"),
        "{duplicate}"
    );
    let entry = project.path().join("@entry.moth");
    assert_producer(duplicate.primary_site().unwrap(), &entry, repeated);
    let [original] = duplicate.related_sites() else {
        panic!("expected the first loop occurrence: {duplicate:?}");
    };
    assert_producer(original, &entry, repeated);
    assert_eq!(project.publication(), published);

    // If the unresolved launch comes first, the later duplicate must not mask it.
    project.write_entry(
        "",
        concat!(
            "@builder/game/core Scenario, ScenarioId, Launch\n",
            "[in start, Launch::Scenario(ScenarioId(\"missing\"))]\n",
            "[in scenarios, [Scenario(ScenarioId(\"battle\")), Scenario(ScenarioId(\"battle\"))]]\n",
        ),
    );
    let error = project.rejected(&builder);
    assert_eq!(error.kind(), ErrorKind::Build, "{error}");
    assert!(
        error
            .to_string()
            .contains("Unresolved launch scenario `missing`"),
        "{error}"
    );
    assert_eq!(project.publication(), published);

    // Identical source offsets in two independent source domains cannot identify a producer.
    let provider = concat!(
        "$export\n@builder/game/core Scenario, ScenarioId\n",
        "$export\n",
        "campaign #= [Scenario(ScenarioId(\"battle\"))]\n",
    );
    let install = |name: &str| {
        let package = project.path().join(format!("packages/{name}/2027.2-debug"));
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join("@config.moth"),
            format!("[in project_name:{name}]\n[in version:2027.2-debug]\n[in title:{name}]\n"),
        )
        .unwrap();
        let facade = package.join("@package.moth");
        fs::write(&facade, provider).unwrap();
        facade
    };
    let alpha = install("alpha");
    let omega = install("omega");
    fs::write(
        project.path().join("@config.moth"),
        concat!(
            "@alpha::2027.2-debug\n@omega::2027.2-debug\n",
            include_str!("../moth/project/@config.moth"),
        ),
    )
    .unwrap();
    for (first, second, first_path, second_path) in [
        ("omega", "alpha", &omega, &alpha),
        ("alpha", "omega", &alpha, &omega),
    ] {
        project.write_entry(
            "",
            &format!(
                "@builder/game/core Launch, ScenarioId\n\
                 @alpha campaign as alpha_set\n@omega campaign as omega_set\n\
                 [in scenarios, {first}_set]\n[in scenarios, {second}_set]\n\
                 [in start, Launch::Scenario(ScenarioId(\"battle\"))]\n"
            ),
        );
        let error = project.rejected(&builder);
        assert_eq!(error.kind(), ErrorKind::Build, "{error}");
        assert!(
            error
                .to_string()
                .contains("Duplicate scenario key `battle`"),
            "{error}"
        );
        assert_producer(error.primary_site().unwrap(), second_path, provider);
        let [original] = error.related_sites() else {
            panic!("expected the first package occurrence: {error:?}");
        };
        assert_producer(original, first_path, provider);
        assert_eq!(project.publication(), published);
    }
}

#[test]
fn catalogue_checks_nested_unselected_members_at_their_declaration() {
    let project = ProjectFixture::create();
    let source_package = ProjectFixture::empty();
    let package_file = source_package.path().join("@package.moth");
    let supported_schema = include_str!("../moth/builder/game/core/@package.moth")
        .replace(
            "\nScenario = (id ScenarioId)\n",
            "\nScenario = (id ScenarioId, display_name String)\n",
        )
        .replace(
            "Launch = (: Scenario = (id ScenarioId))",
            concat!(
                "Launch = (:\n",
                "    Scenario = (id ScenarioId),\n",
                "    Resume = (\n",
                "        fallback = (:\n",
                "            Tutorial,\n",
                "            Failure = (reason String),\n",
                "        ),\n",
                "    ),\n",
                ")",
            ),
        );
    fs::write(&package_file, &supported_schema).expect("write the supported source package");
    let builder = GameBuilder::new(source_package.path());

    let scenarios = project.path().join("scenarios.moth");
    fs::write(
        &scenarios,
        concat!(
            "@builder/game/core Scenario, ScenarioId\n",
            "tutorial #= Scenario(ScenarioId(\"tutorial\"), \"Tutorial\")\n",
            "battle #= Scenario(ScenarioId(\"battle\"), \"Battle\")\n",
        ),
    )
    .expect("write scenario definitions");

    let included = |source_module, sequence, launch_id| {
        project.write_entry(
            "",
            &format!(
                "@builder/game/core Launch, ScenarioId\n@{source_module} tutorial, battle\n\
                 \n[in scenarios:{sequence}]\n[in start, Launch::Scenario({launch_id})]\n"
            ),
        );
        build_project(&builder, BuildRequest::new(project.path()))
            .expect("the catalogue's declared fields are persistable");
        builder.observation().catalogue.expect("selected catalogue")
    };
    let battle = ScenarioId("battle".to_owned());
    let tutorial = ScenarioId("tutorial".to_owned());
    let original = included("scenarios", "[tutorial][battle]", "battle.id");
    assert!(original.included.iter().eq([&tutorial, &battle]));
    assert_eq!(original.selected(), Some(&battle));

    let campaign = project.path().join("campaign.moth");
    fs::rename(scenarios, &campaign).expect("move the scenario definition file");
    fs::write(
        campaign,
        concat!(
            "@builder/game/core Scenario, ScenarioId\n",
            "battle #= Scenario(ScenarioId(\"battle\"), \"The Last Stand\")\n",
            "tutorial #= Scenario(ScenarioId(\"tutorial\"), \"Tutorial\")\n",
        ),
    )
    .expect("reorder the definitions and rename the battle");
    let moved = included("campaign", "[battle][tutorial]", "ScenarioId(\"battle\")");
    assert!(moved.included.iter().eq([&battle, &tutorial]));
    assert_eq!(moved.launch, original.launch);
    assert_eq!(moved.selected(), Some(&battle));

    // Nothing selects Resume or its Failure fallback. Only the declared schema changes.
    let unsupported_schema = supported_schema.replace("reason String", "reason Error");
    fs::write(&package_file, &unsupported_schema).expect("write the unsupported source package");
    let error = project.rejected(&builder);
    assert_eq!(error.kind(), ErrorKind::Build, "{error}");
    assert!(
        error
            .to_string()
            .contains("`start::Resume.fallback::Failure.reason`: Error values are not supported"),
        "{error}"
    );
    let site = error
        .primary_site()
        .expect("the declared member has a site");
    let expected_path =
        fs::canonicalize(package_file).expect("resolve the installed package facade");
    assert_eq!(site.path(), Some(expected_path.as_path()));
    let member = unsupported_schema
        .find("reason Error")
        .expect("the unsupported member has a unique declaration");
    assert_eq!(site.byte_range(), member..member + "reason".len());
}

#[test]
fn stored_inserts_fill_the_wrapper_and_never_supply_the_required_launch() {
    let project = ProjectFixture::create();
    let builder = GameBuilder::new(fixture_path(SOURCE_PACKAGE_DIR));
    let wrapper = concat!(
        "panel #= [:Heading: [from start]]\n",
        "caption #= [in start:Local heading]\n",
        "[panel, caption]\n",
    );
    project.write_entry("", &format!("{CATALOGUE}\n{wrapper}"));
    build_project(&builder, BuildRequest::new(project.path()))
        .expect("a text insert fills its wrapper even when the entry has a typed start");

    project.write_entry("", wrapper);
    let error = project.rejected(&builder);
    assert_eq!(error.kind(), ErrorKind::Compilation, "{error}");
    assert!(
        error.messages().iter().any(|line| {
            line.contains("MOTH-SYNTAX-0022")
                && line.contains("@entry.moth")
                && line.contains("Missing: `start`")
        }),
        "{error}"
    );
}

#[test]
fn invalid_catalogue_inserts_fail_before_the_builder_runs() {
    for (extra, code, detail) in [
        (
            "[in start, Launch::Scenario(tutorial.id)]\n",
            "MOTH-RULE-0052",
            "start",
        ),
        ("[in levels:unknown]\n", "MOTH-SYNTAX-0022", "levels"),
        (
            concat!(
                "late {\n    -> ActorDef\n:\n",
                "    return ActorDef(\"late\", power.id)\n}\n[in actors:[late()]]\n",
            ),
            "MOTH-RULE-0053",
            "late",
        ),
    ] {
        let project = ProjectFixture::create();
        project.write_entry("", &format!("{CATALOGUE}\n{extra}"));
        let builder = GameBuilder::new(fixture_path(SOURCE_PACKAGE_DIR));
        let error = project.rejected(&builder);
        assert_eq!(error.kind(), ErrorKind::Compilation, "{error}");
        assert!(
            error.messages().iter().any(|line| {
                line.contains(code) && line.contains("@entry.moth") && line.contains(detail)
            }),
            "{error}"
        );
        assert!(builder.observation().wasm_error.is_none());
    }
}

#[test]
fn external_builder_compiles_the_fixture_publishes_an_artefact_and_reports_the_missing_wasm_capability()
 {
    let project_root = ProjectFixture::create();
    let builder = GameBuilder::new(fixture_path(SOURCE_PACKAGE_DIR));

    check_project(&builder, BuildRequest::new(project_root.path())).expect("facade-only check");
    assert!(builder.observation().wasm_error.is_none());
    assert!(!project_root.path().join("_dev").exists());
    let built = build_project(&builder, BuildRequest::new(project_root.path()))
        .expect("the fixture project should compile through the public SDK");
    let outputs = built
        .write_outputs()
        .expect("the fixture builder's artefact should publish");

    let observation = builder.observation();
    assert!(observation.catalogue.is_none());
    assert_eq!(
        observation.title.as_deref(),
        Some("native handoff"),
        "the builder must read the project's authored section value"
    );
    assert_eq!(
        observation.debug_overlay,
        Some(true),
        "the builder must read the project's authored flag"
    );

    let error = observation
        .wasm_error
        .expect("the builder must reach the native Wasm request");
    assert_eq!(error.kind(), ErrorKind::UnsupportedCapability);
    let rendered = error.to_string();
    assert!(
        rendered.contains("Wasm compilation of a project package"),
        "the capability error must name the missing capability: {rendered}"
    );
    assert!(
        rendered.contains("not available in this compiler yet"),
        "the capability error must state the capability is unavailable: {rendered}"
    );

    assert_eq!(outputs.output_root(), project_root.path().join("_dev"));
    assert_eq!(outputs.written_paths(), &[PathBuf::from(STATUS_ARTEFACT)]);
    assert!(
        outputs.warnings().is_empty(),
        "the fixture project should compile without warnings: {:?}",
        outputs.warnings()
    );
    let published = fs::read(project_root.path().join("_dev").join(STATUS_ARTEFACT))
        .expect("the published artefact should exist");
    assert_eq!(
        published,
        EXPECTED_STATUS_ARTEFACT.as_bytes(),
        "the published artefact must record the capability gap, the rendered cause and the \
         project's authored title"
    );
}
