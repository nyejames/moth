use super::super::index::SparseFunction;
use super::super::test_support::{
    ResultFixture, entry, facts, for_each_post, has_fresh_result, has_result_entry, named_function,
    result_objects, use_generated_call, with_results,
};
use super::{DemandKind, StructuralOutput};
use crate::compiler_frontend::public_call_summary::CallField;
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, EntryPort, ObjectRef, PortId, ScalarSource, ValueSource,
};
use rustc_hash::FxHashMap;
use std::collections::BTreeSet;

#[test]
fn production_entry_routes_do_not_query_reaching_writers() {
    use super::super::index::Snapshot;
    use super::{BorrowChecker, ResultSource};

    let fixture = ResultFixture::new(
        r#"
Cell = (items [I32])
relay {holder ~Cell, value [I32]  -> [I32]:
    ~holder.items = value
    return holder.items
}
"#,
    );
    let mut checker = fixture.checker();
    checker.public_call_summaries =
        BorrowChecker::seed_public_call_summaries(checker.module, &checker.diagnostics).unwrap();
    let relay = named_function(&checker, "relay");
    let snapshot = Snapshot::collect(&checker, relay).unwrap();
    assert!(snapshot.definitions.is_empty());
    let position = checker
        .module
        .functions
        .iter()
        .position(|function| function.id == relay.id)
        .unwrap();
    let mut indices = FxHashMap::default();
    SparseFunction::build_sparse_for(&checker, [position], &mut indices).unwrap();
    let index = &indices[&relay.id];
    assert_eq!(index.counts.writer_lookups, 0);
    assert_eq!(index.counts.writer_edges, 0);
    let field = [CallField::Field(0)];
    let result = &index.boundary_sources[&StructuralOutput::Result((false, 0))].0;
    assert_eq!(
        result[&[][..]],
        BTreeSet::from([
            ResultSource {
                parameter: 0,
                input: field.into(),
            },
            ResultSource {
                parameter: 1,
                input: Box::new([]),
            },
        ]),
    );
    let stores = &index.boundary_sources[&StructuralOutput::Store(0)].0;
    assert_eq!(
        stores[&field[..]],
        BTreeSet::from([ResultSource {
            parameter: 1,
            input: Box::new([]),
        }]),
    );
}

#[test]
fn mixed_variant_result_routes_common_and_payload_to_distinct_inputs() {
    use super::ResultSource;

    let fixture = ResultFixture::new(
        r#"
Envelope = (common [I32], : Ready = (payload [I32]))

make {common [I32], payload [I32] -> Envelope:
    return Envelope::Ready(common, payload)
}
"#,
    );
    let (checker, indices) = fixture.indexed();
    let function = named_function(&checker, "make");
    let sources = &indices[&function.id].boundary_sources[&StructuralOutput::Result((false, 0))].0;
    let common = [CallField::Field(0)];
    let payload = [CallField::Payload {
        variant: 0,
        field: 0,
    }];
    for (path, parameter) in [(&common[..], 0), (&payload[..], 1)] {
        assert_eq!(
            sources.get(path),
            Some(&BTreeSet::from([ResultSource {
                parameter,
                input: Box::new([]),
            }])),
            "{path:?}",
        );
    }
}

