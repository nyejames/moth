//! Fresh-store descriptor admission and staging controls.
//!
//! These tests own the descriptor-only and receiver-layout evidence for
//! qualified construction recipes. Sharing, retargeting and Boracle controls
//! stay with their producer and observer owners.

use super::super::super::tests::{cold_fixture_metadata, fixture_function, generated_identity};
use super::super::super::{ConvergenceModel, ConvergenceNode, GeneratedFunctionIdentity};
use super::super::{
    AllocationFunction, AllocationGraph, AllocationLayouts, publish_allocation_row,
};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::reachability::HirModuleLinkFacts;
use crate::compiler_frontend::module_compilation::generated::test_fixtures::{
    PublishedBoundary, test_sidecar,
};
use crate::compiler_frontend::module_compilation::generated::transaction::{
    GeneratedFunctionTransaction, GeneratedRequestFacts,
};
use crate::compiler_frontend::public_call_summary::typed::validation::{
    Layout, OrderedLookup, Shape,
};
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, PermissionRequirement, PermissionTarget, PortId, SupportId,
    TypedCallAllocationFacts,
    guard::Guard,
    lane::{
        Lane, OrderedDescriptor, OrderedFactor, OrderedFreshRecipe, OrderedOperation,
        OrderedProvider, OrderedStream,
    },
};
use crate::compiler_frontend::public_call_summary::{
    CallAllocationAdmission, CallEndpoint, CallField, FunctionReturnAliasSummary,
    PublicCallMutationEffect, PublicCallParameterAccess, PublicCallParameterSummary,
    PublicCallSummary,
};
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;
use std::sync::Arc;

fn identity(kind: CanonicalBuiltinType) -> CanonicalTypeIdentity {
    CanonicalTypeIdentity::Builtin(kind)
}

fn holder_identity() -> CanonicalTypeIdentity {
    identity(CanonicalBuiltinType::Bool)
}

fn box_identity() -> CanonicalTypeIdentity {
    identity(CanonicalBuiltinType::String)
}

fn other_identity() -> CanonicalTypeIdentity {
    identity(CanonicalBuiltinType::Char)
}

fn scalar_identity() -> CanonicalTypeIdentity {
    identity(CanonicalBuiltinType::Range)
}

fn recipe(
    allocation: CanonicalTypeIdentity,
    fields: impl IntoIterator<Item = CanonicalTypeIdentity>,
) -> Arc<OrderedFreshRecipe> {
    Arc::new(OrderedFreshRecipe {
        allocation,
        fields: fields.into_iter().collect(),
    })
}

fn permission(port: u32) -> PermissionRequirement {
    PermissionRequirement {
        target: PermissionTarget::Cell(PortId(port)),
        guard: Guard::default(),
        prefix: None,
    }
}

fn parameters() -> [PublicCallParameterSummary; 1] {
    [PublicCallParameterSummary {
        access: PublicCallParameterAccess::Mutable,
        mutation: PublicCallMutationEffect::Writes,
    }]
}

const ACCESS: [PublicCallParameterAccess; 1] = [PublicCallParameterAccess::Mutable];
const OUTCOME: Option<(Option<usize>, bool)> = Some((Some(0), false));

/// One mutable holder formal with two allocation-typed fields.
fn ports() -> Box<[EntryPort]> {
    Box::new([
        EntryPort::Value {
            parameter: 0,
            path: Box::new([]),
        },
        EntryPort::Edge(PortId(0), CallField::Field(0)),
        EntryPort::Edge(PortId(0), CallField::Field(1)),
    ])
}

fn fresh_operations() -> [OrderedOperation; 2] {
    [
        OrderedOperation::Fresh(PortId(1), recipe(box_identity(), [scalar_identity()])),
        OrderedOperation::Fresh(PortId(2), recipe(other_identity(), [scalar_identity()])),
    ]
}

fn descriptor(operations: Option<[OrderedOperation; 2]>) -> Arc<OrderedDescriptor> {
    let permissions = Box::new([permission(1), permission(2)]);
    let stream = match operations {
        Some(operations) => OrderedStream::Qualified {
            support: SupportId(0),
            operations: Box::new(operations),
            permissions,
        },
        None => OrderedStream::Scalar {
            support: SupportId(0),
            ports: Box::new([PortId(1), PortId(2)]),
            permissions,
        },
    };
    Arc::new(OrderedDescriptor {
        provider: OrderedProvider::Local(FunctionId(7)),
        ports: ports(),
        support_count: 1,
        streams: Box::new([stream]),
        snapshot_cells: Box::new([]),
        result_supports: Box::new([]),
        helpers: Box::new([]),
    })
}

fn ordered(descriptor: &Arc<OrderedDescriptor>) -> Lane {
    Lane::Ordered(Arc::new(OrderedFactor {
        descriptor: Arc::clone(descriptor),
        stream: 0,
    }))
}

fn facts(descriptor: &Arc<OrderedDescriptor>) -> TypedCallAllocationFacts {
    TypedCallAllocationFacts {
        ports: descriptor.ports.to_vec(),
        support_count: 1,
        success: ordered(descriptor),
        permissions: descriptor.streams[0].permissions().to_vec(),
        ..Default::default()
    }
}

fn shape(facts: &TypedCallAllocationFacts) -> Shape<'_> {
    facts.shape(&ACCESS, Some(0), false)
}

/// Two nominal allocations with one scalar field each, plus a holder route.
#[derive(Clone, Copy)]
struct FreshLayout {
    extra_field: bool,
    allocation_field: bool,
    swap_destinations: bool,
    box_destination: u8,
}

impl FreshLayout {
    const SCALAR: u8 = 0;
    const HOLDER: u8 = 1;
    const BOX: u8 = 2;
    const OTHER: u8 = 3;
    const SAME_ID_WRONG_FIELDS: u8 = 4;
    const EMPTY_BOX: u8 = 5;
    const WRONG_SCALAR: u8 = 6;
    const MISSING_STRUCT_LAYOUT: u8 = 7;

    fn endpoint(ty: u8, allocation: bool) -> CallEndpoint<u8> {
        CallEndpoint { ty, allocation }
    }
}

impl Layout for FreshLayout {
    type Type = u8;

    fn parameter(&self, index: usize) -> Option<CallEndpoint<u8>> {
        (index < 2).then_some(Self::endpoint(Self::HOLDER, true))
    }

    fn result(&self, _: bool, _: usize) -> Option<CallEndpoint<u8>> {
        None
    }

