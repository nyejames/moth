use super::super::test_support::{
    ResultFixture, cell_objects, entry, facts, for_each_post, has_entry_cell_write,
    has_fresh_result, has_result_entry, result_objects, with_results,
};
use crate::compiler_frontend::analysis::borrow_checker::{BorrowChecker, OptionalTransferStatus};
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, EntryPort, FamilyPort, FamilyPost, ObjectRef, PortId,
    TypedCallAllocationFacts, ValueSource, lane::Lane,
};
use crate::compiler_frontend::public_call_summary::{CallField, FunctionReturnAliasSummary, typed};

#[test]
fn result_without_registered_nominal_identity_keeps_its_opaque_footprint() {
    use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
    use crate::compiler_frontend::tests::hir_fixture_support::lower_hir;
    use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;

    let (ast, mut paths, mut strings) = parse_single_file_ast(
        "Link = |items {I32}|\nwrap |items {I32}| -> Link:\n    return Link(items)\n;\n",
    );
    let packages = default_external_package_registry(&mut strings);
    let hir = lower_hir(ast, &mut strings, &mut paths, &packages);
    let mut checker = BorrowChecker::new(&hir, &hir.type_environment, &packages, &paths, &strings);
    let wrap = hir
        .functions
        .iter()
        .find(|function| {
            hir.side_table
                .resolve_function_name(function.id, &paths, &strings)
                == Some("wrap")
        })
        .unwrap();
    let result = wrap.return_contract.ordinary().unwrap().success()[0];
    assert!(checker.project_type(result).is_none());
    checker.build_public_call_summaries().unwrap();
    let facts = checker.public_call_summaries[&wrap.id]
        .return_alias
        .facts()
        .unwrap();
    let typed::lane::Lane::Returning(product) = &facts.success else {
        panic!(
            "the unresolved result must not erase its continuation: {:?}",
            facts.success
        );
    };
    let source = facts
        .ports
        .iter()
        .position(|port| matches!(port, EntryPort::Value { parameter: 0, path } if path.is_empty()))
        .expect("the borrowed child has a named source");
    assert!(
        product
            .components()
            .iter()
            .flat_map(|component| &component.alternatives)
            .any(|post| {
                matches!(post.coverage.clauses(), [typed::OpaqueClause { destination, sources }]
            if *destination == typed::OpaqueDestination::Location(typed::OutputPort::Result(0))
                && sources.values == [typed::OpaqueSource::Value(PortId(source as u32))])
            })
    );
}

// A recursive callee first publishes only its `none` exit. Its `Some(holder)` exit appears
// after its own summary becomes known, which resolves the caller's payload holder.
const RECURSIVE_PICK: &str = r#"
pick |again Bool, holder ~Link| -> Link?:
    if again:
        if pick(false, ~holder) is none:
            return holder
        ;
    ;
    return none
;
"#;

const WRITE_THROUGH_PICK: &str = r#"
through |holder ~Link, first {I32}, next {I32}, flag Bool| -> Link?:
    writer ~= pick(flag, ~holder)?
    ~holder.items = first
    ~writer.items = next
    return writer
;
"#;

const MUTUAL_PING: &str = r#"
ping |depth I32, holder ~Link| -> Link?:
    if depth > 0:
        return pong(depth - 1, ~holder)
    ;
    return none
;
"#;

const MUTUAL_PONG: &str = r#"
pong |depth I32, holder ~Link| -> Link?:
    if depth is 1:
        return holder
    ;
    return ping(depth, ~holder)
;
"#;

const WRITE_THROUGH_PING: &str = r#"
relay |holder ~Link, next {I32}| -> Link?:
    writer ~= ping(3, ~holder)?
    ~writer.items = next
    return writer
;
"#;

fn recursive_module(declarations: &[&str]) -> String {
    let mut source = String::from("Link = |items {I32}|\n");
    for declaration in declarations {
        source.push_str(declaration);
    }
    source
}

const SLOT_OR_ALIAS_STASH: &str = r#"
stash |flag Bool, left ~Left, right ~Right, incoming {I32}| -> {I32}:
    writer ~= {0}
    if flag:
        ready = gate()
        ~writer = left.items
    else
        ~writer = {0}
    ;
    ~writer = right.items
    ~writer = identity(incoming)
    size = writer.length()
    return right.items
;
"#;

