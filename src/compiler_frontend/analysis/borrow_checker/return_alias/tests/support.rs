use super::super::index::SparseFunction;
use super::super::test_support::{
    ResultFixture, admit_local_allocation, entry, entry_value_port, facts, for_each_post,
    has_entry_cell_write, has_fresh_result, has_result_entry, named_function, use_generated_call,
    with_results,
};
use crate::compiler_frontend::analysis::borrow_checker::{
    BorrowCheckError, BorrowChecker, OptionalTransferStatus,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId};
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::public_call_summary::typed::{
    self, CellPort, CellPost, EntryPort, ExportPort, ObjectRef, PermissionTarget, PortId,
    TypedCallAllocationFacts, ValueSource,
    lane::{Component, Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{CallField, FunctionReturnAliasSummary};
use rustc_hash::FxHashMap;
use std::convert::Infallible;
use std::ops::RangeInclusive;

#[path = "fresh_stores.rs"]
mod fresh_stores;
#[path = "snapshot_diagnostics.rs"]
mod snapshot_diagnostics;
#[path = "snapshot_work.rs"]
mod snapshot_work;

#[test]
fn permission_guards_merge_only_when_every_outcome_asks_for_the_same_access() {
    use typed::PermissionRequirement;
    use typed::guard::{Guard, IdentityKind, Predicate, Role};

    let same = Predicate::Equal(IdentityKind::Allocation, PortId(1), PortId(2));
    let requirement = |target: u32, literals: &[_]| PermissionRequirement {
        target: PermissionTarget::Cell(PortId(target)),
        guard: Guard::new(literals.iter().copied()).unwrap(),
        prefix: None,
    };
    let mut requirements = std::collections::BTreeSet::new();
    for role in [Role::Slot, Role::WholeAlias, Role::ProjectedAlias] {
        let role = (Predicate::Role(PortId(0), role), true);
        for truth in [false, true] {
            requirements.insert(requirement(3, &[role, (same, truth)]));
        }
        requirements.insert(requirement(4, &[role, (same, true)]));
    }
    // One role is missing, so this access still depends on the other two.
    for role in [Role::Slot, Role::WholeAlias] {
        let role = (Predicate::Role(PortId(0), role), true);
        requirements.insert(requirement(5, &[role]));
    }
    let expected = [
        requirement(3, &[]),
        requirement(4, &[(same, true)]),
        requirement(5, &[(Predicate::Role(PortId(0), Role::Slot), true)]),
        requirement(5, &[(Predicate::Role(PortId(0), Role::WholeAlias), true)]),
    ];
    assert_eq!(
        super::super::support::merge_permission_guards(requirements),
        expected
    );
}

#[test]
fn ordered_scalar_requires_a_closed_overlapping_stream() {
    const STORES: &str = "    ~pair.right.n = 17\n    ~pair.left.n = 23\n";
    let source = |body: &str| {
        format!(
            "Leaf = (n I32)\nPair = (left Leaf, right Leaf)\n\
         relay {{pair ~Pair  -> I32:\n{body}}}\n"
        )
    };
    for (body, ordered) in [
        ("    return 1\n".to_owned(), false),
        ("    ~pair.right.n = 17\n    return 1\n".to_owned(), false),
        (format!("{STORES}    return 1\n"), true),
        (format!("{STORES}    return pair.left.n\n"), false),
        (
            "    ~pair.right.n = 17\n    ~pair.left.n = pair.right.n\n    return 1\n".to_owned(),
            false,
        ),
    ] {
        let fixture = ResultFixture::new(&source(&body));
        let (checker, indices) = fixture.indexed();
        let relay = named_function(&checker, "relay");
        let index = &indices[&relay.id];
        let facts = index.evaluate_canonical(&checker, relay).unwrap();
        assert_eq!(index.ordered_descriptor().is_some(), ordered, "{body}");
        if let Some(descriptor) = index.ordered_descriptor() {
            let [stream] = descriptor.streams.as_ref() else {
                panic!("two related writers have one stream");
            };
            let Some([right, left]) = stream.scalar_ports() else {
                panic!("both ordered scalar writes survive extraction");
            };
            assert!(right > left, "the typed port order must oppose the writes");
            assert_eq!(facts.permissions, stream.permissions());
            assert!(
                facts
                    .success
                    .factors()
                    .iter()
                    .any(|factor| matches!(factor, Lane::Ordered(_)))
            );
        }
    }
}

#[test]
fn first_ordered_row_preserves_certified_snapshot_stores_and_independent_result() {
    use crate::compiler_frontend::canonical_type_identity::{
        CanonicalBuiltinType, CanonicalTypeIdentity,
    };
    use crate::compiler_frontend::public_call_summary::CallAllocationAdmission;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    let fixture = ResultFixture::new(
        r#"Leaf = (n I32)
Pair = (left Leaf, right Leaf, flag I32)
Marker = (tag I32)
writer {pair ~Pair, marker ~Marker  -> I32:
    ~pair.left.n = 17
    ~pair.right.n = 23
    ~pair.flag = 29
    ~marker.tag = 31
    return 1
}
"#,
    );
    let (checker, indices) = fixture.indexed();
    let writer = named_function(&checker, "writer");
    let index = &indices[&writer.id];
    let descriptor = index.ordered_descriptor().expect("writer qualifies");
    let facts = index.evaluate_canonical(&checker, writer).unwrap();
    let parameters = &checker.public_call_summaries[&writer.id].parameters;
    let admit = |facts: &TypedCallAllocationFacts| {
        CallAllocationAdmission::new_with_ordered(
            parameters,
            Some(facts),
            Some((Some(1), false)),
            Some(descriptor),
        )
        .map(|_| ())
    };
    assert!(
        admit(&facts).is_ok(),
        "the independent snapshot store remains valid"
    );
    let (marker_support, marker) = descriptor
        .snapshot_cells
        .iter()
        .copied()
        .find(|&(_, port)| port.parameter(&facts.ports) == 1)
        .expect("the marker store stays on a snapshot support");
    let mut without_permission = facts.clone();
    without_permission
        .permissions
        .retain(|permission| permission.target != PermissionTarget::Cell(marker));
    assert_eq!(
        without_permission.permissions.len() + 1,
        facts.permissions.len()
    );
    assert_eq!(without_permission.success, facts.success);
    assert_eq!(without_permission.error, facts.error);
    let failure =
        admit(&without_permission).expect_err("the sibling store executes this permission");
    assert!(failure.message.contains("executed permission set"));

    let value_at = |fields: &[CallField]| {
        PortId(facts.ports.iter().position(|port| {
            matches!(port, EntryPort::Value { parameter: 0, path } if path.as_ref() == fields)
        }).expect("the certified route has an entry value") as u32)
    };
    let pair = value_at(&[]);
    let right = value_at(&[CallField::Field(1)]);
    let left = value_at(&[CallField::Field(0)]);
    let scalar_type =
        CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(FixedScalar::I32));
    let reach = typed::ReachBound {
        roots: vec![left],
        region: typed::ReachKind::Referent,
        types: vec![scalar_type.clone()],
    };
    let mut retain = facts.clone();
    retain.may_retain.push(0);
    assert!(
        admit(&retain)
            .expect_err("literal stores cannot retain a formal")
            .message
            .contains("cannot retain")
    );

    let prefix_port = facts
        .ports
        .iter()
        .position(|entry| *entry == EntryPort::Edge(pair, CallField::Field(0)))
        .expect("the receiver prefix has a cell port");
    for target in [
        PermissionTarget::Referent(left),
        PermissionTarget::Reach(reach.clone()),
        PermissionTarget::Cell(PortId(prefix_port as u32)),
    ] {
        let mut extra = facts.clone();
        extra.permissions.push(typed::PermissionRequirement {
            target,
            guard: Default::default(),
            prefix: None,
        });
        extra.permissions.sort_unstable();
        assert!(
            admit(&extra)
                .expect_err("only certified cell permissions execute")
                .message
                .contains("executed permission set")
        );
    }
    let marker_permission = facts
        .permissions
        .iter()
        .position(|p| p.target == PermissionTarget::Cell(marker))
        .unwrap();
    let guard =
        || typed::guard::Guard::new([(typed::guard::Predicate::Writable(left), true)]).unwrap();
    let mut guarded = facts.clone();
    guarded.permissions[marker_permission].guard = guard();
    assert!(
        admit(&guarded)
            .expect_err("a guard changes an executed permission")
            .message
            .contains("executed permission set")
    );
    let mut prefixed = facts.clone();
    prefixed.permissions[marker_permission].prefix = Some(Lane::Returning(Product::default()));
    assert!(
        admit(&prefixed)
            .expect_err("even a tautological prefix is not certified")
            .message
            .contains("executed permission set")
    );

    let mut extra_error = facts.clone();
    extra_error.error = Lane::Returning(Product::default());
    assert!(
        admit(&extra_error)
            .expect_err("a certified call has no error arm")
            .message
            .contains("undeclared error outcome")
    );
    let mut extra_arm = facts.clone();
    extra_arm.success = Lane::compose_supports(
        facts
            .success
            .factors()
            .iter()
            .map(|factor| match factor {
                Lane::Returning(product) => Lane::guarded(guard(), product.clone()),
                factor => factor.clone(),
            })
            .collect(),
    );
    assert!(
        admit(&extra_arm)
            .expect_err("the success product is unconditional")
            .message
            .contains("uncertified outcome arm")
    );

    let mut changed_ports = facts.clone();
    changed_ports.ports.swap(0, 1);
    assert!(
        admit(&changed_ports)
            .expect_err("ports belong to the certificate")
            .message
            .contains("entry routes")
    );
    let mut changed_supports = facts.clone();
    changed_supports.support_count += 1;
    assert!(
        admit(&changed_supports)
            .expect_err("support vocabulary belongs to the certificate")
            .message
            .contains("support vocabulary")
    );
    let with_snapshot_components = |edit: &dyn Fn(&mut [Component])| {
        let mut candidate = facts.clone();
        let mut factors = candidate.success.factors().to_vec();
        let result = factors
            .iter_mut()
            .find(|factor| factor.result_extent() == 1)
            .expect("a snapshot factor owns the independently returned scalar");
        let Lane::Returning(product) = result else {
            panic!("the scalar result is unconditional");
        };
        let mut components = product.components().to_vec();
        edit(&mut components);
        *result = Lane::Returning(Product::new(components).unwrap());
        candidate.success = Lane::compose_supports(factors);
        assert_eq!(candidate.permissions, facts.permissions);
        candidate
    };
    let component_position = |components: &[Component], owner| {
        components
            .iter()
            .position(|component| component.support == owner)
            .expect("the distinct certified support owns a post")
    };
    let with_snapshot_post = |owner, edit: &dyn Fn(&mut typed::Post)| {
        with_snapshot_components(&|components| {
            let index = component_position(components, owner);
            edit(&mut components[index].alternatives[0]);
        })
    };
    let result_support = descriptor.result_supports[0];
    assert_ne!(result_support, marker_support);
    let value_corruptions: [fn(&mut typed::ValueRef, PortId); 4] = [
        |value: &mut typed::ValueRef, port| {
            value
                .dependencies
                .push(typed::ReceiverDependency::Known(vec![ObjectRef::Entry(
                    port,
                )]));
        },
        |value: &mut typed::ValueRef, port| {
            value.access.derived_from = Some(typed::Derivation::Entry(port));
        },
        |value: &mut typed::ValueRef, port| {
            value.source = ValueSource::Scalar(typed::ScalarSource::EntryValue(port));
        },
        |value: &mut typed::ValueRef, _| {
            value.access.restriction = Some(typed::Permission::ReadOnly);
        },
    ];
    type CellValues = Vec<Option<typed::ValueRef>>;
    let marker_values = |post: &mut typed::Post, edit: &dyn Fn(&mut CellValues)| {
        let CellPost::Replace(values) = &mut post.cells[0].1 else {
            panic!("marker.tag is a certified replacement");
        };
        edit(values);
    };
    for edit in value_corruptions {
        let with_borrowed_result =
            with_snapshot_post(result_support, &|post| edit(&mut post.results[0].1, left));
        let failure =
            admit(&with_borrowed_result).expect_err("a literal result is always independent");
        assert!(
            failure
                .message
                .contains("ordered scalar result is not independent")
        );

        let with_borrowed_store = with_snapshot_post(marker_support, &|post| {
            marker_values(post, &|values| edit(values[0].as_mut().unwrap(), left));
        });
        let failure =
            admit(&with_borrowed_store).expect_err("marker.tag writes an independent scalar");
        assert!(failure.message.contains("outside certified ordered routes"));
    }
    let invalid_arities: [fn(&mut CellValues); 2] = [
        |values| values[0] = None,
        |values| values.push(values[0].clone()),
    ];
    for edit in invalid_arities {
        let candidate = with_snapshot_post(marker_support, &|post| marker_values(post, &edit));
        let failure = admit(&candidate).expect_err("marker.tag writes exactly one present value");
        assert!(failure.message.contains("outside certified ordered routes"));
    }

    let wrong_result_owner = with_snapshot_components(&|components| {
        let result = component_position(components, result_support);
        let marker = component_position(components, marker_support);
        components[marker].alternatives[0].results =
            std::mem::take(&mut components[result].alternatives[0].results);
    });
    let missing_result = with_snapshot_post(result_support, &|post| post.results.clear());
    for candidate in [wrong_result_owner, missing_result] {
        let failure = admit(&candidate).expect_err("the result must occupy its certified slot");
        assert!(failure.message.contains("in its certified slot"));
    }

    let alternative = with_snapshot_components(&|components| {
        let index = component_position(components, marker_support);
        components[index].alternatives.push(typed::Post::default());
    });
    let failure = admit(&alternative).expect_err("marker.tag is written on every presentation");
    assert!(failure.message.contains("outside certified ordered routes"));

    let opaque = with_snapshot_post(descriptor.result_supports[0], &|post| {
        post.coverage = typed::Coverage::Unresolved(vec![typed::OpaqueClause {
            destination: typed::OpaqueDestination::WritableReach(reach.clone()),
            access: Default::default(),
            sources: Default::default(),
        }]);
    });
    let retained = with_snapshot_post(descriptor.result_supports[0], &|post| {
        post.retained.push((
            ObjectRef::Family(typed::StorageKind::Allocation, scalar_type.clone()),
            None,
        ));
    });
    let family = with_snapshot_post(descriptor.result_supports[0], &|post| {
        post.families.push((
            typed::FamilyPort {
                receiver: ObjectRef::Entry(left),
                selector: CallField::Elem,
            },
            typed::FamilyPost::ReplaceAll(Vec::new()),
        ));
    });
    let binding = with_snapshot_post(descriptor.result_supports[0], &|post| {
        post.bindings
            .push((ObjectRef::Entry(left), typed::BindingPost::OwnSlot));
    });
    let missing_store = with_snapshot_post(marker_support, &|post| post.cells.clear());
    let weak_store = with_snapshot_post(marker_support, &|post| {
        let CellPost::Replace(values) = &post.cells[0].1 else {
            panic!("a literal store replaces its cell");
        };
        post.cells[0].1 = CellPost::WeakJoin(values.clone());
    });
    for candidate in [opaque, retained, family, binding, missing_store, weak_store] {
        assert!(
            admit(&candidate)
                .expect_err("a certified post is an exact allow-list")
                .message
                .contains("outside certified ordered routes")
        );
    }
    let corruptions = [
        // A type-correct allocation store at a prefix, not at a final scalar cell.
        (
            CellPort::Edge(ObjectRef::Entry(pair), CallField::Field(0)),
            ValueSource::Allocation(ObjectRef::Entry(right)),
        ),
        // A sibling must not claim the final scalar destination either.
        (
            CellPort::Edge(ObjectRef::Entry(right), CallField::Field(0)),
            ValueSource::Scalar(typed::ScalarSource::Independent),
        ),
    ];
    for (destination, source) in corruptions {
        let candidate = with_snapshot_post(descriptor.result_supports[0], &|post| {
            post.cells.push((
                destination.clone(),
                CellPost::Replace(vec![Some(typed::ValueRef {
                    source: source.clone(),
                    access: Default::default(),
                    dependencies: Vec::new(),
                })]),
            ));
            post.cells
                .sort_unstable_by(|left, right| left.0.cmp(&right.0));
        });
        let failure = admit(&candidate).expect_err("first admission checks the original authority");
        assert!(failure.message.contains("outside certified ordered routes"));
    }
}

#[test]
fn ordered_scalar_waits_for_resolved_void_helper_proof() {
    let mut fixture = ResultFixture::new(
        r#"Tag = (n I32)
Holder = (n I32)
gate {priya Tag, rob Tag :
    return
}
relay {priya Tag, rob Tag, left ~Holder, right ~Holder  -> I32:
    gate(priya, rob)
    ~left.n = 1
    ~right.n = 2
    return 3
}
"#,
    );
    let (gate, row) = {
        let mut checker = fixture.checker();
        checker.build_public_call_summaries().unwrap();
        let gate = named_function(&checker, "gate").id;
        (gate, checker.public_call_summaries[&gate].clone())
    };
    assert!(
        crate::compiler_frontend::analysis::borrow_checker::final_hir_void_helper(
            &fixture.0.hir,
            gate
        )
    );
    let identity = use_generated_call(&mut fixture, gate);
    fixture
        .0
        .hir
        .generated_call_summaries
        .insert(identity.clone(), row);
    {
        let (checker, indices) = fixture.indexed();
        let relay = named_function(&checker, "relay");
        assert!(indices[&relay.id].ordered_descriptor().is_none());
    }
    let helper = std::sync::Arc::new(());
    fixture
        .0
        .hir
        .ordered_void_helpers
        .insert(identity, std::sync::Arc::clone(&helper));
    let (checker, indices) = fixture.indexed();
    let relay = named_function(&checker, "relay");
    let index = &indices[&relay.id];
    let descriptor = index.ordered_descriptor().unwrap();
    assert!(std::sync::Arc::ptr_eq(&descriptor.helpers[0], &helper));
    assert!(
        index
            .evaluate_canonical(&checker, relay)
            .unwrap()
            .success
            .can_return()
    );
}

#[test]
fn ordered_scalar_forwarding_refuses_a_different_body_or_operand() {
    let fixture = ResultFixture::new(
        r#"Holder = (n I32)
Pair = (left Holder, right Holder)
Marker = (tag I32)
writer {priya ~Holder, rob ~Holder :
    ~priya.n = 17
    ~rob.n = 23
}
mixed_writer {priya ~Holder, rob ~Holder, marker ~Marker :
    ~priya.n = 17
    ~rob.n = 23
    ~marker.tag = 29
}
read_writer {priya ~Holder, rob ~Holder :
    ~priya.n = 17
    ~rob.n = priya.n
}
plain {priya ~Holder, rob ~Holder :
    read_writer(~priya, ~rob)
}
direct {priya ~Holder, rob ~Holder :
    writer(~rob, ~priya)
}
projected {pair ~Pair :
    writer(~pair.left, ~pair.right)
}
duplicate {priya ~Holder :
    writer(~priya, ~priya)
}
extra {priya ~Holder, rob ~Holder :
    writer(~priya, ~rob)
    ~rob.n = 29
}
conditional {priya ~Holder, rob ~Holder, run Bool :
    if run {
        writer(~priya, ~rob)
    }
}
mixed {priya ~Holder, rob ~Holder, marker ~Marker :
    mixed_writer(~priya, ~rob, ~marker)
}
recursive {priya ~Holder, rob ~Holder :
    cycle(~priya, ~rob)
}
cycle {priya ~Holder, rob ~Holder :
    recursive(~priya, ~rob)
}
"#,
    );
    let (checker, indices) = fixture.indexed();
    let index = |name| &indices[&named_function(&checker, name).id];
    let ordered = index("direct")
        .ordered_descriptor()
        .expect("reordered formals qualify");
    let [stream] = ordered.streams.as_ref() else {
        panic!("the call has one projected stream");
    };
    assert_eq!(
        stream
            .scalar_ports()
            .unwrap()
            .iter()
            .map(|port| port.parameter(&ordered.ports))
            .collect::<Vec<_>>(),
        [1, 0],
    );
    assert!(index("writer").ordered_descriptor().is_some());
    assert!(
        !index("mixed_writer")
            .ordered_descriptor()
            .unwrap()
            .snapshot_cells
            .is_empty()
    );
    for name in [
        "projected",
        "duplicate",
        "extra",
        "conditional",
        "mixed",
        "recursive",
        "cycle",
        "read_writer",
        "plain",
    ] {
        assert!(
            index(name).ordered_descriptor().is_none(),
            "{name} stays on the snapshot path"
        );
    }
}

#[test]
fn ordered_scalar_forwarding_requires_equal_formal_access() {
    use crate::compiler_frontend::public_call_summary::PublicCallParameterAccess;

    let fixture = ResultFixture::new(
        r#"Leaf = (n I32)
Pair = (left Leaf, right Leaf)
Tag = (n I32)
writer {pair ~Pair, tag Tag :
    ~pair.right.n = 17
    ~pair.left.n = 23
}
matching {pair ~Pair, tag Tag :
    writer(~pair, tag)
}
narrowing {pair ~Pair, tag ~Tag :
    writer(~pair, tag)
}
"#,
    );
    let (checker, indices) = fixture.indexed();
    let [writer, matching, narrowing] =
        ["writer", "matching", "narrowing"].map(|name| named_function(&checker, name).id);
    let parameters = |id| &checker.public_call_summaries[&id].parameters;
    assert_eq!(parameters(matching), parameters(writer));
    assert_eq!(parameters(narrowing)[0], parameters(writer)[0]);
    assert_eq!(
        parameters(writer)[1].access,
        PublicCallParameterAccess::Shared
    );
    assert_eq!(
        parameters(narrowing)[1].access,
        PublicCallParameterAccess::Mutable
    );
    assert!(indices[&matching].ordered_descriptor().is_some());
    assert!(indices[&narrowing].ordered_descriptor().is_none());
}

#[test]
fn ordered_scalar_forwarding_refuses_a_bound_foreign_provider() {
    let mut fixture = ResultFixture::new(
        r#"Leaf = (n I32)
Pair = (left Leaf, right Leaf)
writer {pair ~Pair :
    ~pair.right.n = 17
    ~pair.left.n = 23
}
forward {pair ~Pair :
    writer(~pair)
}
"#,
    );
    let (writer, descriptor, row) = {
        let (checker, indices) = fixture.indexed();
        let writer = named_function(&checker, "writer");
        let forward = named_function(&checker, "forward");
        assert!(indices[&forward.id].ordered_descriptor().is_some());
        let index = &indices[&writer.id];
        let descriptor = index.ordered_descriptor().unwrap().clone();
        let mut row = checker.public_call_summaries[&writer.id].clone();
        row.return_alias = FunctionReturnAliasSummary::Known(Box::new(
            index.evaluate_canonical(&checker, writer).unwrap(),
        ));
        (writer.id, descriptor, row)
    };
    let identity = use_generated_call(&mut fixture, writer);
    let target = CallTarget::Generated(Box::new(identity.clone()));
    assert!(!descriptor.provider.matches_target(&target));
    assert!(descriptor.snapshot_cells.is_empty() && descriptor.result_supports.is_empty());
    row.return_alias
        .facts()
        .unwrap()
        .validate_ordered_binding(&descriptor)
        .unwrap();
    fixture.0.hir.generated_call_summaries.insert(identity, row);
    fixture
        .0
        .hir
        .ordered_call_descriptors
        .insert(target, descriptor);
    let (checker, indices) = fixture.indexed();
    let forward = named_function(&checker, "forward");
    assert!(indices[&forward.id].ordered_descriptor().is_none());
}

#[test]
fn ordered_scalar_forwarding_refuses_even_an_unused_result_support() {
    for (result, returning) in [("", ""), (" -> I32", "    return 1\n")] {
        let mut fixture = ResultFixture::new(&format!(
            r#"Leaf = (n I32)
Pair = (left Leaf, right Leaf)
writer {{pair ~Pair {result}:
    ~pair.right.n = 17
    ~pair.left.n = 23
{returning}}}
forward {{pair ~Pair :
    writer(~pair)
}}
"#,
        ));
        let entry = named_function(&fixture.checker(), "forward").entry;
        let entry = fixture
            .0
            .hir
            .blocks
            .iter_mut()
            .find(|block| block.id == entry)
            .unwrap();
        // An ignored expression result lowers to a temporary and its use.
        // Remove both from the dispatch so the callee's result support is the
        // only remaining barrier to forwarding.
        entry
            .statements
            .retain(|statement| !matches!(statement.kind, HirStatementKind::Expr(_)));
        let [call] = entry.statements.as_mut_slice() else {
            panic!("forward has only the call");
        };
        let HirStatementKind::Call { results, .. } = &mut call.kind else {
            panic!("forward dispatch is a call");
        };
        results.clear();
        let (checker, indices) = fixture.indexed();
        let index = |name| &indices[&named_function(&checker, name).id];
        let descriptor = index("writer")
            .ordered_descriptor()
            .expect("ordered writer");
        assert!(descriptor.snapshot_cells.is_empty());
        assert_eq!(descriptor.result_supports.is_empty(), result.is_empty());
        assert_eq!(
            index("forward").ordered_descriptor().is_some(),
            result.is_empty()
        );
    }
}

#[test]
fn ordered_scalar_forwarding_refuses_a_staged_dispatch() {
    use crate::compiler_frontend::hir::hir_side_table::CallOperandDispatch;

    let mut fixture = ResultFixture::new(
        r#"Leaf = (n I32)
Pair = (left Leaf, right Leaf)
writer {left ~Pair, right ~Pair :
    ~left.right.n = 17
    ~left.left.n = 23
}
forward {left ~Pair, right ~Pair :
    writer(right = ~right, left = ~left)
}
"#,
    );
    let entry = named_function(&fixture.checker(), "forward").entry;
    let entry = fixture
        .0
        .hir
        .blocks
        .iter_mut()
        .find(|block| block.id == entry)
        .unwrap();
    // Dropping the reservation but retaining its schedule isolates the schedule
    // check from the independent single-statement check. Never replay this HIR.
    let [reservation, call] = entry.statements.as_slice() else {
        panic!("the reordered whole operands have one reservation and a dispatch");
    };
    assert!(matches!(
        reservation.kind,
        HirStatementKind::ReserveCallOperand { .. }
    ));
    let dispatch = CallOperandDispatch::Statement(call.id);
    entry.statements.remove(0);
    let schedule = fixture.0.hir.side_table.call_operands();
    let site = schedule
        .site(schedule.at_dispatch(dispatch).unwrap())
        .unwrap();
    assert!(site.stages().next().is_some());
    let qualifies = |fixture: &ResultFixture| {
        let (checker, indices) = fixture.indexed();
        let writer = named_function(&checker, "writer");
        let forward = named_function(&checker, "forward");
        assert!(indices[&writer.id].ordered_descriptor().is_some());
        indices[&forward.id].ordered_descriptor().is_some()
    };
    assert!(!qualifies(&fixture));
    *fixture.0.hir.side_table.call_operands_mut() = Default::default();
    assert!(qualifies(&fixture), "the dispatch otherwise qualifies");
}

#[test]
fn ordered_scalar_forwarding_requires_known_stable_custody() {
    use std::sync::Arc;

    let mut fixture = ResultFixture::new(
        r#"Holder = (n I32)
writer {priya ~Holder, rob ~Holder :
    ~priya.n = 17
    ~rob.n = 23
}
forward {priya ~Holder, rob ~Holder :
    writer(~priya, ~rob)
}
priya ~= Holder(1)
rob ~= Holder(2)
forward(~priya, ~rob)
"#,
    );
    let (writer, pending) = {
        let (checker, _) = fixture.indexed();
        let writer = named_function(&checker, "writer").id;
        (writer, checker.public_call_summaries[&writer].clone())
    };
    let identity = use_generated_call(&mut fixture, writer);
    let target = CallTarget::Generated(Box::new(identity.clone()));
    fixture
        .0
        .hir
        .function_ids_by_generated
        .insert(identity.clone(), writer);
    fixture
        .0
        .hir
        .generated_call_summaries
        .insert(identity.clone(), pending);
    let (descriptor, row) = {
        let (checker, indices) = fixture.indexed();
        let writer = named_function(&checker, "writer");
        let index = &indices[&writer.id];
        let descriptor = Arc::clone(index.ordered_descriptor().unwrap());
        let mut row = checker.public_call_summaries[&writer.id].clone();
        row.return_alias = FunctionReturnAliasSummary::Known(Box::new(
            index.evaluate_canonical(&checker, writer).unwrap(),
        ));
        (descriptor, row)
    };
    assert!(descriptor.provider.matches_target(&target));
    let qualifies = |fixture: &ResultFixture| {
        let (checker, indices) = fixture.indexed();
        indices[&named_function(&checker, "forward").id]
            .ordered_descriptor()
            .is_some()
    };
    fixture
        .0
        .hir
        .ordered_call_descriptors
        .insert(target.clone(), Arc::clone(&descriptor));
    assert!(
        !qualifies(&fixture),
        "descriptor-only Pending is not stable custody"
    );

    fixture.0.hir.generated_call_summaries.insert(identity, row);
    fixture.0.hir.ordered_call_descriptors.remove(&target);
    assert!(
        !qualifies(&fixture),
        "a retained row cannot author structural evidence"
    );
    fixture
        .0
        .hir
        .ordered_call_descriptors
        .insert(target.clone(), Arc::new((*descriptor).clone()));
    assert!(
        !qualifies(&fixture),
        "structural equality does not establish custody"
    );

    fixture
        .0
        .hir
        .ordered_call_descriptors
        .insert(target, descriptor);
    assert!(qualifies(&fixture));
    fixture.checker().run_cold().unwrap();
}

#[test]
fn ordered_scalar_forwarding_transfers_every_pure_stream() {
    let fixture = ResultFixture::new(
        r#"Holder = (n I32)
Marker = (tag I32)
writer {priya ~Holder, rob ~Holder, emmy ~Marker, huw ~Marker :
    ~priya.n = 17
    ~huw.tag = 29
    ~rob.n = 23
    ~emmy.tag = 31
}
forward {priya ~Holder, rob ~Holder, emmy ~Marker, huw ~Marker :
    writer(~rob, ~priya, ~huw, ~emmy)
}
"#,
    );
    fixture.with_results(|function, checker| {
        let streams = |name| {
            facts(checker, function(name))
                .success
                .factors()
                .iter()
                .filter_map(|factor| match factor {
                    Lane::Ordered(factor) => Some(factor.stream().scalar_ports().unwrap().len()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(streams("writer"), [2, 2]);
        assert_eq!(streams("forward"), [4]);
    });
}

#[test]
fn ordered_scalar_forwarding_preserves_observed_aliases_and_order() {
    use std::sync::Arc;

    let mut fixture = ResultFixture::new(
        r#"Tag = (tag I32)
Leaf = (n I32)
Pair = (left Leaf, right Leaf)
gate {priya Tag, rob Tag :
    return
}
writer {priya Tag, rob Tag, pair ~Pair :
    gate(priya, rob)
    ~pair.right.n = 17
    ~pair.left.n = 23
}
forward {priya Tag, rob Tag, pair ~Pair :
    writer(priya, rob, ~pair)
}
outer {priya Tag, rob Tag, pair ~Pair :
    forward(rob, priya, ~pair)
}
observe_writer {priya Tag, rob Tag, pair ~Pair  -> I32:
    writer(priya, rob, ~pair)
    return pair.left.n
}
observe_forward {priya Tag, rob Tag, pair ~Pair  -> I32:
    forward(priya, rob, ~pair)
    return pair.left.n
}
observe_outer {priya Tag, rob Tag, pair ~Pair  -> I32:
    outer(priya, rob, ~pair)
    return pair.left.n
}
one ~= Leaf(0)
same ~= Pair(one, one)
apart ~= Pair(Leaf(0), Leaf(0))
first = observe_outer(Tag(0), Tag(1), ~same)
second = observe_outer(Tag(0), Tag(1), ~apart)
$runtime
[:[first + second]]
"#,
    );
    let (gate, summary) = {
        let mut checker = fixture.checker();
        checker.build_public_call_summaries().unwrap();
        let gate = named_function(&checker, "gate").id;
        (gate, checker.public_call_summaries[&gate].clone())
    };
    assert!(
        crate::compiler_frontend::analysis::borrow_checker::final_hir_void_helper(
            &fixture.0.hir,
            gate,
        )
    );
    let gate = use_generated_call(&mut fixture, gate);
    fixture
        .0
        .hir
        .generated_call_summaries
        .insert(gate.clone(), summary);
    let old = fixture.checker().run_cold().unwrap();
    fixture
        .0
        .hir
        .ordered_void_helpers
        .insert(gate, Arc::new(()));
    let new = fixture.checker().run_cold().unwrap();
    assert_eq!(old.analysis.statement_facts, new.analysis.statement_facts);
    assert_eq!(old.analysis.terminator_facts, new.analysis.terminator_facts);
    let checker = fixture.checker();
    for name in ["writer", "forward", "outer"] {
        let id = named_function(&checker, name).id;
        let row = new.analysis.public_call_summaries[&id]
            .return_alias
            .facts()
            .unwrap();
        let [Lane::Ordered(factor)] = row.success.factors() else {
            panic!("{name} does not forward the certified scalar stream");
        };
        let steps = factor.stream().scalar_ports().unwrap();
        assert_eq!(steps.len(), 2);
        assert!(
            steps[0] > steps[1],
            "{name} preserves authored right-before-left order"
        );
    }
    for name in ["observe_writer", "observe_forward", "observe_outer"] {
        let id = named_function(&checker, name).id;
        let [old, new] = [&old, &new].map(|report| {
            report.analysis.public_call_summaries[&id]
                .return_alias
                .facts()
                .unwrap()
        });
        assert!(!new.success.contains_ordered());
        assert!(
            new.contains_transfer(old) && old.contains_transfer(new),
            "{name}"
        );
        for (equal, expected_cells) in [(false, 2), (true, 1)] {
            let product = new
                .success
                .for_presentation(|predicate| {
                    matches!(predicate, typed::guard::Predicate::Equal(..)) && equal
                })
                .unwrap();
            let count: usize = product
                .components()
                .iter()
                .map(|component| {
                    assert_eq!(component.alternatives.len(), 1);
                    component.alternatives[0].cells.len()
                })
                .sum();
            assert_eq!(count, expected_cells, "{name}: equality {equal}");
        }
    }
}

#[test]
fn same_winner_store_twin_keeps_simultaneous_storage_alternatives() {
    let fixture = ResultFixture::new(
        r#"Leaf = (n I32)
Pair = (left Leaf, right Leaf)
relay {pair ~Pair  -> I32:
    ~pair.left.n = 17
    ~pair.right.n = 23
    return pair.right.n
}
"#,
    );
    let (checker, indices) = fixture.indexed();
    let relay = named_function(&checker, "relay");
    let index = &indices[&relay.id];
    assert!(index.ordered_descriptor().is_none());
    let facts = index.evaluate_canonical(&checker, relay).unwrap();
    for (same, expected_cells) in [(false, 2), (true, 1)] {
        let product = facts
            .success
            .for_presentation(|predicate| {
                matches!(predicate, typed::guard::Predicate::Equal(..)) && same
            })
            .unwrap();
        let mut cells = 0;
        let mut results = 0;
        for component in product.components() {
            let first = &component.alternatives[0];
            cells += first.cells.len();
            results += first.results.len();
            for post in &component.alternatives {
                assert_eq!(post.cells.len(), first.cells.len());
                assert_eq!(post.results.len(), first.results.len());
                assert!(post.results.iter().all(|(_, result)| matches!(
                    result.source,
                    ValueSource::Scalar(typed::ScalarSource::Independent)
                )));
            }
        }
        assert_eq!(cells, expected_cells);
        assert_eq!(results, 1);
    }
}

#[test]
fn same_winner_loan_twin_preserves_downstream_conflict() {
    let source = r#"Leaf = (items [I32], n I32)
Pair = (left Leaf, right Leaf)
relay {pair ~Pair, incoming [I32]  -> I32:
    ~pair.left.n = 17
    ~pair.right.n = 23
    ~pair.left.items = incoming
    return pair.right.n
}
probe {  -> I32:
    priya ~= Leaf([1], 0)
    rob ~= Leaf([2], 0)
    pair ~= Pair(priya, rob)
    incoming ~= [3]
    result = relay(~pair, incoming)
    held = pair.right.items
    ~incoming.push(4)
    return result + held.length()
}
"#;
    let apart = ResultFixture::new(source);
    let same = ResultFixture::new(&source.replace("Pair(priya, rob)", "Pair(priya, priya)"));
    for fixture in [&apart, &same] {
        let (checker, indices) = fixture.indexed();
        let relay = named_function(&checker, "relay");
        assert!(indices[&relay.id].ordered_descriptor().is_none());
    }
    apart
        .checker()
        .run_cold()
        .expect("the surviving loan is disjoint");
    let failure = same
        .checker()
        .run_cold()
        .unwrap_err()
        .into_draft_or_infrastructure()
        .expect("a real loan conflict");
    let diagnostics = crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test(
        crate::compiler_frontend::compiler_messages::DiagnosticBag::from(failure), None,
    );
    assert_eq!(
        diagnostics.first().unwrap().descriptor().code,
        "MOTH-BORROW-0007"
    );
}

#[test]
fn ordered_scalar_effects_reach_map_error_and_later_bottom() {
    let fixture = ResultFixture::new(
        r#"Leaf = (n I32)
Pair = (left Leaf, right Leaf)
Saved = (items [I32])
replace {pair ~Pair :
    ~pair.right.n = 17
    ~pair.left.n = 23
}
stop {  -> !:
    loop true {
    }
}
failed {pair ~Pair, saved ~Saved, incoming [I32], map ~[String -> I32]  -> I32, Error!:
    replace(~pair)
    ~saved.items = incoming
    return ~map.remove("missing")!
}
bottom {pair ~Pair, saved ~Saved, incoming [I32], map ~[String -> I32]  -> !:
    unused = failed(~pair, ~saved, incoming, ~map) catch then 0
    stop()
}
probe {  -> I32:
    pair ~= Pair(Leaf(1), Leaf(2))
    saved ~= Saved([1])
    map ~= ["present" -> 9]
    result = failed(~pair, ~saved, [2], ~map) catch then 0
    return result + pair.left.n + map.length()
}
"#,
    );
    fixture.with_results(|function, checker| {
        let provider = facts(checker, function("replace"));
        assert!(
            provider
                .success
                .factors()
                .iter()
                .any(|factor| matches!(factor, Lane::Ordered(_)))
        );
        let prefix = facts(checker, function("failed"));
        assert!(prefix.executed_may_retain(2));
        let check_permission = |prefix: &TypedCallAllocationFacts| {
            assert!(prefix.permissions.iter().any(|permission| {
                permission
                    .target
                    .roots()
                    .iter()
                    .any(|port| port.parameter(&prefix.ports) == 0)
            }));
            assert!(prefix.permissions.iter().any(|permission| {
                permission
                    .target
                    .roots()
                    .iter()
                    .any(|port| port.parameter(&prefix.ports) == 1)
            }));
        };
        check_permission(prefix);
        let mut errors = 0;
        let mut observed_earlier_store = false;
        for_each_post(&prefix.error, |post| {
            errors += 1;
            assert!(
                post.families.is_empty(),
                "map removal is a success-only edit"
            );
            observed_earlier_store |= post.cells.iter().any(|(cell, _)| {
                matches!(cell, CellPort::Edge(ObjectRef::Entry(holder), _)
                    if holder.parameter(&prefix.ports) == 0)
            });
        });
        assert!(errors > 0 && observed_earlier_store);
        let bottom = facts(checker, function("bottom"));
        assert_eq!(bottom.success, Lane::Bottom);
        assert_eq!(bottom.error, Lane::Bottom);
        assert!(bottom.executed_may_retain(2));
        check_permission(bottom);
    });
}

fn assert_unprojectable_call_prerequisite(error: BorrowCheckError) {
    let failure = error
        .into_draft_or_infrastructure()
        .expect_err("infrastructure failure");
    assert_eq!(
        (failure.kind, failure.stage, failure.message()),
        (
            InfrastructureFailureKind::Internal,
            CompilerStage::BorrowChecking,
            super::UNPROJECTABLE_CALL_PREREQUISITE,
        ),
    );
}

pub(in super::super) fn assert_snapshot_facts(
    actual: &TypedCallAllocationFacts,
    reference: &TypedCallAllocationFacts,
) {
    assert_eq!(actual, reference);
    assert!(actual.contains_transfer(reference));
    assert!(reference.contains_transfer(actual));
    assert_eq!(actual.is_transfer_bottom(), reference.is_transfer_bottom());
    for error in [false, true] {
        let (actual, reference) = (actual.lane(error), reference.lane(error));
        assert_eq!(actual.structural_reach(), reference.structural_reach());
        assert_eq!(
            actual.snapshot_graph_for_test(),
            reference.snapshot_graph_for_test()
        );
        assert_eq!(
            actual.snapshot_size_for_test(),
            reference.snapshot_size_for_test()
        );
    }
}

pub(in super::super) fn compare_snapshot_reports(
    fixture: &ResultFixture,
) -> crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport {
    use crate::compiler_frontend::public_call_summary::{
        PublicCallSummaryTransition, allocation_outcomes,
        typed::lane::with_reference_snapshot_fold, validate_call_allocation_transition,
    };

    let run = || {
        fixture
            .checker()
            .run_cold()
            .expect("accepted ordinary extraction fixture")
    };
    let actual = run();
    let reference = with_reference_snapshot_fold(run);
    let lhs = &actual.analysis;
    let rhs = &reference.analysis;
    assert!(!lhs.statement_facts.is_empty());
    assert!(!lhs.terminator_facts.is_empty());
    assert!(lhs.value_facts().next().is_some());
    assert_eq!(lhs.statement_facts, rhs.statement_facts);
    assert_eq!(lhs.terminator_facts, rhs.terminator_facts);
    assert_eq!(lhs.public_call_summaries, rhs.public_call_summaries);

    let checker = fixture.checker();
    for function in &checker.module.functions {
        let actual = &lhs.public_call_summaries[&function.id];
        let reference = &rhs.public_call_summaries[&function.id];
        let actual_facts = actual.return_alias.facts().unwrap();
        assert_snapshot_facts(actual_facts, reference.return_alias.facts().unwrap());
        let outcomes = Some(allocation_outcomes(&function.return_contract));
        let admission =
            admit_local_allocation(&checker, function, &actual.parameters, actual_facts).unwrap();
        assert_eq!(
            admission.transition(None).unwrap(),
            PublicCallSummaryTransition::Widened,
        );
        for (previous, next) in [(actual, reference), (reference, actual)] {
            assert_eq!(
                validate_call_allocation_transition(Some(previous), next, outcomes).unwrap(),
                PublicCallSummaryTransition::Unchanged,
            );
        }
    }
    actual
}

#[test]
fn imported_passthrough_keeps_validated_replay() {
    use super::super::test_support::build_sparse_index_for_test;
    use crate::compiler_frontend::public_call_summary::CallAllocationAdmission;
    use crate::compiler_frontend::tests::hir_fixture_support::ImportedCallFixture;

    let fixture =
        ImportedCallFixture::new("$export\npass {value String  -> String:\n    return value\n}\n");
    let mut donor = ResultFixture::checker_for(&fixture.donor);
    let indexes = build_sparse_index_for_test(&mut donor).unwrap();
    let function = named_function(&donor, "pass");
    let index = &indexes[&function.id];
    let mut summary = donor.public_call_summaries[&function.id].clone();
    let delivered = index.evaluate_canonical(&donor, function).unwrap();
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(delivered));
    let source = "@donor pass\nrelay {value String  -> String:\n    return pass(value)\n}\n";

    let relay = ResultFixture(fixture.lower_relay(function.id, summary, source));
    let (checker, indexes) = relay.indexed();
    let function = named_function(&checker, "relay");
    let facts = indexes[&function.id]
        .evaluate_canonical(&checker, function)
        .unwrap();
    let summary = &checker.public_call_summaries[&function.id];
    assert!(
        CallAllocationAdmission::new(&summary.parameters, Some(&facts), Some((Some(1), false)))
            .unwrap()
            .has_transfer()
    );
    assert!(has_result_entry(&facts, 0, &[], 0, &[]));
    assert_eq!(facts.error, Lane::Bottom);
}

fn guarded_generated_gate(
    fixture: &mut ResultFixture,
    name: &str,
    paths: &[CallField],
    guard: bool,
) {
    use crate::compiler_frontend::public_call_summary::typed::{
        guard::{Guard, IdentityKind, Predicate},
        lane::Product,
    };
    let (id, mut input) = {
        let (checker, _) = fixture.indexed();
        let id = named_function(&checker, name).id;
        (id, checker.public_call_summaries[&id].clone())
    };
    let identity = use_generated_call(fixture, id);
    let target = CallTarget::Generated(Box::new(identity.clone()));
    for block in &mut fixture.0.hir.blocks {
        for statement in &mut block.statements {
            if let HirStatementKind::Call { target: old, .. } = &mut statement.kind
                && *old == CallTarget::Local(id)
            {
                *old = target.clone();
            }
        }
    }
    let ports = (0..input.parameters.len())
        .map(|parameter| EntryPort::Value {
            parameter,
            path: paths.into(),
        })
        .collect();
    let success = if guard {
        Lane::guarded(
            Guard::new([(
                Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1)),
                true,
            )])
            .unwrap(),
            Product::default(),
        )
    } else {
        Lane::Returning(Product::default())
    };
    input.return_alias = FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        ports,
        success,
        may_retain: vec![0],
        ..Default::default()
    }));
    fixture
        .0
        .hir
        .generated_call_summaries
        .insert(identity, input);
}

