use super::super::test_support::{
    ResultFixture, cell_objects, entry, entry_value_port, facts, for_each_post,
    has_entry_cell_write, has_fresh_result, has_result_entry, named_function, result_objects,
    with_results,
};
use crate::compiler_frontend::analysis::borrow_checker::{BorrowChecker, OptionalTransferStatus};
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::public_call_summary::typed::{
    BindingPost, CellPort, CellPost, Derivation, EntryPort, ExportPort, FamilyPort, FamilyPost,
    ObjectRef, Permission, PortId, Post, ScalarSource, TypedCallAllocationFacts, ValueSource,
    declaration::AllocationDeclaration,
    guard::{Predicate, Role},
    lane::Lane,
};
use crate::compiler_frontend::public_call_summary::{
    CallAllocationAdmission, CallField, FunctionReturnAliasSummary, PublicCallParameterSummary,
    typed,
};
use std::sync::Arc;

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
                matches!(post.coverage.clauses(), [typed::OpaqueClause { destination, sources, .. }]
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
    let mut checker = fixture.checker();
    let indexes = checker.build_public_call_summaries().unwrap();
    let seed_id = named_function(&checker, "seed").id;
    let seed = facts(&checker, seed_id);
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
    assert!(
        populated_replacement,
        "the replacement installs a populated graph on the caller's cell"
    );
    let proof = indexes[&seed_id]
        .authored
        .declaration()
        .expect("shape-checked seed declaration");
    let mut sealed = checker.public_call_summaries[&seed_id].clone();
    sealed.allocation_declaration = Some(proof.clone());
    crate::compiler_frontend::public_call_summary::validate_call_allocation_transition(
        None,
        &sealed,
        Some((Some(0), false)),
    )
    .expect("nested family members use the same weak retained-field edit in both paths");
    for callee in ["take", "lookup"] {
        assert!(
            facts(&checker, named_function(&checker, callee).id)
                .success
                .can_return(),
            "{callee}"
        );
    }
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

fn with_authored_export(
    source: &str,
    name: &str,
    check: impl FnOnce(
        &TypedCallAllocationFacts,
        &Arc<AllocationDeclaration>,
        &[PublicCallParameterSummary],
    ),
) {
    let fixture = ResultFixture::new(source);
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, name);
    let index = &indexes[&function.id];
    let summary = &checker.public_call_summaries[&function.id];
    assert!(summary.allocation_declaration.is_none());
    let candidate = index.evaluate_canonical(&checker, function).unwrap();
    let proof = index
        .authored
        .declaration()
        .unwrap_or_else(|| panic!("{name}: no authored certificate for {candidate:#?}"));
    let admission = CallAllocationAdmission::new(
        &summary.parameters,
        Some(proof),
        Some(&candidate),
        Some((Some(0), false)),
        None,
    )
    .unwrap_or_else(|error| panic!("{name}: {error:?}\n{proof:#?}\n{candidate:#?}"));
    assert!(admission.has_transfer(), "{name}");
    check(&candidate, proof, &summary.parameters);
}

pub(in super::super::super) struct ReplayedOpaqueFixture(ResultFixture);

impl ReplayedOpaqueFixture {
    pub(in super::super::super) fn new() -> Self {
        Self(ResultFixture::new(
            "relay |left {I32}, right {I32}, out ~{I32}| -> {I32}:\n    return left\n;\n",
        ))
    }

    pub(in super::super::super) fn scalar() -> Self {
        Self(ResultFixture::new(
            "relay |left I32, right I32, out ~I32| -> I32:\n    return left\n;\n",
        ))
    }

    fn with_export<T>(
        &self,
        state: &super::BorrowState,
        cuts: &std::cell::RefCell<super::transfer::AuthoredCuts>,
        ports: &[EntryPort],
        captures: &[super::EntryCapture],
        check: impl FnOnce(super::BoundaryExport<'_, '_>, super::TypeId) -> T,
    ) -> T {
        let checker = ResultFixture::checker_for(&self.0.0);
        let function = named_function(&checker, "relay");
        let transfer = checker.transfer_context(function.id);
        let ty = function.return_contract.ordinary().unwrap().success()[0];
        let entries: Vec<_> = captures
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, mut entry)| {
                entry.ty = Some(ty);
                (PortId(index as u32), entry)
            })
            .collect();
        let views = super::EntryValueViews::new(state, &entries);
        check(
            super::BoundaryExport {
                checker: &checker,
                transfer: &transfer,
                state,
                acyclic: true,
                entries: &entries,
                entry_ports: ports,
                cuts: Some(cuts),
                entry_allocations: &Default::default(),
                entry_views: &views,
                retained: Default::default(),
                loans: Vec::new(),
                uncovered: Default::default(),
                post: Post::default(),
                unproved: None,
            },
            ty,
        )
    }
}

pub(in super::super::super) fn assert_loaded_opaque_exports(
    fixture: &ReplayedOpaqueFixture,
    state: &super::BorrowState,
    cuts: &std::cell::RefCell<super::transfer::AuthoredCuts>,
    ports: &[EntryPort],
    captures: &[super::EntryCapture],
    loaded: &super::state::allocation_layer::places::ResolvedPlace,
    clause: &typed::OpaqueClause,
) {
    fixture.with_export(state, cuts, ports, captures, |export, ty| {
        let rows = loaded.occurrences();
        let [typed::OpaqueSource::Value(source)] = clause.sources.values.as_slice() else {
            panic!("one selected source");
        };
        for (index, row) in rows.iter().enumerate() {
            let mut export = export.clone();
            export.result(0, ty, export.entry_views.authored_value(rows, index));
            let post = export.finish().unwrap();
            if row.view.is_some() {
                let [(_, value)] = post.results.as_slice() else {
                    panic!("captured entry alternative must stay exact");
                };
                assert_eq!(
                    value.source,
                    ValueSource::Allocation(ObjectRef::Entry(*source))
                );
                assert_eq!(value.access, clause.access);
                assert_eq!(value.dependencies, clause.sources.loans);
            } else {
                assert_eq!(post.coverage.clauses(), std::slice::from_ref(clause));
            }
        }
    });
}

pub(in super::super::super) fn assert_opaque_binding_export(
    fixture: &ReplayedOpaqueFixture,
    state: &super::BorrowState,
    cuts: &std::cell::RefCell<super::transfer::AuthoredCuts>,
    ports: &[EntryPort],
    captures: &[super::EntryCapture],
    expected: &typed::OpaqueClause,
) {
    let typed::OpaqueDestination::Location(typed::OutputPort::Binding(ObjectRef::Entry(port))) =
        &expected.destination
    else {
        panic!("expected an entry binding");
    };
    fixture.with_export(state, cuts, ports, captures, |mut export, _| {
        let [alternative] = state.binding_alternatives(super::WrapperId::current(2)) else {
            panic!("the selected delivery publishes one binding alternative");
        };
        let function = named_function(export.checker, "relay");
        export.export_opaque_binding(function, *port, alternative.keys());
        assert_eq!(
            export.finish().unwrap().coverage.clauses(),
            std::slice::from_ref(expected)
        );
    });
}

#[test]
fn keyed_and_exact_binding_predecessors_export_their_own_posts() {
    assert_joined_binding_posts(false);
}

#[test]
fn distinct_keyed_binding_prefixes_keep_their_own_cuts() {
    assert_joined_binding_posts(true);
}

