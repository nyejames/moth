//! The same authored source must have the same member access in directory and direct-file builds.

use super::entry_api_stability_tests::exported_constant_text;
use super::package_materialisation_tests::diagnostic_canonical_sites;
use super::*;
use crate::compiler_frontend::public_interface::PublicDeclarationSemantics;
use crate::compiler_frontend::semantic_identity::OriginDeclarationId;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use std::ops::Range;

const PROVIDER: &str = "\
$export
Meter = (text String)

$export
make_meter #{ -> Meter:
    return Meter(\"set\")
}

caption #{this Meter -> String:
    return this.internal()
}

internal #{this Meter -> String:
    return this.text
}

limit #{this Meter -> I32:
    return 2
}

secret_limit #{this Meter -> I32:
    return 5
}

$export
Meter.caption, Meter.limit
";

pub(super) fn direct_or_directory(
    root: &Path,
    file: Option<&str>,
) -> CompilationResult<ProjectFrontendCompilation> {
    let mut surface = BuilderSurface::with_mandatory_core();
    if let Some(file) = file {
        return super::super::stage0_filesystem_identity_tests::compile_single_file_for_filesystem_test(
            &Config::new(root.join(file)),
            &mut surface,
            std::ffi::OsStr::new("moth"),
            &mut StringTable::new(),
        );
    }
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    compile_project_frontend(
        &mut Config::new(root.to_owned()),
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut surface,
        &mut warning_owner,
    )
}

#[derive(Debug, PartialEq, Eq)]
struct Rejection {
    file: PathBuf,
    bytes: Range<u32>,
    token: String,
    unselected_declaration: Option<(PathBuf, String)>,
}

fn rejection(
    root: &Path,
    result: &CompilationResult<ProjectFrontendCompilation>,
    code: &str,
    reason: Option<&str>,
) -> Rejection {
    let reports = super::super::create_project_modules_tests::diagnosed_reports(result);
    let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
    let (report, view) = errors.next().expect("expected a source diagnostic");
    assert!(
        errors.next().is_none(),
        "expected just one source diagnostic"
    );
    assert_eq!((view.descriptor().code, view.reason_key()), (code, reason));
    let context = DiagnosticRenderContext::for_report(report);
    let unselected_declaration =
        (reason == Some("invalid_field_access.unselected_method")).then(|| {
            let label = view.durable_labels().next().expect("method declaration");
            let position = context.site_position(label.site).expect("method source");
            let file = position.host_path.expect("method file");
            let text = fs::read_to_string(file).unwrap();
            (
                file.strip_prefix(root).unwrap().to_owned(),
                text[position.byte_range.start as usize..position.byte_range.end as usize]
                    .to_owned(),
            )
        });
    let site = context
        .site_position(view.primary_site())
        .expect("primary diagnostic must identify the authored token");
    let file = site.host_path.expect("project source has a host path");
    let text = fs::read_to_string(file).expect("read the unchanged fixture text");
    let token = text[site.byte_range.start as usize..site.byte_range.end as usize].to_owned();
    Rejection {
        file: file.strip_prefix(root).expect("fixture source").to_owned(),
        bytes: site.byte_range,
        token,
        unselected_declaration,
    }
}

fn reject_both(root: &Path, direct: &str, code: &str, reason: &str) -> Rejection {
    let root = root.canonicalize().expect("canonical test project");
    let directory = rejection(&root, &direct_or_directory(&root, None), code, Some(reason));
    let standalone = rejection(
        &root,
        &direct_or_directory(&root, Some(direct)),
        code,
        Some(reason),
    );
    assert_eq!(directory, standalone);
    directory
}

#[test]
fn reached_facade_selected_const_receiver_survives_reexport_and_early_demands() {
    let entry = "\
@relay Counter, make_meter

meter #Counter = make_meter()
capacity #I32 = meter.limit()
Items as [capacity I32]
items #Items = [1, 2]
caption #{ -> String:
    return \"free\"
}
label #{text String = meter.caption() -> String:
    return text
}
value #= label()
ordinary #= caption()
[:[value] [ordinary]]
";
    let model = "\
Meter = (_text String)

make_meter #{
    -> Meter
:
    return Meter(\"set\")
}

internal #{
    this Meter -> String
:
    return this._text
}
";
    let methods = "\
caption #{
    this Meter -> String
:
    return this.internal()
}

limit #{
    this Meter -> I32
:
    return 2
}
";
    let facade = "$export\n@model Meter, make_meter\n\n$export\nMeter.caption, Meter.limit\n";
    let same_file = format!("{model}\n{methods}");
    let split_model = format!("@operations\n\n{model}");
    let split_methods = format!("@model Meter\n\n{methods}");
    let mut original_origins = None;

    for (model, operations) in [
        (same_file.as_str(), ""),
        (split_model.as_str(), split_methods.as_str()),
    ] {
        let project = write_project_fixture(&[
            ("src/@entry.moth", entry),
            (
                "src/relay/@mod.moth",
                "$export\n@provider Meter as Counter, make_meter\n",
            ),
            ("src/relay/provider/@mod.moth", facade),
            ("src/relay/provider/@package.moth", facade),
            ("src/relay/provider/model.moth", model),
            ("src/relay/provider/operations.moth", operations),
        ]);
        for mode in [None, Some("src/@entry.moth")] {
            let compiled = successful_compilation_value(direct_or_directory(project.path(), mode));
            assert_eq!(
                entry_folded_output(&compiled).trim(),
                "set free",
                "{mode:?}"
            );

            let mut artifacts = compiled.project.successful_artefacts_in_module_id_order();
            if mode.is_some() {
                let synthetic = artifacts.next().expect("standalone artifact");
                assert!(
                    artifacts.next().is_none(),
                    "reached facades are not additional modules"
                );
                assert!(synthetic.normal_interface.is_none());
                assert!(synthetic.support_interface.is_none());
                assert!(
                    synthetic
                        .module
                        .executable
                        .hir
                        .function_ids_by_origin
                        .is_empty(),
                    "reached declarations do not publish stable function origins"
                );
                continue;
            }

            let provider = artifacts
                .find(|artifact| artifact.support_interface.is_some())
                .expect("the provider publishes both facades");
            let origins = [&provider.normal_interface, &provider.support_interface].map(|facade| {
                let facade = facade.as_ref().expect("paired facade");
                let meter = facade
                    .declarations
                    .iter()
                    .find_map(|declaration| match &declaration.semantics {
                        PublicDeclarationSemantics::Custom(meter) => Some(meter),
                        _ => None,
                    })
                    .expect("the facade publishes Meter");
                assert_eq!(
                    meter.receiver_methods.len(),
                    2,
                    "private internal stays private"
                );
                ["caption", "limit"].map(|name| {
                    meter
                        .receiver_methods
                        .iter()
                        .find(|method| method.method_origin.defining_name() == name)
                        .expect("facade method selection")
                        .method_origin
                        .clone()
                })
            });
            let [normal, support] = origins;
            assert_eq!(normal, support, "both facades select the same methods");
            if let Some(original) = &original_origins {
                assert_eq!(
                    &normal, original,
                    "moving the methods preserves their origins"
                );
            } else {
                original_origins = Some(normal);
            }
        }
    }
}

