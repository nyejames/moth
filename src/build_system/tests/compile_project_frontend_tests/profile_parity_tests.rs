//! Debug/release semantic parity through the full build service.
//!
//! WHAT: builds one project root twice through `build_project`, without and with `Flag::Release`,
//!       and compares the semantic facts the frontend hands to the backend: each module and
//!       generated sidecar's HIR (CFG, operations, numeric modes, failure and constraint side
//!       tables, call summaries, provenance), type environment, borrow report, numeric proofs,
//!       link facts, resources and entry metadata including folded const fragments; project facade
//!       and source-package facade interfaces; the text of every interned string; and successful
//!       build warnings. A diagnosed project compares every rendered diagnostic field instead.
//! WHY: the frontend takes no build profile, so profile independence is structural; `build_project`
//!      is the one place a profile exists before backend lowering. Comparing the backend handoff
//!      catches any future path that lets the profile reach semantic compilation.

use super::entry_api_stability_tests::interface_fingerprint_content;
use super::package_materialisation_tests::RegisteredPackagesHtmlBuilder;
use super::write_project_fixture;
use crate::build_system::BuildProfile;
use crate::build_system::backend_build_context::BackendBuildContext;
use crate::build_system::build::{
    BackendBuilder, BackendInvocationFailure, Project, ProjectCompilation, ProjectEntry,
    build_project,
};
use crate::builder_surface::BuilderSurface;
use crate::compiler_frontend::Flag;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_messages::DiagnosticDiscoveryStops;
use crate::compiler_frontend::compiler_messages::compiler_errors::CompilationOutcome;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet;
use crate::compiler_frontend::compiler_messages::render::{DiagnosticRenderContext, terminal};
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::folded_value::{OwnedFoldedString, OwnedFoldedStringPiece};
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::module_compilation::artefact::Module;
use crate::compiler_frontend::paths::resource_identity::StableResourceOwnerId;
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
};
use crate::projects::settings::{Config, ProjectConfigError};
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use std::cell::RefCell;
use std::convert::Infallible;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

type HandoffAssertion = fn(&ProjectCompilation, &Config, &StringTable);

/// HTML builder that records the semantic handoff before delegating backend lowering.
struct SemanticCaptureBuilder {
    html: RegisteredPackagesHtmlBuilder,
    snapshot: RefCell<Option<String>>,
    assert_handoff: HandoffAssertion,
}

impl BackendBuilder for SemanticCaptureBuilder {
    type Error = Infallible;

    fn frontend_surface(&self) -> BuilderSurface {
        self.html.frontend_surface()
    }

    fn validate_project_config(
        &self,
        config: &Config,
        strings: &mut DiagnosticStringBuilder<'_>,
    ) -> Result<(), ProjectConfigError> {
        self.html.validate_project_config(config, strings)
    }

    fn build_backend(
        &self,
        compilation: ProjectCompilation,
        config: &Config,
        build_profile: BuildProfile,
        flags: &[Flag],
        context: &mut BackendBuildContext<'_>,
    ) -> Result<Project, BackendInvocationFailure<Infallible>> {
        (self.assert_handoff)(&compilation, config, context.strings());
        *self.snapshot.borrow_mut() = Some(semantic_snapshot(&compilation, context.strings()));
        self.html
            .build_backend(compilation, config, build_profile, flags, context)
    }
}

