use super::super::test_support::{
    ResultFixture, has_entry_cell_write, has_result_entry, named_function, use_generated_call,
    with_results,
};
use super::{
    CallContinuation, DefinitionSite, IndexCounts, IndexedSite, Input, ReachingDefinition,
    ReachingWriters, Snapshot, SparseFunction, SparseTransferIndex,
};
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, HirMapOp};
use crate::compiler_frontend::hir::ids::{BlockId, LocalId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::hir::utils::for_each_terminator_target;
#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, capture_counters_for_test, frontend_counter_test_values, lock_counter_test,
    reset_frontend_counters,
};
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, PortId,
    lane::{Component, Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{CallAllocationAdmission, CallField};
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt::Write as _;

#[path = "unsupported.rs"]
mod unsupported;

#[test]
fn operation_locals_keep_the_load_prefix_and_deduplicate_writes() {
    let locals = super::OperationLocals::record(vec![7, 1, 7], |slots| {
        slots.extend([40, 2, 7, 40, 0, 2, 1]);
    });
    assert_eq!(locals.loads(), [1, 7]);
    assert_eq!(locals.slots.as_ref(), [1, 7, 0, 2, 40]);
}

fn writers_at(
    snapshot: &Snapshot<'_>,
    transfer: &SparseTransferIndex,
    local: LocalId,
    before: IndexedSite,
) -> (FxHashSet<ReachingDefinition>, IndexCounts) {
    let mut writers = FxHashSet::default();
    let mut counts = IndexCounts::default();
    for writer in snapshot.reaching_definitions(
        transfer,
        local,
        &snapshot.definitions[&local],
        before,
        &mut ReachingWriters::default(),
        &mut counts,
    ) {
        assert!(writers.insert(writer), "writer reached twice: {writer:?}");
    }
    assert_eq!(counts.writer_identities, writers.len());
    assert_eq!(counts.writer_lookups, counts.writer_edges + 1);
    (writers, counts)
}

#[test]
fn a_unique_ordinary_entry_writer_needs_no_use_site_index() {
    let fixture = ResultFixture::new(
        r#"
relay |take Bool| -> I32:
    before ~= 7
    if take:
        return before
    ;
    return before
;
"#,
    );
    let checker = fixture.checker();
    let relay = named_function(&checker, "relay");
    let snapshot = Snapshot::collect(&checker, relay).unwrap();
    let transfer = SparseTransferIndex::new(&checker, &snapshot).unwrap();
    let (&local, definitions) = snapshot
        .definitions
        .iter()
        .find(|(_, writers)| {
            matches!(&***writers, [(site, Input::Value(_))]
                if site.operation.0 == relay.entry.0 && site.successor.is_none())
        })
        .expect("the initialisation is the sole ordinary entry writer");
    let (site, input) = definitions[0];
    let (before, work) = writers_at(&snapshot, &transfer, local, site.operation);
    assert_eq!(before, FxHashSet::from_iter([ReachingDefinition::Entry]));
    assert_eq!(work.writer_edges, 0);
    assert!(!snapshot.returns.is_empty());
    for (operation, _, _) in &snapshot.returns {
        assert_ne!(operation.0, relay.entry.0);
        let (reached, work) = writers_at(&snapshot, &transfer, local, *operation);
        assert_eq!(
            reached,
            FxHashSet::from_iter([ReachingDefinition::Input(site, input)])
        );
        assert_eq!(work.writer_edges, 0);
    }
}

#[test]
fn reaching_writer_respects_the_use_position_and_invoke_arm() {
    let fixture = ResultFixture::new(
        r#"
gate |fail Bool| -> I32, Error!:
    if fail:
        return! Error("no result")
    ;
    return 9
;

relay |fail Bool| -> I32:
    value ~= 0
    ~value = 1
    ~value = 2
    result = gate(fail) catch then value
    return value
;
"#,
    );
    let checker = fixture.checker();
    let relay = named_function(&checker, "relay");
    let snapshot = Snapshot::collect(&checker, relay).unwrap();
    let transfer = SparseTransferIndex::new(&checker, &snapshot).unwrap();
    let (&local, writers) = snapshot
        .definitions
        .iter()
        .find(|(_, definitions)| {
            definitions.len() == 3
                && definitions
                    .iter()
                    .all(|(_, input)| matches!(input, Input::Value(_)))
        })
        .expect("the relay writes the same local three times");
    let [first, second, last] = &**writers else {
        unreachable!("the local has three writers");
    };
    let (call, invoke) = snapshot
        .calls
        .iter()
        .enumerate()
        .find(|(_, call)| call.continuation == CallContinuation::Invoke)
        .expect("the gate is invoked");
    for (use_site, &(site, input)) in [
        (second.0.operation, first),
        (last.0.operation, second),
        (invoke.site, last),
        (snapshot.returns.last().unwrap().0, last),
    ] {
        let (reached, _) = writers_at(&snapshot, &transfer, local, use_site);
        assert_eq!(
            reached,
            FxHashSet::from_iter([ReachingDefinition::Input(site, input)])
        );
    }

    let mut demanded = ReachingWriters::default();
    let mut work = IndexCounts::default();
    assert!(matches!(
        &*snapshot.reaching_definitions(
            &transfer,
            local,
            &snapshot.definitions[&local],
            invoke.site,
            &mut demanded,
            &mut work,
        ),
        [ReachingDefinition::Input(site, _)] if site == &last.0
    ));
    assert!(
        demanded.at_entry.is_empty(),
        "direct uses do not memoise a block-entry lookup"
    );
    let use_site = snapshot.returns.last().unwrap().0;
    let definitions = &snapshot.definitions[&local];
    let reached = snapshot.reaching_definitions(
        &transfer,
        local,
        definitions,
        use_site,
        &mut demanded,
        &mut work,
    );
    assert_eq!(demanded.at_entry.len(), 1);
    let traversed = work.writer_edges;
    assert!(traversed > 0);
    assert_eq!(
        snapshot.reaching_definitions(
            &transfer,
            local,
            definitions,
            (use_site.0, 0),
            &mut demanded,
            &mut work,
        ),
        reached,
    );
    assert_eq!(
        work.writer_edges, traversed,
        "another use with the same block-entry writer does not walk the CFG"
    );

    let block = BlockId(invoke.site.0);
    let HirTerminator::Invoke {
        success,
        failure,
        success_results,
        error_result,
        ..
    } = &checker.module.blocks[checker.block_index_by_id[&block]].terminator
    else {
        unreachable!("the indexed call is an Invoke");
    };
    for (local, supplying_edge, slot) in
        [(success_results[0], 0, Some(0)), (*error_result, 1, None)]
    {
        let (before_invoke, _) = writers_at(&snapshot, &transfer, local, invoke.site);
        assert_eq!(
            before_invoke,
            FxHashSet::from_iter([ReachingDefinition::Entry])
        );
        for (edge, target) in [success, failure].into_iter().enumerate() {
            let writer = DefinitionSite::edge(invoke.site, edge);
            let expected = if edge == supplying_edge {
                ReachingDefinition::Input(writer, Input::CallResult(call, slot))
            } else {
                ReachingDefinition::Cleared(writer)
            };
            let (reached, _) = writers_at(&snapshot, &transfer, local, (target.0, 0));
            assert_eq!(reached, FxHashSet::from_iter([expected]));
        }
    }
}

#[test]
fn reaching_writer_keeps_map_members_and_intrinsic_results_on_their_own_edges() {
    let fixture = ResultFixture::new(
        r#"
relay |scores {String = I32}| -> I32:
    present = scores.contains("key")
    if present:
        return scores.get("key") catch then 0
    ;
    return 0
;
"#,
    );
    let checker = fixture.checker();
    let relay = named_function(&checker, "relay");
    let snapshot = Snapshot::collect(&checker, relay).unwrap();
    let transfer = SparseTransferIndex::new(&checker, &snapshot).unwrap();
    let [
        (contains, HirMapOp::Contains, _, _),
        (get, HirMapOp::Get, receiver, _),
    ] = snapshot.maps.as_slice()
    else {
        panic!("expected one contains statement and one get Invoke");
    };
    let (&present, _) = snapshot
        .definitions
        .iter()
        .find(|(_, rows)| {
            rows.contains(&(DefinitionSite::statement(*contains), Input::IntrinsicResult))
        })
        .expect("contains defines an intrinsic result");
    let (reached, _) = writers_at(&snapshot, &transfer, present, (contains.0, contains.1 + 1));
    assert_eq!(
        reached,
        FxHashSet::from_iter([ReachingDefinition::Input(
            DefinitionSite::statement(*contains),
            Input::IntrinsicResult,
        )])
    );

    let HirTerminator::Invoke {
        success,
        failure,
        success_results,
        error_result,
        ..
    } = &checker.module.blocks[checker.block_index_by_id[&BlockId(get.0)]].terminator
    else {
        unreachable!("get is fallible");
    };
    for (local, supplying_edge, input) in [
        (success_results[0], 0, Input::Member(*receiver)),
        (*error_result, 1, Input::IntrinsicResult),
    ] {
        for (edge, target) in [success, failure].into_iter().enumerate() {
            let writer = DefinitionSite::edge(*get, edge);
            let expected = if edge == supplying_edge {
                ReachingDefinition::Input(writer, input)
            } else {
                ReachingDefinition::Cleared(writer)
            };
            let (reached, _) = writers_at(&snapshot, &transfer, local, (target.0, 0));
            assert_eq!(reached, FxHashSet::from_iter([expected]));
        }
    }
}

/// Admission is independent of the number of local-only diamonds: 19 factor
/// visits = 7 for the two outcome conditions (4 returning + 3 bottom), 4 for
/// the sole witness condition, 4 for the delivered success factor, and 4 to
/// align and project the delivered factor and its witness together. Bottom
/// skips the cursor's projection; every other condition is one flat factor.
#[test]
fn demanded_writer_frontier_ignores_independent_diamonds() {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    for width in [1, 2, 4, 8, 12, 16] {
        let mut source = String::from("relay |seed I32");
        for i in 0..width {
            write!(source, ", b{i} Bool").unwrap();
        }
        source.push_str("| -> I32:\n    value = seed\n");
        for i in 0..width {
            writeln!(
                source,
                "    if b{i}:\n        noise{i} ~= 0\n        ~noise{i} = {i}\n    ;"
            )
            .unwrap();
        }
        source.push_str("    return value\n;\n");
        let fixture = ResultFixture::new(&source);
        let checker = fixture.checker();
        let relay = named_function(&checker, "relay");
        let snapshot = Snapshot::collect(&checker, relay).unwrap();
        let transfer = SparseTransferIndex::new(&checker, &snapshot).unwrap();
        let &(before, _, [value]) = snapshot.returns.last().unwrap() else {
            panic!("the relay returns one value");
        };
        let HirExpressionKind::Load(HirPlace { root, .. }) =
            checker.module.expressions.expression(*value).kind
        else {
            panic!("the relay returns its forwarded local");
        };
        let &[(site, input)] = &*snapshot.definitions[&root] else {
            panic!("the forwarded local has exactly one writer");
        };
        let (reached, counts) = writers_at(&snapshot, &transfer, root, before);
        assert_eq!(
            reached,
            FxHashSet::from_iter([ReachingDefinition::Input(site, input)])
        );
        let edges: usize = transfer.successors.values().map(Vec::len).sum();
        assert_eq!(counts.writer_edges, 0, "{width} diamonds");
        assert!(
            (2 * width..=4 * width + 2).contains(&edges),
            "{width} diamonds"
        );

        let (checker, indexes) = fixture.indexed();
        let work = indexes[&relay.id].counts;
        assert!(work.writer_edges <= 8 * edges, "{width}: {work:?}");
        assert!(work.writer_lookups <= 7 * edges + 16, "{width}: {work:?}");
        assert!(
            work.writer_identities <= work.writer_lookups,
            "{width}: {work:?}"
        );
        assert_eq!(work.binding_attempts, 0, "{width}: {work:?}");
        assert_eq!(work.joint_evidence, 1, "{width}: {work:?}");
        assert!(
            (edges..=2 * edges + 2).contains(&work.joint_attempts),
            "{width}: {work:?}"
        );
        assert!(
            work.joint_coverage <= work.joint_attempts,
            "{width}: {work:?}"
        );
        let index = &indexes[&relay.id];
        let proof = index
            .authored
            .declaration()
            .expect("authored relay certificate");
        let candidate = index.evaluate_canonical(&checker, relay).unwrap();
        // This relay has no dispatch conditioning. Every authored row must
        // agree with the ordinary extractor, including all post fibres.
        let mut plain = Default::default();
        let position = checker
            .module
            .functions
            .iter()
            .position(|function| function.id == relay.id)
            .unwrap();
        SparseFunction::build_sparse_for(&checker, [position], &mut plain, false).unwrap();
        assert_eq!(
            candidate,
            plain[&relay.id]
                .evaluate_canonical(&checker, relay)
                .unwrap()
        );
        let summary = &checker.public_call_summaries[&relay.id];
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        reset_frontend_counters();
        assert!(summary.allocation_declaration.is_none());
        assert!(
            CallAllocationAdmission::new(
                &summary.parameters,
                Some(proof),
                Some(&candidate),
                Some((Some(1), false)),
                None,
            )
            .unwrap()
            .has_transfer()
        );
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        {
            let visits =
                frontend_counter_test_values(&[FrontendCounter::BorrowAllocationFactorVisits])[0];
            assert_eq!(visits, 19, "{width} unrelated diamonds");
        }
    }

    let fixture = ResultFixture::new(
        r#"
Cell = |item I32|
relay |take Bool, left I32, right I32, holder ~Cell| -> I32:
    chosen ~= 0
    if take:
        ~chosen = left
    else
        ~chosen = right
    ;
    ~holder.item = chosen
    return chosen
;
"#,
    );
    let checker = fixture.checker();
    let relay = named_function(&checker, "relay");
    let snapshot = Snapshot::collect(&checker, relay).unwrap();
    let transfer = SparseTransferIndex::new(&checker, &snapshot).unwrap();
    let &(return_site, _, [result]) = snapshot.returns.last().unwrap() else {
        panic!("the relay returns one value");
    };
    let &(store_site, _, Some(Input::Value(stored))) = snapshot
        .writes
        .iter()
        .find(|(_, target, _)| !target.projections.is_empty())
        .expect("the relay has one projected store")
    else {
        panic!("the store has a value input");
    };
    let local_of = |value| match checker.module.expressions.expression(value).kind {
        HirExpressionKind::Load(place) => place.root,
        _ => panic!("both uses load the same chosen local"),
    };
    let (result_writers, _) = writers_at(&snapshot, &transfer, local_of(*result), return_site);
    let (store_writers, _) = writers_at(&snapshot, &transfer, local_of(stored), store_site);
    assert_eq!(result_writers, store_writers);
    assert_eq!(result_writers.len(), 2);
    assert!(result_writers.iter().all(|writer| matches!(
        writer,
        ReachingDefinition::Input(site, Input::Value(_)) if site.operation.0 != relay.entry.0
    )));

    let (checker, indexes) = fixture.indexed();
    let index = &indexes[&relay.id];
    let position = checker
        .module
        .functions
        .iter()
        .position(|function| function.id == relay.id)
        .unwrap();
    let mut production = FxHashMap::default();
    SparseFunction::build_sparse_for(&checker, [position], &mut production, false).unwrap();
    let structural = &production[&relay.id];
    assert_eq!(structural.counts.authored_builds, 0);
    assert!(structural.counts.writer_lookups > 0);
    assert!(structural.counts.writer_edges > 0);
    assert!(structural.same_canonical_schema(index));
    let proof = index.authored.declaration().unwrap_or_else(|| {
        panic!(
            "missing authored result/store certificate: ports={:?}, observations={:?}, work={:?}",
            index.ports, index.observations, index.counts,
        )
    });
    let candidate = index.evaluate_canonical(&checker, relay).unwrap();
    let summary = &checker.public_call_summaries[&relay.id];
    let admit = |facts| {
        CallAllocationAdmission::new(
            &summary.parameters,
            Some(proof),
            Some(facts),
            Some((Some(1), false)),
            None,
        )
    };
    let edges: usize = transfer.successors.values().map(Vec::len).sum();
    let work = index.counts;
    assert_eq!(work.joint_coverage, 2, "{work:?}");
    assert!(work.joint_attempts <= 6 * edges + 16, "{work:?}");
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    reset_frontend_counters();
    assert!(admit(&candidate).unwrap().has_transfer());
    let [component] = proof.boundary[0].as_slice() else {
        panic!("{proof:?}")
    };
    let [left, right] = component.alternatives.as_slice() else {
        panic!("{component:?}")
    };
    assert_ne!(left.post.results, right.post.results);
    assert_ne!(left.post.cells, right.post.cells);
    let mut mixed = left.post.clone();
    mixed.cells.clone_from(&right.post.cells);
    let mut swapped = candidate.clone();
    swapped.success = Lane::Returning(
        Product::new(vec![Component {
            support: component.supports[0],
            alternatives: vec![mixed],
        }])
        .unwrap(),
    );
    assert!(
        admit(&swapped).is_err(),
        "a result and a store cannot select rival writers"
    );
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    assert_eq!(
        frontend_counter_test_values(&[FrontendCounter::BorrowAllocationFactorVisits])[0],
        138,
        "both admissions walk the fixed coupled fixture"
    );
}

#[test]
fn independently_varying_stores_keep_one_binary_witness_group_per_diamond() {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    for width in [1, 2, 4, 8, 12, 16] {
        let mut source = String::new();
        let mut params = Vec::with_capacity(width);
        let mut body = String::new();
        for i in 0..width {
            writeln!(source, "Holder{i} = |field I32|").unwrap();
            params.push(format!(
                "choose{i} Bool, holder{i} ~Holder{i}, left{i} I32, right{i} I32"
            ));
            writeln!(
                body,
                "    if choose{i}:\n        ~holder{i}.field = left{i}\n    else\n        ~holder{i}.field = right{i}\n    ;"
            )
            .unwrap();
        }
        writeln!(source, "relay |{}|:\n{body};", params.join(", ")).unwrap();
        let fixture = ResultFixture::new(&source);
        let (checker, indices) = fixture.indexed();
        let relay = named_function(&checker, "relay");
        let index = &indices[&relay.id];
        let work = index.counts;
        let proof = index
            .authored
            .declaration()
            .expect("independent store certificates");
        let candidate = index.evaluate_canonical(&checker, relay).unwrap();
        let summary = &checker.public_call_summaries[&relay.id];
        assert!(summary.allocation_declaration.is_none());
        assert_eq!(proof.boundary[0].len(), width);
        assert!(proof.boundary[0].iter().all(|component| {
            matches!(&component.alternatives[..], [left, right]
                if left.post.cells.len() == 1
                    && right.post.cells.len() == 1
                    && left.post.cells[0].0 == right.post.cells[0].0
                    && left.post.cells[0].1 != right.post.cells[0].1)
        }));
        assert_eq!(work.joint_coverage, 2 * width, "{width}: {work:?}");
        assert_eq!(work.joint_evidence, 4 * width, "{width}: {work:?}");
        let edges: usize = index.transfer.successors.values().map(Vec::len).sum();
        assert!(
            work.joint_attempts <= 6 * width * edges,
            "{width}: {work:?}"
        );
        assert!(work.writer_edges <= 6 * width * edges, "{width}: {work:?}");
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        reset_frontend_counters();
        assert!(
            CallAllocationAdmission::new(
                &summary.parameters,
                Some(proof),
                Some(&candidate),
                Some((Some(0), false)),
                None,
            )
            .unwrap()
            .has_transfer()
        );
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        assert_eq!(
            frontend_counter_test_values(&[FrontendCounter::BorrowAllocationFactorVisits])[0],
            33 * width + 12,
            "each independent store adds a fixed number of factor visits"
        );
    }
}

#[test]
fn reaching_writer_frontier_closes_a_loop_carried_writer() {
    let fixture = ResultFixture::new(
        r#"
relay |take Bool, value ~I32| -> I32:
    again ~= 0
    loop again < 1:
        if take:
            ~value = 7
        ;
        ~again = 1
    ;
    return value
;
"#,
    );
    let checker = fixture.checker();
    let relay = named_function(&checker, "relay");
    let snapshot = Snapshot::collect(&checker, relay).unwrap();
    let transfer = SparseTransferIndex::new(&checker, &snapshot).unwrap();
    let local = relay.params[1];
    let &[(site, input)] = &*snapshot.definitions[&local] else {
        panic!("the parameter is written once, in the loop");
    };
    assert!(transfer.recurring.contains(&BlockId(site.operation.0)));
    let &(before, _, _) = snapshot.returns.last().unwrap();
    let (reached, counts) = writers_at(&snapshot, &transfer, local, before);
    assert_eq!(
        reached,
        FxHashSet::from_iter([
            ReachingDefinition::Entry,
            ReachingDefinition::Input(site, input),
        ])
    );
    let edges: usize = transfer.successors.values().map(Vec::len).sum();
    assert!(counts.writer_edges <= edges);
    let (checker, indexes) = fixture.indexed();
    let index = &indexes[&relay.id];
    let work = index.counts;
    assert!((2..=8 * edges).contains(&work.writer_edges), "{work:?}");
    assert!(work.writer_identities <= work.writer_lookups, "{work:?}");
    assert_eq!(work.joint_evidence, 2, "{work:?}"); // entry and loop-carried exit tuples
    assert!(work.joint_attempts <= 4 * edges + 4, "{work:?}");
    assert_eq!(work.joint_coverage, 2, "{work:?}");
    let proof = index
        .authored
        .declaration()
        .expect("authored loop certificate");
    let candidate = index.evaluate_canonical(&checker, relay).unwrap();
    let summary = &checker.public_call_summaries[&relay.id];
    assert!(
        CallAllocationAdmission::new(
            &summary.parameters,
            Some(proof),
            Some(&candidate),
            Some((Some(1), false)),
            None,
        )
        .unwrap()
        .has_transfer()
    );
}

#[test]
fn sparse_canonical_schema_survives_block_renumbering() {
    let mut fixture = ResultFixture::new(
        "leaf |x I32| -> I32:\n    return x\n;\n\
         other || -> I32:\n    return 0\n;\n",
    );
    let (checker, mut indices) = fixture.indexed();
    let leaf = named_function(&checker, "leaf");
    let id = leaf.id;
    let original_entry = leaf.entry;
    let other_entry = named_function(&checker, "other").entry;
    let old = indices.remove(&id).unwrap();
    assert!(!old.result_supports.is_empty());
    assert!(!old.operations_by_support.is_empty());
    drop(checker);

    fixture
        .0
        .hir
        .blocks
        .swap(original_entry.0 as usize, other_entry.0 as usize);
    let remap = fixture.0.hir.compact_block_ids();
    assert!(old.has_moved_blocks(&remap));
    let (checker, mut indices) = fixture.indexed();
    let entry = named_function(&checker, "leaf").entry;
    assert_eq!(remap.get(original_entry), Some(entry));
    assert_ne!(entry, original_entry);
    let mut new = indices.remove(&id).unwrap();
    assert_ne!(old.operations_by_support, new.operations_by_support);
    assert!(old.same_canonical_schema(&new));

    // A change to the selected operations is not just a change of block IDs.
    new.operations_by_support.clear();
    assert!(!old.same_canonical_schema(&new));
}

#[test]
fn generated_delivery_factoring_does_not_change_the_declared_caller_schema() {
    let mut fixture = ResultFixture::new(
        r#"
LeftHolder = |items {I32}|
RightHolder = |items {Bool}|

independent |left ~LeftHolder, right ~RightHolder, a Bool, b Bool, xs {I32}, ys {Bool}| -> {I32}, {Bool}:
    if a:
        ~left.items = xs
    ;
    if b:
        ~right.items = ys
    ;
    return left.items, right.items
;

coupled |left ~LeftHolder, right ~RightHolder, a Bool, b Bool, xs {I32}, ys {Bool}| -> {I32}, {Bool}:
    if a:
        ~left.items = xs
        ~right.items = ys
    ;
    return left.items, right.items
;

caller |left ~LeftHolder, right ~RightHolder, a Bool, b Bool, xs {I32}, ys {Bool}| -> {I32}, {Bool}:
    return independent(~left, ~right, a, b, xs, ys)
;
"#,
    );
    let (mut checker, indices) = fixture.indexed();
    let independent = named_function(&checker, "independent").id;
    let coupled = named_function(&checker, "coupled").id;
    let result_supports = |id| {
        let index = &indices[&id];
        [
            index.result_supports[&(false, 0)],
            index.result_supports[&(false, 1)],
        ]
    };
    let [left, right] = result_supports(independent);
    assert_ne!(left, right);
    let [left, right] = result_supports(coupled);
    assert_eq!(left, right);
    checker.build_public_call_summaries().unwrap();
    let declaration = checker.public_call_summaries[&independent].clone();
    let variants =
        [independent, coupled].map(|id| checker.public_call_summaries[&id].return_alias.clone());
    assert_ne!(variants[0], variants[1]);
    drop(checker);

    let identity = use_generated_call(&mut fixture, independent);
    let [old, new] = variants.map(|return_alias| {
        let mut input = declaration.clone();
        input.return_alias = return_alias;
        fixture
            .0
            .hir
            .generated_call_summaries
            .insert(identity.clone(), input);
        let (checker, mut indices) = fixture.indexed();
        let caller = named_function(&checker, "caller");
        let position = checker
            .module
            .functions
            .iter()
            .position(|function| function.id == caller.id)
            .unwrap();
        let new = indices.remove(&caller.id).unwrap();
        let mut scoped = FxHashMap::default();
        SparseFunction::build_sparse_for(&checker, [position], &mut scoped, false).unwrap();
        assert_eq!(scoped[&caller.id].counts.authored_builds, 0);
        assert!(matches!(
            scoped[&caller.id].authored,
            super::AuthoredEvidence::Pending
        ));
        assert!(new.same_canonical_schema(&scoped[&caller.id]));

        let snapshot = super::Snapshot::collect(&checker, caller).unwrap();
        let [call] = snapshot.calls.as_slice() else {
            panic!("expected one declared generated call");
        };
        assert!(matches!(call.target, CallTarget::Generated(target) if **target == identity));
        let support = new.result_supports[&(false, 0)];
        assert_eq!(new.result_supports[&(false, 1)], support);
        assert_eq!(new.operations[&call.site].as_ref(), [support]);
        assert!(
            new.call_components.is_empty(),
            "no donor support ordinals in the caller"
        );
        let facts = new.evaluate_canonical(&checker, caller).unwrap();
        for (slot, parameter) in [(0, 4), (1, 5)] {
            assert!(has_result_entry(&facts, slot, &[], parameter, &[]));
            let field = CallField::Field(0);
            let holder = new
                .ports
                .iter()
                .position(|port| {
                    matches!(port, EntryPort::Value { parameter, path }
                        if *parameter == slot && path.is_empty())
                })
                .unwrap();
            let edge = new
                .ports
                .iter()
                .position(|port| *port == EntryPort::Edge(PortId(holder as u32), field))
                .unwrap();
            assert_eq!(new.port_supports[edge], support);
            assert!(has_entry_cell_write(
                &facts,
                (slot, &[field]),
                Some((parameter, &[]))
            ));
        }
        new
    });
    assert!(old.same_canonical_schema(&new));
}

#[test]
fn sparse_supports_do_not_assume_an_ordinary_call_reconverges() {
    let source = r#"
LeftHolder = |items {I32}|
RightHolder = |items {I32}|

pending || -> I32:
    return pending()
;

choose |left ~LeftHolder, right ~RightHolder, take_left Bool, take_right Bool|:
    if take_left:
        ~left.items = {1}
        result = pending()
    ;
    if take_right:
        ~right.items = {2}
    ;
;
"#;
    let fixture = ResultFixture::new(source);
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "choose");
    let snapshot = super::Snapshot::collect(&checker, function).unwrap();
    assert!(
        snapshot
            .calls
            .iter()
            .any(|call| matches!(call.continuation, super::CallContinuation::Statement))
    );
    let index = &indexes[&function.id];
    let edits: std::collections::BTreeSet<_> = index
        .ports
        .iter()
        .zip(index.port_supports.iter())
        .filter_map(|(port, &support)| matches!(port, EntryPort::Edge(..)).then_some(support))
        .collect();
    assert_eq!(edits, index.conditional_supports);
    assert_eq!(edits.len(), 1);
}