#[test]
fn unselected_receiver_is_hidden_in_runtime_defaults_and_capacity_before_catalogue_completion() {
    for (entry, token) in [
        (
            "@provider make_meter\n\nmeter = make_meter()\n$runtime\n[:[meter.secret_limit()]]\n",
            "secret_limit",
        ),
        (
            "@provider make_meter\n\nmeter #= make_meter()\ncapacity #I32 = meter.secret_limit()\nItems as [capacity I32]\n",
            "secret_limit",
        ),
        (
            "@provider make_meter\n\nmeter #= make_meter()\nread #{value I32 = meter.secret_limit() -> I32:\n    return value\n}\noutput #I32 = read()\n",
            "secret_limit",
        ),
    ] {
        let project = write_project_fixture(&[
            ("src/@entry.moth", entry),
            ("src/provider/@mod.moth", PROVIDER),
        ]);
        let rejected = reject_both(
            project.path(),
            "src/@entry.moth",
            "MOTH-RULE-0048",
            "invalid_field_access.unselected_method",
        );
        assert_eq!(rejected.file, Path::new("src/@entry.moth"));
        assert_eq!(rejected.token, token);
        assert_eq!(
            rejected.unselected_declaration,
            Some(("src/provider/@mod.moth".into(), token.into()))
        );
    }
}

#[test]
fn unscheduled_initializer_distinguishes_a_private_runtime_method_from_a_typo() {
    for (name, reason) in [
        ("secret", "invalid_field_access.unselected_method"),
        ("secrett", "invalid_field_access.unknown_member"),
    ] {
        let entry = format!("@provider Meter\nresult #= Meter().{name}()\n");
        let project = write_project_fixture(&[
            ("src/@entry.moth", &entry),
            (
                "src/provider/@mod.moth",
                "$export\nMeter = ()\nsecret {this Meter -> Bool: return true}\n",
            ),
        ]);
        let rejected = reject_both(project.path(), "src/@entry.moth", "MOTH-RULE-0048", reason);
        assert_eq!(rejected.file, Path::new("src/@entry.moth"));
        assert_eq!(rejected.token, name);
        assert_eq!(
            rejected.unselected_declaration,
            (name == "secret").then(|| ("src/provider/@mod.moth".into(), "secret".into()))
        );
    }
}

#[test]
fn runtime_parameter_defaults_keep_the_private_method_declaration_without_a_const_schedule() {
    let project = write_project_fixture(&[
        (
            "src/@entry.moth",
            "@provider Meter\nread {value Bool = Meter().secret() -> Bool: return value}\n",
        ),
        (
            "src/provider/@mod.moth",
            "$export\nMeter = ()\nsecret {this Meter -> Bool: return true}\n",
        ),
    ]);
    let rejected = reject_both(
        project.path(),
        "src/@entry.moth",
        "MOTH-RULE-0048",
        "invalid_field_access.unselected_method",
    );
    assert_eq!(rejected.file, Path::new("src/@entry.moth"));
    assert_eq!(rejected.token, "secret");
    assert_eq!(
        rejected.unselected_declaration,
        Some(("src/provider/@mod.moth".into(), "secret".into()))
    );
}

#[test]
fn early_initializer_cannot_mistake_a_foreign_attachment_for_a_private_method() {
    for factory in ["", "make #{ -> Meter: return Meter() }\n"] {
        let provider = format!("$export\nMeter = ()\n{factory}");
        let project = write_project_fixture(&[
            (
                "src/@entry.moth",
                "@relay Meter\nresult #= Meter().secret()\n",
            ),
            (
                "src/relay/@mod.moth",
                "$export\n@provider Meter\n@extensions\n",
            ),
            (
                "src/relay/extensions.moth",
                "@provider Meter\nsecret {this Meter -> Bool: return true}\n",
            ),
            ("src/relay/provider/@mod.moth", &provider),
        ]);
        let rejected = reject_both(
            project.path(),
            "src/@entry.moth",
            "MOTH-RULE-0041",
            "invalid_receiver_declaration.nonlocal_source_type",
        );
        assert_eq!(rejected.file, Path::new("src/relay/extensions.moth"));
        assert_eq!(rejected.token, "secret");
    }
}

#[test]
fn reached_facades_validate_unused_selectors_and_refuse_foreign_reselection() {
    let provider = format!("{PROVIDER}\n$export\nMeter.absent\n");
    let project = write_project_fixture(&[
        ("src/@entry.moth", "@provider make_meter\n[:unused]\n"),
        ("src/provider/@mod.moth", &provider),
    ]);
    let rejected = reject_both(
        project.path(),
        "src/@entry.moth",
        "MOTH-RULE-0041",
        "invalid_receiver_declaration.method_selection_unknown_method",
    );
    assert_eq!(rejected.file, Path::new("src/provider/@mod.moth"));
    assert_eq!(rejected.token, "absent");

    let project = write_project_fixture(&[
        ("src/@entry.moth", "@relay Counter\n[:unused]\n"),
        (
            "src/relay/@mod.moth",
            "$export\n@provider Meter as Counter\n\n$export\nCounter.caption\n",
        ),
        ("src/relay/provider/@mod.moth", PROVIDER),
    ]);
    let rejected = reject_both(
        project.path(),
        "src/relay/@mod.moth",
        "MOTH-RULE-0041",
        "invalid_receiver_declaration.method_selection_foreign_nominal",
    );
    assert_eq!(rejected.file, Path::new("src/relay/@mod.moth"));
    assert_eq!(rejected.token, "Counter");

    for (declaration, import, leaf) in [
        ("$export\nView as Meter\n", "View as Counter", "Counter"),
        ("", "make_meter", "make_meter"),
        (
            "$export\nREADABLE = {read {This -> String}}\n",
            "READABLE",
            "READABLE",
        ),
        ("$export\n@core/io line\n", "line", "line"),
    ] {
        let provider = format!("{PROVIDER}\n{declaration}");
        let relay = format!("$export\n@provider {import}\n\n$export\n{leaf}.caption\n");
        let project = write_project_fixture(&[
            ("src/@entry.moth", "[:unused]\n"),
            ("src/relay/@mod.moth", &relay),
            ("src/relay/provider/@mod.moth", &provider),
        ]);
        let rejected = reject_both(
            project.path(),
            "src/relay/@mod.moth",
            "MOTH-RULE-0041",
            "invalid_receiver_declaration.method_selection_requires_published_nominal",
        );
        assert_eq!(rejected.file, Path::new("src/relay/@mod.moth"));
        assert_eq!(rejected.token, leaf);
    }
}

#[test]
fn shared_receiver_methods_require_an_ordinary_reachability_edge() {
    for reached in [false, true] {
        let model = if reached {
            "@operations\n\nCounter = (count I32)\n"
        } else {
            "Counter = (count I32)\n"
        };
        let project = write_project_fixture(&[
            (
                "src/@entry.moth",
                "@model Counter\n\nresult #I32 = Counter(4).read()\n[:[result]]\n",
            ),
            ("src/model.moth", model),
            (
                "src/operations.moth",
                "@model Counter\n\nread #{this Counter -> I32:\n    return this.count\n}\n",
            ),
        ]);
        if reached {
            for mode in [None, Some("src/@entry.moth")] {
                let compiled =
                    successful_compilation_value(direct_or_directory(project.path(), mode));
                assert_eq!(entry_folded_output(&compiled).trim(), "4", "{mode:?}");
            }
        } else {
            let rejected = reject_both(
                project.path(),
                "src/@entry.moth",
                "MOTH-RULE-0048",
                "invalid_field_access.unknown_member",
            );
            assert_eq!(rejected.file, Path::new("src/@entry.moth"));
            assert_eq!(rejected.token, "read");
        }
    }
}

#[test]
fn selecting_the_ordinary_receiver_helper_preserves_attachment_and_start() {
    let operations = "\
@parts/model Meter

read #{
    this Meter -> I32
:
    return this._value
}