    fn child(&self, ty: &u8, selector: CallField) -> Option<CallEndpoint<u8>> {
        match (*ty, selector) {
            (Self::HOLDER, CallField::Field(0)) => Some(Self::endpoint(
                if self.swap_destinations {
                    Self::OTHER
                } else {
                    self.box_destination
                },
                true,
            )),
            (Self::HOLDER, CallField::Field(1)) => Some(Self::endpoint(
                if self.swap_destinations {
                    Self::BOX
                } else {
                    Self::OTHER
                },
                true,
            )),
            (Self::HOLDER, CallField::Field(2 | 4)) => Some(Self::endpoint(Self::SCALAR, false)),
            (Self::HOLDER, CallField::Field(3)) => Some(Self::endpoint(Self::BOX, true)),
            (Self::HOLDER, CallField::Field(5 | 6)) => Some(Self::endpoint(Self::HOLDER, true)),
            (Self::SAME_ID_WRONG_FIELDS, CallField::Field(0)) => {
                Some(Self::endpoint(Self::WRONG_SCALAR, false))
            }
            (Self::BOX | Self::OTHER, CallField::Field(0)) => {
                Some(Self::endpoint(Self::SCALAR, self.allocation_field))
            }
            (Self::BOX | Self::OTHER, CallField::Field(1)) if self.extra_field => {
                Some(Self::endpoint(Self::SCALAR, false))
            }
            _ => None,
        }
    }

    fn stable(&self, ty: &CanonicalTypeIdentity) -> Option<CallEndpoint<u8>> {
        Some(Self::endpoint(
            if *ty == holder_identity() {
                Self::HOLDER
            } else if *ty == box_identity() {
                Self::BOX
            } else if *ty == other_identity() {
                Self::OTHER
            } else if *ty == scalar_identity() {
                Self::SCALAR
            } else {
                return None;
            },
            !(*ty == scalar_identity()),
        ))
    }

    fn matches_identity(&self, ty: &u8, identity: &CanonicalTypeIdentity) -> bool {
        match *ty {
            Self::BOX
            | Self::SAME_ID_WRONG_FIELDS
            | Self::EMPTY_BOX
            | Self::MISSING_STRUCT_LAYOUT => *identity == box_identity(),
            Self::OTHER => *identity == other_identity(),
            Self::SCALAR => *identity == scalar_identity(),
            Self::WRONG_SCALAR => {
                *identity == CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::None)
            }
            _ => false,
        }
    }

    fn ordered_struct_field_count(&self, ty: &u8) -> OrderedLookup<usize> {
        match *ty {
            Self::BOX | Self::OTHER => OrderedLookup::Found(1 + usize::from(self.extra_field)),
            Self::SAME_ID_WRONG_FIELDS => OrderedLookup::Found(1),
            Self::EMPTY_BOX => OrderedLookup::Found(0),
            _ => OrderedLookup::Invalid,
        }
    }

    fn children(&self, _: &u8, _: &mut dyn FnMut(CallEndpoint<u8>)) {}
}

const LAYOUT: FreshLayout = FreshLayout {
    extra_field: false,
    allocation_field: false,
    swap_destinations: false,
    box_destination: FreshLayout::BOX,
};

/// Scalar admission resolves cells, but must never consult a recipe layout.
#[derive(Default)]
struct NoRecipeLayout(std::cell::Cell<usize>);

impl Layout for NoRecipeLayout {
    type Type = u8;

    fn parameter(&self, index: usize) -> Option<CallEndpoint<u8>> {
        (index == 0).then_some(FreshLayout::endpoint(FreshLayout::HOLDER, true))
    }

    fn result(&self, _: bool, _: usize) -> Option<CallEndpoint<u8>> {
        panic!("a scalar-only descriptor must not resolve recipe layout")
    }

    fn child(&self, ty: &u8, field: CallField) -> Option<CallEndpoint<u8>> {
        self.0.set(self.0.get() + 1);
        (*ty == FreshLayout::HOLDER && matches!(field, CallField::Field(0..=2)))
            .then_some(FreshLayout::endpoint(FreshLayout::SCALAR, false))
    }

    fn stable(&self, _: &CanonicalTypeIdentity) -> Option<CallEndpoint<u8>> {
        panic!("a scalar-only descriptor must not resolve recipe layout")
    }

    fn children(&self, _: &u8, _: &mut dyn FnMut(CallEndpoint<u8>)) {
        panic!("a scalar-only descriptor must not resolve recipe layout")
    }

    fn ordered_struct_field_count(&self, _: &u8) -> OrderedLookup<usize> {
        panic!("a scalar-only descriptor must not resolve recipe layout")
    }
}

fn pending(
    descriptor: &Arc<OrderedDescriptor>,
) -> Result<(), crate::compiler_frontend::compiler_errors::InfrastructureFailure> {
    let parameters = parameters();
    CallAllocationAdmission::new_with_ordered(&parameters, None, OUTCOME, Some(descriptor))
        .map(|_| ())
}

#[test]
fn fresh_descriptor_layout_checks_allocation_fields_and_destination() {
    let valid = descriptor(Some(fresh_operations()));
    pending(&valid).unwrap();
    valid.validate_ordered_layout(&LAYOUT).unwrap();

    let forged = |recipe| {
        descriptor(Some([
            OrderedOperation::Fresh(PortId(1), recipe),
            OrderedOperation::Scalar(PortId(2)),
        ]))
    };
    let wrong_allocation = forged(recipe(other_identity(), [scalar_identity()]));
    let error = wrong_allocation
        .validate_ordered_layout(&LAYOUT)
        .expect_err("recipient destination must equal the recipe allocation");
    assert!(
        error
            .message
            .contains("incompatible ordered fresh allocation layout"),
        "{}",
        error.message
    );

    let wrong_field = forged(recipe(box_identity(), [other_identity()]));
    let error = wrong_field
        .validate_ordered_layout(&LAYOUT)
        .expect_err("declared field types must match exactly");
    assert!(
        error
            .message
            .contains("incompatible ordered fresh scalar field layout"),
        "{}",
        error.message
    );

    let missing_field = forged(recipe(box_identity(), []));
    let error = missing_field
        .validate_ordered_layout(&LAYOUT)
        .expect_err("every declared field must be named");
    assert!(
        error.message.contains("omits a declared field"),
        "{}",
        error.message
    );

    let extra_field = forged(recipe(
        box_identity(),
        [scalar_identity(), scalar_identity()],
    ));
    let error = extra_field
        .validate_ordered_layout(&LAYOUT)
        .expect_err("recipes cannot invent a field");
    assert!(
        error.message.contains("missing a declared field"),
        "{}",
        error.message
    );

    let allocation_field = FreshLayout {
        allocation_field: true,
        ..LAYOUT
    };
    let error = valid
        .validate_ordered_layout(&allocation_field)
        .expect_err("fields must be independent scalars");
    assert!(
        error
            .message
            .contains("incompatible ordered fresh scalar field layout"),
        "{}",
        error.message
    );

    let extra_declared = FreshLayout {
        extra_field: true,
        ..LAYOUT
    };
    let error = valid
        .validate_ordered_layout(&extra_declared)
        .expect_err("the recipe must name every declared field");
    assert!(
        error.message.contains("omits a declared field"),
        "{}",
        error.message
    );
}

