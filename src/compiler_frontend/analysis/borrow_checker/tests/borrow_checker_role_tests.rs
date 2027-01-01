//! Regression tests for mandatory entry-role validation and publication of accepted facts.

use super::{BindingTarget, BorrowCheckReport, BorrowChecker, EntrySeed, Role};
use crate::build_system::create_project_modules::compile_project_frontend;
use crate::builder_surface::BuilderSurface;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::FieldKey;
use crate::compiler_frontend::analysis::borrow_checker::types::{
    BorrowAnalysis, BorrowDropSite, BorrowDropSiteKind, LocalMode, OptionalTransferStatus,
    RuledOutOutcomes, SiteValueFacts, StatementBorrowFact, TerminatorBorrowFact, ValueBorrowFact,
};
use crate::compiler_frontend::compiler_errors::CompilationOutcome;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::SharedMutableConflictView;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::ids::{BlockId, HirNodeId, HirValueId, LocalId};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::borrow_fixture_support::{
    assert_borrow_error_view, run_prepared_borrow_checker,
};
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;
use crate::projects::settings::Config;
use std::fs;

fn checker(fixture: &PreparedHirFixture) -> BorrowChecker<'_> {
    BorrowChecker::new(
        &fixture.hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
    )
    .with_type_projection(&fixture.type_projection())
}

#[test]
fn both_alias_presentations_reject_a_read_that_the_slot_accepts() {
    let fixture = PreparedHirFixture::new(include_str!(
        "../../../../../tests/cases/borrow_projected_alias_entry_retarget_rejected/input/@entry.moth"
    ));
    let mut checker = checker(&fixture);
    let indices = checker.build_public_call_summaries().unwrap();
    let function = fixture
        .hir
        .functions
        .iter()
        .find(|function| checker.diagnostics.function_name(function.id) == "f")
        .expect("the fixture declares f");
    assert_eq!(indices[&function.id].validation_parameters(), [0]);
    let reachable = checker.collect_reachable_blocks(function).unwrap();
    let mut layout = checker.build_function_layout(function, &reachable).unwrap();
    layout.append_entry_anchors(function.params.iter().copied());
    let validate = |seeds: &[_]| {
        checker.analyze_presentation(
            function,
            &reachable,
            &layout,
            EntrySeed {
                aliases: seeds,
                ..EntrySeed::BASELINE
            },
            &mut BorrowCheckReport::default(),
        )
    };
    validate(&[]).expect("the slot entry derives its access through the live alias");
    for role in [Role::WholeAlias, Role::ProjectedAlias] {
        let error = validate(&[(0, 0, role)])
            .expect_err("an alias entry writes through and must reject the later read");
        assert_borrow_error_view::<SharedMutableConflictView>(error);
    }
}

#[test]
fn inspecting_an_optional_call_result_does_not_read_its_retained_payload() {
    for source in [
        r#"Link = (items [I32])
id {holder ~Link  -> Link?:
    return holder
}
pick {holder ~Link  -> Link?:
    if id(~holder) is none {
        return holder
    }
    return none
}
"#,
        include_str!(
            "../../../../../tests/cases/runtime_call_recursive_option_holder_write/input/@entry.moth"
        ),
    ] {
        let fixture = PreparedHirFixture::new(source);
        let mut checker = checker(&fixture);
        checker.build_public_call_summaries().unwrap();
        for function in &fixture.hir.functions {
            let reachable = checker.collect_reachable_blocks(function).unwrap();
            let mut layout = checker.build_function_layout(function, &reachable).unwrap();
            let Some((parameter, &holder)) = function
                .params
                .iter()
                .enumerate()
                .find(|&(_, &local)| layout.local_mutable[layout.index_of(local).unwrap()])
            else {
                continue;
            };
            layout.append_entry_anchors([holder]);
            for entry in [
                None,
                Some((0, parameter, Role::WholeAlias)),
                Some((0, parameter, Role::ProjectedAlias)),
            ] {
                checker
                    .analyze_presentation(
                        function,
                        &reachable,
                        &layout,
                        EntrySeed {
                            aliases: entry.as_slice(),
                            ..EntrySeed::BASELINE
                        },
                        &mut BorrowCheckReport::default(),
                    )
                    .unwrap_or_else(|error| {
                        panic!(
                            "{} failed at {entry:?}: {error:?}",
                            checker.diagnostics.function_name(function.id)
                        )
                    });
            }
        }
    }
}