#[test]
fn indexed_paths_preserve_slot_order_and_projected_overwrite() {
    with_results(
        r#"
Link = |items {I32}|

wrap |items {I32}| -> Link:
    temp = Link(items)
    return temp
;

wrap_copy |items {I32}| -> Link:
    return Link(copy items)
;

shared_view |items {I32}| -> Link:
    view = items
    return Link(view)
;

changed_field |items {I32}| -> Link:
    value ~= Link(items)
    writer ~= value.items
    ~writer = {7}
    return value
;

unwrap_link |link Link| -> {I32}:
    return link.items
;

unwrap_temp |items {I32}| -> {I32}:
    return Link(items).items
;

ordered |first {I32}, second {I32}| -> I32, {I32}, {I32}:
    return 1, second, copy first
;

recursive |items {I32}| -> Link:
    return recursive(items)
;
"#,
        |function, checker| {
            let items = [CallField::Field(0)];
            let facts_for = |name| facts(checker, function(name));
            let wrap = facts_for("wrap");
            assert!(has_fresh_result(wrap, 0, &[]), "wrap facts: {wrap:#?}");
            assert!(has_result_entry(facts_for("wrap"), 0, &items, 0, &[]));
            assert!(has_fresh_result(facts_for("wrap_copy"), 0, &items));
            assert!(has_result_entry(
                facts_for("unwrap_link"),
                0,
                &[],
                0,
                &items
            ));
            assert!(has_result_entry(facts_for("unwrap_temp"), 0, &[], 0, &[]));
            assert!(has_result_entry(facts_for("ordered"), 1, &[], 1, &[]));
            assert!(has_fresh_result(facts_for("ordered"), 2, &[]));
            assert!(has_fresh_result(facts_for("changed_field"), 0, &items));
            assert!(!has_result_entry(
                facts_for("changed_field"),
                0,
                &items,
                0,
                &[]
            ));
            assert!(has_result_entry(
                facts_for("shared_view"),
                0,
                &items,
                0,
                &[]
            ));
            assert_eq!(facts_for("recursive").success, Lane::Bottom);
        },
    );
}

#[test]
fn separate_exits_and_value_if_keep_same_execution_pairs_through_forwarding_and_copy() {
    for (body, shared_body) in [
        (
            "    if flag:\n        return Pair(a, {2})\n    ;\n    return Pair({3}, b)\n",
            "    if flag:\n        return Pair(a, b)\n    ;\n    return Pair({3}, b)\n",
        ),
        (
            "    chosen Pair = if flag:\n        then Pair(a, {2})\n    else\n        then Pair({3}, b)\n    ;\n    return Pair(chosen.left, chosen.right)\n",
            "    chosen Pair = if flag:\n        then Pair(a, b)\n    else\n        then Pair({3}, b)\n    ;\n    return Pair(chosen.left, chosen.right)\n",
        ),
    ] {
        for (body, shares) in [(body, false), (shared_body, true)] {
            let source = format!(
                r#"
Pair = |left {{I32}}, right {{I32}}|

forward |flag Bool, items {{I32}}| -> Pair:
    selected = select(flag, items, items)
    return copy selected
;

select |flag Bool, a {{I32}}, b {{I32}}| -> Pair:
{body};
"#
            );
            with_results(&source, |function, checker| {
                let left = [CallField::Field(0)];
                let right = [CallField::Field(1)];
                let selected = facts(checker, function("select"));
                assert!(
                    has_result_entry(selected, 0, &left, 1, &[]),
                    "missing left source: {selected:#?}"
                );
                assert!(
                    has_result_entry(selected, 0, &right, 2, &[]),
                    "missing right source: {selected:#?}"
                );
                let (a, b) = (
                    entry(selected, 1, &[]).unwrap(),
                    entry(selected, 2, &[]).unwrap(),
                );
                let mut together = false;
                for_each_post(&selected.success, |post| {
                    together |= result_objects(selected, post, 0, &left).contains(&a)
                        && result_objects(selected, post, 0, &right).contains(&b);
                });
                assert_eq!(together, shares, "selected facts: {selected:#?}");
                let forwarded = facts(checker, function("forward"));
                let mut shares_object = false;
                for_each_post(&forwarded.success, |post| {
                    let b = result_objects(forwarded, post, 0, &right);
                    shares_object |= result_objects(forwarded, post, 0, &left)
                        .iter()
                        .any(|a| !a.is_family() && b.contains(a));
                });
                assert_eq!(shares_object, shares, "forwarded facts: {forwarded:#?}");
                assert!(has_fresh_result(forwarded, 0, &left));
                assert!(has_fresh_result(forwarded, 0, &right));
            });
        }
    }
}