reading #= Meter(4).read()
";
    let project = write_project_fixture(&[
        ("src/@entry.moth", "@operations reading\n\n[:[reading]]\n"),
        ("src/parts/model.moth", "Meter = (_value I32)\n"),
        ("src/operations.moth", operations),
    ]);

    let directory = successful_compilation_value(direct_or_directory(project.path(), None));
    assert_eq!(entry_folded_output(&directory), "4");

    let standalone = successful_compilation_value(direct_or_directory(
        project.path(),
        Some("src/operations.moth"),
    ));
    let artifact = entry_artifact(&standalone);
    let entry = artifact
        .module
        .metadata
        .entry
        .as_ref()
        .expect("synthetic entry");
    assert!(entry.entry_point.ends_with("src/operations.moth"));
    assert!(artifact.module.executable.hir.start_function.is_some());
}

#[test]
fn selecting_an_ordinary_helper_does_not_grant_nested_module_member_access() {
    for (signature, body, code, reason, token) in [
        (
            "this Meter -> I32",
            "return this.value",
            "MOTH-RULE-0041",
            "invalid_receiver_declaration.nonlocal_source_type",
            "inspect",
        ),
        (
            "meter Meter -> I32",
            "return meter._value",
            "MOTH-RULE-0048",
            "invalid_field_access.private_field",
            "_value",
        ),
    ] {
        let operations =
            format!("@child/model Meter\n\ninspect {{\n    {signature}\n:\n    {body}\n}}\n");
        let project = write_project_fixture(&[
            // The marker establishes ownership but its body does not enter the standalone closure.
            ("src/child/@mod.moth", "[:not a facade body]\n"),
            ("src/child/model.moth", "Meter = (value I32, _value I32)\n"),
            ("src/operations.moth", &operations),
        ]);
        let root = project
            .path()
            .canonicalize()
            .expect("canonical test project");
        let rejected = rejection(
            &root,
            &direct_or_directory(&root, Some("src/operations.moth")),
            code,
            Some(reason),
        );
        assert_eq!(rejected.file, Path::new("src/operations.moth"));
        assert_eq!(rejected.token, token);
    }
}

#[cfg(unix)]
#[test]
fn a_selected_entry_symlink_keeps_its_authored_receiver_restrictions() {
    let project = write_project_fixture(&[
        ("src/model.moth", "Meter = (value I32)\n"),
        (
            "src/operations.moth",
            "@model Meter\n\nread {\n    this Meter -> I32\n:\n    return this.value\n}\n",
        ),
    ]);
    std::os::unix::fs::symlink("operations.moth", project.path().join("src/@entry.moth"))
        .expect("create authored entry symlink");

    let rejected = reject_both(
        project.path(),
        "src/@entry.moth",
        "MOTH-RULE-0041",
        "invalid_receiver_declaration.nonlocal_source_type",
    );
    assert_eq!(rejected.file, Path::new("src/operations.moth"));
    assert_eq!(rejected.token, "read");

    let standalone = successful_compilation_value(direct_or_directory(
        project.path(),
        Some("src/operations.moth"),
    ));
    assert!(
        entry_artifact(&standalone)
            .module
            .executable
            .hir
            .start_function
            .is_some()
    );
}

#[test]
fn duplicate_uninvoked_runtime_receivers_label_both_helpers() {
    for (model, first, second) in [
        (
            "Meter = (text String)\n",
            "read {this Meter -> String: return this.text}\n",
            "read {this ~Gauge -> String: return this.text}\n",
        ),
        (
            "Element = {}\nMeter of Element = (text Element)\n",
            "Item = {}\nread {this Meter of Item -> Item: return this.text}\n",
            "Part = {}\nread {this Gauge of Part -> Part: return this.text}\n",
        ),
    ] {
        let model = format!("@first\n@second\n\n{model}");
        let first = format!("@model Meter\n\n{first}");
        let second = format!("@model Meter as Gauge\n\n{second}");
        let project = write_project_fixture(&[
            ("src/@entry.moth", "@model Meter\n[:unused]\n"),
            ("src/model.moth", &model),
            ("src/first.moth", &first),
            ("src/second.moth", &second),
        ]);
        let root = project.path().canonicalize().expect("canonical fixture");
        for mode in [None, Some("src/@entry.moth")] {
            let result = direct_or_directory(&root, mode);
            let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
            let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
            let (report, diagnostic) = errors.next().expect("duplicate declaration");
            assert!(errors.next().is_none(), "{mode:?}");
            assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0041");
            assert_eq!(
                diagnostic.reason_key(),
                Some("invalid_receiver_declaration.duplicate_method")
            );

            let context = DiagnosticRenderContext::for_report(report);
            let mut sites = std::iter::once(diagnostic.primary_site())
                .chain(diagnostic.durable_labels().map(|label| label.site))
                .map(|site| {
                    let position = context.site_position(site).expect("exact declaration site");
                    let file = position.host_path.expect("fixture source");
                    let source = fs::read_to_string(file).expect("unchanged fixture source");
                    assert_eq!(
                        &source
                            [position.byte_range.start as usize..position.byte_range.end as usize],
                        "read"
                    );
                    file.strip_prefix(&root).expect("fixture-relative source")
                })
                .collect::<Vec<_>>();
            sites.sort_unstable();
            assert_eq!(
                sites,
                [Path::new("src/first.moth"), Path::new("src/second.moth")]
            );
        }
    }
}

#[test]
fn same_file_receiver_duplicates_label_both_methods() {
    for (case, source) in [
        (
            "parameters",
            "Meter = (text String)\n\
             read {this Meter -> String: return this.text}\n\
             read {this Meter, extra I32 -> I32: return extra}\n",
        ),
        (
            "access",
            "Meter = (text String)\n\
             read {this Meter -> String: return this.text}\n\
             read {this ~Meter -> String: return this.text}\n",
        ),
        (
            "evaluation",
            "Meter = (text String)\n\
             read #{this Meter -> String: return this.text}\n\
             read {this Meter -> String: return this.text}\n",
        ),
        (
            "alias",
            "Meter = (text String)\nGauge as Meter\n\
             read {this Meter -> String: return this.text}\n\
             read {this Gauge -> String: return this.text}\n",
        ),
        (
            "generic parameters",
            "Item = {}\nPart = {}\nMeter of Item = (text Item)\n\
             read {this Meter of Item -> Item: return this.text}\n\
             read {this Meter of Part -> Part: return this.text}\n",
        ),
    ] {
        let model = format!("{source}\n[:unused]\n");
        let project = write_project_fixture(&[("src/@entry.moth", &model)]);
        let root = project.path().canonicalize().expect("canonical fixture");
        for mode in [None, Some("src/@entry.moth")] {
            let result = direct_or_directory(&root, mode);
            let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
            let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
            let (report, diagnostic) = errors.next().expect("duplicate method");
            assert!(errors.next().is_none(), "{case}: {mode:?}");
            assert_eq!(
                (diagnostic.descriptor().code, diagnostic.reason_key()),
                (
                    "MOTH-RULE-0041",
                    Some("invalid_receiver_declaration.duplicate_method")
                ),
                "{case}: {mode:?}"
            );

            let context = DiagnosticRenderContext::for_report(report);
            let mut sites = std::iter::once(diagnostic.primary_site())
                .chain(diagnostic.durable_labels().map(|label| label.site))
                .map(|site| {
                    let range = context
                        .site_position(site)
                        .expect("exact declaration site")
                        .byte_range;
                    range.start as usize..range.end as usize
                })
                .collect::<Vec<_>>();
            sites.sort_unstable_by_key(|site| site.start);
            let expected = model
                .match_indices("read ")
                .map(|(start, _)| start..start + "read".len())
                .collect::<Vec<_>>();
            assert_eq!(sites, expected, "{case}: {mode:?}");
        }
    }
}