fn evaluate_guard_witness(
    checker: &BorrowChecker<'_>,
    function: &HirFunction,
    index: &SparseFunction,
    presentations: RangeInclusive<usize>,
    matcher_work: Option<usize>,
) -> TypedCallAllocationFacts {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };

    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    reset_frontend_counters();
    let facts = index.evaluate_canonical(checker, function).unwrap();
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    {
        let counts = frontend_counter_test_values(&[
            FrontendCounter::BorrowEntryGuardPresentations,
            FrontendCounter::BorrowMatcherGuardTests,
            FrontendCounter::BorrowMatcherProductVisits,
        ]);
        assert!(
            presentations.contains(&counts[0]),
            "{:?}: {} entry presentations, expected {presentations:?}",
            function.id,
            counts[0],
        );
        if let Some(bound) = matcher_work {
            assert!(
                counts[1] + counts[2] <= bound,
                "{:?}: {} guard tests and {} product visits, work bound {bound}",
                function.id,
                counts[1],
                counts[2],
            );
        }
    }
    #[cfg(not(all(feature = "benchmark_counters", feature = "timers")))]
    let _ = (presentations, matcher_work);
    facts
}

fn publish_facts(
    checker: &mut BorrowChecker<'_>,
    function: FunctionId,
    facts: TypedCallAllocationFacts,
) {
    checker
        .public_call_summaries
        .get_mut(&function)
        .unwrap()
        .return_alias = FunctionReturnAliasSummary::Known(Box::new(facts));
}