#[test]
fn pairs_from_different_exits_do_not_become_transitive_after_substitution() {
    with_results(
        r#"
Triple = |left {I32}, middle {I32}, right {I32}|

select |flag Bool, a {I32}, b {I32}, c {I32}, d {I32}| -> Triple:
    if flag:
        return Triple(a, b, {3})
    ;
    return Triple({1}, c, d)
;

forward |flag Bool, items {I32}, others {I32}| -> Triple:
    selected = select(flag, items, items, others, others)
    return copy selected
;
"#,
        |function, checker| {
            let forwarded = facts(checker, function("forward"));
            let mut pairs = [false; 3];
            for_each_post(&forwarded.success, |post| {
                let [left, middle, right] = [0, 1, 2]
                    .map(|field| result_objects(forwarded, post, 0, &[CallField::Field(field)]));
                for (index, (a, b)) in [(&left, &middle), (&middle, &right), (&left, &right)]
                    .into_iter()
                    .enumerate()
                {
                    pairs[index] |= a.iter().any(|a| !a.is_family() && b.contains(a));
                }
            });
            assert_eq!(pairs, [true, true, false]);
        },
    );
}

#[test]
fn stores_are_lane_specific_and_catch_projects_failure_stores_to_its_own_success() {
    with_results(
        r#"
fail_after_write |rows ~{{I32}}, child {I32}, ok Bool| -> I32, Error!:
    if ok:
        return 7
    ;
    ~rows.push(child)
    return! Error("failed")
;

write_on_success |rows ~{{I32}}, child {I32}, ok Bool| -> I32, Error!:
    if ok:
        ~rows.push(child)
        return 7
    ;
    return! Error("failed")
;

caught |rows ~{{I32}}, child {I32}, ok Bool| -> I32:
    status = fail_after_write(~rows, child, ok) catch then 0
    return status
;
"#,
        |function, checker| {
            let transports = |facts: &TypedCallAllocationFacts, lane: &Lane| {
                let family = FamilyPort {
                    receiver: entry(facts, 0, &[]).unwrap(),
                    selector: CallField::Elem,
                };
                let child = entry(facts, 1, &[]).unwrap();
                let mut found = false;
                for_each_post(lane, |post| {
                    found |= post.families.iter().any(|(target, update)| {
                        let (FamilyPost::Extend(values) | FamilyPost::ReplaceAll(values)) = update;
                        *target == family
                            && values.iter().any(|(value, _)| {
                                value.source == ValueSource::Allocation(child.clone())
                            })
                    });
                });
                found
            };
            let failure = facts(checker, function("fail_after_write"));
            assert!(failure.success.can_return() && failure.error.can_return());
            assert!(!transports(failure, &failure.success));
            assert!(transports(failure, &failure.error));
            let success = facts(checker, function("write_on_success"));
            assert!(transports(success, &success.success));
            assert!(!transports(success, &success.error));
            let caught = facts(checker, function("caught"));
            assert!(transports(caught, &caught.success));
            assert_eq!(caught.error, Lane::Bottom);
        },
    );
}

