#![cfg(all(feature = "benchmark_counters", feature = "timers"))]

use super::{ResultFixture, assert_snapshot_facts, guarded_generated_gate, named_function};
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, capture_counters_for_test, frontend_counter_test_values, lock_counter_test,
    reset_frontend_counters,
};
use crate::compiler_frontend::public_call_summary::FunctionReturnAliasSummary;
use crate::compiler_frontend::public_call_summary::typed::lane::{
    Lane, measure_snapshot_root_peak, with_reference_snapshot_fold,
};
use std::fmt::Write as _;

#[test]
fn snapshot_archived_family_work() {
    macro_rules! named_counters {
        ($($counter:ident),+ $(,)?) => {
            ([$(stringify!($counter)),+], [$(FrontendCounter::$counter),+])
        };
    }
    let (names, counters) = named_counters! {
        BorrowSnapshotPresentations,
        BorrowSnapshotOfferedPosts,
        BorrowSnapshotSingletons,
        BorrowSnapshotInsertions,
        BorrowEntryGuardPresentations,
        BorrowCapturePostVisits,
        BorrowMatcherGuardTests,
        BorrowMatcherProductVisits,
        BorrowProjectionAdjacencyVisits,
        BorrowSnapshotProjectedCalls,
        BorrowSnapshotScheduleUniform,
        BorrowSnapshotScheduleMatched,
        BorrowSnapshotRootSkips,
        BorrowSnapshotSubtreeSkips,
        BorrowSnapshotBlockedSkips,
        BorrowSnapshotJoinVisits,
        BorrowSnapshotArmChecks,
        BorrowSnapshotArmVisits,
        BorrowSnapshotFactQueries,
        BorrowSnapshotTrailExtensions,
        BorrowSnapshotProductMerges,
        BorrowSnapshotPostClones,
        BorrowSnapshotInternProbes,
        BorrowSnapshotInternedDecisions,
        BorrowSnapshotFinishVisits,
        BorrowSnapshotFinishReused,
        BorrowSnapshotFinishRebuilt,
        BorrowSnapshotFinishScratchRows,
        BorrowSnapshotPeakJoinRows,
    };
    let _lock = lock_counter_test();
    let _capture = capture_counters_for_test();
    for (family, is_map) in [("mixed_final_read", false), ("map_set", true)] {
        for width in [2, 4] {
            assert_snapshot_family_work(family, is_map, width, &names, &counters);
        }
    }
    assert_snapshot_family_work("map_set", true, 5, &names, &counters);
}

fn assert_snapshot_family_work(
    family: &str,
    is_map: bool,
    width: usize,
    names: &[&str],
    counters: &[FrontendCounter],
) {
    // The archived gate is an already-generated generic no-op. Use a
    // concrete donor with the same signature so the single-module HIR
    // fixture can install the equivalent generated call boundary.
    let source = archived_source(width, is_map);
    let mut fixture = ResultFixture::new(&source);
    guarded_generated_gate(&mut fixture, "gate", &[], false);
    let generated = fixture
        .0
        .hir
        .generated_call_summaries
        .values_mut()
        .next()
        .unwrap();
    let FunctionReturnAliasSummary::Known(facts) = &mut generated.return_alias else {
        unreachable!()
    };
    facts.ports.clear();
    facts.may_retain.clear();
    let (checker, indices) = fixture.indexed();
    let relay = named_function(&checker, "relay");
    let index = &indices[&relay.id];
    let extract = || index.evaluate_canonical(&checker, relay).unwrap();
    reset_frontend_counters();
    let (reference, old_peak) =
        measure_snapshot_root_peak(|| with_reference_snapshot_fold(extract));
    let n = frontend_counter_test_values(counters);
    reset_frontend_counters();
    let (actual, new_peak) = measure_snapshot_root_peak(extract);
    let k = frontend_counter_test_values(counters);
    assert_snapshot_facts(&actual, &reference);
    assert_eq!(old_peak.duplicates, 0, "{family}/{width}");
    assert_eq!(old_peak.decisions, new_peak.decisions, "{family}/{width}");
    assert!(
        new_peak.duplicates <= old_peak.decisions,
        "{family}/{width}: {old_peak:?} -> {new_peak:?}"
    );
    assert!(
        new_peak.products <= old_peak.products * 2,
        "{family}/{width}: {old_peak:?} -> {new_peak:?}"
    );
    assert!(
        new_peak.product_bytes <= old_peak.product_bytes * 2,
        "{family}/{width}: {old_peak:?} -> {new_peak:?}"
    );
    if is_map && width == 5 {
        assert!(new_peak.compactions > 0, "{new_peak:?}");
    }
    eprintln!("M3.2 {family}/{width} root peak {old_peak:?} -> {new_peak:?}");
    assert!(k[0] > 1 && k[1] > 1, "{family}/{width}: no assembly work");
    assert_eq!(
        &k[..12],
        &n[..12],
        "{family}/{width}: offered work or replay"
    );
    print_work(family, width, "relay", names, &k, &n);
    let old_visits = combined_visits(counters, &n);
    let new_visits = combined_visits(counters, &k);
    assert!(new_visits < old_visits, "{family}/{width}: combined visits");
    eprintln!("M3.2 {family}/{width} combined visits {old_visits} -> {new_visits}");
    for (outcome, lane) in [("success", &actual.success), ("error", &actual.error)] {
        print_shape(family, width, outcome, "all", lane);
        for (factor, lane) in lane.factors().iter().enumerate() {
            print_shape(family, width, outcome, &factor.to_string(), lane);
        }
    }

    // Count the published caller's replay as well as the hot extraction.
    let cold = || fixture.checker().run_cold().unwrap();
    reset_frontend_counters();
    let reference = with_reference_snapshot_fold(cold);
    let n = frontend_counter_test_values(counters);
    reset_frontend_counters();
    let actual = cold();
    let k = frontend_counter_test_values(counters);
    assert_eq!(&k[..12], &n[..12], "{family}/{width}: cold caller work");
    assert_eq!(
        actual.analysis.public_call_summaries,
        reference.analysis.public_call_summaries
    );
    assert_eq!(
        actual.analysis.statement_facts,
        reference.analysis.statement_facts
    );
    assert_eq!(
        actual.analysis.terminator_facts,
        reference.analysis.terminator_facts
    );
    assert_eq!(actual.analysis.value_facts, reference.analysis.value_facts);
    print_work(family, width, "cold", names, &k, &n);
}