/// Pretty `Debug` keeps one fact per line, so the first differing line names the divergence.
///
/// The builder-provided external package registry is omitted: it is builder input, not a frontend
/// product.
fn semantic_snapshot(compilation: &ProjectCompilation, strings: &StringTable) -> String {
    let mut snapshot = String::new();
    for (package, artefact) in compilation.facade_artefacts() {
        let _ = writeln!(snapshot, "interface_owner: {package:?}");
        for (role, interface) in [
            ("normal", &artefact.normal_interface),
            ("support", &artefact.support_interface),
        ] {
            let interface = interface.as_ref().map(interface_fingerprint_content);
            let _ = writeln!(snapshot, "{role}_interface: {interface:#?}");
        }
    }
    for module in compilation.modules() {
        let executable = &module.executable;
        if !executable.hir.function_ids_by_generated.is_empty() {
            let _ = writeln!(
                snapshot,
                "generated: {:#?}",
                executable.hir.function_ids_by_generated
            );
        }
        let _ = writeln!(
            snapshot,
            "hir: {:#?}\ntypes: {:#?}\nborrows: {:#?}\nnumeric_proofs: {:#?}\nresources: {:#?}",
            executable.hir,
            executable.type_environment,
            executable.borrow_analysis,
            executable.numeric_proofs,
            executable.resource_table
        );
        let _ = writeln!(
            snapshot,
            "link_facts: {:#?}\nexternal_imports: {:#?}",
            module.link_facts.functions, module.link_facts.external_import_candidates
        );
        if let Some(entry) = &module.metadata.entry {
            let _ = writeln!(
                snapshot,
                "entry_point: {:?}\nroot_activity: {:#?}",
                entry.entry_point, entry.root_activity
            );
            for fragment in &entry.const_top_level_fragments {
                let _ = writeln!(
                    snapshot,
                    "const_fragment: {} {:?} {:?}\n{:#?}",
                    fragment.runtime_insertion_index,
                    fragment.destination,
                    fragment.span,
                    fragment.value
                );
            }
        }
    }
    for entry in compilation.entries() {
        let _ = writeln!(
            snapshot,
            "entry_resource_union: {:#?}\nentry_resource_uses: {:#?}\nentry_site_root_uses: {:#?}",
            entry.resource_union.origins(),
            entry.reachability.reachable_resource_uses,
            entry.reachability.reachable_site_root_uses,
        );
    }
    for (_, text) in strings.iter() {
        let _ = writeln!(snapshot, "string: {text:?}");
    }
    snapshot
}

enum SemanticOutcome {
    Built(String),
    Diagnosed(String),
}

fn build_semantics(
    root: &Path,
    flags: &[Flag],
    packages: Vec<(String, PathBuf)>,
) -> SemanticOutcome {
    build_semantics_with_assertion(root, flags, packages, |_, _, _| {})
}

fn build_semantics_with_assertion(
    root: &Path,
    flags: &[Flag],
    packages: Vec<(String, PathBuf)>,
    assert_handoff: HandoffAssertion,
) -> SemanticOutcome {
    let builder = SemanticCaptureBuilder {
        html: RegisteredPackagesHtmlBuilder { packages },
        snapshot: RefCell::new(None),
        assert_handoff,
    };
    let mut discovery_stops = DiagnosticDiscoveryStops::NONE;
    let build = build_project(
        &builder,
        root.to_str().expect("temporary path should be UTF-8"),
        flags,
        &BuildConfigInputSet::new(),
        &mut discovery_stops,
    )
    .unwrap_or_else(|never| match never {});
    let build_result = match build {
        Ok(CompilationOutcome::Success { value, .. }) => value,
        Ok(CompilationOutcome::Diagnosed(reports)) => {
            return SemanticOutcome::Diagnosed(rendered_diagnostics(&reports, root));
        }
        Err(errors) => panic!("the parity fixture must not fail infrastructure: {errors:?}"),
    };
    let mut snapshot = builder
        .snapshot
        .into_inner()
        .expect("a successful build must reach the backend");
    match build_result.finish_output(Ok(())) {
        Ok(CompilationOutcome::Success { warnings, .. }) => {
            if let Some(warnings) = warnings {
                snapshot.push_str("warnings:\n");
                snapshot.push_str(&rendered_diagnostics(&warnings, root));
            }
        }
        Ok(CompilationOutcome::Diagnosed(reports)) => {
            panic!(
                "finishing a successful build must not diagnose:\n{}",
                rendered_diagnostics(&reports, root)
            )
        }
        Err(errors) => panic!("finishing a successful build must not fail: {errors:?}"),
    }
    SemanticOutcome::Built(snapshot)
}

/// Render each record's code, reason, severity, title, root-relative locations and labels,
/// message and guidance.
fn rendered_diagnostics(reports: &DiagnosticReportSet, root: &Path) -> String {
    let mut rendered = String::new();
    for (report, view) in reports.iter() {
        let context = DiagnosticRenderContext::for_report(report);
        let descriptor = view.descriptor();
        let _ = writeln!(
            rendered,
            "code: {} | reason: {:?} | severity: {:?} | title: {}",
            descriptor.code,
            view.reason_key(),
            view.severity(),
            descriptor.title
        );
        for line in terminal::format_terminal_locations_for_test(view, context, root)
            .into_iter()
            .chain(terminal::format_guidance_view(view, context))
        {
            let _ = writeln!(rendered, "  {line}");
        }
    }
    rendered
}