#[test]
fn captured_option_payload_and_new_stored_subtree_keep_distinct_store_coordinates() {
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        BorrowState, CapturedValue, Coverage, StoredValue,
        allocation_layer::identity::{CellId, FieldKey},
        allocation_layer::places::AddressSet,
        layout::UNKNOWN_ORDER_KEY,
        store::TypedStore,
    };
    use crate::compiler_frontend::analysis::borrow_checker::transfer::OperationView;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::EntryCapture;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_match::{
        ExplicitMatchInput, match_typed_lane,
    };
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::{
        CapturedCallBatch, CapturedDestination, apply_captured_call_batch,
    };
    use crate::compiler_frontend::canonical_type_identity::{
        CanonicalBuiltinType, CanonicalTypeIdentity,
    };
    use crate::compiler_frontend::datatypes::ids::TypeId;
    use crate::compiler_frontend::public_call_summary::CallResultPath;
    use crate::compiler_frontend::public_call_summary::typed::{
        CellPort, CellPost, ExportPort, ObjectRef, PathAccess, PortId, Post, SupportId, ValueRef,
        ValueSource,
        lane::{Component, Lane, Product},
    };

    let mut state = BorrowState::new_uninitialized(6);
    let [
        option,
        original,
        previous_items,
        new_items,
        _result_slot,
        original_items,
    ] = std::array::from_fn(|index| {
        state.initialize_parameter(index);
        state.local_alloc_ids(index).0[0]
    });
    let replacement = state.call_site_id(
        5,
        false,
        0,
        false,
        crate::compiler_frontend::hir::ids::BlockId(0),
        &Default::default(),
    );
    let payload = CallField::Payload {
        variant: 1,
        field: 0,
    };
    let option_key = FieldKey::Payload {
        variant: 1,
        field: 0,
    };
    let items_key = FieldKey::Field(0);
    let stored = |id| StoredValue { id, writable: true };
    for (holder, key, value) in [
        (option, option_key, original),
        (original, items_key, original_items),
        (replacement, items_key, original_items),
    ] {
        let address = AddressSet::from_cells([CellId::Projected(holder, key)], Coverage::Complete)
            .with_singleton_proof();
        state.publish_store(&TypedStore::replace_cells(
            address,
            CapturedValue::new(vec![stored(value)], Vec::new()),
        ));
    }
    let mut old_payload = state.resolve_place_path(0, &[true; 6], [option_key]);
    state.load_place_content(&mut old_payload, &[true; 6], false);
    let captured_original = old_payload.content.unwrap().ids[0];
    assert_eq!(captured_original, original);

    let returned = ObjectRef::Exact(ExportPort::Result(CallResultPath {
        slot: 0,
        path: Vec::new(),
    }));
    let value = |source| ValueRef {
        source: ValueSource::Allocation(source),
        access: PathAccess {
            restriction: None,
            derived_from: None,
        },
        dependencies: Vec::new(),
    };
    let entry = |port| ObjectRef::Entry(PortId(port));
    let replace = |holder, field, source| {
        (
            CellPort::Edge(holder, field),
            CellPost::Replace(vec![Some(value(source))]),
        )
    };
    let post = Post {
        cells: vec![
            replace(entry(0), payload, returned.clone()),
            replace(entry(1), CallField::Field(0), entry(2)),
            replace(returned.clone(), CallField::Field(0), entry(3)),
        ],
        results: vec![(0, value(returned.clone()))],
        retained: vec![(
            returned.clone(),
            Some(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Range)),
        )],
        ..Default::default()
    };
    let lane = Lane::Returning(
        Product::new(vec![Component {
            support: SupportId(0),
            alternatives: vec![post],
        }])
        .unwrap(),
    );
    let capture = |id| EntryCapture {
        ty: Some(TypeId(0)),
        writable: Some(true),
        value: CapturedValue::new(vec![stored(id)], Vec::new()),
        allocation_coverage: Some(Coverage::Complete),
        ..Default::default()
    };
    let mut matched = match_typed_lane(
        &ExplicitMatchInput {
            state: &state,
            entries: &[
                capture(option),
                capture(captured_original),
                capture(previous_items),
                capture(new_items),
            ],
            retained: &[(returned, capture(replacement))],
            uncertainty: &[],
        },
        &lane,
    )
    .unwrap();
    let post = matched
        .pop()
        .unwrap()
        .components
        .pop()
        .unwrap()
        .alternatives
        .pop()
        .unwrap();
    let operations = OperationView {
        local_ids: &[
            crate::compiler_frontend::hir::ids::LocalId(0),
            crate::compiler_frontend::hir::ids::LocalId(1),
            crate::compiler_frontend::hir::ids::LocalId(2),
            crate::compiler_frontend::hir::ids::LocalId(3),
            crate::compiler_frontend::hir::ids::LocalId(4),
            crate::compiler_frontend::hir::ids::LocalId(5),
        ],
        local_indices: &Default::default(),
        local_mutable: &[true; 6],
        local_has_in_place_mutation_surface: &[true; 6],
        block_successors: &Default::default(),
        local_first_write_order: &[0; 6],
        acyclic_entry_block: None,
        entry_roots: None,
    };
    apply_captured_call_batch(
        operations,
        CapturedCallBatch {
            post,
            destinations: [CapturedDestination::Define(4)].into_iter().collect(),
            member_reads: Default::default(),
            checkpoints: Vec::new(),
            detachment: None,
        },
        [],
        UNKNOWN_ORDER_KEY,
        &mut state,
    )
    .unwrap();
    assert_eq!(state.local_alloc_ids(4).0, [replacement]);
    let read = |local, path: &[FieldKey]| {
        let mut place = state.resolve_place_path(local, &[true; 6], path.iter().copied());
        state.load_place_content(&mut place, &[true; 6], false);
        place.content.unwrap().ids
    };
    assert_eq!(read(0, &[option_key, items_key]), [new_items]);
    assert_eq!(read(1, &[items_key]), [previous_items]);
}

