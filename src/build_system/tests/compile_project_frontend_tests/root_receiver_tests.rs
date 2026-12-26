//! Root destinations whose receiving type is exported by a package the builder ships.
//!
//! WHY: only the build lanes can order, bind and publish a provider which no source clause names.

use super::super::create_project_modules_tests::diagnosed_reports;
use super::package_materialisation_tests::diagnostic_sites;
use super::*;
use crate::build_system::build::finalize_project_assembly_failure;
use crate::compiler_frontend::builder_root_slots::{
    PackageTypeExport, RootSlotContract, RootSlotSupply, RootSlotType,
};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::module_compilation::artefact::{
    ResolvedConstFragmentValue, ResolvedTypedConstant,
};

const PACKAGE: &str = "builder/test/routing";
const FACADE: &str = concat!(
    "$export\nRoute = (path String, weight I64 = 1)\n",
    "$export\nMainRoute as Route\n",
    "$export\nMaybeRoute as Route?\n",
    // Uncased letters can legally name either a type or a value.
    "$export\n名前 #= \"route\"\n",
    "Hidden = (path String)\n",
);

fn exported(name: &str) -> RootSlotType {
    RootSlotType::Exported(PackageTypeExport::new(
        PackageOrigin::Builder,
        PACKAGE,
        "",
        name,
    ))
}

/// Compiles project files with one destination `route` of the given type.
fn compile_receiving(
    received: RootSlotType,
    packages: &[(&str, &[(&str, &str)])],
    files: &[(&str, &str)],
    entry: &str,
) -> CompilationResult<ProjectFrontendCompilation> {
    let project = write_project_fixture(files);
    let package_root = tempfile::tempdir().expect("package directory");
    let mut surface = BuilderSurface::with_mandatory_core();
    for (prefix, package_files) in packages {
        let root = package_root.path().join(prefix);
        fs::create_dir_all(&root).expect("package root");
        for (path, source) in *package_files {
            fs::write(root.join(path), source).expect("package source");
        }
        surface
            .source_packages
            .register_filesystem_root(*prefix, root, PackageOrigin::Builder)
            .expect("the test package registers");
    }
    surface.register_root_slot(
        "route",
        RootSlotContract {
            received,
            supply: RootSlotSupply::Value,
            required: false,
        },
    );
    surface.register_root_slot("title", RootSlotContract::collected_text());
    surface.validate().expect("the test surface is valid");

    let mut warnings = BoundaryAccumulator::with_root_string_table(StringTable::new());
    compile_project_frontend(
        &mut Config::new(project.path().join(entry)),
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut surface,
        &mut warnings,
    )
}

fn compile_entry(
    received: RootSlotType,
    entry: &str,
) -> CompilationResult<ProjectFrontendCompilation> {
    compile_receiving(
        received,
        &[(PACKAGE, &[("@package.moth", FACADE)])],
        &[("src/@entry.moth", entry)],
        "",
    )
}

/// The typed constants which one module's entry supplies.
fn supplies(artifact: &CompiledModuleArtifact) -> Vec<&ResolvedTypedConstant> {
    artifact
        .module
        .metadata
        .entry
        .as_ref()
        .expect("the module has an entry")
        .const_top_level_fragments
        .iter()
        .filter_map(|fragment| match &fragment.value {
            ResolvedConstFragmentValue::Typed(constant) => Some(constant.as_ref()),
            ResolvedConstFragmentValue::Text(_) => None,
        })
        .collect()
}

fn assert_only_diagnostic(
    result: &CompilationResult<ProjectFrontendCompilation>,
    code: &str,
    line: u32,
    column: u32,
) {
    let codes = diagnosed_reports(result)
        .iter()
        .map(|(_, diagnostic)| diagnostic.descriptor().code)
        .collect::<Vec<_>>();
    assert_eq!(codes, [code]);
    let ((path, primary_line, primary_column), _) = diagnostic_sites(result, code);
    assert!(path.ends_with("@entry.moth"), "{path}");
    assert_eq!((primary_line, primary_column), (line, column), "{code}");
}