fn assert_joined_binding_posts(both_keyed: bool) {
    use super::WrapperId;
    use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::{
        bindings::{BindingAlt, BindingReplacement, BindingTarget},
        publication::Replacement,
        transfer_tests::parameter_allocations,
    };
    use crate::compiler_frontend::analysis::borrow_checker::state::{Coverage, SmallSet};
    use std::cell::RefCell;
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;
    use typed::SupportId;
    use typed::declaration::{BoundaryComponent, BoundaryWitness};
    use typed::lane::{Component, Product};

    let fixture = ReplayedOpaqueFixture::new();
    let (checker, indexes) = fixture.0.indexed();
    let function = named_function(&checker, "relay");
    let parameters = &checker.public_call_summaries[&function.id].parameters;
    let support_id = SupportId(0);
    let mut index = indexes[&function.id].clone();
    let ports = [
        EntryPort::Wrapper(0),
        EntryPort::Wrapper(1),
        EntryPort::Wrapper(2),
    ];
    index.ports = ports.to_vec();
    index.ports_by_support = vec![vec![PortId(0), PortId(1), PortId(2)]];
    let support = index.project_support(support_id, function.params.iter().copied(), []);
    let wrappers = std::array::from_fn::<_, 3, _>(|i| {
        WrapperId::current(support.local_indices[&function.params[i]])
    });
    let (mut entry, _) = parameter_allocations::<3>();
    entry.track_authored_occurrences();
    let cuts = RefCell::new(super::transfer::AuthoredCuts::default());
    let target = wrappers[2];
    let owner = ObjectRef::Entry(PortId(2));
    let clause = |source| typed::OpaqueClause {
        destination: typed::OpaqueDestination::Location(typed::OutputPort::Binding(owner.clone())),
        access: Default::default(),
        sources: typed::OpaqueSources {
            links: vec![PortId(source)],
            ..Default::default()
        },
    };
    let suffixes = [
        typed::Coverage::Unresolved(vec![clause(1)]),
        if both_keyed {
            typed::Coverage::Unresolved(vec![clause(0)])
        } else {
            typed::Coverage::Complete
        },
    ];
    let publish = |state: &mut super::BorrowState, alt, replacement| {
        state.publish_captured_binding(
            target,
            SmallSet::One(BindingAlt {
                target: alt,
                origin: None,
                writable: true,
            }),
            Coverage::Complete,
            Default::default(),
            replacement,
            None,
        );
    };
    let branches = std::array::from_fn::<_, 2, _>(|i| {
        let mut branch = entry.clone();
        publish(
            &mut branch,
            BindingTarget::Link(wrappers[i]),
            BindingReplacement::Known(Replacement::Must),
        );
        if let [clause] = suffixes[i].clauses() {
            let key = cuts.borrow_mut().opaque(3, false, clause.clone());
            publish(
                &mut branch,
                BindingTarget::Link(wrappers[1 - i]),
                BindingReplacement::Opaque(key),
            );
        }
        branch
    });
    let mut joined = branches[0].clone();
    let mut reversed = branches[1].clone();
    assert!(joined.join_in_place(&branches[1]));
    assert!(reversed.join_in_place(&branches[0]));
    assert!(!joined.join_in_place(&branches[0]));
    assert_eq!(
        joined.binding_alternatives(target),
        reversed.binding_alternatives(target)
    );
    let hash = RandomState::new();
    assert_eq!(hash.hash_one(&joined), hash.hash_one(&reversed));

    let mut actual = Vec::new();
    fixture.with_export(&joined, &cuts, &ports, &[], |export, _| {
        index
            .visit_entry_binding_rows(
                function,
                &support,
                &entry,
                export,
                &index.ports_by_support[0],
                &mut |row| {
                    actual.push(row.finish()?);
                    Ok(())
                },
            )
            .unwrap();
    });
    let mut expected = Vec::new();
    for (source, coverage) in suffixes.into_iter().enumerate() {
        expected.push(Post {
            bindings: vec![(
                owner.clone(),
                BindingPost::Link(
                    ObjectRef::Entry(PortId(source as u32)),
                    typed::RetainedRoute {
                        access: typed::PathAccess {
                            restriction: Some(Permission::Writable),
                            derived_from: None,
                        },
                        dependencies: Vec::new(),
                    },
                ),
            )],
            coverage,
            ..Default::default()
        });
    }
    actual.sort_unstable();
    expected.sort_unstable();
    assert_eq!(actual, expected);
    let reach = Lane::Returning(Product::default());
    let proof = std::sync::Arc::new(AllocationDeclaration {
        ports: ports.to_vec().into(),
        port_supports: vec![support_id; ports.len()].into(),
        support_count: 1,
        outcome_reach: [reach.clone(), Lane::Bottom],
        boundary: [
            vec![BoundaryComponent {
                supports: Box::new([support_id]),
                alternatives: expected
                    .into_iter()
                    .map(|post| BoundaryWitness {
                        condition: reach.clone(),
                        post,
                    })
                    .collect(),
            }],
            Vec::new(),
        ],
        ..Default::default()
    });
    let admit = |alternatives| {
        let facts = TypedCallAllocationFacts {
            ports: ports.to_vec(),
            support_count: 1,
            success: Lane::Returning(
                Product::new(vec![Component {
                    support: support_id,
                    alternatives,
                }])
                .unwrap(),
            ),
            ..Default::default()
        };
        CallAllocationAdmission::new(
            parameters,
            Some(&proof),
            Some(&facts),
            Some((Some(0), false)),
            None,
        )
        .map(|admission| admission.has_transfer())
    };
    assert!(admit(actual.clone()).unwrap());
    let cut = actual[0].coverage.clone();
    assert!(!cut.clauses().is_empty());
    actual[1].coverage = cut;
    assert!(
        admit(actual).is_err(),
        "a sibling cut cannot cover this exact prefix"
    );

    let mut weak = joined.clone();
    publish(
        &mut weak,
        BindingTarget::OwnSlot,
        BindingReplacement::Known(Replacement::May),
    );
    assert_eq!(weak.binding_alternatives(target).len(), 3);
    assert!(
        joined
            .binding_alternatives(target)
            .iter()
            .all(|row| weak.binding_alternatives(target).contains(row))
    );
    weak.retain_captured_wrapper(target.local);
    weak.retire_binding_allocation(target.local, 4);
    let prior = target.retired(|_| true);
    assert_eq!(weak.binding_alternatives(prior).len(), 3);
    assert!(weak.binding_alternatives(target).is_empty());
    publish(
        &mut joined,
        BindingTarget::OwnSlot,
        BindingReplacement::Known(Replacement::Must),
    );
    assert!(joined.binding_alternatives(target).is_empty());
}

#[test]
fn authored_opaque_binding_dispatch_retains_the_prior_exact_dispatch_prefix() {
    use super::super::test_support::build_sparse_index_for_test;
    use crate::compiler_frontend::public_call_summary::PublicCallMutationEffect;
    use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;
    use typed::declaration::{BoundaryComponent, BoundaryWitness};
    use typed::lane::{Component, Product};
    use typed::{OpaqueClause, OpaqueDestination, OpaqueSources, OutputPort, SupportId};

    // The imported ABI supplies a bounded, unknown binding operation, not an
    // exact source-language assignment. Its seal goes through interface admission.
    let fixture = AuthoredImportFixture::new(
        "$export\nopaque_binding |dest ~I32, fallback ~I32|:\n    return\n;\n",
    );
    let mut donor_checker = ResultFixture::checker_for(&fixture.donor);
    build_sparse_index_for_test(&mut donor_checker).unwrap();
    let donor = named_function(&donor_checker, "opaque_binding");
    let mut summary = donor_checker.public_call_summaries[&donor.id].clone();
    summary.parameters[0].mutation = PublicCallMutationEffect::Writes;
    let support = SupportId(0);
    let reach = Lane::Returning(Product::default());
    let clause = |dest, fallback| OpaqueClause {
        destination: OpaqueDestination::Location(OutputPort::Binding(ObjectRef::Entry(dest))),
        access: Default::default(),
        sources: OpaqueSources {
            links: vec![fallback],
            ..Default::default()
        },
    };
    let opaque = Post {
        coverage: typed::Coverage::Unresolved(vec![clause(PortId(0), PortId(1))]),
        ..Default::default()
    };
    let donor_ports = vec![EntryPort::Wrapper(0), EntryPort::Wrapper(1)];
    summary.allocation_declaration = Some(Arc::new(AllocationDeclaration {
        ports: donor_ports.clone().into(),
        port_supports: [support, support].into(),
        support_count: 1,
        outcome_reach: [reach.clone(), Lane::Bottom],
        boundary: [
            vec![BoundaryComponent {
                supports: Box::new([support]),
                alternatives: vec![BoundaryWitness {
                    condition: reach,
                    post: opaque.clone(),
                }],
            }],
            Vec::new(),
        ],
        ..Default::default()
    }));
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        ports: donor_ports,
        support_count: 1,
        success: Lane::Returning(
            Product::new(vec![Component {
                support,
                alternatives: vec![opaque],
            }])
            .unwrap(),
        ),
        ..Default::default()
    }));
    let relay = ResultFixture(fixture.lower_relay(
        donor.id,
        summary,
        r#"
@donor opaque_binding
retarget |dest ~I32, source ~I32|:
    ~dest = source
;
relay |dest ~I32, exact ~I32, fallback ~I32|:
    retarget(~dest, ~exact)
    opaque_binding(~dest, ~fallback)
;
"#,
    ));
    let (mut checker, indexes) = relay.indexed();
    let retarget = named_function(&checker, "retarget");
    let retarget_row = indexes[&retarget.id]
        .evaluate_canonical(&checker, retarget)
        .expect("the first dispatch has a HIR-derived exact delivery");
    checker
        .public_call_summaries
        .get_mut(&retarget.id)
        .unwrap()
        .return_alias = FunctionReturnAliasSummary::Known(Box::new(retarget_row));

    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let proof = index
        .authored
        .declaration()
        .expect("composed binding certificate");
    let candidate = index
        .evaluate_canonical(&checker, function)
        .expect("replay of both dispatched effects");
    let dest = authored_port(&candidate, EntryPort::Wrapper(0));
    let exact = authored_port(&candidate, EntryPort::Wrapper(1));
    let fallback = authored_port(&candidate, EntryPort::Wrapper(2));
    let terminal = authored_port(&candidate, EntryPort::Terminal(0));
    let expected = Post {
        bindings: vec![(
            ObjectRef::Entry(dest),
            BindingPost::Link(
                ObjectRef::Entry(exact),
                typed::RetainedRoute {
                    access: typed::PathAccess {
                        restriction: Some(Permission::Writable),
                        derived_from: None,
                    },
                    dependencies: Vec::new(),
                },
            ),
        )],
        cells: vec![(
            CellPort::Terminal(terminal),
            CellPost::Replace(vec![Some(typed::ValueRef {
                source: ValueSource::Scalar(ScalarSource::Independent),
                access: Default::default(),
                dependencies: Vec::new(),
            })]),
        )],
        coverage: typed::Coverage::Unresolved(vec![clause(dest, fallback)]),
        ..Default::default()
    };
    let mut replayed = false;
    for_each_post(&candidate.success, |post| replayed |= *post == expected);
    assert!(replayed, "{candidate:#?}");
    assert!(
        proof.boundary[0].iter().any(|component| component
            .alternatives
            .iter()
            .any(|row| row.post == expected)),
        "{proof:#?}"
    );
    let parameters = &checker.public_call_summaries[&function.id].parameters;
    assert!(
        CallAllocationAdmission::new(
            parameters,
            Some(proof),
            Some(&candidate),
            Some((Some(0), false)),
            None,
        )
        .unwrap_or_else(|error| panic!("{error:?}\n{proof:#?}\n{candidate:#?}"))
        .has_transfer()
    );
}