#[test]
fn a_result_and_projected_store_share_one_retained_object() {
    with_results(
        r#"
Link = |items {I32}|
Outer = |link Link|

replace |outer ~Outer, items {I32}| -> Link:
    fresh ~= Link(items)
    ~outer.link = fresh
    return fresh
;

through_call |outer ~Outer, items {I32}| -> Link:
    return replace(~outer, items)
;
"#,
        |function, checker| {
            let field = CallField::Field(0);
            for name in ["replace", "through_call"] {
                let facts = facts(checker, function(name));
                let store = CellPort::Edge(entry(facts, 0, &[]).unwrap(), field);
                let nested = entry(facts, 1, &[]).unwrap();
                let mut shared = false;
                for_each_post(&facts.success, |post| {
                    let stored = cell_objects(post, &store).unwrap_or_default();
                    shared |= result_objects(facts, post, 0, &[]).iter().any(|result| {
                        matches!(result, ObjectRef::Exact(_))
                            && stored.contains(result)
                            && cell_objects(post, &CellPort::Edge(result.clone(), field))
                                .is_some_and(|values| values.contains(&nested))
                    });
                });
                assert!(shared, "{name}");
            }
        },
    );
}

#[test]
fn returned_option_payload_keeps_the_caller_argument_borrowed() {
    let fixture = ResultFixture::new(
        r#"
Link = |items {I32}|

stop || -> !:
    assert(false, "missing link")
;

unwrap_link |maybe Link?| -> Link:
    if maybe is:
        |present| => return present
        none => stop()
    ;
;

probe || -> I32:
    source ~Link? = Link({1})
    view = unwrap_link(source)
    return view.items.length()
;

~[:[probe()]]
"#,
    );
    fixture.with_results(|function, checker| {
        let unwrap_link = function("unwrap_link");
        assert!(has_result_entry(
            facts(checker, unwrap_link),
            0,
            &[],
            0,
            &[CallField::Payload {
                variant: 1,
                field: 0
            }],
        ));

        let argument = checker
            .module
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .find_map(|statement| match &statement.kind {
                HirStatementKind::Call {
                    target: CallTarget::Local(id),
                    args,
                    ..
                } if *id == unwrap_link => Some(checker.module.expressions.values(*args)[0]),
                _ => None,
            })
            .expect("probe calls unwrap_link");
        let report = fixture
            .checker()
            .run_cold()
            .expect("the caller can read the returned payload after the call");
        assert_eq!(
            report
                .analysis
                .value_fact(argument)
                .unwrap()
                .optional_transfer,
            OptionalTransferStatus::Borrow
        );
    });
}

#[test]
fn a_write_through_a_holder_a_recursive_callee_resolves_later_converges_monotonically() {
    // Before the fix, the first pass published `first` because the unresolved payload write was
    // dropped. The resolved write is strong, so publication then narrowed and was rejected.
    with_results(
        &recursive_module(&[RECURSIVE_PICK, WRITE_THROUGH_PICK]),
        |function, checker| {
            let facts = facts(checker, function("through"));
            let items: (usize, &[CallField]) = (0, &[CallField::Field(0)]);
            assert!(has_entry_cell_write(facts, items, Some((2, &[]))));
            assert!(!has_entry_cell_write(facts, items, Some((1, &[]))));
            let payload = CallField::Payload {
                variant: 1,
                field: 0,
            };
            assert!(has_result_entry(facts, 0, &[payload], 0, &[]));
        },
    );
}