#[test]
fn fresh_recipe_uses_the_reached_layout_not_a_same_identity_handle() {
    let valid = descriptor(Some(fresh_operations()));
    let forward = FreshLayout {
        box_destination: FreshLayout::SAME_ID_WRONG_FIELDS,
        ..LAYOUT
    };
    assert_eq!(
        forward.stable(&box_identity()).unwrap().ty,
        FreshLayout::BOX
    );
    assert!(forward.matches_identity(&FreshLayout::SAME_ID_WRONG_FIELDS, &box_identity()));
    assert!(
        valid
            .validate_ordered_layout(&forward)
            .unwrap_err()
            .message
            .contains("incompatible ordered fresh scalar field layout")
    );

    let mut operations = fresh_operations();
    operations[0] = OrderedOperation::Fresh(PortId(1), recipe(box_identity(), []));
    let empty = descriptor(Some(operations));
    for (destination, valid) in [
        (FreshLayout::EMPTY_BOX, true),
        (FreshLayout::MISSING_STRUCT_LAYOUT, false),
    ] {
        let layout = FreshLayout {
            box_destination: destination,
            ..LAYOUT
        };
        assert_eq!(empty.validate_ordered_layout(&layout).is_ok(), valid);
    }
}

#[test]
fn known_fresh_row_checks_receiver_destination_layout() {
    let valid = descriptor(Some(fresh_operations()));
    let facts = facts(&valid);
    let parameters = parameters();
    assert!(
        facts
            .validate_with_ordered(&shape(&facts), Some(&valid))
            .is_ok()
    );
    assert!(facts.validate_layout_after_shape(&LAYOUT).is_ok());

    let swapped = FreshLayout {
        swap_destinations: true,
        ..LAYOUT
    };
    let error = facts
        .validate_layout_after_shape(&swapped)
        .expect_err("the receiver destination must match each recipe");
    assert!(
        error
            .message
            .contains("incompatible ordered fresh allocation layout"),
        "{}",
        error.message
    );

    let allocation_field = FreshLayout {
        allocation_field: true,
        ..LAYOUT
    };
    let error = facts
        .validate_layout_after_shape(&allocation_field)
        .expect_err("a receiver cannot widen a fresh field to an allocation");
    assert!(
        error
            .message
            .contains("incompatible ordered fresh scalar field layout"),
        "{}",
        error.message
    );

    // The same row remains bound to its exact descriptor revision even when
    // the incoming descriptor has equal content.
    let foreign = Arc::new((*valid).clone());
    let mut stale = facts.clone();
    stale.success = ordered(&foreign);
    assert_eq!(facts, stale);
    let error =
        CallAllocationAdmission::new_with_ordered(&parameters, Some(&stale), OUTCOME, Some(&valid))
            .err()
            .expect("equal facts do not confer ordered authority");
    assert_eq!(
        error.message.as_ref(),
        "public call summary allocation facts: foreign or stale ordered typed call authority",
    );
}

#[test]
fn ordered_layout_checks_an_unused_captured_edge() {
    fn check(qualified: bool, layout: &impl Layout) {
        for ordinal in [2, 99] {
            let mut certificate = (*descriptor(qualified.then(fresh_operations))).clone();
            let mut ports = certificate.ports.into_vec();
            ports.push(EntryPort::Edge(PortId(0), CallField::Field(ordinal)));
            certificate.ports = ports.into_boxed_slice();
            let certificate = Arc::new(certificate);
            pending(&certificate).unwrap();
            let facts = facts(&certificate);
            facts
                .validate_with_ordered(&shape(&facts), Some(&certificate))
                .unwrap();
            for result in [
                certificate.validate_ordered_layout(layout),
                facts.validate_layout_after_shape(layout),
            ] {
                if ordinal == 2 {
                    result.unwrap();
                } else {
                    assert!(
                        result
                            .unwrap_err()
                            .message
                            .contains("typed entry port has no declaration endpoint")
                    );
                }
            }
        }
    }

    check(false, &NoRecipeLayout::default());
    check(true, &LAYOUT);
}

#[test]
fn scalar_descriptor_proves_distinct_cells_without_recipe_layout() {
    let mut scalar = (*descriptor(None)).clone();
    scalar.streams[0] = OrderedStream::Scalar {
        support: SupportId(0),
        ports: Box::new([PortId(1), PortId(2), PortId(1)]),
        permissions: Box::new([permission(1), permission(2)]),
    };
    let mut ports = scalar.ports.into_vec();
    ports.push(EntryPort::Edge(PortId(0), CallField::Field(2)));
    scalar.ports = ports.into_boxed_slice();
    scalar.snapshot_cells = Box::new([(SupportId(1), PortId(3))]);
    scalar.support_count = 2;
    let scalar = Arc::new(scalar);
    assert!(pending(&scalar).is_ok());
    assert!(!scalar.has_fresh());
    let probe = NoRecipeLayout::default();
    scalar.validate_ordered_layout(&probe).unwrap();
    assert_eq!(probe.0.get(), 3, "repeated steps do not re-walk a cell");
}