#[test]
fn sparse_recursive_revisits_count_snapshot_rows_only_once() {
    let source = r#"
recur |take Bool, value I32| -> I32:
    if take:
        return value
    ;
    return recur(true, value)
;
"#;
    let fixture = ResultFixture::new(source);
    let (checker, indices) = fixture.indexed();
    let function = named_function(&checker, "recur");
    let snapshot = super::Snapshot::collect(&checker, function).unwrap();
    let work = indices[&function.id].counts;
    assert!(work.index_builds > 1);
    assert_eq!(work.blocks, snapshot.counts.blocks);
    assert_eq!(work.statements, snapshot.counts.statements);
    assert_eq!(work.arguments, snapshot.counts.arguments);
}

#[test]
fn cold_dependency_index_includes_statement_invoke_and_never_edges() {
    with_results(
        r#"
ordinary |value I32| -> I32:
    return value
;

fallible |take Bool| -> I32, Error!:
    if take:
        return 1
    ;
    return! Error("no result")
;

stop || -> !:
    assert(false, "stop")
;

forward |take Bool| -> !:
    first = ordinary(0)
    value = fallible(take) catch then first
    stop()
;
"#,
        |function, checker| {
            let caller = function("forward");
            let caller_position = checker
                .module
                .functions
                .iter()
                .position(|function| function.id == caller)
                .unwrap();
            let indices = SparseFunction::build_sparse(checker).unwrap();
            let callees = indices[&caller].callees();
            assert_eq!(callees.len(), 3);
            for callee in ["ordinary", "fallible", "stop"] {
                assert!(callees.contains(&function(callee)), "{callee}");
            }
            let function = &checker.module.functions[caller_position];
            let blocks = checker.collect_reachable_blocks(function).unwrap();
            let terminal = blocks
                .iter()
                .map(|&id| checker.block_by_id_or_error(id, caller).unwrap())
                .find(|block| matches!(block.terminator, HirTerminator::NeverCall { .. }))
                .expect("forward ends with a terminal call");
            let mut successors = Vec::new();
            for_each_terminator_target(&terminal.terminator, |target| successors.push(target));
            assert!(successors.is_empty());
            let snapshot = super::Snapshot::collect(checker, function).unwrap();
            let cfg = super::SparseCfg::new(checker, &snapshot, |_| false, false, |_| ());
            for call in &snapshot.calls {
                let index = snapshot
                    .blocks
                    .iter()
                    .position(|id| id.0 == call.site.0)
                    .unwrap();
                let successors = &cfg.successors[index];
                assert!(successors.contains(&cfg.exit));
                match call.continuation {
                    super::CallContinuation::Invoke => assert_eq!(successors.len(), 3),
                    super::CallContinuation::Never => assert_eq!(successors, &[cfg.exit]),
                    super::CallContinuation::Statement => assert!(cfg.unproved_continuation[index]),
                }
            }
        },
    );
}