#[test]
fn recursive_summaries_reach_the_same_fixed_point_across_definition_orders() {
    // Definition order is the worklist's initial order, and it also decides which caller is
    // re-queued first when a recursive callee widens.
    let declarations = [
        RECURSIVE_PICK,
        WRITE_THROUGH_PICK,
        MUTUAL_PING,
        MUTUAL_PONG,
        WRITE_THROUGH_PING,
    ];
    let names = ["pick", "through", "ping", "pong", "relay"];
    let mut orders = Vec::new();
    for rotation in 0..declarations.len() {
        let mut order = declarations.to_vec();
        order.rotate_left(rotation);
        orders.push(order.clone());
        order.reverse();
        orders.push(order);
    }
    let mut expected = None;
    for order in orders {
        with_results(&recursive_module(&order), |function, checker| {
            let summaries =
                names.map(|name| checker.public_call_summaries[&function(name)].clone());
            match &expected {
                None => expected = Some(summaries),
                Some(expected) => assert_eq!(expected, &summaries),
            }
        });
    }
    let expected = expected.unwrap();
    let relay = match &expected[4].return_alias {
        FunctionReturnAliasSummary::Known(facts) => facts,
        other => panic!("relay should publish a known summary, got {other:?}"),
    };
    assert!(has_entry_cell_write(
        relay,
        (0, &[CallField::Field(0)]),
        Some((1, &[]))
    ));
}

#[test]
fn a_slot_assigned_a_place_writes_through_it_like_a_defined_alias() {
    // `~writer = box.items` turns the plain slot into an alias, so the next assignment stores
    // `incoming` into `box.items`. Treating it as a rebind would publish the entry items.
    with_results(
        r#"
Box = |items {I32}|

stash |box ~Box, incoming {I32}| -> {I32}:
    writer ~= {0}
    ~writer = box.items
    ~writer = incoming
    size = writer.length()
    return box.items
;

stash_after_self_update |box ~Box, incoming {I32}| -> {I32}:
    writer ~= {0}
    ~writer = writer
    ~writer = box.items
    ~writer = incoming
    size = writer.length()
    return box.items
;
"#,
        |function, checker| {
            for name in ["stash", "stash_after_self_update"] {
                let facts = facts(checker, function(name));
                assert!(has_result_entry(facts, 0, &[], 1, &[]), "{name}");
                assert!(
                    !has_result_entry(facts, 0, &[], 0, &[CallField::Field(0)]),
                    "{name}"
                );
            }
        },
    );
}

#[test]
fn projected_aliases_acquired_on_different_branches_keep_their_own_selectors() {
    // The two acquisitions select `items` at different ordinals. Merging their captured
    // holders would apply each selector to both holders and store heap data into scalar `pad`.
    with_results(
        r#"
Left = |items {I32}, pad I32|
Right = |pad I32, items {I32}|

stash |flag Bool, left ~Left, right ~Right| -> I32:
    writer ~= {0}
    if flag:
        ~writer = left.items
    else
        ~writer = right.items
    ;
    ~writer = {7}
    return writer.length()
;
"#,
        |function, checker| {
            let facts = facts(checker, function("stash"));
            assert!(has_entry_cell_write(
                facts,
                (1, &[CallField::Field(0)]),
                None
            ));
            assert!(has_entry_cell_write(
                facts,
                (2, &[CallField::Field(1)]),
                None
            ));
            for (parameter, ordinal) in [(1, 1), (2, 0)] {
                let pad = CellPort::Edge(
                    entry(facts, parameter, &[]).unwrap(),
                    CallField::Field(ordinal),
                );
                for_each_post(&facts.success, |post| {
                    assert!(post.cells.iter().all(|(target, _)| *target != pad));
                });
            }
        },
    );
}

