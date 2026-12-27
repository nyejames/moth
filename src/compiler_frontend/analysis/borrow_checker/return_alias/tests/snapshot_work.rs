#![cfg(all(feature = "benchmark_counters", feature = "timers"))]

use super::use_generated_call;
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
    let mut source = String::from("Tag = (tag I32)\ngate {a Tag, b Tag :\n    return\n}\n");
    if !is_map {
        source.push_str("Box = (tag I32)\nHolder = (items [I32], n I32, f Box)\n");
    }
    source.push_str("relay {a Tag, b Tag");
    let formal = if is_map { "[String -> I32]" } else { "Holder" };
    for i in 0..width {
        write!(source, ", h{i} ~{formal}").unwrap();
    }
    let returns = if is_map { "I32, Error!" } else { "I32" };
    writeln!(source, " -> {returns}:\n    gate(a, b)").unwrap();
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
        "    return 1\n}\n"
    } else {
        "    return h0.n + h0.f.tag\n}\n"
    });
    let value = if is_map {
        "[\"seed\" -> 0]"
    } else {
        "Holder([1], 0, Box(0))"
    };
    for i in 0..width {
        writeln!(source, "v{i} ~= {value}").unwrap();
    }
    source.push_str("answer = relay(Tag(1), Tag(2)");
    for i in 0..width {
        write!(source, ", ~v{i}").unwrap();
    }
    source.push_str(if is_map { ") catch then 0\n" } else { ")\n" });
    source.push_str("$runtime\n[:[answer]]\n");
    source
}

#[test]
fn ordered_scalar_archive_work() {
    use crate::compiler_frontend::analysis::borrow_checker::final_hir_void_helper;
    use std::sync::Arc;

    let _lock = lock_counter_test();
    let _capture = capture_counters_for_test();
    let counters = [
        FrontendCounter::BorrowSnapshotPresentations,
        FrontendCounter::BorrowOrderedRetainedExtractionPairs,
        FrontendCounter::BorrowSnapshotArmVisits,
        FrontendCounter::BorrowOrderedRemovedExtractionPairs,
        FrontendCounter::BorrowOrderedExtractionSeeds,
        FrontendCounter::BorrowOrderedExtractionSteps,
        FrontendCounter::BorrowEntryIdentityAlternativeRuns,
    ];
    for width in [2, 4, 6] {
        // Equivalent concrete donor at the fixture's generated HIR boundary;
        // ordinary calls and actual stores are lowered from authored source.
        let mut source = String::from(
            "Tag = (tag I32)\ngate {a Tag, b Tag :\n    return\n}\n\
             Holder = (n I32)\nrelay {a Tag, b Tag",
        );
        for index in 0..width {
            write!(source, ", h{index} ~Holder").unwrap();
        }
        source.push_str(" -> I32:\n    gate(a, b)\n");
        for index in 0..width {
            writeln!(source, "    ~h{index}.n = {index}").unwrap();
        }
        source.push_str("    return 1\n}\n");
        for index in 0..width {
            writeln!(source, "v{index} ~= Holder(0)").unwrap();
        }
        source.push_str("answer = relay(Tag(1), Tag(2)");
        for index in 0..width {
            write!(source, ", ~v{index}").unwrap();
        }
        source.push_str(")\n$runtime\n[:[answer]]\n");
        let mut fixture = ResultFixture::new(&source);
        let (gate, relay, row) = {
            let mut checker = fixture.checker();
            checker.build_public_call_summaries().unwrap();
            let gate = named_function(&checker, "gate").id;
            let relay = named_function(&checker, "relay").id;
            (gate, relay, checker.public_call_summaries[&gate].clone())
        };
        assert!(final_hir_void_helper(&fixture.0.hir, gate));
        let identity = use_generated_call(&mut fixture, gate);
        fixture
            .0
            .hir
            .generated_call_summaries
            .insert(identity.clone(), row);
        reset_frontend_counters();
        let baseline = fixture.checker().run_cold().unwrap();
        let old = frontend_counter_test_values(&counters);

        fixture
            .0
            .hir
            .ordered_void_helpers
            .insert(identity, Arc::new(()));
        reset_frontend_counters();
        let candidate = fixture.checker().run_cold().unwrap();
        let new = frontend_counter_test_values(&counters);
        let relay_lane = &candidate.analysis.public_call_summaries[&relay]
            .return_alias
            .facts()
            .unwrap()
            .success;
        assert!(
            relay_lane
                .factors()
                .iter()
                .any(|factor| matches!(factor, Lane::Ordered(_)))
        );
        assert!(new[0] < old[0], "snapshot presentations");
        assert_eq!(new[3], width * (width - 1) / 2, "removed extraction pairs");
        assert_eq!(old[1], new[1] + new[3], "only writer pairs removed");
        assert!(new[2] < old[2], "snapshot arm visits");
        assert_eq!(new[4], 1, "one physical ordered seed");
        assert_eq!(new[5], width, "one physical replay of each step");
        assert_eq!(new[6], old[6], "mandatory identity basis");
        assert_eq!(
            baseline.analysis.statement_facts,
            candidate.analysis.statement_facts
        );
        assert_eq!(
            baseline.analysis.terminator_facts,
            candidate.analysis.terminator_facts
        );
        assert_eq!(
            baseline.analysis.value_facts,
            candidate.analysis.value_facts
        );
    }
}