#[test]
fn pending_layout_rejects_missing_fresh_labels_in_every_owner() {
    let expect_scalar_error = |descriptor: &Arc<OrderedDescriptor>| {
        pending(descriptor).unwrap();
        assert!(
            descriptor
                .validate_ordered_layout(&LAYOUT)
                .unwrap_err()
                .message
                .contains("incompatible ordered scalar store layout")
        );
    };
    let scalar = descriptor(None);
    expect_scalar_error(&scalar);
    assert!(
        facts(&scalar)
            .validate_layout_after_shape(&LAYOUT)
            .unwrap_err()
            .message
            .contains("incompatible ordered scalar store layout")
    );

    let mut mixed = fresh_operations();
    mixed[1] = OrderedOperation::Scalar(PortId(2));
    expect_scalar_error(&descriptor(Some(mixed)));

    let mut split = (*descriptor(None)).clone();
    split.streams = Box::new([
        repeated_stream(0, 1, Some(recipe(box_identity(), [scalar_identity()]))),
        repeated_stream(1, 2, Some(recipe(other_identity(), [scalar_identity()]))),
    ]);
    split.support_count = 2;
    assert!(pending(&Arc::new(split.clone())).is_ok());
    split.validate_ordered_layout(&LAYOUT).unwrap();
    let mut scalar_sibling = split.clone();
    scalar_sibling.streams[1] = repeated_stream(1, 2, None);
    expect_scalar_error(&Arc::new(scalar_sibling));

    split.streams = Box::new([split.streams[0].clone()]);
    split.snapshot_cells = Box::new([(SupportId(1), PortId(2))]);
    expect_scalar_error(&Arc::new(split));
}

#[test]
fn fresh_descriptor_rejects_typed_destinations_shared_across_supports() {
    let fresh = recipe(box_identity(), [scalar_identity()]);
    // Nested left and right can name the same Holder. In the scalar cases
    // the left stream constructs f twice and writes mark; a separate snapshot
    // writes the right holder's mark or a genuinely disjoint scalar field.
    for (snapshot, ordinal, overlaps) in [
        (false, 0, true),
        (false, 3, false),
        (true, 2, true),
        (true, 4, false),
    ] {
        let mut certificate = (*descriptor(None)).clone();
        let mut ports = vec![
            EntryPort::Value {
                parameter: 0,
                path: Box::new([CallField::Field(5)]),
            },
            EntryPort::Edge(PortId(0), CallField::Field(0)),
            EntryPort::Value {
                parameter: 0,
                path: Box::new([CallField::Field(6)]),
            },
            EntryPort::Edge(PortId(2), CallField::Field(ordinal)),
        ];
        certificate.support_count = 2;
        if snapshot {
            ports.push(EntryPort::Edge(PortId(0), CallField::Field(2)));
            certificate.streams = Box::new([OrderedStream::Qualified {
                support: SupportId(0),
                operations: Box::new([
                    OrderedOperation::Fresh(PortId(1), Arc::clone(&fresh)),
                    OrderedOperation::Fresh(PortId(1), Arc::clone(&fresh)),
                    OrderedOperation::Scalar(PortId(4)),
                ]),
                permissions: Box::new([permission(1), permission(4)]),
            }]);
            certificate.snapshot_cells = Box::new([(SupportId(1), PortId(3))]);
        } else {
            certificate.streams = Box::new([
                repeated_stream(0, 1, Some(Arc::clone(&fresh))),
                repeated_stream(1, 3, Some(Arc::clone(&fresh))),
            ]);
        }
        certificate.ports = ports.into_boxed_slice();
        let certificate = Arc::new(certificate);
        pending(&certificate).unwrap();
        let result = certificate.validate_ordered_layout(&LAYOUT);
        if overlaps {
            assert!(
                result
                    .unwrap_err()
                    .message
                    .contains("potentially equal ordered destinations cross support ownership")
            );
        } else {
            result.unwrap();
        }
    }
}

fn repeated_stream(
    support: u32,
    port: u32,
    recipe: Option<Arc<OrderedFreshRecipe>>,
) -> OrderedStream {
    let support = SupportId(support);
    let permissions = Box::new([permission(port)]);
    let port = PortId(port);
    match recipe {
        Some(recipe) => OrderedStream::Qualified {
            support,
            operations: Box::new([
                OrderedOperation::Fresh(port, Arc::clone(&recipe)),
                OrderedOperation::Fresh(port, recipe),
            ]),
            permissions,
        },
        None => OrderedStream::Scalar {
            support,
            ports: Box::new([port; 2]),
            permissions,
        },
    }
}

fn operation(port: u32, recipe: Option<Arc<OrderedFreshRecipe>>) -> OrderedOperation {
    match recipe {
        Some(recipe) => OrderedOperation::Fresh(PortId(port), recipe),
        None => OrderedOperation::Scalar(PortId(port)),
    }
}

#[test]
fn descriptor_rejects_typed_retarget_in_both_orders_and_across_owners() {
    // Formal 0 writes Holder.Field(0); formal 1 follows Holder.Field(0)
    // (overlaps) or Holder.Field(3) (disjoint) to the scalar tag. The
    // symbolic formals differ even when the typed prefix is the same.
    for (prefix, valid) in [(0, false), (3, true)] {
        for reversed in [false, true] {
            let mut routes = [
                (
                    0,
                    Box::<[CallField]>::from([]),
                    Some(recipe(box_identity(), [scalar_identity()])),
                ),
                (
                    1,
                    Box::<[CallField]>::from([CallField::Field(prefix)]),
                    None,
                ),
            ];
            if reversed {
                routes.reverse();
            }
            let ports = routes
                .iter()
                .enumerate()
                .flat_map(|(index, (parameter, path, _))| {
                    [
                        EntryPort::Value {
                            parameter: *parameter,
                            path: path.clone(),
                        },
                        EntryPort::Edge(PortId(2 * index as u32), CallField::Field(0)),
                    ]
                })
                .collect::<Box<[_]>>();
            let (shallow, deep) = if reversed { (3, 1) } else { (1, 3) };
            let prove = |streams: Box<[_]>, snapshot_cells: Box<[_]>| {
                let descriptor = Arc::new(OrderedDescriptor {
                    ports: ports.clone(),
                    support_count: 2,
                    streams,
                    snapshot_cells,
                    ..(*descriptor(None)).clone()
                });
                let [formal] = parameters();
                CallAllocationAdmission::new_with_ordered(
                    &[formal.clone(), formal],
                    None,
                    OUTCOME,
                    Some(&descriptor),
                )
                .unwrap();
                descriptor.validate_ordered_layout(&LAYOUT)
            };
            let check = |streams, snapshot_cells| {
                let result = prove(streams, snapshot_cells);
                if valid {
                    result.unwrap();
                } else {
                    assert!(
                        result
                            .unwrap_err()
                            .message
                            .contains("retargets a holder prefix")
                    );
                }
            };
            check(
                Box::new([OrderedStream::Qualified {
                    support: SupportId(0),
                    operations: Box::new([
                        operation(1, routes[0].2.clone()),
                        operation(3, routes[1].2.clone()),
                    ]),
                    permissions: Box::new([permission(1), permission(3)]),
                }]),
                Box::new([]),
            );
            check(
                Box::new([
                    repeated_stream(0, 1, routes[0].2.clone()),
                    repeated_stream(1, 3, routes[1].2.clone()),
                ]),
                Box::new([]),
            );
            check(
                Box::new([repeated_stream(
                    0,
                    shallow,
                    routes[usize::from(reversed)].2.clone(),
                )]),
                Box::new([(SupportId(1), PortId(deep))]),
            );

            // In the reverse owner configuration the shallow allocation
            // cannot be smuggled in as an ostensibly scalar snapshot.
            let error = prove(
                Box::new([repeated_stream(0, deep, None)]),
                Box::new([(SupportId(1), PortId(shallow))]),
            )
            .unwrap_err();
            assert!(
                error
                    .message
                    .contains("incompatible ordered scalar store layout")
            );
        }
    }
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn fresh_layout_checks_count_only_qualified_recipes() {
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };

    let _lock = lock_counter_test();
    let _capture = capture_counters_for_test();

    let scalar = descriptor(None);
    reset_frontend_counters();
    scalar
        .validate_ordered_layout(&NoRecipeLayout::default())
        .unwrap();
    assert_eq!(
        frontend_counter_test_values(&[FrontendCounter::BorrowOrderedFreshLayoutChecks]),
        [0]
    );

    let fresh = descriptor(Some(fresh_operations()));
    reset_frontend_counters();
    fresh.validate_ordered_layout(&LAYOUT).unwrap();
    assert_eq!(
        frontend_counter_test_values(&[FrontendCounter::BorrowOrderedFreshLayoutChecks]),
        [2]
    );
}