fn lower_authored_relay(donor_source: &str, donor_name: &str, relay_source: &str) -> ResultFixture {
    use super::super::test_support::build_sparse_index_for_test;
    use crate::compiler_frontend::analysis::borrow_checker::BorrowChecker;
    use crate::compiler_frontend::public_call_summary::FunctionReturnAliasSummary;
    use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;

    let fixture = AuthoredImportFixture::new(donor_source);
    let donor = &fixture.donor;
    let mut checker = BorrowChecker::new(
        &donor.hir,
        &donor.hir.type_environment,
        &donor.packages,
        &donor.paths,
        &donor.strings,
    );
    let indexes = build_sparse_index_for_test(&mut checker).expect("authored provider index");
    let function = named_function(&checker, donor_name);
    let index = &indexes[&function.id];
    let mut summary = checker.public_call_summaries[&function.id].clone();
    summary.allocation_declaration = Some(
        index
            .authored
            .declaration()
            .expect("HIR-authored provider")
            .clone(),
    );
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(
        index
            .evaluate_canonical(&checker, function)
            .expect("provider replay"),
    ));
    ResultFixture(fixture.lower_relay(function.id, summary, relay_source))
}

#[test]
fn authored_import_cut_uses_the_preceding_dispatch_store() {
    use super::super::test_support::for_each_post;
    use crate::compiler_frontend::public_call_summary::typed::{
        Coverage, OpaqueDestination, OpaqueSource, OutputPort, TypedCallAllocationFacts,
        declaration::AllocationDeclaration,
    };
    use std::sync::Arc;

    let relay = lower_authored_relay(
        r#"
$export
Pack = |item String|
$export
provide |item String| -> Pack:
    return Pack(item)
;
"#,
        "provide",
        r#"
@donor Pack, provide
Holder = |item String|

store |holder ~Holder, right String|:
    ~holder.item = right
;

relay |holder ~Holder, right String| -> Pack:
    store(~holder, right)
    return provide(holder.item)
;
"#,
    );
    let mut checker = relay.checker();
    let indexes = checker
        .build_public_call_summaries()
        .expect("sealed cut and preceding local store summaries");
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let proof = index
        .authored
        .declaration()
        .expect("dispatch-aware cut witness");
    let candidate = index
        .evaluate_canonical(&checker, function)
        .expect("sealed cut replay");
    let parameters = &checker.public_call_summaries[&function.id].parameters;
    let admit = |declaration: Option<&Arc<AllocationDeclaration>>,
                 row: &TypedCallAllocationFacts| {
        CallAllocationAdmission::new(
            parameters,
            declaration,
            Some(row),
            Some((Some(1), false)),
            None,
        )
        .map(|admission| admission.has_transfer())
    };
    assert!(
        admit(Some(proof), &candidate).unwrap(),
        "{proof:#?}\n{candidate:#?}"
    );

    let port = |parameter, path: &[CallField]| {
        PortId(
            candidate
                .ports
                .iter()
                .position(|entry| {
                    matches!(
                        entry, EntryPort::Value { parameter: formal, path: selectors }
                            if *formal == parameter && selectors.as_ref() == path
                    )
                })
                .expect("caller entry port") as u32,
        )
    };
    let right = OpaqueSource::Value(port(1, &[]));
    let destination = OpaqueDestination::Location(OutputPort::Result(0));
    let mut cuts = 0;
    for_each_post(&candidate.success, |post| {
        for cut in post
            .coverage
            .clauses()
            .iter()
            .filter(|cut| cut.destination == destination)
        {
            assert_eq!(cut.sources.values.as_slice(), std::slice::from_ref(&right));
            cuts += 1;
        }
    });
    assert!(cuts > 0, "{candidate:#?}");

    let support = proof.result_supports[&(false, 0)];
    let witness = proof.boundary[0]
        .iter()
        .filter(|component| component.supports.contains(&support))
        .flat_map(|component| &component.alternatives)
        .find(|witness| {
            witness
                .post
                .coverage
                .clauses()
                .iter()
                .any(|cut| cut.destination == destination)
        })
        .expect("cut result is structurally witnessed");
    let under_witness = |post| {
        Lane::compose_supports(vec![
            proof.outcome_reach[0].clone(),
            witness.condition.clone(),
            Lane::Returning(
                Product::new(vec![Component {
                    support,
                    alternatives: vec![post],
                }])
                .unwrap(),
            ),
        ])
    };
    let mut wrong = candidate.clone();
    wrong.success = under_witness(witness.post.clone());
    assert!(admit(Some(proof), &wrong).unwrap());
    let mut post = witness.post.clone();
    let Coverage::Unresolved(clauses) = &mut post.coverage else {
        unreachable!();
    };
    let cut = clauses
        .iter_mut()
        .find(|cut| cut.destination == destination)
        .unwrap();
    cut.sources.values = vec![OpaqueSource::Value(port(0, &[CallField::Field(0)]))];
    wrong.success = under_witness(post);
    assert!(admit(None, &wrong).is_ok());
    assert!(
        admit(Some(proof), &wrong).is_err(),
        "the overwritten entry value is not a cut root"
    );
}