#[test]
fn native_assignment_after_opaque_rebind_links_slots_and_writes_through_aliases() {
    use super::super::test_support::build_sparse_index_for_test;
    use crate::compiler_frontend::public_call_summary::PublicCallMutationEffect;
    use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;
    use typed::declaration::{BoundaryComponent, BoundaryWitness};
    use typed::lane::{Component, Product};
    use typed::{OpaqueClause, OpaqueDestination, OutputPort, SupportId};

    // This cut can supply a slot but no new alias. An entry alias still
    // writes through its old terminal, while the acquired slot links to source.
    let fixture = AuthoredImportFixture::new("$export\nrebind |dest ~I32|:\n    return\n;\n");
    let mut checker = ResultFixture::checker_for(&fixture.donor);
    build_sparse_index_for_test(&mut checker).unwrap();
    let donor = named_function(&checker, "rebind");
    let mut summary = checker.public_call_summaries[&donor.id].clone();
    summary.parameters[0].mutation = PublicCallMutationEffect::Writes;

    let component = |post| Component {
        support: SupportId(0),
        alternatives: vec![post],
    };
    let reach = Lane::Returning(Product::default());
    let cut = |port| OpaqueClause {
        destination: OpaqueDestination::Location(OutputPort::Binding(ObjectRef::Entry(port))),
        access: Default::default(),
        sources: Default::default(),
    };
    let opaque = Post {
        coverage: typed::Coverage::Unresolved(vec![cut(PortId(0))]),
        ..Default::default()
    };
    let ports = vec![EntryPort::Wrapper(0)];
    summary.allocation_declaration = Some(Arc::new(AllocationDeclaration {
        ports: ports.clone().into(),
        port_supports: [SupportId(0)].into(),
        support_count: 1,
        outcome_reach: [reach.clone(), Lane::Bottom],
        boundary: [
            vec![BoundaryComponent {
                supports: Box::new([SupportId(0)]),
                alternatives: vec![BoundaryWitness {
                    condition: reach,
                    post: opaque.clone(),
                }],
            }],
            Vec::new(),
        ],
        ..Default::default()
    }));
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        ports,
        support_count: 1,
        success: Lane::Returning(Product::new(vec![component(opaque)]).unwrap()),
        ..Default::default()
    }));
    let relay = ResultFixture(fixture.lower_relay(
        donor.id,
        summary,
        r#"
@donor rebind
relay |dest ~I32, source ~I32|:
    rebind(~dest)
    ~dest = source
;
"#,
    ));
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let candidate = index.evaluate_canonical(&checker, function).unwrap();
    let proof = index
        .authored
        .declaration()
        .unwrap_or_else(|| panic!("no native binding witness for {candidate:#?}"));
    let dest = authored_port(&candidate, EntryPort::Wrapper(0));
    let source = authored_port(&candidate, EntryPort::Wrapper(1));
    let terminal = CellPort::Terminal(authored_port(&candidate, EntryPort::Terminal(0)));
    let incoming = entry_value_port(&candidate.ports, 1, &[]).unwrap();
    let has_cut = |post: &Post| post.coverage.clauses() == [cut(dest)];
    let links = |post: &Post| {
        post.bindings.iter().any(|(owner, binding)| {
        *owner == ObjectRef::Entry(dest)
            && matches!(binding, BindingPost::Link(ObjectRef::Entry(port), _) if *port == source)
    })
    };
    let stores = |post: &Post, payload: ScalarSource, weak: bool| {
        post.cells.iter().any(|(cell, edit)| {
            let values = match (edit, weak) {
                (CellPost::Replace(values), false) | (CellPost::WeakJoin(values), true) => values,
                _ => return false,
            };
            cell == &terminal
                && values.iter().flatten().any(|value| {
                    matches!(&value.source, ValueSource::Scalar(actual) if *actual == payload)
                })
        })
    };
    let mut cleared_slot = false;
    let mut alias_written = false;
    let mut alias_preserved = false;
    for_each_post(&candidate.success, |post| {
        if has_cut(post) {
            cleared_slot |= links(post) && stores(post, ScalarSource::Independent, false);
            alias_written |= links(post) && stores(post, ScalarSource::EntryValue(incoming), true);
            alias_preserved |=
                post.bindings.is_empty() && stores(post, ScalarSource::EntryValue(incoming), true);
        }
    });
    assert!(
        cleared_slot && alias_written && alias_preserved,
        "{candidate:#?}"
    );
    let parameters = &checker.public_call_summaries[&function.id].parameters;
    assert!(
        CallAllocationAdmission::new(
            parameters,
            Some(proof),
            Some(&candidate),
            Some((Some(0), false)),
            None,
        )
        .unwrap_or_else(|error| panic!("{error:?}\n{proof:#?}\n{candidate:#?}"))
        .has_transfer()
    );
}

pub(in super::super::super) fn replayed_scalar_opaque_export(
    fixture: &ReplayedOpaqueFixture,
    state: &super::BorrowState,
    cuts: &std::cell::RefCell<super::transfer::AuthoredCuts>,
    ports: &[EntryPort],
    captures: &[super::EntryCapture],
    result: &super::CapturedValue,
    entry_state: &super::BorrowState,
) -> Post {
    let (checker, mut indexes) = fixture.0.indexed();
    let function = named_function(&checker, "relay");
    let index = indexes.get_mut(&function.id).unwrap();
    // Use the exact coordinates supplied to the sealed replay fixture.
    index.ports = ports.to_vec();
    index.ports_by_support = vec![vec![PortId(2)]];
    let support = index.project_support(
        typed::SupportId(0),
        function.params.iter().copied(),
        std::iter::empty(),
    );
    fixture.with_export(state, cuts, ports, captures, |mut export, ty| {
        for value in &result.alternatives {
            export.result(
                0,
                ty,
                super::BoundaryValue {
                    value,
                    route: None,
                    derivation: None,
                },
            );
        }
        let entries = export.entries;
        index
            .export_entry_cells(function, &support, entry_state, entries, &mut export, &[])
            .unwrap();
        assert!(
            export.post.cells.is_empty(),
            "an opaque cell has no concrete edit"
        );
        export.finish().unwrap()
    })
}

#[test]
fn authored_result_only_import_invoke_uses_both_original_edges() {
    use crate::compiler_frontend::analysis::borrow_checker::return_alias::index::SparseFunction;
    use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;

    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };

    let fixture = AuthoredImportFixture::new(
        r#"
$export
opaque_provider |flag Bool, left String| -> String, I32!:
    if flag:
        return left
    ;
    return! 7
;
"#,
    );
    let (donor, summary) = {
        let mut checker = ResultFixture::checker_for(&fixture.donor);
        let indexes = super::super::test_support::build_sparse_index_for_test(&mut checker)
            .expect("authored donor index");
        let function = named_function(&checker, "opaque_provider");
        let index = &indexes[&function.id];
        let mut summary = checker.public_call_summaries[&function.id].clone();
        let candidate = index.evaluate_canonical(&checker, function).unwrap();
        assert!(candidate.permissions.is_empty() && candidate.may_retain.is_empty());
        summary.allocation_declaration = index.authored.declaration().cloned();
        assert!(summary.allocation_declaration.is_some());
        summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(candidate));
        (function.id, summary)
    };
    let relay = ResultFixture(fixture.lower_relay(
        donor,
        summary,
        r#"
@donor opaque_provider
relay |flag Bool, left String, right String| -> String:
    value = opaque_provider(flag, left) catch:
        return right
    ;
    return value
;
"#,
    ));
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let proof = index
        .authored
        .declaration()
        .expect("authored Invoke certificate");
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let counters = [
        FrontendCounter::BorrowAuthoredExitAttempts,
        FrontendCounter::BorrowAuthoredExitPosts,
        FrontendCounter::BorrowAuthoredCutAlternatives,
        FrontendCounter::BorrowAuthoredCutRebases,
        FrontendCounter::BorrowAuthoredExitReachGrowth,
    ];
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    reset_frontend_counters();
    let candidate = index.evaluate_canonical(&checker, function).unwrap();
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    {
        let counts = frontend_counter_test_values(&counters);
        assert!(
            counts[0] >= 2 && counts[1] >= 2 && counts[4] >= 2,
            "{counts:?}"
        );
        reset_frontend_counters();
    }
    let summary = &checker.public_call_summaries[&function.id];
    CallAllocationAdmission::new(
        &summary.parameters,
        Some(proof),
        Some(&candidate),
        Some((Some(1), false)),
        None,
    )
    .unwrap();
    assert!(candidate.permissions.is_empty() && candidate.may_retain.is_empty());
    assert_eq!(candidate.error, Lane::Bottom);
    for parameter in [1, 2] {
        assert!(has_result_entry(&candidate, 0, &[], parameter, &[]));
    }
    let mut plain = Default::default();
    SparseFunction::build_sparse_for(
        &checker,
        0..checker.module.functions.len(),
        &mut plain,
        false,
    )
    .unwrap();
    assert!(plain[&function.id].authored.declaration().is_none());
    assert_eq!(
        plain[&function.id]
            .evaluate_canonical(&checker, function)
            .unwrap(),
        candidate,
        "ordinary replay consumes the same sealed import without collecting authored exit reach",
    );
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    assert_eq!(frontend_counter_test_values(&counters), [0; 5]);
}

fn authored_port(facts: &TypedCallAllocationFacts, coordinate: EntryPort) -> PortId {
    let index = facts
        .ports
        .iter()
        .position(|entry| *entry == coordinate)
        .unwrap_or_else(|| panic!("missing {coordinate:?} in {:?}", facts.ports));
    PortId(index as u32)
}

fn assert_wrong_witness_rejected(
    facts: &TypedCallAllocationFacts,
    proof: &AllocationDeclaration,
    parameters: &[PublicCallParameterSummary],
    mut alter: impl FnMut(&mut Post) -> bool,
) {
    let mut wrong = proof.clone();
    let mut changed = false;
    for component in &mut wrong.boundary[0] {
        for witness in &mut component.alternatives {
            changed |= alter(&mut witness.post);
        }
    }
    assert!(changed, "the negative must change an authored operation");
    let wrong = Arc::new(wrong);
    let slots = wrong
        .result_supports
        .keys()
        .filter(|(error, _)| !error)
        .count();
    let admit = |facts| {
        CallAllocationAdmission::new(
            parameters,
            Some(&wrong),
            facts,
            Some((Some(slots), false)),
            None,
        )
    };
    // The changed declaration is structurally valid; only the actual row exposes the mismatch.
    assert!(admit(None).is_ok(), "{wrong:#?}");
    assert!(admit(Some(facts)).is_err(), "{wrong:#?}");
}

#[test]
fn equal_referent_views_keep_their_own_payload_and_loan_occurrences_at_a_join() {
    assert_paired_entry_occurrences(false);
}

#[test]
fn congruent_projected_cells_keep_the_selected_holder_occurrence() {
    assert_paired_entry_occurrences(true);
}

