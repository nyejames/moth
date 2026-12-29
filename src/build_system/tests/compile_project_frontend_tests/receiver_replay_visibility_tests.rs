//! Generated bodies may replay private access without granting it to a later caller.

use super::*;

const TRAIT_PROVIDER: &str = r#"$export
PICKER = {
    must NOT_FAIL,
    pick {This, left Bool, right Bool -> String},
}

$export
pick_label {
    must NOT_FAIL,
    card PICKER -> String
:
    return card.pick(right = false, left = true)
}
"#;

const CARD_PROVIDER: &str = r#"$export
@logic pick_label

State = (:
    Ready = (_primary String, _fallback String),
    Empty,
)

$export
Card = (_state State)

$export
make_card #{
    primary String, fallback String -> Card
:
    return Card(State::Ready(primary, fallback))
}

$export
clear_card {
    card ~Card
:
    ~card._state = State::Empty
}

private_view {
    this State, prefer_primary Bool, allow_fallback Bool -> String
:
    if this is Ready |_primary as primary, _fallback as fallback| {
        if prefer_primary {
            return primary
        }
        if allow_fallback {
            return fallback
        }
    }
    return "empty"
}

seed_text #{
    this State -> String
:
    if this is Ready |_primary as primary| {
        return primary
    }
    return "empty"
}

sealed #{
    this Card -> String
:
    return this._state.seed_text()
}

frozen #= make_card("const seed", "wrong const branch")

Marker = {}

$export
read_generated {
    must NOT_FAIL,
    card Card, marker Marker -> String, String
:
    local = card._state
    view = local.private_view(true, false)
    seed #= frozen.sealed()
    return view, seed
}
"#;

const OWNER_DEMAND: &str = r#"
$export
read_owner {
    must NOT_FAIL,
    card Card -> String
:
    return pick_label(card)
}
"#;

const RELAY_DEMAND: &str = r#"$export
@owner Card, make_card, pick_label, read_owner, read_generated, clear_card

$export
read_relay {
    must NOT_FAIL,
    card Card -> String, String
:
    return read_generated(card, true)
}
"#;

enum ReplayOrder {
    BeforeAnyInstance,
    AfterProviderInstances,
}

enum EvidenceMethod {
    Private,
    Selected,
    Trapping,
}

fn replay_project(entry: &str, order: ReplayOrder, evidence: EvidenceMethod) -> tempfile::TempDir {
    let (assertion, selection) = match evidence {
        EvidenceMethod::Private => ("", ""),
        EvidenceMethod::Selected => ("", "\n$export\nCard.pick\n"),
        EvidenceMethod::Trapping => ("    assert(allow_fallback)\n", ""),
    };
    let pick_method = format!(
        r#"
pick {{
    this Card, prefer_primary Bool, allow_fallback Bool -> String
:
{assertion}    return this._state.private_view(prefer_primary, allow_fallback)
}}
"#
    );
    // A dependency edge, not entry-statement order, makes these two concrete demands settle first.
    let (owner_demand, relay) = match order {
        ReplayOrder::BeforeAnyInstance => (
            "",
            "$export\n@owner make_card, pick_label, read_generated\n",
        ),
        ReplayOrder::AfterProviderInstances => (OWNER_DEMAND, RELAY_DEMAND),
    };
    let owner = format!("{CARD_PROVIDER}{pick_method}{selection}{owner_demand}");
    write_project_fixture(&[
        ("@entry.moth", entry),
        ("relay/@mod.moth", relay),
        ("relay/owner/@mod.moth", &owner),
        ("relay/owner/logic/@mod.moth", TRAIT_PROVIDER),
    ])
}

fn compile_replay_project(project: &Path) -> CompilationResult<ProjectFrontendCompilation> {
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    compile_project_frontend(
        &mut Config::new(project.to_owned()),
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut BuilderSurface::with_mandatory_core(),
        &mut warning_owner,
    )
}