#[test]
fn authored_import_loads_the_dispatched_store_through_an_equal_sibling() {
    use super::super::test_support::entry_value_port;
    use crate::compiler_frontend::public_call_summary::typed::{
        ObjectRef, ValueSource,
        guard::{Guard, IdentityKind, Predicate, ProjectionCongruence, Role},
    };

    let relay = lower_authored_relay(
        r#"
$export
Item = |text String|
$export
Holder = |item Item, other Item|
$export
store |holder ~Holder, marker String|:
    ~holder.item.text = marker
;
"#,
        "store",
        "@donor Holder, store\nrelay |holder ~Holder, marker String| -> String:\n    store(~holder, marker)\n    return holder.other.text\n;\n",
    );
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let replay = index
        .evaluate_canonical(&checker, function)
        .expect("sealed store replay");
    let first = CallField::Field(0);
    let second = CallField::Field(1);
    let port = |formal, path: &[CallField]| entry_value_port(&replay.ports, formal, path).unwrap();
    let left = port(0, &[first]);
    let right = port(0, &[second]);
    let stale = port(0, &[second, first]);
    let marker = port(1, &[]);
    let same = Predicate::Equal(IdentityKind::Allocation, left.min(right), left.max(right));
    let present = |test| match test {
        Predicate::Role(_, role) => role == Role::Slot,
        Predicate::Writable(_) => true,
        test => test == same,
    };
    let proof = index
        .authored
        .declaration()
        .expect("the frozen sibling guard names the address");
    let abi = &checker.public_call_summaries[&function.id].parameters;
    let admit = |seal, candidate: &_| {
        CallAllocationAdmission::new(abi, seal, Some(candidate), Some((Some(1), false)), None)
            .map(|admission| admission.has_transfer())
    };
    let mut visited = false;
    let _: Result<(), std::convert::Infallible> = replay.success.visit_compatible(
        &ProjectionCongruence::new(&replay.ports),
        |test| Ok(Some(present(test))),
        |path, product| {
            assert!(path.contains(&(same, true)), "{path:?}");
            let guard = Guard::new(path.iter().copied()).unwrap();
            let mut candidate = replay.clone();
            candidate.success = Lane::guarded(guard.clone(), product.clone());
            candidate.permissions.retain(|requirement| {
                requirement
                    .guard
                    .literals()
                    .iter()
                    .all(|&(test, truth)| present(test) == truth)
            });
            assert!(admit(Some(proof), &candidate).unwrap());
            let mut components = product.components().to_vec();
            for (_, result) in components
                .iter_mut()
                .flat_map(|group| &mut group.alternatives)
                .flat_map(|post| &mut post.results)
            {
                assert_eq!(
                    result.source,
                    ValueSource::Allocation(ObjectRef::Entry(marker))
                );
                result.source = ValueSource::Allocation(ObjectRef::Entry(stale));
                visited = true;
            }
            candidate.success = Lane::guarded(guard, Product::new(components).unwrap());
            assert!(admit(None, &candidate).is_ok());
            assert!(admit(Some(proof), &candidate).is_err());
            Ok(())
        },
    );
    assert!(visited);
}

#[test]
fn authored_import_loads_a_descendant_of_the_dispatched_replacement() {
    use super::super::test_support::entry_value_port;
    use crate::compiler_frontend::public_call_summary::typed::{
        Coverage, OpaqueDestination, OpaqueSource, OutputPort,
        guard::{Guard, ProjectionCongruence},
    };

    let relay = lower_authored_relay(
        r#"
$export
Pack = |item String|
$export
provide |item String| -> Pack:
    return Pack(item)
;
"#,
        "provide",
        r#"
@donor Pack, provide
Item = |text String|
Holder = |item Item|
store |holder ~Holder, replacement Item|:
    ~holder.item = replacement
;
relay |holder ~Holder, replacement Item| -> Pack:
    store(~holder, replacement)
    return provide(holder.item.text)
;
"#,
    );
    let mut checker = relay.checker();
    let indexes = checker.build_public_call_summaries().unwrap();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let proof = index
        .authored
        .declaration()
        .expect("the replacement's descendant is a reaching source");
    let replay = index
        .evaluate_canonical(&checker, function)
        .expect("replay of the projected dispatch read");
    let abi = &checker.public_call_summaries[&function.id].parameters;
    let admit = |seal: Option<&std::sync::Arc<_>>, candidate: &_| {
        CallAllocationAdmission::new(abi, seal, Some(candidate), Some((Some(1), false)), None)
            .map(|admission| admission.has_transfer())
    };
    assert!(admit(Some(proof), &replay).unwrap());
    let old = entry_value_port(
        &replay.ports,
        0,
        &[CallField::Field(0), CallField::Field(0)],
    )
    .unwrap();
    let new = entry_value_port(&replay.ports, 1, &[CallField::Field(0)]).unwrap();
    let mut checked = false;
    let _: Result<(), std::convert::Infallible> = replay.success.visit_compatible(
        &ProjectionCongruence::new(&replay.ports),
        |_| Ok(None),
        |path, row| {
            let mut groups = row.components().to_vec();
            for post in groups.iter_mut().flat_map(|group| &mut group.alternatives) {
                let Coverage::Unresolved(clauses) = &mut post.coverage else {
                    continue;
                };
                for cut in clauses.iter_mut().filter(|cut| {
                    cut.destination == OpaqueDestination::Location(OutputPort::Result(0))
                }) {
                    assert_eq!(cut.sources.values, [OpaqueSource::Value(new)]);
                    cut.sources.values = vec![OpaqueSource::Value(old)];
                    checked = true;
                }
            }
            if groups.as_slice() != row.components() {
                let mut crossed = replay.clone();
                crossed.success = Lane::guarded(
                    Guard::new(path.iter().copied()).unwrap(),
                    Product::new(groups).unwrap(),
                );
                assert!(admit(None, &crossed).is_ok());
                assert!(admit(Some(proof), &crossed).is_err());
            }
            Ok(())
        },
    );
    assert!(checked);
}

#[test]
fn authored_native_projected_store_captures_the_dispatched_replacement() {
    use super::super::test_support::entry_value_port;
    use crate::compiler_frontend::public_call_summary::typed::{
        CellPort, CellPost, ObjectRef, PermissionTarget, ValueSource,
        guard::{Guard, Predicate, ProjectionCongruence, Role},
    };
    use std::convert::Infallible;

    let relay = lower_authored_relay(
        r#"
$export
Item = |text String|
$export
Holder = |item Item|
$export
effect |holder ~Holder, incoming Item|:
    ~holder.item = incoming
;
"#,
        "effect",
        r#"
@donor Item, Holder, effect
relay |holder ~Holder, incoming ~Item, marker String|:
    effect(~holder, incoming)
    ~holder.item.text = marker
;
"#,
    );
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let proof = index
        .authored
        .declaration()
        .expect("authored projected store");
    let replay = index.evaluate_canonical(&checker, function).unwrap();
    let abi = &checker.public_call_summaries[&function.id].parameters;
    let admit = |seal: Option<&std::sync::Arc<_>>, facts: &_| {
        CallAllocationAdmission::new(abi, seal, Some(facts), Some((Some(0), false)), None)
            .map(|receipt| receipt.has_transfer())
    };
    let field = CallField::Field(0);
    let value = |formal, path: &[CallField]| entry_value_port(&replay.ports, formal, path).unwrap();
    let incoming = value(1, &[]);
    let detached = value(0, &[field]);
    let marker = ValueSource::Allocation(ObjectRef::Entry(value(2, &[])));
    let installed = CellPort::Edge(ObjectRef::Entry(incoming), field);
    let stale = CellPort::Edge(ObjectRef::Entry(detached), field);
    let permission = |holder| {
        PermissionTarget::Cell(PortId(
            replay
                .ports
                .iter()
                .position(|port| *port == EntryPort::Edge(holder, field))
                .expect("projected cell permission coordinate") as u32,
        ))
    };
    let exact = permission(incoming);
    let stale_permission = permission(detached);
    assert!(proof.permissions.iter().any(|row| row.target == exact));
    assert!(
        proof
            .permissions
            .iter()
            .all(|row| row.target != stale_permission)
    );

    let present = |test| match test {
        Predicate::Role(_, role) => role == Role::Slot,
        Predicate::Writable(_) => true,
        Predicate::Equal(..) | Predicate::DerivedFrom(..) => false,
    };
    let congruence = ProjectionCongruence::new(&replay.ports);
    let mut checked = false;
    let _: Result<(), Infallible> = replay.success.visit_compatible(
        &congruence,
        |test| Ok(Some(present(test))),
        |path, product| {
            let guard = Guard::new(path.iter().copied()).unwrap();
            let mut candidate = replay.clone();
            candidate.success = Lane::guarded(guard.clone(), product.clone());
            candidate.permissions.retain_mut(|permission| {
                if !permission
                    .guard
                    .literals()
                    .iter()
                    .all(|&(test, truth)| present(test) == truth)
                {
                    return false;
                }
                let Some(prefix) = &permission.prefix else {
                    return true;
                };
                let mut selected = None;
                let _: Result<(), Infallible> = prefix.visit_compatible(
                    &congruence,
                    |test| Ok(Some(present(test))),
                    |path, product| {
                        selected = Some(Lane::guarded(
                            Guard::new(path.iter().copied()).unwrap(),
                            product.clone(),
                        ));
                        Ok(())
                    },
                );
                permission.prefix = selected;
                permission.prefix.is_some()
            });
            candidate.permissions.sort_unstable();
            candidate.permissions.dedup();
            assert!(candidate.permissions.iter().any(|row| row.target == exact));
            assert!(
                candidate
                    .permissions
                    .iter()
                    .all(|row| row.target != stale_permission)
            );
            assert!(admit(Some(proof), &candidate).unwrap(), "{candidate:#?}");

            let mut groups = product.components().to_vec();
            for post in groups.iter_mut().flat_map(|group| &mut group.alternatives) {
                for (cell, edit) in &mut post.cells {
                    assert_ne!(*cell, stale);
                    if *cell == installed {
                        let CellPost::Replace(values) = edit else {
                            panic!("native write to a selected holder is a replacement");
                        };
                        assert!(
                            matches!(values.as_slice(), [Some(value)] if value.source == marker)
                        );
                        *cell = stale.clone();
                        checked = true;
                    }
                }
                post.cells.sort_unstable();
            }
            assert!(checked, "the native edit must target the installed item");

            let mut wrong = candidate.clone();
            wrong.success = Lane::guarded(guard, Product::new(groups).unwrap());
            assert!(
                admit(None, &wrong).is_ok(),
                "stale edit must be well formed"
            );
            assert!(admit(Some(proof), &wrong).is_err(), "admitted a stale edit");

            for requirement in &mut candidate.permissions {
                if requirement.target == exact {
                    requirement.target = stale_permission.clone();
                }
            }
            candidate.permissions.sort_unstable();
            candidate.permissions.dedup();
            assert!(
                admit(None, &candidate).is_ok(),
                "stale permission must be well formed"
            );
            assert!(
                admit(Some(proof), &candidate).is_err(),
                "admitted stale permission"
            );
            Ok(())
        },
    );
    assert!(checked);
}