fn assert_paired_entry_occurrences(projected: bool) {
    use super::{
        BoundaryChoice, BoundaryExport, BoundaryResult, EntryCapture, EntryOccurrence,
        EntryValueViews, visit_boundary_rows,
    };
    use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::{
        identity::{CellId, FieldKey, WrapperId},
        places::AddressSet,
        transfer_tests::parameter_allocations,
    };
    use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        CapturedValue, Coverage, ReceiverDependency, SmallSet, StoredValue, ValueAlt, ValueKind,
        ViewedValue,
    };
    use typed::SupportId;
    use typed::declaration::{BoundaryComponent, BoundaryWitness};
    use typed::lane::{Component, Product};

    let fixture = ResultFixture::new(if projected {
        "Pair = |item {I32}|\nrelay |left Pair, right Pair| -> {I32}:\n    return left.item\n;\n"
    } else {
        "relay |left {I32}, right {I32}| -> {I32}:\n    return left\n;\n"
    });
    let (checker, _) = fixture.indexed();
    let function = named_function(&checker, "relay");
    let transfer = checker.transfer_context(function.id);
    let parameters = &checker.public_call_summaries[&function.id].parameters;
    let root_ty = checker.local_types[&function.params[0]];
    let ty = function.return_contract.ordinary().unwrap().success()[0];
    let key = projected.then(|| {
        super::boundary_child(&transfer, root_ty, CallField::Field(0))
            .unwrap()
            .0
    });
    let (mut state, [holder, child, out]) = parameter_allocations::<3>();
    state.track_authored_occurrences();
    let address = |cell| AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof();
    let root = [state.entry_view_id(0), state.entry_view_id(1)];
    let nested = key.map(|_| [state.entry_view_id(2), state.entry_view_id(3)]);
    let capture = |id, view, writable, loan: Option<_>, derivation, seeded| {
        let stored = StoredValue { id, writable };
        let mut captured = CapturedValue::new(vec![stored], vec![view]);
        let deps = loan.map_or_else(Vec::new, |receiver| {
            vec![ReceiverDependency {
                entries: SmallSet::One(receiver),
                coverage: Coverage::Complete,
            }]
        });
        captured.extend_occurrences(std::iter::once(ViewedValue {
            value: ValueAlt {
                kind: ValueKind::Allocation(stored),
                deps,
            },
            view: Some(view),
            derivation,
            seeded,
            read_from: None,
            family_once: None,
        }));
        captured
    };
    for (index, view) in root.into_iter().enumerate() {
        let wrapper = WrapperId::current(index);
        state.add_view_member(view, holder);
        state.publish_store(
            &TypedStore::replace_cells(
                address(CellId::Slot(wrapper)),
                capture(holder, view, index == 1, Some(view), Some(wrapper), false),
            )
            .with_explicit_slot_payload(),
        );
    }
    if let (Some(field), Some(nested)) = (key, nested) {
        for (root, nested) in root.into_iter().zip(nested) {
            state.add_view_member(nested, child);
            state.seed_authored_projection(root, field, nested);
        }
        state.publish_store(&TypedStore::replace_cells(
            address(CellId::Projected(holder, field)),
            capture(child, nested[0], true, None, None, true),
        ));
    }
    let mut ports = Vec::new();
    let mut entries = Vec::new();
    let mut captures = Vec::new();
    for path in [false, true].into_iter().filter(|path| !path || projected) {
        for parameter in 0..2 {
            let graph = state.resolve_alloc_path(parameter, &[true; 3], key.filter(|_| path));
            let [row] = graph.occurrences() else {
                panic!("one occurrence at parameter {parameter}, projected {path}");
            };
            let ValueKind::Allocation(value) = row.value.kind else {
                unreachable!()
            };
            let entry = EntryCapture {
                value: CapturedValue {
                    values: vec![value],
                    views: graph.views,
                    occurrences: graph.occurrences,
                    ..Default::default()
                },
                ty: Some(if path { ty } else { root_ty }),
                derivation: Some(WrapperId::current(parameter)),
                ..Default::default()
            };
            let port = PortId(ports.len() as u32);
            ports.push(EntryPort::Value {
                parameter,
                path: if path {
                    Box::new([CallField::Field(0)])
                } else {
                    Box::new([])
                },
            });
            if path == projected {
                captures.push(entry.value.clone());
            }
            entries.push((port, entry));
        }
    }
    let views = EntryValueViews::new(&state, &entries);
    let cell = CellId::Projected(out, FieldKey::Field(0));
    let mut branches = captures.into_iter().map(|capture| {
        let mut branch = state.clone();
        branch.publish_store(&TypedStore::replace_cells(address(cell), capture));
        branch
    });
    let mut merged = branches.next().unwrap();
    assert!(merged.join_in_place(&branches.next().unwrap()));
    let loaded = merged.resolve_captured_allocs(&address(cell), None);
    let rows = loaded.occurrences();
    assert_eq!(rows.len(), 2);
    let result_ports = if projected {
        [PortId(2), PortId(3)]
    } else {
        [PortId(0), PortId(1)]
    };
    let result = BoundaryResult {
        slot: 0,
        ty,
        choice: Some(BoundaryChoice::Cell(cell)),
        values: Vec::new(),
        views: loaded.views.clone(),
        occurrences: loaded.occurrences.clone(),
        scalar_sources: Default::default(),
    };
    for (index, expected) in result_ports.into_iter().enumerate() {
        let loan = PortId(index as u32);
        assert_eq!(rows[index].read_from, Some((cell, index)));
        assert_eq!(
            views.route(EntryOccurrence::Payload(rows, index)),
            Some(expected)
        );
        assert_eq!(
            views.route(EntryOccurrence::Dependency(&rows[index].value.deps, 0, 0)),
            Some(loan)
        );
    }
    let export = BoundaryExport {
        checker: &checker,
        transfer: &transfer,
        state: &merged,
        acyclic: true,
        entries: &entries,
        entry_ports: &ports,
        cuts: None,
        entry_allocations: &Default::default(),
        entry_views: &views,
        retained: Default::default(),
        loans: Vec::new(),
        uncovered: Default::default(),
        post: Post::default(),
        unproved: None,
    };
    let mut posts = Vec::new();
    visit_boundary_rows(
        export,
        &[result],
        &mut Default::default(),
        &mut |row, chosen| {
            let [(_, super::BoundaryWitness::ViewedCell(index))] = chosen else {
                panic!("the result must choose its stored occurrence");
            };
            assert_eq!(*index, posts.len());
            posts.push(row.finish()?);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(posts.len(), 2);
    for (index, (expected, post)) in result_ports.into_iter().zip(&posts).enumerate() {
        let loan = PortId(index as u32);
        let value = &post.results[0].1;
        assert_eq!(
            value.source,
            ValueSource::Allocation(ObjectRef::Entry(expected))
        );
        assert_eq!(
            value.access.restriction,
            (index == 0).then_some(Permission::ReadOnly)
        );
        assert_eq!(value.access.derived_from, Some(Derivation::Entry(loan)));
        assert_eq!(
            value.dependencies,
            [typed::ReceiverDependency::Known(vec![ObjectRef::Entry(
                loan
            )])]
        );
    }
    let reach = Lane::Returning(Product::default());
    let proof = Arc::new(AllocationDeclaration {
        port_supports: vec![SupportId(0); ports.len()].into(),
        ports: ports.clone().into_boxed_slice(),
        support_count: 1,
        result_supports: [((false, 0), SupportId(0))].into(),
        outcome_reach: [reach.clone(), Lane::Bottom],
        boundary: [
            vec![BoundaryComponent {
                supports: Box::new([SupportId(0)]),
                alternatives: posts
                    .iter()
                    .cloned()
                    .map(|post| BoundaryWitness {
                        condition: reach.clone(),
                        post,
                    })
                    .collect(),
            }],
            Vec::new(),
        ],
        ..Default::default()
    });
    let admit = |alternatives| {
        let facts = TypedCallAllocationFacts {
            ports: ports.clone(),
            support_count: 1,
            success: Lane::Returning(
                Product::new(vec![Component {
                    support: SupportId(0),
                    alternatives,
                }])
                .unwrap(),
            ),
            ..Default::default()
        };
        CallAllocationAdmission::new(
            parameters,
            Some(&proof),
            Some(&facts),
            Some((Some(1), false)),
            None,
        )
        .map(|admission| admission.has_transfer())
    };
    assert!(admit(posts.clone()).unwrap());
    let other = posts[1].results[0].1.clone();
    posts[0].results[0].1.access = other.access;
    posts[0].results[0].1.dependencies = other.dependencies;
    assert!(
        admit(posts).is_err(),
        "equal referents cannot exchange access and loans"
    );
}

#[test]
fn authored_whole_formal_assignment_links_a_slot_and_writes_through_aliases() {
    with_authored_export(
        r#"
retarget |dest ~I32, source ~I32|:
    ~dest = source
;
"#,
        "retarget",
        |facts, proof, parameters| {
            let dest = authored_port(facts, EntryPort::Wrapper(0));
            let source = authored_port(facts, EntryPort::Wrapper(1));
            let terminal = CellPort::Terminal(authored_port(facts, EntryPort::Terminal(0)));
            let source_value = ValueSource::Scalar(ScalarSource::EntryValue(
                entry_value_port(&facts.ports, 1, &[]).expect("source value"),
            ));
            let owner = ObjectRef::Entry(dest);
            for role in [Role::Slot, Role::WholeAlias, Role::ProjectedAlias] {
                let product = facts
                    .success
                    .for_presentation(|test| match test {
                        Predicate::Role(port, actual) if port == dest => role == actual,
                        Predicate::Role(_, actual) => actual == Role::Slot,
                        Predicate::Writable(_) => true,
                        _ => false,
                    })
                    .unwrap_or_else(|| panic!("{role:?} must return"));
                let posts = product
                    .components()
                    .iter()
                    .flat_map(|group| &group.alternatives);
                if role == Role::Slot {
                    assert!(posts.into_iter().any(|post| post.bindings.iter().any(|(target, edit)| {
                        target == &owner && matches!(edit,
                            BindingPost::Link(ObjectRef::Entry(port), route)
                                if *port == source && route.access.restriction == Some(Permission::Writable))
                    })), "{product:#?}");
                } else {
                    let mut wrote_source = false;
                    for post in posts {
                        assert!(post.bindings.iter().all(|(target, _)| target != &owner));
                        wrote_source |= post.cells.iter().any(|(target, edit)| {
                            let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
                            target == &terminal
                                && values
                                    .iter()
                                    .flatten()
                                    .any(|value| value.source == source_value)
                        });
                    }
                    assert!(wrote_source, "{role:?}: {product:#?}");
                }
            }
            assert_wrong_witness_rejected(facts, proof, parameters, |post| {
                let Some((_, edit @ BindingPost::Link(..))) = post
                    .bindings
                    .iter_mut()
                    .find(|(target, _)| target == &owner)
                else {
                    return false;
                };
                *edit = BindingPost::OwnSlot;
                true
            });
        },
    );
}

#[test]
fn authored_replacement_retains_the_loaded_formal_after_its_payload_changes() {
    with_authored_export(
        r#"
Holder = |field I32|
retain_operand |holder ~Holder, source ~I32|:
    ~source = 7
    ~holder.field = source
;
"#,
        "retain_operand",
        |facts, proof, _| {
            assert_eq!(facts.may_retain, [1]);
            assert_eq!(
                proof.executed_retention.keys().copied().collect::<Vec<_>>(),
                [1]
            );
            let field = CellPort::Edge(entry(facts, 0, &[]).unwrap(), CallField::Field(0));
            let mut replaced = false;
            for_each_post(&facts.success, |post| {
                replaced |= post.cells.iter().any(|(target, edit)| {
                    target == &field
                        && matches!(edit, CellPost::Replace(values)
                            if matches!(values.as_slice(), [Some(value)]
                                if value.source == ValueSource::Scalar(ScalarSource::Independent)))
                });
            });
            assert!(replaced, "{facts:#?}");
        },
    );
}

#[test]
fn authored_retention_follows_a_local_pin_after_its_payload_changes() {
    with_authored_export(
        r#"
Holder = |selected I32|
Output = |item I32|
retain_pin |holder ~Holder, out ~Output|:
    alias ~= holder.selected
    ~alias = 7
    ~out.item = alias
;
"#,
        "retain_pin",
        |facts, proof, parameters| {
            assert_eq!(facts.may_retain, [0]);
            assert_eq!(
                proof.executed_retention.keys().copied().collect::<Vec<_>>(),
                [0]
            );
            let mut wrong = proof.as_ref().clone();
            wrong.executed_retention.clear();
            let wrong = Arc::new(wrong);
            assert!(
                CallAllocationAdmission::new(
                    parameters,
                    Some(&wrong),
                    Some(facts),
                    Some((Some(0), false)),
                    None,
                )
                .is_err()
            );
        },
    );
}

#[test]
fn authored_rooted_pin_write_replaces_the_retained_holder() {
    let cases = [("I32", "incoming", true), ("Input", "incoming.item", false)];
    for (incoming_type, rhs, has_roles) in cases {
        for trailing_write in ["", "    ~alias = 7\n"] {
            let source = format!(
                r#"
Holder = |selected I32|
Output = |item I32|
Input = |item I32|
retain_pin |holder ~Holder, out ~Output, incoming {incoming_type}|:
    alias ~= holder.selected
    ~alias = {rhs}
{trailing_write}    ~out.item = alias
;
"#,
            );
            with_authored_export(&source, "retain_pin", |facts, proof, parameters| {
                assert_eq!(proof.executed_retention[&2].structural_reach(), Some(true));
                if !trailing_write.is_empty() {
                    assert_eq!(facts.may_retain, [0, 2]);
                    assert_eq!(proof.executed_retention[&0].structural_reach(), Some(true));
                    return;
                }
                if has_roles {
                    let wrapper = authored_port(facts, EntryPort::Wrapper(2));
                    assert_eq!(facts.may_retain, [0, 2]);
                    for role in [Role::Slot, Role::WholeAlias, Role::ProjectedAlias] {
                        let retains_holder =
                            proof.executed_retention[&0].for_presentation(|test| {
                                matches!(test, Predicate::Role(port, actual)
                                if port == wrapper && actual == role)
                            });
                        assert_eq!(retains_holder.is_some(), role != Role::Slot);
                    }
                } else {
                    assert!(!facts.ports.contains(&EntryPort::Wrapper(2)));
                    assert_eq!(facts.may_retain, [2]);
                    assert!(!proof.executed_retention.contains_key(&0));
                    let mut widened = facts.clone();
                    widened.may_retain.insert(0, 0);
                    let admit = |declaration| {
                        CallAllocationAdmission::new(
                            parameters,
                            declaration,
                            Some(&widened),
                            Some((Some(0), false)),
                            None,
                        )
                    };
                    assert!(admit(None).is_ok(), "both retention formals are in range");
                    assert!(
                        admit(Some(proof)).is_err(),
                        "the holder is no longer retained"
                    );
                }
            });
        }
    }
}

#[test]
fn authored_write_after_acquisition_follows_the_live_link_only_in_the_slot_role() {
    with_authored_export(
        r#"
overwrite_link |dest ~I32, source ~I32|:
    ~dest = source
    ~dest = 7
;
"#,
        "overwrite_link",
        |facts, proof, parameters| {
            let dest = authored_port(facts, EntryPort::Wrapper(0));
            let source = authored_port(facts, EntryPort::Wrapper(1));
            let dest_terminal = CellPort::Terminal(authored_port(facts, EntryPort::Terminal(0)));
            let source_terminal = CellPort::Terminal(authored_port(facts, EntryPort::Terminal(1)));
            let owner = ObjectRef::Entry(dest);
            for role in [Role::Slot, Role::WholeAlias, Role::ProjectedAlias] {
                let product = facts
                    .success
                    .for_presentation(|test| match test {
                        Predicate::Role(port, actual) if port == dest => role == actual,
                        Predicate::Role(_, actual) => actual == Role::Slot,
                        Predicate::Writable(_) => true,
                        _ => false,
                    })
                    .unwrap_or_else(|| panic!("{role:?} must return"));
                let mut wrote_expected = false;
                for post in product
                    .components()
                    .iter()
                    .flat_map(|group| &group.alternatives)
                {
                    let acquired = post.bindings.iter().any(|(target, edit)| {
                        target == &owner
                            && matches!(edit, BindingPost::Link(ObjectRef::Entry(port), _)
                                if *port == source)
                    });
                    assert!(!acquired || role == Role::Slot);
                    for (target, edit) in &post.cells {
                        let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
                        let independent = values.iter().flatten().any(|value| {
                            value.source == ValueSource::Scalar(ScalarSource::Independent)
                        });
                        if role == Role::Slot {
                            wrote_expected |= acquired && target == &source_terminal && independent;
                        } else {
                            assert_ne!(target, &source_terminal);
                            wrote_expected |= target == &dest_terminal && independent;
                        }
                    }
                }
                assert!(wrote_expected, "{role:?}: {product:#?}");
            }
            assert_wrong_witness_rejected(facts, proof, parameters, |post| {
                let before = post.cells.len();
                post.cells.retain(|(target, _)| target != &source_terminal);
                post.cells.len() != before
            });
        },
    );
}

#[test]
fn authored_direct_append_names_the_entry_family_and_exact_member() {
    with_authored_export(
        r#"
append_child |rows ~{{I32}}, child {I32}|:
    ~rows.push(child)
;
"#,
        "append_child",
        |facts, proof, parameters| {
            let family = FamilyPort {
                receiver: entry(facts, 0, &[]).unwrap(),
                selector: CallField::Elem,
            };
            let child = ValueSource::Allocation(entry(facts, 1, &[]).unwrap());
            assert_eq!(facts.may_retain, [1]);
            let mut appended = false;
            let mut default_member = None;
            for_each_post(&facts.success, |post| {
                appended |= post.families.iter().any(|(target, edit)| {
                    target == &family
                        && matches!(edit, FamilyPost::Extend(members)
                            if members.iter().any(|(value, _)| value.source == child))
                });
                for (object, _) in &post.retained {
                    if matches!(object, ObjectRef::RoutedFamily(ExportPort::Cell(path), _)
                        if path.index == 0 && path.path == [CallField::Elem])
                    {
                        default_member = Some(object.clone());
                    }
                }
            });
            assert!(appended, "{facts:#?}");
            let default_member =
                default_member.expect("I1 also exports the materialised predecessor");
            let Lane::Returning(product) = &facts.success else {
                panic!("direct append must return unconditionally");
            };
            let mut components = product.components().to_vec();
            let mut changed = 0;
            for post in components
                .iter_mut()
                .flat_map(|group| &mut group.alternatives)
            {
                for (target, edit) in &mut post.families {
                    if target == &family
                        && let FamilyPost::Extend(members) = edit
                    {
                        for (value, occurrence) in members {
                            if value.source == child {
                                assert_eq!(*occurrence, typed::Occurrence::AtMostOnce);
                                *occurrence = typed::Occurrence::MaybeMany;
                                changed += 1;
                            } else if value.source
                                == ValueSource::Allocation(default_member.clone())
                            {
                                assert_eq!(*occurrence, typed::Occurrence::MaybeMany);
                            }
                        }
                    }
                }
            }
            assert_eq!(changed, 1);
            let mut widened = facts.clone();
            widened.success = Lane::Returning(typed::lane::Product::new(components).unwrap());
            let admit = |declaration| {
                CallAllocationAdmission::new(
                    parameters,
                    declaration,
                    Some(&widened),
                    Some((Some(0), false)),
                    None,
                )
            };
            assert!(admit(None).is_ok(), "widened extent is structurally valid");
            assert!(
                admit(Some(proof)).is_err(),
                "one insertion cannot prove repetition"
            );
            assert_wrong_witness_rejected(facts, proof, parameters, |post| {
                for (target, edit) in &mut post.families {
                    if target == &family
                        && let FamilyPost::Extend(members) = edit
                    {
                        let before = members.len();
                        members.retain(|(value, _)| {
                            !matches!(&value.source, ValueSource::Allocation(object)
                                if object == &default_member)
                        });
                        if members.len() != before {
                            post.retained
                                .retain(|(object, _)| object != &default_member);
                            return true;
                        }
                    }
                }
                false
            });
            assert_wrong_witness_rejected(facts, proof, parameters, |post| {
                let before = post.families.len();
                post.families.retain(|(target, _)| target != &family);
                post.families.len() != before
            });
        },
    );
}

#[test]
fn authored_repeated_append_widens_the_explicit_member() {
    with_authored_export(
        r#"
append_child |rows ~{{I32}}, child {I32}|:
    ~rows.push(child)
    ~rows.push(child)
;
"#,
        "append_child",
        |facts, proof, _| {
            let child = ValueSource::Allocation(entry(facts, 1, &[]).unwrap());
            let repeated = |post: &Post| {
                post.families.iter().any(|(_, edit)| {
                    matches!(edit, FamilyPost::Extend(members) if members.iter().any(
                        |(value, occurrence)| value.source == child
                            && *occurrence == typed::Occurrence::MaybeMany))
                })
            };
            let mut published = false;
            for_each_post(&facts.success, |post| published |= repeated(post));
            assert!(published);
            assert!(proof.boundary[0].iter().any(|group| {
                group
                    .alternatives
                    .iter()
                    .any(|witness| repeated(&witness.post))
            }));
        },
    );
}

#[test]
fn authored_scalar_append_covers_the_implicit_predecessor() {
    with_authored_export(
        "append |rows ~{I32}, value I32|:\n    ~rows.push(value)\n;\n",
        "append",
        |facts, _, _| {
            let mut covered = false;
            for_each_post(&facts.success, |post| {
                covered |= post.families.iter().any(|(_, edit)| {
                    matches!(edit, FamilyPost::Extend(members) if members.iter().any(|(value, occurrence)|
                        value.source == ValueSource::Scalar(ScalarSource::Independent)
                            && *occurrence == typed::Occurrence::MaybeMany))
                });
            });
            assert!(covered, "{facts:#?}");
        },
    );
}

#[test]
fn append_exports_the_implicit_member_and_nested_scalar_and_edge_only_edits() {
    use super::{BoundaryExport, EntryCapture, EntryValueViews, PayloadKind, ValueAlt};
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        CapturedValue, Coverage,
        allocation_layer::{
            identity::{CellId, FieldKey},
            publication::{FamilyMember, Replacement},
            transfer_tests::{parameter_allocations, writable_value},
        },
    };
    use crate::compiler_frontend::public_call_summary::CallParameterPath;

    let fixture = ResultFixture::new(
        "Inner = |value I32, heap {I32}|\nRow = |tag I32, inner Inner|\n\
         append_child |rows ~{Row}, child Row, incoming {I32}|:\n    ~rows.push(child)\n;\n",
    );
    let checker = fixture.checker();
    let function = named_function(&checker, "append_child");
    let transfer = checker.transfer_context(function.id);
    let member_type = checker.local_types[&function.params[1]];
    let ports = [0, 1, 2].map(|parameter| EntryPort::Value {
        parameter,
        path: Box::new([]),
    });
    let (entry, [holder, child, incoming]) = parameter_allocations::<3>();
    let captures = [(
        PortId(0),
        EntryCapture {
            value: writable_value(holder),
            allocation_coverage: Some(Coverage::Complete),
            ty: Some(checker.local_types[&function.params[0]]),
            ..Default::default()
        },
    )];
    let entry_allocations = [
        (holder, PortId(0)),
        (child, PortId(1)),
        (incoming, PortId(2)),
    ]
    .into_iter()
    .collect();
    let views = EntryValueViews::default();
    let routed = ObjectRef::RoutedFamily(
        ExportPort::Cell(CallParameterPath {
            index: 0,
            path: vec![CallField::Elem],
        }),
        checker.project_type(member_type).unwrap(),
    );
    let mut state = entry.clone();
    let lazy = state.alloc_child(holder, FieldKey::Elem);
    state.publish_family_members(
        &[holder],
        Coverage::Complete,
        FieldKey::Elem,
        Replacement::May,
        &[FamilyMember {
            value: writable_value(child),
            at_most_once: true,
        }],
    );
    assert!(state.retained_family_values(holder, FieldKey::Elem).any(
        |(value, _)| matches!(value.kind, PayloadKind::Allocation(member) if member.id == lazy)
    ));
    let export = |state: &super::BorrowState| {
        let mut export = BoundaryExport {
            uncovered: Default::default(),
            checker: &checker,
            transfer: &transfer,
            state,
            acyclic: true,
            entries: &captures,
            entry_ports: &ports,
            cuts: None,
            entry_allocations: &entry_allocations,
            entry_views: &views,
            retained: Default::default(),
            loans: Vec::new(),
            post: Post::default(),
            unproved: None,
        };
        export.export_entry_family(
            &entry,
            &captures[0].1,
            PortId(0),
            CallField::Elem,
            FieldKey::Elem,
            member_type,
        );
        export.finish().expect("complete plain boundary")
    };
    let unchanged = export(&state);
    assert_eq!(unchanged.retained, [(routed.clone(), None)]);
    assert!(unchanged.cells.is_empty());
    assert!(
        matches!(&unchanged.families[..], [(_, FamilyPost::Extend(members))]
        if members.len() == 2
            && members.iter().any(|(value, occurrence)| {
                value.source == ValueSource::Allocation(ObjectRef::Entry(PortId(1)))
                    && *occurrence == typed::Occurrence::AtMostOnce
            })
            && members.iter().any(|(value, occurrence)| {
                value.source == ValueSource::Allocation(routed.clone())
                    && *occurrence == typed::Occurrence::MaybeMany
            }))
    );

    let field = |ty, index| super::boundary_child(&transfer, ty, CallField::Field(index)).unwrap();
    let (tag, _) = field(member_type, 0);
    let (inner, inner_type) = field(member_type, 1);
    let (value, _) = field(inner_type, 0);
    let (heap, _) = field(inner_type, 1);
    let inner_object = ObjectRef::RoutedFamily(
        ExportPort::Cell(CallParameterPath {
            index: 0,
            path: vec![CallField::Elem],
        }),
        checker.project_type(inner_type).unwrap(),
    );
    for (path, key, selector, payload, source) in [
        (
            None,
            tag,
            CallField::Field(0),
            CapturedValue {
                alternatives: vec![ValueAlt::plain(PayloadKind::Scalar)],
                ..Default::default()
            },
            ValueSource::Scalar(ScalarSource::Independent),
        ),
        (
            Some(inner),
            value,
            CallField::Field(0),
            CapturedValue {
                alternatives: vec![ValueAlt::plain(PayloadKind::Scalar)],
                ..Default::default()
            },
            ValueSource::Scalar(ScalarSource::Independent),
        ),
        (
            Some(inner),
            heap,
            CallField::Field(1),
            CapturedValue::fresh(incoming),
            ValueSource::Allocation(ObjectRef::Entry(PortId(2))),
        ),
    ] {
        let mut changed = state.clone();
        let target = path.map_or(lazy, |field| changed.alloc_child(lazy, field));
        changed.record_constructed_value(target, key, &payload, false);
        if key == heap {
            assert!(
                changed
                    .value_cell(CellId::Projected(target, key))
                    .is_empty()
            );
            assert!(!changed.retained_edge_group(target, key).is_empty());
        }
        if let Some(path) = path {
            assert!(!changed.alloc_group_is_explicit(lazy, path));
        }
        let changed = export(&changed);
        assert_eq!(changed.families, unchanged.families);
        let receiver = if path.is_some() {
            assert!(changed.retained.contains(&(inner_object.clone(), None)));
            assert!(changed.cells.iter().any(|(cell, post)| {
                *cell == CellPort::Edge(routed.clone(), CallField::Field(1))
                    && matches!(post, CellPost::WeakJoin(values) if values.iter().flatten()
                        .any(|value| value.source == ValueSource::Allocation(inner_object.clone())))
            }));
            &inner_object
        } else {
            &routed
        };
        assert!(
            changed.cells.iter().any(|(cell, post)| {
                *cell == CellPort::Edge(receiver.clone(), selector)
                    && matches!(post, CellPost::WeakJoin(values)
                    if values.iter().flatten().any(|value| value.source == source))
            }),
            "{changed:#?}"
        );
    }
}