#[test]
fn a_shared_method_name_cannot_be_imported_without_a_function() {
    let project = write_project_fixture(&[
        ("src/@entry.moth", "@model read\n[:unused]\n"),
        (
            "src/model.moth",
            "Left = (text String)\nRight = (text String)\n\
             read {this Left -> String: return this.text}\n\
             read {this Right -> String: return this.text}\n",
        ),
    ]);
    let rejected = reject_both(
        project.path(),
        "src/@entry.moth",
        "MOTH-RULE-0041",
        "invalid_receiver_declaration.receiver_method_import_or_export_not_allowed",
    );
    assert_eq!(rejected.file, Path::new("src/@entry.moth"));
    assert_eq!(rejected.token, "read");
}

#[test]
fn facades_keep_same_name_methods_and_functions_apart() {
    let project = write_project_fixture(&[
        (
            "src/@entry.moth",
            "\
@relay Primary, Secondary, caption

primary #Primary = Primary(\"p\")
secondary #Secondary = Secondary(\"s\")
first #= primary.caption()
second #= secondary.caption()
free #= caption()
[:[first] [second] [free]]
",
        ),
        (
            "src/relay/@mod.moth",
            "$export\n@provider Left as Primary, Right as Secondary, caption\n",
        ),
        (
            "src/relay/provider/@mod.moth",
            "$export\n@model Left, Right, caption\n\n\
             $export\nLeft.caption, Left.detail, Right.caption\n",
        ),
        // The bodies use a name bound only in this file, so replay needs its real source.
        (
            "src/relay/provider/model.moth",
            "\
@words mark

Left = (text String)
Right = (text String)

caption #{this Left -> String:
    return [:left[mark()][this.detail()]]
}

caption #{this Right -> String:
    return [:right[mark()][this.detail()]]
}

caption #{ -> String:
    return [:free[mark()]]
}

detail #{this Left -> String:
    return [:l[this.text]]
}

detail #{this Right -> String:
    return [:r[this.text]]
}
",
        ),
        (
            "src/relay/provider/words.moth",
            "mark #{ -> String: return \"-\"}\n",
        ),
    ]);
    for mode in [None, Some("src/@entry.moth")] {
        let compiled = successful_compilation_value(direct_or_directory(project.path(), mode));
        assert_eq!(
            entry_folded_output(&compiled).trim(),
            "left-lp right-rs free-",
            "{mode:?}"
        );
        if mode.is_some() {
            continue;
        }

        // Only the provider publishes `Left`, and only the relay publishes `Primary`.
        let [provider, relay] = ["Left", "Primary"].map(|published| {
            compiled
                .project
                .successful_artefacts_in_module_id_order()
                .filter_map(|artifact| artifact.normal_interface.as_ref())
                .find(|interface| {
                    interface
                        .export_bindings
                        .iter()
                        .any(|binding| binding.public_name() == published)
                })
                .expect("each facade publishes its own names")
        });
        let [original, reexported] = [
            (provider, ["Left", "Right", "caption"]),
            (relay, ["Primary", "Secondary", "caption"]),
        ]
        .map(|(interface, names)| {
            let origins = names.map(|name| {
                interface
                    .export_bindings
                    .iter()
                    .find(|binding| binding.public_name() == name)
                    .expect("published name")
                    .origin()
            });
            let [left, right, free] = origins;
            for (origin, expected) in [(left, "caption,detail"), (right, "caption")] {
                let OriginDeclarationId::Type(owner) = origin else {
                    panic!("a type keeps its type origin");
                };
                let Some(PublicDeclarationSemantics::Custom(custom)) = interface
                    .declarations
                    .iter()
                    .find(|declaration| declaration.origin == *origin)
                    .map(|declaration| &declaration.semantics)
                else {
                    panic!("the facade carries the type's declaration");
                };
                let mut methods = Vec::new();
                for method in &custom.receiver_methods {
                    assert_eq!(method.method_origin.receiver(), Some(owner));
                    methods.push(method.method_origin.defining_name());
                }
                methods.sort_unstable();
                assert_eq!(methods.join(","), expected);
            }
            let OriginDeclarationId::Function(free) = free else {
                panic!("the function keeps its function origin");
            };
            assert_eq!(free.defining_name(), "caption");
            assert!(free.receiver().is_none());
            origins
        });
        assert_eq!(original, reexported, "renaming keeps every origin");
    }
}

/// `Left.detail` is published, so an access check by name alone would also admit `Right.detail`.
#[test]
fn selecting_one_receivers_method_does_not_publish_anothers() {
    let project = write_project_fixture(&[
        (
            "src/@entry.moth",
            "@provider Right\n\nright = Right(\"s\")\n$runtime\n[:[right.detail()]]\n",
        ),
        (
            "src/provider/@mod.moth",
            "\
$export
Left = (text String)
$export
Right = (text String)

detail {this Left -> String: return this.text}
detail {this Right -> String: return this.text}

$export
Left.detail
",
        ),
    ]);
    let rejected = reject_both(
        project.path(),
        "src/@entry.moth",
        "MOTH-RULE-0048",
        "invalid_field_access.unselected_method",
    );
    assert_eq!(rejected.file, Path::new("src/@entry.moth"));
    assert_eq!(rejected.token, "detail");
}