#[test]
fn authored_import_cut_keeps_branch_stores_paired_with_their_sources() {
    use super::super::test_support::entry_value_port;
    use crate::compiler_frontend::public_call_summary::typed::{
        CellPost, Coverage, ObjectRef, OpaqueDestination, OpaqueSource, OutputPort,
        TypedCallAllocationFacts, ValueSource,
        guard::{Guard, ProjectionCongruence},
    };

    let relay = lower_authored_relay(
        r#"
$export
Pack = |item String|
$export
provide |item String| -> Pack:
    return Pack(item)
;
"#,
        "provide",
        r#"
@donor Pack, provide
Holder = |item String|

store |holder ~Holder, item String|:
    ~holder.item = item
;

relay |holder ~Holder, left String, right String, choose Bool| -> Pack:
    if choose:
        store(~holder, left)
    else
        store(~holder, right)
    ;
    return provide(holder.item)
;
"#,
    );
    let mut checker = relay.checker();
    let indexes = checker
        .build_public_call_summaries()
        .expect("sealed cut and branch store summaries");
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let proof = index
        .authored
        .declaration()
        .expect("a structural cut witness for each incoming store");
    let candidate = index
        .evaluate_canonical(&checker, function)
        .expect("a sealed cut from each replay predecessor");
    let parameters = &checker.public_call_summaries[&function.id].parameters;
    let admit = |declaration, row: &TypedCallAllocationFacts| {
        CallAllocationAdmission::new(
            parameters,
            declaration,
            Some(row),
            Some((Some(1), false)),
            None,
        )
        .map(|admission| admission.has_transfer())
    };
    assert!(
        admit(Some(proof), &candidate)
            .unwrap_or_else(|error| panic!("{error:?}\n{proof:#?}\n{candidate:#?}"))
    );

    let roots = [1, 2].map(|parameter| {
        entry_value_port(&candidate.ports, parameter, &[]).expect("each stored entry value")
    });
    let destination = OpaqueDestination::Location(OutputPort::Result(0));
    let mut seen = [false; 2];
    let matched: Result<(), std::convert::Infallible> = candidate.success.visit_compatible(
        &ProjectionCongruence::new(&candidate.ports),
        |_| Ok(None),
        |path, product| {
            let guard = Guard::new(path.iter().copied()).unwrap();
            for (group, component) in product.components().iter().enumerate() {
                for post in &component.alternatives {
                    let Some(cut) = post
                        .coverage
                        .clauses()
                        .iter()
                        .find(|cut| cut.destination == destination)
                    else {
                        continue;
                    };
                    let [OpaqueSource::Value(root)] = cut.sources.values.as_slice() else {
                        panic!("the cut must keep a single source: {cut:?}");
                    };
                    let branch = roots.iter().position(|expected| root == expected).unwrap();
                    seen[branch] = true;
                    assert!(
                        post.cells.iter().any(|(_, edit)| {
                            let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
                            values.iter().flatten().any(|value| {
                                value.source == ValueSource::Allocation(ObjectRef::Entry(*root))
                            })
                        }),
                        "the cut must follow its matching store: {post:?}"
                    );

                    let mut row = candidate.clone();
                    let mut groups = product.components().to_vec();
                    groups[group].alternatives = vec![post.clone()];
                    row.success =
                        Lane::guarded(guard.clone(), Product::new(groups.clone()).unwrap());
                    assert!(admit(Some(proof), &row).unwrap());

                    let Coverage::Unresolved(clauses) = &mut groups[group].alternatives[0].coverage
                    else {
                        unreachable!();
                    };
                    clauses
                        .iter_mut()
                        .find(|cut| cut.destination == destination)
                        .unwrap()
                        .sources
                        .values[0] = OpaqueSource::Value(roots[1 - branch]);
                    row.success = Lane::guarded(guard.clone(), Product::new(groups).unwrap());
                    assert!(admit(None, &row).is_ok());
                    assert!(
                        admit(Some(proof), &row).is_err(),
                        "a cut cannot borrow the other branch's source"
                    );
                }
            }
            Ok(())
        },
    );
    matched.unwrap();
    assert_eq!(seen, [true, true], "{candidate:#?}");
}

#[test]
fn authored_import_composes_dispatched_and_native_appends() {
    use crate::compiler_frontend::public_call_summary::typed::{
        FamilyPost, ObjectRef, Occurrence, TypedCallAllocationFacts, ValueSource,
        declaration::AllocationDeclaration,
        guard::{Guard, ProjectionCongruence},
    };

    let relay = lower_authored_relay(
        r#"
$export
append |rows ~{{I32}}, child {I32}|:
    ~rows.push(child)
;
"#,
        "append",
        r#"
@donor append

both_dispatched |rows ~{{I32}}, first {I32}, second {I32}|:
    append(~rows, first)
    append(~rows, second)
;

native_first |rows ~{{I32}}, first {I32}, second {I32}|:
    ~rows.push(first)
    append(~rows, second)
;

native_last |rows ~{{I32}}, first {I32}, second {I32}|:
    append(~rows, first)
    ~rows.push(second)
;
"#,
    );
    let (checker, indexes) = relay.indexed();
    for name in ["both_dispatched", "native_first", "native_last"] {
        let function = named_function(&checker, name);
        let index = &indexes[&function.id];
        let proof = index
            .authored
            .declaration()
            .unwrap_or_else(|| panic!("{name}: append witness"));
        let candidate = index
            .evaluate_canonical(&checker, function)
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
        let parameters = &checker.public_call_summaries[&function.id].parameters;
        let admit = |declaration: Option<&std::sync::Arc<AllocationDeclaration>>,
                     row: &TypedCallAllocationFacts| {
            CallAllocationAdmission::new(
                parameters,
                declaration,
                Some(row),
                Some((Some(0), false)),
                None,
            )
            .map(|admission| admission.has_transfer())
        };
        assert!(
            admit(Some(proof), &candidate)
                .unwrap_or_else(|error| panic!("{name}: {error:?}\n{proof:#?}\n{candidate:#?}"))
        );
        assert_eq!(candidate.success.structural_reach(), Some(true), "{name}");
        let member_formal = |source: &ValueSource| match source {
            ValueSource::Allocation(ObjectRef::Entry(port)) => {
                Some(port.parameter(&candidate.ports))
            }
            _ => None,
        };
        let congruence = ProjectionCongruence::new(&candidate.ports);
        let _: Result<(), std::convert::Infallible> = candidate.success.visit_compatible(
            &congruence,
            |_| Ok(None),
            |path, product| {
                let mut groups = product.components().to_vec();
                let mut edits = groups
                    .iter_mut()
                    .flat_map(|group| &mut group.alternatives)
                    .flat_map(|post| &mut post.families);
                let Some((_, FamilyPost::Extend(members))) = edits.next() else {
                    panic!("{name}: one additive edit for the entry family under {path:?}");
                };
                assert!(edits.next().is_none(), "{name}: duplicate family edit");
                for expected in [1, 2] {
                    assert!(
                        members.iter().any(|(value, occurrence)| {
                            member_formal(&value.source) == Some(expected)
                                && *occurrence == Occurrence::AtMostOnce
                        }),
                        "{name}: lost member from formal {expected} under {path:?}"
                    );
                }
                let (_, occurrence) = members
                    .iter_mut()
                    .find(|(value, _)| member_formal(&value.source) == Some(1))
                    .expect("the first inserted member is witnessed");
                *occurrence = Occurrence::MaybeMany;
                let mut wrong = candidate.clone();
                wrong.success = Lane::guarded(
                    Guard::new(path.iter().copied()).unwrap(),
                    Product::new(groups).unwrap(),
                );
                assert!(admit(None, &wrong).is_ok());
                assert!(
                    admit(Some(proof), &wrong).is_err(),
                    "{name}: one earlier append cannot certify repeated insertion"
                );
                Ok(())
            },
        );
    }
}