#[test]
fn authored_projected_pin_preserves_holder_selector_and_derivation() {
    with_authored_export(
        r#"
Pair = |pad I32, selected I32|
pin |dest ~I32, holder ~Pair|:
    ~dest = holder.selected
;
"#,
        "pin",
        |facts, proof, parameters| {
            let owner = ObjectRef::Entry(authored_port(facts, EntryPort::Wrapper(0)));
            let holder = entry(facts, 1, &[]).expect("holder allocation");
            let field = CellPort::Edge(holder, CallField::Field(1));
            let derivation = Derivation::Entry(authored_port(facts, EntryPort::Wrapper(1)));
            let mut pinned = false;
            for_each_post(&facts.success, |post| {
                pinned |= post.bindings.iter().any(|(target, edit)| {
                    target == &owner && matches!(edit, BindingPost::Projected(cell, route)
                        if cell == &field && route.access.derived_from.as_ref() == Some(&derivation))
                });
            });
            assert!(pinned, "{facts:#?}");
            assert_wrong_witness_rejected(facts, proof, parameters, |post| {
                let Some((_, BindingPost::Projected(_, route))) = post
                    .bindings
                    .iter_mut()
                    .find(|(target, _)| target == &owner)
                else {
                    return false;
                };
                route.access.derived_from.take().is_some()
            });
            let terminal = CellPort::Terminal(authored_port(facts, EntryPort::Terminal(0)));
            assert_wrong_witness_rejected(facts, proof, parameters, |post| {
                let Some((_, BindingPost::Projected(cell, _))) = post
                    .bindings
                    .iter_mut()
                    .find(|(target, _)| target == &owner)
                else {
                    return false;
                };
                *cell = terminal.clone();
                true
            });
        },
    );
}