const FRESH_SOURCE: &str = r#"
Box = |tag I32|
OtherBox = |tag I32|
Holder = |f Box, g OtherBox|
OtherHolder = |f OtherBox, g Box|
writer {a ~Holder, b ~Holder :
    ~a.f = Box(1)
    ~b.g = OtherBox(2)
    ~a.g = OtherBox(3)
    ~b.f = Box(4)
}
other_writer {h ~OtherHolder :
    ~h.g = Box(3)
}
"#;

fn receiver_formals(fixture: &mut PreparedHirFixture) -> (TypeId, TypeId) {
    let holder = fixture
        .hir
        .ordered_defining_abi(fixture_function(fixture, "writer"))
        .unwrap()
        .parameter(0)
        .unwrap();
    let other_holder = fixture
        .hir
        .ordered_defining_abi(fixture_function(fixture, "other_writer"))
        .unwrap()
        .parameter(0)
        .unwrap();
    (
        intern_fixture_formals(&mut fixture.hir.type_environment, holder),
        intern_fixture_formals(&mut fixture.hir.type_environment, other_holder),
    )
}

fn intern_fixture_formals(types: &mut TypeEnvironment, holder: TypeId) -> TypeId {
    use crate::compiler_frontend::datatypes::{FunctionReturnContract, ids::FunctionTypeKey};

    types.intern_function(FunctionTypeKey {
        parameters: Box::new([holder, holder]),
        return_contract: FunctionReturnContract::from_slots([], None),
    })
}

/// Freeze a descriptor from actual authored stores in the generated provider's declaration.
fn latent_writer(
    provider: GeneratedFunctionIdentity,
) -> (
    PreparedHirFixture,
    FunctionId,
    BorrowCheckReport,
    Arc<OrderedDescriptor>,
    PublicCallSummary,
    HirModule,
) {
    let fixture = PreparedHirFixture::new(FRESH_SOURCE);
    let writer = fixture_function(&fixture, "writer");
    // The descriptor must identify the provider as the generated root it will
    // publish under; otherwise admission rejects it before any layout check.
    let mut hir = fixture.hir.hir_module.clone();
    hir.function_ids_by_generated.insert(provider, writer);
    let report = cold_fixture_metadata(&fixture, &hir);
    let expected = report
        .metadata
        .ordered_descriptor(writer)
        .expect("the qualified S2 writer must freeze a descriptor")
        .clone();
    assert!(expected.has_fresh());
    assert_eq!(
        expected
            .streams
            .iter()
            .flat_map(OrderedStream::operations)
            .filter(|(_, recipe)| recipe.is_some())
            .count(),
        4,
        "all authored constructions must carry recipes"
    );
    let mut pending = report.analysis.public_call_summaries[&writer].clone();
    pending.return_alias = FunctionReturnAliasSummary::Pending;
    (fixture, writer, report, expected, pending, hir)
}

#[test]
fn latent_pending_descriptor_installs_without_a_known_row_and_does_not_notify() {
    let provider = generated_identity("fresh_latent_provider");
    let (fixture, writer, mut report, expected, pending, hir) = latent_writer(provider.clone());
    report
        .analysis
        .public_call_summaries
        .insert(writer, pending.clone());
    let target = CallTarget::Generated(Box::new(provider.clone()));

    // The receiver owns its signature and nominal handles in an independent type domain.
    let mut base = PreparedHirFixture::new(FRESH_SOURCE);
    let (matching, _) = receiver_formals(&mut base);
    let mut base_hir = base.hir.hir_module.clone();
    base_hir
        .ordered_formal_abis
        .insert(target.clone(), matching);
    let mut base_report = BorrowCheckReport::default();
    let before_pending = base_report.metadata.pending().clone();
    base_hir
        .generated_call_summaries
        .insert(provider.clone(), pending.clone());

    let published = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(published.view());
    let request = transaction.register_requests([GeneratedRequestFacts {
        identity: provider.clone(),
        display_name: "fresh_latent_provider".to_owned(),
        call_span: None,
    }])[0];
    transaction.enter(request);
    let mut sidecar = test_sidecar(provider.clone(), pending.clone());
    sidecar.module.executable.hir = hir;
    sidecar.module.executable.type_environment = fixture.hir.type_environment.clone();
    sidecar.module.executable.borrow_analysis = report;
    sidecar
        .module
        .executable
        .hir
        .function_ids_by_generated
        .insert(provider.clone(), writer);
    transaction.complete(request, pending.clone(), sidecar, Default::default());

    let links = HirModuleLinkFacts::default();
    let model = ConvergenceModel::from_link_facts(&links, transaction.completed_link_facts());
    let graph = AllocationGraph::new(&base_hir, &links, &transaction, &model);
    let owner = model
        .node_id(&ConvergenceNode::Generated(Box::new(provider.clone())))
        .expect("the generated writer owns a convergence node");
    let source = AllocationFunction(owner, writer);
    assert_eq!(graph.inputs(source).count(), 0, "the mirror stays latent");
    let sidecar_pending = transaction
        .sidecar(&provider)
        .module
        .executable
        .borrow_analysis
        .metadata
        .pending()
        .clone();

    publish_allocation_row(
        &mut base_hir,
        &mut base_report,
        &mut transaction,
        &model,
        &graph,
        &AllocationLayouts::fixture(&base),
        source,
    )
    .expect("a resolved latent descriptor installs independently of a Known row");

    assert!(Arc::ptr_eq(
        base_hir
            .ordered_call_descriptors
            .get(&target)
            .expect("the latent mirror receives the descriptor"),
        &expected,
    ));
    assert_eq!(base_hir.generated_call_summaries[&provider], pending);
    assert_eq!(transaction.summary(&provider), Some(&pending));
    assert_eq!(
        transaction
            .sidecar(&provider)
            .module
            .executable
            .borrow_analysis
            .analysis
            .public_call_summaries[&writer],
        pending,
    );
    assert_eq!(base_report.metadata.pending(), &before_pending);
    assert_eq!(
        transaction
            .sidecar(&provider)
            .module
            .executable
            .borrow_analysis
            .metadata
            .pending(),
        &sidecar_pending,
    );

    // Equal redelivery keeps the same custody and wakes nobody.
    publish_allocation_row(
        &mut base_hir,
        &mut base_report,
        &mut transaction,
        &model,
        &graph,
        &AllocationLayouts::fixture(&base),
        source,
    )
    .expect("an unchanged latent descriptor redelivers");
    assert!(Arc::ptr_eq(
        base_hir
            .ordered_call_descriptors
            .get(&target)
            .expect("the descriptor revision survives redelivery"),
        &expected,
    ));
    assert_eq!(base_report.metadata.pending(), &before_pending);
}