#[test]
fn authored_import_rebases_opaque_results_and_effects_before_bottom() {
    use super::super::test_support::{build_sparse_index_for_test, for_each_post};
    use crate::compiler_frontend::analysis::borrow_checker::BorrowChecker;
    use crate::compiler_frontend::public_call_summary::FunctionReturnAliasSummary;
    use crate::compiler_frontend::public_call_summary::typed::{
        Coverage, OpaqueDestination, OpaqueSource, OutputPort, Post, ScalarSource, SupportId,
        TypedCallAllocationFacts, ValueRef, ValueSource,
    };
    use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;
    use std::collections::BTreeSet;

    let fixture = AuthoredImportFixture::new(
        r#"
$export
Pack = |item String, items {String}|
$export
provide |branch Bool, dst ~I32, left String, right String, spare String| -> Pack, Pack, String, I32!:
    ~dst = 17
    if branch:
        return Pack(left, {left}), Pack(right, {right}), spare
    ;
    return Pack(right, {right}), Pack(left, {left}), spare
;
"#,
    );
    let donor = &fixture.donor;
    // The stable ABI carries Pack's layout without requiring the borrow
    // exporter's local allocation strategy to name its nominal identity.
    let mut checker = BorrowChecker::new(
        &donor.hir,
        &donor.hir.type_environment,
        &donor.packages,
        &donor.paths,
        &donor.strings,
    );
    let indexes = build_sparse_index_for_test(&mut checker).expect("authored provider index");
    let provider = named_function(&checker, "provide");
    let index = &indexes[&provider.id];
    let mut summary = checker.public_call_summaries[&provider.id].clone();
    let proof = index
        .authored
        .declaration()
        .expect("HIR-authored provider declaration");
    let candidate = index
        .evaluate_canonical(&checker, provider)
        .expect("exact provider extraction");
    assert_eq!(candidate.error, Lane::Bottom);
    assert!(!candidate.permissions.is_empty());
    let mut opaque = 0;
    for_each_post(&candidate.success, |post| {
        opaque += post.coverage.clauses().len()
    });
    assert_eq!(opaque, 4, "{candidate:#?}");
    summary.allocation_declaration = Some(proof.clone());
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(candidate));

    let relay = ResultFixture(fixture.lower_relay(
        provider.id,
        summary,
        r#"
@donor Pack, provide
relay |branch Bool, prefix ~Bool, dst ~I32, spare String, right String, left String| -> Pack, Pack, String, I32!:
    ~prefix = true
    a, b, c = provide(branch, ~dst, left, right, spare) catch:
        return! 1
    ;
    return a, b, c
;

projected |branch Bool, dst ~I32, spare String, right String, left String| -> String, {String}, String, I32!:
    a, b, c = provide(branch, ~dst, left, right, spare) catch:
        return! 1
    ;
    return a.item, b.items, c
;

loop_carried |branch Bool, holder ~Pack, dst ~I32, left String, right String, spare String| -> String, I32!:
    again ~= 0
    loop again < 1:
        a, b, c = provide(branch, ~dst, left, right, spare) catch:
            return! 1
        ;
        ~holder.item = a.item
        ~again = 1
    ;
    return holder.item
;
"#,
    ));
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let proof = index
        .authored
        .declaration()
        .expect("HIR-authored import relay");
    let parameters = &checker.public_call_summaries[&function.id].parameters;
    let candidate = index
        .evaluate_canonical(&checker, function)
        .expect("exact imported relay extraction");
    let admit = |row: &TypedCallAllocationFacts| {
        CallAllocationAdmission::new(
            parameters,
            Some(proof),
            Some(row),
            Some((Some(3), true)),
            None,
        )
        .map(|admission| admission.has_transfer())
    };
    let can_deliver_unsealed = |row: &TypedCallAllocationFacts| {
        CallAllocationAdmission::new(parameters, None, Some(row), Some((Some(3), true)), None)
            .is_ok()
    };
    assert!(
        admit(&candidate).unwrap_or_else(|error| panic!("{error:?}\n{proof:#?}\n{candidate:#?}"))
    );
    assert_eq!(candidate.error, Lane::Bottom);
    for formal in [1, 2] {
        assert!(
            candidate.permissions.iter().any(|required| {
                required
                    .target
                    .roots()
                    .iter()
                    .any(|root| root.parameter(&candidate.ports) == formal)
            }),
            "lost executed authority for formal {formal}"
        );
    }

    let (support, alternatives) = proof.boundary[0]
        .iter()
        .filter_map(|component| {
            let witnesses: Vec<_> = component
                .alternatives
                .iter()
                .filter(|witness| {
                    witness.post.coverage.clauses().len() == 2
                        && witness
                            .post
                            .results
                            .iter()
                            .all(|(_, value)| value.access.restriction.is_none())
                })
                .collect();
            (!witnesses.is_empty()).then_some((component.supports[0], witnesses))
        })
        .next()
        .expect("one coupled result component");
    let [first, second] = alternatives.as_slice() else {
        panic!("{alternatives:#?}");
    };
    let spare = PortId(
        candidate
            .ports
            .iter()
            .position(
                |port| matches!(port, EntryPort::Value { parameter: 3, path } if path.is_empty()),
            )
            .expect("unrelated same-typed reachable entry") as u32,
    );
    let replace = |support: SupportId, post: Post| {
        Lane::Returning(
            Product::new(vec![Component {
                support,
                alternatives: vec![post],
            }])
            .unwrap(),
        )
    };
    let under_selected_condition =
        |post| Lane::compose_supports(vec![first.condition.clone(), replace(support, post)]);
    let mut wrong = candidate.clone();
    wrong.success = under_selected_condition(first.post.clone());
    assert!(
        admit(&wrong).unwrap(),
        "the selected legal witness is independently deliverable"
    );
    let mut sibling = first.post.clone();
    let Coverage::Unresolved(clauses) = &mut sibling.coverage else {
        unreachable!();
    };
    assert_eq!(
        clauses[0].destination,
        OpaqueDestination::Location(OutputPort::Result(0))
    );
    clauses[0].sources.values = vec![OpaqueSource::Value(spare)];
    wrong.success = under_selected_condition(sibling);
    assert!(can_deliver_unsealed(&wrong));
    assert!(
        admit(&wrong).is_err(),
        "unrelated same-typed source must not become a cut root"
    );

    let mut mixed = first.post.clone();
    let Coverage::Unresolved(clauses) = &mut mixed.coverage else {
        unreachable!();
    };
    clauses[1] = second.post.coverage.clauses()[1].clone();
    wrong.success = under_selected_condition(mixed);
    assert!(can_deliver_unsealed(&wrong));
    assert!(
        admit(&wrong).is_err(),
        "the two opaque results must select the same witness"
    );

    wrong.success = candidate.success.clone();
    wrong.error = replace(
        proof.result_supports[&(true, 0)],
        Post {
            results: vec![(
                0,
                ValueRef {
                    source: ValueSource::Scalar(ScalarSource::Independent),
                    access: Default::default(),
                    dependencies: Vec::new(),
                },
            )],
            ..Default::default()
        },
    );
    assert!(can_deliver_unsealed(&wrong));
    assert!(
        admit(&wrong).is_err(),
        "the provider's bottom edge cannot reach the relay catch"
    );

    let function = named_function(&checker, "projected");
    let index = &indexes[&function.id];
    let proof = index
        .authored
        .declaration()
        .expect("projected authored cut");
    let candidate = index
        .evaluate_canonical(&checker, function)
        .expect("projected imported row");
    let parameters = &checker.public_call_summaries[&function.id].parameters;
    assert!(
        CallAllocationAdmission::new(
            parameters,
            Some(proof),
            Some(&candidate),
            Some((Some(3), true)),
            None,
        )
        .unwrap_or_else(|error| panic!("{error:?}\n{proof:#?}\n{candidate:#?}"))
        .has_transfer()
    );
    let mut roots = [
        std::collections::BTreeSet::new(),
        std::collections::BTreeSet::new(),
    ];
    for_each_post(&candidate.success, |post| {
        for clause in post.coverage.clauses() {
            let OpaqueDestination::Location(OutputPort::Result(slot @ (0 | 1))) =
                clause.destination
            else {
                continue;
            };
            let [OpaqueSource::Value(port)] = clause.sources.values.as_slice() else {
                panic!("one exact source survives the projected cut: {clause:#?}");
            };
            roots[slot].insert(port.parameter(&candidate.ports));
        }
    });
    assert_eq!(
        roots,
        [
            std::collections::BTreeSet::from([3, 4]),
            std::collections::BTreeSet::from([3, 4])
        ]
    );

    let function = named_function(&checker, "loop_carried");
    let index = &indexes[&function.id];
    assert!(!index.transfer.recurring.is_empty());
    let proof = index
        .authored
        .declaration()
        .expect("loop-carried authored cuts");
    let candidate = index
        .evaluate_canonical(&checker, function)
        .expect("loop-carried imported row");
    let parameters = &checker.public_call_summaries[&function.id].parameters;
    assert!(
        CallAllocationAdmission::new(
            parameters,
            Some(proof),
            Some(&candidate),
            Some((Some(1), true)),
            None,
        )
        .unwrap_or_else(|error| panic!("{error:?}\n{proof:#?}\n{candidate:#?}"))
        .has_transfer()
    );
    let mut roots = BTreeSet::new();
    for_each_post(&candidate.success, |post| {
        for clause in post.coverage.clauses() {
            if clause.destination == OpaqueDestination::Location(OutputPort::Result(0)) {
                let [OpaqueSource::Value(port)] = clause.sources.values.as_slice() else {
                    panic!("the reaching store must keep one source per cut: {clause:#?}");
                };
                roots.insert(port.parameter(&candidate.ports));
            }
        }
    });
    assert_eq!(roots, BTreeSet::from([3, 4]));
}

#[test]
fn authored_opaque_scalar_result_does_not_admit_an_exact_entry_value() {
    use super::super::test_support::build_sparse_index_for_test;
    use crate::compiler_frontend::public_call_summary::FunctionReturnAliasSummary;
    use crate::compiler_frontend::public_call_summary::typed::{
        Coverage, OpaqueClause, OpaqueDestination, OpaqueSource, OpaqueSources, OutputPort, Post,
        ScalarSource, SupportId, TypedCallAllocationFacts, ValueRef, ValueSource,
        declaration::{AllocationDeclaration, BoundaryComponent, BoundaryWitness},
    };
    use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;
    use std::sync::Arc;

    let fixture =
        AuthoredImportFixture::new("$export\nopaque |input I32| -> I32:\n    return input\n;\n");
    let mut donor_checker = ResultFixture::checker_for(&fixture.donor);
    build_sparse_index_for_test(&mut donor_checker).unwrap();
    let donor = named_function(&donor_checker, "opaque");
    let mut summary = donor_checker.public_call_summaries[&donor.id].clone();
    let support = SupportId(0);
    let reach = Lane::Returning(Product::default());
    let lane = |post| {
        Lane::Returning(
            Product::new(vec![Component {
                support,
                alternatives: vec![post],
            }])
            .unwrap(),
        )
    };
    let ports = vec![EntryPort::Value {
        parameter: 0,
        path: Box::default(),
    }];
    let delivered = Post {
        coverage: Coverage::Unresolved(vec![OpaqueClause {
            destination: OpaqueDestination::Location(OutputPort::Result(0)),
            access: Default::default(),
            sources: OpaqueSources {
                values: vec![OpaqueSource::Value(PortId(0))],
                ..Default::default()
            },
        }]),
        ..Default::default()
    };
    summary.allocation_declaration = Some(Arc::new(AllocationDeclaration {
        ports: ports.clone().into(),
        port_supports: [support].into(),
        support_count: 1,
        result_supports: [((false, 0), support)].into(),
        outcome_reach: [reach.clone(), Lane::Bottom],
        boundary: [
            vec![BoundaryComponent {
                supports: Box::new([support]),
                alternatives: vec![BoundaryWitness {
                    condition: reach,
                    post: delivered.clone(),
                }],
            }],
            Vec::new(),
        ],
        ..Default::default()
    }));
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        ports,
        support_count: 1,
        success: lane(delivered),
        ..Default::default()
    }));
    let relay = ResultFixture(fixture.lower_relay(
        donor.id,
        summary,
        "@donor opaque\nrelay |input I32| -> I32:\n    return opaque(input)\n;\n",
    ));
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let proof = index
        .authored
        .declaration()
        .expect("authored scalar clause");
    let mut replay = index
        .evaluate_canonical(&checker, function)
        .expect("sealed scalar replay");
    let parameters = &checker.public_call_summaries[&function.id].parameters;
    let admit = |declaration: Option<&Arc<AllocationDeclaration>>,
                 row: &TypedCallAllocationFacts| {
        CallAllocationAdmission::new(
            parameters,
            declaration,
            Some(row),
            Some((Some(1), false)),
            None,
        )
        .map(|admission| admission.has_transfer())
    };
    assert!(admit(Some(proof), &replay).unwrap());
    let support = proof.result_supports[&(false, 0)];
    let source = replay
        .ports
        .iter()
        .position(|port| matches!(port, EntryPort::Value { parameter: 0, path } if path.is_empty()))
        .unwrap();
    replay.success = Lane::Returning(
        Product::new(vec![Component {
            support,
            alternatives: vec![Post {
                results: vec![(
                    0,
                    ValueRef {
                        source: ValueSource::Scalar(ScalarSource::EntryValue(PortId(
                            source as u32,
                        ))),
                        access: Default::default(),
                        dependencies: Vec::new(),
                    },
                )],
                ..Default::default()
            }],
        }])
        .unwrap(),
    );
    assert!(admit(None, &replay).is_ok());
    assert!(admit(Some(proof), &replay).is_err());
}

