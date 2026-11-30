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
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::frontend_counters::{
    FrontendCounter, frontend_counter_test_values, reset_frontend_counters,
};
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, PortId,
    lane::{Component, Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{CallAllocationAdmission, CallField};
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt::Write as _;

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

#[test]
fn demanded_writer_frontier_ignores_independent_diamonds() {
    for width in [4, 8, 12, 16] {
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
        let summary = &checker.public_call_summaries[&relay.id];
        #[cfg(feature = "benchmark_counters")]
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
        #[cfg(feature = "benchmark_counters")]
        assert!(
            frontend_counter_test_values(&[FrontendCounter::BorrowAllocationFactorVisits])[0] <= 16,
            "unrelated diamonds cannot enter the admission proof"
        );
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
    #[cfg(feature = "benchmark_counters")]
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
    #[cfg(feature = "benchmark_counters")]
    assert!(
        frontend_counter_test_values(&[FrontendCounter::BorrowAllocationFactorVisits])[0] <= 32,
        "positive and mixed tuple admission must walk bounded factors",
    );
}

#[test]
fn independently_varying_stores_keep_one_binary_witness_group_per_diamond() {
    for width in [4, 8, 12, 16] {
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
        #[cfg(feature = "benchmark_counters")]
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
        #[cfg(feature = "benchmark_counters")]
        assert!(
            frontend_counter_test_values(&[FrontendCounter::BorrowAllocationFactorVisits])[0]
                <= 12 * width,
            "{width} independent witnesses must admit without a joint product"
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