fn root_port(ports: &[EntryPort], parameter: usize) -> PortId {
    entry_value_port(ports, parameter, &[])
        .unwrap_or_else(|| panic!("missing root value port for parameter {parameter}"))
}

fn field_port(ports: &[EntryPort], holder: PortId, field: CallField) -> PortId {
    PortId(
        ports
            .iter()
            .position(|port| *port == EntryPort::Edge(holder, field))
            .unwrap_or_else(|| panic!("missing {field:?} entry edge of {holder:?}")) as u32,
    )
}

fn assert_replacement_and_result(
    product: &Product,
    destination: &CellPort,
    stored: &ValueSource,
    returned: &ValueSource,
) {
    let posts = product
        .components()
        .iter()
        .flat_map(|component| &component.alternatives);
    let mut cells = posts.clone().flat_map(|post| &post.cells);
    let Some((target, CellPost::Replace(values))) = cells.next() else {
        panic!("expected an exact replacement of {destination:?}: {product:?}");
    };
    assert_eq!(target, destination);
    assert!(
        cells.next().is_none(),
        "expected only one cell edit: {product:?}"
    );
    let [Some(value)] = values.as_slice() else {
        panic!("expected one stored value, got {values:?}");
    };
    assert_eq!(&value.source, stored);

    let mut results = posts.flat_map(|post| &post.results);
    let Some((0, value)) = results.next() else {
        panic!("expected a value in result slot 0: {product:?}");
    };
    assert_eq!(&value.source, returned);
    assert!(
        results.next().is_none(),
        "expected only one result: {product:?}"
    );
}