/// Report the first differing line with its enclosing context rather than two multi-megabyte
/// snapshots.
fn assert_same_semantics(expected: &str, actual: &str) {
    let expected_lines = expected.lines().collect::<Vec<_>>();
    let actual_lines = actual.lines().collect::<Vec<_>>();
    let first_difference = (0..expected_lines.len().max(actual_lines.len()))
        .find(|&index| expected_lines.get(index) != actual_lines.get(index));
    if let Some(index) = first_difference {
        let context =
            expected_lines[index.saturating_sub(8)..index.min(expected_lines.len())].join("\n");
        panic!(
            "frontend semantics diverge at snapshot line {}:\n{context}\n  expected: {}\n  actual:   {}",
            index + 1,
            expected_lines.get(index).unwrap_or(&"<end of snapshot>"),
            actual_lines.get(index).unwrap_or(&"<end of snapshot>")
        );
    }
}

const CONFIG: &str = "[in project_name:profile_parity]\n";

/// Required const calls, a folded const fragment, static selection, authored-dead validation,
/// constraint evidence beside ordinary calls, imported and trusted Core calls and a generated
/// generic sidecar.
const ACCEPTED_ENTRY: &str = r#"@core/text length
@core/random random_int
@helpers scaled, show_value
@builder/test/parity from_package

limit #= 4

doubled #{value I32  -> I32:
    return value * 2
}

divisor {  -> I32:
    return 2
}

literal_half {must NOT_FAIL, value I32  -> I32:
    return value // 2
}

guarded {value I32  -> I32:
    if false {
        assert(false)
    }
    q I32 = value // divisor() catch then 0
    return q
}

folded #= doubled(limit)
[: limit=[limit] folded=[folded]]
x ~= scaled(3)
if folded is 8 {
    ~x = x + 1
}
if x {
    case 10: ~x = x + 1
    else: ~x = 0
}
message String = show_value(divisor())
count = random_int(1, 3)
size = length(message)
package_value = from_package(divisor())
$runtime
[:folded=[folded] x=[x] count=[count] size=[size] half=[literal_half(10)] guarded=[guarded(6)] message=[message] package=[package_value]]
"#;

const HELPERS: &str = r#"$export
scaled {value I32  -> I32:
    return value * 3 catch then 0
}

T = CASTABLE_TO_STRING
$export
show_value {value T  -> String:
    return cast value
}
"#;

const SOURCE_PACKAGE: &str = r#"T = {}
identity {value T  -> T:
    return value
}

$export
from_package {value I32  -> I32:
    if value is 0 {
        return 1
    }
    return identity(value)
}
"#;

/// Ordinary call results must not discharge `must NOT_FAIL` evidence in either profile.
const REJECTED_ENTRY: &str = r#"divisor {  -> I32:
    return 2
}

probe_local {must NOT_FAIL, value I32  -> I32:
    d I32 = divisor()
    result I32 = value // d catch {
        assert(false)
    }
    return result
}

probe_direct {must NOT_FAIL, value I32  -> I32:
    return value // divisor()
}

$runtime
[:[probe_local(4)] [probe_direct(6)]]
"#;

fn built_snapshot(root: &Path, flags: &[Flag], package: &Path) -> String {
    let packages = vec![("builder/test/parity".to_owned(), package.to_path_buf())];
    match build_semantics(root, flags, packages) {
        SemanticOutcome::Built(snapshot) => snapshot,
        SemanticOutcome::Diagnosed(reports) => {
            panic!("the accepted parity fixture must build with {flags:?}:\n{reports}")
        }
    }
}

fn diagnosed_reports(root: &Path, flags: &[Flag]) -> String {
    match build_semantics(root, flags, Vec::new()) {
        SemanticOutcome::Diagnosed(reports) => reports,
        SemanticOutcome::Built(_) => {
            panic!("ordinary call results must not prove `must NOT_FAIL` with {flags:?}")
        }
    }
}