#[test]
fn authored_write_after_projected_pin_names_the_cell_for_each_role() {
    with_authored_export(
        r#"
Pair = |pad I32, selected I32|
pin_write |dest ~I32, holder ~Pair|:
    ~dest = holder.selected
    ~dest = 7
;
"#,
        "pin_write",
        |facts, proof, parameters| {
            let dest = authored_port(facts, EntryPort::Wrapper(0));
            let owner = ObjectRef::Entry(dest);
            let field = CellPort::Edge(entry(facts, 1, &[]).unwrap(), CallField::Field(1));
            let terminal = CellPort::Terminal(authored_port(facts, EntryPort::Terminal(0)));
            for role in [Role::Slot, Role::WholeAlias, Role::ProjectedAlias] {
                let product = facts
                    .success
                    .for_presentation(|test| match test {
                        Predicate::Role(port, actual) if port == dest => role == actual,
                        Predicate::Role(_, actual) => actual == Role::Slot,
                        Predicate::Writable(_) => true,
                        _ => false,
                    })
                    .unwrap_or_else(|| panic!("{role:?} must return"));
                let mut wrote = false;
                for post in product
                    .components()
                    .iter()
                    .flat_map(|group| &group.alternatives)
                {
                    if role != Role::Slot {
                        assert!(!post.bindings.iter().any(|(target, _)| target == &owner));
                        assert!(!post.cells.iter().any(|(target, _)| target == &field));
                    }
                    let target = if role == Role::Slot {
                        &field
                    } else {
                        &terminal
                    };
                    wrote |= post.cells.iter().any(|(cell, edit)| {
                        cell == target
                            && matches!(edit, CellPost::Replace(values)
                                if matches!(values.as_slice(), [Some(value)]
                                    if value.source == ValueSource::Scalar(ScalarSource::Independent)))
                    }) && (role != Role::Slot
                        || post.bindings.iter().any(|(target, edit)| {
                            target == &owner
                                && matches!(edit, BindingPost::Projected(cell, _) if cell == &field)
                        }));
                }
                assert!(wrote, "{role:?}: {product:#?}");
            }
            assert_wrong_witness_rejected(facts, proof, parameters, |post| {
                let Some((_, edit)) = post.cells.iter_mut().find(|(target, _)| target == &field)
                else {
                    return false;
                };
                let CellPost::Replace(values) = edit else {
                    panic!("the named pinned field has a strong replacement");
                };
                *edit = CellPost::WeakJoin(std::mem::take(values));
                true
            });
        },
    );
}