#[test]
fn only_option_matches_reading_the_payload_conflict_with_an_alias_entry() {
    for (source, reads_payload) in [
        (
            include_str!(
                "../../../../../tests/cases/borrow_option_tag_match_alias_entry_accepted/input/@entry.moth"
            ),
            false,
        ),
        (
            include_str!(
                "../../../../../tests/cases/borrow_option_payload_match_alias_entry_rejected/input/@entry.moth"
            ),
            true,
        ),
    ] {
        let fixture = PreparedHirFixture::new(source);
        let mut checker = checker(&fixture);
        let indices = checker.build_public_call_summaries().unwrap();
        let function = fixture
            .hir
            .functions
            .iter()
            .find(|function| checker.diagnostics.function_name(function.id) == "probe")
            .expect("the fixture declares probe");
        assert_eq!(indices[&function.id].validation_parameters(), [0]);
        let reachable = checker.collect_reachable_blocks(function).unwrap();
        let mut layout = checker.build_function_layout(function, &reachable).unwrap();
        layout.append_entry_anchors(function.params.iter().copied());
        let validate = |entry: &[_]| {
            checker.analyze_presentation(
                function,
                &reachable,
                &layout,
                EntrySeed {
                    aliases: entry,
                    ..EntrySeed::BASELINE
                },
                &mut BorrowCheckReport::default(),
            )
        };
        validate(&[]).expect("the slot entry has no foreign mutable payload alias");
        for role in [Role::WholeAlias, Role::ProjectedAlias] {
            let checked = validate(&[(0, 0, role)]);
            if reads_payload {
                let error = checked
                    .expect_err("capturing the payload conflicts with the live mutable alias");
                assert_borrow_error_view::<SharedMutableConflictView>(error);
            } else {
                checked.expect("examining only the tag does not read the retained payload");
            }
        }
    }
}

#[test]
fn tag_only_option_match_still_reads_the_options_own_storage() {
    let fixture = PreparedHirFixture::new(
        r#"opt ~I32? = 1
writer ~= opt
if opt {
    case none: io.line("absent")
    else: io.line("present")
}
~writer = none
"#,
    );
    let error = run_prepared_borrow_checker(&fixture)
        .expect_err("the live alias to the option storage itself blocks the tag read");
    assert_borrow_error_view::<SharedMutableConflictView>(error);
}

#[test]
fn factored_roles_match_small_exhaustive_oracle() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let bodies = [
        ("disjoint writes", "~a = left\n    ~b = right", true),
        ("entry retarget chain", "~a = left\n    ~b = a", true),
        (
            "live alias after retarget",
            "~a = source\n    ~b = a\n    io.line([:[b.length()]])\n    io.line([:[source.length()]])",
            false,
        ),
        (
            "forwarded disjoint writes",
            "put(~a, ~left)\n    put(~b, ~right)",
            true,
        ),
        ("forwarded chain", "put(~a, ~left)\n    put(~b, ~a)", true),
        (
            "forwarded live alias",
            "put(~a, ~source)\n    put(~b, ~a)\n    io.line([:[b.length()]])\n    io.line([:[source.length()]])",
            false,
        ),
    ];
    for (name, body, expected) in bodies {
        let fixture = PreparedHirFixture::new(&format!(
            "put {{dest ~[I32], value ~[I32] :\n    ~dest = value\n}}\n\
             target {{a ~[I32], b ~[I32] :\n    left ~= [1]\n    right ~= [2]\n    root ~= [3]\n    source ~= root\n    {body}\n}}\n"
        ));
        let checker = checker(&fixture);
        let function = fixture
            .hir
            .functions
            .iter()
            .find(|function| checker.diagnostics.function_name(function.id) == "target")
            .expect("target function");
        assert_factored_roles_match_oracle(checker, function, expected, name);
    }

    // A contextual result instantiates the template without adding a marker formal.
    let directory = tempfile::tempdir().expect("generated oracle fixture directory");
    let entry = directory.path().join("@entry.moth");
    fs::write(
        &entry,
        r#"put {dest ~[I32], value ~[I32] :
    ~dest = value
}
T = {}
target {a ~[I32], b ~[I32]  -> [T]:
    left ~= [1]
    right ~= [2]
    put(~a, ~left)
    put(~b, ~right)
    return []
}
a ~= [3]
b ~= [4]
result [I32] = target(~a, ~b)
io.line([:[result.length()]])
"#,
    )
    .expect("write generated oracle fixture");
    let mut owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let outcome = compile_project_frontend(
        &mut Config::new(entry),
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut BuilderSurface::with_mandatory_core(),
        &mut owner,
    )
    .expect("compile generated oracle fixture");
    let frontend = match outcome {
        CompilationOutcome::Success { value, .. } => value,
        CompilationOutcome::Diagnosed(reports) => panic!("generated oracle fixture: {reports:?}"),
    };
    let (module, function_id) = frontend
        .successful_module_views()
        .find_map(|module| {
            module
                .executable
                .hir
                .function_ids_by_generated
                .iter()
                .find(|(identity, _)| identity.declaration().defining_name() == "target")
                .map(|(_, &id)| (module, id))
        })
        .expect("materialised target function");
    let executable = &module.executable;
    let function = executable
        .hir
        .functions
        .iter()
        .find(|function| function.id == function_id)
        .expect("generated target HIR");
    let table = &executable.path_table;
    let mut paths = PathInternerFork::empty();
    for index in 1..table.len() {
        let path = PathId::try_from_index(index).unwrap();
        assert_eq!(
            paths.try_intern_child(table.parent(path).unwrap(), table.component(path).unwrap()),
            Some(path)
        );
    }
    let checker = BorrowChecker::new(
        &executable.hir,
        &executable.type_environment,
        &module.link_facts.external_package_registry,
        &paths,
        owner.string_table(),
    );
    assert_factored_roles_match_oracle(
        checker,
        function,
        true,
        "generated forwarded disjoint writes",
    );
}

