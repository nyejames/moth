use super::super::test_support::{
    ResultFixture, admit_local_allocation, build_sparse_index_for_test, entry_value_port,
    for_each_post, has_entry_cell_write, has_result_entry, named_function, use_generated_call,
    with_results,
};
use super::{
    CallContinuation, DefinitionSite, IndexCounts, IndexedSite, Input, ReachingDefinition,
    ReachingWriters, Snapshot, SparseFunction, SparseTransferIndex,
};
use crate::compiler_frontend::analysis::borrow_checker::BorrowChecker;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, HirMapOp};
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::ids::{BlockId, LocalId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::hir::utils::for_each_terminator_target;
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, EntryPort, ExportPort, FamilyPost, ObjectRef, OpaqueDestination,
    OpaqueSource, OutputPort, PortId, Post, ScalarSource, SupportId, TypedCallAllocationFacts,
    ValueRef, ValueSource,
    guard::{Guard, IdentityKind, Predicate, ProjectionCongruence, Role},
    lane::{Component, Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    CallField, CallParameterPath, FunctionReturnAliasSummary, PublicCallMutationEffect,
    PublicCallSummary, allocation_outcomes,
};
use crate::compiler_frontend::tests::hir_fixture_support::ImportedCallFixture;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::convert::Infallible;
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
    (writers, counts)
}