fn admitted_authored_pin_or_reset(
    source: &str,
    name: &str,
    slots: usize,
) -> crate::compiler_frontend::public_call_summary::PublicCallSummary {
    use crate::compiler_frontend::public_call_summary::validate_call_allocation_transition;

    let fixture = ResultFixture::new(source);
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, name);
    let index = &indexes[&function.id];
    let mut candidate = checker.public_call_summaries[&function.id].clone();
    assert!(candidate.allocation_declaration.is_none());
    candidate.return_alias = FunctionReturnAliasSummary::Known(Box::new(
        index.evaluate_canonical(&checker, function).unwrap(),
    ));
    candidate.allocation_declaration = Some(
        index
            .authored
            .declaration()
            .unwrap_or_else(|| panic!("{name}: no authored certificate for {candidate:#?}"))
            .clone(),
    );
    validate_call_allocation_transition(None, &candidate, Some((Some(slots), false)))
        .unwrap_or_else(|error| panic!("{name}: {error:?}\n{candidate:#?}"));
    candidate
}

#[test]
fn authored_read_after_projected_pin_follows_the_address_at_use() {
    let branch = "    if choose:\n        return dest\n    ;\n";
    for (write, branch, writes_through_pin) in [
        ("~holder.selected = 7", "", false),
        ("~holder.selected = 7", branch, false),
        ("~dest = 7", branch, true),
    ] {
        let source = format!(
            r#"
Pair = |pad I32, selected I32|
pin_read |dest ~I32, holder ~Pair, choose Bool| -> I32:
    ~dest = holder.selected
    {write}
{branch}    return dest
;
"#,
        );
        assert_authored_pin_read(&source, writes_through_pin);
    }
}

fn assert_authored_pin_read(source: &str, writes_through_pin: bool) {
    let candidate = admitted_authored_pin_or_reset(source, "pin_read", 1);
    let facts = candidate.return_alias.facts().unwrap();
    let dest = authored_port(facts, EntryPort::Wrapper(0));
    let selected = entry_value_port(&facts.ports, 1, &[CallField::Field(1)]).unwrap();
    for role in [Role::Slot, Role::WholeAlias, Role::ProjectedAlias] {
        let product = facts
            .success
            .for_presentation(|test| match test {
                Predicate::Role(port, actual) if port == dest => role == actual,
                Predicate::Role(_, actual) => actual == Role::Slot,
                Predicate::Writable(_) => true,
                _ => false,
            })
            .unwrap_or_else(|| panic!("{role:?} must return"));
        let expected = ValueSource::Scalar(if role == Role::Slot || writes_through_pin {
            ScalarSource::Independent
        } else {
            ScalarSource::EntryValue(selected)
        });
        let mut returned = false;
        for post in product
            .components()
            .iter()
            .flat_map(|group| &group.alternatives)
        {
            for (slot, value) in &post.results {
                assert_eq!((*slot, &value.source), (0, &expected), "{role:?}");
                returned = true;
            }
        }
        assert!(returned, "{role:?}: {product:#?}");
    }
}

#[test]
fn authored_projected_pin_at_a_bypass_join_keeps_its_result_and_binding_together() {
    for (write, selected) in [("", true), ("        ~holder.selected = 7\n", false)] {
        let source = format!(
            r#"
Pair = |pad I32, selected I32|
pin_read |dest ~I32, holder ~Pair, choose Bool| -> I32:
    if choose:
        ~dest = holder.selected
{write}    ;
    return dest
;
"#,
        );
        let summary = admitted_authored_pin_or_reset(&source, "pin_read", 1);
        let facts = summary.return_alias.facts().unwrap();
        let dest = authored_port(facts, EntryPort::Wrapper(0));
        let old = ValueSource::Scalar(ScalarSource::EntryValue(
            entry_value_port(&facts.ports, 0, &[]).unwrap(),
        ));
        let new = ValueSource::Scalar(if selected {
            ScalarSource::EntryValue(
                entry_value_port(&facts.ports, 1, &[CallField::Field(1)]).unwrap(),
            )
        } else {
            ScalarSource::Independent
        });
        let product = facts
            .success
            .for_presentation(|test| match test {
                Predicate::Role(_, role) => role == Role::Slot,
                Predicate::Writable(_) => true,
                _ => false,
            })
            .expect("the slot role has both reaching routes");
        let mut choices = Vec::new();
        for post in product
            .components()
            .iter()
            .flat_map(|component| &component.alternatives)
        {
            let [(0, value)] = post.results.as_slice() else {
                continue;
            };
            let acquired = post.bindings.iter().any(|(wrapper, binding)| {
                *wrapper == ObjectRef::Entry(dest) && matches!(binding, BindingPost::Projected(..))
            });
            choices.push((acquired, value.source.clone()));
        }
        choices.sort_unstable();
        choices.dedup();
        assert_eq!(choices, [(false, old.clone()), (true, new)], "{write:?}");
        assert_wrong_witness_rejected(
            facts,
            summary.allocation_declaration.as_deref().unwrap(),
            &summary.parameters,
            |post| {
                if !post
                    .bindings
                    .iter()
                    .any(|(wrapper, _)| *wrapper == ObjectRef::Entry(dest))
                {
                    return false;
                }
                post.results[0].1.source = old.clone();
                true
            },
        );
    }
}

#[test]
fn authored_coupled_result_and_older_store_keep_their_writer_columns() {
    let candidate = admitted_authored_pin_or_reset(
        r#"
Holder = |item I32|
relay |holder ~Holder| -> I32:
    chosen ~= 0
    ~holder.item = chosen
    ~chosen = 7
    return chosen
;
"#,
        "relay",
        1,
    );
    let facts = candidate.return_alias.facts().unwrap();
    let cell = CellPort::Edge(entry(facts, 0, &[]).unwrap(), CallField::Field(0));
    let mut joint = false;
    for_each_post(&facts.success, |post| {
        joint |= matches!(post.results.as_slice(), [(0, value)]
            if value.source == ValueSource::Scalar(ScalarSource::Independent))
            && post.cells.iter().any(|(target, edit)| {
                target == &cell
                    && matches!(edit, CellPost::Replace(values) if matches!(
                    values.as_slice(), [Some(value)]
                        if value.source == ValueSource::Scalar(ScalarSource::Independent)))
            });
    });
    assert!(joint, "{facts:#?}");
}

#[test]
fn authored_call_clear_effect_live_admits_both_named_map_resets() {
    use crate::compiler_frontend::public_call_summary::validate_call_allocation_transition;
    use typed::PermissionTarget;

    let mut candidate = admitted_authored_pin_or_reset(
        r#"
Scores as {String = I32}
edit |scores ~Scores|:
    ~scores.clear()
;
"#,
        "edit",
        0,
    );
    let facts = candidate.return_alias.facts().unwrap();
    let receiver = entry_value_port(&facts.ports, 0, &[]).unwrap();
    let targets = [CallField::Elem, CallField::MapKey].map(|selector| FamilyPort {
        receiver: ObjectRef::Entry(receiver),
        selector,
    });
    let mut reset = [false; 2];
    for_each_post(&facts.success, |post| {
        for (target, edit) in &post.families {
            let index = targets
                .iter()
                .position(|expected| target == expected)
                .unwrap();
            assert_eq!(edit, &FamilyPost::ReplaceAll(Vec::new()));
            reset[index] = true;
        }
    });
    assert_eq!(reset, [true; 2], "{facts:#?}");
    assert!(facts.permissions.iter().any(|requirement| {
        requirement.target == PermissionTarget::Referent(receiver)
            && requirement.guard.literals().is_empty()
            && requirement.prefix.is_none()
    }));
    assert!(facts.may_retain.is_empty());

    let proof = Arc::make_mut(candidate.allocation_declaration.as_mut().unwrap());
    for component in &mut proof.boundary[0] {
        for witness in &mut component.alternatives {
            witness
                .post
                .families
                .retain(|(target, _)| target != &targets[1]);
        }
    }
    assert!(validate_call_allocation_transition(None, &candidate, Some((Some(0), false))).is_err());
}