#[test]
fn ordered_scalar_forwarding_work() {
    use crate::compiler_frontend::analysis::borrow_checker::final_hir_void_helper;
    use crate::compiler_frontend::analysis::borrow_checker::return_alias::index::SparseFunction;
    use std::sync::Arc;

    let _lock = lock_counter_test();
    let _capture = capture_counters_for_test();
    let counters = [
        FrontendCounter::BorrowSnapshotPresentations,
        FrontendCounter::BorrowOrderedRetainedExtractionPairs,
        FrontendCounter::BorrowOrderedRemovedExtractionPairs,
        FrontendCounter::BorrowOrderedExtractionSeeds,
        FrontendCounter::BorrowOrderedExtractionSteps,
    ];
    for width in [2, 4, 6] {
        let mut source = String::from(
            "Tag = (tag I32)\ngate {a Tag, b Tag :\n    return\n}\nHolder = (n I32)\n",
        );
        let mut formals = String::from("a Tag, b Tag");
        let mut actuals = String::from("a, b");
        for index in 0..width {
            write!(formals, ", h{index} ~Holder").unwrap();
            write!(actuals, ", ~h{index}").unwrap();
        }
        let mut reversed = String::from("a, b");
        for index in (0..width).rev() {
            write!(reversed, ", ~h{index}").unwrap();
        }
        // Both forwarders deliberately precede their providers in source order.
        writeln!(source, "outer {{{formals} :\n    forward({reversed})\n}}").unwrap();
        writeln!(source, "forward {{{formals} :\n    writer({actuals})\n}}").unwrap();
        writeln!(source, "writer {{{formals} :\n    gate(a, b)").unwrap();
        for index in 0..width {
            writeln!(source, "    ~h{index}.n = {index}").unwrap();
        }
        source.push_str("}\n");
        let owners = ["writer", "forward", "outer"];
        let observers = ["observe_writer", "observe_forward", "observe_outer"];
        for (owner, observer) in owners.into_iter().zip(observers) {
            writeln!(
                source,
                "{observer} {{{formals}  -> I32:\n    {owner}({actuals})\n    return h0.n\n}}"
            )
            .unwrap();
        }
        for index in 0..width {
            writeln!(source, "v{index} ~= Holder(0)").unwrap();
        }
        source.push_str("outer(Tag(1), Tag(2)");
        for index in 0..width {
            write!(source, ", ~v{index}").unwrap();
        }
        source.push_str(")\n$runtime\n[:[v0.n]]\n");
        let mut fixture = ResultFixture::new(&source);
        let (gate, row) = {
            let mut checker = fixture.checker();
            checker.build_public_call_summaries().unwrap();
            let gate = named_function(&checker, "gate").id;
            (gate, checker.public_call_summaries[&gate].clone())
        };
        assert!(final_hir_void_helper(&fixture.0.hir, gate));
        let identity = use_generated_call(&mut fixture, gate);
        fixture
            .0
            .hir
            .generated_call_summaries
            .insert(identity.clone(), row);
        let measure = |fixture: &ResultFixture| {
            let mut checker = fixture.checker();
            let prior = checker.build_public_call_summaries().unwrap();
            let mut indices = rustc_hash::FxHashMap::default();
            owners.map(|name| {
                let owner = named_function(&checker, name);
                let position = checker
                    .module
                    .functions
                    .iter()
                    .position(|function| function.id == owner.id)
                    .unwrap();
                reset_frontend_counters();
                SparseFunction::rebuild_sparse_for(&checker, [position], &mut indices, &prior)
                    .unwrap();
                let facts = indices[&owner.id]
                    .evaluate_canonical(&checker, owner)
                    .unwrap();
                let work = frontend_counter_test_values(&counters);
                (facts, work)
            })
        };
        let baseline = fixture.checker().run_cold().unwrap();
        let before = measure(&fixture);
        fixture
            .0
            .hir
            .ordered_void_helpers
            .insert(identity, Arc::new(()));
        let candidate = fixture.checker().run_cold().unwrap();
        let after = measure(&fixture);
        assert_eq!(
            baseline.analysis.statement_facts,
            candidate.analysis.statement_facts
        );
        assert_eq!(
            baseline.analysis.terminator_facts,
            candidate.analysis.terminator_facts
        );
        assert_eq!(
            baseline.analysis.value_facts,
            candidate.analysis.value_facts
        );
        let checker = fixture.checker();
        for ((name, observer), ((old_row, old), (new_row, new))) in owners
            .into_iter()
            .zip(observers)
            .zip(before.into_iter().zip(after))
        {
            assert!(new_row.success.contains_ordered(), "{name} must qualify");
            assert!(
                !old_row.success.contains_ordered(),
                "{name} reference must use snapshots"
            );
            assert!(
                new[0] < old[0] && new[0] <= 1,
                "{name}/{width} presentations: {old:?} -> {new:?}"
            );
            assert!(
                new[1] < old[1] && new[1] <= 1,
                "{name}/{width} retained extraction pairs: {old:?} -> {new:?}"
            );
            if name != "writer" {
                assert_eq!(&new[..2], &[0, 0], "{name}/{width} has no snapshot replay");
            }
            assert_eq!(new[2], width * (width - 1) / 2, "{name} removed pairs");
            assert_eq!(new[3], 1, "{name} physical seeds");
            assert_eq!(new[4], width, "{name} physical steps");
            let observer = named_function(&checker, observer).id;
            let [old_observed, new_observed] = [&baseline, &candidate].map(|report| {
                report.analysis.public_call_summaries[&observer]
                    .return_alias
                    .facts()
                    .unwrap()
            });
            assert!(!new_observed.success.contains_ordered());
            assert!(
                new_observed.contains_transfer(old_observed),
                "{name} covers observed effects"
            );
            assert!(
                old_observed.contains_transfer(new_observed),
                "{name} exposes no new effects"
            );
        }
    }
}