#[test]
fn a_unique_ordinary_entry_writer_needs_no_use_site_index() {
    let fixture = ResultFixture::new(
        r#"
relay {take Bool  -> I32:
    before ~= 7
    if take {
        return before
    }
    return before
}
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
gate {fail Bool  -> I32, Error!:
    if fail {
        return! Error("no result")
    }
    return 9
}

relay {fail Bool  -> I32:
    value ~= 0
    ~value = 1
    ~value = 2
    result = gate(fail) catch then value
    return value
}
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
relay {scores [String -> I32]  -> I32:
    present = scores.contains("key")
    if present {
        return scores.get("key") catch then 0
    }
    return 0
}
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
    for width in [1, 2, 4, 8, 12, 16] {
        let mut source = String::from("relay {seed I32");
        for i in 0..width {
            write!(source, ", b{i} Bool").unwrap();
        }
        source.push_str(" -> I32:\n    value = seed\n");
        for i in 0..width {
            writeln!(
                source,
                "    if b{i} {{\n        noise{i} ~= 0\n        ~noise{i} = {i}\n    }}"
            )
            .unwrap();
        }
        source.push_str("    return value\n}\n");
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
        let facts = replay(&checker, relay, &indexes[&relay.id], 1, false);
        assert!(facts.success.can_return());
        assert_eq!(facts.error, Lane::Bottom);
        let seed = entry_value_port(&facts.ports, 0, &[]).unwrap();
        let mut returned = false;
        for_each_post(&facts.success, |post| {
            for (slot, value) in &post.results {
                assert_eq!(*slot, 0);
                assert_eq!(
                    value.source,
                    ValueSource::Scalar(ScalarSource::EntryValue(seed))
                );
                returned = true;
            }
        });
        assert!(returned, "{width}: {facts:#?}");
    }
}

#[test]
fn branch_writers_feed_the_result_and_projected_store() {
    let fixture = ResultFixture::new(
        r#"
Cell = (item I32)
relay {take Bool, left I32, right I32, holder ~Cell  -> I32:
    chosen ~= 0
    if take {
        ~chosen = left
    else:
        ~chosen = right
    }
    ~holder.item = chosen
    return chosen
}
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
    assert!(index.counts.writer_lookups > 0);
    assert!(index.counts.writer_edges > 0);
    let facts = replay(&checker, relay, index, 1, false);
    let expected = [1, 2].map(|formal| entry_value_port(&facts.ports, formal, &[]).unwrap());
    let mut returned = BTreeSet::new();
    for_each_post(&facts.success, |post| {
        for (slot, value) in &post.results {
            assert_eq!(*slot, 0);
            for &source in scalar_entry_sources(&value.source) {
                assert!(
                    post.cells.iter().any(|(_, edit)| {
                        let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
                        values
                            .iter()
                            .flatten()
                            .any(|value| scalar_entry_sources(&value.source).contains(&source))
                    }),
                    "the projected store must include the returned source: {post:#?}"
                );
                returned.insert(source);
            }
        }
    });
    assert_eq!(returned, BTreeSet::from(expected), "{facts:#?}");
}

#[test]
fn independently_varying_stores_keep_one_transfer_support_per_diamond() {
    for width in [1, 2, 4, 8, 12, 16] {
        let mut source = String::new();
        let mut params = Vec::with_capacity(width);
        let mut body = String::new();
        for i in 0..width {
            writeln!(source, "Holder{i} = (field I32)").unwrap();
            params.push(format!(
                "choose{i} Bool, holder{i} ~Holder{i}, left{i} I32, right{i} I32"
            ));
            writeln!(
                body,
                "    if choose{i} {{\n        ~holder{i}.field = left{i}\n    else:\n        ~holder{i}.field = right{i}\n    }}"
            )
            .unwrap();
        }
        writeln!(source, "relay {{{} :\n{body}}}", params.join(", ")).unwrap();
        let fixture = ResultFixture::new(&source);
        let (checker, indices) = fixture.indexed();
        let relay = named_function(&checker, "relay");
        let index = &indices[&relay.id];
        let work = index.counts;
        let edges: usize = index.transfer.successors.values().map(Vec::len).sum();
        assert!(work.writer_edges <= 6 * width * edges, "{width}: {work:?}");
        let facts = replay(&checker, relay, index, 0, false);
        let product = facts
            .success
            .for_presentation(distinct_slot)
            .expect("slot presentation");
        assert_eq!(product.components().len(), width, "{width}: {product:#?}");
        for component in product.components() {
            let mut target = None;
            let mut sources = BTreeSet::new();
            for post in &component.alternatives {
                let [(cell, edit)] = post.cells.as_slice() else {
                    panic!("exactly one cell changes per support: {post:#?}");
                };
                assert_eq!(*target.get_or_insert(cell), cell);
                let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
                sources.extend(
                    values
                        .iter()
                        .flatten()
                        .flat_map(|value| scalar_entry_sources(&value.source).iter().copied()),
                );
            }
            assert_eq!(sources.len(), 2, "{width}: {component:#?}");
        }
    }
}

#[test]
fn reaching_writer_frontier_closes_a_loop_carried_writer() {
    let fixture = ResultFixture::new(
        r#"
relay {take Bool, value ~I32  -> I32:
    again ~= 0
    loop again < 1 {
        if take {
            ~value = 7
        }
        ~again = 1
    }
    return value
}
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
    let facts = replay(&checker, relay, index, 1, false);
    assert!(facts.success.can_return());
    assert_eq!(facts.error, Lane::Bottom);
}

#[test]
fn nested_store_reaches_both_branch_installed_holders() {
    let fixture = ResultFixture::new(
        r#"
Item = (text String)
Holder = (item Item)
relay {take Bool, holder ~Holder, left ~Item, right ~Item, marker String :
    if take {
        ~holder.item = left
    else:
        ~holder.item = right
    }
    ~holder.item.text = marker
}
"#,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 0, false);
    for holder in [2, 3] {
        assert!(
            has_entry_cell_write(&facts, (holder, &[CallField::Field(0)]), Some((4, &[]))),
            "{facts:#?}"
        );
    }
}

#[test]
fn loop_projected_store_reaches_the_relocated_holder() {
    let fixture = ResultFixture::new(
        r#"
Item = (text String)
Holder = (item Item)
relay {holder ~Holder, incoming ~Item, marker String :
    again ~= 0
    loop again < 1 {
        ~holder.item = incoming
        ~holder.item.text = marker
        ~again = 1
    }
}
"#,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 0, false);
    assert!(
        has_entry_cell_write(&facts, (1, &[CallField::Field(0)]), Some((2, &[]))),
        "{facts:#?}"
    );
}

#[test]
fn load_through_the_installed_readonly_holder_sees_the_nested_store() {
    let fixture = ResultFixture::new(
        r#"
Item = (text String)
Holder = (item Item)
relay {holder ~Holder, incoming Item, marker String  -> String, String:
    ~holder.item = incoming
    ~holder.item.text = marker
    return incoming.text, holder.item.text
}
"#,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 2, false);
    // The installed holder reads the replacement even if the read-only
    // formal itself is not exported as an exact writable entry cell.
    assert!(has_result_entry(&facts, 1, &[], 2, &[]), "{facts:#?}");
}

#[test]
fn pending_projected_replacement_reaches_across_the_backedge() {
    let fixture = ResultFixture::new(
        r#"
Item = (text String)
Holder = (item Item)
Outer = (inner Holder)
relay {outer ~Outer, incoming ~Item, marker String :
    again ~= 0
    loop again < 1 {
        ~outer.inner.item.text = marker
        ~outer.inner.item = incoming
        ~again = 1
    }
}
"#,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    // The first store's holder demand reaches the second, still-pending
    // projected writer through the backedge.
    let facts = replay(&checker, function, &indexes[&function.id], 0, false);
    let field = CallField::Field(0);
    assert!(
        has_entry_cell_write(&facts, (0, &[field, field]), Some((1, &[]))),
        "{facts:#?}"
    );
}

#[test]
fn sparse_canonical_schema_survives_block_renumbering() {
    let mut fixture = ResultFixture::new(
        "leaf {x I32  -> I32:\n    return x\n}\n\
         other {  -> I32:\n    return 0\n}\n",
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
LeftHolder = (items [I32])
RightHolder = (items [Bool])

independent {left ~LeftHolder, right ~RightHolder, a Bool, b Bool, xs [I32], ys [Bool]  -> [I32], [Bool]:
    if a {
        ~left.items = xs
    }
    if b {
        ~right.items = ys
    }
    return left.items, right.items
}

coupled {left ~LeftHolder, right ~RightHolder, a Bool, b Bool, xs [I32], ys [Bool]  -> [I32], [Bool]:
    if a {
        ~left.items = xs
        ~right.items = ys
    }
    return left.items, right.items
}

caller {left ~LeftHolder, right ~RightHolder, a Bool, b Bool, xs [I32], ys [Bool]  -> [I32], [Bool]:
    return independent(~left, ~right, a, b, xs, ys)
}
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
        SparseFunction::build_sparse_for(&checker, [position], &mut scoped).unwrap();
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
LeftHolder = (items [I32])
RightHolder = (items [I32])

pending {  -> I32:
    return pending()
}

choose {left ~LeftHolder, right ~RightHolder, take_left Bool, take_right Bool :
    if take_left {
        ~left.items = [1]
        result = pending()
    }
    if take_right {
        ~right.items = [2]
    }
}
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
recur {take Bool, value I32  -> I32:
    if take {
        return value
    }
    return recur(true, value)
}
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
ordinary {value I32  -> I32:
    return value
}

fallible {take Bool  -> I32, Error!:
    if take {
        return 1
    }
    return! Error("no result")
}

stop {  -> !:
    assert(false, "stop")
}

forward {take Bool  -> !:
    first = ordinary(0)
    value = fallible(take) catch then first
    stop()
}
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

fn replay(
    checker: &BorrowChecker<'_>,
    function: &HirFunction,
    index: &SparseFunction,
    success_slots: usize,
    error_slot: bool,
) -> TypedCallAllocationFacts {
    let facts = index.evaluate_canonical(checker, function).unwrap();
    let summary = &checker.public_call_summaries[&function.id];
    assert_eq!(
        allocation_outcomes(&function.return_contract),
        (Some(success_slots), error_slot),
    );
    let admission = admit_local_allocation(checker, function, &summary.parameters, &facts)
        .unwrap_or_else(|error| {
            panic!("replay must use the caller's typed layout: {error:?}\n{facts:#?}")
        });
    assert!(admission.has_transfer(), "{facts:#?}");
    facts
}

fn scalar_entry_sources(source: &ValueSource) -> &[PortId] {
    use crate::compiler_frontend::public_call_summary::typed::ScalarSourceBound;

    match source {
        ValueSource::Scalar(ScalarSource::EntryValue(port)) => std::slice::from_ref(port),
        ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Values(ports))) => ports,
        _ => panic!("expected an entry scalar source: {source:?}"),
    }
}

fn distinct_slot(test: Predicate) -> bool {
    match test {
        Predicate::Role(_, role) => role == Role::Slot,
        Predicate::Writable(_) => true,
        Predicate::Equal(..) | Predicate::DerivedFrom(..) => false,
    }
}

fn imported_donor_summary(
    fixture: &ImportedCallFixture,
    name: &str,
) -> (
    crate::compiler_frontend::hir::ids::FunctionId,
    PublicCallSummary,
) {
    let donor = &fixture.donor;
    // Replay without exact export identities so fresh records use routed families.
    let mut checker = BorrowChecker::new(
        &donor.hir,
        &donor.hir.type_environment,
        &donor.packages,
        &donor.paths,
        &donor.strings,
    );
    let indexes = build_sparse_index_for_test(&mut checker).unwrap();
    let function = named_function(&checker, name);
    let mut summary = checker.public_call_summaries[&function.id].clone();
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(
        indexes[&function.id]
            .evaluate_canonical(&checker, function)
            .unwrap(),
    ));
    (function.id, summary)
}

fn lower_imported_relay(donor_source: &str, donor_name: &str, relay_source: &str) -> ResultFixture {
    let fixture = ImportedCallFixture::new(donor_source);
    let (donor, summary) = imported_donor_summary(&fixture, donor_name);
    ResultFixture(fixture.lower_relay(donor, summary, relay_source))
}

fn lower_typed_relay(
    donor_source: &str,
    relay_source: &str,
    facts: TypedCallAllocationFacts,
    writes: bool,
) -> ResultFixture {
    lower_typed_relay_with(donor_source, relay_source, |_, _| facts, writes)
}

fn lower_typed_relay_with(
    donor_source: &str,
    relay_source: &str,
    facts: impl FnOnce(&BorrowChecker<'_>, &HirFunction) -> TypedCallAllocationFacts,
    writes: bool,
) -> ResultFixture {
    let fixture = ImportedCallFixture::new(donor_source);
    let checker = ResultFixture::checker_for(&fixture.donor);
    let effect = named_function(&checker, "effect");
    let mut summary =
        BorrowChecker::seed_public_call_summaries(checker.module, &checker.diagnostics)
            .unwrap()
            .remove(&effect.id)
            .unwrap();
    if writes {
        summary.parameters[0].mutation = PublicCallMutationEffect::Writes;
    }
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(facts(&checker, effect)));
    ResultFixture(fixture.lower_relay(effect.id, summary, relay_source))
}

fn single_post(post: Post) -> Product {
    Product::new(vec![Component {
        support: SupportId(0),
        alternatives: vec![post],
    }])
    .unwrap()
}

fn result_object(post: &Post, slot: usize) -> Option<&ObjectRef> {
    post.results
        .iter()
        .find_map(|(result, value)| match &value.source {
            ValueSource::Allocation(object) if *result == slot => Some(object),
            _ => None,
        })
}

fn result_field_entries(post: &Post, slot: usize) -> impl Iterator<Item = PortId> + '_ {
    let result = result_object(post, slot);
    post.cells
        .iter()
        .filter(move |(target, _)| {
            matches!(target, CellPort::Edge(holder, CallField::Field(0)) if Some(holder) == result)
        })
        .flat_map(|(_, edit)| {
            let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
            values.iter().flatten().filter_map(|value| match &value.source {
                ValueSource::Allocation(ObjectRef::Entry(port)) => Some(*port),
                _ => None,
            })
        })
}

#[test]
fn imported_result_uses_the_value_from_the_preceding_dispatch_store() {
    let relay = lower_imported_relay(
        r#"
$export
Pack = (item String)
$export
provide {item String  -> Pack:
    return Pack(item)
}
"#,
        "provide",
        r#"
@donor Pack, provide
Holder = (item String)

store {holder ~Holder, right String :
    ~holder.item = right
}

relay {holder ~Holder, right String  -> Pack:
    store(~holder, right)
    return provide(holder.item)
}
"#,
    );
    let mut checker = relay.checker();
    let indexes = checker.build_public_call_summaries().unwrap();
    let function = named_function(&checker, "relay");
    let candidate = replay(&checker, function, &indexes[&function.id], 1, false);

    let port = entry_value_port(&candidate.ports, 1, &[]).unwrap();
    let mut found = false;
    for_each_post(&candidate.success, |post| {
        if result_object(post, 0).is_some() {
            assert!(result_field_entries(post, 0).eq([port]), "{post:#?}");
            found = true;
        }
    });
    assert!(found, "{candidate:#?}");
}

#[test]
fn imported_store_through_one_sibling_only_updates_equal_holders() {
    let relay = lower_imported_relay(
        r#"
$export
Item = (text String)
$export
Holder = (item Item, other Item)
$export
store {holder ~Holder, marker String :
    ~holder.item.text = marker
}
"#,
        "store",
        "@donor Holder, store\nrelay {holder ~Holder, marker String  -> String:\n    store(~holder, marker)\n    return holder.other.text\n}\n",
    );
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 1, false);
    let first = CallField::Field(0);
    let second = CallField::Field(1);
    let port = |formal, path: &[CallField]| entry_value_port(&facts.ports, formal, path).unwrap();
    let left = port(0, &[first]);
    let right = port(0, &[second]);
    let stale = port(0, &[second, first]);
    let marker = port(1, &[]);
    let equal = Predicate::Equal(IdentityKind::Allocation, left.min(right), left.max(right));
    let congruence = ProjectionCongruence::new(&facts.ports);
    for (same, expected) in [(true, marker), (false, stale)] {
        let basis = congruence.close(&[(equal, same)]).unwrap();
        let mut seen = false;
        facts
            .success
            .visit_compatible(
                &congruence,
                |test| {
                    Ok::<_, Infallible>(Some(
                        basis.meaning(test).unwrap_or_else(|| distinct_slot(test)),
                    ))
                },
                |path, product| {
                    assert!(path.contains(&(equal, same)), "{path:?}");
                    for (slot, value) in product
                        .components()
                        .iter()
                        .flat_map(|group| &group.alternatives)
                        .flat_map(|post| &post.results)
                    {
                        assert_eq!(*slot, 0);
                        assert_eq!(
                            value.source,
                            ValueSource::Allocation(ObjectRef::Entry(expected))
                        );
                        seen = true;
                    }
                    Ok(())
                },
            )
            .unwrap();
        assert!(seen, "equal={same}: {facts:#?}");
    }
}

#[test]
fn imported_result_loads_a_descendant_of_the_dispatched_replacement() {
    let relay = lower_imported_relay(
        r#"
$export
Pack = (item String)
$export
provide {item String  -> Pack:
    return Pack(item)
}
"#,
        "provide",
        r#"
@donor Pack, provide
Item = (text String)
Holder = (item Item)
store {holder ~Holder, replacement Item :
    ~holder.item = replacement
}
relay {holder ~Holder, replacement Item  -> Pack:
    store(~holder, replacement)
    return provide(holder.item.text)
}
"#,
    );
    let mut checker = relay.checker();
    let indexes = checker.build_public_call_summaries().unwrap();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 1, false);
    let new = entry_value_port(&facts.ports, 1, &[CallField::Field(0)]).unwrap();
    let mut checked = false;
    for_each_post(&facts.success, |post| {
        if result_object(post, 0).is_some() {
            assert!(result_field_entries(post, 0).eq([new]), "{post:#?}");
            checked = true;
        }
    });
    assert!(checked, "{facts:#?}");
}

fn assert_independent_scalar_result(facts: &TypedCallAllocationFacts) {
    let mut found = false;
    for_each_post(&facts.success, |post| {
        found |= post.results.iter().any(|(slot, value)| {
            *slot == 0 && value.source == ValueSource::Scalar(ScalarSource::Independent)
        });
    });
    assert!(found, "{facts:#?}");
}

#[test]
fn imported_retained_descendant_weak_join_reaches_the_result() {
    let field = CallField::Field(0);
    let fixture = lower_typed_relay_with(
        "$export\nItem = (text I32)\n$export\nHolder = (item Item)\n$export\neffect {holder ~Holder, marker I32 :\n    return\n}\n",
        "@donor Holder, effect\nrelay {holder ~Holder, marker I32  -> I32:\n    effect(~holder, marker)\n    return holder.item.text\n}\n",
        |checker, effect| {
            let holder = checker.local_types[&effect.params[0]];
            let item = field.type_child(holder, checker.type_environment).unwrap();
            let object = ObjectRef::Exact(ExportPort::Cell(CallParameterPath {
                index: 0,
                path: vec![field],
            }));
            TypedCallAllocationFacts {
                ports: vec![
                    EntryPort::Value {
                        parameter: 0,
                        path: Box::default(),
                    },
                    EntryPort::Edge(PortId(0), field),
                    EntryPort::Value {
                        parameter: 1,
                        path: Box::default(),
                    },
                ],
                support_count: 1,
                success: Lane::Returning(single_post(Post {
                    cells: vec![
                        (
                            CellPort::Edge(ObjectRef::Entry(PortId(0)), field),
                            CellPost::Replace(vec![Some(ValueRef {
                                source: ValueSource::Allocation(object.clone()),
                                access: Default::default(),
                                dependencies: Vec::new(),
                            })]),
                        ),
                        (
                            CellPort::Edge(object.clone(), field),
                            CellPost::WeakJoin(vec![Some(ValueRef {
                                source: ValueSource::Scalar(ScalarSource::EntryValue(PortId(2))),
                                access: Default::default(),
                                dependencies: Vec::new(),
                            })]),
                        ),
                    ],
                    retained: vec![(object, Some(checker.project_type(item).unwrap()))],
                    ..Default::default()
                })),
                ..Default::default()
            }
        },
        true,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 1, false);
    let marker = entry_value_port(&facts.ports, 1, &[]).expect("the supplied marker");
    let mut found = false;
    for_each_post(&facts.success, |post| {
        found |= post.results.iter().any(|(slot, value)| {
            *slot == 0 && value.source == ValueSource::Scalar(ScalarSource::EntryValue(marker))
        });
    });
    assert!(
        found,
        "the result must include the weakly written marker: {facts:#?}"
    );
}

#[test]
fn imported_store_with_a_fresh_replacement_operand_reaches_the_result() {
    let fixture = lower_imported_relay(
        r#"
$export
Item = (text I32)
$export
Holder = (item Item)
$export
replace {holder ~Holder, incoming Item :
    ~holder.item = incoming
}
"#,
        "replace",
        r#"
@donor Item, Holder, replace
relay {holder ~Holder  -> I32:
    replace(~holder, Item(7))
    return holder.item.text
}
"#,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 1, false);
    assert_independent_scalar_result(&facts);
}

#[test]
fn native_projected_store_targets_the_dispatched_replacement() {
    use crate::compiler_frontend::public_call_summary::typed::PermissionTarget;

    let relay = lower_imported_relay(
        r#"
$export
Item = (text String)
$export
Holder = (item Item)
$export
effect {holder ~Holder, incoming Item :
    ~holder.item = incoming
}
"#,
        "effect",
        r#"
@donor Item, Holder, effect
relay {holder ~Holder, incoming ~Item, marker String :
    effect(~holder, incoming)
    ~holder.item.text = marker
}
"#,
    );
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 0, false);
    let field = CallField::Field(0);
    let value = |formal, path: &[CallField]| entry_value_port(&facts.ports, formal, path).unwrap();
    let incoming = value(1, &[]);
    let detached = value(0, &[field]);
    let marker = ValueSource::Allocation(ObjectRef::Entry(value(2, &[])));
    let installed = CellPort::Edge(ObjectRef::Entry(incoming), field);
    let stale = CellPort::Edge(ObjectRef::Entry(detached), field);
    let permission = |holder| {
        PermissionTarget::Cell(PortId(
            facts
                .ports
                .iter()
                .position(|port| *port == EntryPort::Edge(holder, field))
                .expect("projected cell permission coordinate") as u32,
        ))
    };
    let exact = permission(incoming);
    let stale_permission = permission(detached);
    let congruence = ProjectionCongruence::new(&facts.ports);
    let mut selected = facts.permissions.iter().filter(|requirement| {
        requirement
            .guard
            .literals()
            .iter()
            .all(|&(test, truth)| distinct_slot(test) == truth)
            && requirement
                .prefix
                .as_ref()
                .is_none_or(|prefix| prefix.for_presentation(distinct_slot).is_some())
    });
    assert!(
        selected
            .clone()
            .any(|requirement| requirement.target == exact)
    );
    assert!(selected.all(|requirement| requirement.target != stale_permission));

    let mut checked = false;
    facts
        .success
        .visit_compatible(
            &congruence,
            |test| Ok::<_, Infallible>(Some(distinct_slot(test))),
            |_, product| {
                for (cell, edit) in product
                    .components()
                    .iter()
                    .flat_map(|group| &group.alternatives)
                    .flat_map(|post| &post.cells)
                {
                    assert_ne!(*cell, stale);
                    if *cell == installed {
                        let CellPost::Replace(values) = edit else {
                            panic!("native write to a selected holder is a replacement");
                        };
                        assert!(
                            matches!(values.as_slice(), [Some(value)] if value.source == marker)
                        );
                        checked = true;
                    }
                }
                Ok(())
            },
        )
        .unwrap();
    assert!(checked, "{facts:#?}");
}

#[test]
fn imported_result_keeps_branch_stores_paired_with_their_sources() {
    let relay = lower_imported_relay(
        r#"
$export
Pack = (item String)
$export
provide {item String  -> Pack:
    return Pack(item)
}
"#,
        "provide",
        r#"
@donor Pack, provide
Holder = (item String)

store {holder ~Holder, item String :
    ~holder.item = item
}

relay {holder ~Holder, left String, right String, choose Bool  -> Pack:
    if choose {
        store(~holder, left)
    else:
        store(~holder, right)
    }
    return provide(holder.item)
}
"#,
    );
    let mut checker = relay.checker();
    let indexes = checker.build_public_call_summaries().unwrap();
    let function = named_function(&checker, "relay");
    let candidate = replay(&checker, function, &indexes[&function.id], 1, false);

    let roots = [1, 2].map(|parameter| {
        entry_value_port(&candidate.ports, parameter, &[]).expect("each stored entry value")
    });
    let holder = entry_value_port(&candidate.ports, 0, &[]).unwrap();
    let written = CellPort::Edge(ObjectRef::Entry(holder), CallField::Field(0));
    let mut seen = [false; 2];
    for_each_post(&candidate.success, |post| {
        if result_object(post, 0).is_none() {
            return;
        }
        let mut sources = result_field_entries(post, 0);
        let root = sources
            .next()
            .expect("a routed result carries its field value");
        assert_eq!(
            sources.next(),
            None,
            "branch field sources cannot cross: {post:#?}"
        );
        let branch = roots.iter().position(|&expected| root == expected).unwrap();
        seen[branch] = true;
        assert!(
            post.cells.iter().any(|(target, edit)| {
                if *target != written {
                    return false;
                }
                let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
                values
                    .iter()
                    .flatten()
                    .any(|value| value.source == ValueSource::Allocation(ObjectRef::Entry(root)))
            }),
            "the result field must follow its matching store: {post:?}"
        );
    });
    assert_eq!(seen, [true, true], "{candidate:#?}");
}

#[test]
fn imported_and_native_appends_compose() {
    use crate::compiler_frontend::public_call_summary::typed::FamilyPost;

    let relay = lower_imported_relay(
        r#"
$export
append {rows ~[[I32]], child [I32] :
    ~rows.push(child)
}
"#,
        "append",
        r#"
@donor append

both_dispatched {rows ~[[I32]], first [I32], second [I32] :
    append(~rows, first)
    append(~rows, second)
}

native_first {rows ~[[I32]], first [I32], second [I32] :
    ~rows.push(first)
    append(~rows, second)
}

native_last {rows ~[[I32]], first [I32], second [I32] :
    append(~rows, first)
    ~rows.push(second)
}
"#,
    );
    let (checker, indexes) = relay.indexed();
    for name in ["both_dispatched", "native_first", "native_last"] {
        let function = named_function(&checker, name);
        let facts = replay(&checker, function, &indexes[&function.id], 0, false);
        assert_eq!(facts.success.structural_reach(), Some(true), "{name}");
        let product = facts
            .success
            .for_presentation(distinct_slot)
            .expect("slot presentation");
        let mut edits = product
            .components()
            .iter()
            .flat_map(|group| &group.alternatives)
            .flat_map(|post| &post.families);
        let Some((family, FamilyPost::Extend(members))) = edits.next() else {
            panic!("{name}: one additive edit for the entry family");
        };
        assert!(edits.next().is_none(), "{name}: duplicate family edit");
        assert_eq!(family.selector, CallField::Elem);
        assert_eq!(
            family.receiver,
            ObjectRef::Entry(entry_value_port(&facts.ports, 0, &[]).unwrap())
        );
        for formal in [1, 2] {
            let member = ObjectRef::Entry(entry_value_port(&facts.ports, formal, &[]).unwrap());
            assert!(
                members
                    .iter()
                    .any(|(value, _)| value.source == ValueSource::Allocation(member.clone())),
                "{name}: lost member from formal {formal}"
            );
        }
    }
}

#[test]
fn imported_routed_results_preserve_custody_and_bottom_error() {
    let relay = lower_imported_relay(
        r#"
$export
Pack = (item String, items [String])
$export
provide {branch Bool, dst ~I32, left String, right String, spare String  -> Pack, Pack, String, I32!:
    ~dst = 17
    if branch {
        return Pack(left, [left]), Pack(right, [right]), spare
    }
    return Pack(right, [right]), Pack(left, [left]), spare
}
"#,
        "provide",
        r#"
@donor Pack, provide
relay {branch Bool, prefix ~Bool, dst ~I32, spare String, right String, left String  -> Pack, Pack, String, I32!:
    ~prefix = true
    a, b, c = provide(branch, ~dst, left, right, spare) catch {
        return! 1
    }
    return a, b, c
}

projected {branch Bool, dst ~I32, spare String, right String, left String  -> String, [String], String, I32!:
    a, b, c = provide(branch, ~dst, left, right, spare) catch {
        return! 1
    }
    return a.item, b.items, c
}

loop_carried {branch Bool, holder ~Pack, dst ~I32, left String, right String, spare String  -> String, I32!:
    again ~= 0
    loop again < 1 {
        a, b, c = provide(branch, ~dst, left, right, spare) catch {
            return! 1
        }
        ~holder.item = a.item
        ~again = 1
    }
    return holder.item
}
"#,
    );
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 3, true);
    assert_eq!(facts.error, Lane::Bottom);
    for formal in [1, 2] {
        assert!(
            facts.permissions.iter().any(|requirement| {
                requirement
                    .target
                    .roots()
                    .iter()
                    .any(|root| root.parameter(&facts.ports) == formal)
            }),
            "lost executed authority for formal {formal}"
        );
    }
    assert!(has_result_entry(&facts, 2, &[], 3, &[]));

    let mut paired = BTreeSet::new();
    for_each_post(&facts.success, |post| {
        if result_object(post, 0).is_none() && result_object(post, 1).is_none() {
            return;
        }
        let source = |slot| {
            let mut entries = result_field_entries(post, slot);
            let port = entries
                .next()
                .expect("the returned record retains its entry payload");
            assert_eq!(
                entries.next(),
                None,
                "a branch must not take both inputs: {post:#?}"
            );
            port.parameter(&facts.ports)
        };
        paired.insert((source(0), source(1)));
    });
    assert_eq!(paired, BTreeSet::from([(4, 5), (5, 4)]), "{facts:#?}");

    let function = named_function(&checker, "projected");
    let candidate = replay(&checker, function, &indexes[&function.id], 3, true);
    assert_eq!(candidate.error, Lane::Bottom);
    let mut roots = [BTreeSet::new(), BTreeSet::new()];
    for_each_post(&candidate.success, |post| {
        if let Some(ObjectRef::Entry(port)) = result_object(post, 0) {
            roots[0].insert(port.parameter(&candidate.ports));
        }
        for (target, edit) in &post.families {
            if target.selector != CallField::Elem
                || Some(&target.receiver) != result_object(post, 1)
            {
                continue;
            }
            let (FamilyPost::Extend(members) | FamilyPost::ReplaceAll(members)) = edit;
            for (value, _) in members {
                if let ValueSource::Allocation(ObjectRef::Entry(port)) = value.source {
                    roots[1].insert(port.parameter(&candidate.ports));
                }
            }
        }
    });
    assert_eq!(roots, [BTreeSet::from([3, 4]), BTreeSet::from([3, 4])]);

    let function = named_function(&checker, "loop_carried");
    let index = &indexes[&function.id];
    assert!(!index.transfer.recurring.is_empty());
    let candidate = replay(&checker, function, index, 1, true);
    assert_eq!(candidate.error, Lane::Bottom);
    let mut roots = BTreeSet::new();
    for_each_post(&candidate.success, |post| {
        if let Some(ObjectRef::Entry(port)) = result_object(post, 0) {
            roots.insert(*port);
        }
    });
    // The loop may be skipped, in which case the original projected field survives.
    let value =
        |formal, path: &[CallField]| entry_value_port(&candidate.ports, formal, path).unwrap();
    assert_eq!(
        roots,
        BTreeSet::from([
            value(1, &[CallField::Field(0)]),
            value(3, &[]),
            value(4, &[])
        ])
    );
}

#[test]
fn imported_opaque_scalar_keeps_its_source_bound() {
    use crate::compiler_frontend::public_call_summary::typed::{
        Coverage, OpaqueClause, OpaqueSources, ScalarSourceBound,
    };

    let fixture = lower_typed_relay(
        "$export\neffect {input I32  -> I32:\n    return input\n}\n",
        "@donor effect\nrelay {input I32  -> I32:\n    return effect(input)\n}\n",
        TypedCallAllocationFacts {
            ports: vec![EntryPort::Value {
                parameter: 0,
                path: Box::default(),
            }],
            support_count: 1,
            success: Lane::Returning(single_post(Post {
                coverage: Coverage::Unresolved(vec![OpaqueClause {
                    destination: OpaqueDestination::Location(OutputPort::Result(0)),
                    access: Default::default(),
                    sources: OpaqueSources {
                        values: vec![OpaqueSource::Value(PortId(0))],
                        ..Default::default()
                    },
                }]),
                ..Default::default()
            })),
            ..Default::default()
        },
        false,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 1, false);
    let source = entry_value_port(&facts.ports, 0, &[]).unwrap();
    let mut inputs = BTreeSet::new();
    let mut independent = false;
    for_each_post(&facts.success, |post| {
        for (slot, value) in &post.results {
            assert_eq!(*slot, 0);
            match &value.source {
                ValueSource::Scalar(ScalarSource::Independent) => independent = true,
                ValueSource::Scalar(ScalarSource::EntryValue(port)) => {
                    inputs.insert(*port);
                }
                ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Values(ports))) => {
                    inputs.extend(ports.iter().copied());
                }
                _ => panic!("unbounded scalar alternative: {value:#?}"),
            }
        }
        for clause in post.coverage.clauses() {
            assert_eq!(
                clause.destination,
                OpaqueDestination::Location(OutputPort::Result(0))
            );
            assert_eq!(clause.sources.values, [OpaqueSource::Value(source)]);
            inputs.insert(source);
            independent = true;
        }
    });
    assert_eq!(inputs, BTreeSet::from([source]), "{facts:#?}");
    assert!(
        independent,
        "the result must not become identical to its input: {facts:#?}"
    );
}