const PENDING_ALIAS_STASH: &str = r#"
stash {flag Bool, delay Bool, target ~Holder, child [I32]  -> Holder?:
    writer ~= [0]
    if flag {
        missing ~= pick()?
        ~writer = missing.items
    else:
        if delay {
            ~writer = [1]
        else:
            ~writer = [2]
        }
    }
    ~writer = target.items
    ~writer = child
    return target
}
"#;

#[test]
fn entry_identity_presentations_respect_transitive_equality() {
    use super::visit_entry_identities;
    use crate::compiler_frontend::public_call_summary::typed::guard::{
        IdentityKind, Predicate, ProjectionCongruence,
    };

    let [a, b, c] = [PortId(0), PortId(1), PortId(2)];
    let equal = |left, right| Predicate::Equal(IdentityKind::Allocation, left, right);
    let mut presentations = Vec::new();
    visit_entry_identities(
        &ProjectionCongruence::default(),
        &[equal(a, b), equal(a, c), equal(b, c)],
        &mut Vec::new(),
        &mut |_, facts| {
            let classes: std::collections::BTreeMap<_, _> = facts.allocation_members().collect();
            assert!(
                classes
                    .values()
                    .all(|leader| classes.get(leader) == Some(leader))
            );
            let root = |port| classes.get(&port).copied().unwrap_or(port);
            presentations.push([root(a), root(b), root(c)]);
            Ok::<_, Infallible>(())
        },
    )
    .unwrap();
    presentations.sort_unstable();
    assert_eq!(
        presentations,
        [[a, a, a], [a, a, c], [a, b, a], [a, b, b], [a, b, c]],
    );
}

#[test]
fn the_physical_entry_seed_uses_closed_named_cell_identity() {
    use super::capture_entry_value;
    use crate::compiler_frontend::analysis::borrow_checker::{
        state::BorrowState, transfer::OperationView,
    };
    use crate::compiler_frontend::public_call_summary::typed::guard::{IdentityKind, Predicate};

    let fixture = ResultFixture::new(include_str!(
        "../../../../../../tests/cases/borrow_entry_sibling_deep_holder_loan_rejected/input/@entry.moth"
    ));
    let (checker, indices) = fixture.indexed();
    let function = named_function(&checker, "extract");
    let index = &indices[&function.id];
    let reachable = checker.collect_reachable_blocks(function).unwrap();
    let layout = checker.build_function_layout(function, &reachable).unwrap();
    let view = OperationView::from_layout(&layout);
    let port = |path: &[CallField]| {
        PortId(index.ports.iter().position(|entry| matches!(entry,
        EntryPort::Value { parameter: 0, path: observed } if path == observed.as_ref()
    )).expect("the seed has the named coordinate") as u32)
    };
    let left = [CallField::Field(0), CallField::Field(0)];
    let right = [CallField::Field(1), CallField::Field(0)];
    let parent = Predicate::Equal(
        IdentityKind::Allocation,
        port(&left[..1]),
        port(&right[..1]),
    );
    let child = Predicate::Equal(IdentityKind::Allocation, port(&left), port(&right));
    let seed = |predicates: &[_]| {
        let facts = index.congruence.close(predicates).expect("feasible entry");
        let mut state = BorrowState::new_uninitialized(layout.local_count());
        state.initialize_parameter(layout.index_of(function.params[0]).unwrap());
        index
            .seed_entry_allocations(&checker, function, view, &mut state, &facts)
            .unwrap();
        [left, right].map(|path| {
            let capture = capture_entry_value(&checker, function, view, &state, 0, &path).unwrap();
            (
                capture.address.unwrap().definite().unwrap(),
                capture.value.values,
            )
        })
    };
    let same_cell = seed(&[(child, true), (parent, true)]);
    assert_eq!(same_cell, seed(&[(parent, true), (child, true)]));
    assert_eq!(same_cell[0], same_cell[1]);
    assert!(
        index
            .congruence
            .close(&[(child, false), (parent, true)])
            .is_none()
    );

    let equal_children = seed(&[(parent, false), (child, true)]);
    assert_ne!(equal_children[0].0, equal_children[1].0);
    assert_eq!(equal_children[0].1, equal_children[1].1);
}