#[test]
fn repeated_observation_enrols_each_typed_place_in_the_same_support() {
    use super::{DemandBuilder, IndexedPlace, Snapshot};

    let fixture = ResultFixture::new(
        r#"relay {  -> I32:
    left ~= 0
    right ~= 0
    ~left = 1
    ~right = 2
    return left
}
"#,
    );
    let (checker, indices) = fixture.indexed();
    let relay = named_function(&checker, "relay");
    let snapshot = Snapshot::collect(&checker, relay).unwrap();
    let transfer = &indices[&relay.id].transfer;
    let [left, right] = snapshot.writes.as_slice() else {
        panic!("expected two distinct reaching writes");
    };
    let fields = FxHashMap::default();
    let mut routes = FxHashMap::default();
    let mut builder = DemandBuilder::new(
        &checker,
        &snapshot,
        &transfer.parameters,
        &fields,
        &indices,
        &mut routes,
        transfer,
    );
    let node = builder.supports.insert();
    let before = left.0;
    let use_site = snapshot.returns[0].0;
    for at in [before, use_site, use_site] {
        for &(_, target, _) in [left, right] {
            builder.demand_place(
                IndexedPlace {
                    local: target.root,
                    path: Box::new([]),
                },
                DemandKind::Value,
                node,
                at,
            );
        }
    }
    assert_eq!(builder.work.len(), 4, "once per typed place and use");
    builder.drain_demands();
    assert_eq!(
        builder.sites.get(&left.0).map(Vec::as_slice),
        Some(&[node][..])
    );
    assert_eq!(
        builder.sites.get(&right.0).map(Vec::as_slice),
        Some(&[node][..])
    );
}

#[test]
fn resultless_projected_write_through_call_result_keeps_descendant_provenance() {
    let fixture = ResultFixture::new(
        r#"Leaf = (value I32)
Source = (inner Leaf)
Target = (item Leaf)
borrow_dst {dst ~Target  -> Target:
    return dst
}
relay {dst ~Target, src Source :
    writer ~= borrow_dst(~dst)
    ~writer.item = src.inner
    return
}
top {dst ~Target, src Source  -> I32:
    relay(~dst, src)
    return dst.item.value
}
"#,
    );
    let (checker, indices) = fixture.indexed();
    let relay = named_function(&checker, "relay");
    let boundary = &indices[&relay.id].boundary_sources;
    assert!(
        boundary.contains_key(&StructuralOutput::Store(0)),
        "{boundary:?}"
    );
    fixture.with_results(|function, checker| {
        let top = facts(checker, function("top"));
        let path = [CallField::Field(0), CallField::Field(0)];
        let ObjectRef::Entry(source) = entry(top, 1, &path).expect("nested scalar source port")
        else {
            unreachable!()
        };
        let mut found = false;
        for_each_post(&top.success, |post| {
            found |= post.results.iter().any(|(slot, value)| {
                *slot == 0 && value.source == ValueSource::Scalar(ScalarSource::EntryValue(source))
            });
        });
        assert!(found, "{top:?}");
    });
}