#[test]
fn imported_result_tail_observes_its_dispatch_store() {
    let relay = lower_imported_relay(
        r#"
$export
Item = (text String)
$export
Holder = (item Item)
$export
effect {holder ~Holder, marker String  -> Item:
    ~holder.item.text = marker
    return holder.item
}
"#,
        "effect",
        r#"
@donor Holder, effect
relay {holder ~Holder, marker String  -> String:
    item = effect(~holder, marker)
    return item.text
}
"#,
    );
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 1, false);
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
fn imported_result_tail_observes_overlapping_but_not_disjoint_edits() {
    for (overlaps, scalar_result, same_support) in [
        (true, false, false),
        (false, true, false),
        (false, true, true),
        (false, false, false),
        (false, false, true),
    ] {
        check_imported_result_tail_with_edit(overlaps, scalar_result, same_support);
    }
}

fn check_imported_result_tail_with_edit(overlaps: bool, scalar_result: bool, same_support: bool) {
    use crate::compiler_frontend::public_call_summary::typed::ValueRef;

    let edited = if overlaps { "text" } else { "spare" };
    let result_type = if scalar_result { "I32" } else { "String" };
    let fixture = ImportedCallFixture::new(&format!(
        r#"
$export
Item = (text {result_type}, spare String)
$export
Holder = (item Item)
$export
effect {{holder ~Holder, marker String  -> Item:
    ~holder.item.{edited} = marker
    return holder.item
}}
"#,
    ));
    let mut donor_checker = ResultFixture::checker_for(&fixture.donor);
    build_sparse_index_for_test(&mut donor_checker).unwrap();
    let donor = named_function(&donor_checker, "effect");
    let mut summary = donor_checker.public_call_summaries[&donor.id].clone();
    let result = SupportId(0);
    let edit = if same_support { result } else { SupportId(1) };
    let support_count = if same_support { 1 } else { 2 };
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
    let posts = if same_support {
        result_post.cells = edit_post.cells;
        vec![(result, result_post)]
    } else {
        vec![(result, result_post), (edit, edit_post)]
    };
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
relay {{holder ~Holder, marker String  -> {result_type}:
    item = effect(~holder, marker)
    return item.text
}}
"#,
        ),
    ));
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 1, false);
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
}