#[test]
fn authored_import_declines_a_result_tail_mutated_by_its_own_dispatch() {
    use super::super::index::AuthoredEvidence;
    use super::super::test_support::{entry_value_port, for_each_post};
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    use crate::compiler_frontend::instrumentation::AuthoredCounter;
    use crate::compiler_frontend::public_call_summary::typed::{ObjectRef, ValueSource};

    let relay = lower_authored_relay(
        r#"
$export
Item = |text String|
$export
Holder = |item Item|
$export
effect |holder ~Holder, marker String| -> Item:
    ~holder.item.text = marker
    return holder.item
;
"#,
        "effect",
        r#"
@donor Holder, effect
relay |holder ~Holder, marker String| -> String:
    item = effect(~holder, marker)
    return item.text
;
"#,
    );
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    reset_frontend_counters();
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    assert_eq!(index.authored, AuthoredEvidence::Unsupported);
    assert!(index.authored.declaration().is_none());
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    assert!(
        frontend_counter_test_values(&[FrontendCounter::BorrowAuthored(
            AuthoredCounter::DispatchResultMutatedTail,
        )])[0]
            > 0
    );
    let facts = index.evaluate_canonical(&checker, function).unwrap();
    let abi = &checker.public_call_summaries[&function.id].parameters;
    assert!(
        CallAllocationAdmission::new(abi, None, Some(&facts), Some((Some(1), false)), None)
            .unwrap()
            .has_transfer()
    );
    let marker = entry_value_port(&facts.ports, 1, &[]).unwrap();
    let mut returned = false;
    for_each_post(&facts.success, |post| {
        for (slot, value) in &post.results {
            assert_eq!(*slot, 0);
            assert_eq!(
                value.source,
                ValueSource::Allocation(ObjectRef::Entry(marker))
            );
            returned = true;
        }
    });
    assert!(returned);
}

#[test]
fn authored_import_declines_a_result_tail_mutated_by_a_peer_support() {
    check_imported_result_tail_with_edit(true, false, false);
}

#[test]
fn authored_import_keeps_a_result_tail_disjoint_from_a_peer_support() {
    for same_witness in [false, true] {
        check_imported_result_tail_with_edit(false, true, same_witness);
    }
}

#[test]
fn authored_import_declines_unproved_access_of_a_disjoint_result_tail() {
    for same_witness in [false, true] {
        check_imported_result_tail_with_edit(false, false, same_witness);
    }
}

fn check_imported_result_tail_with_edit(overlaps: bool, scalar_result: bool, same_witness: bool) {
    use super::super::index::AuthoredEvidence;
    use super::super::test_support::{
        build_sparse_index_for_test, entry_value_port, for_each_post,
    };
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    use crate::compiler_frontend::instrumentation::AuthoredCounter;
    use crate::compiler_frontend::public_call_summary::FunctionReturnAliasSummary;
    use crate::compiler_frontend::public_call_summary::typed::{
        CellPort, CellPost, ObjectRef, Permission, Post, ScalarSource, SupportId,
        TypedCallAllocationFacts, ValueRef, ValueSource,
        declaration::{AllocationDeclaration, BoundaryComponent, BoundaryWitness},
    };
    use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;
    use std::sync::Arc;

    let edited = if overlaps { "text" } else { "spare" };
    let result_type = if scalar_result { "I32" } else { "String" };
    let aliasing_access = !overlaps && !scalar_result;
    let fixture = AuthoredImportFixture::new(&format!(
        r#"
$export
Item = |text {result_type}, spare String|
$export
Holder = |item Item|
$export
effect |holder ~Holder, marker String| -> Item:
    ~holder.item.{edited} = marker
    return holder.item
;
"#,
    ));
    let mut donor_checker = ResultFixture::checker_for(&fixture.donor);
    build_sparse_index_for_test(&mut donor_checker).unwrap();
    let donor = named_function(&donor_checker, "effect");
    let mut summary = donor_checker.public_call_summaries[&donor.id].clone();
    let result = SupportId(0);
    let edit = if same_witness { result } else { SupportId(1) };
    let support_count = if same_witness { 1 } else { 2 };
    let item_field = CallField::Field(0);
    let text_field = CallField::Field(0);
    let edited_field = if overlaps {
        text_field
    } else {
        CallField::Field(1)
    };
    let (holder, marker) = (PortId(0), PortId(1));
    let ports = vec![
        EntryPort::Value {
            parameter: 0,
            path: Box::new([item_field]),
        },
        EntryPort::Value {
            parameter: 1,
            path: Box::default(),
        },
        // When the edit has a separate support, it owns the edge, not the entry value.
        EntryPort::Edge(holder, edited_field),
    ];
    let value = |port| ValueRef {
        source: ValueSource::Allocation(ObjectRef::Entry(port)),
        access: Default::default(),
        dependencies: Vec::new(),
    };
    let mut result_post = Post {
        results: vec![(0, value(holder))],
        ..Default::default()
    };
    let edit_post = Post {
        cells: vec![(
            CellPort::Edge(ObjectRef::Entry(holder), edited_field),
            CellPost::Replace(vec![Some(value(marker))]),
        )],
        ..Default::default()
    };
    let reach = Lane::Returning(Product::default());
    let posts = if same_witness {
        result_post.cells = edit_post.cells;
        vec![(result, result_post)]
    } else {
        vec![(result, result_post), (edit, edit_post)]
    };
    summary.allocation_declaration = Some(Arc::new(AllocationDeclaration {
        ports: ports.clone().into(),
        port_supports: [result, edit, edit].into(),
        support_count,
        result_supports: [((false, 0), result)].into(),
        outcome_reach: [reach.clone(), Lane::Bottom],
        boundary: [
            posts
                .iter()
                .map(|(support, post)| BoundaryComponent {
                    supports: Box::new([*support]),
                    alternatives: vec![BoundaryWitness {
                        condition: reach.clone(),
                        post: post.clone(),
                    }],
                })
                .collect(),
            Vec::new(),
        ],
        ..Default::default()
    }));
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        ports,
        support_count,
        success: Lane::Returning(
            Product::new(
                posts
                    .into_iter()
                    .map(|(support, post)| Component {
                        support,
                        alternatives: vec![post],
                    })
                    .collect(),
            )
            .unwrap(),
        ),
        ..Default::default()
    }));
    let relay = ResultFixture(fixture.lower_relay(
        donor.id,
        summary,
        &format!(
            r#"
@donor Holder, effect
relay |holder ~Holder, marker String| -> {result_type}:
    item = effect(~holder, marker)
    return item.text
;
"#,
        ),
    ));
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    reset_frontend_counters();
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    {
        let counts = frontend_counter_test_values(&[
            FrontendCounter::BorrowAuthored(AuthoredCounter::DispatchResultMutatedTail),
            FrontendCounter::BorrowAuthored(AuthoredCounter::DispatchResultTailAccess),
        ]);
        assert_eq!([counts[0] > 0, counts[1] > 0], [overlaps, aliasing_access]);
    }
    let declaration = index.authored.declaration();
    if overlaps || aliasing_access {
        assert_eq!(index.authored, AuthoredEvidence::Unsupported);
        assert!(declaration.is_none());
    } else {
        assert!(declaration.is_some(), "{:#?}", index.authored);
    }
    let facts = index.evaluate_canonical(&checker, function).unwrap();
    let abi = &checker.public_call_summaries[&function.id].parameters;
    assert!(
        CallAllocationAdmission::new(abi, declaration, Some(&facts), Some((Some(1), false)), None)
            .unwrap_or_else(|error| panic!(
                "{error:?}\nproof: {declaration:#?}\nreplay: {facts:#?}"
            ))
            .has_transfer()
    );
    let source = if overlaps {
        entry_value_port(&facts.ports, 1, &[])
    } else {
        entry_value_port(&facts.ports, 0, &[item_field, text_field])
    }
    .unwrap();
    let expected = if scalar_result {
        ValueSource::Scalar(ScalarSource::EntryValue(source))
    } else {
        value(source).source
    };
    let mut returned = false;
    for_each_post(&facts.success, |post| {
        for (slot, result) in &post.results {
            assert_eq!(*slot, 0);
            assert_eq!(result.source, expected);
            returned = true;
        }
    });
    assert!(returned);
    if aliasing_access {
        // The fallback above uses ordinary replay intentionally. Exercise
        // occurrence-aware export too: valid bottom authority enables that
        // mode without authorising any of the actual result witnesses.
        let declaration = Arc::new(AllocationDeclaration {
            ports: index.ports.clone().into_boxed_slice(),
            port_supports: index.port_supports.as_ref().into(),
            support_count: index.support_count,
            observations: index.observations.clone(),
            validation: index.validation.clone(),
            result_supports: index.result_supports.clone(),
            ..Default::default()
        });
        let mut authored = index.clone();
        authored.authored = SparseFunction::admit_produced_authored_declaration(
            &checker,
            function,
            declaration,
            None,
        )
        .unwrap();
        assert!(authored.authored.declaration().is_some());
        let replay = authored.evaluate_canonical(&checker, function).unwrap();
        let mut read_only = false;
        for_each_post(&replay.success, |post| {
            read_only |= post.results.iter().any(|(_, result)| {
                result.source == expected && result.access.restriction == Some(Permission::ReadOnly)
            });
        });
        assert!(
            read_only,
            "authored replay retains the restricted presentation"
        );
    }
}

fn weak_cell_import(
    fixture: &crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture,
) -> (
    crate::compiler_frontend::hir::ids::FunctionId,
    crate::compiler_frontend::public_call_summary::PublicCallSummary,
) {
    use super::super::test_support::build_sparse_index_for_test;
    use crate::compiler_frontend::public_call_summary::FunctionReturnAliasSummary;
    use crate::compiler_frontend::public_call_summary::typed::{
        CellPost, Post,
        guard::{Guard, ProjectionCongruence},
    };
    use std::sync::Arc;

    fn weaken(post: &mut Post) {
        for (_, edit) in &mut post.cells {
            if let CellPost::Replace(values) = edit {
                *edit = CellPost::WeakJoin(std::mem::take(values));
            }
        }
    }

    let mut checker = ResultFixture::checker_for(&fixture.donor);
    let indexes = build_sparse_index_for_test(&mut checker).unwrap();
    let donor = named_function(&checker, "weak_cell");
    let index = &indexes[&donor.id];
    let mut summary = checker.public_call_summaries[&donor.id].clone();
    let mut seal = (**index.authored.declaration().unwrap()).clone();
    for witness in seal.boundary[0]
        .iter_mut()
        .flat_map(|component| &mut component.alternatives)
    {
        weaken(&mut witness.post);
    }
    let mut delivered = index.evaluate_canonical(&checker, donor).unwrap();
    let congruence = ProjectionCongruence::new(&delivered.ports);
    let mut weak = Lane::Bottom;
    let _: Result<(), std::convert::Infallible> = delivered.success.visit_compatible(
        &congruence,
        |_| Ok(None),
        |path, product| {
            let mut components = product.components().to_vec();
            for post in components
                .iter_mut()
                .flat_map(|group| &mut group.alternatives)
            {
                weaken(post);
            }
            weak = weak.union(&Lane::guarded(
                Guard::new(path.iter().copied()).unwrap(),
                Product::new(components).unwrap(),
            ));
            Ok(())
        },
    );
    delivered.success = weak;
    summary.allocation_declaration = Some(Arc::new(seal));
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(delivered));
    (donor.id, summary)
}