fn assert_factored_roles_match_oracle(
    mut checker: BorrowChecker<'_>,
    function: &HirFunction,
    expected: bool,
    name: &str,
) {
    let roles = [Role::Slot, Role::WholeAlias, Role::ProjectedAlias];
    let indices = checker
        .build_public_call_summaries()
        .expect("settled contracts");
    let index = &indices[&function.id];
    assert_eq!(function.params.len(), 2, "{name}");
    assert_eq!(index.validation_parameters(), [0, 1], "{name}");
    checker.entry_alias_routes = expected.then(Default::default);
    let factored =
        checker.validate_function(function, || Some(index), &mut BorrowCheckReport::default());
    if let Some(routes) = checker.entry_alias_routes.take() {
        // Inspect the binding actually installed by production, not the role it requested.
        let routes = routes.into_inner();
        // The chain observes the result of one retarget through the other
        // formal, so its two ABI choices are joint. Disjoint writes stay additive.
        let joint = matches!(name, "entry retarget chain" | "forwarded chain");
        let presentations = if joint { 3 } else { 1 };
        assert_eq!(routes.len(), 4 * presentations, "{name}: {routes:?}");
        for &parameter in &function.params {
            let mut whole = 0;
            let mut projected = 0;
            for &(_, target) in routes.iter().filter(|&&(local, _)| local == parameter) {
                match target {
                    BindingTarget::Link(_) => whole += 1,
                    BindingTarget::Projected(_, FieldKey::Field(0)) => projected += 1,
                    _ => panic!("{name}: unexpected entry binding for {parameter:?}: {target:?}"),
                }
            }
            assert_eq!(
                (whole, projected),
                (presentations, presentations),
                "{name}: physical entry bindings for {parameter:?}"
            );
        }
    }
    let reachable = checker
        .collect_reachable_blocks(function)
        .expect("reachable blocks");
    let mut layout = checker
        .build_function_layout(function, &reachable)
        .expect("function layout");
    layout.append_entry_anchors(function.params.iter().copied());
    let mut exhaustive_accepts = true;
    for left in roles {
        for right in roles {
            let seeds = [(0, 0, left), (1, 1, right)]
                .into_iter()
                .filter(|&(_, _, role)| role != Role::Slot)
                .collect::<Vec<_>>();
            let verdict = checker.analyze_presentation(
                function,
                &reachable,
                &layout,
                EntrySeed {
                    aliases: &seeds,
                    ..EntrySeed::BASELINE
                },
                &mut BorrowCheckReport::default(),
            );
            if left == Role::Slot && right == Role::Slot {
                assert!(
                    verdict.is_ok(),
                    "{name}: slot baseline unexpectedly rejected: {verdict:?}"
                );
            }
            if let Err(error) = verdict {
                error
                    .into_draft_or_infrastructure()
                    .expect("oracle must never fail internally");
                exhaustive_accepts = false;
            }
        }
    }
    assert_eq!(factored.is_ok(), exhaustive_accepts, "{name}: {factored:?}");
    assert_eq!(factored.is_ok(), expected, "{name}: {factored:?}");
}