#[test]
fn routing_only_holder_does_not_erase_exact_written_selector_guard() {
    use crate::compiler_frontend::public_call_summary::typed::guard::{IdentityKind, Predicate};

    let mut fixture = ResultFixture::new(
        r#"
Holder = (items [I32])

provider {spare [Holder] :
    unused = spare
}

plain {left ~Holder, right Holder, incoming [I32]  -> [I32]:
    ~left.items = incoming
    return right.items
}

routed {left ~Holder, right Holder, incoming [I32], spare [Holder]  -> [I32]:
    provider(spare)
    ~left.items = incoming
    return right.items
}
"#,
    );
    let mut checker = fixture.checker();
    checker.build_public_call_summaries().unwrap();
    let provider = named_function(&checker, "provider").id;
    let input = checker.public_call_summaries[&provider].clone();
    drop(checker);
    let identity = use_generated_call(&mut fixture, provider);
    fixture
        .0
        .hir
        .generated_call_summaries
        .insert(identity, input);

    let (checker, indices) = fixture.indexed();
    for name in ["plain", "routed"] {
        let function = named_function(&checker, name);
        let index = &indices[&function.id];
        let port = |parameter, path: &[CallField]| {
            index
                .ports
                .iter()
                .position(|port| {
                    matches!(port, EntryPort::Value { parameter: p, path: candidate }
                        if *p == parameter && candidate.as_ref() == path)
                })
                .map(|p| PortId(p as u32))
                .expect("entry value port")
        };
        let [left, right] = [port(0, &[]), port(1, &[])];
        assert_eq!(
            index.port_supports[left.0 as usize],
            index.port_supports[right.0 as usize]
        );
        let predicate =
            Predicate::Equal(IdentityKind::Allocation, left.min(right), left.max(right));
        if name == "routed" {
            let spare_holder = port(3, &[CallField::Elem]);
            assert!(
                index
                    .ports
                    .contains(&EntryPort::Edge(spare_holder, CallField::Field(0)))
            );
            assert!(index.envelope.contains_key(&(
                3,
                Box::<[CallField]>::from([CallField::Elem]),
                DemandKind::Route,
            )));
        }
        let guards: Vec<_> = index
            .observations
            .values()
            .flat_map(|entry| entry.identities.iter().copied())
            .collect();
        assert_eq!(guards, [predicate], "{name}");

        let facts = index.evaluate_canonical(&checker, function).unwrap();
        for (equal, (parameter, path)) in [
            (true, (2, &[][..])),
            (false, (1, &[CallField::Field(0)][..])),
        ] {
            let product = facts
                .success
                .for_presentation(|actual| {
                    assert_eq!(actual, predicate);
                    equal
                })
                .expect("both exact identity presentations can return");
            let source = entry(&facts, parameter, path).unwrap();
            let results: Vec<_> = product
                .components()
                .iter()
                .flat_map(|component| &component.alternatives)
                .flat_map(|post| result_objects(&facts, post, 0, &[]))
                .collect();
            assert_eq!(results, [source], "{name}, equal={equal}");
        }
    }
}