#[test]
fn latent_pending_tamper_rejects_resolved_incompatible_layout_atomically() {
    use super::super::commit_staged_allocation;
    use crate::compiler_frontend::analysis::borrow_checker::{
        check_borrows_with_projection_for_test, seed_call_summaries,
    };
    use crate::compiler_frontend::module_compilation::generated::transaction::GeneratedRequestEntry;

    let provider = generated_identity("fresh_tampered_provider");
    let (fixture, writer, mut staged, expected, mut pending, hir) = latent_writer(provider.clone());
    // Sparse allocation extraction freezes the descriptor but does not finalize mutation.
    // Stage the independently validated write effects without publishing its Known alias row.
    let mut validated = check_borrows_with_projection_for_test(
        &hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
        &fixture.type_projection(),
    )
    .expect("the writer's executed assignments must validate");
    pending.parameters = validated
        .analysis
        .public_call_summaries
        .remove(&writer)
        .expect("validated writer summary")
        .parameters;
    assert_eq!(
        pending
            .parameters
            .iter()
            .map(|parameter| parameter.mutation)
            .collect::<Vec<_>>(),
        [PublicCallMutationEffect::Writes; 2],
    );
    staged
        .analysis
        .public_call_summaries
        .insert(writer, pending.clone());
    let target = CallTarget::Generated(Box::new(provider.clone()));
    let committed = seed_call_summaries(&hir, &fixture.paths, &fixture.strings).unwrap();
    let declaration = committed.analysis.public_call_summaries[&writer].clone();
    assert!(matches!(
        declaration.return_alias,
        FunctionReturnAliasSummary::Pending
    ));
    assert!(
        crate::compiler_frontend::public_call_summary::validate_call_effect_transition(
            &declaration,
            &pending,
        )
        .unwrap(),
        "the staged Pending root has a real effect widening"
    );
    assert!(committed.metadata.ordered_descriptor(writer).is_none());

    let mut base = PreparedHirFixture::new(FRESH_SOURCE);
    let (matching, _) = receiver_formals(&mut base);
    let mut base_hir = base.hir.hir_module.clone();
    let mut base_report = seed_call_summaries(&base_hir, &base.paths, &base.strings).unwrap();
    base_hir
        .ordered_formal_abis
        .insert(target.clone(), matching);
    base_hir
        .generated_call_summaries
        .insert(provider.clone(), declaration.clone());

    // The last latent receiver retains OtherHolder as the target formal, but also owns a
    // compatible Holder decoy. An environment scan would find that decoy and admit the batch.
    let bad_identity = generated_identity("zz_last_fresh_receiver");
    let mut bad = PreparedHirFixture::new(FRESH_SOURCE);
    let (decoy, incompatible) = receiver_formals(&mut bad);
    assert_ne!(decoy, incompatible);
    let mut bad_hir = bad.hir.hir_module.clone();
    let bad_function = bad_hir.start_function.unwrap();
    bad_hir
        .ordered_formal_abis
        .insert(target.clone(), incompatible);
    bad_hir
        .generated_call_summaries
        .insert(provider.clone(), declaration.clone());
    bad_hir
        .function_ids_by_generated
        .insert(bad_identity.clone(), bad_function);
    let bad_report = seed_call_summaries(&bad_hir, &bad.paths, &bad.strings).unwrap();
    let snapshot = |hir: &HirModule, report: &BorrowCheckReport| {
        (
            hir.imported_call_summaries.clone(),
            hir.module_private_call_summaries.clone(),
            hir.generated_call_summaries.clone(),
            hir.ordered_call_descriptors.clone(),
            hir.ordered_formal_abis.clone(),
            hir.call_result_contracts.clone(),
            report.analysis.public_call_summaries.clone(),
            report.metadata.pending().clone(),
        )
    };
    let before_base = snapshot(&base_hir, &base_report);
    let before_provider = snapshot(&hir, &committed);
    let before_bad = snapshot(&bad_hir, &bad_report);

    let published = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(published.view());
    let request = transaction.register_requests([GeneratedRequestFacts {
        identity: provider.clone(),
        display_name: "fresh writer".to_owned(),
        call_span: None,
    }])[0];
    let bad_request = transaction.register_requests([GeneratedRequestFacts {
        identity: bad_identity.clone(),
        display_name: "last latent receiver".to_owned(),
        call_span: None,
    }])[0];
    let waiting = transaction.register_requests([GeneratedRequestFacts {
        identity: generated_identity("waiting"),
        display_name: "untouched queued request".to_owned(),
        call_span: None,
    }])[0];
    assert_eq!(
        transaction.enter(request),
        GeneratedRequestEntry::Materialise
    );
    let mut sidecar = test_sidecar(provider.clone(), declaration.clone());
    sidecar.module.executable.hir = hir;
    sidecar.module.executable.type_environment = fixture.hir.type_environment.clone();
    sidecar.module.executable.borrow_analysis = committed;
    transaction.complete(request, declaration.clone(), sidecar, Default::default());
    assert_eq!(
        transaction.enter(bad_request),
        GeneratedRequestEntry::Materialise
    );
    let mut bad_sidecar = test_sidecar(bad_identity.clone(), declaration.clone());
    bad_sidecar.module.executable.hir = bad_hir;
    bad_sidecar.module.executable.type_environment = bad.hir.type_environment.clone();
    bad_sidecar.module.executable.borrow_analysis = bad_report;
    transaction.complete(
        bad_request,
        declaration.clone(),
        bad_sidecar,
        Default::default(),
    );
    let completed_before: Vec<_> = transaction
        .completed_link_facts()
        .map(|(identity, _)| identity.clone())
        .collect();

    let links = HirModuleLinkFacts::default();
    let model = ConvergenceModel::from_link_facts(&links, transaction.completed_link_facts());
    let graph = AllocationGraph::new(&base_hir, &links, &transaction, &model);
    let owner = model
        .node_id(&ConvergenceNode::Generated(Box::new(provider.clone())))
        .unwrap();
    assert_eq!(
        model.node(model.all_node_ids().last().unwrap()),
        Some(&ConvergenceNode::Generated(Box::new(bad_identity.clone()))),
    );
    assert_eq!(graph.inputs(AllocationFunction(owner, writer)).count(), 0);
    let layouts = AllocationLayouts::fixture(&base);
    let error = commit_staged_allocation(
        &mut base_hir,
        &mut base_report,
        &mut transaction,
        &model,
        &graph,
        &layouts,
        owner,
        staged.clone(),
        &[(writer, false)],
    )
    .expect_err("the last mirror must reject even though its compatible decoy is interned");
    assert!(
        error
            .message
            .contains("ordered mirror parameter declaration layout"),
        "{error:?}"
    );

    assert_eq!(snapshot(&base_hir, &base_report), before_base);
    let writer_sidecar = &transaction.sidecar(&provider).module.executable;
    assert_eq!(
        snapshot(&writer_sidecar.hir, &writer_sidecar.borrow_analysis),
        before_provider
    );
    let bad_sidecar = &transaction.sidecar(&bad_identity).module.executable;
    assert_eq!(
        snapshot(&bad_sidecar.hir, &bad_sidecar.borrow_analysis),
        before_bad
    );
    assert!(transaction.ordered_descriptor(&provider).is_none());
    assert_eq!(transaction.summary(&provider), Some(&declaration));
    assert_eq!(transaction.summary(&bad_identity), Some(&declaration));
    assert_eq!(
        transaction
            .completed_link_facts()
            .map(|(identity, _)| identity.clone())
            .collect::<Vec<_>>(),
        completed_before
    );
    assert_eq!(transaction.enter(request), GeneratedRequestEntry::Complete);
    assert_eq!(
        transaction.enter(bad_request),
        GeneratedRequestEntry::Complete
    );
    assert_eq!(
        transaction.enter(waiting),
        GeneratedRequestEntry::Materialise
    );

    // Changing only the last receiver's formal admits the staged widening and both mirrors.
    transaction
        .sidecar_mut(&bad_identity)
        .module
        .executable
        .hir
        .ordered_formal_abis
        .insert(target.clone(), decoy);
    commit_staged_allocation(
        &mut base_hir,
        &mut base_report,
        &mut transaction,
        &model,
        &graph,
        &layouts,
        owner,
        staged,
        &[(writer, false)],
    )
    .expect("every ordered mirror now has the exact declaration");
    assert_eq!(transaction.summary(&provider), Some(&pending));
    assert!(Arc::ptr_eq(
        &base_hir.ordered_call_descriptors[&target],
        &expected
    ));
    let bad_sidecar = &transaction.sidecar(&bad_identity).module.executable;
    assert!(Arc::ptr_eq(
        &bad_sidecar.hir.ordered_call_descriptors[&target],
        &expected
    ));
    assert_eq!(base_report.metadata.pending(), &before_base.7);
    assert_eq!(
        bad_sidecar.borrow_analysis.metadata.pending(),
        &before_bad.7
    );
}