#[test]
fn accepted_project_hands_identical_semantics_to_debug_and_release_backends() {
    let project = write_project_fixture(&[
        ("@config.moth", CONFIG),
        ("@entry.moth", ACCEPTED_ENTRY),
        ("helpers/@mod.moth", HELPERS),
    ]);

    let package = write_project_fixture(&[("@package.moth", SOURCE_PACKAGE)]);
    let dev = built_snapshot(project.path(), &[], package.path());
    let release = built_snapshot(project.path(), &[Flag::Release], package.path());
    assert_same_semantics(&dev, &release);

    // Capture the project and package's generated bodies, the source-package facade, and exact
    // interned scope names rather than normalizing away differences between builds.
    assert_eq!(
        dev.lines()
            .filter(|line| line.starts_with("generated: "))
            .count(),
        2,
        "expected one generated module in the project and one in the source package"
    );
    assert!(dev.contains(
        "interface_owner: Some(\"builder/test/parity\")\nnormal_interface: None\nsupport_interface: Some("
    ));
    assert!(dev.contains("const_fragment: "));
    assert!(dev.contains("string: \"$scope_"));

    let root = project.path();
    let package = package.path();
    let started = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let parallel = scope.spawn(|| {
            started.wait();
            built_snapshot(root, &[Flag::Release], package)
        });
        started.wait();
        let repeated = built_snapshot(root, &[], package);
        assert_same_semantics(&dev, &repeated);
        assert_same_semantics(
            &dev,
            &parallel.join().expect("parallel compilation panicked"),
        );
    });
}

#[test]
fn rejected_project_reports_identical_diagnostics_in_debug_and_release() {
    let project =
        write_project_fixture(&[("@config.moth", CONFIG), ("@entry.moth", REJECTED_ENTRY)]);

    let dev = diagnosed_reports(project.path(), &[]);
    let release = diagnosed_reports(project.path(), &[Flag::Release]);

    // `probe_local` traps through its handler's assertion; `probe_direct` lets the division's
    // recoverable failure escape.
    let records = dev
        .lines()
        .filter(|line| line.starts_with("code: "))
        .collect::<Vec<_>>();
    let reason_record = |reason: &str| {
        format!(
            "code: MOTH-RULE-0091 | reason: Some(\"invalid_source_constraint.{reason}\") | severity: Error | title: Source constraint not satisfied"
        )
    };
    assert_eq!(
        records,
        [
            reason_record("trap_assertion"),
            reason_record("escaping_error")
        ]
    );
    assert_same_semantics(&dev, &release);
}

fn assert_build_handoff_parity(
    root: &Path,
    packages: &[(String, PathBuf)],
    assert_handoff: HandoffAssertion,
) {
    let build = |flags: &[Flag]| match build_semantics_with_assertion(
        root,
        flags,
        packages.to_vec(),
        assert_handoff,
    ) {
        SemanticOutcome::Built(snapshot) => snapshot,
        SemanticOutcome::Diagnosed(reports) => {
            panic!("the const parity fixture must build with {flags:?}:\n{reports}")
        }
    };
    assert_same_semantics(&build(&[]), &build(&[Flag::Release]));
}

fn assert_diagnostic_parity(source: &str) -> String {
    let project = write_project_fixture(&[("@config.moth", CONFIG), ("@entry.moth", source)]);
    let root = project
        .path()
        .canonicalize()
        .expect("resolve the project root");
    let reports = |flags: &[Flag]| match build_semantics(&root, flags, Vec::new()) {
        SemanticOutcome::Diagnosed(reports) => reports,
        SemanticOutcome::Built(_) => panic!("const parity fixture must diagnose with {flags:?}"),
    };
    let dev = reports(&[]);
    assert_same_semantics(&dev, &reports(&[Flag::Release]));
    dev
}

fn name_at_path<'a>(
    module: &Module,
    strings: &'a StringTable,
    path: Option<PathId>,
) -> Option<&'a str> {
    module
        .executable
        .path_table
        .component(path?)
        .map(|name| strings.resolve(name))
}

