#![cfg(all(feature = "benchmark_counters", feature = "timers"))]

use super::{ResultFixture, assert_snapshot_facts, guarded_generated_gate, named_function};
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, capture_counters_for_test, frontend_counter_test_values, lock_counter_test,
    reset_frontend_counters,
};
use crate::compiler_frontend::public_call_summary::FunctionReturnAliasSummary;
use crate::compiler_frontend::public_call_summary::typed::lane::{
    measure_snapshot_root_peak, with_reference_snapshot_fold,
};
use std::fmt::Write as _;

use FrontendCounter::*;

const OFFERED: [FrontendCounter; 12] = [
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
];
const ASSEMBLY: [FrontendCounter; 3] = [
    BorrowSnapshotJoinVisits,
    BorrowSnapshotArmVisits,
    BorrowSnapshotFinishVisits,
];

#[test]
fn snapshot_archived_family_work() {
    let _lock = lock_counter_test();
    let _capture = capture_counters_for_test();
    for (family, is_map) in [("mixed_final_read", false), ("map_set", true)] {
        for width in [2, 4] {
            assert_snapshot_family_work(family, is_map, width);
        }
    }
    assert_snapshot_family_work("map_set", true, 5);
}

fn assert_snapshot_family_work(family: &str, is_map: bool, width: usize) {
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
    let reference_offered = frontend_counter_test_values(&OFFERED);
    let old_visits: usize = frontend_counter_test_values(&ASSEMBLY).into_iter().sum();
    reset_frontend_counters();
    let (actual, new_peak) = measure_snapshot_root_peak(extract);
    let actual_offered = frontend_counter_test_values(&OFFERED);
    let new_visits: usize = frontend_counter_test_values(&ASSEMBLY).into_iter().sum();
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
    for (counter, count) in OFFERED.into_iter().zip(&actual_offered) {
        if matches!(
            counter,
            BorrowSnapshotPresentations | BorrowSnapshotOfferedPosts
        ) {
            assert!(*count > 1, "{family}/{width}: no assembly work");
        }
    }
    assert_eq!(
        actual_offered, reference_offered,
        "{family}/{width}: offered work or replay",
    );
    assert!(new_visits < old_visits, "{family}/{width}: combined visits");

    // Count the published caller's replay as well as the hot extraction.
    let cold = || fixture.checker().run_cold().unwrap();
    reset_frontend_counters();
    let reference = with_reference_snapshot_fold(cold);
    let reference_offered = frontend_counter_test_values(&OFFERED);
    reset_frontend_counters();
    let actual = cold();
    assert_eq!(
        frontend_counter_test_values(&OFFERED),
        reference_offered,
        "{family}/{width}: cold caller work",
    );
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