#[test]
fn authored_import_weak_cell_join_keeps_the_earlier_dispatch_replacement() {
    use super::super::test_support::for_each_post;
    use crate::compiler_frontend::public_call_summary::typed::{
        CellPort, CellPost, ObjectRef, ValueSource,
        guard::{Guard, ProjectionCongruence},
    };
    use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;
    use std::collections::BTreeSet;
    use std::sync::Arc;

    let fixture = AuthoredImportFixture::new(
        r#"
$export
Holder = |item String|
$export
weak_cell |holder ~Holder, right String|:
    ~holder.item = right
;
"#,
    );
    let (donor, summary) = weak_cell_import(&fixture);

    let relay = ResultFixture(fixture.lower_relay(
        donor,
        summary,
        r#"
@donor Holder, weak_cell
replace |holder ~Holder, left String|:
    ~holder.item = left
;
relay |holder ~Holder, left String, right String| -> String, String:
    replace(~holder, left)
    weak_cell(~holder, right)
    return holder.item, holder.item
;
weak_only |holder ~Holder, right String|:
    weak_cell(~holder, right)
;
"#,
    ));
    let mut checker = relay.checker();
    let indexes = checker.build_public_call_summaries().unwrap();
    for name in ["relay", "weak_only"] {
        let function = named_function(&checker, name);
        let index = &indexes[&function.id];
        let proof = index
            .authored
            .declaration()
            .expect("weak edit with an exact predecessor");
        let replay = index
            .evaluate_canonical(&checker, function)
            .expect("weak cell effects replayed");
        let success_arity = if name == "relay" { 2 } else { 0 };
        let params = &checker.public_call_summaries[&function.id].parameters;
        let admit = |seal: Option<&Arc<_>>, candidate: &_| {
            CallAllocationAdmission::new(
                params,
                seal,
                Some(candidate),
                Some((Some(success_arity), false)),
                None,
            )
            .map(|admission| admission.has_transfer())
        };
        let mut loaded = BTreeSet::new();
        let mut found = false;
        for_each_post(&replay.success, |post| {
            if name == "relay" && !post.results.is_empty() {
                let [(0, left), (1, right)] = post.results.as_slice() else {
                    panic!("both loads belong to the same post: {post:?}");
                };
                assert_eq!(left, right);
            }
            for (slot, value) in &post.results {
                let ValueSource::Allocation(ObjectRef::Entry(port)) = value.source else {
                    panic!("unexpected loaded value on result {slot}: {value:?}");
                };
                loaded.insert(port.parameter(&replay.ports));
            }
            for (cell, edit) in &post.cells {
                let CellPort::Edge(ObjectRef::Entry(holder), CallField::Field(0)) = cell else {
                    continue;
                };
                if holder.parameter(&replay.ports) != 0 {
                    continue;
                }
                let (values, expected) = match edit {
                    CellPost::Replace(values) if name == "relay" => (values, &[1, 2][..]),
                    CellPost::WeakJoin(values) if name == "weak_only" => (values, &[1][..]),
                    _ => panic!("wrong edit strength for {name}: {edit:?}"),
                };
                let formals: BTreeSet<_> = values
                    .iter()
                    .flatten()
                    .map(|value| {
                        let ValueSource::Allocation(ObjectRef::Entry(port)) = value.source else {
                            panic!("expected an exact reaching cell value");
                        };
                        port.parameter(&replay.ports)
                    })
                    .collect();
                assert_eq!(formals, expected.iter().copied().collect());
                found = true;
            }
        });
        assert!(found, "{name}: {replay:#?}");
        assert!(
            admit(Some(proof), &replay)
                .unwrap_or_else(|error| { panic!("{name}: {error:?}\n{proof:#?}\n{replay:#?}") })
        );
        if name == "relay" {
            assert_eq!(loaded, BTreeSet::from([1, 2]));
            let opposite = [1, 2].map(|formal| {
                super::super::test_support::entry_value_port(&replay.ports, formal, &[]).unwrap()
            });
            let mut checked = false;
            let _: Result<(), std::convert::Infallible> = replay.success.visit_compatible(
                &ProjectionCongruence::new(&replay.ports),
                |_| Ok(None),
                |path, row| {
                    let mut groups = row.components().to_vec();
                    let Some(post) = groups
                        .iter_mut()
                        .flat_map(|group| &mut group.alternatives)
                        .find(|post| !post.results.is_empty())
                    else {
                        return Ok(());
                    };
                    let [(0, left), (1, right)] = post.results.as_mut_slice() else {
                        unreachable!()
                    };
                    let ValueSource::Allocation(ObjectRef::Entry(port)) = left.source else {
                        unreachable!()
                    };
                    let other = if port == opposite[0] {
                        opposite[1]
                    } else {
                        opposite[0]
                    };
                    assert!(
                        post.cells
                            .iter()
                            .any(|(_, edit)| matches!(edit, CellPost::Replace(_)))
                    );
                    right.source = ValueSource::Allocation(ObjectRef::Entry(other));
                    let mut crossed = replay.clone();
                    crossed.success = Lane::guarded(
                        Guard::new(path.iter().copied()).unwrap(),
                        Product::new(groups).unwrap(),
                    );
                    assert!(admit(None, &crossed).is_ok());
                    assert!(
                        admit(Some(proof), &crossed).is_err(),
                        "mixed repeated loads are not a stored row"
                    );
                    checked = true;
                    Ok(())
                },
            );
            assert!(checked);
            continue;
        }
        let mut strengthened = 0;
        let _: Result<(), std::convert::Infallible> = replay.success.visit_compatible(
            &ProjectionCongruence::new(&replay.ports),
            |_| Ok(None),
            |path, row| {
                let mut groups = row.components().to_vec();
                let mut changed = false;
                for post in groups.iter_mut().flat_map(|group| &mut group.alternatives) {
                    for (_, edit) in &mut post.cells {
                        if let CellPost::WeakJoin(values) = edit {
                            *edit = CellPost::Replace(std::mem::take(values));
                            changed = true;
                        }
                    }
                }
                if changed {
                    let mut replaced = replay.clone();
                    replaced.success = Lane::guarded(
                        Guard::new(path.iter().copied()).unwrap(),
                        Product::new(groups).unwrap(),
                    );
                    assert!(admit(None, &replaced).is_ok());
                    assert!(
                        admit(Some(proof), &replaced).is_err(),
                        "an entry weak edit cannot erase the predecessor"
                    );
                    strengthened += 1;
                }
                Ok(())
            },
        );
        assert!(strengthened > 0);
    }
}

fn weak_sibling_relay(ty: &str, callers: &str) -> ResultFixture {
    use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;

    let fixture = AuthoredImportFixture::new(&format!(
        r#"
$export
Holder = |item {ty}|
$export
Outer = |a Holder, b Holder|
$export
weak_cell |outer ~Outer, right {ty}|:
    ~outer.a.item = right
;
"#,
    ));
    let (donor, summary) = weak_cell_import(&fixture);
    ResultFixture(fixture.lower_relay(
        donor,
        summary,
        &format!(
            r#"
@donor Outer, weak_cell
replace |outer ~Outer, left {ty}|:
    ~outer.a.item = left
;
relay |outer ~Outer, left {ty}, right {ty}| -> {ty}, {ty}:
    replace(~outer, left)
    weak_cell(~outer, right)
    return outer.a.item, outer.b.item
;
{callers}
"#,
        ),
    ))
}

#[test]
fn authored_weak_cell_loads_share_the_selected_equal_sibling() {
    use super::super::test_support::entry_value_port;
    use crate::compiler_frontend::public_call_summary::typed::{
        CellPost, ScalarSource, ValueSource,
        guard::{Guard, IdentityKind, Predicate, ProjectionCongruence, Role},
    };
    use std::collections::BTreeSet;
    use std::convert::Infallible;

    let relay = weak_sibling_relay("I32", "");
    let mut checker = relay.checker();
    let indexes = checker.build_public_call_summaries().unwrap();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let proof = index
        .authored
        .declaration()
        .expect("selected sibling storage is frozen");
    let replay = index.evaluate_canonical(&checker, function).unwrap();
    let port = |formal, path: &[CallField]| entry_value_port(&replay.ports, formal, path).unwrap();
    let a = port(0, &[CallField::Field(0)]);
    let b = port(0, &[CallField::Field(1)]);
    let equal = Predicate::Equal(IdentityKind::Allocation, a.min(b), a.max(b));
    let congruence = ProjectionCongruence::new(&replay.ports);
    let shared = congruence.close(&[(equal, true)]).unwrap();
    let present = |test| match test {
        Predicate::Writable(_) => true,
        Predicate::Role(_, role) => role == Role::Slot,
        test => shared.meaning(test).unwrap_or(false),
    };
    let abi = &checker.public_call_summaries[&function.id].parameters;
    let admit = |declaration, candidate: &_| {
        CallAllocationAdmission::new(
            abi,
            declaration,
            Some(candidate),
            Some((Some(2), false)),
            None,
        )
        .map(|admission| admission.has_transfer())
    };
    let mut sources = BTreeSet::new();
    let _: Result<(), Infallible> = replay.success.visit_compatible(
        &congruence,
        |test| Ok(Some(present(test))),
        |path, product| {
            assert!(path.contains(&(equal, true)), "{path:?}");
            let guard = Guard::new(path.iter().copied()).unwrap();
            let mut candidate = replay.clone();
            candidate.permissions.retain(|requirement| {
                requirement
                    .guard
                    .literals()
                    .iter()
                    .all(|&(test, truth)| present(test) == truth)
            });
            candidate.success = Lane::guarded(guard.clone(), product.clone());
            assert!(admit(Some(proof), &candidate).unwrap());
            let mut groups = product.components().to_vec();
            for post in groups.iter_mut().flat_map(|group| &mut group.alternatives) {
                if post.results.is_empty() {
                    continue;
                }
                let [(0, left), (1, right)] = post.results.as_mut_slice() else {
                    panic!("loads from the equal sibling holders must be joint: {post:?}");
                };
                assert_eq!(left, right);
                assert!(
                    post.cells
                        .iter()
                        .any(|(_, edit)| matches!(edit, CellPost::Replace(_)))
                );
                let ValueSource::Scalar(ScalarSource::EntryValue(selected)) = left.source else {
                    panic!("expected a stored entry value: {left:?}");
                };
                let formal = selected.parameter(&replay.ports);
                sources.insert(formal);
                let other = if formal == 1 { 2 } else { 1 };
                right.source = ValueSource::Scalar(ScalarSource::EntryValue(port(other, &[])));
            }
            candidate.success = Lane::guarded(guard, Product::new(groups).unwrap());
            assert!(admit(None, &candidate).unwrap());
            assert!(
                admit(Some(proof), &candidate).is_err(),
                "one definite cell cannot cross its selections"
            );
            Ok(())
        },
    );
    assert_eq!(sources, BTreeSet::from([1, 2]), "{replay:#?}");
}

#[test]
fn authored_shared_guard_paths_clear_their_callers_in_both_orders() {
    use super::super::index::AuthoredEvidence;
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    use crate::compiler_frontend::instrumentation::AuthoredCounter;

    let fixture = weak_sibling_relay(
        "String",
        r#"
middle |outer ~Outer, left String, right String|:
    ignored_left, ignored_right = relay(~outer, left, right)
;
outermost |outer ~Outer, left String, right String|:
    middle(~outer, left, right)
;
"#,
    );
    let mut checker = fixture.checker();
    checker.build_public_call_summaries().unwrap();
    let functions =
        ["replace", "relay", "middle", "outermost"].map(|name| named_function(&checker, name));
    let positions = functions.map(|function| {
        checker
            .module
            .functions
            .iter()
            .position(|body| body.id == function.id)
            .unwrap()
    });
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    for schedule in [
        positions,
        [positions[3], positions[2], positions[1], positions[0]],
    ] {
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        reset_frontend_counters();
        let mut indexes = FxHashMap::default();
        SparseFunction::build_sparse_for(&checker, schedule, &mut indexes, true).unwrap();
        assert!(indexes[&functions[0].id].authored.declaration().is_some());
        for function in &functions[1..] {
            let index = &indexes[&function.id];
            assert_eq!(index.authored, AuthoredEvidence::Unsupported);
            assert!(index.authored.declaration().is_none());
            let summary = &checker.public_call_summaries[&function.id];
            assert!(summary.allocation_declaration.is_none());
            let replay = index.evaluate_canonical(&checker, function).unwrap();
            assert!(replay.success.can_return());
            assert_eq!(Some(&replay), summary.return_alias.facts());
        }
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        assert_eq!(
            frontend_counter_test_values(&[
                FrontendCounter::BorrowAuthored(AuthoredCounter::SharedGuardPaths),
                FrontendCounter::BorrowAuthored(AuthoredCounter::DispatchUnsupportedLocal),
            ]),
            [1, 2],
        );
    }
}
