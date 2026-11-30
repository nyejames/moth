use super::super::super::{
    demand::DemandBuilder,
    test_support::{
        ResultFixture, build_sparse_index_for_test, entry_value_port, for_each_post,
        has_entry_cell_write, has_result_entry, named_function,
    },
};
use super::super::{AuthoredEvidence, IndexCounts, Snapshot, SparseFunction};
use super::lower_authored_relay;
use crate::compiler_frontend::analysis::borrow_checker::BorrowChecker;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::ids::FunctionId;
#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
use crate::compiler_frontend::instrumentation::{
    AuthoredCounter, FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
    lock_counter_test, reset_frontend_counters,
};
use crate::compiler_frontend::public_call_summary::typed::{
    BindingPost, CellPort, CellPost, Coverage, EntryPort, ExportPort, ObjectRef, OpaqueClause,
    OpaqueDestination, OpaqueSources, OutputPort, PathAccess, Permission, PortId, Post,
    RetainedRoute, ScalarSource, SupportId, TypedCallAllocationFacts, ValueRef, ValueSource,
    declaration::{AllocationDeclaration, BoundaryComponent, BoundaryWitness},
    guard::{IdentityKind, Predicate, ProjectionCongruence},
    lane::{Component, Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    CallAllocationAdmission, CallField, CallParameterPath, FunctionReturnAliasSummary,
    PublicCallMutationEffect,
};
use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;
use rustc_hash::FxHashMap;
use std::sync::Arc;

const FIELD: CallField = CallField::Field(0);
const DEST: ObjectRef = ObjectRef::Entry(PortId(0));

// The donor HIR supplies the ABI; these individual effects are expressed as
// complete typed posts, not as source-language encodings of hidden storage.
// lower_relay checks both the seal and the delivered transfer at import.
fn import_effect(
    donor: &str,
    relay: &str,
    ports: Vec<EntryPort>,
    post: impl FnOnce(&BorrowChecker<'_>, &HirFunction) -> Post,
) -> ResultFixture {
    let fixture = AuthoredImportFixture::new(donor);
    let checker = ResultFixture::checker_for(&fixture.donor);
    let effect = named_function(&checker, "effect");
    let mut summary =
        BorrowChecker::seed_public_call_summaries(checker.module, &checker.diagnostics)
            .unwrap()
            .remove(&effect.id)
            .unwrap();
    summary.parameters[0].mutation = PublicCallMutationEffect::Writes;
    let post = post(&checker, effect);
    let support = SupportId(0);
    let reach = Lane::Returning(Product::default());
    summary.allocation_declaration = Some(Arc::new(AllocationDeclaration {
        ports: ports.clone().into(),
        port_supports: vec![support; ports.len()].into(),
        support_count: 1,
        outcome_reach: [reach.clone(), Lane::Bottom],
        boundary: [
            vec![BoundaryComponent {
                supports: Box::new([support]),
                alternatives: vec![BoundaryWitness {
                    condition: reach,
                    post: post.clone(),
                }],
            }],
            Vec::new(),
        ],
        ..Default::default()
    }));
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        ports,
        support_count: 1,
        success: Lane::Returning(
            Product::new(vec![Component {
                support,
                alternatives: vec![post],
            }])
            .unwrap(),
        ),
        ..Default::default()
    }));
    ResultFixture(fixture.lower_relay(effect.id, summary, relay))
}

fn unsupported_index(
    fixture: &ResultFixture,
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))] reason: FrontendCounter,
) -> (BorrowChecker<'_>, FxHashMap<FunctionId, SparseFunction>) {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    reset_frontend_counters();
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    assert_eq!(index.authored, AuthoredEvidence::Unsupported);
    assert!(index.authored.declaration().is_none());
    let summary = &checker.public_call_summaries[&function.id];
    assert!(summary.allocation_declaration.is_none());
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    {
        let counts = frontend_counter_test_values(&[
            reason,
            FrontendCounter::BorrowAuthored(AuthoredCounter::LatticeUnsupported),
        ]);
        assert!(counts.iter().all(|&count| count > 0), "{counts:?}");
    }

    (checker, indexes)
}

fn unsupported_replay(
    fixture: &ResultFixture,
    slots: usize,
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))] reason: FrontendCounter,
) -> TypedCallAllocationFacts {
    let (checker, indexes) = unsupported_index(
        fixture,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        reason,
    );
    let function = named_function(&checker, "relay");
    replay_unsealed(&checker, function, &indexes[&function.id], slots)
}