#[test]
fn independent_reach_gates_do_not_multiply_entry_presentations() {
    use crate::compiler_frontend::public_call_summary::typed::{
        ScalarSource,
        guard::{IdentityKind, Predicate},
    };

    let port = |index: &SparseFunction, parameter| root_port(&index.ports, parameter);
    let support = |index: &SparseFunction, id: PortId| index.port_supports[id.0 as usize];
    let guard_basis = |index: &SparseFunction, pairs: &[(usize, usize)]| {
        let mut expected: Vec<_> = pairs
            .iter()
            .map(|&(left, right)| {
                let (left, right) = (port(index, left), port(index, right));
                assert_eq!(support(index, left), support(index, right));
                Predicate::Equal(IdentityKind::Allocation, left.min(right), left.max(right))
            })
            .collect();
        expected.sort_unstable();
        let mut guards: Vec<_> = index
            .observations
            .values()
            .flat_map(|entry| entry.identities.iter().copied())
            .collect();
        guards.sort_unstable();
        assert_eq!(guards, expected);
        guards
    };
    let parameters = |width| {
        (0..width)
            .map(|i| format!("p{i} Holder"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    for (width, guarded) in [(2, true), (6, true), (12, true), (12, false)] {
        let arity = if guarded { 2 * width } else { width };
        let formals = parameters(arity);
        let actuals = (0..arity)
            .map(|i| format!("p{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let (provider, calls, pairs, visits, extra) = if guarded {
            (
                "left Holder, right Holder".to_owned(),
                (0..width)
                    .map(|i| format!("    gate(p{}, p{})\n", 2 * i, 2 * i + 1))
                    .collect::<String>(),
                (0..width).map(|i| (2 * i, 2 * i + 1)).collect::<Vec<_>>(),
                2 * width,
                r#"
interacting {p Holder, q Holder, r Holder :
    gate(p, q)
    gate(p, r)
    return
}
"#
                .to_owned(),
            )
        } else {
            (
                formals.clone(),
                format!("    gate({actuals})\n"),
                (0..width)
                    .flat_map(|left| (left + 1..width).map(move |right| (left, right)))
                    .collect(),
                1,
                format!(
                    r#"
pair_gate {{left Holder, right Holder :
    return
}}
interacting {{{formals}, extra Holder :
    gate({actuals})
    pair_gate(p0, extra)
    return
}}
"#
                ),
            )
        };
        let mut fixture = ResultFixture::new(&format!(
            r#"Holder = (tag I32)
Saved = (tag I32)
gate {{{provider} :
    return
}}
scalar_identity {{value I32  -> I32:
    return value
}}
set_scalar {{slot ~I32, source I32 :
    ~slot = source
    return
}}
bare {{{formals} :
{calls}    return
}}
literal {{{formals}  -> I32:
{calls}    return 0
}}
forward {{{formals}  -> I32:
    return literal({actuals})
}}
scalar {{{formals}, marker I32  -> I32:
    unrelated = marker
{calls}    return unrelated
}}
scalar_call {{{formals}, marker I32  -> I32:
{calls}    unrelated = scalar_identity(marker)
    return unrelated
}}
stored {{{formals}, dst ~Saved  -> I32:
{calls}    ~dst.tag = 17
    return 0
}}
stored_before {{{formals}, dst ~Saved  -> I32:
    ~dst.tag = 17
{calls}    return 0
}}
stored_staged {{{formals}, dst ~Saved  -> I32:
{calls}    set_scalar(~dst.tag, scalar_identity(17))
    return 0
}}
fresh {{{formals}  -> Holder:
{calls}    return Holder(0)
}}
dependent {{{formals}  -> Holder:
{calls}    return p0
}}
{extra}
"#
        ));
        guarded_generated_gate(&mut fixture, "gate", &[], guarded);
        if !guarded {
            guarded_generated_gate(&mut fixture, "pair_gate", &[], true);
        }
        let (mut checker, indices) = fixture.indexed();
        for callee in ["scalar_identity", "set_scalar"] {
            let callee = named_function(&checker, callee);
            let facts = indices[&callee.id]
                .evaluate_canonical(&checker, callee)
                .unwrap();
            publish_facts(&mut checker, callee.id, facts);
        }
        for name in [
            "bare",
            "literal",
            "scalar",
            "scalar_call",
            "stored",
            "stored_before",
            "stored_staged",
            "fresh",
        ] {
            let caller = named_function(&checker, name);
            let index = &indices[&caller.id];
            if name == "stored_staged" {
                let schedule = checker.module.side_table.call_operands();
                assert!(
                    checker.module.blocks[checker.block_index_by_id[&caller.entry]]
                        .statements
                        .iter()
                        .any(|statement| schedule.at_stage(statement.id).is_some())
                );
                assert!(index.linear().is_some());
            }
            let guards = guard_basis(index, &pairs);
            let reach: std::collections::BTreeSet<_> = pairs
                .iter()
                .map(|&(parameter, _)| support(index, port(index, parameter)))
                .collect();
            assert_eq!(reach.len(), if guarded { width } else { 1 });
            assert!(
                reach
                    .iter()
                    .all(|id| index.reach_supports.values().any(|route| route == id))
            );
            if name != "bare" {
                assert!(
                    !reach.contains(&index.result_supports[&(false, 0)]),
                    "{name}, width {width}, guarded {guarded}: result joined the gate",
                );
            }
            let destination = if matches!(name, "stored" | "stored_before" | "stored_staged") {
                let holder = port(index, arity);
                let field = CallField::Field(0);
                let edge = field_port(&index.ports, holder, field);
                assert!(
                    !reach.contains(&support(index, edge)),
                    "different-nominal store joined the gate, width {width}, guarded {guarded}",
                );
                Some(CellPort::Edge(ObjectRef::Entry(holder), field))
            } else {
                None
            };
            let expected = visits + usize::from(name != "bare");
            let bound = if matches!(
                name,
                "stored" | "stored_before" | "stored_staged" | "scalar_call"
            ) {
                // The independent continuation may have another support, but
                // must not pay again for the gate's equality presentations.
                1..=expected + 2
            } else {
                expected..=expected
            };
            let facts = evaluate_guard_witness(&checker, caller, index, bound, None);
            if width == 2 && guarded {
                use crate::compiler_frontend::public_call_summary::typed::{
                    SupportId, lane::with_reference_snapshot_fold,
                };
                let reference = with_reference_snapshot_fold(|| {
                    index.evaluate_canonical(&checker, caller).unwrap()
                });
                assert_snapshot_facts(&facts, &reference);
                for id in 0..facts.support_count {
                    let selected = [SupportId(id as u32)];
                    let owns = |predicate| {
                        let port = match predicate {
                            Predicate::Equal(_, port, _)
                            | Predicate::Role(port, _)
                            | Predicate::Writable(port)
                            | Predicate::DerivedFrom(port, _) => port,
                        };
                        support(index, port) == selected[0]
                    };
                    let project = |lane: &Lane| lane.project_components(&selected, owns);
                    let actual = project(&facts.success).expect("independent support projects");
                    let reference =
                        project(&reference.success).expect("reference support projects");
                    assert_eq!(actual, reference);
                    assert_eq!(actual.structural_reach(), reference.structural_reach());
                    for mask in 0..1 << guards.len() {
                        let holds = |predicate| {
                            guards
                                .binary_search(&predicate)
                                .is_ok_and(|bit| mask & (1 << bit) != 0)
                        };
                        assert_eq!(
                            actual.for_presentation(holds),
                            reference.for_presentation(holds),
                        );
                    }
                }
            }
            assert_eq!(
                facts.may_retain,
                if guarded {
                    (0..width).map(|i| 2 * i).collect::<Vec<_>>()
                } else {
                    vec![0]
                }
            );
            let success = facts.success.for_presentation(|_| true).unwrap();
            if guarded {
                for &false_guard in &guards {
                    assert!(
                        facts
                            .success
                            .for_presentation(|guard| guard != false_guard)
                            .is_none()
                    );
                }
            } else {
                assert_eq!(facts.success.structural_reach(), Some(true));
            }
            if name == "fresh" {
                assert!(has_fresh_result(&facts, 0, &[]));
            } else if matches!(name, "scalar" | "scalar_call") {
                let Some(ObjectRef::Entry(marker)) = entry(&facts, arity, &[]) else {
                    panic!("missing independent scalar input: {facts:?}");
                };
                for_each_post(&facts.success, |post| {
                    assert!(post.results.iter().any(|(slot, value)| {
                        *slot == 0
                            && value.source == ValueSource::Scalar(ScalarSource::EntryValue(marker))
                    }));
                });
            }
            if let Some(destination) = destination {
                assert!(
                    success
                        .components()
                        .iter()
                        .flat_map(|component| &component.alternatives)
                        .any(|post| post.cells.iter().any(|(cell, edit)| {
                            *cell == destination && matches!(edit, CellPost::Replace(_))
                        })),
                    "the later store must survive on the returning lane",
                );
                assert!(!facts.permissions.is_empty());
                for requirement in &facts.permissions {
                    let observe = |predicate| {
                        requirement
                            .guard
                            .literals()
                            .iter()
                            .find(|&&(test, _)| test == predicate)
                            .is_none_or(|&(_, holds)| holds)
                    };
                    assert!(requirement.for_presentation(observe));
                    for &absent in &guards {
                        assert_eq!(
                            requirement.for_presentation(
                                |predicate| predicate != absent && observe(predicate)
                            ),
                            !guarded || name == "stored_before",
                            "permission must follow execution order: {name}: {requirement:?}"
                        );
                    }
                }
            }
            if name == "literal" {
                publish_facts(&mut checker, caller.id, facts);
            }
        }
        let forward = named_function(&checker, "forward");
        let index = &indices[&forward.id];
        let guards = guard_basis(index, &pairs);
        assert_ne!(
            index.result_supports[&(false, 0)],
            support(index, port(index, 0)),
            "the equality basis must not be replayed to return the forwarded scalar",
        );
        let facts = evaluate_guard_witness(&checker, forward, index, visits + 1..=visits + 1, None);
        assert_eq!(facts.success.result_extent(), 1);
        assert!(facts.success.for_presentation(|_| true).is_some());
        if guarded {
            assert!(guards.iter().all(|&false_guard| {
                facts
                    .success
                    .for_presentation(|test| test != false_guard)
                    .is_none()
            }));
        } else {
            assert_eq!(facts.may_retain, [0]);
            assert_eq!(facts.success.structural_reach(), Some(true));
        }
        let dependent = &indices[&named_function(&checker, "dependent").id];
        assert_eq!(
            dependent.result_supports[&(false, 0)],
            support(dependent, port(dependent, 0)),
            "the result observes a gate operand",
        );
        let interacting = named_function(&checker, "interacting");
        let index = &indices[&interacting.id];
        let joint = support(index, port(index, 0));
        assert_eq!(
            index.reach_supports.values().copied().collect::<Vec<_>>(),
            [joint, joint],
        );
        if guarded {
            let guards = guard_basis(index, &[(0, 1), (0, 2)]);
            let facts = evaluate_guard_witness(&checker, interacting, index, 4..=4, None);
            assert!(facts.success.for_presentation(|_| true).is_some());
            for false_guard in guards {
                assert!(
                    facts
                        .success
                        .for_presentation(|guard| guard != false_guard)
                        .is_none()
                );
            }
        } else {
            // Index only: replaying this joint basis would enumerate over
            // four million partitions even before adding the sibling's bit.
            let mut shared_pairs = pairs.clone();
            shared_pairs.push((0, width));
            guard_basis(index, &shared_pairs);
        }
    }
}

#[test]
fn forward_of_wide_uniform_gate_keeps_the_relay_store_independent() {
    use crate::compiler_frontend::public_call_summary::typed::guard::{
        IdentityKind, Predicate, Role,
    };

    const WIDTH: usize = 12;
    let formals = (0..WIDTH)
        .map(|i| format!("p{i} Holder"))
        .collect::<Vec<_>>()
        .join(", ");
    let actuals = (0..WIDTH)
        .map(|i| format!("p{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let tail = formals.split_once(", ").unwrap().1;
    let tail_actuals = actuals.split_once(", ").unwrap().1;
    let mut fixture = ResultFixture::new(&format!(
        r#"Holder = (tag I32)
Item = (tag I32)
Saved = (item Item)
gate {{{formals} :
    return
}}
relay {{{formals}, dst ~Saved, source Item  -> Item:
    gate({actuals})
    ~dst.item = source
    return source
}}
forward {{{formals}, dst ~Saved, source Item  -> Item:
    return relay({actuals}, ~dst, source)
}}
relay_shared {{p0 ~Holder, {tail} :
    gate({actuals})
    ~p0.tag = 17
    return
}}
forward_shared {{p0 ~Holder, {tail} :
    relay_shared(~p0, {tail_actuals})
    return
}}
"#
    ));
    guarded_generated_gate(&mut fixture, "gate", &[], false);
    let (mut checker, indices) = fixture.indexed();
    let field = CallField::Field(0);
    for (name, shared) in [
        ("relay_shared", true),
        ("forward_shared", true),
        ("relay", false),
        ("forward", false),
    ] {
        let function = named_function(&checker, name);
        let index = &indices[&function.id];
        let support = |port: PortId| index.port_supports[port.0 as usize];
        let gate = support(root_port(&index.ports, 1));
        let gate_equalities = index
            .observations
            .values()
            .flat_map(|entry| &entry.identities)
            .filter(|&&predicate| {
                matches!(predicate, Predicate::Equal(IdentityKind::Allocation, left, right)
                if support(left) == gate && support(right) == gate)
            });
        assert_eq!(gate_equalities.count(), WIDTH * (WIDTH - 1) / 2, "{name}");
        let holder = root_port(&index.ports, if shared { 0 } else { WIDTH });
        let edge = field_port(&index.ports, holder, field);
        assert_eq!(support(edge) == gate, shared, "{name}: store support");
        if shared {
            // The shared store must stay joint. Index it without replaying
            // the millions of consistent entry partitions.
            continue;
        }

        let facts = evaluate_guard_witness(&checker, function, index, 1..=12, Some(32));
        assert_eq!(facts.success.structural_reach(), Some(true), "{name}");
        assert_eq!(facts.error, Lane::Bottom, "{name}");
        assert_eq!(facts.may_retain, [0, WIDTH + 1], "{name}");
        let holds =
            |predicate| !matches!(predicate, Predicate::Role(_, role) if role != Role::Slot);
        let product = facts.success.for_presentation(holds).unwrap();
        let source = ValueSource::Allocation(entry(&facts, WIDTH + 1, &[]).unwrap());
        let destination = CellPort::Edge(ObjectRef::Entry(holder), field);
        assert_replacement_and_result(&product, &destination, &source, &source);
        assert!(
            facts.permissions.iter().any(|requirement| {
                requirement.target == PermissionTarget::Cell(edge)
                    && requirement.for_presentation(holds)
            }),
            "{name}: the forwarded store must require authority for dst.item"
        );
        if name == "relay" {
            publish_facts(&mut checker, function.id, facts);
        }
    }
}

#[test]
fn validation_visits_the_joint_role_and_sibling_identity_product() {
    use crate::compiler_frontend::public_call_summary::typed::guard::{
        IdentityKind, Predicate, Role,
    };

    let fixture = ResultFixture::new(
        r#"Cell = (n I32)
Pair = (left Cell, right Cell)
target {a ~Cell, b ~Cell, p ~Pair  -> I32:
    ~a = p.left
    ~b = a
    ~p.left.n = 7
    return p.right.n
}
"#,
    );
    let (checker, indices) = fixture.indexed();
    let target = named_function(&checker, "target");
    let index = &indices[&target.id];
    assert_eq!(index.validation_parameters(), [0, 1]);

    let [left, right]: [PortId; 2] = [0, 1].map(|selector| {
        let position = index
            .ports
            .iter()
            .position(|port| {
                matches!(port,
                    EntryPort::Value { parameter: 2, path }
                        if path.as_ref() == [CallField::Field(selector)]
                )
            })
            .expect("observed sibling allocation");
        PortId(position as u32)
    });
    let mut visited = std::collections::BTreeSet::new();
    index
        .visit_validation_entries(target, |entry| {
            let mut roles = [Role::Slot; 2];
            for &(_, parameter, role) in entry.aliases {
                roles[parameter] = role;
            }
            let equal = entry
                .identity
                .meaning(Predicate::Equal(IdentityKind::Allocation, left, right))
                .unwrap_or(false);
            visited.insert((roles, equal));
            Ok(())
        })
        .unwrap();

    let roles = [Role::Slot, Role::WholeAlias, Role::ProjectedAlias];
    let mut expected = std::collections::BTreeSet::new();
    for left in roles {
        for right in roles {
            for equal in [false, true] {
                if left != Role::Slot || right != Role::Slot || equal {
                    expected.insert(([left, right], equal));
                }
            }
        }
    }
    assert_eq!(visited, expected);
}

#[test]
fn staged_collection_relay_entry_work() {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };
    use std::fmt::Write as _;

    // Replay small holder cliques, but check only the role index and mandatory
    // validation at width eight: its allocation partitions are a separate cost.
    for (width, retarget, expected_presentations, expected_alternatives) in [
        (4, false, Some(17), 0),
        (6, false, Some(205), 0),
        (8, false, None, 0),
        (1, true, Some(5), 10),
    ] {
        let label = if retarget { "retarget" } else { "push" };
        let mut source =
            String::from("Holder = (tag I32)\ngate {left Holder, right Holder :\n    return\n}\n");
        if retarget {
            source.push_str("put {dest ~[I32], tag I32, value ~[I32] :\n    ~dest = value\n}\n");
        }
        source.push_str("next {  -> I32:\n    return 7\n}\n");
        source.push_str("relay {left Holder, right Holder");
        for i in 0..width {
            write!(source, ", items_{i} ~[I32]").unwrap();
        }
        source.push_str(":\n    gate(left, right)\n");
        if retarget {
            // Stage the destination across evaluation of the middle operand.
            // A distinct mutable slot supplies the retarget source.
            source.push_str("    kept ~= [7]\n    put(~items_0, next(), ~kept)\n");
        } else {
            for i in 0..width {
                writeln!(source, "    ~items_{i}.push(next())").unwrap();
            }
        }
        source.push_str("    return\n}\n");

        let mut fixture = ResultFixture::new(&source);
        guarded_generated_gate(&mut fixture, "gate", &[], true);
        let (mut checker, indices) = fixture.indexed();
        let relay = named_function(&checker, "relay");
        let index = &indices[&relay.id];
        assert!(
            index.linear().is_some(),
            "{label} width {width}: linear replay"
        );
        let block = &checker.module.blocks[checker.block_index_by_id[&relay.entry]];
        let reservations = block
            .statements
            .iter()
            .filter(|statement| {
                matches!(statement.kind, HirStatementKind::ReserveCallOperand { .. })
            })
            .count();
        assert_eq!(reservations, width, "{label}: whole reservations");

        let wrappers: Vec<_> = index
            .ports
            .iter()
            .filter_map(|port| match *port {
                EntryPort::Wrapper(parameter) => Some(parameter),
                _ => None,
            })
            .collect();
        let expected_roles: &[usize] = if retarget { &[2] } else { &[] };
        assert_eq!(wrappers, expected_roles, "{label}: staged wrapper demand");
        assert_eq!(
            index.validation_parameters(),
            expected_roles,
            "{label}: validation roles"
        );
        if retarget {
            let put = named_function(&checker, "put");
            for (function, expected) in [(relay, 2), (put, 8)] {
                let mut roles = 0;
                indices[&function.id]
                    .visit_validation_entries(function, |entry| {
                        roles += usize::from(!entry.aliases.is_empty());
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(roles, expected, "{label}: {:?}", function.id);
            }
        }

        // The relay is the only caller. Settle its leaf contracts without counting their replay.
        let module = checker.module;
        for leaf in module.functions.iter().filter(|leaf| leaf.id != relay.id) {
            let leaf_facts = indices[&leaf.id]
                .evaluate_canonical(&checker, leaf)
                .unwrap();
            publish_facts(&mut checker, leaf.id, leaf_facts);
        }
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
        if let Some(_expected) = expected_presentations {
            #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
            reset_frontend_counters();
            let relay_facts = index.evaluate_canonical(&checker, relay).unwrap();
            #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
            assert_eq!(
                frontend_counter_test_values(&[FrontendCounter::BorrowEntryGuardPresentations])[0],
                _expected,
                "{label} width {width}"
            );
            assert!(
                relay_facts.success.can_return(),
                "{label} width {width}: relay returns"
            );
            publish_facts(&mut checker, relay.id, relay_facts);
        }

        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        reset_frontend_counters();
        checker
            .run_validation(|id| indices.get(&id))
            .unwrap_or_else(|error| panic!("{label} width {width}: {error:?}"));
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        {
            let alternatives =
                frontend_counter_test_values(&[FrontendCounter::BorrowEntryRoleAlternativeRuns])[0];
            // The relay has one tested wrapper. `put` observes both roles in
            // the same retarget, so all eight non-baseline pairs are visited.
            assert_eq!(alternatives, expected_alternatives, "{label} width {width}");
        }
        #[cfg(not(all(feature = "benchmark_counters", feature = "timers")))]
        let _ = expected_alternatives;
    }
}

#[test]
fn mandatory_projection_work_follows_only_the_active_component() {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };
    use std::fmt::Write as _;

    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let mut work_per_component = None;
    for width in [4, 8, 16] {
        let mut source = String::new();
        for i in 0..width {
            writeln!(
                source,
                "Cell{i} = (n I32)\nLeaf{i} = (inner Cell{i}, mark I32)\nPair{i} = (left Leaf{i}, right Leaf{i})",
            )
            .unwrap();
        }
        source.push_str("probe {");
        for i in 0..width {
            if i != 0 {
                source.push_str(", ");
            }
            write!(source, "p{i} ~Pair{i}").unwrap();
        }
        source.push_str(":\n");
        for i in 0..width {
            writeln!(
                source,
                "    ~p{i}.left.mark = p{i}.right.mark\n    ~p{i}.left.inner.n = p{i}.right.inner.n",
            )
            .unwrap();
        }
        source.push_str("}\n");

        let fixture = ResultFixture::new(&source);
        let (checker, indices) = fixture.indexed();
        let probe = named_function(&checker, "probe");
        let mut presentations = 0;
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        reset_frontend_counters();
        indices[&probe.id]
            .visit_validation_entries(probe, |entry| {
                assert!(entry.equal_alternative);
                presentations += 1;
                Ok(())
            })
            .unwrap();
        // Per nominal pair: equal outer leaves imply equal inner cells; with
        // distinct outer leaves their inner cells can still be shared.
        assert_eq!(presentations, width * 2, "width {width}");
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        {
            let visits =
                frontend_counter_test_values(&[FrontendCounter::BorrowProjectionAdjacencyVisits])
                    [0];
            let baseline = work_per_component.get_or_insert(visits / width);
            assert!(
                *baseline > 0,
                "the equal leaf pair must project to its children"
            );
            assert_eq!(visits, width * *baseline, "width {width}");
        }
    }
}

#[test]
fn completed_staged_calls_do_not_compete_with_later_acquisitions() {
    use crate::compiler_frontend::hir::hir_side_table::CallOperandStageKind;

    let fixture = ResultFixture::new(
        "
Leaf = (x I32, y I32)
Pair = (left Leaf, right Leaf)
set_x {leaf ~Leaf, n I32 :
    ~leaf.x = n
}
set_y {leaf ~Leaf, n I32 :
    ~leaf.y = n
}
next {  -> I32:
    return 7
}
probe {p ~Pair :
    set_x(~p.left, next())
    set_y(~p.right, next())
}
",
    );
    let (checker, indices) = fixture.indexed();
    let probe = named_function(&checker, "probe");
    let schedule = checker.call_operand_schedule(probe.id).unwrap();
    assert_eq!(
        schedule
            .sites()
            .filter(|(_, site)| site.owner == probe.id)
            .flat_map(|(_, site)| site.stages())
            .filter(|stage| stage.kind == CallOperandStageKind::ProjectedPin)
            .count(),
        2,
    );
    indices[&probe.id]
        .visit_validation_entries(probe, |entry| {
            assert!(!entry.equal_alternative, "completed pins cannot compete");
            Ok(())
        })
        .unwrap();
}

#[test]
fn interleaved_two_arm_gates_bound_lane_and_permission_work() {
    use crate::compiler_frontend::public_call_summary::typed::{
        ScalarSource,
        guard::{Guard, IdentityKind, Predicate, Role},
    };

    let equal = |left: PortId, right: PortId| {
        Predicate::Equal(IdentityKind::Allocation, left.min(right), left.max(right))
    };
    for width in [2, 8] {
        // All first arms sort before all second arms in entry-port order.
        // Flattening the independent ORs into that order grows exponentially.
        let names: Vec<_> = ["b", "c", "a"]
            .into_iter()
            .flat_map(|name| (0..width).map(move |i| format!("{name}{i}")))
            .collect();
        let formals = names
            .iter()
            .map(|name| format!("{name} Holder"))
            .collect::<Vec<_>>()
            .join(", ");
        let actuals = names.join(", ");
        let calls = (0..width)
            .map(|i| format!("    gate(a{i}, b{i}, c{i})\n"))
            .collect::<String>();
        let mut fixture = ResultFixture::new(&format!(
            r#"Holder = (tag I32)
Saved = (tag I32)
gate {{a Holder, b Holder, c Holder :
    return
}}
gates {{{formals} :
{calls}    return
}}
relay {{{formals}, dst ~Saved, marker I32  -> I32:
    gates({actuals})
    ~dst.tag = 17
    return marker
}}
"#
        ));
        guarded_generated_gate(&mut fixture, "gate", &[], false);
        let summary = fixture
            .0
            .hir
            .generated_call_summaries
            .values_mut()
            .next()
            .unwrap();
        let FunctionReturnAliasSummary::Known(gate) = &mut summary.return_alias else {
            panic!("generated gate must have typed facts");
        };
        let arm = |other| {
            Lane::guarded(
                Guard::new([(equal(PortId(0), other), true)]).unwrap(),
                Product::default(),
            )
        };
        gate.success = arm(PortId(1)).union(&arm(PortId(2)));

        // Each triple has at most three tests, hence at most seven local
        // decision nodes even if the full truth table is retained.
        let gate_nodes = width..=7 * width;
        let retained: Vec<_> = (2 * width..3 * width).collect();
        let assert_reach_size = |stage, lane: &Lane, bound: RangeInclusive<usize>| {
            let nodes = lane.decision_count();
            assert!(
                bound.contains(&nodes),
                "width {width}, {stage}: {nodes} unique decision nodes, expected {bound:?}",
            );
        };
        let (mut checker, indices) = fixture.indexed();
        let gates = named_function(&checker, "gates");
        let facts = evaluate_guard_witness(
            &checker,
            gates,
            &indices[&gates.id],
            1..=5 * width,
            Some(24 * width),
        );
        assert_reach_size("nested gates", &facts.success, gate_nodes.clone());
        assert_eq!(facts.may_retain, retained);
        assert!(facts.permissions.is_empty());
        publish_facts(&mut checker, gates.id, facts);

        let relay = named_function(&checker, "relay");
        let facts = evaluate_guard_witness(
            &checker,
            relay,
            &indices[&relay.id],
            1..=5 * width + 6,
            Some(32 * width),
        );
        assert_reach_size("relay", &facts.success, width..=7 * width + 4);
        assert_eq!(facts.error, Lane::Bottom);
        assert_eq!(facts.may_retain, retained);
        let [permission] = facts.permissions.as_slice() else {
            panic!(
                "width {width}: expected one store permission, got {}",
                facts.permissions.len()
            );
        };
        let prefix = permission
            .prefix
            .as_ref()
            .expect("the store follows the gates");
        assert_reach_size("permission prefix", prefix, gate_nodes);
        let destination = root_port(&facts.ports, 3 * width);
        let field = CallField::Field(0);
        assert_eq!(
            permission.target,
            PermissionTarget::Cell(field_port(&facts.ports, destination, field)),
        );
        let cell = CellPort::Edge(ObjectRef::Entry(destination), field);
        let stored = ValueSource::Scalar(ScalarSource::Independent);
        let returned = ValueSource::Scalar(ScalarSource::EntryValue(root_port(
            &facts.ports,
            3 * width + 1,
        )));
        let tests: FxHashMap<_, _> = (0..width)
            .flat_map(|i| {
                let b = root_port(&facts.ports, i);
                let c = root_port(&facts.ports, width + i);
                let a = root_port(&facts.ports, 2 * width + i);
                [
                    (equal(a, b), (i, 0)),
                    (equal(a, c), (i, 1)),
                    (equal(b, c), (i, 2)),
                ]
            })
            .collect();
        let check = |arms: &[[bool; 3]], returns| {
            let holds = |test| match test {
                Predicate::Role(_, role) => role == Role::Slot,
                _ => {
                    let (gate, arm) = tests[&test];
                    arms[gate][arm]
                }
            };
            let product = facts.success.for_presentation(holds);
            assert_eq!(product.is_some(), returns, "width {width}, arms {arms:?}");
            let mut observations = 0;
            let required = permission.for_presentation(|predicate| {
                observations += 1;
                holds(predicate)
            });
            assert_eq!(required, returns, "width {width}, permission on {arms:?}");
            assert!(
                observations <= 3 * width + 4,
                "width {width}: {observations} permission observations for {arms:?}",
            );
            if let Some(product) = product {
                assert!(
                    observations >= width,
                    "permission must depend on every gate"
                );
                assert_replacement_and_result(&product, &cell, &stored, &returned);
            }
        };
        let mut arms: Vec<_> = (0..width)
            .map(|i| [i % 2 == 0, i % 2 == 1, false])
            .collect();
        for i in 0..width {
            let original = arms[i];
            for (selection, returns) in [
                ([false, false, false], false),
                ([false, false, true], false),
                ([true, false, false], true),
                ([false, true, false], true),
                ([true, true, true], true),
            ] {
                arms[i] = selection;
                check(&arms, returns);
            }
            arms[i] = original;
        }
    }
}

#[test]
fn independent_call_components_stop_executed_effects_at_bottom() {
    let mut fixture = ResultFixture::new(
        r#"Holder = (tag I32)
Saved = (tag I32)
stop {left Holder, right Holder :
    return
}
later {left Holder, right Holder :
    return
}
relay {a Holder, b Holder, c Holder, d Holder, dst ~Saved :
    stop(a, b)
    ~dst.tag = 17
    later(c, d)
    return
}
"#,
    );
    guarded_generated_gate(&mut fixture, "stop", &[], false);
    guarded_generated_gate(&mut fixture, "later", &[], true);
    let stopping = fixture
        .0
        .hir
        .generated_call_summaries
        .values_mut()
        .find_map(|summary| match &mut summary.return_alias {
            FunctionReturnAliasSummary::Known(facts)
                if facts.success.structural_reach() == Some(true) =>
            {
                Some(facts)
            }
            _ => None,
        })
        .expect("only the first gate was unguarded");
    stopping.success = Lane::Bottom;
    let (checker, indices) = fixture.indexed();
    let caller = named_function(&checker, "relay");
    let facts = indices[&caller.id]
        .evaluate_canonical(&checker, caller)
        .unwrap();
    assert_eq!(facts.success, Lane::Bottom);
    assert_eq!(facts.may_retain, [0]);
    assert!(facts.permissions.is_empty());
}

#[test]
fn independent_write_requires_a_live_linear_gate_to_be_projectable() {
    let mut fixture = ResultFixture::new(
        r#"Leaf = (tag I32)
Holder = (child Leaf)
Saved = (value I32)
gate {left [Holder], right [Holder] :
    return
}
control {x Leaf :
    left [Holder] = []
    right = [Holder(x)]
    gate(left, right)
    return
}
relay {x Leaf, out ~Saved :
    left [Holder] = []
    right = [Holder(x)]
    gate(left, right)
    ~out.value = 17
    return
}
"#,
    );
    guarded_generated_gate(
        &mut fixture,
        "gate",
        &[CallField::Elem, CallField::Field(0)],
        true,
    );
    let (checker, indices) = fixture.indexed();
    let control = named_function(&checker, "control");
    let without_write = indices[&control.id]
        .evaluate_canonical(&checker, control)
        .unwrap();
    assert!(
        without_write.success.can_return(),
        "unprojectable is not bottom"
    );

    let relay = named_function(&checker, "relay");
    let index = &indices[&relay.id];
    assert!(index.linear().is_some(), "the write must use linear replay");
    assert_unprojectable_call_prerequisite(index.evaluate_canonical(&checker, relay).unwrap_err());
}

#[test]
fn independent_exact_factors_can_rule_out_an_unprojectable_linear_permission() {
    use super::{LinearEvents, LinearTrace, ReplayReach, SparsePermissionPrerequisite};
    use crate::compiler_frontend::public_call_summary::typed::{
        PermissionRequirement, SupportId,
        guard::{Guard, Predicate, ProjectionCongruence},
    };
    use std::collections::BTreeSet;

    let fixture = ResultFixture::new(
        r#"relay {out ~I32 :
    ~out = 1
    ~out = 2
    ~out = 3
    return
}
"#,
    );
    let (checker, indices) = fixture.indexed();
    let relay = named_function(&checker, "relay");
    let orders = &indices[&relay.id].transfer.blocks[&relay.entry].statements;
    let ports = [EntryPort::Terminal(0)];
    let congruence = ProjectionCongruence::new(&ports);
    let predicate = Predicate::Writable(PortId(0));
    let guard = |truth| Guard::new([(predicate, truth)]).unwrap();
    let exact = Lane::guarded(guard(true), Product::default());
    let write = PermissionRequirement {
        target: PermissionTarget::Cell(PortId(0)),
        guard: guard(false),
        prefix: None,
    };
    let mut trace = LinearTrace::default();
    trace.0.insert(
        (orders[0], SupportId(0)),
        LinearEvents {
            after_call: Some(ReplayReach::Unknown),
            ..Default::default()
        },
    );
    trace.0.insert(
        (orders[1], SupportId(1)),
        LinearEvents {
            after_call: Some(ReplayReach::Condition(exact)),
            ..Default::default()
        },
    );
    trace.0.insert(
        (orders[2], SupportId(2)),
        LinearEvents {
            permissions: [(SparsePermissionPrerequisite::default(), [write].into())].into(),
            ..Default::default()
        },
    );
    let mut permissions = BTreeSet::new();
    trace
        .finish(
            &checker,
            &ports,
            &congruence,
            &mut BTreeSet::new(),
            &mut permissions,
        )
        .unwrap();
    assert!(permissions.is_empty());
}

#[test]
fn a_foreign_call_factor_can_refute_a_locally_unresolved_permission() {
    use super::{LinearEvents, LinearTrace, ReplayReach, SparsePermissionPrerequisite};
    use crate::compiler_frontend::public_call_summary::typed::{
        PermissionRequirement, SupportId,
        guard::{Guard, Predicate, ProjectionCongruence},
    };
    use std::collections::BTreeSet;

    let fixture = ResultFixture::new("relay {out ~I32 :\n    ~out = 1\n    return\n}");
    let (checker, indices) = fixture.indexed();
    let relay = named_function(&checker, "relay");
    let order = indices[&relay.id].transfer.blocks[&relay.entry].statements[0];
    let ports = [EntryPort::Terminal(0)];
    let congruence = ProjectionCongruence::new(&ports);
    let lane = |truth| {
        Lane::guarded(
            Guard::new([(Predicate::Writable(PortId(0)), truth)]).unwrap(),
            Product::default(),
        )
    };

    for foreign_truth in [false, true] {
        let source = lane(true);
        let write = PermissionRequirement {
            target: PermissionTarget::Cell(PortId(0)),
            guard: Guard::new([]).unwrap(),
            prefix: None,
        };
        let event = SparsePermissionPrerequisite {
            local: ReplayReach::unresolved(lane(false)),
            foreign: Some(source.clone()),
        };
        let mut trace = LinearTrace::default();
        trace.0.insert(
            (order, SupportId(0)),
            LinearEvents {
                permissions: [(event, [write].into())].into(),
                ..Default::default()
            },
        );
        trace.0.insert(
            (order, SupportId(1)),
            LinearEvents {
                returning_conditions: [(source, ReplayReach::from_lane(lane(foreign_truth)))]
                    .into(),
                ..Default::default()
            },
        );
        let mut permissions = BTreeSet::new();
        let result = trace.finish(
            &checker,
            &ports,
            &congruence,
            &mut BTreeSet::new(),
            &mut permissions,
        );
        if foreign_truth {
            result.unwrap();
        } else {
            assert_unprojectable_call_prerequisite(result.unwrap_err());
        }
        assert!(permissions.is_empty());
    }
}

#[test]
fn forward_preserves_equality_guard_for_store_before_bottom() {
    use crate::compiler_frontend::public_call_summary::typed::guard::{
        IdentityKind, Predicate, Role,
    };

    let mut fixture = ResultFixture::new(
        r#"Holder = (tag I32)
Saved = (tag I32)
Other = (tag I32)
gate {left Holder, right Holder :
    return
}
stop {left Other, right Other :
    return
}
relay {a Holder, b Holder, dst ~Saved, c Other, d Other :
    gate(a, b)
    ~dst.tag = 17
    stop(c, d)
    return
}
forward {a Holder, b Holder, dst ~Saved, c Other, d Other :
    relay(a, b, ~dst, c, d)
    return
}
"#,
    );
    guarded_generated_gate(&mut fixture, "gate", &[], true);
    guarded_generated_gate(&mut fixture, "stop", &[], false);
    let stopping = fixture
        .0
        .hir
        .generated_call_summaries
        .values_mut()
        .find_map(|summary| match &mut summary.return_alias {
            FunctionReturnAliasSummary::Known(facts)
                if facts.success.structural_reach() == Some(true) =>
            {
                Some(facts)
            }
            _ => None,
        })
        .expect("only stop was unguarded");
    stopping.success = Lane::Bottom;

    let (mut checker, indices) = fixture.indexed();
    for name in ["relay", "forward"] {
        let function = named_function(&checker, name);
        let facts = indices[&function.id]
            .evaluate_canonical(&checker, function)
            .unwrap();
        assert_eq!(facts.success, Lane::Bottom, "{name}");
        assert_eq!(facts.error, Lane::Bottom, "{name}");

        let [left, right] = [root_port(&facts.ports, 0), root_port(&facts.ports, 1)];
        let equal = Predicate::Equal(IdentityKind::Allocation, left.min(right), left.max(right));
        let destination = root_port(&facts.ports, 2);
        let target =
            PermissionTarget::Cell(field_port(&facts.ports, destination, CallField::Field(0)));
        for same_allocation in [true, false] {
            let holds = |predicate| match predicate {
                Predicate::Role(_, role) => role == Role::Slot,
                _ => predicate == equal && same_allocation,
            };
            assert_eq!(
                facts.permissions.iter().any(|requirement| {
                    requirement.target == target && requirement.for_presentation(holds)
                }),
                same_allocation,
                "{name}: dst.tag permission with same_allocation={same_allocation}"
            );
        }
        if name == "relay" {
            publish_facts(&mut checker, function.id, facts);
        }
    }
}

#[test]
fn nonlocal_gate_preserves_a_named_child_guard_below_collection_members() {
    use crate::compiler_frontend::public_call_summary::typed::guard::{IdentityKind, Predicate};
    let mut fixture = ResultFixture::new(
        r#"Leaf = (tag I32)
Holder = (child Leaf)
Saved = (value I32)
gate {a [Holder], b [Holder] :
    return
}
relay {a [Holder], b [Holder], out ~Saved  -> I32:
    gate(a, b)
    ~out.value = 17
    return out.value
}
same {x Leaf  -> I32:
    left = [Holder(x)]
    right = [Holder(x)]
    out ~= Saved(0)
    return relay(left, right, ~out)
}
disjoint {  -> I32:
    left = [Holder(Leaf(1))]
    right = [Holder(Leaf(2))]
    out ~= Saved(0)
    return relay(left, right, ~out)
}
incomplete {x Leaf  -> I32:
    left [Holder] = []
    right = [Holder(x)]
    out ~= Saved(0)
    return relay(left, right, ~out)
}
"#,
    );
    let path = [CallField::Elem, CallField::Field(0)];
    guarded_generated_gate(&mut fixture, "gate", &path, true);
    let report = compare_snapshot_reports(&fixture);
    let checker = fixture.checker();
    let facts_for = |name| {
        report.analysis.public_call_summaries[&named_function(&checker, name).id]
            .return_alias
            .facts()
            .unwrap()
    };
    {
        let relay = facts_for("relay");
        let ObjectRef::Entry(left) = entry(relay, 0, &path).unwrap() else {
            unreachable!()
        };
        let ObjectRef::Entry(right) = entry(relay, 1, &path).unwrap() else {
            unreachable!()
        };
        let predicate = Predicate::Equal(IdentityKind::Allocation, left, right);
        let product = relay
            .success
            .for_presentation(|test| test == predicate)
            .unwrap_or_else(|| panic!("equal named children must return: {relay:?}"));
        let destination = CellPort::Edge(entry(relay, 2, &[]).unwrap(), CallField::Field(0));
        assert!(
            product
                .components()
                .iter()
                .flat_map(|component| &component.alternatives)
                .any(|post| post.cells.iter().any(|(cell, edit)| {
                    *cell == destination && matches!(edit, CellPost::Replace(_))
                }))
        );
        assert!(
            relay.success.for_presentation(|_| false).is_none(),
            "{relay:?}"
        );
        assert!(facts_for("same").success.can_return());
        assert!(!facts_for("disjoint").success.can_return());
        assert!(facts_for("incomplete").success.can_return());
    }
}

/// A caller of a gate that returns only when both arguments hold the same child.
///
/// The two collections hold different children, so `left, left` returns and `left, other` stops
/// the checker at the call. Both forms lower to the same IDs.
fn guarded_caller(arguments: &str) -> (ResultFixture, BlockId, usize) {
    let mut fixture = ResultFixture::new(&format!(
        r#"Leaf = (tag I32)
Holder = (child Leaf)
gate {{a [Holder], b [Holder] :
    return
}}
probe {{first String, second String  -> String, String:
    left = [Holder(Leaf(1))]
    other = [Holder(Leaf(2))]
    gate({arguments})
    after = 1
    return first, second
}}
"#
    ));
    let path = [CallField::Elem, CallField::Field(0)];
    guarded_generated_gate(&mut fixture, "gate", &path, true);
    let entry = named_function(&fixture.checker(), "probe").entry;
    let call = fixture.0.hir.blocks[entry.0 as usize]
        .statements
        .iter()
        .position(|statement| {
            matches!(
                statement.kind,
                HirStatementKind::Call {
                    target: CallTarget::Generated(_),
                    ..
                }
            )
        })
        .expect("probe calls the gate from its entry block");
    (fixture, entry, call)
}

// WHAT: one caller is checked twice into one report, and only the first visit passes its call.
// WHY: the last visit decides every fact. Earlier roots at the call must be replaced, and facts
//      past it describe code the last visit did not check.
#[test]
fn a_visit_that_stops_at_a_call_replaces_the_facts_of_the_visit_before_it() {
    use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;

    let (returning, entry, call) = guarded_caller("left, left");
    let (stopping, stopping_entry, stopping_call) = guarded_caller("left, other");
    assert_eq!((entry, call), (stopping_entry, stopping_call));
    let visit = |fixture: &ResultFixture, report: &mut BorrowCheckReport| {
        let mut checker = fixture.checker();
        checker.build_public_call_summaries().unwrap();
        let probe = named_function(&checker, "probe").id;
        let index = fixture
            .0
            .hir
            .functions
            .iter()
            .position(|function| function.id == probe)
            .unwrap();
        checker
            .analyze_function(index, report)
            .expect("both calls are legal");
    };
    let statements = &stopping.0.hir.blocks[entry.0 as usize].statements;
    let (site, after) = (statements[call].id, statements[call + 1].id);

    let mut report = BorrowCheckReport::default();
    visit(&returning, &mut report);
    let passed = report.analysis.statement_fact(site).cloned();
    assert!(!passed.as_ref().unwrap().ruled_out.success);
    assert!(report.analysis.statement_fact(after).is_some());
    assert!(report.analysis.terminator_fact(entry).is_some());

    let mut expected = BorrowCheckReport::default();
    visit(&stopping, &mut expected);
    assert!(
        expected
            .analysis
            .statement_fact(site)
            .unwrap()
            .ruled_out
            .success
    );
    assert_ne!(expected.analysis.statement_fact(site), passed.as_ref());
    assert!(expected.analysis.statement_fact(after).is_none());
    assert!(expected.analysis.terminator_fact(entry).is_none());

    visit(&stopping, &mut report);
    assert_eq!(
        report.analysis.statement_facts,
        expected.analysis.statement_facts
    );
    assert_eq!(
        report.analysis.terminator_facts,
        expected.analysis.terminator_facts
    );
}

// WHAT: JavaScript still emits a text return that the checker never reached.
// WHY: the backend requires slot facts from a checked return, so it must tell the two apart.
#[test]
fn javascript_emits_a_return_after_a_call_that_stops_the_checker() {
    use crate::backends::js::{JsLoweringConfig, lower_hir_to_js};
    use crate::compiler_frontend::analysis::numeric_proofs::NumericProofs;
    use std::sync::Arc;

    let (fixture, entry, _) = guarded_caller("left, other");
    let report = fixture.checker().run_cold().unwrap();
    assert!(report.analysis.terminator_fact(entry).is_none());

    let fixture = &fixture.0;
    let mut config = JsLoweringConfig::direct_js(false).with_borrow_facts(&report.analysis);
    config.generated_function_names = Arc::new(
        fixture
            .hir
            .generated_call_summaries
            .keys()
            .map(|identity| (identity.clone(), "gate".to_owned()))
            .collect(),
    );
    let module = lower_hir_to_js(
        &fixture.hir,
        &NumericProofs::default(),
        &fixture.strings,
        config,
        &fixture.hir.type_environment,
        &fixture.paths.snapshot_table(),
    )
    .expect("an unchecked return needs no slot facts");
    assert!(module.source.contains("return ["), "{}", module.source);
}

#[test]
fn sparse_forward_transfer_executes_admitted_entry_roles_without_validation() {
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        Coverage,
        allocation_layer::bindings::{BindingSpec, BindingTarget},
        allocation_layer::identity::{CellId, FieldKey, WrapperId},
        allocation_layer::places::AddressSet,
        roots::RootSet,
    };
    use crate::compiler_frontend::public_call_summary::typed::guard::Role;

    let fixture = ResultFixture::new(
        r#"
probe {dest ~I32, source I32, unrelated I32 :
    ~dest = source
    ignored = unrelated
}
"#,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "probe");
    let index = &indexes[&function.id];
    let support = index.operations[&(function.entry.0, 0)][0];
    let projected_support = index.project_support(support, [], []);
    let block_view = projected_support.block_view(function.entry);
    assert_eq!(block_view.statement_positions, [0]);
    let view = block_view.operations;
    assert!(view.index_of(function.params[2]).is_none());
    let dest = view
        .index_of(function.params[0])
        .expect("destination index");
    let source = view.index_of(function.params[1]).expect("source index");
    let source_wrapper = WrapperId::current(source);
    for role in [Role::Slot, Role::WholeAlias, Role::ProjectedAlias] {
        let mut entry = projected_support.seed_entry([(function.params[1], BindingSpec::Slot)]);
        let projected = entry.local_alloc_ids(source).0[0];
        let key = FieldKey::Field(0);
        let binding = match role {
            Role::Slot => BindingSpec::Slot,
            Role::WholeAlias => BindingSpec::Link {
                source: source_wrapper,
                writable: true,
            },
            Role::ProjectedAlias => BindingSpec::Projected {
                addresses: AddressSet::from_cells(
                    [CellId::Projected(projected, key)],
                    Coverage::Complete,
                )
                .with_singleton_proof(),
                origin: source_wrapper,
                owner: None,
                writable: true,
                isolated: true,
                route_roots: RootSet::empty(view.local_count()),
            },
        };
        entry.initialize_entry_binding(dest, binding);
        let exits = checker
            .drive_sparse_support(function, entry, &projected_support)
            .expect("the transfer must not use the borrow verdict");
        let after = exits[&function.entry].boundary_binding(WrapperId::current(dest));
        let expected = match role {
            Role::Slot | Role::WholeAlias => BindingTarget::Link(source_wrapper),
            Role::ProjectedAlias => BindingTarget::Projected(projected, key),
        };
        assert_eq!(
            after
                .alternatives
                .iter()
                .map(|alt| alt.target)
                .collect::<Vec<_>>(),
            [expected]
        );
    }
}

#[test]
fn sparse_forward_skips_unrelated_diamonds() {
    use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::BindingSpec;
    use std::collections::BTreeSet;

    const DIAMONDS: usize = 16;
    let mut source = String::new();
    for i in 0..DIAMONDS {
        source.push_str(&format!("Holder{i} = (items [I32])\n"));
    }
    let params = (0..DIAMONDS)
        .flat_map(|i| [format!("target_{i} ~Holder{i}"), format!("take_{i} Bool")])
        .collect::<Vec<_>>()
        .join(", ");
    source.push_str(&format!("\nchoose {{{params} :\n"));
    for i in 0..DIAMONDS {
        source.push_str(&format!(
            "    if take_{i} {{\n        ~target_{i}.items = [2, 3]\n    }}\n"
        ));
    }
    source.push_str("}\n");
    let fixture = ResultFixture::new(&source);
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "choose");
    let index = &indexes[&function.id];
    let supports: BTreeSet<_> = index.operations.values().flatten().copied().collect();
    assert_eq!(supports.len(), DIAMONDS);
    for support in supports {
        let projected = index.project_support(support, [], []);
        let entry = projected.seed_entry(function.params.iter().copied().filter_map(|param| {
            projected
                .local_indices
                .contains_key(&param)
                .then_some((param, BindingSpec::Slot))
        }));
        let exits = checker
            .drive_sparse_support(function, entry, &projected)
            .expect("transfer of one independent support");
        assert!(
            exits
                .values()
                .all(|state| state.shares_test_recurring_index(&index.transfer.recurring))
        );
        assert!(
            exits.len() <= 4,
            "visited {} blocks for one diamond",
            exits.len()
        );
    }
}

#[test]
fn sparse_compaction_preserves_the_join_before_visibility_narrowing() {
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        ValueKind, allocation_layer::bindings::BindingSpec, roots::RootSet,
    };

    let fixture = ResultFixture::new(
        r#"
Holder = (items [I32])
choose {target ~Holder, take Bool, step Bool, hidden I32, entry_only I32, incoming [I32] :
    if take {
        ~target.items = incoming
    }
    if step {
        ignored = 0
    }
}
"#,
    );
    let (checker, indexes) = fixture.indexed();
    let function = named_function(&checker, "choose");
    let index = &indexes[&function.id];
    let coordinates = &index.transfer;
    let (&(write_block, write_position), supports) = index.operations.iter()
        .find(|&(&(block, statement), supports)| {
            !supports.is_empty() && checker.module.blocks[checker.block_index_by_id[&BlockId(block)]]
                .statements.get(statement).is_some_and(|statement| matches!(
                    &statement.kind,
                    HirStatementKind::Write {
                        target: crate::compiler_frontend::hir::statements::HirWriteTarget::AssignPlace(place), ..
                    } if !place.projections.is_empty()
                ))
        }).expect("selected inner-arm write");
    let write_block = BlockId(write_block);
    let support = supports[0];
    let (&merge, _) = coordinates
        .predecessors
        .iter()
        .filter(|&(block, predecessors)| {
            predecessors.len() > 1 && !coordinates.successors[block].is_empty()
        })
        .max_by_key(|&(block, _)| coordinates.ranks[block])
        .expect("merge before a continuation");
    let target = coordinates.successors[&merge][0];
    let without = |local| {
        let mut roots = RootSet::full(coordinates.local_ids.len());
        roots.remove(coordinates.local_indices[&local]);
        roots
    };
    let mut projected = index.project_support(
        support,
        function.params.iter().copied(),
        [
            (function.entry, without(function.params[4])),
            (target, without(function.params[3])),
        ],
    );
    assert!(
        projected
            .block_view(write_block)
            .statement_positions
            .contains(&write_position),
        "the support must execute the projected write"
    );
    assert_eq!(
        projected.continuation(merge),
        merge,
        "the merge must precede narrowing"
    );
    let entry = projected.seed_entry(
        function
            .params
            .iter()
            .copied()
            .map(|local| (local, BindingSpec::Slot)),
    );
    let holder = entry
        .local_alloc_ids(projected.local_indices[&function.params[0]])
        .0[0];
    // Loading an existing collection records an edge even when the layer starts empty.
    let incoming = entry
        .local_alloc_ids(projected.local_indices[&function.params[5]])
        .0[0];
    let compressed = checker
        .drive_sparse_support(function, entry.clone(), &projected)
        .expect("compressed transfer");
    projected.compress = false;
    let uncompressed = checker
        .drive_sparse_support(function, entry, &projected)
        .expect("uncompressed transfer");
    for (&block, state) in &compressed {
        assert_eq!(state, &uncompressed[&block], "different facts at {block:?}");
    }
    let hidden = projected.local_indices[&function.params[3]];
    let entry_only = projected.local_indices[&function.params[4]];
    assert!(
        compressed[&function.entry]
            .binding_mode(entry_only)
            .is_definitely_uninit()
    );
    assert!(
        compressed[&target]
            .binding_mode(hidden)
            .is_definitely_uninit()
    );
    // `Holder` has one field, so any retained edge from the holder is `items`. Field keys are
    // interned field identities, not positions.
    let holds_incoming = |block| {
        compressed[&block]
            .retained_edge_groups(holder)
            .flatten()
            .any(|edge| {
                matches!(edge.value_alternative().kind,
                    ValueKind::Allocation(value) if value.id == incoming)
            })
    };
    assert!(holds_incoming(write_block));
    assert!(holds_incoming(target));
}

#[test]
fn a_definite_mutation_through_an_absent_receiver_does_not_publish_later_stores() {
    // `pick` never yields a value, so everything after `?` is impossible. A push is a weak
    // element update and a clear an erase, but both still need their receiver: skipping either
    // would publish the `rows` store from a path that cannot run.
    for (holder, mutation) in [
        ("[[I32]]", "~holder.push(child)"),
        ("[String -> [I32]]", "~holder.clear()"),
    ] {
        with_results(
            &format!(
                r#"
pick {{flag Bool  -> {holder}?:
    return none
}}

stash {{rows ~[[I32]], child [I32], flag Bool  -> {holder}?:
    holder ~= pick(flag)?
    {mutation}
    ~rows.push(child)
    return none
}}
"#
            ),
            |function, checker| {
                let lane = &facts(checker, function("stash")).success;
                assert!(
                    lane.can_return(),
                    "{mutation}: the propagated `none` exit still succeeds"
                );
                for_each_post(lane, |post| {
                    let caller_owned = |object: &ObjectRef| {
                        matches!(
                            object,
                            ObjectRef::Entry(_)
                                | ObjectRef::Exact(ExportPort::Binding(_) | ExportPort::Cell(_))
                        )
                    };
                    let caller_cell = |cell: &CellPort| match cell {
                        CellPort::Terminal(_) => true,
                        CellPort::Slot(object) | CellPort::Edge(object, _) => caller_owned(object),
                    };
                    assert!(
                        !post.bindings.iter().any(|(object, _)| caller_owned(object))
                            && !post.cells.iter().any(|(cell, _)| caller_cell(cell))
                            && !post
                                .families
                                .iter()
                                .any(|(port, _)| caller_owned(&port.receiver)),
                        "{mutation}: the propagated exit must not change caller storage: {post:?}"
                    );
                    assert!(post.results.iter().any(|(slot, value)| {
                        *slot == 0 && post.cells.iter().any(|(cell, edit)| {
                            matches!((&value.source, cell),
                                (ValueSource::Allocation(result),
                                 CellPort::Edge(holder, CallField::Payload { variant: 1, field: 0 }))
                                    if result == holder)
                                && matches!(edit, CellPost::Replace(values) if matches!(values.as_slice(), [None]))
                        })
                    }), "{mutation}: the propagated result must be known absent: {post:?}");
                });
            },
        );
    }
}

#[test]
fn a_bottom_alias_alternative_does_not_discard_the_slot_alternative() {
    // `found` never exists, so `writer`'s alias alternative is impossible. The slot alternative
    // still aliases `box.items` and stores `incoming` there.
    with_results(
        r#"
Box = (items [I32])

nothing {  -> Box?:
    return none
}

stash {flag Bool, box ~Box, incoming [I32]  -> [I32]:
    writer ~= [0]
    if flag {
        maybe = nothing()
        if maybe is |found| {
            ~writer = found.items
        }
    }
    ~writer = box.items
    ~writer = incoming
    size = writer.length()
    return box.items
}
"#,
        |function, checker| {
            assert!(has_result_entry(
                facts(checker, function("stash")),
                0,
                &[],
                2,
                &[]
            ));
        },
    );
}

#[test]
fn a_resolved_bottom_alias_alternative_keeps_the_published_slot_store() {
    // While `pick` is pending, only the slot arm reaches the join and publishes the store. When
    // `pick` resolves to `none`, the bottom alias arm reaches it too and must not retract it.
    let pick = "pick {  -> Holder?:\n    return none\n}\n";
    for order in [[pick, PENDING_ALIAS_STASH], [PENDING_ALIAS_STASH, pick]] {
        let source = format!("Holder = (items [I32])\n\n{}", order.join("\n"));
        with_results(&source, |function, checker| {
            let facts = facts(checker, function("stash"));
            assert!(has_entry_cell_write(
                facts,
                (2, &[CallField::Field(0)]),
                Some((3, &[]))
            ));
        });
    }
}

#[test]
fn pending_call_emits_no_continuation_until_contract_arrives() {
    let fixture = ResultFixture::new(
        r#"
immediate_forward {value I32  -> I32:
    seen = immediate(value)
    return seen
}

invoke_forward {ok Bool, value I32  -> I32, Error!:
    return fallible(ok, value)!
}

never_forward {dest ~I32, value ~I32  -> !:
    stop(~dest, ~value)
}

immediate {value I32  -> I32:
    return value
}

fallible {ok Bool, value I32  -> I32, Error!:
    if ok {
        return value
    }
    return! Error("failure")
}

stop {dest ~I32, value ~I32  -> !:
    ~dest = value
    loop true {
        io.line([:[dest]])
    }
}
"#,
    );
    let mut checker = fixture.checker();
    checker.public_call_summaries =
        BorrowChecker::seed_public_call_summaries(checker.module, &checker.diagnostics).unwrap();
    for (forward, leaf, returns, fails, retained_value) in [
        ("immediate_forward", "immediate", true, false, 0),
        ("invoke_forward", "fallible", true, true, 1),
        ("never_forward", "stop", false, false, 1),
    ] {
        let forward = named_function(&checker, forward);
        let leaf = named_function(&checker, leaf);
        let indices = SparseFunction::build_sparse(&checker).unwrap();
        let classify = |checker: &BorrowChecker<'_>, function: &HirFunction| {
            Box::new(
                indices[&function.id]
                    .evaluate_canonical(checker, function)
                    .unwrap(),
            )
        };
        let before = classify(&checker, forward);
        assert_eq!(before.success, Lane::Bottom);
        assert_eq!(before.error, Lane::Bottom);
        assert!(before.may_retain.is_empty());
        let leaf_id = leaf.id;
        let leaf = classify(&checker, leaf);
        checker
            .public_call_summaries
            .get_mut(&leaf_id)
            .unwrap()
            .return_alias = FunctionReturnAliasSummary::Known(leaf);
        let after = classify(&checker, forward);
        assert_eq!(after.success.can_return(), returns);
        assert_eq!(after.error.can_return(), fails);
        assert_eq!(after.success.result_extent(), usize::from(returns));
        assert_eq!(after.error.result_extent(), usize::from(fails));
        if returns {
            use crate::compiler_frontend::public_call_summary::typed::ScalarSource;
            // Returning a scalar retains its source on the selected lane, not on execution.
            assert!(after.may_retain.is_empty());
            let mut retained = false;
            for_each_post(&after.success, |post| {
                retained |= post.results.iter().any(|(slot, value)| {
                    let ValueSource::Scalar(ScalarSource::EntryValue(port)) = value.source else {
                        return false;
                    };
                    *slot == 0 && matches!(&after.ports[port.0 as usize],
                        EntryPort::Value { parameter, path } if *parameter == retained_value && path.is_empty())
                });
            });
            assert!(retained);
        } else {
            assert_eq!(after.may_retain, [retained_value]);
        }
    }
}

#[test]
fn terminating_call_uses_executed_retention_without_a_lane() {
    use crate::compiler_frontend::public_call_summary::typed::guard::{Predicate, Role};

    let leaf = r#"
link_forever {dest ~I32, value ~I32  -> !:
    ~dest = value
    loop true {
        io.line([:[dest]])
    }
}
"#;
    let forward = r#"
forward_forever {dest ~I32, value ~I32  -> !:
    link_forever(~dest, ~value)
}
"#;
    let outer = r#"
outer {  -> !:
    dest ~= 1
    value ~= 2
    forward_forever(~dest, ~value)
}
"#;
    let no_write = leaf.replace("~dest = value", "io.line([:[value]])");
    let return_only = r#"
return_operand {value ~I32  -> I32:
    return value
}
"#;
    for (source, retaining, writes) in [
        ([outer, forward, leaf].concat(), true, true),
        ([leaf, forward, outer].concat(), true, true),
        (
            [outer, forward, &leaf.replace("~dest = value", "~dest = 0")].concat(),
            false,
            true,
        ),
        (
            [
                outer,
                forward,
                &leaf.replace("~dest = value", "~dest = dest"),
            ]
            .concat(),
            false,
            false,
        ),
        ([outer, forward, &no_write].concat(), false, false),
        (
            [
                outer,
                forward,
                return_only,
                &leaf.replace("~dest = value", "unused = return_operand(~value)"),
            ]
            .concat(),
            false,
            false,
        ),
    ] {
        let fixture = ResultFixture::new(&source);
        fixture.with_results(|function, checker| {
            for callee in ["link_forever", "forward_forever", "outer"] {
                let facts = facts(checker, function(callee));
                assert_eq!(facts.success, Lane::Bottom);
                assert_eq!(facts.error, Lane::Bottom);
                if callee != "outer" {
                    assert_eq!(
                        facts.may_retain,
                        if retaining { &[1][..] } else { &[][..] },
                        "{callee}"
                    );
                }
            }
            let outer = named_function(checker, "outer");
            let blocks = checker.collect_reachable_blocks(outer).unwrap();
            let (call_block, args) = blocks
                .iter()
                .find_map(|&id| {
                    let block = checker.block_by_id_or_error(id, outer.id).unwrap();
                    match &block.terminator {
                        HirTerminator::NeverCall {
                            target: CallTarget::Local(target),
                            args,
                            ..
                        } if *target == function("forward_forever") => Some((id, *args)),
                        _ => None,
                    }
                })
                .expect("the outer call is terminal, with no receiving locals");
            let report = fixture
                .checker()
                .run_cold()
                .expect("independent arguments are legal on a terminating call");
            let reference = crate::compiler_frontend::public_call_summary::typed::lane::with_reference_snapshot_fold(
                || fixture.checker().run_cold().unwrap(),
            );
            for name in ["link_forever", "forward_forever", "outer"] {
                let id = function(name);
                assert_snapshot_facts(
                    report.analysis.public_call_summaries[&id].return_alias.facts().unwrap(),
                    reference.analysis.public_call_summaries[&id].return_alias.facts().unwrap(),
                );
            }
            let (actual, expected) = (&report.analysis, &reference.analysis);
            assert_eq!(actual.statement_facts.len(), expected.statement_facts.len());
            for (site, fact) in &actual.statement_facts {
                assert_eq!(fact.values, expected.statement_facts[site].values);
            }
            assert_eq!(
                actual.terminator_facts.len(),
                expected.terminator_facts.len()
            );
            for (block, fact) in &actual.terminator_facts {
                assert_eq!(fact.values, expected.terminator_facts[block].values);
            }
            let value = checker.module.expressions.values(args)[1];
            assert_eq!(
                actual
                    .terminator_fact(call_block)
                    .and_then(|fact| fact.values.get(value))
                    .unwrap()
                    .optional_transfer,
                if retaining {
                    OptionalTransferStatus::Borrow
                } else {
                    OptionalTransferStatus::Transfer
                },
            );
            if writes {
                assert_eq!(
                    report.analysis.public_call_summaries[&function("forward_forever")].parameters
                        [0]
                    .mutation,
                    crate::compiler_frontend::public_call_summary::PublicCallMutationEffect::Writes,
                );
            }
        });
    }

    // The first assignment can link the slot, but the terminal dispatch
    // writes through that link. Its field permission must name the new
    // holder, not the formal's original field.
    with_results(
        r#"
Holder = (field I32)
write_forever {dest ~Holder, value I32  -> !:
    ~dest.field = value
    loop true {
        io.line([:[dest.field]])
    }
}
retarget {stale ~Holder, executed ~Holder, value I32  -> !:
    ~stale = executed
    write_forever(~stale, value)
}
"#,
        |function, checker| {
            let retarget = facts(checker, function("retarget"));
            assert_eq!(retarget.success, Lane::Bottom);
            assert_eq!(retarget.error, Lane::Bottom);
            assert!(
                retarget.may_retain.contains(&2),
                "terminal operand was retained"
            );
            let cell = |parameter| {
                PermissionTarget::Cell(field_port(
                    &retarget.ports,
                    root_port(&retarget.ports, parameter),
                    CallField::Field(0),
                ))
            };
            let requires = |target| {
                retarget.permissions.iter().any(|requirement| {
                    requirement.target == target
                        && requirement.for_presentation(|predicate| {
                            matches!(predicate, Predicate::Role(_, Role::Slot))
                        })
                })
            };
            assert!(
                !requires(cell(0)),
                "the stale holder did not receive the call write"
            );
            assert!(requires(cell(1)), "the call wrote the post-retarget actual");
        },
    );

    // A staged nested value must not hide retained input from a terminating call.
    for (ty, initial, saved, inner, token, retaining) in [
        ("[I32]", "[1]", ".length()", "incoming", "0", true),
        ("[I32]", "[1]", ".length()", "incoming", "token()", true),
        (
            "[I32]",
            "[1]",
            ".length()",
            "copy incoming",
            "token()",
            false,
        ),
        ("I32", "1", "", "incoming", "0", true),
        ("I32", "1", "", "incoming", "token()", true),
        ("I32", "1", "", "copy incoming", "token()", false),
    ] {
        let source = format!(
            r#"
Inner = (items {ty})
Outer = (inner Inner, token I32)
Saved = (payload Outer)
token {{  -> I32:
    return 0
}}
save_forever {{saved ~Saved, incoming ~{ty}  -> !:
    ~saved.payload = Outer(Inner({inner}), {token})
    loop true {{
        io.line([:[saved.payload.inner.items{saved}]])
    }}
}}
outer {{  -> !:
    saved ~= Saved(Outer(Inner({initial}), 0))
    incoming ~= {initial}
    save_forever(~saved, ~incoming)
}}
"#
        );
        let fixture = ResultFixture::new(&source);
        fixture.with_results(|function, checker| {
            let callee = function("save_forever");
            let summary = facts(checker, callee);
            assert_eq!(summary.success, Lane::Bottom);
            assert_eq!(summary.error, Lane::Bottom);
            assert_eq!(
                summary.may_retain,
                if retaining { &[1][..] } else { &[][..] },
                "{ty}, {inner}, {token}",
            );
            let outer = named_function(checker, "outer");
            let (call_block, argument) = checker
                .collect_reachable_blocks(outer)
                .unwrap()
                .into_iter()
                .find_map(|id| {
                    let block = checker.block_by_id_or_error(id, outer.id).unwrap();
                    match block.terminator {
                        HirTerminator::NeverCall {
                            target: CallTarget::Local(target),
                            args,
                            ..
                        } if target == callee => {
                            Some((id, checker.module.expressions.values(args)[1]))
                        }
                        _ => None,
                    }
                })
                .expect("the caller dispatches without returning");
            let report = fixture.checker().run_cold().unwrap();
            assert_eq!(
                report
                    .analysis
                    .terminator_fact(call_block)
                    .and_then(|fact| fact.values.get(argument))
                    .unwrap()
                    .optional_transfer,
                if retaining {
                    OptionalTransferStatus::Borrow
                } else {
                    OptionalTransferStatus::Transfer
                },
                "{ty}, {inner}, {token}",
            );
        });
    }
}

#[test]
fn nonlinear_invoke_conditions_permissions_before_later_bottom() {
    use crate::compiler_frontend::hir::terminators::HirFallibleOperation;
    use crate::compiler_frontend::public_call_summary::typed::guard::{Guard, Predicate, Role};
    use crate::compiler_frontend::semantic_identity::{
        GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModulePrivateExecutableCategory,
        ModulePrivateExecutableIdentity, ModuleRootRole, StableModuleOriginIdentity,
        StablePackageIdentity,
    };

    let mut fixture = ResultFixture::new(
        r#"
Item = (value I32)
Good = (value I32)
Bad = (value I32)
gate {value Item, permit ~I32  -> I32!:
    if permit is 0 {
        return! permit
    }
    return
}
stop {  -> !:
    loop true {
        io.line("bottom")
    }
}
relay {a Item, b Item, permit ~I32, good ~Good, bad ~Bad  -> Item:
    gate(a, ~permit) catch {
        ~bad.value = 2
        return b
    }
    ~good.value = 1
    stop()
}
"#,
    );
    let (gate, mut summary) = {
        let (checker, _) = fixture.indexed();
        let gate = named_function(&checker, "gate").id;
        (gate, checker.public_call_summaries[&gate].clone())
    };
    let generated = GeneratedFunctionIdentity::new(
        GeneratedDeclarationIdentity::ModulePrivate(ModulePrivateExecutableIdentity::new(
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("result-path-tests"),
                "main".to_owned(),
                ModuleRootRole::Normal,
            ),
            "@entry.moth".to_owned(),
            ModulePrivateExecutableCategory::GenericFunction,
            "invoke_event_gate".to_owned(),
            None,
        )),
        Box::new([]),
        Box::new([]),
    );
    let target = fixture
        .0
        .hir
        .blocks
        .iter_mut()
        .find_map(|block| match &mut block.terminator {
            HirTerminator::Invoke {
                operation: HirFallibleOperation::Call { target, .. },
                ..
            } if *target == CallTarget::Local(gate) => Some(target),
            _ => None,
        })
        .expect("the call must lower to Invoke");
    *target = CallTarget::Generated(Box::new(generated.clone()));

    // Derivation remains symbolic even after the seeded allocation partition
    // and the mutable operand's role have been fixed.
    let returns = |truth| {
        Lane::guarded(
            Guard::new([(Predicate::DerivedFrom(PortId(1), PortId(0)), truth)]).unwrap(),
            Product::default(),
        )
    };
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        ports: vec![
            EntryPort::Wrapper(1),
            EntryPort::Value {
                parameter: 0,
                path: Box::new([]),
            },
        ],
        support_count: 1,
        success: returns(true),
        error: returns(false),
        ..Default::default()
    }));
    fixture
        .0
        .hir
        .generated_call_summaries
        .insert(generated, summary);

    use crate::compiler_frontend::public_call_summary::typed::lane::with_reference_snapshot_fold;

    let reference = with_reference_snapshot_fold(|| {
        let mut checker = fixture.checker();
        checker.build_public_call_summaries().unwrap();
        facts(&checker, named_function(&checker, "relay").id).clone()
    });
    fixture.with_results(|function, checker| {
        let facts = facts(checker, function("relay"));
        assert_snapshot_facts(facts, &reference);
        assert!(facts.success.can_return(), "the catch arm returns");
        assert_eq!(facts.error, Lane::Bottom);
        let wrapper = PortId(
            facts
                .ports
                .iter()
                .position(|port| *port == EntryPort::Wrapper(2))
                .expect("the Invoke observes the mutable actual's wrapper") as u32,
        );
        let derives = Predicate::DerivedFrom(root_port(&facts.ports, 0), wrapper);
        let targets = [3, 4].map(|parameter| {
            PermissionTarget::Cell(field_port(
                &facts.ports,
                root_port(&facts.ports, parameter),
                CallField::Field(0),
            ))
        });
        for success in [false, true] {
            let holds = |predicate| match predicate {
                Predicate::Role(_, role) => role == Role::Slot,
                predicate => predicate == derives && success,
            };
            for (index, target) in targets.iter().enumerate() {
                assert_eq!(
                    facts.permissions.iter().any(|requirement| {
                        requirement.target == *target && requirement.for_presentation(holds)
                    }),
                    index == usize::from(!success),
                    "Invoke arm {success}, including its write before bottom: {target:?}",
                );
            }
        }
    });
}