#[test]
fn authored_scalar_replacements_distinguish_strength_and_source() {
    const SOURCE: &str = r#"
Pair = |pad I32, selected I32|
whole |dest ~I32|:
    ~dest = 7
;
named |holder ~Pair, source I32|:
    ~holder.selected = source
;
copied |dest ~I32, source I32|:
    ~dest = copy source
;
"#;
    for name in ["whole", "named", "copied"] {
        with_authored_export(SOURCE, name, |facts, proof, parameters| {
            let named = name == "named";
            let target = if named {
                CellPort::Edge(entry(facts, 0, &[]).unwrap(), CallField::Field(1))
            } else {
                CellPort::Terminal(authored_port(facts, EntryPort::Terminal(0)))
            };
            let source = ValueSource::Scalar(if named {
                ScalarSource::EntryValue(entry_value_port(&facts.ports, 1, &[]).unwrap())
            } else {
                ScalarSource::Independent
            });
            let mut replaced = false;
            for_each_post(&facts.success, |post| {
                assert!(post.bindings.is_empty(), "{name} must preserve the binding");
                replaced |= post.cells.iter().any(|(cell, edit)| {
                    cell == &target
                        && matches!(edit, CellPost::Replace(values)
                        if matches!(values.as_slice(), [Some(value)] if value.source == source))
                });
            });
            assert!(replaced, "{name}: {facts:#?}");
            assert_wrong_witness_rejected(facts, proof, parameters, |post| {
                let Some((_, edit @ CellPost::Replace(_))) =
                    post.cells.iter_mut().find(|(cell, _)| cell == &target)
                else {
                    return false;
                };
                let CellPost::Replace(values) = edit else {
                    unreachable!()
                };
                // Weakening the witness must not authorise the actual strong replacement.
                *edit = CellPost::WeakJoin(std::mem::take(values));
                true
            });
            if named {
                assert_wrong_witness_rejected(facts, proof, parameters, |post| {
                    let Some((_, CellPost::Replace(values))) =
                        post.cells.iter_mut().find(|(cell, _)| cell == &target)
                    else {
                        return false;
                    };
                    let [Some(value)] = values.as_mut_slice() else {
                        return false;
                    };
                    value.source = ValueSource::Scalar(ScalarSource::Independent);
                    true
                });
            }
        });
    }
}

#[test]
fn authored_rebind_retains_a_local_scalar_own_slot() {
    with_authored_export(
        r#"
retain |dest ~I32|:
    kept ~= 7
    ~dest = kept
;
"#,
        "retain",
        |facts, _, _| {
            let owner = ObjectRef::Entry(authored_port(facts, EntryPort::Wrapper(0)));
            let mut retained = false;
            for_each_post(&facts.success, |post| {
                for (target, edit) in &post.bindings {
                    let BindingPost::Link(source @ ObjectRef::Exact(ExportPort::Binding(0)), route) =
                        edit
                    else {
                        continue;
                    };
                    if target != &owner {
                        continue;
                    }
                    retained = true;
                    assert_eq!(
                        route.access.derived_from,
                        Some(Derivation::Retained(source.clone().into()))
                    );
                    assert!(
                        post.retained
                            .iter()
                            .any(|(object, ty)| object == source && ty.is_some())
                    );
                    assert!(
                        post.bindings
                            .contains(&(source.clone(), BindingPost::OwnSlot))
                    );
                    assert!(post.cells.iter().any(|(cell, edit)| {
                        cell == &CellPort::Slot(source.clone())
                            && matches!(edit, CellPost::Replace(values)
                            if matches!(values.as_slice(), [Some(value)]
                                if value.source == ValueSource::Scalar(ScalarSource::Independent)))
                    }));
                }
            });
            assert!(retained, "{facts:#?}");
        },
    );
}

#[test]
fn authored_projected_replacement_with_same_post_edit_fails_closed() {
    assert_unsupported_installed_post(false);
}

#[test]
fn authored_link_with_same_post_edit_fails_closed() {
    assert_unsupported_installed_post(true);
}

fn assert_unsupported_installed_post(link: bool) {
    use super::super::index::{AuthoredEvidence, SparseFunction};
    use super::super::test_support::build_sparse_index_for_test;
    use crate::compiler_frontend::public_call_summary::PublicCallMutationEffect;
    use crate::compiler_frontend::tests::hir_fixture_support::AuthoredImportFixture;
    use typed::declaration::{BoundaryComponent, BoundaryWitness};
    use typed::lane::{Component, Product};
    use typed::{
        PathAccess, PermissionRequirement, PermissionTarget, RetainedRoute, SupportId, ValueRef,
    };

    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };

    let (source, relay) = if link {
        (
            r#"
$export
Item = |text String|
$export
effect |dest ~Item, replacement ~Item, marker String|:
    ~replacement.text = marker
    ~dest = replacement
;
"#,
            r#"
@donor Item, effect
relay |dest ~Item, replacement ~Item, marker String| -> String:
    effect(~dest, ~replacement, marker)
    return dest.text
;
"#,
        )
    } else {
        (
            r#"
$export
Item = |text String|
$export
Holder = |item Item|
$export
effect |dest ~Holder, replacement ~Item, marker String|:
    ~replacement.text = marker
    ~dest.item = replacement
;
"#,
            r#"
@donor Item, Holder, effect
relay |dest ~Holder, replacement ~Item, marker String| -> String:
    effect(~dest, ~replacement, marker)
    return dest.item.text
;
"#,
        )
    };

    let fixture = AuthoredImportFixture::new(source);
    let (donor, summary) = {
        let mut checker = ResultFixture::checker_for(&fixture.donor);
        build_sparse_index_for_test(&mut checker).expect("donor index");
        let function = named_function(&checker, "effect");
        let selector = CallField::Field(0);
        let value = |parameter| EntryPort::Value {
            parameter,
            path: Box::default(),
        };
        let replacement = PortId(0);
        let marker = PortId(1);
        let source_cell = PortId(2);
        let mut ports = vec![value(1), value(2), EntryPort::Edge(replacement, selector)];
        let object = ObjectRef::Entry;
        let store = |source| {
            CellPost::Replace(vec![Some(ValueRef {
                source: ValueSource::Allocation(object(source)),
                access: Default::default(),
                dependencies: Vec::new(),
            })])
        };
        let permission = |port| PermissionRequirement {
            target: PermissionTarget::Cell(port),
            guard: Default::default(),
            prefix: None,
        };
        let mut permissions = vec![permission(source_cell)];
        let mut post = Post {
            cells: vec![(CellPort::Edge(object(replacement), selector), store(marker))],
            ..Default::default()
        };
        if link {
            let dest = PortId(3);
            let source = PortId(4);
            ports.extend([EntryPort::Wrapper(0), EntryPort::Wrapper(1)]);
            post.bindings.push((
                object(dest),
                BindingPost::Link(
                    object(source),
                    RetainedRoute {
                        access: PathAccess {
                            restriction: Some(Permission::Writable),
                            derived_from: None,
                        },
                        dependencies: Vec::new(),
                    },
                ),
            ));
        } else {
            let dest = PortId(3);
            let dest_cell = PortId(4);
            ports.extend([value(0), EntryPort::Edge(dest, selector)]);
            post.cells
                .push((CellPort::Edge(object(dest), selector), store(replacement)));
            permissions.push(permission(dest_cell));
        }

        // Keep both operations in one exact imported alternative. A native
        // donor also has write-through arms, which don't exercise the Link.
        let support = SupportId(0);
        let reach = Lane::Returning(Product::default());
        let proof = AllocationDeclaration {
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
            permissions: permissions.clone(),
            ..Default::default()
        };
        let donor = TypedCallAllocationFacts {
            ports,
            support_count: 1,
            success: Lane::Returning(
                Product::new(vec![Component {
                    support,
                    alternatives: vec![post],
                }])
                .unwrap(),
            ),
            permissions,
            ..Default::default()
        };
        let mut summary = checker.public_call_summaries[&function.id].clone();
        for parameter in &mut summary.parameters[..2] {
            parameter.mutation = PublicCallMutationEffect::Writes;
        }
        summary.allocation_declaration = Some(Arc::new(proof));
        summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(donor));
        (function.id, summary)
    };
    let relay = ResultFixture(fixture.lower_relay(donor, summary, relay));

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
    {
        let reason = if link {
            FrontendCounter::BorrowAuthoredLoadMutatedBinding
        } else {
            FrontendCounter::BorrowAuthoredLoadMutatedReplacement
        };
        assert!(
            frontend_counter_test_values(&[reason])[0] > 0,
            "missing same-post rejection counter (Link = {link})"
        );
    }

    let mut plain = Default::default();
    SparseFunction::build_sparse_for(
        &checker,
        0..checker.module.functions.len(),
        &mut plain,
        false,
    )
    .unwrap();
    let candidate = plain[&function.id]
        .evaluate_canonical(&checker, function)
        .expect("plain replay must follow the installed address");
    let summary = &checker.public_call_summaries[&function.id];
    assert!(summary.allocation_declaration.is_none());
    assert!(
        CallAllocationAdmission::new(
            &summary.parameters,
            None,
            Some(&candidate),
            Some((Some(1), false)),
            None,
        )
        .unwrap_or_else(|error| panic!("{error:?}\n{candidate:#?}"))
        .has_transfer()
    );
    let product = candidate
        .success
        .for_presentation(|test| match test {
            Predicate::Role(_, actual) => actual == Role::Slot,
            Predicate::Writable(_) => true,
            _ => false,
        })
        .expect("disjoint writable slots must return");
    let marker = entry(&candidate, 2, &[]).expect("marker entry port");
    let mut returned = false;
    for post in product
        .components()
        .iter()
        .flat_map(|group| &group.alternatives)
    {
        for (slot, value) in &post.results {
            assert_eq!(*slot, 0);
            assert_eq!(
                value.source,
                ValueSource::Allocation(marker.clone()),
                "{post:#?}"
            );
            returned = true;
        }
    }
    assert!(returned, "{product:#?}");
}