fn replay_unsealed(
    checker: &BorrowChecker<'_>,
    function: &HirFunction,
    index: &SparseFunction,
    slots: usize,
) -> TypedCallAllocationFacts {
    let summary = &checker.public_call_summaries[&function.id];
    let facts = index
        .evaluate_canonical(checker, function)
        .expect("relay must replay unsealed");
    let admission = CallAllocationAdmission::new(
        &summary.parameters,
        None,
        Some(&facts),
        Some((Some(slots), false)),
        None,
    )
    .expect("plain typed admission");
    assert!(admission.has_transfer());
    assert!(facts.success.can_return(), "{facts:#?}");
    facts
        .validate_layout_after_shape(&checker.local_allocation_layout(function))
        .expect("plain typed layout");
    facts
}

fn assert_replayed(facts: &TypedCallAllocationFacts, mut expected: impl FnMut(&Post) -> bool) {
    let mut found = false;
    for_each_post(&facts.success, |post| found |= expected(post));
    assert!(found, "{facts:#?}");
}

fn scalar() -> ValueRef {
    ValueRef {
        source: ValueSource::Scalar(ScalarSource::Independent),
        access: PathAccess::default(),
        dependencies: Vec::new(),
    }
}

fn returns_independent(post: &Post) -> bool {
    post.results
        .iter()
        .any(|(slot, value)| *slot == 0 && value.source == scalar().source)
}

#[test]
fn authored_unsupported_dormant_opaque_slot() {
    let fixture = import_effect(
        "$export\neffect |dest ~I32, incoming ~I32|:\n    return\n;\n",
        "@donor effect\nrelay |dest ~I32, incoming ~I32| -> I32:\n    effect(~dest, ~incoming)\n    return dest\n;\n",
        vec![EntryPort::Wrapper(0), EntryPort::Wrapper(1)],
        |_, _| Post {
            coverage: Coverage::Unresolved(vec![OpaqueClause {
                destination: OpaqueDestination::Location(OutputPort::Binding(DEST)),
                access: PathAccess::default(),
                sources: OpaqueSources {
                    links: vec![PortId(1)],
                    ..Default::default()
                },
            }]),
            ..Default::default()
        },
    );
    let facts = unsupported_replay(
        &fixture,
        1,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthoredLoadDormantOpaqueSlot,
    );
    assert_replayed(&facts, |post| {
        post.coverage.clauses().iter().any(|cut| {
            matches!(
                cut.destination,
                OpaqueDestination::Location(OutputPort::Binding(_))
            ) && cut
                .sources
                .links
                .iter()
                .any(|port| port.parameter(&facts.ports) == 1)
        })
    });
}

#[test]
fn authored_unsupported_dormant_own_slot() {
    let fixture = import_effect(
        "$export\neffect |dest ~I32|:\n    return\n;\n",
        "@donor effect\nrelay |dest ~I32| -> I32:\n    effect(~dest)\n    return dest\n;\n",
        vec![EntryPort::Wrapper(0)],
        |_, _| Post {
            bindings: vec![(DEST, BindingPost::OwnSlot)],
            ..Default::default()
        },
    );
    let facts = unsupported_replay(
        &fixture,
        1,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthoredLoadDormantOwnSlot,
    );
    assert_replayed(&facts, |post| {
        post.bindings
            .iter()
            .any(|(_, binding)| *binding == BindingPost::OwnSlot)
    });
}

#[test]
fn authored_unsupported_retained_binding_link() {
    let fixture = lower_authored_relay(
        "$export\nretain |dest ~I32|:\n    kept ~= 7\n    ~dest = kept\n;\n",
        "retain",
        "@donor retain\nrelay |dest ~I32| -> I32:\n    retain(~dest)\n    return dest\n;\n",
    );
    let facts = unsupported_replay(
        &fixture,
        1,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthoredLoadUnmappedBindingLink,
    );
    assert_replayed(&facts, returns_independent);
}