fn assert_ordinary_local_target(
    entry: &ProjectEntry<'_>,
    strings: &StringTable,
    name: &str,
    calls: usize,
) -> FunctionId {
    let module = entry.module;
    let hir = &module.executable.hir;
    let start = hir.start_function.expect("runtime entry");
    let target = hir
        .functions
        .iter()
        .find(|function| {
            name_at_path(
                module,
                strings,
                hir.side_table.function_name_path(function.id),
            ) == Some(name)
        })
        .expect("the ordinary call target must survive")
        .id;
    assert_eq!(hir.functions.len(), 2, "no executable const declarations");
    assert_eq!(
        hir.blocks
            .iter()
            .flat_map(|block| &block.statements)
            .filter(|statement| {
                matches!(
                    &statement.kind,
                    HirStatementKind::Call { target: CallTarget::Local(id), .. } if *id == target
                )
            })
            .count(),
        calls,
        "HIR must retain the ordinary runtime target"
    );
    assert!(
        module
            .link_facts
            .functions
            .direct_call_edges()
            .eq(std::iter::once((start, CallTarget::Local(target)))),
        "link facts must retain one edge for the ordinary runtime target"
    );
    assert!(
        entry
            .reachability
            .backend_selection()
            .contains_function(target)
    );
    assert!(
        entry
            .external_imports
            .iter()
            .all(|import| import.required_runtime_imports.is_empty()),
        "the fixture must not acquire a runtime import requirement"
    );
    target
}

const NAMED_CAPACITY_USE: &str = r#"
size #I32 = capacity()
Items as [size I32]
probe {  -> I32:
    items Items = [1, 2]
    return items.length()
}

$runtime
[:[probe()]]
"#;

const VALID_CAPACITY: &str = "capacity #{  -> I32:\n    return 2\n}\n";

const STALE_CAPACITY: &str = r#"capacity #{  -> I32:
    items ~[I32] = [1]
    observer = items
    ~items.push(2)
    return observer.length()
}
"#;

#[test]
fn named_const_capacity_has_the_same_resolved_type_and_runtime_handoff() {
    let source = format!("{VALID_CAPACITY}{NAMED_CAPACITY_USE}");
    let project = write_project_fixture(&[("@config.moth", CONFIG), ("@entry.moth", &source)]);
    assert_build_handoff_parity(project.path(), &[], |compilation, _, strings| {
        let entries = compilation.entries();
        let [entry] = entries.as_slice() else {
            panic!("expected one entry");
        };
        let module = entry.module;
        let executable = &module.executable;
        let hir = &executable.hir;
        let items = hir
            .blocks
            .iter()
            .flat_map(|block| &block.locals)
            .find(|local| {
                name_at_path(module, strings, hir.side_table.local_name_path(local.id))
                    == Some("items")
            })
            .expect("the typed runtime binding must survive");
        assert_eq!(
            executable
                .type_environment
                .collection_fixed_capacity(items.ty),
            Some(2)
        );
        assert_eq!(
            executable
                .type_environment
                .collection_element_type(items.ty),
            Some(builtin_type_ids::fixed_scalar(FixedScalar::I32))
        );
        assert_ordinary_local_target(entry, strings, "probe", 1);
    });
}

#[test]
fn required_capacity_initializer_and_default_report_the_same_stale_donor() {
    for consumer in [
        NAMED_CAPACITY_USE,
        "\nfolded #I32 = capacity()\n[:[folded]]\n",
        "\nprobe {value I32 = capacity()  -> I32:\n    return value\n}\n$runtime\n[:[probe()]]\n",
    ] {
        let dev = assert_diagnostic_parity(&format!("{STALE_CAPACITY}{consumer}"));
        let lines = dev.lines().collect::<Vec<_>>();
        assert_eq!(
            &lines[..2],
            [
                "code: MOTH-BORROW-0010 | reason: Some(\"invalid_const_access.invalidated_reference\") | severity: Error | title: Invalid const access",
                "  @entry.moth:5:12",
            ],
            "{consumer}:\n{dev}"
        );
        for (line, label) in [
            (3, "reference acquired here"),
            (4, "invalidating write here"),
            (8, "const call entered here"),
        ] {
            assert!(
                lines.iter().any(|site| {
                    site.starts_with(&format!("  info: {line}:")) && site.ends_with(label)
                }),
                "{consumer}: missing {label} at line {line}:\n{dev}"
            );
        }
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.starts_with("code: "))
                .count(),
            1
        );
    }
}