fn assert_route(identity: &CanonicalTypeIdentity) {
    let CanonicalTypeIdentity::SourceNominal(origin) = identity else {
        panic!("expected the package's nominal type, found {identity:?}");
    };
    assert_eq!(origin.defining_name(), "Route");
    assert_eq!(
        origin.module_origin().package(),
        &StablePackageIdentity::source_package(PackageOrigin::Builder, PACKAGE)
    );
}

#[test]
fn exported_receivers_keep_the_package_identity_without_an_import() {
    let import = "@builder/test/routing Route\n\n";
    for (received, source) in [
        ("Route", format!("{import}[in route, Route(\"/a\")]\n")),
        // An alias of the same nominal is the same receiving type.
        (
            "MainRoute",
            format!("{import}[in route, Route(\"/a\", 9000000000)]\n"),
        ),
    ] {
        let frontend = successful_compilation_value(compile_entry(exported(received), &source));
        let values = supplies(entry_artifact(&frontend));
        let [route] = values[..] else {
            panic!("expected one supply");
        };
        assert_route(&route.type_identity);
    }

    // `none` and `[]` name no record, so nothing in the source mentions the package.
    for (received, value) in [
        (
            RootSlotType::Optional(Box::new(exported("Route"))),
            PublicFoldedValue::OptionNone,
        ),
        (
            RootSlotType::Collection(Box::new(exported("Route"))),
            PublicFoldedValue::Collection(Vec::new()),
        ),
    ] {
        let authored = if value == PublicFoldedValue::OptionNone {
            "none"
        } else {
            "[]"
        };
        let frontend = successful_compilation_value(compile_entry(
            received,
            &format!("[in route, {authored}]\n"),
        ));
        let values = supplies(entry_artifact(&frontend));
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].value, value);
        let (CanonicalTypeIdentity::Option(element)
        | CanonicalTypeIdentity::Collection { element, .. }) = &values[0].type_identity
        else {
            panic!(
                "the receiving shape survives: {:?}",
                values[0].type_identity
            );
        };
        assert_route(element);
    }
}

#[test]
fn rejected_receivers_report_the_ordinary_diagnostic_at_the_insert() {
    let route_literal = "[in route, Route(\"/a\")]\n";
    let look_alike = format!("Route = (path String, weight I64 = 1)\n\n{route_literal}");
    for (received, source, code, line, column) in [
        // Missing, private, and non-type exports fail at the key which demanded them.
        ("Absent", "[in route: x]\n", "MOTH-IMPORT-0011", 0, 4),
        ("Hidden", "[in route: x]\n", "MOTH-IMPORT-0011", 0, 4),
        ("名前", "[in route: x]\n", "MOTH-RULE-0036", 0, 4),
        // A record of the same shape and name is another type.
        ("Route", look_alike.as_str(), "MOTH-TYPE-0001", 2, 11),
        // The demand gives authored code no name.
        ("Route", route_literal, "MOTH-RULE-0034", 0, 11),
    ] {
        assert_only_diagnostic(
            &compile_entry(exported(received), source),
            code,
            line,
            column,
        );
    }
}

#[test]
fn an_optional_of_an_exported_optional_alias_is_a_builder_error() {
    let received = RootSlotType::Optional(Box::new(exported("MaybeRoute")));
    let Err(error) = compile_entry(received, "[in route, none]\n") else {
        panic!("no author can write the receiving type, so the builder is at fault");
    };
    assert!(
        format!("{error:?}").contains("an optional of an exported optional alias"),
        "{error:?}"
    );
}

#[test]
fn collection_supplies_publish_the_site_of_each_element() {
    let list = || RootSlotType::Collection(Box::new(RootSlotType::Text));
    for received in [list(), RootSlotType::Optional(Box::new(list()))] {
        let frontend =
            successful_compilation_value(compile_entry(received, "[in route, [\"a\", \"bcd\"]]\n"));
        let values = supplies(entry_artifact(&frontend));
        let [constant] = values[..] else {
            panic!("expected one supply");
        };
        let ranges = constant
            .sited_elements()
            .expect("the elements are sited")
            .map(|(_, span)| {
                let range = span
                    .and_then(|span| span.local().inline_range())
                    .expect("an inline site");
                (range.start(), range.end())
            })
            .collect::<Vec<_>>();
        assert_eq!(ranges, [(12, 15), (17, 22)]);
    }
}

