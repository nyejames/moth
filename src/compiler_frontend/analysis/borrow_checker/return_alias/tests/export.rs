use super::super::support::tests::{assert_snapshot_facts, compare_snapshot_reports};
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
    guard::{Predicate, Role},
    lane::Lane,
};
use crate::compiler_frontend::public_call_summary::{
    CallAllocationAdmission, CallField, FunctionReturnAliasSummary, typed,
};

#[test]
fn result_without_registered_nominal_identity_keeps_its_opaque_footprint() {
    use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
    use crate::compiler_frontend::tests::hir_fixture_support::lower_hir;
    use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;

    let (ast, mut paths, mut strings) = parse_single_file_ast(
        r#"Link = (items [I32])
wrap {left [I32], right [I32], branch Bool  -> Link:
    if branch {
        return Link(left)
    }
    return Link(right)
}
"#,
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
    assert_snapshot_facts(
        checker.public_call_summaries[&wrap.id]
            .return_alias
            .facts()
            .unwrap(),
        &typed::lane::with_reference_snapshot_fold(|| {
            let mut reference =
                BorrowChecker::new(&hir, &hir.type_environment, &packages, &paths, &strings);
            reference.build_public_call_summaries().unwrap();
            reference.public_call_summaries[&wrap.id]
                .return_alias
                .facts()
                .unwrap()
                .clone()
        }),
    );
    let facts = checker.public_call_summaries[&wrap.id]
        .return_alias
        .facts()
        .unwrap();
    for parameter in [0, 1] {
        let source = entry_value_port(&facts.ports, parameter, &[])
            .expect("the borrowed child has a named source");
        let mut found = false;
        for_each_post(&facts.success, |post| {
            found |= matches!(
                post.coverage.clauses(),
                [typed::OpaqueClause { destination, sources, .. }]
                    if *destination
                        == typed::OpaqueDestination::Location(typed::OutputPort::Result(0))
                        && sources.values == [typed::OpaqueSource::Value(source)]
            );
        });
        assert!(
            found,
            "opaque result must name the arm's source {parameter}"
        );
    }
}

// A recursive callee first publishes only its `none` exit. Its `Some(holder)` exit appears
// after its own summary becomes known, which resolves the caller's payload holder.
const RECURSIVE_PICK: &str = r#"
pick {again Bool, holder ~Link  -> Link?:
    if again {
        if pick(false, ~holder) is none {
            return holder
        }
    }
    return none
}
"#;

const WRITE_THROUGH_PICK: &str = r#"
forward {holder ~Link, first [I32], next [I32], flag Bool  -> Link?:
    writer ~= pick(flag, ~holder)?
    ~holder.items = first
    ~writer.items = next
    return writer
}
"#;

const MUTUAL_PING: &str = r#"
ping {depth I32, holder ~Link  -> Link?:
    if depth > 0 {
        return pong(depth - 1, ~holder)
    }
    return none
}
"#;

const MUTUAL_PONG: &str = r#"
pong {depth I32, holder ~Link  -> Link?:
    if depth is 1 {
        return holder
    }
    return ping(depth, ~holder)
}
"#;

const WRITE_THROUGH_PING: &str = r#"
relay {holder ~Link, next [I32]  -> Link?:
    writer ~= ping(3, ~holder)?
    ~writer.items = next
    return writer
}
"#;

fn recursive_module(declarations: &[&str]) -> String {
    let mut source = String::from("Link = (items [I32])\n");
    for declaration in declarations {
        source.push_str(declaration);
    }
    source
}

const SLOT_OR_ALIAS_STASH: &str = r#"
stash {flag Bool, left ~Left, right ~Right, incoming [I32]  -> [I32]:
    writer ~= [0]
    if flag {
        ready = gate()
        ~writer = left.items
    else:
        ~writer = [0]
    }
    ~writer = right.items
    ~writer = identity(incoming)
    size = writer.length()
    return right.items
}
"#;

#[test]
fn indexed_paths_preserve_slot_order_and_projected_overwrite() {
    with_results(
        r#"
Link = (items [I32])

wrap {items [I32]  -> Link:
    temp = Link(items)
    return temp
}

wrap_copy {items [I32]  -> Link:
    return Link(copy items)
}

shared_view {items [I32]  -> Link:
    view = items
    return Link(view)
}

changed_field {items [I32]  -> Link:
    value ~= Link(items)
    writer ~= value.items
    ~writer = [7]
    return value
}

unwrap_link {link Link  -> [I32]:
    return link.items
}

unwrap_temp {items [I32]  -> [I32]:
    return Link(items).items
}

ordered {first [I32], second [I32]  -> I32, [I32], [I32]:
    return 1, second, copy first
}

recursive {items [I32]  -> Link:
    return recursive(items)
}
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
            "    if flag {\n        return Pair(a, [2])\n    }\n    return Pair([3], b)\n",
            "    if flag {\n        return Pair(a, b)\n    }\n    return Pair([3], b)\n",
        ),
        (
            "    chosen Pair = if flag {\n        then Pair(a, [2])\n    else:\n        then Pair([3], b)\n    }\n    return Pair(chosen.left, chosen.right)\n",
            "    chosen Pair = if flag {\n        then Pair(a, b)\n    else:\n        then Pair([3], b)\n    }\n    return Pair(chosen.left, chosen.right)\n",
        ),
    ] {
        for (body, shares) in [(body, false), (shared_body, true)] {
            let source = format!(
                r#"
Pair = (left [I32], right [I32])

forward {{flag Bool, items [I32]  -> Pair:
    selected = select(flag, items, items)
    return copy selected
}}

select {{flag Bool, a [I32], b [I32]  -> Pair:
{body}}}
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
Triple = (left [I32], middle [I32], right [I32])

select {flag Bool, a [I32], b [I32], c [I32], d [I32]  -> Triple:
    if flag {
        return Triple(a, b, [3])
    }
    return Triple([1], c, d)
}

forward {flag Bool, items [I32], others [I32]  -> Triple:
    selected = select(flag, items, items, others, others)
    return copy selected
}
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
fail_after_write {rows ~[[I32]], child [I32], ok Bool  -> I32, Error!:
    if ok {
        return 7
    }
    ~rows.push(child)
    return! Error("failed")
}

write_on_success {rows ~[[I32]], child [I32], ok Bool  -> I32, Error!:
    if ok {
        ~rows.push(child)
        return 7
    }
    return! Error("failed")
}

caught {rows ~[[I32]], child [I32], ok Bool  -> I32:
    status = fail_after_write(~rows, child, ok) catch then 0
    return status
}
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
fn snapshots_keep_joint_store_results_and_split_invoke_arity() {
    let fixture = ResultFixture::new(
        r#"
Item = (tag I32)
Holder = (item Item)
replace {dst ~Holder, x Item, y Item, choose_x Bool :
    if choose_x {
        ~dst.item = x
        return
    }
    ~dst.item = y
}
produce {dst ~Holder, x Item, y Item, choose_x Bool, fail Bool  -> Item, I32, Error!:
    if fail {
        return! Error("failed before writing")
    }
    if choose_x {
        ~dst.item = x
        return x, 7
    }
    ~dst.item = y
    return y, 7
}
relay {dst ~Holder, x Item, y Item, choose_x Bool, fail Bool  -> Item:
    value, status = produce(~dst, x, y, choose_x, fail) catch {
        return dst.item
    }
    return value
}
loan_or_fallback {items [I32], fallback I32  -> I32:
    return items.get(0) catch then fallback
}
stop {  -> !:
    loop true {
        io.line("no continuation")
    }
}
"#,
    );
    let report = compare_snapshot_reports(&fixture);
    let checker = fixture.checker();
    let facts_for = |name| {
        report.analysis.public_call_summaries[&named_function(&checker, name).id]
            .return_alias
            .facts()
            .unwrap()
    };
    let replace = facts_for("replace");
    assert_eq!(replace.success.structural_reach(), Some(true));
    assert_eq!(replace.success.result_extent(), 0);
    assert_eq!(replace.error, Lane::Bottom);
    assert!(replace.executed_may_retain(1));
    assert!(replace.executed_may_retain(2));
    assert!(!replace.permissions.is_empty());
    let target = CellPort::Edge(entry(replace, 0, &[]).unwrap(), CallField::Field(0));
    for parameter in [1, 2] {
        let source = entry(replace, parameter, &[]).unwrap();
        let mut stored = false;
        for_each_post(&replace.success, |post| {
            assert!(post.results.is_empty());
            stored |= cell_objects(post, &target).is_some_and(|objects| objects.contains(&source));
        });
        assert!(stored, "zero-slot post must keep store source {parameter}");
    }
    assert!(facts_for("stop").is_transfer_bottom());

    let produce = facts_for("produce");
    assert_eq!(produce.success.result_extent(), 2);
    assert_eq!(produce.error.result_extent(), 1);
    assert!(produce.success.can_return() && produce.error.can_return());
    let destination = CellPort::Edge(entry(produce, 0, &[]).unwrap(), CallField::Field(0));
    for parameter in [1, 2] {
        let source = ValueSource::Allocation(entry(produce, parameter, &[]).unwrap());
        let mut reaches_joint_post = false;
        for_each_post(&produce.success, |post| {
            reaches_joint_post |= post
                .results
                .iter()
                .any(|(slot, result)| *slot == 0 && result.source == source)
                && post.cells.iter().any(|(cell, store)| {
                    cell == &destination
                        && matches!(store, CellPost::Replace(values)
                            if values.iter().flatten().any(|value| value.source == source))
                });
        });
        assert!(
            reaches_joint_post,
            "source {parameter} must store and return together"
        );
    }
    for_each_post(&produce.error, |post| {
        assert!(!post.cells.iter().any(|(cell, _)| cell == &destination));
    });
    use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
    let producer_id = named_function(&checker, "produce").id;
    let relay_fn = named_function(&checker, "relay");
    assert!(
        checker
            .collect_reachable_blocks(relay_fn)
            .unwrap()
            .iter()
            .any(|id| {
                matches!(
                    &checker.block_by_id_or_error(*id, relay_fn.id).unwrap().terminator,
                    HirTerminator::Invoke {
                        operation: HirFallibleOperation::Call { target: CallTarget::Local(id), .. },
                        ..
                    } if *id == producer_id
                )
            })
    );
    let relay = facts_for("relay");
    assert_eq!(relay.success.result_extent(), 1);
    assert_eq!(relay.error, Lane::Bottom);
    assert!(has_result_entry(relay, 0, &[], 0, &[CallField::Field(0)]));

    let mut returned_loan = false;
    let mut returned_without_loan = false;
    for_each_post(&facts_for("loan_or_fallback").success, |post| {
        for (_, result) in &post.results {
            returned_loan |= !result.dependencies.is_empty();
            returned_without_loan |= result.dependencies.is_empty();
        }
    });
    assert!(returned_loan && returned_without_loan);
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
Link = (items [I32])
Outer = (link Link)

replace {outer ~Outer, items [I32]  -> Link:
    fresh ~= Link(items)
    ~outer.link = fresh
    return fresh
}

through_call {outer ~Outer, items [I32]  -> Link:
    return replace(~outer, items)
}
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
Link = (items [I32])

stop {  -> !:
    assert(false, "missing link")
}

unwrap_link {maybe Link?  -> Link:
    if maybe {
        case |present|: return present
        case none: stop()
    }
}

probe {  -> I32:
    source ~Link? = Link([1])
    view = unwrap_link(source)
    return view.items.length()
}

$runtime
[:[probe()]]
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

        let (call, argument) = checker
            .module
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .find_map(|statement| match &statement.kind {
                HirStatementKind::Call {
                    target: CallTarget::Local(id),
                    args,
                    ..
                } if *id == unwrap_link => {
                    Some((statement.id, checker.module.expressions.values(*args)[0]))
                }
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
                .statement_fact(call)
                .and_then(|fact| fact.values.get(argument))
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
            let facts = facts(checker, function("forward"));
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
    let names = ["pick", "forward", "ping", "pong", "relay"];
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
Box = (items [I32])

stash {box ~Box, incoming [I32]  -> [I32]:
    writer ~= [0]
    ~writer = box.items
    ~writer = incoming
    size = writer.length()
    return box.items
}

stash_after_self_update {box ~Box, incoming [I32]  -> [I32]:
    writer ~= [0]
    ~writer = writer
    ~writer = box.items
    ~writer = incoming
    size = writer.length()
    return box.items
}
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
Left = (items [I32], pad I32)
Right = (pad I32, items [I32])

stash {flag Bool, left ~Left, right ~Right  -> I32:
    writer ~= [0]
    if flag {
        ~writer = left.items
    else:
        ~writer = right.items
    }
    ~writer = [7]
    return writer.length()
}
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
        "gate {  -> I32:\n    return seed()\n}\n",
        "seed {  -> I32:\n    return 1\n}\n",
        "identity {value [I32]  -> [I32]:\n    return value\n}\n",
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
                "Left = (items [I32])\nRight = (items [I32])\n\n{}",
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
Box = (items [I32])

build {  -> [Box]:
    return [Box([1]), Box([2])]
}

probe {incoming [I32]  -> [I32]:
    boxes ~= build()
    first ~= boxes.get(0) catch {
        return incoming
    }
    second = boxes.get(1) catch {
        return incoming
    }
    ~first.items = incoming
    return second.items
}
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
Box = (items [I32])

seed {boxes ~[Box] :
    ~boxes = [Box([0])]
}

take {  -> I32, Error!:
    boxes ~[Box] = []
    seed(~boxes)
    removed ~= ~boxes.remove(0) catch |err| {
        return! err
    }
    ~removed.items = [1]
    return removed.items.length()
}

lookup {  -> I32, Error!:
    boxes ~[Box] = []
    seed(~boxes)
    found = boxes.get(0)!
    return found.items.length()
}
"#,
    );
    let mut checker = fixture.checker();
    checker.build_public_call_summaries().unwrap();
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
fn resultless_replacement_publishes_the_cell_write() {
    with_results(
        r#"
Holder = (items [I32])
replace {holder ~Holder, source [I32] :
    ~holder.items = source
}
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

fn with_replayed_export(source: &str, name: &str, check: impl FnOnce(&TypedCallAllocationFacts)) {
    let candidate = admitted_replay(source, name, 0);
    check(candidate.return_alias.facts().unwrap());
}

#[test]
fn imported_result_only_invoke_uses_both_original_edges() {
    use crate::compiler_frontend::tests::hir_fixture_support::ImportedCallFixture;

    let fixture = ImportedCallFixture::new(
        r#"
$export
opaque_provider {flag Bool, left String  -> String, I32!:
    if flag {
        return left
    }
    return! 7
}
"#,
    );
    let (donor, summary) = {
        let mut checker = ResultFixture::checker_for(&fixture.donor);
        let indexes = super::super::test_support::build_sparse_index_for_test(&mut checker)
            .expect("donor index");
        let function = named_function(&checker, "opaque_provider");
        let index = &indexes[&function.id];
        let mut summary = checker.public_call_summaries[&function.id].clone();
        let candidate = index.evaluate_canonical(&checker, function).unwrap();
        assert!(candidate.permissions.is_empty() && candidate.may_retain.is_empty());
        summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(candidate));
        (function.id, summary)
    };
    let relay = ResultFixture(fixture.lower_relay(
        donor,
        summary,
        r#"
@donor opaque_provider
relay {flag Bool, left String, right String  -> String:
    value = opaque_provider(flag, left) catch {
        return right
    }
    return value
}
"#,
    ));
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let candidate = index.evaluate_canonical(&checker, function).unwrap();
    let summary = &checker.public_call_summaries[&function.id];
    CallAllocationAdmission::new(
        &summary.parameters,
        Some(&candidate),
        Some((Some(1), false)),
    )
    .unwrap();
    assert!(candidate.permissions.is_empty() && candidate.may_retain.is_empty());
    assert_eq!(candidate.error, Lane::Bottom);
    for parameter in [1, 2] {
        assert!(has_result_entry(&candidate, 0, &[], parameter, &[]));
    }
}

fn coordinate_port(facts: &TypedCallAllocationFacts, coordinate: EntryPort) -> PortId {
    let index = facts
        .ports
        .iter()
        .position(|entry| *entry == coordinate)
        .unwrap_or_else(|| panic!("missing {coordinate:?} in {:?}", facts.ports));
    PortId(index as u32)
}

#[test]
fn entry_views_route_only_unambiguous_predecessor_values() {
    use super::{CapturedValue, EntryCapture, EntryValueViews, PayloadKind, ValueAlt};
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        StoredValue, allocation_layer::transfer_tests::parameter_allocations,
    };

    let (mut state, [allocation]) = parameter_allocations::<1>();
    let [left, right] = [0, 1].map(|port| {
        let view = state.entry_view_id(port);
        state.add_view_member(view, allocation);
        view
    });
    let stored = StoredValue {
        id: allocation,
        writable: true,
    };
    let value = ValueAlt::plain(PayloadKind::Allocation(stored));
    let capture = |view| EntryCapture {
        value: CapturedValue::new(vec![stored], vec![view]),
        ..Default::default()
    };
    let entries = [(PortId(0), capture(left)), (PortId(1), capture(right))];
    let views = EntryValueViews::new(&state, &entries);
    assert_eq!(views.route(&state, &value, [left]), Some(PortId(0)));
    assert_eq!(views.route(&state, &value, [right]), Some(PortId(1)));
    assert_eq!(views.route(&state, &value, [left, right]), None);

    let repeated = [(PortId(0), capture(left)), (PortId(1), capture(left))];
    let views = EntryValueViews::new(&state, &repeated);
    assert_eq!(views.route(&state, &value, [left]), None);
}

#[test]
fn whole_formal_assignment_links_a_slot_and_writes_through_aliases() {
    with_replayed_export(
        r#"
retarget {dest ~I32, source ~I32 :
    ~dest = source
}
"#,
        "retarget",
        |facts| {
            let dest = coordinate_port(facts, EntryPort::Wrapper(0));
            let source = coordinate_port(facts, EntryPort::Wrapper(1));
            let terminal = CellPort::Terminal(coordinate_port(facts, EntryPort::Terminal(0)));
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
        },
    );
}

#[test]
fn replacement_retains_the_loaded_formal_after_its_payload_changes() {
    with_replayed_export(
        r#"
Holder = (field I32)
retain_operand {holder ~Holder, source ~I32 :
    ~source = 7
    ~holder.field = source
}
"#,
        "retain_operand",
        |facts| {
            assert_eq!(facts.may_retain, [1]);
            // The loaded formal is retained, and the only executed writes are
            // the source terminal and the destination field edge. Both exact
            // cells must appear as permission targets.
            let holder = entry_value_port(&facts.ports, 0, &[]).expect("holder value port");
            let destination_edge =
                coordinate_port(facts, EntryPort::Edge(holder, CallField::Field(0)));
            let source_terminal = coordinate_port(facts, EntryPort::Terminal(1));
            let mut permission_targets: Vec<_> = facts
                .permissions
                .iter()
                .map(|requirement| requirement.target.clone())
                .collect();
            permission_targets.sort_unstable();
            permission_targets.dedup();
            let mut expected_targets = vec![
                typed::PermissionTarget::Cell(destination_edge),
                typed::PermissionTarget::Cell(source_terminal),
            ];
            expected_targets.sort_unstable();
            assert_eq!(permission_targets, expected_targets, "{facts:#?}");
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
fn retention_follows_a_local_pin_after_its_payload_changes() {
    with_replayed_export(
        r#"
Holder = (selected I32)
Output = (item I32)
retain_pin {holder ~Holder, out ~Output :
    alias ~= holder.selected
    ~alias = 7
    ~out.item = alias
}
"#,
        "retain_pin",
        |facts| assert_eq!(facts.may_retain, [0]),
    );
}

#[test]
fn rooted_pin_write_changes_which_formals_are_retained() {
    let cases = [("I32", "incoming", true), ("Input", "incoming.item", false)];
    for (incoming_type, rhs, has_roles) in cases {
        for trailing_write in ["", "    ~alias = 7\n"] {
            let source = format!(
                r#"
Holder = (selected I32)
Output = (item I32)
Input = (item I32)
retain_pin {{holder ~Holder, out ~Output, incoming {incoming_type} :
    alias ~= holder.selected
    ~alias = {rhs}
{trailing_write}    ~out.item = alias
}}
"#,
            );
            with_replayed_export(&source, "retain_pin", |facts| {
                if has_roles || !trailing_write.is_empty() {
                    assert_eq!(facts.may_retain, [0, 2]);
                } else {
                    assert!(!facts.ports.contains(&EntryPort::Wrapper(2)));
                    assert_eq!(facts.may_retain, [2]);
                }
            });
        }
    }
}

#[test]
fn write_after_acquisition_follows_the_live_link_only_in_the_slot_role() {
    with_replayed_export(
        r#"
overwrite_link {dest ~I32, source ~I32 :
    ~dest = source
    ~dest = 7
}
"#,
        "overwrite_link",
        |facts| {
            let dest = coordinate_port(facts, EntryPort::Wrapper(0));
            let source = coordinate_port(facts, EntryPort::Wrapper(1));
            let dest_terminal = CellPort::Terminal(coordinate_port(facts, EntryPort::Terminal(0)));
            let source_terminal =
                CellPort::Terminal(coordinate_port(facts, EntryPort::Terminal(1)));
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
        },
    );
}

#[test]
fn direct_append_exports_the_entry_member_and_implicit_predecessor() {
    with_replayed_export(
        r#"
append_child {rows ~[[I32]], child [I32] :
    ~rows.push(child)
}
"#,
        "append_child",
        |facts| {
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
            assert!(
                default_member.is_some(),
                "exports the materialised predecessor"
            );
        },
    );
}

#[test]
fn repeated_append_widens_the_explicit_member() {
    with_replayed_export(
        r#"
append_child {rows ~[[I32]], child [I32] :
    ~rows.push(child)
    ~rows.push(child)
}
"#,
        "append_child",
        |facts| {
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
        },
    );
}

#[test]
fn scalar_append_covers_the_implicit_predecessor() {
    with_replayed_export(
        "append {rows ~[I32], value I32 :\n    ~rows.push(value)\n}\n",
        "append",
        |facts| {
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
    use super::{BoundaryExport, EntryCapture, EntryValueViews, GuardFacts, PayloadKind, ValueAlt};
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
        "Inner = (value I32, heap [I32])\nRow = (tag I32, inner Inner)\n\
         append_child {rows ~[Row], child Row, incoming [I32] :\n    ~rows.push(child)\n}\n",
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
    let facts = GuardFacts::default();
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
            facts: &facts,
            entry_ports: &ports,
            entry_allocations: &entry_allocations,
            entry_views: &views,
            retained: Default::default(),
            retained_cells: Default::default(),
            untouched: Vec::new(),
            loans: Vec::new(),
            post: Post::default(),
        };
        export.export_entry_family(
            &entry,
            &captures[0].1,
            PortId(0),
            CallField::Elem,
            FieldKey::Elem,
            member_type,
        );
        export.finish()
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
fn projected_pin_preserves_holder_selector_and_derivation() {
    with_replayed_export(
        r#"
Pair = (pad I32, selected I32)
pin {dest ~I32, holder ~Pair :
    ~dest = holder.selected
}
"#,
        "pin",
        |facts| {
            let owner = ObjectRef::Entry(coordinate_port(facts, EntryPort::Wrapper(0)));
            let holder = entry(facts, 1, &[]).expect("holder allocation");
            let field = CellPort::Edge(holder, CallField::Field(1));
            let derivation = Derivation::Entry(coordinate_port(facts, EntryPort::Wrapper(1)));
            let mut pinned = false;
            for_each_post(&facts.success, |post| {
                pinned |= post.bindings.iter().any(|(target, edit)| {
                    target == &owner && matches!(edit, BindingPost::Projected(cell, route)
                        if cell == &field && route.access.derived_from.as_ref() == Some(&derivation))
                });
            });
            assert!(pinned, "{facts:#?}");
        },
    );
}

#[test]
fn write_after_projected_pin_names_the_cell_for_each_role() {
    with_replayed_export(
        r#"
Pair = (pad I32, selected I32)
pin_write {dest ~I32, holder ~Pair :
    ~dest = holder.selected
    ~dest = 7
}
"#,
        "pin_write",
        |facts| {
            let dest = coordinate_port(facts, EntryPort::Wrapper(0));
            let owner = ObjectRef::Entry(dest);
            let field = CellPort::Edge(entry(facts, 1, &[]).unwrap(), CallField::Field(1));
            let terminal = CellPort::Terminal(coordinate_port(facts, EntryPort::Terminal(0)));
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
        },
    );
}

fn admitted_replay(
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
    candidate.return_alias = FunctionReturnAliasSummary::Known(Box::new(
        index.evaluate_canonical(&checker, function).unwrap(),
    ));
    validate_call_allocation_transition(None, &candidate, Some((Some(slots), false)))
        .unwrap_or_else(|error| panic!("{name}: {error:?}\n{candidate:#?}"));
    candidate
}

#[test]
fn read_after_projected_pin_follows_the_address_at_use() {
    let branch = "    if choose {\n        return dest\n    }\n";
    for (write, branch, writes_through_pin) in [
        ("~holder.selected = 7", "", false),
        ("~holder.selected = 7", branch, false),
        ("~dest = 7", branch, true),
    ] {
        let source = format!(
            r#"
Pair = (pad I32, selected I32)
pin_read {{dest ~I32, holder ~Pair, choose Bool  -> I32:
    ~dest = holder.selected
    {write}
{branch}    return dest
}}
"#,
        );
        assert_pin_read(&source, writes_through_pin);
    }
}

fn assert_pin_read(source: &str, writes_through_pin: bool) {
    let candidate = admitted_replay(source, "pin_read", 1);
    let facts = candidate.return_alias.facts().unwrap();
    let dest = coordinate_port(facts, EntryPort::Wrapper(0));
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
fn projected_pin_at_a_bypass_join_keeps_its_result_and_binding_together() {
    for (write, selected) in [("", true), ("        ~holder.selected = 7\n", false)] {
        let source = format!(
            r#"
Pair = (pad I32, selected I32)
pin_read {{dest ~I32, holder ~Pair, choose Bool  -> I32:
    if choose {{
        ~dest = holder.selected
{write}    }}
    return dest
}}
"#,
        );
        let candidate = admitted_replay(&source, "pin_read", 1);
        let facts = candidate.return_alias.facts().unwrap();
        let dest = coordinate_port(facts, EntryPort::Wrapper(0));
        let old = ValueSource::Scalar(ScalarSource::EntryValue(
            entry_value_port(&facts.ports, 0, &[]).expect("dest value port"),
        ));
        let new = ValueSource::Scalar(if selected {
            ScalarSource::EntryValue(
                entry_value_port(&facts.ports, 1, &[CallField::Field(1)])
                    .expect("selected field value port"),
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
            // The bypassing arm returns the old value and installs no binding;
            // the acquiring arm must pair its projected binding with the selected
            // value. A cross-pair would put either one on the wrong route.
            let acquired = post.bindings.iter().any(|(owner, binding)| {
                *owner == ObjectRef::Entry(dest) && matches!(binding, BindingPost::Projected(..))
            });
            choices.push((acquired, value.source.clone()));
        }
        choices.sort_unstable();
        choices.dedup();
        assert_eq!(choices, [(false, old), (true, new)], "{write:?}");
    }
}

#[test]
fn coupled_result_and_older_store_keep_their_writer_columns() {
    let candidate = admitted_replay(
        r#"
Holder = (item I32)
relay {holder ~Holder  -> I32:
    chosen ~= 0
    ~holder.item = chosen
    ~chosen = 7
    return chosen
}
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
fn clear_effect_admits_both_named_map_resets() {
    use typed::PermissionTarget;

    let candidate = admitted_replay(
        r#"
Scores as [String -> I32]
edit {scores ~Scores :
    ~scores.clear()
}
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
}

#[test]
fn scalar_replacements_distinguish_strength_and_source() {
    const SOURCE: &str = r#"
Pair = (pad I32, selected I32)
whole {dest ~I32 :
    ~dest = 7
}
named {holder ~Pair, source I32 :
    ~holder.selected = source
}
copied {dest ~I32, source I32 :
    ~dest = copy source
}
"#;
    for name in ["whole", "named", "copied"] {
        with_replayed_export(SOURCE, name, |facts| {
            let named = name == "named";
            let target = if named {
                CellPort::Edge(entry(facts, 0, &[]).unwrap(), CallField::Field(1))
            } else {
                CellPort::Terminal(coordinate_port(facts, EntryPort::Terminal(0)))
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
        });
    }
}

#[test]
fn rebind_retains_a_local_scalar_own_slot() {
    with_replayed_export(
        r#"
retain {dest ~I32 :
    kept ~= 7
    ~dest = kept
}
"#,
        "retain",
        |facts| {
            let owner = ObjectRef::Entry(coordinate_port(facts, EntryPort::Wrapper(0)));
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
fn imported_projected_replacement_reads_the_same_post_edit() {
    assert_imported_installed_post(false);
}

#[test]
fn imported_link_reads_the_same_post_edit() {
    assert_imported_installed_post(true);
}

fn assert_imported_installed_post(link: bool) {
    use super::super::test_support::build_sparse_index_for_test;
    use crate::compiler_frontend::public_call_summary::PublicCallMutationEffect;
    use crate::compiler_frontend::tests::hir_fixture_support::ImportedCallFixture;
    use typed::lane::{Component, Product};
    use typed::{
        PathAccess, PermissionRequirement, PermissionTarget, RetainedRoute, SupportId, ValueRef,
    };

    let (source, relay) = if link {
        (
            r#"
$export
Item = (text String)
$export
effect {dest ~Item, replacement ~Item, marker String :
    ~replacement.text = marker
    ~dest = replacement
}
"#,
            r#"
@donor Item, effect
relay {dest ~Item, replacement ~Item, marker String  -> String:
    effect(~dest, ~replacement, marker)
    return dest.text
}
"#,
        )
    } else {
        (
            r#"
$export
Item = (text String)
$export
Holder = (item Item)
$export
effect {dest ~Holder, replacement ~Item, marker String :
    ~replacement.text = marker
    ~dest.item = replacement
}
"#,
            r#"
@donor Item, Holder, effect
relay {dest ~Holder, replacement ~Item, marker String  -> String:
    effect(~dest, ~replacement, marker)
    return dest.item.text
}
"#,
        )
    };

    let fixture = ImportedCallFixture::new(source);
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
        summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(donor));
        (function.id, summary)
    };
    let relay = ResultFixture(fixture.lower_relay(donor, summary, relay));

    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let index = &indexes[&function.id];
    let candidate = index
        .evaluate_canonical(&checker, function)
        .expect("plain replay must follow the installed address");
    let summary = &checker.public_call_summaries[&function.id];
    assert!(
        CallAllocationAdmission::new(
            &summary.parameters,
            Some(&candidate),
            Some((Some(1), false)),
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

fn opaque_binding_clause(destination: PortId, links: Vec<PortId>) -> typed::OpaqueClause {
    // The donor ABI supplies a bounded, unknown binding operation rather than
    // an exact source-language assignment, so its summary is synthesized.
    typed::OpaqueClause {
        destination: typed::OpaqueDestination::Location(typed::OutputPort::Binding(
            ObjectRef::Entry(destination),
        )),
        access: Default::default(),
        sources: typed::OpaqueSources {
            links,
            ..Default::default()
        },
    }
}

fn opaque_rebind_facts(
    ports: Vec<EntryPort>,
    clause: typed::OpaqueClause,
) -> TypedCallAllocationFacts {
    use typed::lane::{Component, Product};

    TypedCallAllocationFacts {
        ports,
        support_count: 1,
        success: Lane::Returning(
            Product::new(vec![Component {
                support: typed::SupportId(0),
                alternatives: vec![Post {
                    coverage: typed::Coverage::Unresolved(vec![clause]),
                    ..Default::default()
                }],
            }])
            .expect("one support"),
        ),
        ..Default::default()
    }
}

/// Bind a synthetic opaque-rebind summary to the donor's first mutable formal.
fn lower_opaque_destination_relay(
    donor_source: &str,
    donor_name: &str,
    facts: TypedCallAllocationFacts,
    relay_source: &str,
) -> ResultFixture {
    use crate::compiler_frontend::public_call_summary::PublicCallMutationEffect;
    use crate::compiler_frontend::tests::hir_fixture_support::ImportedCallFixture;

    let fixture = ImportedCallFixture::new(donor_source);
    let mut checker = ResultFixture::checker_for(&fixture.donor);
    super::super::test_support::build_sparse_index_for_test(&mut checker).expect("donor index");
    let donor = named_function(&checker, donor_name);
    let mut summary = checker.public_call_summaries[&donor.id].clone();
    // Both donors write their first `dest` formal and read every later one.
    summary.parameters[0].mutation = PublicCallMutationEffect::Writes;
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(facts));
    ResultFixture(fixture.lower_relay(donor.id, summary, relay_source))
}

fn admit_relay(
    checker: &BorrowChecker<'_>,
    name: &str,
    candidate: &TypedCallAllocationFacts,
    slots: usize,
) {
    let function = named_function(checker, name);
    let summary = &checker.public_call_summaries[&function.id];
    assert!(
        CallAllocationAdmission::new(
            &summary.parameters,
            Some(candidate),
            Some((Some(slots), false)),
        )
        .unwrap_or_else(|error| panic!("{name}: {error:?}\n{candidate:#?}"))
        .has_transfer(),
        "{candidate:#?}"
    );
}

fn with_rebind_post(
    facts: &TypedCallAllocationFacts,
    dest: PortId,
    role: Role,
    check: impl FnOnce(&Post),
) {
    let product = facts
        .success
        .for_presentation(|test| match test {
            Predicate::Role(port, actual) if port == dest => actual == role,
            Predicate::Role(_, actual) => actual == Role::Slot,
            Predicate::Writable(_) => true,
            _ => false,
        })
        .expect("the destination role can return");
    let [component] = product.components() else {
        panic!("the binding and terminal must belong to one support: {product:#?}");
    };
    let [post] = component.alternatives.as_slice() else {
        panic!("expected one ordinary transfer for {role:?}: {component:#?}");
    };
    check(post);
}

fn bounded_rebind_has_link(post: &Post, dest: PortId, source: PortId) -> bool {
    post.coverage.clauses().iter().any(|clause| {
        clause.destination
            == typed::OpaqueDestination::Location(typed::OutputPort::Binding(ObjectRef::Entry(
                dest,
            )))
            && clause.sources.links.contains(&source)
    })
}

fn assert_rebind_terminal(post: &Post, terminal: PortId, expected: &[ScalarSource]) {
    let [(cell, CellPost::Replace(values))] = post.cells.as_slice() else {
        panic!("expected one terminal edit: {post:#?}");
    };
    assert_eq!(*cell, CellPort::Terminal(terminal));
    assert_eq!(values.len(), expected.len(), "{post:#?}");
    for (value, expected) in values.iter().zip(expected) {
        assert!(
            matches!(value, Some(value) if matches!(&value.source, ValueSource::Scalar(source) if source == expected)),
            "{post:#?}"
        );
    }
}

#[test]
fn opaque_binding_dispatch_retains_the_prior_exact_dispatch_prefix() {
    // An exact retarget dispatch followed by an imported opaque rebind. The
    // suffix must leave the earlier effect possible, and not undo its slot clear.
    let facts = opaque_rebind_facts(
        vec![EntryPort::Wrapper(0), EntryPort::Wrapper(1)],
        opaque_binding_clause(PortId(0), vec![PortId(1)]),
    );
    let relay = lower_opaque_destination_relay(
        "$export\nopaque_binding {dest ~I32, fallback ~I32 :\n    return\n}\n",
        "opaque_binding",
        facts,
        r#"
@donor opaque_binding
retarget {dest ~I32, source ~I32 :
    ~dest = source
}
relay {dest ~I32, exact ~I32, fallback ~I32 :
    retarget(~dest, ~exact)
    opaque_binding(~dest, ~fallback)
}
"#,
    );
    let (mut checker, indexes) = relay.indexed();
    let retarget = named_function(&checker, "retarget");
    let retarget_row = indexes[&retarget.id]
        .evaluate_canonical(&checker, retarget)
        .expect("the exact retarget has a replayable delivery");
    checker
        .public_call_summaries
        .get_mut(&retarget.id)
        .expect("the relay declares retarget")
        .return_alias = FunctionReturnAliasSummary::Known(Box::new(retarget_row));

    let function = named_function(&checker, "relay");
    let candidate = indexes[&function.id]
        .evaluate_canonical(&checker, function)
        .expect("replay of both dispatched effects");
    let dest = coordinate_port(&candidate, EntryPort::Wrapper(0));
    let exact = coordinate_port(&candidate, EntryPort::Wrapper(1));
    let fallback = coordinate_port(&candidate, EntryPort::Wrapper(2));
    let terminal = coordinate_port(&candidate, EntryPort::Terminal(0));
    let incoming = entry_value_port(&candidate.ports, 1, &[]).unwrap();
    with_rebind_post(&candidate, dest, Role::Slot, |post| {
        assert!(bounded_rebind_has_link(post, dest, exact), "{post:#?}");
        assert!(bounded_rebind_has_link(post, dest, fallback), "{post:#?}");
        assert_rebind_terminal(post, terminal, &[ScalarSource::Independent]);
    });

    // On alias roles the first dispatch writes through the existing terminal.
    // The following bounded rebind must not replace that write with a slot clear.
    for role in [Role::WholeAlias, Role::ProjectedAlias] {
        with_rebind_post(&candidate, dest, role, |post| {
            assert!(bounded_rebind_has_link(post, dest, fallback), "{post:#?}");
            assert_rebind_terminal(post, terminal, &[ScalarSource::EntryValue(incoming)]);
        });
    }
    admit_relay(&checker, "relay", &candidate, 0);
}

#[test]
fn native_assignment_after_opaque_rebind_links_slots_and_writes_through_aliases() {
    // The cut can acquire a slot but supplies no alias. The native assignment
    // must distinguish a fresh slot link from a write through an old alias.
    let facts = opaque_rebind_facts(
        vec![EntryPort::Wrapper(0)],
        opaque_binding_clause(PortId(0), Vec::new()),
    );
    let relay = lower_opaque_destination_relay(
        "$export\nrebind {dest ~I32 :\n    return\n}\n",
        "rebind",
        facts,
        r#"
@donor rebind
relay {dest ~I32, source ~I32 :
    rebind(~dest)
    ~dest = source
}
"#,
    );
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let candidate = indexes[&function.id]
        .evaluate_canonical(&checker, function)
        .expect("plain replay of the composed effects");
    let dest = coordinate_port(&candidate, EntryPort::Wrapper(0));
    let source = coordinate_port(&candidate, EntryPort::Wrapper(1));
    let terminal = coordinate_port(&candidate, EntryPort::Terminal(0));
    let incoming = entry_value_port(&candidate.ports, 1, &[]).unwrap();
    let original = entry_value_port(&candidate.ports, 0, &[]).unwrap();
    with_rebind_post(&candidate, dest, Role::Slot, |post| {
        assert!(
            matches!(post.bindings.as_slice(), [(ObjectRef::Entry(owner), BindingPost::Link(ObjectRef::Entry(target), route))]
                if *owner == dest && *target == source && route.access.restriction == Some(Permission::Writable)),
            "{post:#?}"
        );
        assert_rebind_terminal(post, terminal, &[ScalarSource::Independent]);
    });

    for (role, preserved) in [
        (Role::WholeAlias, EntryPort::Immediate(0)),
        (Role::ProjectedAlias, EntryPort::Terminal(0)),
    ] {
        with_rebind_post(&candidate, dest, role, |post| {
            assert!(
                post.bindings.is_empty(),
                "an existing alias is not exactly retargeted: {post:#?}"
            );
            assert!(bounded_rebind_has_link(post, dest, source), "{post:#?}");
            // The caller keeps what it already named, with write access that a link would lose.
            assert!(
                !bounded_rebind_has_link(post, dest, coordinate_port(&candidate, preserved)),
                "{post:#?}"
            );
            assert_rebind_terminal(
                post,
                terminal,
                &[
                    ScalarSource::EntryValue(original),
                    ScalarSource::EntryValue(incoming),
                ],
            );
        });
    }
    admit_relay(&checker, "relay", &candidate, 0);
}