#[test]
fn authored_unsupported_retained_binding_projection() {
    let fixture = import_effect(
        "$export\nItem = |text I32|\n$export\neffect |dest ~I32, carrier Item|:\n    return\n;\n",
        "@donor Item, effect\nrelay |dest ~I32, carrier Item| -> I32:\n    effect(~dest, carrier)\n    return dest\n;\n",
        vec![EntryPort::Wrapper(0)],
        |checker, effect| {
            let ty = checker.local_types[&effect.params[1]];
            let object = ObjectRef::Exact(ExportPort::Cell(CallParameterPath {
                index: 1,
                path: Vec::new(),
            }));
            let cell = CellPort::Edge(object.clone(), FIELD);
            Post {
                bindings: vec![(
                    DEST,
                    BindingPost::Projected(
                        cell.clone(),
                        RetainedRoute {
                            access: PathAccess {
                                restriction: Some(Permission::ReadOnly),
                                derived_from: None,
                            },
                            dependencies: Vec::new(),
                        },
                    ),
                )],
                cells: vec![(cell, CellPost::Replace(vec![Some(scalar())]))],
                retained: vec![(object, Some(checker.project_type(ty).unwrap()))],
                ..Default::default()
            }
        },
    );
    let facts = unsupported_replay(
        &fixture,
        1,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthoredLoadUnmappedBindingProjection,
    );
    assert_replayed(&facts, returns_independent);
}

#[test]
fn authored_unsupported_unproved_retained_descendant() {
    let fixture = import_effect(
        "$export\nItem = |text I32|\n$export\nHolder = |item Item|\n$export\neffect |holder ~Holder|:\n    return\n;\n",
        "@donor Holder, effect\nrelay |holder ~Holder| -> I32:\n    effect(~holder)\n    return holder.item.text\n;\n",
        vec![
            EntryPort::Value {
                parameter: 0,
                path: Box::default(),
            },
            EntryPort::Edge(PortId(0), FIELD),
        ],
        |checker, effect| {
            let holder = checker.local_types[&effect.params[0]];
            let item = FIELD.type_child(holder, checker.type_environment).unwrap();
            let object = ObjectRef::Exact(ExportPort::Cell(CallParameterPath {
                index: 0,
                path: vec![FIELD],
            }));
            Post {
                cells: vec![
                    (
                        CellPort::Edge(DEST, FIELD),
                        CellPost::Replace(vec![Some(ValueRef {
                            source: ValueSource::Allocation(object.clone()),
                            access: PathAccess::default(),
                            dependencies: Vec::new(),
                        })]),
                    ),
                    (
                        CellPort::Edge(object.clone(), FIELD),
                        CellPost::WeakJoin(vec![Some(scalar())]),
                    ),
                ],
                retained: vec![(object, Some(checker.project_type(item).unwrap()))],
                ..Default::default()
            }
        },
    );
    let facts = unsupported_replay(
        &fixture,
        1,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthoredLoadUnprovedRetained,
    );
    assert_replayed(&facts, returns_independent);
}

const REPLACE: &str = r#"
$export
Item = |text I32|
$export
Holder = |item Item|
$export
replace |holder ~Holder, incoming Item|:
    ~holder.item = incoming
;
"#;

#[test]
fn authored_unsupported_nonentry_replacement_operand() {
    let fixture = lower_authored_relay(
        REPLACE,
        "replace",
        r#"
@donor Item, Holder, replace
relay |holder ~Holder| -> I32:
    replace(~holder, Item(7))
    return holder.item.text
;
"#,
    );
    // An operand with no entry occurrence is rejected by the operand
    // resolver. The narrower UnmappedReplacement check is defensive: a
    // successful coordinate query already supplies an entry value port.
    let facts = unsupported_replay(
        &fixture,
        1,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthored(AuthoredCounter::DispatchOperandValue),
    );
    assert_replayed(&facts, returns_independent);
}

#[test]
fn authored_unsupported_joined_projected_store_holder() {
    let fixture = ResultFixture::new(
        r#"
Item = |text String|
Holder = |item Item|
relay |take Bool, holder ~Holder, left ~Item, right ~Item, marker String|:
    if take:
        ~holder.item = left
    else
        ~holder.item = right
    ;
    ~holder.item.text = marker
;
"#,
    );
    let facts = unsupported_replay(
        &fixture,
        0,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthored(AuthoredCounter::WriteJoinedHolder),
    );
    for holder in [2, 3] {
        assert!(
            has_entry_cell_write(&facts, (holder, &[FIELD]), Some((4, &[]))),
            "{facts:#?}"
        );
    }
}

