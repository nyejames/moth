use super::super::index::{AuthoredEvidence, SparseFunction, check_authored_growth};
use super::super::test_support::{
    ResultFixture, entry, facts, for_each_post, has_fresh_result, has_result_entry, named_function,
    result_objects, use_generated_call, with_results,
};
use super::{DemandKind, StructuralOutput};
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, ObjectRef, PortId, ScalarSource, ValueSource,
};
use crate::compiler_frontend::public_call_summary::{
    CallField, FunctionReturnAliasSummary, validate_call_allocation_transition,
};
use rustc_hash::FxHashMap;
use std::collections::BTreeSet;

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn authored_census_distinguishes_not_applicable_from_unsupported() {
    use super::BorrowChecker;
    use crate::compiler_frontend::instrumentation::{
        AuthoredCounter, FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };

    let fixture = ResultFixture::new(
        "identity |value String| -> String:\n    return value\n;\n\
         independent || -> I32:\n    return 1\n;\n\
         unproved |value String| -> String:\n    seed = independent()\n    return value\n;\n",
    );
    let mut checker = fixture.checker();
    checker.public_call_summaries =
        BorrowChecker::seed_public_call_summaries(checker.module, &checker.diagnostics).unwrap();
    let functions =
        ["identity", "independent", "unproved"].map(|name| named_function(&checker, name).id);
    let positions = functions.map(|id| {
        checker
            .module
            .functions
            .iter()
            .position(|function| function.id == id)
            .unwrap()
    });
    let counters = [
        AuthoredCounter::Declaration,
        AuthoredCounter::LatticePending,
        AuthoredCounter::LatticeUnsupported,
        AuthoredCounter::LatticeNotApplicable,
        AuthoredCounter::DispatchNotApplicable,
    ]
    .map(FrontendCounter::BorrowAuthored);

    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    reset_frontend_counters();
    SparseFunction::build_sparse_for(&checker, positions, &mut FxHashMap::default(), false)
        .unwrap();
    assert_eq!(frontend_counter_test_values(&counters), [0, 0, 0, 0, 0]);

    let mut indices = FxHashMap::default();
    SparseFunction::build_sparse_for(&checker, positions, &mut indices, true).unwrap();
    assert!(indices[&functions[0]].authored.declaration().is_some());
    let independent = &indices[&functions[1]];
    assert!(independent.ports.is_empty());
    assert_eq!(independent.authored, AuthoredEvidence::NotApplicable);
    assert!(independent.authored.declaration().is_none());
    assert!(!indices[&functions[2]].ports.is_empty());
    assert_eq!(
        indices[&functions[2]].authored,
        AuthoredEvidence::Unsupported
    );
    assert!(indices[&functions[2]].authored.declaration().is_none());
    assert_eq!(frontend_counter_test_values(&counters), [1, 0, 1, 1, 1]);
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn authored_caller_never_expands_a_shared_provider_guard() {
    use super::EntryObservations;
    use crate::compiler_frontend::instrumentation::{
        AuthoredCounter, FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };
    use crate::compiler_frontend::public_call_summary::typed::{
        guard::Predicate, lane::stacked_guard_diamonds,
    };
    use std::sync::Arc;

    let fields = (0..32)
        .map(|field| format!("item_{field} String"))
        .collect::<Vec<_>>();
    let fixture = ResultFixture::new(&format!(
        "Wide = |{}|\n\
         provider |input Wide| -> String:\n    return input.item_0\n;\n\
         relay |input Wide| -> String:\n    return provider(input)\n;\n",
        fields.join(", "),
    ));
    let mut checker = fixture.checker();
    let mut indexes = checker.build_public_call_summaries().unwrap();
    let provider = named_function(&checker, "provider");
    let relay = named_function(&checker, "relay");
    let caller = checker
        .module
        .functions
        .iter()
        .position(|body| body.id == relay.id)
        .unwrap();
    let normal = indexes[&relay.id]
        .evaluate_canonical(&checker, relay)
        .unwrap();
    assert!(normal.success.can_return());
    assert!(indexes[&relay.id].authored.declaration().is_some());
    let ordinary = indexes[&provider.id]
        .authored
        .declaration()
        .unwrap()
        .clone();
    let owner = ordinary.result_supports[&(false, 0)];
    let counters = [
        AuthoredCounter::GuardPathDecisions,
        AuthoredCounter::DispatchGuardPaths,
        AuthoredCounter::SharedGuardPaths,
        AuthoredCounter::DispatchUnsupportedLocal,
    ]
    .map(FrontendCounter::BorrowAuthored);
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    for width in [4, 8, 12, 16] {
        let mut proof = (*ordinary).clone();
        let mut ports = proof.ports.into_vec();
        for field in 0..2 * width {
            let coordinate = EntryPort::Value {
                parameter: 0,
                path: Box::new([CallField::Field(field)]),
            };
            if !ports.contains(&coordinate) {
                ports.push(coordinate);
            }
        }
        proof.port_supports = proof
            .port_supports
            .iter()
            .copied()
            .chain(std::iter::repeat_n(
                owner,
                ports.len() - proof.port_supports.len(),
            ))
            .collect();
        proof.ports = ports.into_boxed_slice();
        let guard = stacked_guard_diamonds(width);
        proof.validation = Box::new([EntryObservations {
            wrappers: Vec::new(),
            identities: (0..2 * width)
                .map(|port| Predicate::Writable(PortId(port)))
                .collect(),
        }]);
        proof.outcome_reach[0] = guard.clone();
        for witness in proof.boundary[0]
            .iter_mut()
            .flat_map(|row| &mut row.alternatives)
        {
            witness.condition = guard.clone();
        }

        reset_frontend_counters();
        let mut contradictory = proof.clone();
        contradictory.port_supports = Arc::from([]);
        let failure = SparseFunction::admit_produced_authored_declaration(
            &checker,
            provider,
            Arc::new(contradictory),
            None,
        )
        .expect_err("sharing cannot mask a malformed coordinate table");
        assert!(
            failure
                .infrastructure()
                .unwrap()
                .message
                .ends_with("invalid declared allocation coordinates")
        );
        assert_eq!(frontend_counter_test_values(&counters), [0, 0, 0, 0]);

        let evidence = SparseFunction::admit_produced_authored_declaration(
            &checker,
            provider,
            Arc::new(proof),
            None,
        )
        .unwrap();
        assert_eq!(evidence, AuthoredEvidence::Unsupported);
        indexes.get_mut(&provider.id).unwrap().authored = evidence;
        SparseFunction::build_sparse_for(&checker, [caller], &mut indexes, true).unwrap();
        assert_eq!(indexes[&relay.id].authored, AuthoredEvidence::Unsupported);
        assert_eq!(
            frontend_counter_test_values(&counters),
            [2 * width as usize + 4, 0, 1, 1],
            "width {width}",
        );
        assert_eq!(
            normal,
            indexes[&relay.id]
                .evaluate_canonical(&checker, relay)
                .unwrap(),
        );
    }
}

#[test]
fn production_entry_routes_do_not_query_reaching_writers() {
    use super::super::index::Snapshot;
    use super::{BorrowChecker, ResultSource};

    let fixture = ResultFixture::new(
        r#"
Cell = |items {I32}|
relay |holder ~Cell, value {I32}| -> {I32}:
    ~holder.items = value
    return holder.items
;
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
    SparseFunction::build_sparse_for(&checker, [position], &mut indices, false).unwrap();
    let index = &indices[&relay.id];
    assert_eq!(index.counts.authored_builds, 0);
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
fn repeated_observation_enrols_each_typed_place_in_the_same_support() {
    use super::{DemandBuilder, IndexedPlace, Snapshot};

    let fixture = ResultFixture::new(
        r#"relay || -> I32:
    left ~= 0
    right ~= 0
    ~left = 1
    ~right = 2
    return left
;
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
    use crate::compiler_frontend::public_call_summary::typed::ScalarSource;
    let fixture = ResultFixture::new(
        r#"Leaf = |value I32|
Source = |inner Leaf|
Target = |item Leaf|
borrow_dst |dst ~Target| -> Target:
    return dst
;
relay |dst ~Target, src Source|:
    writer ~= borrow_dst(~dst)
    ~writer.item = src.inner
    return
;
top |dst ~Target, src Source| -> I32:
    relay(~dst, src)
    return dst.item.value
;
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
Holder = |items {I32}|

provider |spare {Holder}|:
    unused = spare
;

plain |left ~Holder, right Holder, incoming {I32}| -> {I32}:
    ~left.items = incoming
    return right.items
;

routed |left ~Holder, right Holder, incoming {I32}, spare {Holder}| -> {I32}:
    provider(spare)
    ~left.items = incoming
    return right.items
;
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
Holder = |items {I32}, sibling {I32}|

even |again Bool, holders {Holder}, fallback {I32}| -> {I32}:
    return odd(again, holders, fallback)
;

odd |again Bool, holders {Holder}, fallback {I32}| -> {I32}:
    if again:
        return even(false, holders, fallback)
    ;
    holder = holders.get(0) catch:
        return fallback
    ;
    return holder.items
;
"#,
    );
    let (checker, indices) = fixture.indexed();
    let mut reverse = FxHashMap::default();
    SparseFunction::build_sparse_for(
        &checker,
        (0..checker.module.functions.len()).rev(),
        &mut reverse,
        true,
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
first |steps I32, left {I32}, right {I32}| -> {I32}:
    if steps <= 0:
        return left
    ;
    return second(steps - 1, left, right)
;
second |steps I32, left {I32}, right {I32}| -> {I32}:
    return third(steps, right, left)
;
third |steps I32, left {I32}, right {I32}| -> {I32}:
    return first(steps, left, right)
;
"#,
    );
    let (mut checker, indexes) = fixture.indexed();
    checker.build_public_call_summaries().unwrap();
    for (name, waves) in [("first", 7), ("second", 6), ("third", 5)] {
        let function = named_function(&checker, name);
        let index = &indexes[&function.id];
        let sources = &index.boundary_sources[&StructuralOutput::Result((false, 0))].0;
        let expected = BTreeSet::from_iter([1, 2].map(|parameter| super::ResultSource {
            parameter,
            input: Box::default(),
        }));
        assert_eq!(sources.get(&[][..]), Some(&expected), "{name}: {sources:?}");

        let proof = index
            .authored
            .declaration()
            .unwrap_or_else(|| panic!("{name}: no relay proof"));
        let [component] = proof.boundary[0].as_slice() else {
            panic!("{name}: {proof:?}")
        };
        assert_eq!(component.alternatives.len(), 2, "{name}: {component:?}");
        let witnessed = BTreeSet::from_iter(component.alternatives.iter().map(|witness| {
            let [(0, value)] = witness.post.results.as_slice() else {
                panic!("{witness:?}")
            };
            let ValueSource::Allocation(ObjectRef::Entry(port)) = &value.source else {
                panic!("{value:?}")
            };
            assert!(value.access.restriction.is_none());
            assert!(value.access.derived_from.is_none());
            assert!(value.dependencies.is_empty());
            proof.ports[port.0 as usize].clone()
        }));
        assert_eq!(
            witnessed,
            BTreeSet::from([1, 2].map(|parameter| EntryPort::Value {
                parameter,
                path: Box::default(),
            })),
            "{name}"
        );

        let work = index.counts;
        assert_eq!(work.authored_waves, waves, "{name}: {work:?}");
        assert!(work.index_builds > 1, "{name}: {work:?}");
        assert!(work.writer_lookups < 384, "{name}: {work:?}");
        assert!(
            (2..=2 * work.authored_builds).contains(&work.joint_evidence),
            "{name}: {work:?}"
        );
        assert!(
            (work.joint_coverage + 1..128).contains(&work.joint_attempts),
            "{name}: {work:?}"
        );

        let mut receipt = checker.public_call_summaries[&function.id].clone();
        assert!(receipt.allocation_declaration.is_none());
        receipt.allocation_declaration = Some(proof.clone());
        receipt.return_alias = FunctionReturnAliasSummary::Known(Box::new(
            index.evaluate_canonical(&checker, function).unwrap(),
        ));
        validate_call_allocation_transition(None, &receipt, Some((Some(1), false)))
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
    }
}

#[test]
fn supported_two_member_cycle_authors_the_same_proof_in_both_worklist_orders() {
    use super::BorrowChecker;

    let fixture = ResultFixture::new(
        r#"
first |steps I32, left {I32}, right {I32}| -> {I32}:
    if steps <= 0:
        return left
    ;
    return second(steps - 1, left, right)
;

second |steps I32, left {I32}, right {I32}| -> {I32}:
    return first(steps, right, left)
;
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
    // order without changing the lowered HIR or sharing provisional evidence.
    let mut forward = FxHashMap::default();
    let mut reverse = FxHashMap::default();
    SparseFunction::build_sparse_for(
        &checker,
        [first_position, second_position],
        &mut forward,
        true,
    )
    .unwrap();
    SparseFunction::build_sparse_for(
        &checker,
        [second_position, first_position],
        &mut reverse,
        true,
    )
    .unwrap();
    for order in [&forward, &reverse] {
        assert_eq!(
            [
                order[&first.id].counts.authored_waves,
                order[&second.id].counts.authored_waves
            ],
            [5, 4],
        );
    }

    // Replay both indices against the same converged, unsealed callee rows.
    checker.build_public_call_summaries().unwrap();
    for (function, callee) in [(first, second), (second, first)] {
        let forward = &forward[&function.id];
        let reverse = &reverse[&function.id];
        assert_eq!(forward.callees(), &[callee.id]);
        assert_eq!(reverse.callees(), &[callee.id]);
        assert!(!forward.dependencies_acyclic && !reverse.dependencies_acyclic);
        let (
            AuthoredEvidence::Supported(forward_proof),
            AuthoredEvidence::Supported(reverse_proof),
        ) = (&forward.authored, &reverse.authored)
        else {
            panic!(
                "{:?}: expected two supported declarations, got {:?} and {:?}",
                function.id, forward.authored, reverse.authored
            );
        };
        assert_eq!(forward_proof, reverse_proof, "{:?}", function.id);

        let forward_row = forward.evaluate_canonical(&checker, function).unwrap();
        let reverse_row = reverse.evaluate_canonical(&checker, function).unwrap();
        assert_eq!(forward_row, reverse_row, "{:?}", function.id);
        // One entry origin comes from the base case; the other requires the
        // swapped arguments to propagate around the cycle.
        assert!(has_result_entry(&forward_row, 0, &[], 1, &[]));
        assert!(has_result_entry(&forward_row, 0, &[], 2, &[]));

        let unsealed = &checker.public_call_summaries[&function.id];
        assert!(unsealed.allocation_declaration.is_none());
        assert_eq!(unsealed.return_alias.facts(), Some(&forward_row));
        for (proof, row) in [(forward_proof, forward_row), (reverse_proof, reverse_row)] {
            let mut receipt = unsealed.clone();
            receipt.allocation_declaration = Some(proof.clone());
            receipt.return_alias = FunctionReturnAliasSummary::Known(Box::new(row));
            validate_call_allocation_transition(None, &receipt, Some((Some(1), false))).unwrap();
        }
    }
}

#[test]
fn mixed_recursive_and_acyclic_authoring_settles_in_either_schedule() {
    let fixture = ResultFixture::new(
        r#"
first |done Bool, left {I32}, right {I32}| -> {I32}:
    if done:
        return right
    ;
    return second(done, left, {1})
;

second |done Bool, left {I32}, right {I32}| -> {I32}:
    if done:
        return left
    ;
    return first(done, left, right)
;

identity |value {I32}| -> {I32}:
    return value
;

relay |value {I32}| -> {I32}:
    return identity(value)
;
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
    SparseFunction::build_sparse_for(&checker, positions, &mut forward, true).unwrap();
    SparseFunction::build_sparse_for(&checker, positions.into_iter().rev(), &mut reverse, true)
        .unwrap();
    for (position, function) in functions.into_iter().enumerate() {
        let first = &forward[&function.id];
        let second = &reverse[&function.id];
        assert!(first.same_canonical_schema(second));
        assert_eq!(first.authored, second.authored);
        let row = &checker.public_call_summaries[&function.id];
        assert!(
            row.allocation_declaration.is_none(),
            "I3 does not publish seals"
        );
        let canonical = row.return_alias.facts().expect("complete unsealed row");
        assert!(canonical.success.can_return());
        assert_eq!(
            &first.evaluate_canonical(&checker, function).unwrap(),
            canonical
        );
        assert_eq!(
            &second.evaluate_canonical(&checker, function).unwrap(),
            canonical
        );
        if position < 2 {
            assert!(!first.dependencies_acyclic && !second.dependencies_acyclic);
            assert_eq!(first.authored, AuthoredEvidence::Unsupported);
            assert!(first.authored.declaration().is_none());
            let expected = [3, 4][position];
            assert_eq!(first.counts.authored_waves, expected);
            assert_eq!(second.counts.authored_waves, expected);
        } else {
            let proof = first.authored.declaration().expect("acyclic proof");
            let mut sealed = row.clone();
            sealed.allocation_declaration = Some(proof.clone());
            validate_call_allocation_transition(None, &sealed, Some((Some(1), false))).unwrap();
        }
    }

    // The same relay cannot be sealed from a merely structural donor outside
    // the authored worklist. That row is not recursive bottom evidence.
    let mut scoped = FxHashMap::default();
    SparseFunction::build_sparse_for(&checker, [positions[2]], &mut scoped, false).unwrap();
    SparseFunction::build_sparse_for(&checker, [positions[3]], &mut scoped, true).unwrap();
    assert_eq!(scoped[&functions[2].id].authored, AuthoredEvidence::Pending);
    assert_eq!(
        scoped[&functions[3].id].authored,
        AuthoredEvidence::Unsupported
    );
    assert!(scoped[&functions[3].id].authored.declaration().is_none());

    SparseFunction::build_sparse_for(&checker, [positions[2]], &mut scoped, true).unwrap();
    SparseFunction::build_sparse_for(&checker, [positions[3]], &mut scoped, true).unwrap();
    assert_eq!(
        scoped[&functions[3].id].authored,
        forward[&functions[3].id].authored
    );
}

#[test]
fn malformed_supplied_seal_fails_without_replacing_the_complete_caller() {
    use super::super::test_support::build_sparse_index_for_test;
    use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;
    use std::sync::Arc;

    let imported = AuthoredImportFixture::new(
        "$export\neffect |value String| -> String:\n    return value\n;\n",
    );
    let mut donor = ResultFixture::checker_for(&imported.donor);
    let donor_indices = build_sparse_index_for_test(&mut donor).unwrap();
    let effect = named_function(&donor, "effect");
    let index = &donor_indices[&effect.id];
    let mut receipt = donor.public_call_summaries[&effect.id].clone();
    receipt.allocation_declaration = index.authored.declaration().cloned();
    assert!(receipt.allocation_declaration.is_some());
    receipt.return_alias = FunctionReturnAliasSummary::Known(Box::new(
        index.evaluate_canonical(&donor, effect).unwrap(),
    ));
    let fixture = ResultFixture(imported.lower_relay(
        effect.id,
        receipt,
        r#"
@donor effect
relay |value String| -> String:
    return effect(value)
;
outer |value String| -> String:
    return relay(value)
;
"#,
    ));
    let (mut checker, mut indices) = fixture.indexed();
    checker.build_public_call_summaries().unwrap();
    let relay = named_function(&checker, "relay");
    let outer = named_function(&checker, "outer");
    let original = indices[&outer.id].authored.declaration().unwrap().clone();
    let mut sealed = checker.public_call_summaries[&outer.id].clone();
    sealed.allocation_declaration = Some(original.clone());
    validate_call_allocation_transition(None, &sealed, Some((Some(1), false))).unwrap();

    let canonical = &indices[&outer.id];
    let mut narrowed = (*original).clone();
    narrowed.outcome_reach[0] = Default::default();
    narrowed.boundary[0].clear();
    SparseFunction::validate_authored_declaration(&checker, outer, &Arc::new(narrowed.clone()))
        .expect("narrowed proof is well shaped independently of its predecessor");
    let failure = SparseFunction::admit_produced_authored_declaration(
        &checker,
        outer,
        Arc::new(narrowed),
        Some(canonical),
    )
    .expect_err("a recursive candidate cannot withdraw earlier witnesses");
    assert!(
        failure
            .infrastructure()
            .unwrap()
            .message
            .contains("authored allocation convergence narrowed evidence")
    );
    assert!(Arc::ptr_eq(
        canonical.authored.declaration().unwrap(),
        &original
    ));

    let supplied = indices[&relay.id].authored.declaration().unwrap();
    let mut invalid = (**supplied).clone();
    invalid.port_supports = Arc::from([]);
    let mut contradictory = (**supplied).clone();
    contradictory.support_count += 1;
    let position = checker
        .module
        .functions
        .iter()
        .position(|body| body.id == outer.id)
        .unwrap();
    for (proof, message) in [
        (invalid, "invalid declared allocation coordinates"),
        (contradictory, "contradicts its frozen sparse index"),
    ] {
        indices.get_mut(&relay.id).unwrap().authored = AuthoredEvidence::Supported(Arc::new(proof));
        let failure = SparseFunction::build_sparse_for(&checker, [position], &mut indices, true)
            .expect_err("invalid sealed proof must not fall back to unsealed replay");
        assert!(
            failure.infrastructure().unwrap().message.contains(message),
            "{failure:?}"
        );
        assert!(Arc::ptr_eq(
            indices[&outer.id].authored.declaration().unwrap(),
            &original
        ));
    }
    assert!(
        checker.public_call_summaries[&outer.id]
            .allocation_declaration
            .is_none()
    );
}

#[test]
fn recursive_effectful_relay_agrees_with_one_unrolled_step() {
    let fixture = ResultFixture::new(
        r#"
recursive |stop Bool, output ~I32, value String| -> String:
    if stop:
        ~output = 1
        return value
    ;
    return recursive(true, ~output, value)
;

finish |output ~I32, value String| -> String:
    ~output = 1
    return value
;

unrolled |stop Bool, output ~I32, value String| -> String:
    if stop:
        ~output = 1
        return value
    ;
    return finish(~output, value)
;
"#,
    );
    let (mut checker, indexes) = fixture.indexed();
    checker.build_public_call_summaries().unwrap();
    let recursive_function = named_function(&checker, "recursive");
    let unrolled_function = named_function(&checker, "unrolled");
    let recursive = &indexes[&recursive_function.id];
    let unrolled = &indexes[&unrolled_function.id];
    let expected = unrolled.authored.declaration().expect("unrolled proof");
    let actual = recursive.authored.declaration().expect("recursive proof");
    assert_eq!(actual, expected);
    let replayed = recursive
        .evaluate_canonical(&checker, recursive_function)
        .unwrap();
    let unrolled_replay = unrolled
        .evaluate_canonical(&checker, unrolled_function)
        .unwrap();
    assert_eq!(replayed, unrolled_replay);
    assert_eq!(actual.boundary[0][0].alternatives.len(), 1);
    assert_eq!(actual.boundary[0][0].alternatives[0].post.cells.len(), 1);
    assert_eq!(recursive.counts.authored_waves, 2);
}

#[test]
fn shared_recursive_arrival_cannot_hide_a_lost_boundary_post() {
    use crate::compiler_frontend::public_call_summary::typed::{
        guard::{Guard, Predicate},
        lane::{Lane, Product},
    };
    use std::sync::Arc;

    let fixture = ResultFixture::new(
        r#"
relay |steps I32, left {I32}, right {I32}| -> {I32}:
    if steps <= 0:
        return left
    ;
    return relay(steps - 1, right, left)
;
"#,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let previous = &indexes[&function.id];
    assert!(!previous.dependencies_acyclic);
    let old = previous.authored.declaration().unwrap();
    let mut shared = (**old).clone();
    let test = Lane::guarded(
        Guard::new([(Predicate::Writable(PortId(0)), true)]).unwrap(),
        Product::default(),
    );
    let prefix = test.append_reach(test.clone());
    shared
        .executed_retention
        .insert(0, prefix.append_reach(prefix.clone()));

    assert_eq!(
        SparseFunction::admit_produced_authored_declaration(
            &checker,
            function,
            Arc::new(shared.clone()),
            Some(previous),
        )
        .unwrap(),
        AuthoredEvidence::Unsupported,
    );
    let alternatives = &mut shared.boundary[0][0].alternatives;
    assert!(alternatives.len() >= 2);
    alternatives.pop();
    assert_eq!(
        SparseFunction::admit_produced_authored_declaration(
            &checker,
            function,
            Arc::new(shared.clone()),
            None,
        )
        .unwrap(),
        AuthoredEvidence::Unsupported,
        "considered alone, the candidate is well shaped",
    );
    let failure = SparseFunction::admit_produced_authored_declaration(
        &checker,
        function,
        Arc::new(shared),
        Some(previous),
    )
    .expect_err("sharing cannot mask the loss of a previously witnessed post");
    assert!(
        failure
            .infrastructure()
            .unwrap()
            .message
            .contains("authored allocation convergence narrowed evidence")
    );
}

#[test]
fn authored_execution_growth_covers_old_permissions_and_retention() {
    use crate::compiler_frontend::public_call_summary::typed::{
        PermissionRequirement, PermissionTarget,
        declaration::AllocationDeclaration,
        guard::{Guard, ProjectionCongruence},
        lane::{Lane, Product},
    };
    let returning = Lane::Returning(Product::default());
    let original = AllocationDeclaration {
        ports: Box::new([EntryPort::Terminal(0)]),
        permissions: vec![PermissionRequirement {
            target: PermissionTarget::Cell(PortId(0)),
            guard: Guard::default(),
            prefix: None,
        }],
        executed_retention: [(0, returning)].into(),
        ..AllocationDeclaration::default()
    };
    let congruence = ProjectionCongruence::new(&original.ports);
    let without_permission = AllocationDeclaration {
        permissions: Vec::new(),
        ..original.clone()
    };
    let without_retention = AllocationDeclaration {
        executed_retention: [(0, Lane::Bottom)].into(),
        ..original.clone()
    };
    assert!(original.covers_executed(&without_permission, &congruence, true));
    assert!(original.covers_executed(&without_retention, &congruence, true));
    assert!(!without_permission.covers_executed(&original, &congruence, true));
    assert!(!without_retention.covers_executed(&original, &congruence, true));
    for narrowed in [without_permission, without_retention] {
        assert_eq!(
            check_authored_growth(&original, &narrowed, &congruence, true),
            Err("authored allocation convergence narrowed evidence"),
        );
    }
}

#[test]
fn guarded_dispatch_diamonds_merge_reach_before_further_writer_visits() {
    use crate::compiler_frontend::public_call_summary::typed::guard::{
        Guard, IdentityKind, Predicate,
    };
    use crate::compiler_frontend::public_call_summary::typed::lane::{Lane, Product};
    use std::fmt::Write;
    use std::sync::Arc;

    let widths = [4, 8, 12, 16];
    let attempts = widths.map(|width| {
        let mut source = String::from(
            "probe |choose Bool, left String, right String| -> String:\n    if choose:\n        return left\n    ;\n    return right\n;\nrelay |seed I32",
        );
        for i in 0..width {
            write!(source, ", branch{i} Bool, left{i} String, near{i} String, far{i} String")
                .unwrap();
        }
        source.push_str("| -> I32:\n");
        for i in 0..width {
            writeln!(
                source,
                "    if branch{i}:\n        near_result{i} = probe(branch{i}, left{i}, near{i})\n    else\n        far_result{i} = probe(branch{i}, left{i}, far{i})\n    ;",
            )
            .unwrap();
        }
        source.push_str("    return seed\n;\n");
        let fixture = ResultFixture::new(&source);
        let (checker, mut indexes) = fixture.indexed();
        let probe = named_function(&checker, "probe");
        let mut declaration = indexes[&probe.id]
            .authored
            .declaration()
            .unwrap()
            .as_ref()
            .clone();
        let value = |parameter| {
            PortId(declaration.ports.iter().position(|entry| {
                matches!(entry, EntryPort::Value { parameter: index, path }
                    if *index == parameter && path.is_empty())
            }).unwrap() as u32)
        };
        let equality = Predicate::Equal(IdentityKind::Allocation, value(1), value(2));
        let condition = Lane::guarded(Guard::new([(equality, true)]).unwrap(), Product::default());
        declaration.outcome_reach[0] = condition.clone();
        for component in &mut declaration.boundary[0] {
            for witness in &mut component.alternatives {
                witness.condition = condition.clone();
            }
        }
        // Supply the structural donor directly so this test measures only
        // the authored caller frontier, not delivery or replay enumeration.
        let index = indexes.get_mut(&probe.id).unwrap();
        let support = declaration.port_supports[value(1).0 as usize];
        assert_eq!(declaration.port_supports[value(2).0 as usize], support);
        index
            .observations
            .entry(support)
            .or_default()
            .identities
            .push(equality);
        declaration.observations.clone_from(&index.observations);
        index.authored = AuthoredEvidence::Supported(Arc::new(declaration));
        let relay = named_function(&checker, "relay");
        let position = checker.module.functions.iter()
            .position(|fun| fun.id == relay.id).unwrap();
        indexes.remove(&relay.id);
        SparseFunction::build_sparse_for(&checker, [position], &mut indexes, true).unwrap();
        let relay = &indexes[&relay.id];
        let proof = relay.authored.declaration().expect("guarded relay proof");
        assert_eq!(proof.outcome_reach[0].factors().len(), width);
        assert_eq!(proof.boundary[0][0].alternatives.len(), 1);
        relay.counts.joint_attempts
    });
    // Each pass attempts six arrivals per diamond (including the merge),
    // plus the final return.
    assert_eq!(attempts, widths.map(|width| 12 * width + 2));
}

#[test]
fn local_dispatch_keeps_coupled_scalar_results_in_one_witness() {
    let fixture = ResultFixture::new(
        r#"
provider |take_left Bool, left I32, right I32| -> I32, I32:
    if take_left:
        return left, right
    ;
    return right, 0
;

relay |take_left Bool, left I32, right I32| -> I32, I32:
    return provider(take_left, right, left)
;
"#,
    );
    let (checker, indexes) = fixture.indexed();
    let relay = named_function(&checker, "relay");
    let proof = indexes[&relay.id]
        .authored
        .declaration()
        .expect("relay certificate");
    let [component] = proof.boundary[0].as_slice() else {
        panic!("{proof:?}")
    };
    assert_eq!(component.alternatives.len(), 2, "{component:?}");
    let witnessed = BTreeSet::from_iter(component.alternatives.iter().map(|witness| {
        let [(0, left), (1, right)] = witness.post.results.as_slice() else {
            panic!("{witness:?}")
        };
        [left, right].map(|value| match &value.source {
            ValueSource::Scalar(ScalarSource::EntryValue(port)) => {
                let EntryPort::Value { parameter, path } = &proof.ports[port.0 as usize] else {
                    panic!("{value:?}")
                };
                assert!(path.is_empty());
                Some(*parameter)
            }
            ValueSource::Scalar(ScalarSource::Independent) => None,
            _ => panic!("{value:?}"),
        })
    }));
    assert_eq!(
        witnessed,
        BTreeSet::from([[Some(2), Some(1)], [Some(1), None]])
    );
}

#[test]
fn dispatched_fresh_result_and_projected_store_share_one_retained_object() {
    use crate::compiler_frontend::public_call_summary::typed::{CellPost, ExportPort};

    let fixture = ResultFixture::new(
        r#"
Link = |items {I32}|
Holder = |child Link|
build |items {I32}| -> Link:
    return Link(items)
;
relay |holder ~Holder, items {I32}| -> Link:
    fresh = build(items)
    ~holder.child = fresh
    return fresh
;
"#,
    );
    let (checker, indexes) = fixture.indexed();
    let relay = named_function(&checker, "relay");
    let proof = indexes[&relay.id]
        .authored
        .declaration()
        .expect("authored fresh relay");
    let post = proof.boundary[0]
        .iter()
        .flat_map(|component| &component.alternatives)
        .map(|witness| &witness.post)
        .find(|post| post.results.len() == 1)
        .expect("the result has a joint retained witness");
    let ValueSource::Allocation(anchor @ ObjectRef::Exact(ExportPort::Result(_))) =
        &post.results[0].1.source
    else {
        panic!("the result names its exact retained allocation: {post:#?}");
    };
    assert!(
        post.cells.iter().any(|(_, edit)| {
            let CellPost::Replace(values) = edit else {
                return false;
            };
            matches!(values.as_slice(), [Some(value)]
            if value.source == ValueSource::Allocation(anchor.clone()))
        }),
        "the store must share the result anchor"
    );
    assert_eq!(
        post.retained
            .iter()
            .filter(|(object, _)| object == anchor)
            .count(),
        1
    );
}

#[test]
fn sparse_supports_couple_shared_control_without_merging_independent_diamonds() {
    let source = r#"
LeftHolder = |items {I32}|
RightHolder = |items {I32}|

shared_choice |left ~LeftHolder, right ~RightHolder, take Bool|:
    if take:
        ~left.items = {1}
        ~right.items = {2}
    ;
;

independent_choices |left ~LeftHolder, right ~RightHolder, take_left Bool, take_right Bool|:
    if take_left:
        ~left.items = {1}
    ;
    if take_right:
        ~right.items = {2}
    ;
;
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
Item = |item {I32}, count I32|

read_item |items {Item}| -> {I32}:
    selected = items.get(0) catch:
        return {0}
    ;
    return selected.item
;

read_count |items {Item}| -> I32:
    selected = items.get(0) catch:
        return 0
    ;
    return selected.count
;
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
Saved = |item I32, count I32|
Envelope = |saved Saved|

relay |saved Saved| -> Saved:
    return saved
;

unwrap_saved |wrapped Envelope| -> Saved:
    return wrapped.saved
;

read_item |saved Saved| -> I32:
    forwarded = relay(saved)
    return forwarded.item
;

read_count |wrapped Envelope| -> I32:
    forwarded = unwrap_saved(wrapped)
    return forwarded.count
;
"#;
    let fixture = ResultFixture::new(source);
    let (checker, indexes) = fixture.indexed();
    let field = CallField::Field;
    for (name, selected, sibling) in [
        ("read_item", &[field(0)][..], &[field(1)][..]),
        (
            "read_count",
            &[field(0), field(1)][..],
            &[field(0), field(0)][..],
        ),
    ] {
        let index = &indexes[&named_function(&checker, name).id];
        let ports = &index.ports;
        let has_path = |expected: &[CallField]| {
            ports.iter().any(|port| {
            matches!(port, EntryPort::Value { parameter: 0, path } if path.as_ref() == expected)
        })
        };
        assert!(has_path(selected), "{name}");
        assert!(!has_path(sibling), "{name}");
        let proof = index
            .authored
            .declaration()
            .unwrap_or_else(|| panic!("{name}: no projected transport proof"));
        let [component] = proof.boundary[0].as_slice() else {
            panic!("{name}: {proof:?}")
        };
        let [witness] = component.alternatives.as_slice() else {
            panic!("{name}: {component:?}")
        };
        let [(0, value)] = witness.post.results.as_slice() else {
            panic!("{name}: {witness:?}")
        };
        let ValueSource::Scalar(ScalarSource::EntryValue(port)) = &value.source else {
            panic!("{name}: {value:?}")
        };
        assert!(
            matches!(&proof.ports[port.0 as usize], EntryPort::Value { parameter: 0, path } if path.as_ref() == selected),
            "{name}"
        );
    }
}

#[test]
fn sparse_selected_results_follow_fresh_constructor_fields_to_the_right_actual() {
    let source = r#"
Saved = |item I32, count I32|
Envelope = |saved Saved, spare Saved|

wrap |saved Saved, spare Saved| -> Envelope:
    return Envelope(saved, spare)
;

relay |saved Saved, spare Saved| -> Envelope:
    forwarded = wrap(saved, spare)
    return forwarded
;

read_item |saved Saved, spare Saved| -> I32:
    forwarded = wrap(saved, spare)
    return forwarded.saved.item
;

read_count |saved Saved, spare Saved| -> I32:
    forwarded = relay(saved, spare)
    return forwarded.spare.count
;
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
Pair = |left {I32}, right {I32}|
Outer = |pair Pair|

make_pair |left {I32}, right {I32}| -> Pair:
    return Pair(left, right)
;

forward |outer Outer| -> Pair:
    return make_pair(outer.pair.left, outer.pair.right)
;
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
Link = |items {I32}|
Outer = |link Link|

unreturned_scratch |incoming {I32}| -> Link:
    child ~= {0}
    scratch ~= Link(child)
    ~scratch.items = incoming
    return Link(child)
;

retained_holder |incoming {I32}| -> Link:
    holder ~= Link({0})
    scratch ~= Outer(holder)
    ~scratch.link.items = incoming
    return holder
;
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