#[test]
fn direct_const_call_in_collection_capacity_keeps_the_existing_grammar() {
    let source = format!(
        "{VALID_CAPACITY}\nprobe {{  -> I32:\n    items [capacity() I32] = []\n    return items.length()\n}}\n$runtime\n[:[probe()]]\n"
    );
    let reports = assert_diagnostic_parity(&source);
    let lines = reports.lines().collect::<Vec<_>>();
    assert_eq!(
        &lines[..2],
        [
            "code: MOTH-SYNTAX-0016 | reason: Some(\"invalid_collection_type.capacity_not_constant\") | severity: Error | title: Invalid collection type",
            "  @entry.moth:6:12",
        ],
    );
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.starts_with("code: "))
            .count(),
        1
    );
}

const GRAPH_ENTRY: &str = r#"@builder/test/parity package_graph, packaged, graph_source

local_graph #{  -> [[I32]]:
    child ~= [1]
    return [child, child]
}

observe #{source [[I32]]  -> I32:
    owned ~= copy source
    child ~= ~owned.remove(0) catch {
        return -1
    }
    ~child.push(2)
    sibling = owned.get(0) catch {
        return -2
    }
    original = source.get(0) catch {
        return -3
    }
    return sibling.length() * 10 + original.length()
}

runtime_length {items [[I32]]  -> I32:
    return items.length()
}

local_count #= observe(local_graph())
called_count #= observe(package_graph(true))
imported_count #= observe(packaged)
method_count #= observe(graph_source.graph())
distinct_count #= observe(package_graph(false))
[:[local_count]/[called_count]/[imported_count]/[distinct_count]/[method_count]]

local_value = local_graph()
called_value = package_graph(true)
imported_value = packaged
$runtime
[:[runtime_length(local_value)]/[runtime_length(called_value)]/[runtime_length(imported_value)]]
"#;

const GRAPH_PACKAGE: &str = r#"private_graph #{shared Bool  -> [[I32]]:
    if shared {
        child ~= [1]
        return [child, child]
    }
    return [[1], [1]]
}

$export
package_graph #{shared Bool  -> [[I32]]:
    return private_graph(shared)
}

$export
GraphSource = (shared Bool)

graph #{this GraphSource  -> [[I32]]:
    return private_graph(this.shared)
}

$export
graph_source #= GraphSource(true)

$export
packaged #= private_graph(true)

$export
GraphSource.graph
"#;