#[test]
fn replay_preserves_requirement_labels_guarantees_and_private_const_access_at_runtime() {
    let project = replay_project(
        r#"@relay make_card, read_owner, read_relay

card = make_card("front", "back")
from_evidence = read_owner(card)
view, seed = read_relay(card)
independent ~= copy view
~independent.push('!')
$runtime
[:[from_evidence]|[view]|[seed]|[independent]]
"#,
        ReplayOrder::AfterProviderInstances,
        EvidenceMethod::Private,
    );
    let compiled = successful_compilation_value(compile_replay_project(project.path()));
    let mut names = compiled
        .project
        .generated
        .sidecars()
        .map(|sidecar| sidecar.identity.declaration().defining_name())
        .collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(names, ["pick_label", "read_generated"]);
    assert_html_output(project.path(), "front|front|const seed|front!");
    assert_html_output(
        &project.path().join("@entry.moth"),
        "front|front|const seed|front!",
    );
}

#[test]
fn replay_preserves_the_checked_link_domain_of_a_flattened_child() {
    let project = write_project_fixture(&[
        (
            "@entry.moth",
            r#"@child make_link, replay_link

direct #= make_link()
replayed = replay_link(1)
$runtime
[:[direct]|[replayed]]
"#,
        ),
        (
            "child/@mod.moth",
            r#"$export
make_link #{ -> String:
    return @::feed.xml
}

Marker = {}

$export
replay_link {marker Marker -> String:
    link #= make_link()
    return link
}
"#,
        ),
    ]);
    use crate::compiler_frontend::hir::reachability::collect_reachability_from_function_link_facts;

    // Single-file builds have no HTML route planner. Compare the actual targets
    // before planning, in the shared boundary string domain.
    let mut owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let compiled = successful_compilation_value(
        super::super::compilation::compile_single_file_frontend_with_inputs(
            &Config::new(project.path().join("@entry.moth")),
            &StyleDirectiveRegistry::built_ins(),
            &mut BuilderSurface::with_mandatory_core(),
            std::ffi::OsStr::new("moth"),
            &mut owner,
            &mut None,
            &BuildConfigInputSet::new(),
            FrontendCompilationMode::Canonical,
        ),
    );
    let entry = &entry_artifact(&compiled).module;
    let start = entry.executable.hir.start_function.expect("entry start");
    let direct =
        collect_reachability_from_function_link_facts(&entry.link_facts.functions, &[start])
            .expect("entry reachability");
    let replay = direct
        .reachable_generated_functions
        .iter()
        .find(|id| id.declaration().defining_name() == "replay_link")
        .expect("the entry requests replay_link");
    let sidecar = &compiled
        .project
        .generated
        .sidecars()
        .find(|row| &row.identity == replay)
        .expect("linked generic body")
        .module;
    let replayed = collect_reachability_from_function_link_facts(
        &sidecar.link_facts.functions,
        &[sidecar.executable.hir.function_ids_by_generated[replay]],
    )
    .expect("replay reachability");
    for facts in [direct, replayed] {
        let [link] = facts.reachable_generated_links.as_slice() else {
            panic!("each call must return a checked link");
        };
        assert_eq!(owner.string_table().resolve(link.target), "/::feed.xml");
    }
}

#[test]
fn replay_accepts_selected_evidence_on_an_early_and_late_external_demand() {
    let entry = r#"@relay make_card, pick_label, read_generated

card = make_card("front", "back")
foreign = pick_label(card)
view, seed = read_generated(card, true)
$runtime
[:[foreign]|[view]|[seed]]
"#;
    for order in [
        ReplayOrder::BeforeAnyInstance,
        ReplayOrder::AfterProviderInstances,
    ] {
        let project = replay_project(entry, order, EvidenceMethod::Selected);
        assert_html_output(project.path(), "front|front|const seed");
    }
}

#[test]
fn replay_does_not_satisfy_an_early_or_late_external_evidence_demand() {
    let entry = r#"@relay make_card, pick_label

card = make_card("front", "back")
foreign = pick_label(card)
$runtime
[:[foreign]]
"#;
    for order in [
        ReplayOrder::BeforeAnyInstance,
        ReplayOrder::AfterProviderInstances,
    ] {
        let project = replay_project(entry, order, EvidenceMethod::Private);
        let result = compile_replay_project(project.path());
        assert_replay_rejection(
            &result,
            "MOTH-RULE-0057",
            "invalid_generic_instantiation.missing_trait_evidence",
            "@entry.moth",
            "foreign = pick_label(card)",
        );
    }
}

