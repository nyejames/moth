use super::*;
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::public_call_summary::typed::validation::Layout;
use crate::compiler_frontend::public_call_summary::typed::{
    CellPost, PermissionTarget, ScalarSource, ValueRef, ValueSource,
};
use crate::compiler_frontend::public_call_summary::{
    CallAllocationAdmission, CallEndpoint, CallField, FunctionReturnAliasSummary,
    PublicCallMutationEffect, PublicCallParameterAccess, PublicCallParameterSummary,
    PublicCallSummary, PublicCallSummaryTransition,
};
use std::convert::Infallible;

const ACCESS: [PublicCallParameterAccess; 2] = [PublicCallParameterAccess::Mutable; 2];
const OUTCOME: Option<(Option<usize>, bool)> = Some((Some(0), false));

fn parameters() -> [PublicCallParameterSummary; 2] {
    ACCESS.map(|access| PublicCallParameterSummary {
        access,
        mutation: PublicCallMutationEffect::Writes,
    })
}

fn permission(port: u32) -> PermissionRequirement {
    PermissionRequirement {
        target: PermissionTarget::Cell(PortId(port)),
        guard: Guard::default(),
        prefix: None,
    }
}

fn fixture() -> (Arc<OrderedDescriptor>, TypedCallAllocationFacts) {
    let descriptor = Arc::new(OrderedDescriptor {
        provider: OrderedProvider::Local(FunctionId(4)),
        ports: Box::new([
            EntryPort::Value {
                parameter: 0,
                path: Box::new([CallField::Field(0)]),
            },
            EntryPort::Edge(PortId(0), CallField::Field(0)),
            EntryPort::Edge(PortId(5), CallField::Field(0)),
            EntryPort::Value {
                parameter: 1,
                path: Box::new([]),
            },
            EntryPort::Edge(PortId(3), CallField::Field(0)),
            EntryPort::Value {
                parameter: 0,
                path: Box::new([CallField::Field(1)]),
            },
        ]),
        support_count: 2,
        streams: Box::new([OrderedStream::Scalar {
            support: SupportId(0),
            ports: Box::new([PortId(2), PortId(1)]),
            permissions: Box::new([permission(1), permission(2)]),
        }]),
        snapshot_cells: Box::new([]),
        result_supports: Box::new([]),
        helpers: Box::new([]),
    });
    let facts = TypedCallAllocationFacts {
        ports: descriptor.ports.to_vec(),
        support_count: 2,
        success: ordered(&descriptor, 0),
        permissions: descriptor.streams[0].permissions().to_vec(),
        ..Default::default()
    };
    (descriptor, facts)
}

fn ordered(descriptor: &Arc<OrderedDescriptor>, stream: usize) -> Lane {
    Lane::Ordered(Arc::new(OrderedFactor {
        descriptor: Arc::clone(descriptor),
        stream,
    }))
}

fn summary(
    parameters: Vec<PublicCallParameterSummary>,
    facts: TypedCallAllocationFacts,
) -> PublicCallSummary {
    PublicCallSummary {
        parameters,
        return_alias: FunctionReturnAliasSummary::Known(Box::new(facts)),
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
        may_suspend: false,
    }
}

#[test]
fn ordered_custody_is_checked_before_canonical_equality() {
    let (descriptor, mut facts) = fixture();
    let parameters = parameters();
    let admitted = CallAllocationAdmission::new_with_ordered(
        &parameters,
        Some(&facts),
        OUTCOME,
        Some(&descriptor),
    )
    .unwrap();
    assert_eq!(
        admitted.transition(None).unwrap(),
        PublicCallSummaryTransition::Widened
    );
    let same = summary(parameters.to_vec(), facts.clone());
    assert_eq!(
        admitted.transition(Some(&same)).unwrap(),
        PublicCallSummaryTransition::Unchanged
    );
    assert!(CallAllocationAdmission::new(&parameters, Some(&facts), OUTCOME).is_err());
    assert!(
        CallAllocationAdmission::new_with_ordered(&parameters, None, OUTCOME, Some(&descriptor),)
            .is_ok()
    );

    let stale = Arc::new((*descriptor).clone());
    let mut stale_facts = facts.clone();
    stale_facts.success = ordered(&stale, 0);
    assert_eq!(facts, stale_facts);
    let stale_row = summary(parameters.to_vec(), stale_facts.clone());
    assert!(admitted.transition(Some(&stale_row)).is_err());
    assert!(
        CallAllocationAdmission::new_with_ordered(
            &parameters,
            Some(&stale_facts),
            OUTCOME,
            Some(&descriptor),
        )
        .is_err()
    );

    for substituted in [Lane::Bottom, Lane::Returning(Product::default())] {
        facts.success = substituted;
        assert!(
            CallAllocationAdmission::new_with_ordered(
                &parameters,
                Some(&facts),
                OUTCOME,
                Some(&descriptor),
            )
            .is_err()
        );
    }
}