#[test]
fn local_and_package_const_graphs_keep_shared_allocations_without_const_runtime_links() {
    let project = write_project_fixture(&[("@config.moth", CONFIG), ("@entry.moth", GRAPH_ENTRY)]);
    let package = write_project_fixture(&[("@package.moth", GRAPH_PACKAGE)]);
    let packages = [("builder/test/parity".to_owned(), package.path().to_owned())];
    assert_build_handoff_parity(project.path(), &packages, |compilation, _, strings| {
        let entries = compilation.entries();
        let [entry] = entries.as_slice() else {
            panic!("expected one entry");
        };
        let module = entry.module;
        let metadata = module
            .metadata
            .entry
            .as_ref()
            .expect("owned entry metadata");
        let [counts] = metadata.const_top_level_fragments.as_slice() else {
            panic!("expected one const observer fragment");
        };
        // The tens digit records the copied sibling's length; the units digit the original's.
        assert_eq!(
            counts.value.require_text().expect("textual fragment"),
            &OwnedFoldedString::Text("21/21/21/11/21".to_owned())
        );

        assert_ordinary_local_target(entry, strings, "runtime_length", 3);
        assert!(
            entry.linked_modules.is_empty(),
            "the package has no runtime edge"
        );
        let hir = &module.executable.hir;

        let package = compilation
            .facade_artefacts()
            .find_map(|(owner, artefact)| {
                (owner == Some("builder/test/parity")).then_some(artefact)
            })
            .expect("the registered package publishes its own interface");
        let interface = package
            .support_interface
            .as_ref()
            .expect("package support interface");
        assert!(interface.concrete_call_summaries.is_empty());
        assert!(package.module.executable.hir.functions.is_empty());
        assert!(
            package
                .module
                .link_facts
                .functions
                .direct_call_targets()
                .next()
                .is_none(),
            "a compile-time package must not publish runtime call edges"
        );
        assert!(
            package
                .module
                .link_facts
                .functions
                .direct_external_calls()
                .next()
                .is_none()
        );

        let statements = || hir.blocks.iter().flat_map(|block| &block.statements);
        let initializer = |id| {
            let mut writes = statements().filter_map(|statement| match statement.kind {
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(local),
                    value,
                } if local == id => Some(hir.expressions.expression(value)),
                _ => None,
            });
            let value = writes.next().expect("each binding has an initializer");
            assert!(
                writes.next().is_none(),
                "each shared child must be initialized only once"
            );
            value
        };
        let mut children = Vec::new();
        for name in ["local_value", "called_value", "imported_value"] {
            let local = hir
                .blocks
                .iter()
                .flat_map(|block| &block.locals)
                .find(|local| {
                    name_at_path(module, strings, hir.side_table.local_name_path(local.id))
                        == Some(name)
                })
                .expect("the consuming runtime binding must survive");
            let HirExpressionKind::Collection(rows) = initializer(local.id).kind else {
                panic!("{name} must initialize the outer collection");
            };
            let [left, right] = hir.expressions.values(rows) else {
                panic!("{name} must retain its two children");
            };
            let left = hir.expressions.expression(*left);
            let right = hir.expressions.expression(*right);
            let (HirExpressionKind::Load(first), HirExpressionKind::Load(second)) =
                (&left.kind, &right.kind)
            else {
                panic!("{name} must load both positions from the frozen graph");
            };
            assert_eq!(first, second, "{name} must share the child allocation");
            assert!(first.projections.is_empty());
            let child_value = initializer(first.root);
            assert_eq!(left.ty, child_value.ty);
            assert_eq!(right.ty, child_value.ty);
            let HirExpressionKind::Collection(elements) = child_value.kind else {
                panic!("{name} must initialize its shared local with a collection");
            };
            assert_eq!(hir.expressions.values(elements).len(), 1);
            assert!(
                !children.contains(&first.root),
                "independent evaluations must not share a local"
            );
            children.push(first.root);
        }
    });
}

const STRUCTURAL_ENTRY: &str = r#"@project name

$config
label #String = "logo"

relay #{value String  -> String:
    return value
}

Caption = (text String)

render #{this Caption  -> String:
    return relay(this.text)
}

caption {  -> String:
    return Caption([:[name]/[label]/[@assets/logo.svg]/[@/]]).render()
}

[:[Caption([:[@assets/logo.svg][@/]]).render()]]
$runtime
[:[caption()]]
"#;

#[test]
fn const_byte_encoding_preserves_config_provenance_on_returned_buffer() {
    for write in [
        "~data.push_le(byte_input)",
        "result = if true {
            ~data.push_be(byte_input)
            then 1
        else:
            then 0
        }",
    ] {
        assert_byte_config_provenance(&format!(
            r#"$config
byte_input #U16 = 513

encode #{{ -> [Byte]:
    data ~[Byte] = []
    {write}
    return data
}}

report {{ -> [Byte]:
    return encode()
}}

$runtime
[:[report().length()]]
"#
        ));
    }
}

#[test]
fn const_byte_encoding_preserves_caught_replacement_dependencies_across_then() {
    for offset in [0, 1] {
        assert_byte_config_provenance(&format!(
            r#"$config
byte_input #I32 = {offset}

encode #{{ -> [Byte]:
    data ~[Byte] = [7, 9]
    word U16 = 513
    result = if true {{
        ~data.set_le(byte_input, word) catch {{}}
        then 1
    else:
        then 0
    }}
    return data
}}

report {{ -> [Byte]:
    return encode()
}}

$runtime
[:[report().length()]]
"#
        ));
    }
}

#[test]
fn const_byte_encoding_preserves_config_provenance_on_both_catch_paths() {
    for operation in [
        "~data.set_le(byte_input, word)",
        "value U16 = data.get_le(byte_input)",
    ] {
        for offset in [0, 1] {
            let source = format!(
                r#"$config
byte_input #I32 = {offset}

classify #{{ -> I32:
    data ~[Byte] = [7, 9]
    word U16 = 513
    {operation} catch {{ return 1 }}
    return 0
}}

report {{ -> I32:
    return classify()
}}

$runtime
[:[report()]]
"#
            );
            assert_byte_config_provenance(&source);
        }
    }
}