#[test]
fn committed_fresh_reuse_binds_the_latent_formal_not_its_compatible_decoy() {
    use super::super::super::install_convergence_summaries_with_ordered;
    use super::super::CommittedInputLayouts;

    let provider = generated_identity("committed_fresh_provider");
    let (fixture, writer, report, expected, pending, mut hir) = latent_writer(provider.clone());
    let summary = report.analysis.public_call_summaries[&writer].clone();
    assert!(summary.return_alias.facts().is_some());
    hir.expressions.freeze();
    let mut sidecar = test_sidecar(provider.clone(), summary.clone());
    sidecar.module.executable.hir = hir;
    sidecar.module.executable.type_environment = fixture.hir.type_environment.clone();
    sidecar.module.executable.borrow_analysis = report;
    let known = PublishedBoundary::with_sidecar(provider.clone(), summary.clone(), sidecar);

    let mut receiver = PreparedHirFixture::new(FRESH_SOURCE);
    let (matching, incompatible) = receiver_formals(&mut receiver);
    let target = CallTarget::Generated(Box::new(provider.clone()));
    let mut hir = receiver.hir.hir_module.clone();
    hir.generated_call_summaries
        .insert(provider.clone(), pending.clone());
    hir.ordered_formal_abis.insert(target.clone(), incompatible);
    let layouts = || CommittedInputLayouts {
        known: known.view(),
        types: &receiver.hir.type_environment,
        base_projection: None,
        registry: &receiver.packages,
    };
    let generated = [(provider.clone(), summary.clone())];
    let ordered = [(target.clone(), expected.clone())].into_iter().collect();
    let install = |hir: &mut HirModule| {
        install_convergence_summaries_with_ordered(
            hir,
            &generated,
            &[],
            &[],
            &ordered,
            Some(layouts()),
        )
    };
    for _ in 0..2 {
        let error = install(&mut hir)
            .expect_err("wrong retained formal cannot reuse a committed descriptor");
        assert!(
            error
                .message
                .contains("ordered mirror parameter declaration layout"),
            "{error:?}"
        );
        assert_eq!(hir.generated_call_summaries[&provider], pending);
        assert!(hir.ordered_call_descriptors.is_empty());
        assert!(hir.call_result_contracts.is_empty());
    }
    hir.ordered_formal_abis.insert(target.clone(), matching);
    for _ in 0..2 {
        install(&mut hir).expect("matching declarations in separate type domains are reusable");
        assert_eq!(hir.generated_call_summaries[&provider], summary);
        assert!(Arc::ptr_eq(
            &hir.ordered_call_descriptors[&target],
            &expected
        ));
        assert!(hir.call_result_contracts.is_empty());
    }
    assert!(Arc::ptr_eq(
        known
            .view()
            .record(&provider)
            .unwrap()
            .ordered_descriptor()
            .unwrap(),
        &expected
    ));
}

