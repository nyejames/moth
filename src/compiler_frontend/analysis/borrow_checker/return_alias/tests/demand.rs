use super::super::index::SparseFunction;
use super::super::test_support::{
    ResultFixture, entry, facts, for_each_post, has_fresh_result, has_result_entry, named_function,
    result_objects, use_generated_call, with_results,
};
use super::{DemandKind, StructuralOutput};
use crate::compiler_frontend::public_call_summary::CallField;
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, ObjectRef, PortId, ValueSource,
};
use rustc_hash::FxHashMap;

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
        let ports = &indexes[&named_function(&checker, name).id].ports;
        let has_path = |expected: &[CallField]| {
            ports.iter().any(|port| {
            matches!(port, EntryPort::Value { parameter: 0, path } if path.as_ref() == expected)
        })
        };
        assert!(has_path(selected), "{name}");
        assert!(!has_path(sibling), "{name}");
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