fn weak_cell_import(
    fixture: &ImportedCallFixture,
) -> (
    crate::compiler_frontend::hir::ids::FunctionId,
    PublicCallSummary,
) {
    let mut checker = ResultFixture::checker_for(&fixture.donor);
    let indexes = build_sparse_index_for_test(&mut checker).unwrap();
    let donor = named_function(&checker, "weak_cell");
    let mut summary = checker.public_call_summaries[&donor.id].clone();
    let mut delivered = indexes[&donor.id]
        .evaluate_canonical(&checker, donor)
        .unwrap();

    fn weaken(post: &mut Post) {
        for (_, edit) in &mut post.cells {
            if let CellPost::Replace(values) = edit {
                *edit = CellPost::WeakJoin(std::mem::take(values));
            }
        }
    }

    let congruence = ProjectionCongruence::new(&delivered.ports);
    let mut weak = Lane::Bottom;
    let _: Result<(), Infallible> = delivered.success.visit_compatible(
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
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(delivered));
    (donor.id, summary)
}

#[test]
fn imported_weak_cell_join_keeps_the_earlier_replacement() {
    let fixture = ImportedCallFixture::new(
        r#"
$export
Holder = (item String)
$export
weak_cell {holder ~Holder, right String :
    ~holder.item = right
}
"#,
    );
    let (donor, summary) = weak_cell_import(&fixture);

    let relay = ResultFixture(fixture.lower_relay(
        donor,
        summary,
        r#"
@donor Holder, weak_cell
replace {holder ~Holder, left String :
    ~holder.item = left
}
relay {holder ~Holder, left String, right String  -> String, String:
    replace(~holder, left)
    weak_cell(~holder, right)
    return holder.item, holder.item
}
weak_only {holder ~Holder, right String :
    weak_cell(~holder, right)
}
"#,
    ));
    let mut checker = relay.checker();
    let indexes = checker.build_public_call_summaries().unwrap();
    for name in ["relay", "weak_only"] {
        let function = named_function(&checker, name);
        let success_arity = if name == "relay" { 2 } else { 0 };
        let replay = replay(
            &checker,
            function,
            &indexes[&function.id],
            success_arity,
            false,
        );
        let value =
            |formal, path: &[CallField]| entry_value_port(&replay.ports, formal, path).unwrap();
        let old = value(0, &[CallField::Field(0)]);
        let is_relay = name == "relay";
        let expected = if is_relay {
            [value(1, &[]), value(2, &[])]
        } else {
            [old, value(1, &[])]
        };
        let mut loaded = BTreeSet::new();
        let mut written = BTreeSet::new();
        for_each_post(&replay.success, |post| {
            if is_relay && !post.results.is_empty() {
                let [(0, left), (1, right)] = post.results.as_slice() else {
                    panic!("both loads belong to the same post: {post:?}");
                };
                assert_eq!(left, right);
            }
            for (slot, value) in &post.results {
                let ValueSource::Allocation(ObjectRef::Entry(port)) = value.source else {
                    panic!("unexpected loaded value on result {slot}: {value:?}");
                };
                loaded.insert(port);
            }
            for (cell, edit) in &post.cells {
                let CellPort::Edge(ObjectRef::Entry(holder), CallField::Field(0)) = cell else {
                    continue;
                };
                if holder.parameter(&replay.ports) != 0 {
                    continue;
                }
                let (values, preserves_old) = match edit {
                    CellPost::Replace(values) => (values, false),
                    CellPost::WeakJoin(values) if !is_relay => (values, true),
                    _ => panic!(
                        "the later weak write must not undo the relay's definite replacement: {edit:?}"
                    ),
                };
                let mut options: BTreeSet<_> = values
                    .iter()
                    .flatten()
                    .map(|value| {
                        let ValueSource::Allocation(ObjectRef::Entry(port)) = value.source else {
                            panic!("expected an exact reaching cell value");
                        };
                        port
                    })
                    .collect();
                // A complete replacement may encode the old cell as an explicit alternative.
                if preserves_old {
                    options.insert(old);
                }
                assert!(!options.is_empty(), "{post:#?}");
                if !is_relay {
                    assert_eq!(options, BTreeSet::from(expected), "{post:#?}");
                }
                if let Some((_, result)) = post.results.first() {
                    let ValueSource::Allocation(ObjectRef::Entry(port)) = result.source else {
                        unreachable!("the load is checked above");
                    };
                    assert!(options.contains(&port), "{post:#?}");
                }
                written.extend(options);
            }
        });
        assert_eq!(written, BTreeSet::from(expected), "{name}: {replay:#?}");
        if is_relay {
            // Conservative presentations with no published edit can preserve the old field.
            assert_eq!(
                loaded,
                BTreeSet::from([old, expected[0], expected[1]]),
                "{replay:#?}"
            );
        }
    }
}