#[test]
fn cold_fixed_private_method_binds_its_materialised_receiver_formal() {
    use crate::compiler_frontend::ast::AstBuildResult;
    use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
    use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
    use crate::compiler_frontend::hir::hir_builder::lower_module;
    use crate::compiler_frontend::module_compilation::ProviderMaterialisationRegistry;
    use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
    use crate::compiler_frontend::semantic_identity::{
        ModuleRootRole, StableModuleOriginIdentity, StablePackageIdentity,
    };
    use crate::compiler_frontend::tests::parse_support::parse_single_file_ast_build_result;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    let source = format!(
        "{FRESH_SOURCE}\n{}",
        r#"
update_boxes {this ~Holder, b ~Holder :
    ~this.f = Box(1)
    ~b.g = OtherBox(2)
    ~this.g = OtherBox(3)
    ~b.f = Box(4)
}
relay type T {value T, a ~Holder, b ~Holder, decoy OtherHolder :
    ~a.update_boxes(~b)
}
"#
    );
    let fixture = PreparedHirFixture::new(&source);
    let method = fixture_function(&fixture, "update_boxes");
    let other_holder = fixture
        .hir
        .ordered_defining_abi(fixture_function(&fixture, "other_writer"))
        .unwrap()
        .parameter(0)
        .unwrap();
    let other_identity = fixture
        .hir
        .type_environment
        .canonical_identity_for_type_id(other_holder)
        .unwrap()
        .clone();

    let (build, paths, mut strings) = parse_single_file_ast_build_result(&source).unwrap();
    let AstBuildResult {
        ast,
        materialisation_context,
        module_resources,
        ..
    } = build;
    let mut declaring = materialisation_context.unwrap();
    let empty_resources = ModuleResourceTable::new();
    let resources = module_resources.as_ref().map(|cell| cell.borrow());
    let resources = resources.as_deref().unwrap_or(&empty_resources);
    let origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("prepared-hir-fixture"),
        "main".to_owned(),
        ModuleRootRole::Normal,
    );
    let (method_path, method_origin) = declaring
        .install_concrete_executable_contracts(
            &ast.const_values,
            &origin,
            &Default::default(),
            &Default::default(),
            resources,
            &paths,
        )
        .unwrap()
        .into_iter()
        .find(|(_, identity)| identity.defining_name() == "update_boxes")
        .expect("the private receiver method has a stable declaration");
    let generic_origin = declaring
        .context()
        .generic_function_templates()
        .values()
        .find_map(|template| template.declaration_identity.clone())
        .expect("the concrete request names the generic relay's declaration");
    let generated = GeneratedFunctionIdentity::new(
        generic_origin,
        Box::new([identity(CanonicalBuiltinType::FixedScalar(
            FixedScalar::I32,
        ))]),
        Box::new([]),
    );

    let mut defining_hir = fixture.hir.hir_module.clone();
    defining_hir
        .function_ids_by_private_origin
        .insert(method_origin.clone(), method);
    let report = cold_fixture_metadata(&fixture, &defining_hir);
    let descriptor = report
        .metadata
        .ordered_descriptor(method)
        .expect("the private method authors fresh allocation authority");
    assert!(descriptor.has_fresh());
    let summary = &report.analysis.public_call_summaries[&method];
    assert!(summary.return_alias.facts().is_some());
    let mut preparation = declaring
        .detach(&ast.const_values, &[], &[], resources, &paths)
        .unwrap();
    preparation.update_callable_summary(&method_path, summary, Some(descriptor));

    let preparation = preparation.context();
    let providers = ProviderMaterialisationRegistry::default();
    let mut paths = paths.fork_source().fork_for_module();
    let target = CallTarget::ModulePrivate(method_origin.clone());
    for tamper in [false, true] {
        let mut materialised = preparation
            .materialise_ast(
                &generated,
                preparation,
                None,
                &mut strings,
                &mut paths,
                &providers,
                #[cfg(feature = "timers")]
                None,
            )
            .expect("the relay rematerialises its fixed private method")
            .build_result;
        let contract = materialised
            .ast
            .imported_functions_by_local_path
            .values_mut()
            .find(|contract| {
                matches!(&contract.target, SourceFunctionTarget::ModulePrivate { identity, .. }
                    if identity == &method_origin)
            })
            .expect("the cold method is independently projected");
        assert_eq!(contract.summary, *summary);
        assert!(Arc::ptr_eq(
            contract.ordered_descriptor.as_ref().unwrap(),
            descriptor
        ));
        let formal = contract
            .function_type_id
            .expect("materialised signature owns the ABI");
        let types = &mut materialised.ast.type_environment;
        let Some(TypeDefinition::Function(signature)) = types.get(formal) else {
            panic!("retained ABI must be a function type");
        };
        let wrong = types
            .type_id_for_canonical_identity(&other_identity)
            .expect("the other nominal is independently retained by the relay signature");
        assert_ne!(signature.parameters[0].type_id, wrong);
        if tamper {
            // Keep the valid Holder type and the executable actuals present: neither is the
            // private target's formal after this change.
            contract.function_type_id = Some(intern_fixture_formals(types, wrong));
        }
        let lowered = lower_module(
            materialised.ast,
            &mut strings,
            &mut paths,
            Default::default(),
            materialised.module_resources,
            Default::default(),
            &preparation.external_package_registry,
        );
        if tamper {
            let Err(error) = lowered else {
                panic!("cold intake accepted an incompatible formal");
            };
            assert!(format!("{error:?}").contains("incompatible ordered fresh allocation layout"));
        } else {
            let lowered = lowered.expect("the fixed method installs with its exact declared ABI");
            let hir = &lowered.hir_module;
            assert_eq!(hir.ordered_formal_abis[&target], formal);
            assert_eq!(hir.module_private_call_summaries[&method_origin], *summary);
            assert!(Arc::ptr_eq(
                &hir.ordered_call_descriptors[&target],
                descriptor
            ));
        }
    }
}