/// A private executable belongs to the source that declares it. The three sources have different
/// surfaces, so falling back to the module's own origin changes at least two identities.
#[test]
fn private_methods_and_functions_share_their_sources_identity() {
    let compiled = compile_fixture(&[
        ("src/@entry.moth", "@provider Shared\n[:unused]\n"),
        (
            "src/provider/@mod.moth",
            "\
$export
@model Shared

Item = {}

$export
normal_label {item Item -> String:
    return \"normal\"
}

Normal = (text String)
normal_method {this Normal -> String: return \"method\"}
normal_function { -> String: return \"function\"}
",
        ),
        (
            "src/provider/@package.moth",
            "\
Item = {}

$export
support_label {item Item -> String:
    return \"support\"
}

Support = (text String)
support_method {this Support -> String: return \"method\"}
support_function { -> String: return \"function\"}
",
        ),
        (
            "src/provider/model.moth",
            "\
Shared = (text String)
shared_method {this Shared -> String: return \"method\"}
shared_function { -> String: return \"function\"}
",
        ),
    ]);
    let provider = compiled
        .project
        .successful_artefacts_in_module_id_order()
        .find(|artifact| artifact.support_interface.is_some())
        .expect("the provider publishes both facades");
    let private = &provider
        .module
        .executable
        .hir
        .function_ids_by_private_origin;
    let identity = |name: String| {
        private
            .keys()
            .find(|identity| identity.defining_name() == name)
            .unwrap_or_else(|| panic!("{name} keeps a private identity"))
    };

    let mut surfaces = Vec::new();
    for source in ["normal", "support", "shared"] {
        let method = identity(format!("{source}_method"));
        let function = identity(format!("{source}_function"));
        assert!(method.receiver_path().is_some(), "{source}");
        assert!(function.receiver_path().is_none(), "{source}");
        assert_eq!(
            method.declaring_source(),
            function.declaring_source(),
            "{source}"
        );
        assert_eq!(method.module_origin(), function.module_origin(), "{source}");
        assert!(
            !surfaces.contains(&method.module_origin()),
            "{source} has its own surface"
        );
        surfaces.push(method.module_origin());
    }
}

#[test]
fn foreign_nested_import_does_not_gain_attachment_rights_from_an_alias() {
    let extensions = "\
@provider Meter as Counter

inspect {
    this Counter -> String
:
    return this.text
}

ready {
    -> String
:
    return \"ready\"
}
";
    let project = write_project_fixture(&[
        ("src/@entry.moth", "@relay ready\n[:unused]\n"),
        ("src/relay/@mod.moth", "$export\n@extensions ready\n"),
        ("src/relay/extensions.moth", extensions),
        (
            "src/relay/provider/@mod.moth",
            "$export\nMeter = (text String)\n",
        ),
    ]);
    let rejected = reject_both(
        project.path(),
        "src/@entry.moth",
        "MOTH-RULE-0041",
        "invalid_receiver_declaration.nonlocal_source_type",
    );
    assert_eq!(rejected.file, Path::new("src/relay/extensions.moth"));
    assert_eq!(rejected.token, "inspect");
}

#[test]
fn root_methods_cannot_attach_to_shared_types_or_import_root_local_receivers() {
    let project = write_project_fixture(&[
        (
            "src/@entry.moth",
            "@model Meter\n\ninspect {this Meter -> String:\n    return this.text\n}\n",
        ),
        ("src/model.moth", "Meter = (text String)\n"),
    ]);
    let rejected = reject_both(
        project.path(),
        "src/@entry.moth",
        "MOTH-RULE-0041",
        "invalid_receiver_declaration.nonlocal_source_type",
    );
    assert_eq!(rejected.file, Path::new("src/@entry.moth"));
    assert_eq!(rejected.token, "inspect");

    let project = write_project_fixture(&[
        ("src/@entry.moth", "@extensions\n\nMeter = (text String)\n"),
        (
            "src/extensions.moth",
            "@\"@entry\" Meter\n\ninspect {this Meter -> String:\n    return this.text\n}\n",
        ),
    ]);
    let root = project
        .path()
        .canonicalize()
        .expect("canonical test project");
    let rejected = rejection(
        &root,
        &direct_or_directory(&root, None),
        "MOTH-IMPORT-0005",
        None,
    );
    assert_eq!(rejected.file, Path::new("src/extensions.moth"));
    assert_eq!(rejected.token, "@\"@entry\"");
}

#[test]
fn routed_factory_selection_and_namespace_keep_the_same_public_methods() {
    let provider = PROVIDER
        .replace("$export\nmake_meter", "$export @api/readings\nmake_meter")
        .replace("Meter(\"set\")", "Meter(model.caption)");
    let provider = format!("@model as model\n\n{provider}");
    let project = write_project_fixture(&[
        (
            "src/@entry.moth",
            "\
@model as outer
@provider/api/readings make_meter as direct
@provider/api/readings as readings
first #= direct().caption()
second #= readings.make_meter().caption()
[:[outer.caption] [first] [second]]
",
        ),
        ("src/model.moth", "caption #= \"outer\"\n"),
        ("src/provider/@mod.moth", &provider),
        ("src/provider/model.moth", "caption #= \"inner\"\n"),
    ]);
    for mode in [None, Some("src/@entry.moth")] {
        let compiled = successful_compilation_value(direct_or_directory(project.path(), mode));
        assert_eq!(entry_folded_output(&compiled).trim(), "outer inner inner");
    }
}

#[test]
fn routed_child_never_uses_a_grandchild_as_provider() {
    let project = write_project_fixture(&[
        (
            "src/@entry.moth",
            "@child/grand/api label\n@child/grand/api as route\n[:[label] [route.label]]\n",
        ),
        (
            "src/child/@mod.moth",
            "@grand/api label as nested\n$export @grand/api\nlabel #= \"child\"\n",
        ),
        (
            "src/child/grand/@mod.moth",
            "$export @api\nlabel #= \"grandchild\"\n",
        ),
    ]);
    for mode in [None, Some("src/@entry.moth")] {
        let compiled = successful_compilation_value(direct_or_directory(project.path(), mode));
        assert_eq!(entry_folded_output(&compiled).trim(), "child child");
    }
}

#[test]
fn a_nested_facade_does_not_publish_an_implicit_route_through_its_parent() {
    let project = write_project_fixture(&[
        ("src/@entry.moth", "@child/grand label\n[:[label]]\n"),
        ("src/child/@mod.moth", "$export\n@grand label\n"),
        (
            "src/child/grand/@mod.moth",
            "$export\nlabel #= \"grandchild\"\n",
        ),
    ]);
    let root = project.path().canonicalize().expect("canonical fixture");
    for mode in [None, Some("src/@entry.moth")] {
        let rejected = rejection(
            &root,
            &direct_or_directory(&root, mode),
            "MOTH-IMPORT-0015",
            None,
        );
        assert_eq!(rejected.file, Path::new("src/@entry.moth"));
        assert_eq!(rejected.token, "@child/grand");
    }
}

#[test]
fn empty_child_facade_does_not_fall_through_to_an_ordinary_helper() {
    for request in [
        "@child/api label\n[:[label]]\n",
        "@child/api as route\n[:[route.label]]\n",
    ] {
        let entry = format!("@helpers/child/api as helper\n{request}");
        let project = write_project_fixture(&[
            ("src/@entry.moth", &entry),
            ("src/helpers/child/api.moth", "label #= \"wrong\"\n"),
            ("src/child/@mod.moth", ""),
        ]);
        let root = project.path().canonicalize().expect("canonical fixture");
        for mode in [None, Some("src/@entry.moth")] {
            let rejected = rejection(
                &root,
                &direct_or_directory(&root, mode),
                "MOTH-IMPORT-0015",
                None,
            );
            assert_eq!(rejected.file, Path::new("src/@entry.moth"));
            assert_eq!(rejected.token, "@child/api");
        }
    }
}

#[test]
fn unexported_facade_declarations_do_not_become_root_namespace_members() {
    let project = write_project_fixture(&[
        ("src/@entry.moth", "@child as surface\n[:[surface.label]]\n"),
        ("src/child/@mod.moth", "label #= \"private\"\n"),
    ]);
    let root = project.path().canonicalize().expect("canonical fixture");
    for mode in [None, Some("src/@entry.moth")] {
        let rejected = rejection(
            &root,
            &direct_or_directory(&root, mode),
            "MOTH-RULE-0089",
            None,
        );
        assert_eq!(rejected.file, Path::new("src/@entry.moth"));
        assert_eq!(rejected.token, "label");
    }
}

#[test]
fn clause_only_child_routes_are_ready_before_their_parent_reexports() {
    let project = write_project_fixture(&[
        ("src/@entry.moth", "@outer label\n[:[label]]\n"),
        ("src/outer/@mod.moth", "$export\n@child/api label\n"),
        ("src/outer/child/@mod.moth", "$export @api\n@model label\n"),
        ("src/outer/child/model.moth", "label #= \"child\"\n"),
    ]);
    for mode in [None, Some("src/@entry.moth")] {
        let compiled = successful_compilation_value(direct_or_directory(project.path(), mode));
        assert_eq!(entry_folded_output(&compiled).trim(), "child");
    }
}

#[test]
fn same_spelled_provider_routes_in_different_modules_keep_distinct_values() {
    let project = write_project_fixture(&[
        (
            "src/@entry.moth",
            "@child/api label\n@child/api as values\n@outer inner\n[:[label] [values.label] [inner]]\n",
        ),
        (
            "src/child/@mod.moth",
            "$export @api\n@builder/test/values first as label\n",
        ),
        (
            "src/outer/@mod.moth",
            "@child/api label\n@child/api as values\n$export\ninner #= [:[label] [values.label]]\n",
        ),
        (
            "src/outer/child/@mod.moth",
            "$export @api\n@builder/test/values second as label\n",
        ),
    ]);
    let package = write_project_fixture(&[(
        "@package.moth",
        "$export\nfirst #= \"one\"\n$export\nsecond #= \"two\"\n",
    )]);
    for selected in [false, true] {
        let mut surface = BuilderSurface::with_mandatory_core();
        surface
            .source_packages
            .register_filesystem_root(
                "builder/test/values",
                package.path().to_owned(),
                PackageOrigin::Builder,
            )
            .expect("register values");
        let result = if selected {
            super::super::stage0_filesystem_identity_tests::compile_single_file_for_filesystem_test(
                &Config::new(project.path().join("src/@entry.moth")),
                &mut surface,
                std::ffi::OsStr::new("moth"),
                &mut StringTable::new(),
            )
        } else {
            compile_project_frontend(
                &mut Config::new(project.path().to_owned()),
                None,
                &StyleDirectiveRegistry::built_ins(),
                &mut surface,
                &mut BoundaryAccumulator::with_root_string_table(StringTable::new()),
            )
        };
        let compiled = successful_compilation_value(result);
        assert_eq!(entry_folded_output(&compiled).trim(), "one one two two");
    }
}

#[test]
fn distinct_routes_on_one_facade_cannot_share_a_namespace_alias() {
    let project = write_project_fixture(&[
        (
            "src/@entry.moth",
            "@child/one as api\n@child/two as api\n[:unused]\n",
        ),
        (
            "src/child/@mod.moth",
            "$export @one\nfirst #= 1\n\n$export @two\nsecond #= 2\n",
        ),
    ]);
    let root = project.path().canonicalize().expect("canonical fixture");
    let source = portable_path_text(root.join("src/@entry.moth"));
    for mode in [None, Some("src/@entry.moth")] {
        let result = direct_or_directory(&root, mode);
        let (primary, related) = diagnostic_canonical_sites(&result, "MOTH-IMPORT-0009");
        assert_eq!(primary, (source.clone(), 1, 14));
        assert_eq!(related, Some((source.clone(), 0, 14)));
    }
}

#[test]
fn support_consumer_uses_a_descendants_normal_route_for_both_import_forms() {
    let project = write_project_fixture(&[
        ("src/@entry.moth", "@consumer reported\n[:[reported]]\n"),
        (
            "src/consumer/@package.moth",
            "\
@child/api label as direct
@child/api as api

$export
reported #= [:[direct] [api.label]]
",
        ),
        (
            "src/consumer/child/@mod.moth",
            "$export @api\nlabel #= \"normal\"\n",
        ),
        (
            "src/consumer/child/@package.moth",
            "$export @api\nlabel #= \"support\"\n",
        ),
    ]);
    let directory = successful_compilation_value(direct_or_directory(project.path(), None));
    assert_eq!(entry_folded_output(&directory).trim(), "normal normal");

    let direct = successful_compilation_value(direct_or_directory(
        project.path(),
        Some("src/consumer/@package.moth"),
    ));
    let support = direct
        .project
        .successful_artefacts_in_module_id_order()
        .find_map(|artifact| artifact.support_interface.as_ref())
        .expect("the selected support facade publishes its own interface");
    assert_eq!(exported_constant_text(support, "reported"), "normal normal");
}

#[test]
fn normal_and_support_consumers_call_the_same_selected_shared_methods() {
    let compiled = compile_fixture(&[
        (
            "src/@entry.moth",
            "@provider Counter, make_meter\n@consumer from_support\n\nmeter #Counter = make_meter()\nnormal #= meter.caption()\nsupport #= from_support()\n[:normal=[normal] support=[support]]\n",
        ),
        (
            "src/provider/@mod.moth",
            "$export\n@model Meter as Counter, make_meter\n\n$export\nCounter.caption, Counter.other\n",
        ),
        (
            "src/provider/@package.moth",
            "$export\n@model Meter as Gauge, make_meter\n\n$export\nGauge.other, Gauge.caption\n\
             $export\nParcel = (_text String)\n\
             open_parcel #{ -> String: return Parcel(\"support\")._text }\n\
             $export\nread_parcel #{ -> String: return open_parcel() }\n",
        ),
        (
            "src/provider/model.moth",
            "\
Meter = (_text String)
make_meter #{ -> Meter:
    return Meter(\"shared\")
}
caption #{this Meter -> String:
    return this.internal()
}
internal #{this Meter -> String:
    return this._text
}
other #{this Meter -> String:
    return \"second\"
}
",
        ),
        (
            "src/consumer/@mod.moth",
            "@provider Gauge, make_meter, read_parcel\n\n$export\nfrom_support #{ -> String:\n    meter #Gauge = make_meter()\n    return [:[meter.caption()]-[read_parcel()]]\n}\n",
        ),
    ]);
    assert_eq!(
        entry_folded_output(&compiled).trim(),
        "normal=shared support=shared-support"
    );
}

#[test]
fn paired_facade_storage_keeps_the_other_facades_selected_methods() {
    let compiled = compile_fixture(&[
        (
            "src/@entry.moth",
            "@provider State\n@consumer Counter, make_counter\n\nstate #State = State(4)\nvalue #Counter = make_counter()\n[:[state.read()]/[value.total()]]\n",
        ),
        (
            "src/provider/@mod.moth",
            "$export\n@model State\n$export\nState.read, State.decorate\n",
        ),
        (
            "src/provider/@package.moth",
            "$export\n@model Counter, make_counter\n$export\nCounter.total\n",
        ),
        (
            "src/provider/model.moth",
            "\
State = (count I32, icon String = [:[@assets/stored.svg]])
Counter = (_state State)
read #{this State -> I32: return this.count}
decorate #{this State, extra String = [:[@assets/normal.svg]] -> String: return extra}
total #{this Counter -> I32: return this._state.read()}
make_counter #{ -> Counter: return Counter(State(7)) }
",
        ),
        (
            "src/consumer/@mod.moth",
            "$export\n@provider Counter, make_counter\n",
        ),
        ("src/provider/assets/stored.svg", "<svg/>"),
        ("src/provider/assets/normal.svg", "<svg/>"),
    ]);
    assert_eq!(entry_folded_output(&compiled).trim(), "4/7");
    use crate::build_system::resource_unions::{
        ResourceOriginUnion, append_exported_interface_resources,
    };
    let provider = compiled
        .project
        .successful_artefacts_in_module_id_order()
        .find(|artifact| artifact.support_interface.is_some())
        .unwrap();
    for (interface, expected) in [
        (
            provider.normal_interface.as_ref().unwrap(),
            &["assets/stored.svg", "assets/normal.svg"][..],
        ),
        (
            provider.support_interface.as_ref().unwrap(),
            &["assets/stored.svg"][..],
        ),
    ] {
        let mut assets = ResourceOriginUnion::new();
        append_exported_interface_resources(&mut assets, interface).unwrap();
        assert_eq!(
            assets
                .origins()
                .iter()
                .map(|origin| origin.logical_path().as_str())
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn wrapper_only_reexport_keeps_exposed_slot_receiver_defaults() {
    use crate::build_system::resource_unions::{
        ResourceOriginUnion, append_exported_interface_resources,
    };

    for (binding, expected) in [
        ("wrapper", &["assets/slot.svg"][..]),
        ("hidden", &[][..]),
        ("mixed", &["assets/slot.svg"][..]),
    ] {
        let facade = format!("$export\n@provider {binding}\n");
        let compiled = compile_fixture(&[
            ("src/@entry.moth", "[:done]\n"),
            ("src/@package.moth", &facade),
            (
                "src/provider/@mod.moth",
                "\
$export
State = (count I32)
decorate #{this State, extra String = [:[@assets/slot.svg]] -> String: return extra}
$export
State.decorate
$export
wrapper #String = [loop from [State] |row|:[row.count]]
shared #= (render = wrapper)
$export
hidden #= (_internal = shared)
$export
mixed #= (_internal = shared, visible = shared)
",
            ),
            ("src/provider/assets/slot.svg", "<svg/>"),
        ]);
        let interface = entry_artifact(&compiled)
            .support_interface
            .as_ref()
            .expect("wrapper-only facade");
        let mut assets = ResourceOriginUnion::new();
        append_exported_interface_resources(&mut assets, interface).unwrap();
        assert_eq!(
            assets
                .origins()
                .iter()
                .map(|origin| origin.logical_path().as_str())
                .collect::<Vec<_>>(),
            expected,
            "{binding}"
        );
    }
}

#[test]
fn private_representation_limit_requires_a_public_trait_in_both_modes() {
    for export in [
        "Counter = (_state State of Data)",
        "settings #= [in rows, (_state = state)]",
    ] {
        let source = format!(
            "LOCAL = {{ count I32 }}\nItem = LOCAL\nData = (count I32)\nState of Item = (item Item)\nstate #State of Data = State(Data(3))\n$export\n{export}\n"
        );
        let project = write_project_fixture(&[
            ("src/@entry.moth", "@provider as published\n[:unused]\n"),
            ("src/provider/@mod.moth", &source),
        ]);
        let root = project.path().canonicalize().unwrap();
        let reject = |file| {
            rejection(
                &root,
                &direct_or_directory(&root, file),
                "MOTH-RULE-0074",
                None,
            )
        };
        let site = reject(None);
        assert_eq!(site, reject(Some("src/@entry.moth")));
        assert_eq!(site.token, "Item");
    }
}

const EVIDENCE_PROVIDER: &str = "\
$export
@logic render

$export
Label = (_text String)

$export
make_label { -> Label:
    return Label(\"owner\")
}

read {this Label -> String:
    return this._text
}

to_string {this Label -> String:
    return this.read()
}

$export
render_owner { -> String:
    return render(make_label())
}

$export
convert_owner { -> String:
    return cast make_label()
}

T = {}
$export
replay_owner {value T -> String:
    label = make_label()
    return Label(label._text).read()
}
";

const EVIDENCE_LOGIC: &str = "\
$export
READABLE = {
    read {This -> String},
}

Subject = READABLE
$export
render {value Subject -> String:
    return value.read()
}
";

#[test]
fn generated_replay_can_use_declaring_private_methods_and_explicit_caller_evidence() {
    let project = write_project_fixture(&[
        (
            "src/@entry.moth",
            "\
@provider render_owner, replay_owner, convert_owner

first = render_owner()
second = replay_owner(true)
third = convert_owner()
$runtime
[:[first] [second] [third]]
",
        ),
        ("src/provider/@mod.moth", EVIDENCE_PROVIDER),
        ("src/provider/logic/@mod.moth", EVIDENCE_LOGIC),
    ]);
    for mode in [None, Some("src/@entry.moth")] {
        let compiled = successful_compilation_value(direct_or_directory(project.path(), mode));
        assert_eq!(
            compiled.project.generated.sidecars().count(),
            2,
            "{mode:?}: drive both generic replays"
        );
    }
}

#[test]
fn foreign_proof_and_conversion_demands_do_not_inherit_the_owners_access() {
    for (demand, diagnostic, reason, token) in [
        (
            "render(label)",
            "MOTH-RULE-0057",
            "invalid_generic_instantiation.missing_trait_evidence",
            "label",
        ),
        (
            "cast label",
            "MOTH-RULE-0098",
            "unavailable_conversion.missing",
            "cast",
        ),
    ] {
        for owner_first in [true, false] {
            let mut entry = String::from(
                "\
@provider make_label, render_owner, convert_owner, render
label = make_label()
",
            );
            let owner = "owner_proof = render_owner()\nowner_cast = convert_owner()\n";
            let foreign = format!("foreign String = {demand}\n");
            if owner_first {
                entry.push_str(owner);
                entry.push_str(&foreign);
            } else {
                entry.push_str(&foreign);
                entry.push_str(owner);
            }
            entry.push_str("$runtime\n[:[foreign] [owner_proof] [owner_cast]]\n");
            let project = write_project_fixture(&[
                ("src/@entry.moth", &entry),
                ("src/provider/@mod.moth", EVIDENCE_PROVIDER),
                ("src/provider/logic/@mod.moth", EVIDENCE_LOGIC),
            ]);
            let rejected = reject_both(project.path(), "src/@entry.moth", diagnostic, reason);
            assert_eq!(rejected.file, Path::new("src/@entry.moth"));
            assert_eq!(rejected.token, token);
        }
    }
}

#[test]
fn reached_selected_receiver_obligations_are_checked_without_public_origins() {
    for generic in [false, true] {
        let (nominal, method, demand) = if generic {
            (
                "T = {}\n$export\nMeter of T = (count I32, tag T)",
                "read {this Meter of T -> I32:\n    return this.count + 1\n}",
                "meter Meter of Bool = Meter(4, true)\n$runtime\n[:[meter.read()]]\n",
            )
        } else {
            (
                "$export\nMeter = (count I32)",
                "read {this Meter -> I32:\n    return this.count + 1\n}",
                "[:unused]\n",
            )
        };
        let provider = format!("{nominal}\n\n{method}\n\n$export\nMeter.read\n");
        let entry = format!("@provider Meter\n\n{demand}");
        let project = write_project_fixture(&[
            ("src/@entry.moth", &entry),
            ("src/provider/@mod.moth", &provider),
        ]);
        let rejected = reject_both(
            project.path(),
            "src/@entry.moth",
            "MOTH-RULE-0051",
            "invalid_fallible_handling.unhandled_builtin_failure_in_exported_function",
        );
        assert_eq!(rejected.file, Path::new("src/provider/@mod.moth"));
    }
}

#[test]
fn selected_generic_receiver_closes_the_generated_failure_lane_in_both_modes() {
    use crate::compiler_frontend::hir::failure_facts::HirBuiltinFailureBoundary;
    use crate::compiler_frontend::semantic_identity::GeneratedDeclarationIdentity;

    let project = write_project_fixture(&[
        (
            "src/@entry.moth",
            "@provider Meter\n\nmeter Meter of Bool = Meter(true)\n$runtime\n[:[meter.read()]]\n",
        ),
        (
            "src/provider/@mod.moth",
            "$export\n@model Meter\n\n$export\nMeter.read\n",
        ),
        (
            "src/provider/model.moth",
            "@operations\n\nElement = {}\nMeter of Element = (tag Element)\n",
        ),
        (
            "src/provider/operations.moth",
            "\
@model Meter

Result = {}
read {
    this Meter of Result -> Result
:
    return this.tag
}
",
        ),
    ]);
    for mode in [None, Some("src/@entry.moth")] {
        let compiled = successful_compilation_value(direct_or_directory(project.path(), mode));
        let mut sidecars = compiled.project.generated.sidecars();
        let hir = &sidecars
            .next()
            .expect("read must materialise")
            .module
            .executable
            .hir;
        assert!(
            sidecars.next().is_none(),
            "{mode:?}: only read should materialise"
        );
        let (identity, root) = hir
            .function_ids_by_generated
            .iter()
            .next()
            .expect("generated read origin");
        assert_eq!(
            matches!(
                identity.declaration(),
                GeneratedDeclarationIdentity::Public(_)
            ),
            mode.is_none(),
            "{mode:?}: reached method must not acquire a public origin",
        );
        assert_eq!(
            hir.function_failure_facts[root].boundary,
            HirBuiltinFailureBoundary::ExportedNoSlot,
            "{mode:?}: selected receiver must keep its closed contract",
        );
    }
}

fn split_conversion_fixture(
    entry: &str,
    selected_method: Option<&str>,
    infallible: &str,
    owner_application: &str,
) -> tempfile::TempDir {
    let facade = match selected_method {
        Some(method) => format!("$export\n@model Box\n\n$export\nBox.{method}\n"),
        None => "$export\n@model Box\n".to_owned(),
    };
    let model = format!(
        "\
@infallible
@fallible

Item = {{}}
Box of Item = (label String, value Item)
{owner_application}"
    );
    write_project_fixture(&[
        ("src/@entry.moth", entry),
        ("src/provider/@mod.moth", &facade),
        ("src/provider/model.moth", &model),
        ("src/provider/infallible.moth", infallible),
        (
            "src/provider/fallible.moth",
            "\
@model Box

Item = {}
try_to_string {
    this Box of Item -> String, Error!
:
    return this.label
}
",
        ),
    ])
}

fn conversion_pair_rejection(root: &Path, reason: &str) -> Rejection {
    let root = root.canonicalize().expect("canonical fixture");
    let check = |mode| {
        let result = direct_or_directory(&root, mode);
        let primary = rejection(&root, &result, "MOTH-RULE-0097", Some(reason));
        let reports = super::super::create_project_modules_tests::diagnosed_reports(&result);
        let (report, diagnostic) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .expect("conversion conflict");
        let context = DiagnosticRenderContext::for_report(report);
        let mut witnesses = diagnostic.durable_labels();
        for (file, method) in [
            ("src/provider/infallible.moth", "to_string"),
            ("src/provider/fallible.moth", "try_to_string"),
        ] {
            let label = witnesses.next().expect("both methods must be labelled");
            let site = context
                .site_position(label.site)
                .expect("conversion witness");
            let path = site.host_path.expect("authored method source");
            assert_eq!(
                path.strip_prefix(&root).unwrap(),
                Path::new(file),
                "{mode:?}"
            );
            let source = fs::read_to_string(path).expect("unchanged fixture source");
            assert_eq!(
                &source[site.byte_range.start as usize..site.byte_range.end as usize],
                method,
                "{mode:?}"
            );
        }
        assert!(witnesses.next().is_none(), "{mode:?}");
        primary
    };
    let directory = check(None);
    assert_eq!(directory, check(Some("src/@entry.moth")));
    directory
}

#[test]
fn unused_conversion_conflicts_include_the_owners_unselected_method_in_both_modes() {
    let project = split_conversion_fixture(
        "@provider Box\n[:unused]\n",
        Some("try_to_string"),
        "\
@model Box

Item = {}
to_string {
    this Box of Item -> String
:
    return this.label
}
",
        "",
    );
    let rejected = conversion_pair_rejection(project.path(), "conversion_conflict.declaration");
    assert_eq!(rejected.file, Path::new("src/provider/infallible.moth"));
    assert_eq!(rejected.token, "to_string");
}

#[test]
fn applied_conversion_pairs_are_checked_in_each_authored_source_in_both_modes() {
    let entry = r#"@provider Box

consumer #Box of String = Box("fallible", "infallible")
[:[consumer.label]]

value = consumer
converted String = cast value catch then "failure"
$runtime
[:[converted]]
"#;
    let infallible = "\
@model Box

Item = {}
to_string {
    this Box of Item -> Item
:
    return this.value
}
";
    for selection in [None, Some("to_string"), Some("try_to_string")] {
        let project = split_conversion_fixture(entry, selection, infallible, "");
        if let Some(method) = selection {
            for mode in [None, Some("src/@entry.moth")] {
                let compiled =
                    successful_compilation_value(direct_or_directory(project.path(), mode));
                assert_eq!(entry_folded_output(&compiled), "fallible");
                let conversions = compiled
                    .project
                    .generated
                    .sidecars()
                    .map(|sidecar| sidecar.identity.declaration().defining_name())
                    .collect::<Vec<_>>();
                assert_eq!(conversions, [method], "{mode:?}");
            }
        } else {
            let rejected = reject_both(
                project.path(),
                "src/@entry.moth",
                "MOTH-RULE-0098",
                "unavailable_conversion.missing",
            );
            assert_eq!(rejected.file, Path::new("src/@entry.moth"));
            assert_eq!(rejected.token, "cast");
        }

        // The foreign constant's constructor checks Box of String in the deferred
        // application pass, before the owner's alias is checked in the flattened build.
        let owner = split_conversion_fixture(
            entry,
            selection,
            infallible,
            "\nOwnerBox as Box of String\n",
        );
        let rejected = conversion_pair_rejection(owner.path(), "conversion_conflict.application");
        assert_eq!(rejected.file, Path::new("src/provider/model.moth"));
        assert_eq!(rejected.token, "OwnerBox");
    }
}

#[test]
fn trait_evidence_accepts_a_selected_getter_but_not_a_private_field_requirement() {
    let provider = "\
Item = {}
$export
Label of Item = (title String, _count I32, token Item)

count {
    this Label of Item -> I32
:
    return this._count
}

$export
Label.count

$export
make_label {
    -> Label of Bool
:
    return Label(\"owner\", 4, true)
}
";
    let entry = "\
@provider make_label

READABLE = {
    title String,
    count {This -> I32},
}

describe {
    item READABLE -> String
:
    return [:[item.title]=[item.count()]]
}

result = describe(make_label())
$runtime
[:[result]]
";
    let project = write_project_fixture(&[
        ("src/@entry.moth", entry),
        ("src/provider/@mod.moth", provider),
    ]);
    for mode in [None, Some("src/@entry.moth")] {
        let compiled = successful_compilation_value(direct_or_directory(project.path(), mode));
        let mut dispatch = compiled
            .project
            .generated
            .sidecars()
            .map(|sidecar| sidecar.identity.declaration().defining_name())
            .collect::<Vec<_>>();
        dispatch.sort_unstable();
        assert_eq!(dispatch, ["count", "describe"], "{mode:?}");
    }

    for export in ["", "$export\n"] {
        let provider = format!("{provider}\n{export}STORED_COUNT = {{ _count I32 }}\n");
        let project = write_project_fixture(&[
            ("src/@entry.moth", "@provider make_label\n[:unused]\n"),
            ("src/provider/@mod.moth", &provider),
        ]);
        let root = project.path().canonicalize().expect("canonical fixture");
        let check = |mode| {
            rejection(
                &root,
                &direct_or_directory(&root, mode),
                "MOTH-RULE-0021",
                None,
            )
        };
        let directory = check(None);
        assert_eq!(directory, check(Some("src/@entry.moth")));
        assert_eq!(directory.file, Path::new("src/provider/@mod.moth"));
        assert_eq!(directory.token, "_count");
    }
}