#[test]
fn a_dormant_entry_still_checks_its_supply() {
    let result = compile_receiving(
        exported("Route"),
        &[(PACKAGE, &[("@package.moth", FACADE)])],
        &[
            ("src/@entry.moth", "@lib name\n\n[: [name]]\n"),
            ("src/lib/@mod.moth", "$export\nname #= \"lib\"\n"),
            ("src/lib/@entry.moth", "[in route, 3]\n"),
        ],
        "",
    );
    assert_only_diagnostic(&result, "MOTH-TYPE-0001", 0, 11);
}

#[test]
fn an_unused_destination_does_not_demand_its_package() {
    // The destination names an export which doesn't exist, so any demand would fail.
    successful_compilation_value(compile_entry(exported("Absent"), "[in title: Home]\n"));
}

#[test]
fn a_dependency_package_entry_orders_the_receiver_package_first() {
    let frontend = successful_compilation_value(compile_receiving(
        RootSlotType::Optional(Box::new(exported("Route"))),
        &[
            (
                "builder/test/aaa_site",
                &[
                    ("@package.moth", "$export\nname #= \"site\"\n"),
                    ("@entry.moth", "[in route, none]\n"),
                ],
            ),
            (PACKAGE, &[("@package.moth", FACADE)]),
        ],
        &[(
            "src/@entry.moth",
            "@builder/test/aaa_site name\n\n[: [name]]\n",
        )],
        "",
    ));
    let package = frontend
        .source_packages
        .iter()
        .find(|package| package.package_identity.name() == "builder/test/aaa_site")
        .expect("the dependency is retained");
    let artifact = package
        .boundary
        .modules
        .artifact(package.root_module_id)
        .expect("the package root resolves")
        .expect("the package root compiles");
    assert_eq!(supplies(artifact).len(), 1);
}

#[test]
fn a_package_entry_receiving_its_own_export_is_a_package_cycle() {
    let result = compile_receiving(
        exported("Route"),
        &[(
            PACKAGE,
            &[
                ("@package.moth", FACADE),
                ("@entry.moth", "[in route, none]\n"),
            ],
        )],
        &[("src/@entry.moth", "[: x]\n")],
        "",
    );
    assert_only_diagnostic(&result, "MOTH-RULE-0033", 0, 4);
}

#[test]
fn a_single_file_build_supplies_an_exported_receiver() {
    let frontend = successful_compilation_value(compile_receiving(
        RootSlotType::Optional(Box::new(exported("Route"))),
        &[(PACKAGE, &[("@package.moth", FACADE)])],
        &[("src/page.moth", "[in route, none]\n")],
        "src/page.moth",
    ));
    let supplied = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .flat_map(supplies)
        .count();
    assert_eq!(supplied, 1);
}

#[test]
fn a_selected_entry_reports_every_missing_required_destination_at_its_start() {
    let project = write_project_fixture(&[("src/@entry.moth", "[in title: Home]\n")]);
    let mut surface = BuilderSurface::with_mandatory_core();
    for name in ["title", "summary", "language"] {
        surface.register_root_slot(
            name,
            RootSlotContract {
                required: true,
                ..RootSlotContract::collected_text()
            },
        );
    }
    let mut warnings = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let frontend = successful_compilation_value(compile_project_frontend(
        &mut Config::new(project.path().to_path_buf()),
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut surface,
        &mut warnings,
    ));
    let sources = frontend.project_source_database.clone();
    let Err(error) = ProjectCompilation::from_frontend(frontend) else {
        panic!("the selected entry omits required destinations");
    };
    let reports = finalize_project_assembly_failure(error, warnings, sources)
        .expect("a missing destination is an authored diagnostic");
    let [line] = &terse::format_terse_diagnostic_reports(&reports)[..] else {
        panic!("expected one diagnostic");
    };
    assert!(line.contains("@entry.moth|1:1|"), "{line}");
    assert!(line.contains("Missing: `language`, `summary`."), "{line}");
}