fn assert_byte_config_provenance(source: &str) {
    let project = write_project_fixture(&[("@config.moth", CONFIG), ("@entry.moth", source)]);
    let outcome = build_semantics_with_assertion(
        project.path(),
        &[],
        Vec::new(),
        |compilation, _, strings| {
            let entries = compilation.entries();
            let [entry] = entries.as_slice() else {
                panic!("expected one entry");
            };
            let report = assert_ordinary_local_target(entry, strings, "report", 1);
            let dependency = SyntheticInterfaceProvenance::from_members(vec![
                SyntheticInterfaceMemberIdentity::new(
                    SyntheticInterfaceClass::ProjectContext,
                    "source-config",
                    "byte_input",
                ),
            ]);
            assert_eq!(
                entry.module.executable.hir.function_provenance[&report],
                dependency
            );
        },
    );
    if let SemanticOutcome::Diagnosed(reports) = outcome {
        panic!("const byte provenance fixture should compile:\n{reports}")
    }
}

#[test]
fn const_calls_preserve_structural_resources_and_project_config_provenance() {
    let project = write_project_fixture(&[
        ("@config.moth", CONFIG),
        ("@entry.moth", STRUCTURAL_ENTRY),
        (
            "assets/logo.svg",
            "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
        ),
    ]);
    assert_build_handoff_parity(project.path(), &[], |compilation, config, strings| {
        let entries = compilation.entries();
        let [entry] = entries.as_slice() else {
            panic!("expected one entry");
        };
        let module = entry.module;
        let metadata = module
            .metadata
            .entry
            .as_ref()
            .expect("owned entry metadata");
        let [fragment] = metadata.const_top_level_fragments.as_slice() else {
            panic!("expected one structural const fragment");
        };
        let OwnedFoldedString::Pieces(pieces) =
            fragment.value.require_text().expect("textual fragment")
        else {
            panic!("the const fragment must keep the URLs structural");
        };
        let [
            OwnedFoldedStringPiece::Resource(origin, 0),
            OwnedFoldedStringPiece::SiteRoot(0),
        ] = pieces.as_slice()
        else {
            panic!("expected the original resource followed by the site root: {pieces:?}");
        };
        assert_eq!(origin.logical_path().as_str(), "assets/logo.svg");
        let StableResourceOwnerId::Module(owner) = origin.owner() else {
            panic!("the resource must belong to the project module");
        };
        assert_eq!(config.project_name, "profile_parity");
        assert!(config.setting_span("project_name").is_some());
        assert_eq!(
            owner.package(),
            &StablePackageIdentity::project_local(&config.project_name)
        );
        assert_eq!(entry.resource_union.origins(), std::slice::from_ref(origin));
        assert!(
            compilation
                .resource_inputs
                .source_for_origin(origin)
                .is_some()
        );

        let executable = &module.executable;
        let hir = &executable.hir;
        let caption = assert_ordinary_local_target(entry, strings, "caption", 1);
        let reachability = entry.reachability;
        let [resource_use] = reachability.reachable_resource_uses.as_slice() else {
            panic!("expected one reachable runtime resource use");
        };
        let [site_root_use] = reachability.reachable_site_root_uses.as_slice() else {
            panic!("expected one reachable runtime site-root use");
        };
        assert_eq!(resource_use.owner, caption);
        assert_eq!(site_root_use.owner, caption);
        assert!(resource_use.span.is_some());
        assert!(site_root_use.span.is_some());
        let resource = executable
            .resource_table
            .try_origin(resource_use.resource_id)
            .expect("the resource handle must resolve through its executable owner");
        assert_eq!(&resource.origin, origin);
        assert!(resource.first_authored_span.is_some());

        let expected = SyntheticInterfaceProvenance::from_members(vec![
            SyntheticInterfaceMemberIdentity::new(
                SyntheticInterfaceClass::ProjectContext,
                "project",
                "name",
            ),
            SyntheticInterfaceMemberIdentity::new(
                SyntheticInterfaceClass::ProjectContext,
                "source-config",
                "label",
            ),
        ]);
        assert_eq!(hir.function_provenance[&caption], expected);
        assert_eq!(reachability.reachable_function_provenance(), &expected);
    });
}