#[test]
fn ordered_shape_rejects_wrong_routes_outcomes_and_consumed_permissions() {
    let (descriptor, facts) = fixture();
    let accepts = |facts: &TypedCallAllocationFacts, arity, error| {
        facts.validate_with_ordered(&facts.shape(&ACCESS, arity, error), Some(&descriptor))
    };
    assert!(accepts(&facts, Some(0), false).is_ok());
    assert!(accepts(&facts, None, false).is_err());
    assert!(accepts(&facts, Some(1), false).is_err());

    let mut wrong = facts.clone();
    wrong.ports.swap(1, 2);
    assert!(accepts(&wrong, Some(0), false).is_err());
    wrong = facts.clone();
    wrong.success = ordered(&descriptor, 1);
    assert!(accepts(&wrong, Some(0), false).is_err());
    wrong.success = Lane::compose_supports(vec![facts.success.clone(), facts.success.clone()]);
    assert!(accepts(&wrong, Some(0), false).is_err());
    wrong = facts.clone();
    wrong.error = Lane::Returning(Product::default());
    assert!(accepts(&wrong, Some(0), true).is_err());
    wrong = facts.clone();
    wrong.permissions.remove(1);
    assert!(accepts(&wrong, Some(0), false).is_err());

    // Complementary guards cover the same Boolean region but are not the
    // obligation that the receiver consumes, even if the exact row remains.
    let test = Predicate::Writable(PortId(2));
    for truth in [false, true] {
        wrong.permissions.push(PermissionRequirement {
            guard: Guard::new([(test, truth)]).unwrap(),
            ..permission(2)
        });
    }
    wrong.permissions.sort_unstable();
    assert!(accepts(&wrong, Some(0), false).is_err());
    wrong.permissions.push(permission(2));
    wrong.permissions.sort_unstable();
    assert!(accepts(&wrong, Some(0), false).is_err());
}

fn decision(test: Predicate, no: Lane, yes: Lane) -> Lane {
    Lane::Decision(Arc::new(Decision {
        predicate: test,
        no,
        yes,
    }))
}

#[test]
fn illegal_ordered_nesting_is_checked_even_on_an_infeasible_tuple() {
    let (descriptor, mut facts) = fixture();
    let test = Predicate::Writable(PortId(2));
    let reach = Lane::guarded(Guard::new([(test, false)]).unwrap(), Product::default());
    let illegal = decision(test, Lane::Bottom, facts.success.clone());
    facts.success = Lane::compose_supports(vec![facts.success, reach, illegal]);
    let error = facts
        .validate_with_ordered(&facts.shape(&ACCESS, Some(0), false), Some(&descriptor))
        .expect_err("unreachable factors still have to be syntactically valid");
    assert!(error.message.contains("uncertified outcome arm"));

    let (descriptor, mut facts) = fixture();
    facts.permissions[0].prefix = Some(facts.success.clone());
    assert!(
        facts
            .validate_with_ordered(&facts.shape(&ACCESS, Some(0), false), Some(&descriptor))
            .is_err()
    );
}

#[test]
fn impossible_arm_elision_is_plain_snapshot_syntax_only() {
    let (descriptor, mut facts) = fixture();
    let preserve = Lane::Returning(Product::default());
    let equal = |a, b| Predicate::Equal(IdentityKind::Allocation, PortId(a), PortId(b));
    let implies = decision(equal(3, 5), Lane::Bottom, preserve.clone());
    let two_equal = decision(equal(0, 5), preserve.clone(), implies);
    let reach = decision(equal(0, 3), preserve, two_equal);
    let certified = Lane::compose_supports(vec![facts.success, reach.clone()]);
    facts.success = reach;
    facts
        .validate(&facts.shape(&ACCESS, Some(0), false))
        .expect("plain snapshots can omit a congruence-impossible arm");
    facts.success = certified;
    let error = facts
        .validate_with_ordered(&facts.shape(&ACCESS, Some(0), false), Some(&descriptor))
        .expect_err("the literal certificate has no decisions at all");
    assert!(error.message.contains("uncertified outcome arm"));
}