#[test]
fn two_disjoint_retargets_use_four_extra_runs_without_publishing_anchors() {
    let fixture = PreparedHirFixture::new(
        "target {a ~[I32], b ~[I32] :\n    left ~= [1]\n    right ~= [2]\n    ~a = left\n    ~b = right\n}\n",
    );
    let mut checker = checker(&fixture);
    let indices = checker.build_public_call_summaries().unwrap();
    let (function, index) = fixture
        .hir
        .functions
        .iter()
        .find_map(|function| {
            let index = &indices[&function.id];
            (!function.params.is_empty()).then_some((function, index))
        })
        .expect("target function");
    let reachable = checker.collect_reachable_blocks(function).unwrap();
    let mut layout = checker.build_function_layout(function, &reachable).unwrap();
    let authored_count = layout.local_count();
    let formal_indices: Vec<_> = function
        .params
        .iter()
        .map(|&param| layout.index_of(param))
        .collect();
    layout.append_entry_anchors(function.params.iter().copied());
    assert_eq!(layout.local_count(), authored_count + 2);
    assert_eq!(layout.authored_locals().len(), authored_count);
    for (&param, authored_index) in function.params.iter().zip(formal_indices) {
        assert_eq!(layout.index_of(param), authored_index);
    }
    let baseline = checker
        .analyze_presentation(
            function,
            &reachable,
            &layout,
            EntrySeed::BASELINE,
            &mut BorrowCheckReport::default(),
        )
        .unwrap()
        .expect("canonical entry");
    let mut report = BorrowCheckReport::default();
    let checked = checker
        .validate_function(function, || Some(index), &mut report)
        .unwrap();
    assert_eq!(checked.reachable_blocks, baseline.reachable_blocks);
    assert_eq!(
        checked.worklist_iterations,
        baseline.worklist_iterations * 5
    );
    assert_eq!(report.analysis.function_summaries.len(), 1);
    let entry = &report.analysis.block_entry_states[&function.entry];
    assert_eq!(entry.locals.len(), authored_count);
    for param in &function.params {
        assert!(
            entry
                .locals
                .iter()
                .any(|row| row.local == *param && row.mode == LocalMode::SLOT)
        );
        assert!(
            !report
                .analysis
                .advisory_drop_sites
                .values()
                .flatten()
                .any(|site| site.locals.contains(param))
        );
    }
}

#[test]
fn alternative_without_transfer_proof_declines_transfer() {
    use OptionalTransferStatus::{Borrow, NotAttempted, Transfer};

    let [before, value, after] = [HirValueId(6), HirValueId(7), HirValueId(8)];
    let (common, alternative_only) = (HirNodeId(2), HirNodeId(3));
    let (block, alternative_block) = (BlockId(4), BlockId(5));
    let site = |rows: &[(HirValueId, OptionalTransferStatus)]| {
        SiteValueFacts::from_unsorted(
            rows.iter()
                .map(|&(value, optional_transfer)| {
                    let fact = ValueBorrowFact {
                        optional_transfer,
                        ..ValueBorrowFact::default()
                    };
                    (value, fact)
                })
                .collect(),
        )
    };
    let statement = |values| StatementBorrowFact {
        values,
        ..StatementBorrowFact::default()
    };
    let terminator = |values| TerminatorBorrowFact {
        values,
        ..TerminatorBorrowFact::default()
    };

    for (alternative, expected) in [
        (vec![(value, Transfer)], vec![(value, Transfer)]),
        (vec![(value, NotAttempted)], vec![(value, Borrow)]),
        (vec![], vec![(value, Borrow)]),
        (
            vec![(after, Transfer), (before, NotAttempted)],
            vec![(before, NotAttempted), (value, Borrow), (after, Borrow)],
        ),
    ] {
        let mut base = BorrowAnalysis::default();
        base.statement_facts
            .insert(common, statement(site(&[(value, Transfer)])));
        base.terminator_facts
            .insert(block, terminator(site(&[(value, Transfer)])));
        let mut alt = BorrowAnalysis::default();
        alt.statement_facts
            .insert(common, statement(site(&alternative)));
        alt.statement_facts
            .insert(alternative_only, statement(site(&[(value, Transfer)])));
        alt.terminator_facts
            .insert(block, terminator(site(&alternative)));
        alt.terminator_facts
            .insert(alternative_block, terminator(site(&[(value, Transfer)])));

        BorrowChecker::merge_entry_facts(&mut base, alt);
        let expected = site(&expected);
        assert_eq!(base.statement_facts[&common].values, expected);
        assert_eq!(base.terminator_facts[&block].values, expected);
        // A site that only one alternative executes keeps its facts.
        let kept = site(&[(value, Transfer)]);
        assert_eq!(base.statement_facts[&alternative_only].values, kept);
        assert_eq!(base.terminator_facts[&alternative_block].values, kept);
    }
}