fn weak_sibling_relay(ty: &str, callers: &str) -> ResultFixture {
    let fixture = ImportedCallFixture::new(&format!(
        r#"
$export
Holder = (item {ty})
$export
Outer = (a Holder, b Holder)
$export
weak_cell {{outer ~Outer, right {ty} :
    ~outer.a.item = right
}}
"#,
    ));
    let (donor, summary) = weak_cell_import(&fixture);
    ResultFixture(fixture.lower_relay(
        donor,
        summary,
        &format!(
            r#"
@donor Outer, weak_cell
replace {{outer ~Outer, left {ty} :
    ~outer.a.item = left
}}
relay {{outer ~Outer, left {ty}, right {ty}  -> {ty}, {ty}:
    replace(~outer, left)
    weak_cell(~outer, right)
    return outer.a.item, outer.b.item
}}
{callers}
"#,
        ),
    ))
}

#[test]
fn imported_weak_cell_loads_share_only_equal_siblings() {
    let relay = weak_sibling_relay("I32", "");
    let mut checker = relay.checker();
    let indexes = checker.build_public_call_summaries().unwrap();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 2, false);
    let port = |formal, path: &[CallField]| entry_value_port(&facts.ports, formal, path).unwrap();
    let a = port(0, &[CallField::Field(0)]);
    let b = port(0, &[CallField::Field(1)]);
    let stale = port(0, &[CallField::Field(1), CallField::Field(0)]);
    let equal = Predicate::Equal(IdentityKind::Allocation, a.min(b), a.max(b));
    let congruence = ProjectionCongruence::new(&facts.ports);
    for same in [true, false] {
        let basis = congruence.close(&[(equal, same)]).unwrap();
        let mut sources = BTreeSet::new();
        facts
            .success
            .visit_compatible(
                &congruence,
                |test| {
                    Ok::<_, Infallible>(Some(
                        basis.meaning(test).unwrap_or_else(|| distinct_slot(test)),
                    ))
                },
                |path, product| {
                    assert!(path.contains(&(equal, same)), "{path:?}");
                    let mut returned_right = false;
                    for post in product
                        .components()
                        .iter()
                        .flat_map(|group| &group.alternatives)
                    {
                        if same && !post.results.is_empty() {
                            let [(0, left), (1, right)] = post.results.as_slice() else {
                                panic!("equal sibling loads must be joint: {post:?}");
                            };
                            assert_eq!(left, right);
                            assert!(
                                post.cells
                                    .iter()
                                    .any(|(_, edit)| matches!(edit, CellPost::Replace(_)))
                            );
                        }
                        for (slot, value) in &post.results {
                            let ValueSource::Scalar(ScalarSource::EntryValue(selected)) =
                                value.source
                            else {
                                panic!("expected a reaching scalar: {value:?}");
                            };
                            if *slot == 0 {
                                sources.insert(selected.parameter(&facts.ports));
                            } else {
                                assert_eq!(*slot, 1);
                                if !same {
                                    assert_eq!(selected, stale);
                                }
                                returned_right = true;
                            }
                        }
                    }
                    assert!(returned_right, "{product:#?}");
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(sources, BTreeSet::from([1, 2]), "equal={same}: {facts:#?}");
    }
}

#[test]
fn shared_guard_transfers_are_independent_of_index_order() {
    let fixture = weak_sibling_relay(
        "String",
        r#"
middle {outer ~Outer, left String, right String :
    ignored_left, ignored_right = relay(~outer, left, right)
}
outermost {outer ~Outer, left String, right String :
    middle(~outer, left, right)
}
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
    for schedule in [
        positions,
        [positions[3], positions[2], positions[1], positions[0]],
    ] {
        let mut indexes = FxHashMap::default();
        SparseFunction::build_sparse_for(&checker, schedule, &mut indexes).unwrap();
        for (function, slots) in functions.iter().zip([0, 2, 0, 0]) {
            let facts = replay(&checker, function, &indexes[&function.id], slots, false);
            assert!(facts.success.can_return());
            assert_eq!(
                Some(&facts),
                checker.public_call_summaries[&function.id]
                    .return_alias
                    .facts()
            );
        }
    }
}

#[test]
fn imported_opaque_binding_keeps_its_incoming_wrapper_custody() {
    use crate::compiler_frontend::public_call_summary::typed::{
        Coverage, OpaqueClause, OpaqueSources,
    };

    let fixture = lower_typed_relay(
        "$export\neffect {dest ~I32, incoming ~I32 :\n    return\n}\n",
        "@donor effect\nrelay {dest ~I32, incoming ~I32  -> I32:\n    effect(~dest, ~incoming)\n    return dest\n}\n",
        TypedCallAllocationFacts {
            ports: vec![EntryPort::Wrapper(0), EntryPort::Wrapper(1)],
            support_count: 1,
            success: Lane::Returning(single_post(Post {
                coverage: Coverage::Unresolved(vec![OpaqueClause {
                    destination: OpaqueDestination::Location(OutputPort::Binding(
                        ObjectRef::Entry(PortId(0)),
                    )),
                    access: Default::default(),
                    sources: OpaqueSources {
                        links: vec![PortId(1)],
                        ..Default::default()
                    },
                }]),
                ..Default::default()
            })),
            ..Default::default()
        },
        true,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 1, false);
    let mut seen = false;
    for_each_post(&facts.success, |post| {
        for cut in post.coverage.clauses() {
            let OpaqueDestination::Location(OutputPort::Binding(ObjectRef::Entry(dest))) =
                cut.destination
            else {
                continue;
            };
            assert_eq!(facts.ports[dest.0 as usize], EntryPort::Wrapper(0));
            for &source in &cut.sources.links {
                match facts.ports[source.0 as usize] {
                    EntryPort::Wrapper(1) => seen = true,
                    EntryPort::Immediate(0 | 1) | EntryPort::Terminal(0 | 1) => {}
                    _ => panic!(
                        "the rebind may only preserve the destination or link the incoming wrapper: {cut:#?}"
                    ),
                }
            }
        }
    });
    assert!(seen, "{facts:#?}");
}

#[test]
fn imported_named_opaque_edits_keep_their_cell_and_family_targets() {
    use crate::compiler_frontend::public_call_summary::typed::{
        Coverage, FamilyPort, OpaqueClause, PathAccess, Permission, PermissionRequirement,
        PermissionTarget,
    };

    for (ty, definition, imports, selector) in [
        (
            "Holder",
            "$export
Holder = (field String)
",
            "Holder, effect",
            CallField::Field(0),
        ),
        ("[String]", "", "effect", CallField::Elem),
    ] {
        let clause_at = |port| {
            let receiver = ObjectRef::Entry(port);
            let output = if selector == CallField::Elem {
                OutputPort::Family(FamilyPort { receiver, selector })
            } else {
                OutputPort::Cell(CellPort::Edge(receiver, selector))
            };
            OpaqueClause {
                destination: OpaqueDestination::Location(output),
                access: PathAccess {
                    restriction: Some(Permission::ReadOnly),
                    ..Default::default()
                },
                sources: Default::default(),
            }
        };
        let fixture = lower_typed_relay(
            &format!(
                "{definition}$export
effect {{holder ~{ty} :
    return
}}
"
            ),
            &format!(
                "@donor {imports}
relay {{holder ~{ty} :
    effect(~holder)
}}
"
            ),
            TypedCallAllocationFacts {
                ports: vec![
                    EntryPort::Value {
                        parameter: 0,
                        path: Box::default(),
                    },
                    EntryPort::Edge(PortId(0), selector),
                ],
                support_count: 1,
                success: Lane::Returning(single_post(Post {
                    coverage: Coverage::Unresolved(vec![clause_at(PortId(0))]),
                    ..Default::default()
                })),
                permissions: vec![PermissionRequirement {
                    target: PermissionTarget::Cell(PortId(1)),
                    guard: Guard::default(),
                    prefix: None,
                }],
                ..Default::default()
            },
            true,
        );
        let (checker, indexes) = fixture.indexed();
        let function = named_function(&checker, "relay");
        let facts = replay(&checker, function, &indexes[&function.id], 0, false);
        let holder = entry_value_port(&facts.ports, 0, &[]).unwrap();
        let receiver = ObjectRef::Entry(holder);
        let is_readonly_backing = |value: &ValueRef| {
            value.access.restriction == Some(Permission::ReadOnly)
                && matches!(&value.source,
                    ValueSource::Allocation(ObjectRef::RoutedFamily(
                        ExportPort::Cell(CallParameterPath { index: 0, path }), _
                    )) if path.as_slice() == [selector])
        };
        let slot = facts
            .success
            .for_presentation(distinct_slot)
            .expect("slot presentation");
        let mut seen = false;
        let mut seen_text_family = false;
        for post in slot
            .components()
            .iter()
            .flat_map(|group| &group.alternatives)
        {
            for (target, edit) in &post.families {
                assert_eq!(target.selector, CallField::Elem);
                let FamilyPost::Extend(members) = edit else {
                    panic!("the unknown suffix must not replace the entire family");
                };
                if selector == CallField::Elem && target.receiver == receiver {
                    seen |= members.iter().any(|(value, _)| is_readonly_backing(value));
                } else {
                    assert!(matches!(&target.receiver,
                        ObjectRef::RoutedFamily(
                            ExportPort::Cell(CallParameterPath { index: 0, path }), _
                        ) if path.as_slice() == [selector]
                    ));
                    assert!(
                        !members.is_empty()
                            && members
                                .iter()
                                .all(|(member, _)| matches!(member.source, ValueSource::Scalar(_)))
                    );
                    seen_text_family = true;
                }
            }
            if selector == CallField::Elem {
                assert!(post.cells.is_empty(), "{post:#?}");
            } else {
                for (target, edit) in &post.cells {
                    assert_eq!(*target, CellPort::Edge(receiver.clone(), selector));
                    let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
                    seen |= values.iter().flatten().any(is_readonly_backing);
                }
            }
        }
        assert!(seen && seen_text_family, "{ty}: {facts:#?}");
        let mut selected = facts
            .permissions
            .iter()
            .filter(|requirement| requirement.for_presentation(distinct_slot))
            .peekable();
        assert!(selected.peek().is_some());
        assert!(selected.all(
            |requirement| matches!(requirement.target, PermissionTarget::Cell(port)
            if facts.ports[port.0 as usize] == EntryPort::Edge(holder, selector))
        ));
    }
}

#[test]
fn imported_slot_write_supplies_the_live_wrapper_load() {
    use crate::compiler_frontend::public_call_summary::typed::ValueRef;

    let slot = Guard::new([(Predicate::Role(PortId(0), Role::Slot), true)]).unwrap();
    let fixture = lower_typed_relay(
        "$export
effect {dest ~String, incoming String :
    return
}
",
        "@donor effect
relay {dest ~String, incoming String  -> String:
    effect(~dest, incoming)
    return dest
}
",
        TypedCallAllocationFacts {
            ports: vec![
                EntryPort::Wrapper(0),
                EntryPort::Value {
                    parameter: 1,
                    path: Box::default(),
                },
            ],
            support_count: 1,
            success: Lane::guarded(
                slot,
                single_post(Post {
                    cells: vec![(
                        CellPort::Slot(ObjectRef::Entry(PortId(0))),
                        CellPost::Replace(vec![Some(ValueRef {
                            source: ValueSource::Allocation(ObjectRef::Entry(PortId(1))),
                            access: Default::default(),
                            dependencies: Vec::new(),
                        })]),
                    )],
                    ..Default::default()
                }),
            ),
            ..Default::default()
        },
        true,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 1, false);
    let incoming = entry_value_port(&facts.ports, 1, &[]).unwrap();
    let product = facts
        .success
        .for_presentation(distinct_slot)
        .expect("slot presentation");
    let mut seen = false;
    for (slot, value) in product
        .components()
        .iter()
        .flat_map(|group| &group.alternatives)
        .flat_map(|post| &post.results)
    {
        assert_eq!(*slot, 0);
        assert_eq!(
            value.source,
            ValueSource::Allocation(ObjectRef::Entry(incoming))
        );
        seen = true;
    }
    assert!(seen, "{facts:#?}");
}

#[test]
fn imported_bottom_keeps_executed_permissions_but_stops_later_writes() {
    use crate::compiler_frontend::public_call_summary::typed::{
        PermissionRequirement, PermissionTarget,
    };

    let fixture = lower_typed_relay(
        "$export\neffect {during ~I32 :\n    return\n}\n",
        r#"
@donor effect
relay {before ~I32, during ~I32, after ~I32 :
    ~before = 7
    effect(~during)
    ~after = 9
}
"#,
        TypedCallAllocationFacts {
            ports: vec![EntryPort::Terminal(0)],
            support_count: 1,
            permissions: vec![PermissionRequirement {
                target: PermissionTarget::Cell(PortId(0)),
                guard: Guard::default(),
                prefix: None,
            }],
            ..Default::default()
        },
        true,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let facts = replay(&checker, function, &indexes[&function.id], 0, false);
    assert_eq!(facts.success, Lane::Bottom);
    assert_eq!(facts.error, Lane::Bottom);
    let executed: BTreeSet<_> = facts
        .permissions
        .iter()
        .filter(|requirement| requirement.for_presentation(distinct_slot))
        .flat_map(|requirement| requirement.target.roots())
        .map(|port| port.parameter(&facts.ports))
        .collect();
    assert_eq!(executed, BTreeSet::from([0, 1]), "{facts:#?}");
}