fn combined_visits(counters: &[FrontendCounter], values: &[usize]) -> usize {
    counters
        .iter()
        .zip(values)
        .filter_map(|(counter, count)| {
            matches!(
                counter,
                FrontendCounter::BorrowSnapshotJoinVisits
                    | FrontendCounter::BorrowSnapshotArmVisits
                    | FrontendCounter::BorrowSnapshotFinishVisits
            )
            .then_some(*count)
        })
        .sum()
}

fn print_work(family: &str, width: usize, phase: &str, names: &[&str], k: &[usize], n: &[usize]) {
    for ((counter, k), n) in names.iter().zip(k).zip(n) {
        eprintln!(
            "M3.2 {family}/{width} {phase} {counter} k={k} n={n} delta={:+}",
            *k as i128 - *n as i128,
        );
    }
}

fn print_shape(family: &str, width: usize, outcome: &str, factor: &str, lane: &Lane) {
    let [decisions, edges, posts] = lane.snapshot_size_for_test();
    let tagged_test_bytes = lane.snapshot_graph_for_test().len();
    let mut debug_post_bytes = 0;
    lane.visit_products(|_, product| {
        for post in product
            .components()
            .iter()
            .flat_map(|component| &component.alternatives)
        {
            debug_post_bytes += format!("{post:?}").len();
        }
        Ok::<_, std::convert::Infallible>(())
    })
    .unwrap();
    eprintln!(
        "M3.2 {family}/{width} {outcome} factor={factor} decisions={decisions} edges={edges} posts={posts} tagged_test_bytes={tagged_test_bytes} debug_post_bytes={debug_post_bytes}",
    );
}

fn archived_source(width: usize, is_map: bool) -> String {
    let mut source = String::from("Tag = |tag I32|\ngate |a Tag, b Tag|:\n    return\n;\n");
    if !is_map {
        source.push_str("Box = |tag I32|\nHolder = |items {I32}, n I32, f Box|\n");
    }
    source.push_str("relay |a Tag, b Tag");
    let formal = if is_map { "{String = I32}" } else { "Holder" };
    for i in 0..width {
        write!(source, ", h{i} ~{formal}").unwrap();
    }
    let returns = if is_map { "I32, Error!" } else { "I32" };
    writeln!(source, "| -> {returns}:\n    gate(a, b)").unwrap();
    for i in 0..width {
        if is_map {
            writeln!(source, "    ~h{i}.set(\"key\", {i})!").unwrap();
        } else {
            writeln!(
                source,
                "    ~h{i}.items.push({i})\n    ~h{i}.n = {i}\n    ~h{i}.f = Box({i})"
            )
            .unwrap();
        }
    }
    source.push_str(if is_map {
        "    return 1\n;\n"
    } else {
        "    return h0.n + h0.f.tag\n;\n"
    });
    let value = if is_map {
        "{\"seed\" = 0}"
    } else {
        "Holder({1}, 0, Box(0))"
    };
    for i in 0..width {
        writeln!(source, "v{i} ~= {value}").unwrap();
    }
    source.push_str("answer = relay(Tag(1), Tag(2)");
    for i in 0..width {
        write!(source, ", ~v{i}").unwrap();
    }
    source.push_str(if is_map { ") catch then 0\n" } else { ")\n" });
    source.push_str("~[:[answer]]\n");
    source
}