#[test]
fn alternatives_union_fact_keys_and_written_roots() {
    let common = HirNodeId(2);
    let extra = HirNodeId(3);
    let block = BlockId(4);
    let mut base = BorrowAnalysis::default();
    base.statement_facts.insert(
        common,
        StatementBorrowFact {
            written_roots: vec![LocalId(2)],
            ..StatementBorrowFact::default()
        },
    );
    let mut alt = BorrowAnalysis::default();
    alt.statement_facts.insert(
        common,
        StatementBorrowFact {
            written_roots: vec![LocalId(1), LocalId(2)],
            ..StatementBorrowFact::default()
        },
    );
    alt.statement_facts
        .insert(extra, StatementBorrowFact::default());
    alt.terminator_facts
        .insert(block, TerminatorBorrowFact::default());
    BorrowChecker::merge_entry_facts(&mut base, alt);
    assert_eq!(
        base.statement_facts[&common].written_roots,
        [LocalId(1), LocalId(2)]
    );
    assert!(base.statement_facts.contains_key(&extra));
    assert!(base.terminator_facts.contains_key(&block));
}

#[test]
fn an_outcome_is_ruled_out_only_when_every_alternative_rules_it_out() {
    let (site, block) = (HirNodeId(2), BlockId(4));
    let analysis = |ruled_out| {
        let mut analysis = BorrowAnalysis::default();
        analysis.statement_facts.insert(
            site,
            StatementBorrowFact {
                ruled_out,
                ..StatementBorrowFact::default()
            },
        );
        analysis.terminator_facts.insert(
            block,
            TerminatorBorrowFact {
                ruled_out,
                ..TerminatorBorrowFact::default()
            },
        );
        analysis
    };
    let outcomes = |success, error| RuledOutOutcomes { success, error };
    for (first, second, merged) in [
        ((true, true), (true, true), (true, true)),
        ((true, true), (false, true), (false, true)),
        ((true, false), (false, true), (false, false)),
    ] {
        let mut base = analysis(outcomes(first.0, first.1));
        BorrowChecker::merge_entry_facts(&mut base, analysis(outcomes(second.0, second.1)));
        let merged = outcomes(merged.0, merged.1);
        assert_eq!(base.statement_facts[&site].ruled_out, merged);
        assert_eq!(base.terminator_facts[&block].ruled_out, merged);
    }
}

#[test]
fn only_presentations_executing_the_terminator_vote_on_advisory_drops() {
    let shared = BlockId(1);
    let baseline_only = BlockId(2);
    let alternative_only = BlockId(3);
    let site = |locals| {
        vec![BorrowDropSite {
            kind: BorrowDropSiteKind::BlockExit,
            locals,
        }]
    };
    let mut base = BorrowAnalysis::default();
    base.advisory_drop_sites
        .insert(shared, site(vec![LocalId(1), LocalId(2)]));
    base.advisory_drop_sites
        .insert(baseline_only, site(vec![LocalId(1)]));
    for block in [shared, baseline_only] {
        base.terminator_facts
            .insert(block, TerminatorBorrowFact::default());
    }
    let mut first = BorrowAnalysis::default();
    first
        .advisory_drop_sites
        .insert(shared, site(vec![LocalId(1)]));
    first
        .advisory_drop_sites
        .insert(alternative_only, site(vec![LocalId(3)]));
    for block in [shared, alternative_only] {
        first
            .terminator_facts
            .insert(block, TerminatorBorrowFact::default());
    }
    BorrowChecker::merge_entry_facts(&mut base, first);
    assert_eq!(base.advisory_drop_sites[&shared][0].locals, [LocalId(1)]);
    assert_eq!(
        base.advisory_drop_sites[&baseline_only][0].locals,
        [LocalId(1)]
    );
    assert_eq!(
        base.advisory_drop_sites[&alternative_only][0].locals,
        [LocalId(3)]
    );
    let mut without_candidate = BorrowAnalysis::default();
    without_candidate
        .terminator_facts
        .insert(alternative_only, TerminatorBorrowFact::default());
    BorrowChecker::merge_entry_facts(&mut base, without_candidate);
    assert!(!base.advisory_drop_sites.contains_key(&alternative_only));
}