#[test]
fn authored_unsupported_relocated_loop_projected_store() {
    let fixture = ResultFixture::new(
        r#"
Item = |text String|
Holder = |item Item|
relay |holder ~Holder, incoming ~Item, marker String|:
    again ~= 0
    loop again < 1:
        ~holder.item = incoming
        ~holder.item.text = marker
        ~again = 1
    ;
;
"#,
    );
    let facts = unsupported_replay(
        &fixture,
        0,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthored(AuthoredCounter::WriteRelocatedLoop),
    );
    assert!(has_entry_cell_write(&facts, (1, &[FIELD]), Some((2, &[]))));
}

#[test]
fn authored_unsupported_nonwritable_frozen_store_holder() {
    let fixture = ResultFixture::new(
        r#"
Item = |text String|
Holder = |item Item|
relay |holder ~Holder, incoming Item, marker String| -> String, String:
    ~holder.item = incoming
    ~holder.item.text = marker
    return incoming.text, holder.item.text
;
"#,
    );
    let facts = unsupported_replay(
        &fixture,
        2,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthored(AuthoredCounter::WriteFrozenHolder),
    );
    // The installed holder reads the replacement. The read-only formal need
    // not itself be exported as an exact writable entry cell.
    assert!(has_result_entry(&facts, 1, &[], 2, &[]), "{facts:#?}");
}

#[test]
fn authored_unsupported_reached_pending_projection() {
    let fixture = ResultFixture::new(
        r#"
Item = |text String|
Holder = |item Item|
Outer = |inner Holder|
relay |outer ~Outer, incoming ~Item, marker String|:
    again ~= 0
    loop again < 1:
        ~outer.inner.item.text = marker
        ~outer.inner.item = incoming
        ~again = 1
    ;
;
"#,
    );
    // The first store's holder demand reaches the second, still-pending
    // projected writer through the backedge.
    let facts = unsupported_replay(
        &fixture,
        0,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthored(AuthoredCounter::WritePendingProjection),
    );
    assert!(has_entry_cell_write(
        &facts,
        (0, &[FIELD, FIELD]),
        Some((1, &[])),
    ));
}

#[test]
fn authored_unsupported_external_dispatch_target() {
    let fixture = ResultFixture::new(
        "relay |value String| -> String:\n    io.line(value)\n    return value\n;\n",
    );
    let facts = unsupported_replay(
        &fixture,
        1,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthored(AuthoredCounter::DispatchUnsupportedTarget),
    );
    assert!(has_result_entry(&facts, 0, &[], 0, &[]));
}

#[test]
fn authored_unsupported_local_dispatch_provider() {
    let fixture = ResultFixture::new(
        r#"
provider |value String| -> String:
    io.line(value)
    return value
;
relay |value String| -> String:
    return provider(value)
;
"#,
    );
    let (mut checker, indexes) = unsupported_index(
        &fixture,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthored(AuthoredCounter::DispatchUnsupportedLocal),
    );
    let provider = named_function(&checker, "provider");
    assert_eq!(
        indexes[&provider.id].authored,
        AuthoredEvidence::Unsupported
    );
    checker.build_public_call_summaries().unwrap();
    let relay = named_function(&checker, "relay");
    let facts = replay_unsealed(&checker, relay, &indexes[&relay.id], 1);
    assert!(has_result_entry(&facts, 0, &[], 0, &[]));
}

#[test]
fn authored_unsupported_missing_dispatch_declaration() {
    let imported = AuthoredImportFixture::new(
        "$export\npass |value String| -> String:\n    return value\n;\n",
    );
    let mut donor = ResultFixture::checker_for(&imported.donor);
    let indexes = build_sparse_index_for_test(&mut donor).unwrap();
    let pass = named_function(&donor, "pass");
    let index = &indexes[&pass.id];
    assert!(index.authored.declaration().is_some());
    let mut summary = donor.public_call_summaries[&pass.id].clone();
    assert!(summary.allocation_declaration.is_none());
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(
        index.evaluate_canonical(&donor, pass).unwrap(),
    ));
    let fixture = ResultFixture(imported.lower_relay(
        pass.id,
        summary,
        "@donor pass\nrelay |value String| -> String:\n    return pass(value)\n;\n",
    ));
    let facts = unsupported_replay(
        &fixture,
        1,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthored(AuthoredCounter::MissingDispatchDeclaration),
    );
    assert!(has_result_entry(&facts, 0, &[], 0, &[]));
}