fn snapshot(support: u32, post: Post) -> Lane {
    Lane::Returning(
        Product::new(vec![Component {
            support: SupportId(support),
            alternatives: vec![post],
        }])
        .unwrap(),
    )
}

fn scalar(source: ScalarSource) -> ValueRef {
    ValueRef {
        source: ValueSource::Scalar(source),
        access: Default::default(),
        dependencies: Vec::new(),
    }
}

fn scalar_store(holder: u32) -> Post {
    Post {
        cells: vec![(
            CellPort::Edge(ObjectRef::Entry(PortId(holder)), CallField::Field(0)),
            CellPost::Replace(vec![Some(scalar(ScalarSource::Independent))]),
        )],
        ..Default::default()
    }
}

#[test]
fn compatible_mixed_fronts_keep_authored_steps_and_whole_snapshot_rows() {
    let (descriptor, mut lower) = fixture();
    let ordered = lower.success.clone();
    let preserve = Lane::Returning(Product::default());
    let effect = snapshot(1, scalar_store(3));
    let test = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(5));
    lower.success = Lane::compose_supports(vec![
        ordered.clone(),
        decision(test, preserve.clone(), effect.clone()),
    ]);
    assert!(
        lower
            .validate_with_ordered(&lower.shape(&ACCESS, Some(0), false), Some(&descriptor))
            .is_err(),
        "a general mixed walker can represent guarded siblings that a literal certificate cannot admit",
    );

    let mut paths = Vec::new();
    Lane::visit_compatible_factors(
        &ProjectionCongruence::new(&lower.ports),
        [&lower.success],
        |_| Ok(None),
        |path, fronts| {
            let [
                ReturningFactor::Ordered(factor),
                ReturningFactor::Snapshot(snapshot),
            ] = fronts
            else {
                panic!("expected an ordered stream and its simultaneous snapshot");
            };
            assert_eq!(
                factor.stream().scalar_ports(),
                Some(&[PortId(2), PortId(1)][..])
            );
            paths.push((path[0], !snapshot.components().is_empty()));
            Ok::<_, Infallible>(())
        },
    )
    .unwrap();
    assert_eq!(paths, [((test, false), false), ((test, true), true)]);
    assert_eq!(
        lower.success.project_components(&[SupportId(0)], |_| false),
        Some(ordered.clone())
    );
    let reach_only = lower.success.project_components(&[], |_| true).unwrap();
    assert_eq!(reach_only, preserve);
    assert!(!reach_only.contains_ordered());

    let mut upper = lower.clone();
    upper.success = Lane::compose_supports(vec![
        ordered.clone(),
        decision(test, effect.clone(), preserve),
    ]);
    assert!(!upper.contains_transfer(&lower));
    assert!(!lower.contains_transfer(&upper));
    upper.success = Lane::compose_supports(vec![ordered, snapshot(1, scalar_store(0))]);
    assert!(
        upper
            .validate_with_ordered(&upper.shape(&ACCESS, Some(0), false), Some(&descriptor))
            .is_err()
    );
    upper.success = effect;
    assert!(!upper.contains_transfer(&lower));
    assert!(!lower.contains_transfer(&upper));
}

struct ScalarLayout {
    allocation_field: bool,
}

impl Layout for ScalarLayout {
    type Type = u8;
    fn parameter(&self, index: usize) -> Option<CallEndpoint<Self::Type>> {
        Some(CallEndpoint {
            ty: if index == 0 { 1 } else { 2 },
            allocation: true,
        })
    }
    fn result(&self, _: bool, slot: usize) -> Option<CallEndpoint<Self::Type>> {
        (slot == 0).then_some(CallEndpoint {
            ty: 0,
            allocation: false,
        })
    }
    fn child(&self, ty: &Self::Type, field: CallField) -> Option<CallEndpoint<Self::Type>> {
        match (*ty, field) {
            (1, CallField::Field(0 | 1)) => Some(CallEndpoint {
                ty: 2,
                allocation: true,
            }),
            (2, CallField::Field(0)) => Some(CallEndpoint {
                ty: 0,
                allocation: self.allocation_field,
            }),
            _ => None,
        }
    }
    fn stable(&self, _: &CanonicalTypeIdentity) -> Option<CallEndpoint<Self::Type>> {
        None
    }
    fn children(&self, _: &Self::Type, _: &mut dyn FnMut(CallEndpoint<Self::Type>)) {}
}