#[test]
fn a_joined_slot_alternative_still_acquires_an_assigned_alias_in_every_order() {
    // After the join `writer` is a slot on one path and an alias of `left.items` on the other.
    // The slot path aliases `right.items` and stores `incoming` there; the alias path writes
    // through `left.items`. `gate` resolves late in some orders, so the slot path is first seen
    // alone, and the final summary must not depend on that.
    let declarations = [
        "gate || -> I32:\n    return seed()\n;\n",
        "seed || -> I32:\n    return 1\n;\n",
        "identity |value {I32}| -> {I32}:\n    return value\n;\n",
        SLOT_OR_ALIAS_STASH,
    ];
    let mut expected = None;
    for rotation in 0..declarations.len() {
        for reverse in [false, true] {
            let mut order = declarations.to_vec();
            order.rotate_left(rotation);
            if reverse {
                order.reverse();
            }
            let source = format!(
                "Left = |items {{I32}}|\nRight = |items {{I32}}|\n\n{}",
                order.join("\n")
            );
            with_results(&source, |function, checker| {
                let summary = checker.public_call_summaries[&function("stash")].clone();
                match &expected {
                    None => expected = Some(summary),
                    Some(expected) => assert_eq!(expected, &summary),
                }
            });
        }
    }
    let FunctionReturnAliasSummary::Known(facts) = &expected.unwrap().return_alias else {
        panic!("stash should publish a known summary");
    };
    assert!(has_result_entry(facts, 0, &[], 3, &[]));
    assert!(has_result_entry(facts, 0, &[], 2, &[CallField::Field(0)]));
}

#[test]
fn elements_captured_from_one_fresh_collection_atom_are_not_must_aliases() {
    // Both captures carry the single `Fresh` atom at `Elem`, which stands for every element.
    // Replacing one capture's field must not strongly kill the other capture's items.
    with_results(
        r#"
Box = |items {I32}|

build || -> {Box}:
    return {Box({1}), Box({2})}
;

probe |incoming {I32}| -> {I32}:
    boxes ~= build()
    first ~= boxes.get(0) catch:
        return incoming
    ;
    second = boxes.get(1) catch:
        return incoming
    ;
    ~first.items = incoming
    return second.items
;
"#,
        |function, checker| {
            // The catch exits return `incoming`, so a fresh object can only come from the normal exit.
            assert!(has_fresh_result(facts(checker, function("probe")), 0, &[]));
        },
    );
}

#[test]
fn replacing_an_empty_caller_cell_keeps_member_success_reachable() {
    let fixture = ResultFixture::new(
        r#"
Box = |items {I32}|

seed |boxes ~{Box}|:
    ~boxes = {Box({0})}
;

take || -> I32, Error!:
    boxes ~{Box} = {}
    seed(~boxes)
    removed ~= ~boxes.remove(0) catch |err|:
        return! err
    ;
    ~removed.items = {1}
    return removed.items.length()
;

lookup || -> I32, Error!:
    boxes ~{Box} = {}
    seed(~boxes)
    found = boxes.get(0)!
    return found.items.length()
;
"#,
    );
    fixture.with_results(|function, checker| {
        let seed = facts(checker, function("seed"));
        let mut populated_replacement = false;
        for_each_post(&seed.success, |post| {
            for (port, edit) in &post.families {
                if port.selector == CallField::Elem
                    && matches!(edit, FamilyPost::ReplaceAll(members) if !members.is_empty())
                    && post.cells.iter().any(|(cell, edit)| {
                        matches!(cell, CellPort::Terminal(_))
                            && matches!(edit, CellPost::Replace(values) if values.iter().flatten().any(|value| {
                                value.source == ValueSource::Allocation(port.receiver.clone())
                            }))
                    })
                {
                    populated_replacement = true;
                }
            }
        });
        assert!(populated_replacement, "the replacement installs a populated graph on the caller's cell");
        for callee in ["take", "lookup"] {
            assert!(facts(checker, function(callee)).success.can_return(), "{callee}");
        }
    });
}

#[test]
fn resultless_replacement_publishes_the_authored_cell_write() {
    with_results(
        r#"
Holder = |items {I32}|
replace |holder ~Holder, source {I32}|:
    ~holder.items = source
;
"#,
        |function, checker| {
            let facts = facts(checker, function("replace"));
            let holder = entry(facts, 0, &[]).expect("holder coordinate");
            let source = entry(facts, 1, &[]).expect("source coordinate");
            let field = CellPort::Edge(holder, CallField::Field(0));
            assert_eq!(facts.may_retain, [1]);
            assert!(!facts.permissions.is_empty());
            let mut visited = false;
            for_each_post(&facts.success, |post| {
                visited = true;
                assert!(post.cells.iter().any(|(target, edit)| {
                    target == &field && matches!(
                        edit,
                        CellPost::Replace(values) if matches!(
                            values.as_slice(),
                            [Some(value)] if value.source == ValueSource::Allocation(source.clone())
                        )
                    )
                }));
            });
            assert!(visited, "a returning replacement has a cell post");
        },
    );
}