#[test]
fn authored_frozen_load_rejects_an_unavailable_address_comparison() {
    let fixture = lower_authored_relay(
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
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    assert!(index.authored.declaration().is_some());
    let mut frozen = index.clone();
    let other = CallField::Field(1);
    let left = entry_value_port(&frozen.ports, 0, &[FIELD]).unwrap();
    let right = entry_value_port(&frozen.ports, 0, &[other]).unwrap();
    let same = Predicate::Equal(IdentityKind::Allocation, left.min(right), left.max(right));
    // The regular prepass observes this sibling comparison. Remove only its
    // authoring observation, not the ports or the replay schema.
    let mut removed = false;
    for observed in frozen.observations.values_mut() {
        observed.identities.retain(|&test| {
            removed |= test == same;
            test != same
        });
    }
    assert!(removed);
    assert_frozen_unsupported(
        &checker,
        &indexes,
        function,
        &mut frozen,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthored(AuthoredCounter::DispatchLoadAddress),
    );
    let facts = replay_unsealed(&checker, function, index, 1);
    assert!(has_result_entry(&facts, 0, &[], 0, &[other, FIELD]));
    assert!(has_result_entry(&facts, 0, &[], 1, &[]));
}

#[test]
fn authored_frozen_pin_rejects_a_missing_edge() {
    let fixture = lower_authored_relay(
        REPLACE,
        "replace",
        r#"
@donor Item, Holder, replace
relay |holder ~Holder, incoming Item, watch ~I32|:
    replace(~holder, incoming)
    ~watch = holder.item.text
;
"#,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let mut frozen = indexes[&function.id].clone();
    assert!(frozen.authored.declaration().is_some());
    let incoming = entry_value_port(&frozen.ports, 1, &[]).unwrap();

    // The ordinary prepass freezes this edge. Withhold just that coordinate
    // at the authoring boundary to exercise pin resolution's defensive check.
    assert_eq!(frozen.ports.pop(), Some(EntryPort::Edge(incoming, FIELD)));
    let missing = PortId(frozen.ports.len() as u32);
    let owner = frozen.port_supports[missing.0 as usize];
    frozen.port_supports = frozen.port_supports[..missing.0 as usize].into();
    frozen.ports_by_support[owner.0 as usize].retain(|port| *port != missing);
    frozen.congruence = ProjectionCongruence::new(&frozen.ports);
    assert_frozen_unsupported(
        &checker,
        &indexes,
        function,
        &mut frozen,
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        FrontendCounter::BorrowAuthoredPinUnmappedEdge,
    );
    let facts = replay_unsealed(&checker, function, &frozen, 0);
    assert_replayed(&facts, |post| {
        post.bindings.iter().any(|(_, binding)| {
            matches!(binding, BindingPost::Projected(CellPort::Edge(ObjectRef::Entry(holder), FIELD), _)
                if *holder == incoming)
        })
    });
}

fn assert_frozen_unsupported(
    checker: &BorrowChecker<'_>,
    indexes: &FxHashMap<FunctionId, SparseFunction>,
    function: &HirFunction,
    frozen: &mut SparseFunction,
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))] reason: FrontendCounter,
) {
    frozen.authored = AuthoredEvidence::Pending;

    let snapshot = Snapshot::collect(checker, function).unwrap();
    let mut fields = FxHashMap::default();
    for layout in &checker.module.structs {
        for (ordinal, field) in layout.fields.iter().enumerate() {
            fields.insert(field.id, CallField::Field(ordinal as u32));
        }
    }
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    reset_frontend_counters();
    let mut routes = Default::default();
    let mut builder = DemandBuilder::new(
        checker,
        &snapshot,
        &frozen.transfer.parameters,
        &fields,
        indexes,
        &mut routes,
        &frozen.transfer,
    );
    builder.collect_call_contracts().unwrap();
    let evidence = builder
        .author_frozen(frozen, &mut IndexCounts::default(), None)
        .unwrap();
    assert_eq!(evidence, AuthoredEvidence::Unsupported);
    assert!(evidence.declaration().is_none());
    assert!(
        checker.public_call_summaries[&function.id]
            .allocation_declaration
            .is_none()
    );
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    assert!(frontend_counter_test_values(&[reason])[0] > 0);
    frozen.authored = evidence;
}