#[test]
fn mixed_result_arity_and_ordered_scalar_layout_are_validated() {
    let (descriptor, mut facts) = fixture();
    let mut certificate = (*descriptor).clone();
    certificate.result_supports = Box::new([SupportId(1)]);
    let descriptor = Arc::new(certificate);
    facts.success = Lane::compose_supports(vec![
        ordered(&descriptor, 0),
        snapshot(
            1,
            Post {
                results: vec![(0, scalar(ScalarSource::Independent))],
                ..Default::default()
            },
        ),
    ]);
    assert_eq!(facts.success.result_extent(), 1);
    facts
        .validate_with_ordered(&facts.shape(&ACCESS, Some(1), false), Some(&descriptor))
        .unwrap();
    assert!(
        facts
            .validate_layout_after_shape(&ScalarLayout {
                allocation_field: false
            })
            .is_ok()
    );
    assert!(
        facts
            .validate_layout_after_shape(&ScalarLayout {
                allocation_field: true
            })
            .is_err()
    );
}

#[test]
#[should_panic(expected = "snapshot-only joint composition")]
fn snapshot_joint_composition_cannot_hide_an_ordered_stream_behind_bottom() {
    let (_, facts) = fixture();
    Lane::compose_joint(&[&Lane::Bottom, &facts.success]);
}

#[test]
fn descriptor_only_pending_preflights_its_frozen_shape() {
    let (descriptor, _) = fixture();
    let parameters = parameters();
    let pending = |expected: &Arc<OrderedDescriptor>, outcomes| {
        CallAllocationAdmission::new_with_ordered(&parameters, None, outcomes, Some(expected))
            .is_ok()
    };
    assert!(pending(&descriptor, OUTCOME));
    assert!(pending(&descriptor, None));
    assert!(!pending(&descriptor, Some((None, false))));
    assert!(!pending(&descriptor, Some((Some(0), true))));

    let mut malformed = (*descriptor).clone();
    malformed.ports[1] = EntryPort::Edge(PortId(4), CallField::Field(0));
    assert!(!pending(&Arc::new(malformed), OUTCOME));
    let mut malformed = (*descriptor).clone();
    malformed.support_count = 0;
    assert!(!pending(&Arc::new(malformed), OUTCOME));
    let mut malformed = (*descriptor).clone();
    let OrderedStream::Scalar { permissions, .. } = &mut malformed.streams[0] else {
        panic!("fixture certifies a scalar store");
    };
    permissions[0].target = PermissionTarget::Cell(PortId(3));
    assert!(!pending(&Arc::new(malformed), OUTCOME));
}

#[test]
fn pending_descriptor_rejects_conflicting_snapshot_routes_and_result_owners() {
    let (descriptor, _) = fixture();
    let parameters = parameters();
    let pending = |expected: &Arc<OrderedDescriptor>, outcomes| {
        CallAllocationAdmission::new_with_ordered(&parameters, None, outcomes, Some(expected))
            .err()
            .expect("this authority must fail before a row is available")
    };

    let mut prefix = (*descriptor).clone();
    let mut ports = prefix.ports.into_vec();
    ports.push(EntryPort::Value {
        parameter: 0,
        path: Box::new([]),
    });
    ports.push(EntryPort::Edge(PortId(6), CallField::Field(0)));
    prefix.ports = ports.into_boxed_slice();
    prefix.snapshot_cells = Box::new([(SupportId(1), PortId(7))]);
    let error = pending(&Arc::new(prefix), OUTCOME);
    assert!(
        error
            .message
            .contains("invalid certified snapshot cell route")
    );

    let mut overlapping_result = (*descriptor).clone();
    overlapping_result.result_supports = Box::new([SupportId(0)]);
    let error = pending(&Arc::new(overlapping_result), Some((Some(1), false)));
    assert!(
        error
            .message
            .contains("invalid certified scalar result owner")
    );
}