#[test]
fn local_cycle_saturates_the_named_child_below_a_collapsed_selector() {
    use super::{ResultSource, StructuralOutput};
    use std::collections::BTreeSet;

    let fixture = ResultFixture::new(
        r#"
Holder = (items [I32], sibling [I32])

even {again Bool, holders [Holder], fallback [I32]  -> [I32]:
    return odd(again, holders, fallback)
}

odd {again Bool, holders [Holder], fallback [I32]  -> [I32]:
    if again {
        return even(false, holders, fallback)
    }
    holder = holders.get(0) catch {
        return fallback
    }
    return holder.items
}
"#,
    );
    let (checker, indices) = fixture.indexed();
    let mut reverse = FxHashMap::default();
    SparseFunction::build_sparse_for(
        &checker,
        (0..checker.module.functions.len()).rev(),
        &mut reverse,
    )
    .unwrap();
    let named_child = [CallField::Elem, CallField::Field(0)];
    assert!(named_child[0].is_collapsed());
    let expected = BTreeSet::from([
        ResultSource {
            parameter: 1,
            input: named_child.into(),
        },
        ResultSource {
            parameter: 2,
            input: Box::new([]),
        },
    ]);
    for name in ["even", "odd"] {
        let function = named_function(&checker, name);
        let index = &indices[&function.id];
        assert!(
            index.same_canonical_schema(&reverse[&function.id]),
            "{name}"
        );
        let sources = &index.boundary_sources[&StructuralOutput::Result((false, 0))].0;
        assert_eq!(sources.len(), 1, "{name}");
        assert_eq!(sources.get(&[][..]), Some(&expected), "{name}");
        let routes: BTreeSet<_> = index
            .ports
            .iter()
            .filter_map(|port| match port {
                EntryPort::Value { parameter: 1, path } => Some(path.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(
            routes,
            BTreeSet::from([&[][..], &named_child[..1], &named_child[..]]),
            "{name}"
        );
    }
}

#[test]
fn recursive_relay_rebases_reaching_sources_at_each_dispatch() {
    let fixture = ResultFixture::new(
        r#"
first {steps I32, left [I32], right [I32]  -> [I32]:
    if steps <= 0 {
        return left
    }
    return second(steps - 1, left, right)
}
second {steps I32, left [I32], right [I32]  -> [I32]:
    return third(steps, right, left)
}
third {steps I32, left [I32], right [I32]  -> [I32]:
    return first(steps, left, right)
}
"#,
    );
    let mut checker = fixture.checker();
    let indexes = checker.build_public_call_summaries().unwrap();
    for name in ["first", "second", "third"] {
        let function = named_function(&checker, name);
        let index = &indexes[&function.id];
        let sources = &index.boundary_sources[&StructuralOutput::Result((false, 0))].0;
        let expected = BTreeSet::from_iter([1, 2].map(|parameter| super::ResultSource {
            parameter,
            input: Box::default(),
        }));
        assert_eq!(sources.get(&[][..]), Some(&expected), "{name}: {sources:?}");

        let canonical = facts(&checker, function.id);
        let mut witnessed = BTreeSet::new();
        for_each_post(&canonical.success, |post| {
            if post.results.is_empty() {
                return;
            }
            let [(0, value)] = post.results.as_slice() else {
                panic!("{name}: {post:?}");
            };
            let ValueSource::Allocation(ObjectRef::Entry(port)) = &value.source else {
                panic!("{name}: {value:?}");
            };
            assert!(value.access.restriction.is_none());
            assert!(value.access.derived_from.is_none());
            assert!(value.dependencies.is_empty());
            witnessed.insert(canonical.ports[port.0 as usize].clone());
        });
        assert_eq!(
            witnessed,
            BTreeSet::from([1, 2].map(|parameter| EntryPort::Value {
                parameter,
                path: Box::default(),
            })),
            "{name}"
        );

        let work = index.counts;
        assert!(work.index_builds > 1, "{name}: {work:?}");
        assert!(work.writer_lookups < 384, "{name}: {work:?}");
    }
}

#[test]
fn two_member_cycle_has_the_same_canonical_rows_in_both_worklist_orders() {
    use super::BorrowChecker;

    let fixture = ResultFixture::new(
        r#"
first {steps I32, left [I32], right [I32]  -> [I32]:
    if steps <= 0 {
        return left
    }
    return second(steps - 1, left, right)
}

second {steps I32, left [I32], right [I32]  -> [I32]:
    return first(steps, right, left)
}
"#,
    );
    let mut checker = fixture.checker();
    checker.public_call_summaries =
        BorrowChecker::seed_public_call_summaries(checker.module, &checker.diagnostics).unwrap();
    let [first, second] = ["first", "second"].map(|name| named_function(&checker, name));
    let [first_position, second_position] = [first, second].map(|function| {
        checker
            .module
            .functions
            .iter()
            .position(|entry| entry.id == function.id)
            .unwrap()
    });

    // Both members go into the cyclic queue in the supplied order. Reverse that
    // order without changing the lowered HIR.
    let mut forward = FxHashMap::default();
    let mut reverse = FxHashMap::default();
    SparseFunction::build_sparse_for(&checker, [first_position, second_position], &mut forward)
        .unwrap();
    SparseFunction::build_sparse_for(&checker, [second_position, first_position], &mut reverse)
        .unwrap();
    // Replay both indices against the same converged callee rows.
    checker.build_public_call_summaries().unwrap();
    for (function, callee) in [(first, second), (second, first)] {
        let forward = &forward[&function.id];
        let reverse = &reverse[&function.id];
        assert_eq!(forward.callees(), &[callee.id]);
        assert_eq!(reverse.callees(), &[callee.id]);
        assert!(!forward.dependencies_acyclic && !reverse.dependencies_acyclic);

        let forward_row = forward.evaluate_canonical(&checker, function).unwrap();
        let reverse_row = reverse.evaluate_canonical(&checker, function).unwrap();
        assert_eq!(forward_row, reverse_row, "{:?}", function.id);
        // One entry origin comes from the base case; the other requires the
        // swapped arguments to propagate around the cycle.
        assert!(has_result_entry(&forward_row, 0, &[], 1, &[]));
        assert!(has_result_entry(&forward_row, 0, &[], 2, &[]));

        assert_eq!(facts(&checker, function.id), &forward_row);
    }
}

#[test]
fn mixed_recursive_and_acyclic_rows_settle_in_either_schedule() {
    let fixture = ResultFixture::new(
        r#"
first {done Bool, left [I32], right [I32]  -> [I32]:
    if done {
        return right
    }
    return second(done, left, [1])
}

second {done Bool, left [I32], right [I32]  -> [I32]:
    if done {
        return left
    }
    return first(done, left, right)
}

identity {value [I32]  -> [I32]:
    return value
}

relay {value [I32]  -> [I32]:
    return identity(value)
}
"#,
    );
    let mut checker = fixture.checker();
    checker.build_public_call_summaries().unwrap();
    let functions =
        ["first", "second", "identity", "relay"].map(|name| named_function(&checker, name));
    let positions = functions.map(|function| {
        checker
            .module
            .functions
            .iter()
            .position(|entry| entry.id == function.id)
            .unwrap()
    });
    let mut forward = FxHashMap::default();
    let mut reverse = FxHashMap::default();
    SparseFunction::build_sparse_for(&checker, positions, &mut forward).unwrap();
    SparseFunction::build_sparse_for(&checker, positions.into_iter().rev(), &mut reverse).unwrap();
    for (position, function) in functions.into_iter().enumerate() {
        let first = &forward[&function.id];
        let second = &reverse[&function.id];
        assert!(first.same_canonical_schema(second), "{:?}", function.id);
        let canonical = facts(&checker, function.id);
        assert!(canonical.success.can_return());
        assert_eq!(
            &first.evaluate_canonical(&checker, function).unwrap(),
            canonical
        );
        assert_eq!(
            &second.evaluate_canonical(&checker, function).unwrap(),
            canonical
        );
        assert_eq!(first.dependencies_acyclic, position >= 2);
        assert_eq!(second.dependencies_acyclic, position >= 2);
    }
}

#[test]
fn recursive_effectful_relay_agrees_with_one_unrolled_step() {
    let fixture = ResultFixture::new(
        r#"
recursive {stop Bool, output ~I32, value String  -> String:
    if stop {
        ~output = 1
        return value
    }
    return recursive(true, ~output, value)
}

finish {output ~I32, value String  -> String:
    ~output = 1
    return value
}

unrolled {stop Bool, output ~I32, value String  -> String:
    if stop {
        ~output = 1
        return value
    }
    return finish(~output, value)
}
"#,
    );
    let mut checker = fixture.checker();
    let indexes = checker.build_public_call_summaries().unwrap();
    let recursive_function = named_function(&checker, "recursive");
    let unrolled_function = named_function(&checker, "unrolled");
    let recursive = &indexes[&recursive_function.id];
    let unrolled = &indexes[&unrolled_function.id];
    let replayed = recursive
        .evaluate_canonical(&checker, recursive_function)
        .unwrap();
    let unrolled_replay = unrolled
        .evaluate_canonical(&checker, unrolled_function)
        .unwrap();
    assert_eq!(replayed, unrolled_replay);
    let ObjectRef::Entry(source) = entry(&replayed, 2, &[]).expect("result source port") else {
        unreachable!()
    };
    let mut wrote_output = false;
    for_each_post(&replayed.success, |post| {
        if post.results.iter().any(|(slot, value)| {
            *slot == 0 && value.source == ValueSource::Allocation(ObjectRef::Entry(source))
        }) {
            wrote_output |= post.cells.iter().any(|(cell, edit)| {
                let CellPort::Terminal(port) = cell else {
                    return false;
                };
                matches!(replayed.ports[port.0 as usize], EntryPort::Terminal(1))
                    && matches!(edit, CellPost::Replace(values) if matches!(
                        values.as_slice(),
                        [Some(value)] if value.source == ValueSource::Scalar(ScalarSource::Independent)
                    ))
            });
        }
    });
    assert!(wrote_output, "{replayed:#?}");
}

#[test]
fn local_dispatch_keeps_coupled_scalar_results_in_one_witness() {
    let fixture = ResultFixture::new(
        r#"
provider {take_left Bool, left I32, right I32  -> I32, I32:
    if take_left {
        return left, right
    }
    return right, 0
}

relay {take_left Bool, left I32, right I32  -> I32, I32:
    return provider(take_left, right, left)
}
"#,
    );
    fixture.with_results(|function, checker| {
        let canonical = facts(checker, function("relay"));
        let mut witnessed = BTreeSet::new();
        for_each_post(&canonical.success, |post| {
            if post.results.is_empty() {
                return;
            }
            let [(0, left), (1, right)] = post.results.as_slice() else {
                panic!("{post:?}");
            };
            witnessed.insert([left, right].map(|value| match &value.source {
                ValueSource::Scalar(ScalarSource::EntryValue(port)) => {
                    let EntryPort::Value { parameter, path } = &canonical.ports[port.0 as usize]
                    else {
                        panic!("{value:?}");
                    };
                    assert!(path.is_empty());
                    Some(*parameter)
                }
                ValueSource::Scalar(ScalarSource::Independent) => None,
                _ => panic!("{value:?}"),
            }));
        });
        assert_eq!(
            witnessed,
            BTreeSet::from([[Some(2), Some(1)], [Some(1), None]])
        );
    });
}

#[test]
fn dispatched_fresh_result_and_projected_store_share_one_retained_object() {
    use crate::compiler_frontend::public_call_summary::typed::ExportPort;

    let fixture = ResultFixture::new(
        r#"
Link = (items [I32])
Holder = (child Link)
build {items [I32]  -> Link:
    return Link(items)
}
relay {holder ~Holder, items [I32]  -> Link:
    fresh = build(items)
    ~holder.child = fresh
    return fresh
}
"#,
    );
    fixture.with_results(|function, checker| {
        let canonical = facts(checker, function("relay"));
        let holder = entry(canonical, 0, &[]).expect("holder port");
        let child = CellPort::Edge(holder, CallField::Field(0));
        let mut witnessed = false;
        for_each_post(&canonical.success, |post| {
            if post.results.is_empty() {
                return;
            }
            let [(0, result)] = post.results.as_slice() else {
                panic!("{post:#?}");
            };
            let ValueSource::Allocation(anchor @ ObjectRef::Exact(ExportPort::Result(_))) =
                &result.source
            else {
                panic!("the result must name an exact allocation: {post:#?}");
            };
            assert!(
                post.cells.iter().any(|(cell, edit)| {
                    cell == &child
                        && matches!(edit, CellPost::Replace(values) if matches!(
                            values.as_slice(),
                            [Some(value)] if value.source == ValueSource::Allocation(anchor.clone())
                        ))
                }),
                "the store must share the result anchor: {post:#?}"
            );
            assert_eq!(
                post.retained
                    .iter()
                    .filter(|(object, _)| object == anchor)
                    .count(),
                1
            );
            witnessed = true;
        });
        assert!(witnessed, "{canonical:#?}");
    });
}

#[test]
fn sparse_supports_couple_shared_control_without_merging_independent_diamonds() {
    let source = r#"
LeftHolder = (items [I32])
RightHolder = (items [I32])

shared_choice {left ~LeftHolder, right ~RightHolder, take Bool :
    if take {
        ~left.items = [1]
        ~right.items = [2]
    }
}

independent_choices {left ~LeftHolder, right ~RightHolder, take_left Bool, take_right Bool :
    if take_left {
        ~left.items = [1]
    }
    if take_right {
        ~right.items = [2]
    }
}
"#;
    let fixture = ResultFixture::new(source);
    let (checker, indices) = fixture.indexed();
    for (name, expected_supports) in [("shared_choice", 1), ("independent_choices", 2)] {
        let index = &indices[&named_function(&checker, name).id];
        let cell_supports: std::collections::BTreeSet<_> = index
            .ports
            .iter()
            .zip(index.port_supports.iter())
            .filter_map(|(port, support)| matches!(port, EntryPort::Edge(..)).then_some(*support))
            .collect();
        assert_eq!(cell_supports, index.conditional_supports, "{name}");
        assert_eq!(cell_supports.len(), expected_supports, "{name}");
    }
}

#[test]
fn sparse_collection_get_preserves_the_selected_tail_and_receiver() {
    let source = r#"
Item = (item [I32], count I32)

read_item {items [Item]  -> [I32]:
    selected = items.get(0) catch {
        return [0]
    }
    return selected.item
}

read_count {items [Item]  -> I32:
    selected = items.get(0) catch {
        return 0
    }
    return selected.count
}
"#;
    let fixture = ResultFixture::new(source);
    let (checker, indices) = fixture.indexed();
    for (name, field) in [("read_item", 0), ("read_count", 1)] {
        let index = &indices[&named_function(&checker, name).id];
        let path = |field| [CallField::Elem, CallField::Field(field)];
        let value = |expected: &[CallField]| {
            index.ports.iter().position(|port| {
                matches!(port, EntryPort::Value { parameter: 0, path } if path.as_ref() == expected)
            })
        };
        let selected = value(&path(field)).expect("selected member path");
        let receiver = value(&[]).expect("receiver loan root");
        assert!(value(&path(1 - field)).is_none());
        assert_eq!(index.port_supports[selected], index.port_supports[receiver]);
    }
}

#[test]
fn sparse_ordinary_call_results_preserve_a_selected_path_through_actuals() {
    let source = r#"
Saved = (item I32, count I32)
Envelope = (saved Saved)

relay {saved Saved  -> Saved:
    return saved
}

unwrap_saved {wrapped Envelope  -> Saved:
    return wrapped.saved
}

read_item {saved Saved  -> I32:
    forwarded = relay(saved)
    return forwarded.item
}

read_count {wrapped Envelope  -> I32:
    forwarded = unwrap_saved(wrapped)
    return forwarded.count
}
"#;
    let fixture = ResultFixture::new(source);
    let mut checker = fixture.checker();
    let indexes = checker.build_public_call_summaries().unwrap();
    let field = CallField::Field;
    for (name, selected, sibling) in [
        ("read_item", &[field(0)][..], &[field(1)][..]),
        (
            "read_count",
            &[field(0), field(1)][..],
            &[field(0), field(0)][..],
        ),
    ] {
        let function = named_function(&checker, name);
        let index = &indexes[&function.id];
        let ports = &index.ports;
        let has_path = |expected: &[CallField]| {
            ports.iter().any(|port| {
            matches!(port, EntryPort::Value { parameter: 0, path } if path.as_ref() == expected)
        })
        };
        assert!(has_path(selected), "{name}");
        assert!(!has_path(sibling), "{name}");
        let canonical = facts(&checker, function.id);
        let mut witnessed = false;
        for_each_post(&canonical.success, |post| {
            if post.results.is_empty() {
                return;
            }
            let [(0, value)] = post.results.as_slice() else {
                panic!("{name}: {post:?}");
            };
            let ValueSource::Scalar(ScalarSource::EntryValue(port)) = &value.source else {
                panic!("{name}: {value:?}");
            };
            assert!(
                matches!(&canonical.ports[port.0 as usize], EntryPort::Value { parameter: 0, path } if path.as_ref() == selected),
                "{name}"
            );
            witnessed = true;
        });
        assert!(witnessed, "{name}: {canonical:#?}");
    }
}

#[test]
fn sparse_selected_results_follow_fresh_constructor_fields_to_the_right_actual() {
    let source = r#"
Saved = (item I32, count I32)
Envelope = (saved Saved, spare Saved)

wrap {saved Saved, spare Saved  -> Envelope:
    return Envelope(saved, spare)
}

relay {saved Saved, spare Saved  -> Envelope:
    forwarded = wrap(saved, spare)
    return forwarded
}

read_item {saved Saved, spare Saved  -> I32:
    forwarded = wrap(saved, spare)
    return forwarded.saved.item
}

read_count {saved Saved, spare Saved  -> I32:
    forwarded = relay(saved, spare)
    return forwarded.spare.count
}
"#;
    let fixture = ResultFixture::new(source);
    let (checker, indexes) = fixture.indexed();
    for (name, parameter, selector) in [("read_item", 0, 0), ("read_count", 1, 1)] {
        let function = named_function(&checker, name);
        let projected: Vec<_> = indexes[&function.id]
            .ports
            .iter()
            .filter_map(|port| match port {
                EntryPort::Value { parameter, path } if !path.is_empty() => {
                    Some((*parameter, path.as_ref()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            projected,
            [(parameter, &[CallField::Field(selector)][..])],
            "{name}"
        );
    }
}

#[test]
fn nested_actual_parameter_paths_substitute_without_root_widening() {
    with_results(
        r#"
Pair = (left [I32], right [I32])
Outer = (pair Pair)

make_pair {left [I32], right [I32]  -> Pair:
    return Pair(left, right)
}

forward {outer Outer  -> Pair:
    return make_pair(outer.pair.left, outer.pair.right)
}
"#,
        |function, checker| {
            let a = &[CallField::Field(0), CallField::Field(0)];
            let b = &[CallField::Field(0), CallField::Field(1)];
            let forwarded = facts(checker, function("forward"));
            assert!(has_result_entry(forwarded, 0, &[CallField::Field(0)], 0, a));
            assert!(has_result_entry(forwarded, 0, &[CallField::Field(1)], 0, b));
        },
    );
}

#[test]
fn only_projected_writes_reachable_from_a_result_change_its_sources() {
    with_results(
        r#"
Link = (items [I32])
Outer = (link Link)

unreturned_scratch {incoming [I32]  -> Link:
    child ~= [0]
    scratch ~= Link(child)
    ~scratch.items = incoming
    return Link(child)
}

retained_holder {incoming [I32]  -> Link:
    holder ~= Link([0])
    scratch ~= Outer(holder)
    ~scratch.link.items = incoming
    return holder
}
"#,
        |function, checker| {
            let items = [CallField::Field(0)];
            let scratch = facts(checker, function("unreturned_scratch"));
            assert!(has_fresh_result(scratch, 0, &items));
            assert!(!has_result_entry(scratch, 0, &items, 0, &[]));
            let retained = facts(checker, function("retained_holder"));
            assert!(has_result_entry(retained, 0, &items, 0, &[]));
        },
    );
}

#[test]
fn optional_wrap_keeps_only_the_proven_payload_provenance() {
    let retained = include_str!(
        "../../../../../../tests/cases/runtime_call_opaque_option_retained_result_rejected/input/@entry.moth"
    );
    let fresh = include_str!(
        "../../../../../../tests/cases/runtime_call_opaque_option_fresh_result/input/@entry.moth"
    );
    let items = [CallField::Field(0)];
    let payload = [CallField::Payload {
        variant: 1,
        field: 0,
    }];
    with_results(retained, |function, checker| {
        let facts = facts(checker, function("wrap_option"));
        assert!(has_result_entry(facts, 0, &items, 0, &payload));
        assert!(has_fresh_result(facts, 0, &items));
    });
    with_results(fresh, |function, checker| {
        let facts = facts(checker, function("fresh_wrap_option"));
        assert!(has_fresh_result(facts, 0, &items));
        assert!(!has_result_entry(facts, 0, &items, 0, &payload));
    });
}