#[test]
fn replay_does_not_make_a_private_method_available_for_new_dot_lookup() {
    for (binding, call, declaration) in [
        ("=", "foreign = card.pick(true, false)", "pick {"),
        ("#=", "foreign #= card.sealed()", "sealed #{"),
    ] {
        let entry = format!(
            "@relay make_card\ncard {binding} make_card(\"front\", \"back\")\n{call}\n$runtime\n[:[foreign]]\n"
        );
        let project = replay_project(
            &entry,
            ReplayOrder::AfterProviderInstances,
            EvidenceMethod::Private,
        );
        let result = compile_replay_project(project.path());
        let labels = assert_replay_rejection(
            &result,
            "MOTH-RULE-0048",
            "invalid_field_access.unselected_method",
            "@entry.moth",
            call,
        );
        assert_eq!(labels, [("relay/owner/@mod.moth".into(), declaration)]);
    }
}

#[test]
fn replay_checks_the_guarantee_of_the_selected_private_implementation() {
    let project = replay_project(
        "@relay read_owner\n\n[:reached]\n",
        ReplayOrder::AfterProviderInstances,
        EvidenceMethod::Trapping,
    );
    let result = compile_replay_project(project.path());
    let labels = assert_replay_rejection(
        &result,
        "MOTH-RULE-0091",
        "invalid_source_constraint.trap_assertion",
        "relay/owner/@mod.moth",
        "return pick_label(card)",
    );
    assert!(
        labels.contains(&("relay/owner/@mod.moth".into(), "assert(allow_fallback)")),
        "{labels:?}"
    );
    assert!(
        labels.contains(&("relay/owner/logic/@mod.moth".into(), "must NOT_FAIL,")),
        "{labels:?}"
    );
}

#[test]
fn replay_keeps_private_capture_results_readonly_through_both_generated_calls() {
    for returned_view in [
        "view ~= read_owner(card)",
        "view ~String, seed = read_relay(card)",
    ] {
        let entry = format!(
            r#"@relay make_card, read_owner, read_relay

card = make_card("front", "back")
{returned_view}
~view.push('!')
$runtime
[:[view]]
"#
        );
        let project = replay_project(
            &entry,
            ReplayOrder::AfterProviderInstances,
            EvidenceMethod::Private,
        );
        let result = compile_replay_project(project.path());
        assert_replay_rejection(
            &result,
            "MOTH-BORROW-0007",
            "invalid_mutable_access.immutable_place",
            "@entry.moth",
            "~view.push('!')",
        );
    }
}

#[test]
fn replay_preserves_the_live_borrow_of_the_private_payload() {
    for demand in ["view = read_owner(card)", "view, seed = read_relay(card)"] {
        let entry = format!(
            r#"@relay make_card, read_owner, read_relay, clear_card
card ~= make_card("front", "back")
{demand}
clear_card(~card)
$runtime
[:[view]]
"#
        );
        let project = replay_project(
            &entry,
            ReplayOrder::AfterProviderInstances,
            EvidenceMethod::Private,
        );
        let result = compile_replay_project(project.path());
        assert_replay_rejection(
            &result,
            "MOTH-BORROW-0007",
            "invalid_mutable_access.aliased_value_requires_exclusive_access",
            "@entry.moth",
            "clear_card(~card)",
        );
    }
}

fn assert_replay_rejection<'a>(
    result: &'a CompilationResult<ProjectFrontendCompilation>,
    code: &str,
    reason: &str,
    path: &str,
    line: &str,
) -> Vec<(PathBuf, &'a str)> {
    let reports = super::super::create_project_modules_tests::diagnosed_reports(result);
    let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
    let (report, diagnostic) = errors.next().expect("replay must report a source error");
    assert_eq!(diagnostic.descriptor().code, code);
    assert_eq!(diagnostic.reason_key(), Some(reason));
    let site = DiagnosticRenderContext::for_report(report)
        .site_position(diagnostic.primary_site())
        .expect("replay must preserve the authored source site");
    assert_eq!(site.path, Path::new(path));
    assert_eq!(site.line.trim(), line);
    assert!(errors.next().is_none(), "expected just one error");
    let context = DiagnosticRenderContext::for_report(report);
    diagnostic
        .durable_labels()
        .map(|label| {
            let site = context
                .site_position(label.site)
                .expect("replay evidence site");
            (site.path, site.line.trim())
        })
        .collect()
}
