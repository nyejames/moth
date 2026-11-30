use super::super::public_call_summary::{
    CallAllocationAdmission, CallEndpoint, CallField, CallFieldHir, CallParameterPath,
    CallResultPath, FunctionReturnAliasSummary, PublicCallMutationEffect,
    PublicCallParameterAccess, PublicCallParameterSummary, PublicCallSummary,
    PublicCallSummaryTransition, same_typed_allocation_transfer_as,
    validate_call_allocation_transition, validate_public_call_summary_transition,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::definitions::{FieldDefinition, StructTypeDefinition};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::NominalTypeId;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::hir::ids::{FieldId, StructId};
use crate::compiler_frontend::hir::structs::{HirField, HirStruct};
use crate::compiler_frontend::public_interface::{
    ConcreteCallSummaryRecord, LocalPublicInterface, PublicCallableReturnContract,
    PublicDeclarationRecord, PublicDeclarationSemantics, PublicFunctionCategory,
    PublicFunctionSemantics, PublicInterfaceDraft, PublicParameterContract,
    PublicParameterTypeSlot, PublicSemanticInterface, SourceProviderDependencySet,
};
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, OriginDeclarationId, OriginFunctionId, OriginTypeCategory, OriginTypeId,
    StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::symbols::path_interner::PathId;
use std::sync::Arc;

use super::super::public_call_summary::typed::{
    BindingPost, CellPort, CellPost, Coverage, Derivation, EntryPort, ExportPort, FamilyPort,
    FamilyPost, ObjectRef, Occurrence, OpaqueClause, OpaqueDestination, OpaqueSource,
    OpaqueSources, OutputPort, PathAccess, Permission, PermissionRequirement, PermissionTarget,
    PortId, Post, ReachBound, ReachKind, ReceiverDependency, RetainedRoute, ScalarSource,
    ScalarSourceBound, SupportId, TypedCallAllocationFacts, ValueRef, ValueSource,
    declaration::{AllocationDeclaration, BoundaryComponent, BoundaryWitness, EntryObservations},
    guard::{Guard, GuardFacts, IdentityKind, Predicate, ProjectionCongruence, Role},
    lane::{Component, Lane, Product},
    validation::Shape,
};

fn scalar(source: ScalarSource) -> ValueRef {
    ValueRef {
        source: ValueSource::Scalar(source),
        access: PathAccess {
            restriction: None,
            derived_from: None,
        },
        dependencies: vec![],
    }
}

fn binary_effect(index: u32) -> Post {
    Post {
        cells: vec![(
            CellPort::Terminal(PortId(index)),
            CellPost::Replace(vec![Some(scalar(ScalarSource::Independent))]),
        )],
        ..Post::default()
    }
}

fn collecting_product(worlds: u8) -> Lane {
    if worlds == 0 {
        return Lane::Bottom;
    }
    let components = (0..2)
        .map(|index| Component {
            support: SupportId(index),
            alternatives: (0..4)
                .filter(|world| worlds & (1 << world) != 0)
                .map(|world| {
                    if world & (1 << index) == 0 {
                        Post::default()
                    } else {
                        binary_effect(index)
                    }
                })
                .collect(),
        })
        .collect();
    Lane::Returning(Product::new(components).unwrap())
}

#[test]
fn typed_product_normalisation_is_closed_under_incremental_delivery() {
    for left in 0..16 {
        for right in 0..16 {
            let expected = collecting_product(left | right);
            assert_eq!(
                collecting_product(left).union(&collecting_product(right)),
                expected
            );
            assert_eq!(
                collecting_product(right).union(&collecting_product(left)),
                expected
            );
            for cut in 0..=4 {
                let low = (1 << cut) - 1;
                assert_eq!(
                    collecting_product(left & low)
                        .union(&collecting_product(right))
                        .union(&collecting_product(left & !low)),
                    expected
                );
            }
        }
    }
    let independent = Product::new(
        (0..24)
            .map(|index| Component {
                support: SupportId(index),
                alternatives: vec![Post::default(), binary_effect(index)],
            })
            .collect(),
    )
    .unwrap();
    assert_eq!(
        independent
            .components()
            .iter()
            .map(|component| component.alternatives.len())
            .sum::<usize>(),
        48
    );
}

#[test]
fn typed_guard_rejects_inconsistent_equations_and_keeps_broad_preserve() {
    let equal = |a, b| Predicate::Equal(IdentityKind::Allocation, PortId(a), PortId(b));
    let ab = equal(0, 1);
    let ac = equal(0, 2);
    let bc = equal(1, 2);
    assert!(Guard::new([(ab, true), (bc, true), (ac, false)]).is_none());
    assert!(
        Guard::new([
            (Predicate::Role(PortId(0), Role::WholeAlias), true),
            (Predicate::Role(PortId(0), Role::ProjectedAlias), true),
        ])
        .is_none()
    );

    let written = Product::new(vec![Component {
        support: SupportId(0),
        alternatives: vec![binary_effect(0)],
    }])
    .unwrap();
    let effect = Lane::guarded(Guard::new([(ab, true)]).unwrap(), written);
    let preserve = Lane::Returning(Product::default());
    let joined = preserve.union(&effect);
    assert_eq!(joined, effect.union(&preserve));
    assert_eq!(joined.for_presentation(|_| false), Some(Product::default()));
    assert_eq!(
        joined.for_presentation(|_| true).unwrap().components()[0].alternatives,
        [Post::default(), binary_effect(0)]
    );
}

#[test]
fn typed_shape_requires_explicit_scalar_results_and_monotone_executed_facts() {
    let ports = [EntryPort::Value {
        parameter: 0,
        path: Box::new([]),
    }];
    let shape = Shape {
        parameters: &[PublicCallParameterAccess::Shared],
        ports: &ports,
        support_count: 1,
        success_slots: Some(1),
        error_slot: false,
    };
    let returning = |source| TypedCallAllocationFacts {
        ports: ports.to_vec(),
        support_count: 1,
        success: Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![Post {
                    results: vec![(0, scalar(source))],
                    ..Post::default()
                }],
            }])
            .unwrap(),
        ),
        ..TypedCallAllocationFacts::default()
    };
    let input = returning(ScalarSource::EntryValue(PortId(0)));
    let independent = returning(ScalarSource::Independent);
    let both = TypedCallAllocationFacts {
        success: input.success.union(&independent.success),
        may_retain: vec![0],
        ..input.clone()
    };
    assert!(input.validate(&shape).is_ok());
    assert!(both.validate(&shape).is_ok());
    assert!(both.contains_transfer(&input));
    assert!(!input.contains_transfer(&both));
    assert!(
        returning(ScalarSource::EntryValue(PortId(1)))
            .validate(&shape)
            .is_err()
    );
    assert!(
        returning(ScalarSource::Unresolved(ScalarSourceBound::Values(vec![])))
            .validate(&shape)
            .is_err()
    );
    assert!(
        returning(ScalarSource::Unresolved(ScalarSourceBound::Values(vec![
            PortId(0)
        ])))
        .validate(&shape)
        .is_ok()
    );
    assert!(
        TypedCallAllocationFacts {
            success: Lane::Returning(Product::default()),
            ..TypedCallAllocationFacts::default()
        }
        .validate(&shape)
        .is_err()
    );
}

#[test]
fn typed_retention_only_widening_notifies_callers_without_a_lane() {
    let parameters = &[PublicCallParameterAccess::Mutable];
    let outcomes = Some((None, false));
    let bottom = TypedCallAllocationFacts::default();
    let retaining = TypedCallAllocationFacts {
        may_retain: vec![0],
        ..bottom.clone()
    };
    assert!(same_typed_allocation_transfer_as(None, Some(&bottom)));
    assert!(!same_typed_allocation_transfer_as(None, Some(&retaining)));
    assert!(!same_typed_allocation_transfer_as(
        Some(&bottom),
        Some(&retaining)
    ));
    assert!(same_typed_allocation_transfer_as(
        Some(&retaining),
        Some(&retaining)
    ));
    assert!(retaining.executed_may_retain(0));
    assert!(!retaining.lane(false).can_return());
    assert!(!retaining.lane(true).can_return());
    let pending = allocation_row(parameters, None);
    let bottom = allocation_row(parameters, Some(bottom));
    let retaining = allocation_row(parameters, Some(retaining));
    assert_eq!(
        validate_call_allocation_transition(Some(&bottom), &retaining, outcomes).unwrap(),
        PublicCallSummaryTransition::Widened
    );
    assert!(validate_call_allocation_transition(Some(&retaining), &bottom, outcomes).is_err());
    assert!(validate_call_allocation_transition(Some(&bottom), &pending, outcomes).is_err());
}

#[test]
fn pending_differs_from_nonreturning_call_with_executed_permission() {
    let bottom = TypedCallAllocationFacts {
        ports: vec![EntryPort::Terminal(0)],
        support_count: 1,
        ..Default::default()
    };
    let known = TypedCallAllocationFacts {
        permissions: vec![PermissionRequirement {
            target: PermissionTarget::Cell(PortId(0)),
            guard: Guard::default(),
            prefix: None,
        }],
        ..bottom.clone()
    };
    assert!(!known.success.can_return() && !known.error.can_return());
    assert!(same_typed_allocation_transfer_as(None, Some(&bottom)));
    assert!(!same_typed_allocation_transfer_as(None, Some(&known)));
    let known = allocation_row(&[PublicCallParameterAccess::Mutable], Some(known));
    assert_eq!(
        validate_call_allocation_transition(None, &known, Some((None, false))).unwrap(),
        PublicCallSummaryTransition::Widened
    );
}

#[test]
fn executed_permission_only_widening_is_visible_and_guarded() {
    let slot = Predicate::Role(PortId(0), Role::Slot);
    let terminal = PermissionTarget::Cell(PortId(1));
    let guarded = |truth| PermissionRequirement {
        target: terminal.clone(),
        guard: Guard::new([(slot, truth)]).unwrap(),
        prefix: None,
    };
    let before = TypedCallAllocationFacts {
        ports: vec![EntryPort::Wrapper(0), EntryPort::Terminal(0)],
        support_count: 1,
        success: Lane::Returning(Product::default()),
        permissions: vec![guarded(true)],
        ..Default::default()
    };
    let mut after = before.clone();
    after.permissions.push(guarded(false));
    after.permissions.sort_unstable();
    assert!(!same_typed_allocation_transfer_as(
        Some(&before),
        Some(&after)
    ));
    let unguarded = TypedCallAllocationFacts {
        permissions: vec![PermissionRequirement {
            target: terminal,
            guard: Guard::default(),
            prefix: None,
        }],
        ..before.clone()
    };
    assert!(after.contains_transfer(&unguarded));
    assert!(unguarded.contains_transfer(&after));
    let parameters = &[PublicCallParameterAccess::Mutable];
    let outcomes = Some((Some(0), false));
    let before = allocation_row(parameters, Some(before));
    let after = allocation_row(parameters, Some(after));
    assert_eq!(
        validate_call_allocation_transition(Some(&before), &after, outcomes).unwrap(),
        PublicCallSummaryTransition::Widened
    );
    assert!(validate_call_allocation_transition(Some(&after), &before, outcomes).is_err());
}

#[test]
fn typed_transition_rejects_renumbered_permission_coordinates() {
    let facts = |ports, wrapper, target| TypedCallAllocationFacts {
        ports,
        support_count: 1,
        permissions: vec![PermissionRequirement {
            target: PermissionTarget::Cell(PortId(target)),
            guard: Guard::new([(Predicate::Role(PortId(wrapper), Role::ProjectedAlias), true)])
                .unwrap(),
            prefix: None,
        }],
        ..Default::default()
    };
    let old = facts(vec![EntryPort::Wrapper(0), EntryPort::Terminal(0)], 0, 1);
    let grown = facts(
        vec![
            EntryPort::Immediate(0),
            EntryPort::Wrapper(0),
            EntryPort::Terminal(0),
        ],
        1,
        2,
    );
    let access = &[PublicCallParameterAccess::Mutable];
    let shape = old.shape(access, Some(0), false);
    assert!(old.validate(&shape).is_ok());
    assert!(
        grown
            .validate(&grown.shape(shape.parameters, Some(0), false))
            .is_ok()
    );
    let old = allocation_row(access, Some(old));
    let grown = allocation_row(access, Some(grown));
    assert!(
        validate_call_allocation_transition(Some(&old), &grown, Some((Some(0), false))).is_err()
    );
}

#[test]
fn formerly_coupled_stores_keep_each_guarded_row_on_one_schema() {
    use super::super::public_call_summary::typed::validation::Layout;

    struct SplitLayout;
    impl Layout for SplitLayout {
        type Type = CanonicalBuiltinType;

        fn parameter(&self, index: usize) -> Option<CallEndpoint<Self::Type>> {
            let ty = match index {
                0..=2 => CanonicalBuiltinType::Bool,
                3 => CanonicalBuiltinType::String,
                _ => return None,
            };
            self.stable(&CanonicalTypeIdentity::Builtin(ty))
        }

        fn result(&self, _: bool, _: usize) -> Option<CallEndpoint<Self::Type>> {
            None
        }

        fn child(&self, _: &Self::Type, _: CallField) -> Option<CallEndpoint<Self::Type>> {
            None
        }

        fn stable(&self, ty: &CanonicalTypeIdentity) -> Option<CallEndpoint<Self::Type>> {
            let CanonicalTypeIdentity::Builtin(ty) = ty else {
                return None;
            };
            Some(CallEndpoint {
                ty: *ty,
                allocation: *ty == CanonicalBuiltinType::String,
            })
        }

        fn children(&self, _: &Self::Type, _: &mut dyn FnMut(CallEndpoint<Self::Type>)) {}
    }

    let shape = Shape {
        parameters: &[
            PublicCallParameterAccess::Mutable,
            PublicCallParameterAccess::Mutable,
            PublicCallParameterAccess::Shared,
            PublicCallParameterAccess::Mutable,
        ],
        ports: &[
            EntryPort::Terminal(0),
            EntryPort::Terminal(1),
            EntryPort::Value {
                parameter: 2,
                path: Box::new([]),
            },
            EntryPort::Value {
                parameter: 3,
                path: Box::new([]),
            },
        ],
        support_count: 1,
        success_slots: Some(0),
        error_slot: false,
    };
    let guarded = |truth, alternatives| {
        Lane::guarded(
            Guard::new([(Predicate::Writable(PortId(3)), truth)]).unwrap(),
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives,
            }])
            .unwrap(),
        )
    };
    let mut first = binary_effect(0);
    let mut value = scalar(ScalarSource::EntryValue(PortId(2)));
    value.access.restriction = Some(Permission::ReadOnly);
    value.dependencies = vec![ReceiverDependency::Known(vec![ObjectRef::Entry(PortId(3))])];
    first.cells.push((
        CellPort::Terminal(PortId(1)),
        CellPost::Replace(vec![Some(value.clone())]),
    ));
    let other = binary_effect(1);
    let facts = |yes| TypedCallAllocationFacts {
        ports: shape.ports.to_vec(),
        support_count: shape.support_count,
        success: guarded(false, vec![other.clone()]).union(&guarded(true, yes)),
        ..Default::default()
    };
    let old = facts(vec![first.clone()]);
    let dropped_store = facts(vec![binary_effect(0)]);
    let mut changed_route = first.clone();
    value.dependencies.clear();
    changed_route.cells[1].1 = CellPost::Replace(vec![Some(value)]);
    let changed_route = facts(vec![changed_route]);
    let widened = facts(vec![first, binary_effect(0)]);
    for candidate in [&old, &dropped_store, &changed_route, &widened] {
        candidate.validate_layout(&shape, &SplitLayout).unwrap();
    }
    let outcomes = Some((shape.success_slots, shape.error_slot));
    let old = allocation_row(shape.parameters, Some(old));
    let widened = allocation_row(shape.parameters, Some(widened));
    assert_eq!(
        validate_call_allocation_transition(Some(&old), &widened, outcomes).unwrap(),
        PublicCallSummaryTransition::Widened,
    );
    for candidate in [dropped_store, changed_route] {
        assert!(candidate.success.can_return());
        let candidate = allocation_row(shape.parameters, Some(candidate));
        assert!(validate_call_allocation_transition(Some(&old), &candidate, outcomes).is_err());
    }
}

#[test]
fn formerly_independent_stores_keep_all_four_joint_rows() {
    let shape = Shape {
        parameters: &[PublicCallParameterAccess::Mutable; 2],
        ports: &[EntryPort::Terminal(0), EntryPort::Terminal(1)],
        support_count: 1,
        success_slots: Some(0),
        error_slot: false,
    };
    let neither = Post::default();
    let left = binary_effect(0);
    let right = binary_effect(1);
    let mut both = left.clone();
    both.cells.extend(right.cells.iter().cloned());
    let mut interacting = both.clone();
    interacting.cells[0].1 = CellPost::Replace(vec![None]);
    let facts = |alternatives| TypedCallAllocationFacts {
        ports: shape.ports.to_vec(),
        support_count: shape.support_count,
        success: Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives,
            }])
            .unwrap(),
        ),
        ..Default::default()
    };
    let old = facts(vec![
        neither.clone(),
        left.clone(),
        right.clone(),
        both.clone(),
    ]);
    let diagonal = facts(vec![neither.clone(), both.clone()]);
    let widened = facts(vec![neither, left, right, both, interacting]);
    for candidate in [&old, &diagonal, &widened] {
        candidate.validate(&shape).unwrap();
    }
    let outcomes = Some((shape.success_slots, shape.error_slot));
    let old = allocation_row(shape.parameters, Some(old));
    let widened = allocation_row(shape.parameters, Some(widened));
    let diagonal = allocation_row(shape.parameters, Some(diagonal));
    assert_eq!(
        validate_call_allocation_transition(Some(&old), &widened, outcomes).unwrap(),
        PublicCallSummaryTransition::Widened,
    );
    assert!(validate_call_allocation_transition(Some(&old), &diagonal, outcomes).is_err());
}

#[test]
fn typed_shallow_validation_rejects_an_invalid_edge_before_an_unavailable_provider_path() {
    let module = |name: &str| {
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local(name),
            name.to_owned(),
            ModuleRootRole::Normal,
        )
    };
    let module_origin = module("caller");
    let origin = OriginFunctionId::new_free(module_origin.clone(), "stop".to_owned());
    let provider_type = CanonicalTypeIdentity::SourceNominal(OriginTypeId::new(
        module("provider"),
        "Record".to_owned(),
        OriginTypeCategory::Struct,
    ));
    let shared = PublicCallParameterAccess::Shared;
    let draft = PublicInterfaceDraft {
        module_origin,
        export_bindings: vec![],
        export_diagnostic_provenance: vec![],
        binding_exports: vec![],
        declarations: vec![PublicDeclarationRecord {
            origin: OriginDeclarationId::Function(origin.clone()),
            synthetic_interface_provenance: Default::default(),
            semantics: PublicDeclarationSemantics::Function(PublicFunctionSemantics {
                evaluation: CallableEvaluation::Runtime,
                category: PublicFunctionCategory::ConcreteLocal,
                parameters: [
                    CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool),
                    provider_type,
                ]
                .into_iter()
                .map(|type_identity| PublicParameterTypeSlot {
                    name: None,
                    type_identity,
                    access: shared,
                    folded_default: None,
                    contract: PublicParameterContract::Value,
                })
                .collect(),
                return_contract: PublicCallableReturnContract::Never,
            }),
        }],
        reusable_evidence: vec![],
    };
    let close = |ports| {
        PublicSemanticInterface::close_from_local(
            LocalPublicInterface {
                draft: draft.clone(),
                concrete_call_summaries: vec![ConcreteCallSummaryRecord {
                    origin: origin.clone(),
                    summary: summary(
                        vec![parameter(shared, PublicCallMutationEffect::NoWrite); 2],
                        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                            ports,
                            ..Default::default()
                        })),
                    ),
                }],
            },
            &SourceProviderDependencySet::default(),
            &ExternalPackageRegistry::default(),
        )
    };
    let mut ports = vec![
        EntryPort::Value {
            parameter: 0,
            path: Box::new([]),
        },
        EntryPort::Value {
            parameter: 1,
            path: Box::new([CallField::Field(0)]),
        },
    ];
    close(ports.clone()).expect("defer a missing provider layout on its own");
    ports.insert(0, EntryPort::Edge(PortId(1), CallField::Elem));
    let error = close(ports).expect_err("reject the edge whose holder is a scalar");
    assert!(
        error
            .message
            .contains("typed entry port has no declaration endpoint")
    );
}

#[test]
fn typed_layout_checks_scalar_selectors_occurrence_and_reach_bounds() {
    use super::super::canonical_type_identity::{
        CanonicalBuiltinType as Builtin, CanonicalTypeIdentity as Type,
    };
    use super::super::public_call_summary::CallEndpoint;
    use super::super::public_call_summary::typed::{
        FamilyPort, FamilyPost, Occurrence, validation::Layout,
    };
    let boolean = || Type::Builtin(Builtin::Bool);
    let string = || Type::Builtin(Builtin::String);
    struct FixtureLayout(Type, std::cell::Cell<usize>);
    impl Layout for FixtureLayout {
        type Type = Type;
        fn parameter(&self, parameter: usize) -> Option<CallEndpoint<Type>> {
            self.1.set(self.1.get() + 1);
            match parameter {
                0 => self.stable(&self.0),
                1 => self.stable(&Type::Builtin(Builtin::Bool)),
                _ => None,
            }
        }
        fn result(&self, _: bool, _: usize) -> Option<CallEndpoint<Type>> {
            self.stable(&Type::Builtin(Builtin::Bool))
        }
        fn child(&self, ty: &Type, selector: CallField) -> Option<CallEndpoint<Type>> {
            let Type::OrderedMap { key, value } = ty else {
                return None;
            };
            self.stable(match selector {
                CallField::MapKey => key,
                CallField::Elem => value,
                _ => return None,
            })
        }
        fn stable(&self, ty: &Type) -> Option<CallEndpoint<Type>> {
            Some(CallEndpoint {
                ty: ty.clone(),
                allocation: matches!(ty, Type::OrderedMap { .. } | Type::Builtin(Builtin::String)),
            })
        }
        fn children(&self, ty: &Type, visit: &mut dyn FnMut(CallEndpoint<Type>)) {
            for selector in [CallField::MapKey, CallField::Elem] {
                if let Some(child) = self.child(ty, selector) {
                    visit(child);
                }
            }
        }
    }
    let map = Type::OrderedMap {
        key: Box::new(string()),
        value: Box::new(boolean()),
    };
    let layout = FixtureLayout(map, Default::default());
    let path = |fields: &[CallField]| EntryPort::Value {
        parameter: 0,
        path: fields.into(),
    };
    let ports = [
        path(&[]),
        path(&[CallField::Elem]),
        path(&[CallField::MapKey]),
        EntryPort::Wrapper(0),
        EntryPort::Immediate(0),
        EntryPort::Terminal(0),
        EntryPort::Edge(PortId(0), CallField::Elem),
        EntryPort::Wrapper(1),
    ];
    let shape = Shape {
        parameters: &[PublicCallParameterAccess::Mutable; 2],
        ports: &ports,
        support_count: 1,
        success_slots: Some(1),
        error_slot: false,
    };
    let receiver = ObjectRef::Entry(PortId(0));
    let facts = |post| TypedCallAllocationFacts {
        success: Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![post],
            }])
            .unwrap(),
        ),
        ..Default::default()
    };
    let mut post = Post {
        results: vec![(0, scalar(ScalarSource::EntryValue(PortId(1))))],
        coverage: Coverage::Unresolved(vec![OpaqueClause {
            access: Default::default(),
            destination: OpaqueDestination::WritableReach(ReachBound {
                roots: vec![PortId(0)],
                region: ReachKind::EntryStructure,
                types: vec![boolean()],
            }),
            sources: OpaqueSources {
                values: vec![OpaqueSource::Value(PortId(1))],
                ..Default::default()
            },
        }]),
        ..Default::default()
    };
    assert!(facts(post.clone()).validate_layout(&shape, &layout).is_ok());

    let forward_ports = [EntryPort::Edge(PortId(1), CallField::Elem), path(&[])];
    let forward_shape = Shape {
        ports: &forward_ports,
        ..shape
    };
    layout.1.set(0);
    facts(Post {
        coverage: Coverage::Unresolved(vec![OpaqueClause {
            access: Default::default(),
            destination: OpaqueDestination::Location(OutputPort::Result(0)),
            sources: OpaqueSources {
                values: vec![OpaqueSource::Reach(ReachBound {
                    roots: vec![PortId(0)],
                    region: ReachKind::Cell,
                    types: vec![boolean()],
                })],
                loans: vec![ReceiverDependency::Known(vec![ObjectRef::Entry(PortId(1))])],
                ..Default::default()
            },
        }]),
        ..Default::default()
    })
    .validate_layout(&forward_shape, &layout)
    .unwrap();
    assert_eq!(
        layout.1.get(),
        1,
        "the edge and loan share the resolved holder"
    );

    post.results[0].1 = scalar(ScalarSource::EntryValue(PortId(2)));
    assert!(
        facts(post.clone())
            .validate_layout(&shape, &layout)
            .is_err()
    );
    post.results[0].1 = scalar(ScalarSource::Independent);
    let Coverage::Unresolved(clauses) = &mut post.coverage else {
        unreachable!()
    };
    let OpaqueDestination::WritableReach(bound) = &mut clauses[0].destination else {
        unreachable!()
    };
    bound.types = vec![Type::Builtin(Builtin::Char)];
    assert!(
        facts(post.clone())
            .validate_layout(&shape, &layout)
            .is_err()
    );

    let binding = |port| OpaqueDestination::Location(OutputPort::Binding(ObjectRef::Entry(port)));
    let scalar_binding = binding(PortId(7));
    let scalar_source = OpaqueSource::Value(PortId(1));
    let nested_source = OpaqueSource::Reach(ReachBound {
        roots: vec![PortId(0)],
        region: ReachKind::Referent,
        types: vec![boolean()],
    });
    let check_certificate = |destination, sources| {
        facts(Post {
            results: vec![(0, scalar(ScalarSource::Independent))],
            coverage: Coverage::Unresolved(vec![OpaqueClause {
                access: Default::default(),
                destination,
                sources,
            }]),
            ..Default::default()
        })
        .validate_layout(&shape, &layout)
        .is_ok()
    };
    assert!(check_certificate(
        binding(PortId(3)),
        OpaqueSources {
            values: vec![
                OpaqueSource::Value(PortId(2)),
                OpaqueSource::Value(PortId(4)),
                nested_source.clone(),
            ],
            links: vec![PortId(3), PortId(4), PortId(5)],
            ..Default::default()
        },
    ));
    assert!(check_certificate(
        scalar_binding.clone(),
        OpaqueSources {
            values: vec![scalar_source.clone(), nested_source],
            links: vec![PortId(6)],
            // This wrapper carries a dependency despite its different payload type.
            dependencies: vec![OpaqueSource::Value(PortId(3))],
            loans: vec![ReceiverDependency::Known(vec![ObjectRef::Entry(PortId(0))])],
        },
    ));
    for (description, sources) in [
        (
            "wrapper is not a readable value route",
            OpaqueSources {
                values: vec![OpaqueSource::Value(PortId(7))],
                ..Default::default()
            },
        ),
        (
            "value has an unrelated type",
            OpaqueSources {
                values: vec![OpaqueSource::Value(PortId(2))],
                ..Default::default()
            },
        ),
        (
            "value route is not a link",
            OpaqueSources {
                links: vec![PortId(1)],
                ..Default::default()
            },
        ),
        (
            "link has the wrong type",
            OpaqueSources {
                links: vec![PortId(3)],
                ..Default::default()
            },
        ),
        (
            "cell reach cannot descend",
            OpaqueSources {
                values: vec![OpaqueSource::Reach(ReachBound {
                    roots: vec![PortId(5)],
                    region: ReachKind::Cell,
                    types: vec![boolean()],
                })],
                ..Default::default()
            },
        ),
        (
            "referent reach cannot have a scalar root",
            OpaqueSources {
                dependencies: vec![OpaqueSource::Reach(ReachBound {
                    roots: vec![PortId(0), PortId(1)],
                    region: ReachKind::Referent,
                    types: vec![boolean()],
                })],
                ..Default::default()
            },
        ),
        (
            "a direct receiver loan requires an allocation endpoint",
            OpaqueSources {
                loans: vec![ReceiverDependency::Known(vec![ObjectRef::Entry(PortId(1))])],
                ..Default::default()
            },
        ),
    ] {
        assert!(
            !check_certificate(scalar_binding.clone(), sources),
            "{description}"
        );
    }
    let mut types = vec![boolean(), string()];
    types.sort_unstable();
    assert!(!check_certificate(
        OpaqueDestination::WritableReach(ReachBound {
            roots: vec![PortId(0)],
            region: ReachKind::EntryStructure,
            types,
        }),
        OpaqueSources {
            values: vec![scalar_source],
            ..Default::default()
        },
    ));

    post.coverage = Coverage::Complete;
    let family = ObjectRef::RoutedFamily(
        ExportPort::Cell(CallParameterPath {
            index: 0,
            path: vec![CallField::MapKey],
        }),
        string(),
    );
    post.retained = vec![(family.clone(), None)];
    post.families = vec![(
        FamilyPort {
            receiver,
            selector: CallField::MapKey,
        },
        FamilyPost::ReplaceAll(vec![(
            ValueRef {
                source: ValueSource::Allocation(family),
                access: PathAccess {
                    restriction: None,
                    derived_from: None,
                },
                dependencies: Vec::new(),
            },
            Occurrence::AtMostOnce,
        )]),
    )];
    // The member can occur once in this snapshot even if its allocation is a family.
    assert!(facts(post.clone()).validate_layout(&shape, &layout).is_ok());
    let mut invalid = post.clone();
    let unqualified = ObjectRef::RoutedFamily(
        ExportPort::Cell(CallParameterPath {
            index: 0,
            path: Vec::new(),
        }),
        string(),
    );
    invalid.retained[0].0 = unqualified.clone();
    let FamilyPost::ReplaceAll(members) = &mut invalid.families[0].1 else {
        unreachable!()
    };
    members[0].0.source = ValueSource::Allocation(unqualified);
    assert!(facts(invalid).validate_layout(&shape, &layout).is_err());
    let FamilyPost::ReplaceAll(members) = &mut post.families[0].1 else {
        unreachable!()
    };
    members[0].1 = Occurrence::MaybeMany;
    assert!(facts(post).validate_layout(&shape, &layout).is_ok());
    let wrong_selector = Post {
        results: vec![(0, scalar(ScalarSource::Independent))],
        families: vec![(
            FamilyPort {
                receiver: ObjectRef::Entry(PortId(0)),
                selector: CallField::MapKey,
            },
            FamilyPost::ReplaceAll(vec![(
                scalar(ScalarSource::Independent),
                Occurrence::AtMostOnce,
            )]),
        )],
        ..Default::default()
    };
    assert!(
        facts(wrong_selector)
            .validate_layout(&shape, &layout)
            .is_err()
    );
}

#[test]
fn typed_unknown_and_preserve_rows_do_not_absorb_each_other() {
    let prefix = binary_effect(0);
    let mut unknown = prefix.clone();
    unknown.coverage = Coverage::Unresolved(vec![OpaqueClause {
        access: Default::default(),
        destination: OpaqueDestination::Location(OutputPort::Cell(CellPort::Terminal(PortId(1)))),
        sources: OpaqueSources::default(),
    }]);
    let lane = |post| {
        Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![post],
            }])
            .unwrap(),
        )
    };
    let preserve = lane(Post::default());
    let known = lane(prefix.clone());
    let incomplete = lane(unknown.clone());
    let joined = preserve.union(&known).union(&incomplete);
    assert_eq!(joined, incomplete.union(&known).union(&preserve));
    assert_eq!(
        joined
            .for_presentation(|_| unreachable!())
            .unwrap()
            .components()[0]
            .alternatives,
        [Post::default(), prefix, unknown],
    );
}

#[test]
fn typed_exact_transition_preserves_each_opaque_source_certificate() {
    let ports = [
        EntryPort::Terminal(0),
        EntryPort::Immediate(1),
        EntryPort::Value {
            parameter: 2,
            path: Box::new([]),
        },
    ];
    let shape = Shape {
        parameters: &[
            PublicCallParameterAccess::Mutable,
            PublicCallParameterAccess::Shared,
            PublicCallParameterAccess::Shared,
        ],
        ports: &ports,
        support_count: 1,
        success_slots: Some(0),
        error_slot: false,
    };
    let clause = |port| OpaqueClause {
        access: Default::default(),
        destination: OpaqueDestination::Location(OutputPort::Cell(CellPort::Terminal(PortId(0)))),
        sources: OpaqueSources {
            values: vec![OpaqueSource::Value(port)],
            ..Default::default()
        },
    };
    let first = clause(PortId(1));
    let second = clause(PortId(2));
    let old_post = Post {
        coverage: Coverage::Unresolved(vec![first.clone(), second.clone()]),
        ..Default::default()
    };
    let mut visited = Vec::new();
    old_post.visit_entry_ports(false, &mut |port| visited.push(port));
    assert_eq!(visited, [PortId(1), PortId(2)]);
    let post = |clauses| Post {
        coverage: Coverage::Unresolved(clauses),
        ..Default::default()
    };
    let facts = |alternatives| TypedCallAllocationFacts {
        ports: ports.to_vec(),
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
    let missing_post = post(vec![first.clone()]);
    let before = facts(vec![old_post.clone()]);
    let missing = facts(vec![missing_post.clone()]);
    let widened = facts(vec![old_post, missing_post]);
    for candidate in [&before, &missing, &widened] {
        assert!(candidate.validate(&shape).is_ok());
    }
    let outcomes = Some((shape.success_slots, shape.error_slot));
    let before = allocation_row(shape.parameters, Some(before));
    let missing = allocation_row(shape.parameters, Some(missing));
    let widened = allocation_row(shape.parameters, Some(widened));
    assert!(validate_call_allocation_transition(Some(&before), &missing, outcomes).is_err());
    assert_eq!(
        validate_call_allocation_transition(Some(&before), &widened, outcomes).unwrap(),
        PublicCallSummaryTransition::Widened,
    );
    for clauses in [vec![second, first.clone()], vec![first.clone(), first]] {
        assert!(facts(vec![post(clauses)]).validate(&shape).is_err());
    }

    // Even an equivalent remapping cannot replace a row within its structural epoch.
    let remapped_clause = |port| OpaqueClause {
        access: Default::default(),
        destination: OpaqueDestination::Location(OutputPort::Cell(CellPort::Terminal(PortId(1)))),
        ..clause(port)
    };
    let grown = TypedCallAllocationFacts {
        ports: vec![
            ports[2].clone(),
            ports[0].clone(),
            EntryPort::Wrapper(0),
            ports[1].clone(),
        ],
        ..facts(vec![post(vec![
            remapped_clause(PortId(0)),
            remapped_clause(PortId(3)),
        ])])
    };
    assert!(
        grown
            .validate(&grown.shape(shape.parameters, shape.success_slots, shape.error_slot))
            .is_ok()
    );
    let grown = allocation_row(shape.parameters, Some(grown));
    assert!(validate_call_allocation_transition(Some(&before), &grown, outcomes).is_err());
}

#[test]
fn typed_guard_role_partitions_have_the_same_normal_form() {
    let port = PortId(0);
    let lane = |role, truth| {
        Lane::guarded(
            Guard::new([(Predicate::Role(port, role), truth)]).unwrap(),
            Product::default(),
        )
    };
    let not_slot = lane(Role::Slot, false);
    let whole = lane(Role::WholeAlias, true);
    let projected = lane(Role::ProjectedAlias, true);
    assert_eq!(not_slot, whole.union(&projected));
    assert_eq!(not_slot, projected.union(&whole));
    let shape = Shape {
        parameters: &[PublicCallParameterAccess::Mutable],
        ports: &[EntryPort::Wrapper(0)],
        support_count: 0,
        success_slots: Some(0),
        error_slot: false,
    };
    let facts = |success| TypedCallAllocationFacts {
        success,
        ports: shape.ports.to_vec(),
        ..TypedCallAllocationFacts::default()
    };
    let broad = facts(not_slot);
    let partitioned = facts(whole.union(&projected));
    assert!(broad.validate(&shape).is_ok());
    assert!(partitioned.validate(&shape).is_ok());
    assert!(partitioned.contains_transfer(&broad));
}

#[test]
fn typed_equality_guard_partitions_have_the_same_normal_form() {
    let equal = |a, b| Predicate::Equal(IdentityKind::Cell, PortId(a), PortId(b));
    let ab = equal(0, 1);
    let bc = equal(1, 2);
    let lane = |literals| Lane::guarded(Guard::new(literals).unwrap(), Product::default());
    let direct = lane(vec![(bc, true)]);
    let equal = lane(vec![(ab, true), (bc, true)]);
    let distinct = lane(vec![(ab, false), (bc, true)]);
    assert_eq!(direct, equal.union(&distinct));
    assert_eq!(direct, distinct.union(&equal));
    assert_ne!(direct, equal);
    assert_ne!(direct, distinct);
}

fn reach_arm(predicate: Predicate, truth: bool) -> Lane {
    Lane::guarded(
        Guard::new([(predicate, truth)]).unwrap(),
        Product::default(),
    )
}

#[test]
fn typed_guard_only_walk_matches_product_paths_without_joining_factors() {
    let a = Predicate::Writable(PortId(2));
    let b = Predicate::Writable(PortId(3));
    let factor = |predicate, support| {
        Lane::guarded(
            Guard::new([(predicate, true)]).unwrap(),
            Product::new(vec![Component {
                support: SupportId(support),
                alternatives: vec![binary_effect(support)],
            }])
            .unwrap(),
        )
    };
    let left = factor(a, 0);
    let right = factor(b, 1);
    let prefix = left.append_reach(right.clone());
    let congruence = ProjectionCongruence::default();
    let observe = |test| Ok::<_, &str>((test == b).then_some(true));
    let mut paths = Vec::new();
    Lane::visit_compatible_guards(&congruence, [&left, &right], observe, |path| {
        paths.push(path.to_vec());
        Ok(())
    })
    .unwrap();
    assert_eq!(paths, [vec![(a, true), (b, true)]]);

    for (lane, expected) in [(&left, 1), (&prefix, 2)] {
        lane.visit_compatible(&congruence, observe, |path, product| {
            assert_eq!(path, &paths[0][..expected]);
            assert_eq!(product.components().len(), expected);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            Lane::visit_compatible_guards(&congruence, [lane], observe, |path| {
                assert_eq!(path, &paths[0][..expected]);
                Err("early stop")
            }),
            Err("early stop"),
        );
    }
    assert_eq!(
        Lane::visit_compatible_guards(
            &congruence,
            [&prefix],
            |_| Err("cannot observe"),
            |_| Ok(())
        ),
        Err("cannot observe"),
    );
    let mut ports = Vec::new();
    prefix.visit_entry_ports(|port| ports.push(port));
    ports.sort_unstable();
    assert_eq!(ports, [PortId(0), PortId(1), PortId(2), PortId(3)]);
}

#[test]
fn typed_factored_supports_keep_interleaved_two_arm_gates_compact() {
    const WIDTH: usize = 12;
    use super::super::public_call_summary::typed::validation::Layout;

    struct GateLayout;

    impl Layout for GateLayout {
        type Type = bool;

        fn parameter(&self, index: usize) -> Option<CallEndpoint<Self::Type>> {
            (index < 3 * WIDTH).then_some(CallEndpoint {
                ty: true,
                allocation: true,
            })
        }

        fn result(&self, error: bool, slot: usize) -> Option<CallEndpoint<Self::Type>> {
            (!error && slot < WIDTH).then_some(CallEndpoint {
                ty: false,
                allocation: false,
            })
        }

        fn child(&self, _: &Self::Type, _: CallField) -> Option<CallEndpoint<Self::Type>> {
            None
        }

        fn stable(&self, _: &CanonicalTypeIdentity) -> Option<CallEndpoint<Self::Type>> {
            None
        }

        fn children(&self, _: &Self::Type, _: &mut dyn FnMut(CallEndpoint<Self::Type>)) {}
    }

    let predicate = |gate, arm| {
        Predicate::Equal(
            IdentityKind::Allocation,
            PortId(gate),
            PortId(gate + arm * WIDTH as u32),
        )
    };
    let factors: Vec<_> = (0..WIDTH)
        .map(|gate| {
            let product = Product::new(vec![Component {
                support: SupportId(gate as u32),
                alternatives: vec![Post {
                    results: vec![(gate, scalar(ScalarSource::Independent))],
                    ..Post::default()
                }],
            }])
            .unwrap();
            let arm = |arm| {
                Lane::guarded(
                    Guard::new([(predicate(gate as u32, arm), true)]).unwrap(),
                    product.clone(),
                )
            };
            arm(1).union(&arm(2))
        })
        .collect();
    let success = Lane::compose_supports(vec![
        Lane::compose_supports(factors[..WIDTH / 2].to_vec()),
        Lane::Returning(Product::default()),
        Lane::compose_supports(factors[WIDTH / 2..].to_vec()),
    ]);
    assert_eq!(success.factors(), factors.as_slice());
    assert_eq!(success.decision_count(), 2 * WIDTH);
    let row = success
        .for_presentation(
            |test| matches!(test, Predicate::Equal(_, a, b) if b.0 - a.0 == WIDTH as u32),
        )
        .unwrap();
    assert_eq!(row.components().len(), WIDTH);
    assert!(success.for_presentation(|_| false).is_none());
    let selected = 3;
    assert_eq!(
        success.project_components(&[SupportId(selected)], |test| {
            test == predicate(selected, 1) || test == predicate(selected, 2)
        }),
        Some(factors[selected as usize].clone())
    );

    let facts = TypedCallAllocationFacts {
        ports: (0..3 * WIDTH)
            .map(|parameter| EntryPort::Value {
                parameter,
                path: Box::new([]),
            })
            .collect(),
        support_count: WIDTH,
        success,
        ..TypedCallAllocationFacts::default()
    };
    let shape = facts.shape(
        &[PublicCallParameterAccess::Shared; 3 * WIDTH],
        Some(WIDTH),
        false,
    );
    assert!(facts.validate_layout(&shape, &GateLayout).is_ok());
    let missing = TypedCallAllocationFacts {
        success: Lane::compose_supports(factors[..WIDTH - 1].to_vec()),
        ..facts.clone()
    };
    assert!(missing.validate_layout(&shape, &GateLayout).is_err());
}

#[test]
fn typed_factored_containment_aligns_flat_and_merged_guards_without_losing_posts() {
    let write = |port| Predicate::Writable(PortId(port));
    let factor = |index, predicate| {
        Lane::guarded(
            Guard::new([(predicate, true)]).unwrap(),
            Product::new(vec![Component {
                support: SupportId(index),
                alternatives: vec![binary_effect(index)],
            }])
            .unwrap(),
        )
    };
    let a = factor(0, write(3)).union(&factor(0, write(4)));
    let b = factor(1, write(1));
    let c = factor(2, write(2));
    let facts = |success| TypedCallAllocationFacts {
        ports: (0..5).map(EntryPort::Terminal).collect(),
        support_count: 3,
        success,
        ..TypedCallAllocationFacts::default()
    };
    let split = facts(Lane::compose_supports(vec![
        a.clone(),
        b.clone(),
        c.clone(),
    ]));
    let merged = facts(Lane::compose_supports(vec![
        Lane::compose_joint(&[&c, &a]),
        b.clone(),
    ]));
    let flat = facts(Lane::compose_joint(&[&c, &b, &a]));
    let narrow = facts(Lane::compose_supports(vec![
        c.clone(),
        b.clone(),
        factor(0, write(3)),
    ]));
    let mut absent = binary_effect(1);
    absent.cells[0].1 = CellPost::Replace(vec![None]);
    let other_b = Lane::guarded(
        Guard::new([(write(1), true)]).unwrap(),
        Product::new(vec![Component {
            support: SupportId(1),
            alternatives: vec![absent],
        }])
        .unwrap(),
    );
    let changed = facts(Lane::compose_supports(vec![c, a, other_b]));
    let shape = split.shape(&[PublicCallParameterAccess::Mutable; 5], Some(0), false);
    for representation in [&split, &merged, &flat, &narrow, &changed] {
        assert!(representation.validate(&shape).is_ok());
    }
    for representation in [&merged, &flat] {
        assert!(split.contains_transfer(representation));
        assert!(representation.contains_transfer(&split));
    }
    assert!(merged.contains_transfer(&narrow));
    assert!(!narrow.contains_transfer(&flat));
    assert!(!changed.contains_transfer(&flat));
    assert!(!flat.contains_transfer(&changed));

    let effects = Post {
        bindings: vec![(ObjectRef::Entry(PortId(0)), BindingPost::OwnSlot)],
        cells: binary_effect(1).cells,
        families: vec![(
            FamilyPort {
                receiver: ObjectRef::Entry(PortId(2)),
                selector: CallField::Elem,
            },
            FamilyPost::Extend(vec![(
                scalar(ScalarSource::Independent),
                Occurrence::AtMostOnce,
            )]),
        )],
        ..Default::default()
    };
    let as_lane = |alternatives| {
        Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives,
            }])
            .unwrap(),
        )
    };
    let whole = TypedCallAllocationFacts {
        ports: vec![
            EntryPort::Wrapper(0),
            EntryPort::Terminal(1),
            value_ports(3)[2].clone(),
        ],
        support_count: 1,
        success: as_lane(vec![Post::default(), effects.clone()]),
        error: as_lane(vec![Post {
            results: vec![(0, scalar(ScalarSource::Independent))],
            ..Default::default()
        }]),
        permissions: vec![PermissionRequirement {
            target: PermissionTarget::Cell(PortId(1)),
            guard: Guard::default(),
            prefix: None,
        }],
        may_retain: vec![2],
    };
    let as_row = |facts| {
        summary(
            vec![
                parameter(
                    PublicCallParameterAccess::Mutable,
                    PublicCallMutationEffect::NoWrite
                );
                3
            ],
            FunctionReturnAliasSummary::Known(Box::new(facts)),
        )
    };
    let full = as_row(whole.clone());
    let transition = |before: &PublicCallSummary, after: &PublicCallSummary| {
        validate_call_allocation_transition(Some(before), after, Some((Some(0), true)))
    };
    let mut edited = whole.clone();
    edited.success = as_lane(vec![effects.clone()]);
    assert_eq!(
        transition(&as_row(edited), &full).unwrap(),
        PublicCallSummaryTransition::Widened
    );
    for post in [
        Post {
            bindings: vec![],
            ..effects.clone()
        },
        Post {
            cells: vec![],
            ..effects.clone()
        },
        Post {
            families: vec![],
            ..effects
        },
        Post::default(),
    ] {
        let mut narrowed = whole.clone();
        narrowed.success = as_lane(vec![Post::default(), post]);
        let error = transition(&full, &as_row(narrowed)).unwrap_err();
        assert!(
            error.message.contains("postconditions narrowed"),
            "{}",
            error.message
        );
    }
    for narrowed in [
        TypedCallAllocationFacts {
            permissions: vec![],
            ..whole.clone()
        },
        TypedCallAllocationFacts {
            may_retain: vec![],
            ..whole.clone()
        },
        TypedCallAllocationFacts {
            error: Lane::Bottom,
            ..whole
        },
    ] {
        let error = transition(&full, &as_row(narrowed)).unwrap_err();
        assert!(
            error.message.contains("postconditions narrowed"),
            "{}",
            error.message
        );
    }
}

#[test]
fn typed_factored_equality_conflicts_are_jointly_bottom() {
    let equal = |a, b| Predicate::Equal(IdentityKind::Allocation, PortId(a), PortId(b));
    let ab = reach_arm(equal(0, 1), true);
    let bc = reach_arm(equal(1, 2), true);
    let not_ac = reach_arm(equal(0, 2), false);
    let incompatible = Lane::compose_supports(vec![ab, bc, not_ac]);
    assert!(incompatible.factors().iter().all(Lane::can_return));
    assert!(!incompatible.can_return());
    let factors: Vec<_> = incompatible.factors().iter().collect();
    assert_eq!(Lane::compose_joint(&factors), Lane::Bottom);
    Lane::visit_compatible_guards(
        &ProjectionCongruence::default(),
        factors,
        |_| Ok::<_, &str>(None),
        |_| Err("impossible arm"),
    )
    .unwrap();
    let summary = TypedCallAllocationFacts {
        ports: (0..3)
            .map(|parameter| EntryPort::Value {
                parameter,
                path: Box::new([]),
            })
            .collect(),
        success: incompatible,
        ..TypedCallAllocationFacts::default()
    };
    let shape = summary.shape(&[PublicCallParameterAccess::Shared; 3], None, false);
    assert!(summary.validate(&shape).is_ok());
    let bottom = TypedCallAllocationFacts {
        success: Lane::Bottom,
        ..summary.clone()
    };
    assert!(bottom.contains_transfer(&summary));
    let empty_return = TypedCallAllocationFacts {
        success: Lane::Returning(Product::default()),
        ..summary
    };
    assert!(!bottom.contains_transfer(&empty_return));
}

fn named_projection_ports(first: CallField) -> Vec<EntryPort> {
    let last = CallField::Field(1);
    let value = |parameter, path: &[CallField]| EntryPort::Value {
        parameter,
        path: path.into(),
    };
    // Children precede their parents in decision order.
    vec![
        value(0, &[first, last]),
        value(1, &[first, last]),
        value(0, &[first]),
        value(1, &[first]),
        value(0, &[]),
        value(1, &[]),
        EntryPort::Edge(PortId(4), first),
        EntryPort::Edge(PortId(5), first),
        EntryPort::Edge(PortId(2), last),
        EntryPort::Edge(PortId(3), last),
    ]
}

#[test]
fn typed_projection_closure_is_order_independent_and_one_way() {
    let equal = |kind, a, b| Predicate::Equal(kind, PortId(a), PortId(b));
    let allocation = |a, b| equal(IdentityKind::Allocation, a, b);
    let root = allocation(4, 5);
    let child = allocation(2, 3);
    let grandchild = allocation(0, 1);
    let cell = equal(IdentityKind::Cell, 6, 7);
    let grandcell = equal(IdentityKind::Cell, 8, 9);
    let congruence = ProjectionCongruence::new(&named_projection_ports(CallField::Field(0)));
    for path in [[(root, true), (child, true)], [(child, true), (root, true)]] {
        let facts = congruence.close(&path).unwrap();
        for test in [root, child, grandchild, cell, grandcell] {
            assert_eq!(facts.meaning(test), Some(true));
        }
        assert_eq!(
            facts.allocation_members().collect::<Vec<_>>(),
            [
                (PortId(0), PortId(0)),
                (PortId(1), PortId(0)),
                (PortId(2), PortId(2)),
                (PortId(3), PortId(2)),
                (PortId(4), PortId(4)),
                (PortId(5), PortId(4)),
            ],
        );
    }
    for test in [child, grandchild, cell, grandcell] {
        assert!(congruence.close(&[(test, false), (root, true)]).is_none());
        assert!(congruence.close(&[(root, true), (test, false)]).is_none());
    }
    for (test, expected_cell) in [(child, None), (cell, Some(true))] {
        let facts = congruence.close(&[(root, false), (test, true)]).unwrap();
        assert_eq!(facts.meaning(root), Some(false));
        assert_eq!(facts.meaning(child), Some(true));
        assert_eq!(facts.meaning(grandchild), Some(true));
        assert_eq!(facts.meaning(grandcell), Some(true));
        assert_eq!(facts.meaning(cell), expected_cell);
    }
    let guard = Guard::new([(root, true)]).unwrap();
    assert_eq!(guard.literals(), &[(root, true)]);
    assert_eq!(
        congruence
            .close(guard.literals())
            .unwrap()
            .meaning(grandchild),
        Some(true),
    );
}

#[test]
fn typed_projection_closure_only_joins_available_coordinates() {
    let field = CallField::Field(0);
    let value = |parameter, path: &[CallField]| EntryPort::Value {
        parameter,
        path: path.into(),
    };
    let congruence = ProjectionCongruence::new(&[
        value(0, &[]),
        value(1, &[]),
        value(1, &[field]),
        value(2, &[]),
        value(2, &[field]),
        EntryPort::Edge(PortId(0), field),
        EntryPort::Edge(PortId(3), field),
    ]);
    let holders = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
    let cells = Predicate::Equal(IdentityKind::Cell, PortId(5), PortId(6));
    let values = Predicate::Equal(IdentityKind::Allocation, PortId(2), PortId(4));
    let facts = congruence.close(&[(cells, true)]).unwrap();
    assert_eq!(facts.meaning(values), None);
    let facts = congruence.close(&[(cells, true), (holders, true)]).unwrap();
    assert_eq!(facts.meaning(values), Some(true));
}

#[test]
fn typed_projection_closure_does_not_cross_collapsed_ancestors() {
    for selector in [CallField::Elem, CallField::MapKey] {
        let congruence = ProjectionCongruence::new(&named_projection_ports(selector));
        let root = Predicate::Equal(IdentityKind::Allocation, PortId(4), PortId(5));
        let family = Predicate::Equal(IdentityKind::Allocation, PortId(2), PortId(3));
        let named_below_family = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
        let cell_below_family = Predicate::Equal(IdentityKind::Cell, PortId(8), PortId(9));
        let facts = congruence.close(&[(root, true)]).unwrap();
        assert_eq!(facts.meaning(family), None);
        let facts = congruence.close(&[(family, true)]).unwrap();
        assert_eq!(facts.meaning(named_below_family), None);
        assert_eq!(facts.meaning(cell_below_family), None);
        let facts = congruence.close(&[(cell_below_family, true)]).unwrap();
        assert_eq!(facts.meaning(named_below_family), None);
    }
}

#[test]
fn typed_projection_paths_agree_for_containment_permissions_and_observations() {
    let ports = named_projection_ports(CallField::Field(0));
    let congruence = ProjectionCongruence::new(&ports);
    let root = Predicate::Equal(IdentityKind::Allocation, PortId(4), PortId(5));
    let grandchild = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
    let parent = reach_arm(root, true);
    parent
        .visit_compatible(
            &congruence,
            |_| Ok::<_, &str>(None),
            |path, _| {
                assert_eq!(path, &[(root, true)]);
                Ok(())
            },
        )
        .unwrap();
    let split = Lane::compose_supports(vec![reach_arm(grandchild, false), parent.clone()]);
    let flat = Lane::compose_joint(&[&split]);
    for lane in [&split, &flat] {
        lane.visit_compatible(
            &congruence,
            |_| Ok::<_, &str>(None),
            |_, _| Err("unreachable projected path"),
        )
        .unwrap();
    }
    let facts = |success| TypedCallAllocationFacts {
        ports: ports.clone(),
        success,
        ..TypedCallAllocationFacts::default()
    };
    let compatible = facts(Lane::compose_supports(vec![
        reach_arm(grandchild, true),
        parent.clone(),
    ]));
    let parents = facts(parent.clone());
    assert!(parents.contains_transfer(&compatible));
    assert!(compatible.contains_transfer(&parents));
    let bottom = facts(Lane::Bottom);
    let split = facts(split);
    let flat = facts(flat);
    for dead in [&split, &flat] {
        assert!(dead.is_transfer_bottom());
        assert!(bottom.contains_transfer(dead));
        assert!(parents.contains_transfer(dead));
        assert!(!dead.contains_transfer(&parents));
    }
    let shape = split.shape(&[PublicCallParameterAccess::Mutable; 2], Some(0), false);
    assert!(split.validate(&shape).is_ok());
    assert!(flat.validate(&shape).is_err());

    let permission = |guard, prefix| TypedCallAllocationFacts {
        permissions: vec![PermissionRequirement {
            target: PermissionTarget::Referent(PortId(0)),
            guard: Guard::new(guard).unwrap(),
            prefix,
        }],
        ..bottom.clone()
    };
    let requiring_parent = permission([(root, true)], None);
    let requiring_child = permission([(grandchild, true)], None);
    let unreachable = permission([(grandchild, false)], Some(parent));
    assert!(requiring_child.contains_transfer(&requiring_parent));
    assert!(!requiring_parent.contains_transfer(&requiring_child));
    assert!(bottom.contains_transfer(&unreachable));
    assert!(unreachable.is_transfer_bottom());
}

#[test]
fn typed_projection_shape_detects_duplicate_locations_under_implied_equality() {
    let ports = named_projection_ports(CallField::Field(0));
    let root = Predicate::Equal(IdentityKind::Allocation, PortId(4), PortId(5));
    let component = |port| {
        let mut post = binary_effect(0);
        post.cells[0].0 = CellPort::Edge(ObjectRef::Entry(PortId(port)), CallField::Field(2));
        Component {
            support: SupportId(port),
            alternatives: vec![post],
        }
    };
    for (same_parent, valid) in [(true, false), (false, true)] {
        let guard = Guard::new([(root, same_parent)]).unwrap();
        let flat = Lane::guarded(
            guard.clone(),
            Product::new(vec![component(0), component(1)]).unwrap(),
        );
        let split = Lane::compose_supports(vec![
            Lane::guarded(guard, Product::default()),
            Lane::Returning(Product::new(vec![component(0)]).unwrap()),
            Lane::Returning(Product::new(vec![component(1)]).unwrap()),
        ]);
        for success in [flat, split] {
            let facts = TypedCallAllocationFacts {
                ports: ports.clone(),
                support_count: 2,
                success,
                ..TypedCallAllocationFacts::default()
            };
            let shape = facts.shape(&[PublicCallParameterAccess::Mutable; 2], Some(0), false);
            assert_eq!(facts.validate(&shape).is_ok(), valid);
        }
    }
}

#[test]
fn typed_permission_prefix_is_covered_by_the_union_of_upper_clauses() {
    let ab = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
    let ac = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(2));
    let ready = Predicate::Writable(PortId(3));
    let prefix = reach_arm(ready, true);
    let either = reach_arm(ab, true).union(&reach_arm(ac, true));
    let requirement = |guard, prefix| PermissionRequirement {
        target: PermissionTarget::Cell(PortId(3)),
        guard,
        prefix: Some(prefix),
    };
    let lower = requirement(Guard::default(), prefix.append_reach(either));
    assert!(lower.for_presentation(|test| test != ab));
    assert!(!lower.for_presentation(|test| test != ready));
    let mut upper = [ab, ac]
        .map(|test| requirement(Guard::new([(test, true)]).unwrap(), prefix.clone()))
        .to_vec();
    upper.sort_unstable();
    let facts = |permissions| TypedCallAllocationFacts {
        ports: (0..3)
            .map(|parameter| EntryPort::Value {
                parameter,
                path: Box::new([]),
            })
            .chain([EntryPort::Terminal(3)])
            .collect(),
        permissions,
        ..TypedCallAllocationFacts::default()
    };
    let before = facts(vec![lower]);
    let narrowed = facts(vec![upper[0].clone()]);
    let covered = facts(upper);
    let shape = before.shape(&[PublicCallParameterAccess::Mutable; 4], None, false);
    for candidate in [&before, &covered, &narrowed] {
        assert!(candidate.validate(&shape).is_ok());
    }
    assert!(covered.contains_transfer(&before));
    assert!(before.contains_transfer(&covered));
    assert!(!narrowed.contains_transfer(&before));
    let impossible = facts(vec![requirement(
        Guard::new([(ready, false)]).unwrap(),
        prefix,
    )]);
    assert!(facts(vec![]).contains_transfer(&impossible));
    let with_post = facts(vec![requirement(
        Guard::default(),
        Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![binary_effect(3)],
            }])
            .unwrap(),
        ),
    )]);
    assert!(with_post.validate(&shape).is_err());
}

#[test]
fn typed_products_reject_overlapping_and_readonly_writes() {
    let shape = Shape {
        parameters: &[PublicCallParameterAccess::Mutable; 2],
        ports: &[EntryPort::Terminal(0), EntryPort::Terminal(1)],
        support_count: 2,
        success_slots: Some(0),
        error_slot: false,
    };
    let component = |support, port| Component {
        support: SupportId(support),
        alternatives: vec![binary_effect(port)],
    };
    let facts = |literals, supports| TypedCallAllocationFacts {
        success: Lane::guarded(
            Guard::new(literals).unwrap(),
            Product::new(supports).unwrap(),
        ),
        ..TypedCallAllocationFacts::default()
    };
    assert!(
        facts(vec![], vec![component(0, 0), component(1, 0)])
            .validate(&shape)
            .is_err()
    );
    let equal = Predicate::Equal(IdentityKind::Cell, PortId(0), PortId(1));
    for (holds, valid) in [(true, false), (false, true)] {
        assert_eq!(
            facts(vec![(equal, holds)], vec![component(0, 0), component(1, 1)])
                .validate(&shape)
                .is_ok(),
            valid,
        );
    }
    assert!(
        facts(
            vec![(Predicate::Writable(PortId(0)), false)],
            vec![component(0, 0)]
        )
        .validate(&shape)
        .is_err()
    );
}

#[test]
fn typed_support_ownership_includes_own_slots_and_bounded_reaches() {
    let shape = Shape {
        parameters: &[PublicCallParameterAccess::Mutable; 2],
        ports: &[
            EntryPort::Wrapper(0),
            EntryPort::Terminal(0),
            EntryPort::Terminal(1),
            EntryPort::Value {
                parameter: 0,
                path: Box::new([]),
            },
            EntryPort::Value {
                parameter: 1,
                path: Box::new([]),
            },
        ],
        support_count: 2,
        success_slots: Some(0),
        error_slot: false,
    };
    let mut slot = binary_effect(1);
    slot.cells[0].0 = CellPort::Slot(ObjectRef::Entry(PortId(0)));
    let reach = |root, region| Post {
        coverage: Coverage::Unresolved(vec![OpaqueClause {
            access: Default::default(),
            destination: OpaqueDestination::WritableReach(ReachBound {
                roots: vec![PortId(root)],
                region,
                types: vec![CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::String)],
            }),
            sources: OpaqueSources::default(),
        }]),
        ..Post::default()
    };
    let validate = |first, second, relation: Option<_>| {
        let mut literals = vec![(Predicate::Role(PortId(0), Role::Slot), true)];
        literals.extend(relation);
        let product = Product::new(
            [first, second]
                .into_iter()
                .enumerate()
                .map(|(i, post)| Component {
                    support: SupportId(i as u32),
                    alternatives: vec![post],
                })
                .collect(),
        )
        .unwrap();
        TypedCallAllocationFacts {
            success: Lane::guarded(Guard::new(literals).unwrap(), product),
            ..TypedCallAllocationFacts::default()
        }
        .validate(&shape)
        .is_ok()
    };
    let distinct = Some((
        Predicate::Equal(IdentityKind::Cell, PortId(1), PortId(2)),
        false,
    ));
    let cell = |root| reach(root, ReachKind::Cell);
    assert!(!validate(slot.clone(), binary_effect(1), None));
    assert!(validate(slot.clone(), binary_effect(2), distinct));
    assert!(!validate(cell(1), slot, None));
    assert!(!validate(binary_effect(1), cell(1), None));
    assert!(!validate(cell(1), cell(1), None));
    assert!(validate(cell(1), cell(2), distinct));
    let compare_referents = |equal| {
        validate(
            reach(3, ReachKind::Referent),
            reach(4, ReachKind::EntryStructure),
            Some((
                Predicate::Equal(IdentityKind::Allocation, PortId(3), PortId(4)),
                equal,
            )),
        )
    };
    assert!(!compare_referents(true));
    assert!(compare_referents(false));
}

#[test]
fn typed_reach_uses_guarded_equality_of_a_holder_ancestor() {
    let field = CallField::Field;
    let ports = [
        EntryPort::Value {
            parameter: 0,
            path: Box::new([field(0)]),
        },
        EntryPort::Value {
            parameter: 0,
            path: Box::new([field(1)]),
        },
        EntryPort::Value {
            parameter: 0,
            path: Box::new([field(1), field(0)]),
        },
    ];
    let shape = Shape {
        parameters: &[PublicCallParameterAccess::Mutable],
        ports: &ports,
        support_count: 2,
        success_slots: Some(0),
        error_slot: false,
    };
    let mut edit = binary_effect(0);
    edit.cells[0].0 = CellPort::Edge(ObjectRef::Entry(PortId(2)), field(0));
    let product = Product::new(vec![
        Component {
            support: SupportId(0),
            alternatives: vec![Post {
                coverage: Coverage::Unresolved(vec![OpaqueClause {
                    access: Default::default(),
                    destination: OpaqueDestination::WritableReach(ReachBound {
                        roots: vec![PortId(0)],
                        region: ReachKind::Referent,
                        types: vec![CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::String)],
                    }),
                    sources: OpaqueSources::default(),
                }]),
                ..Post::default()
            }],
        },
        Component {
            support: SupportId(1),
            alternatives: vec![edit],
        },
    ])
    .unwrap();
    let equal = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
    for holds in [false, true] {
        let guard = Guard::new([(equal, holds)]).unwrap();
        let flat = Lane::guarded(guard.clone(), product.clone());
        let factored = Lane::compose_supports(vec![
            Lane::guarded(
                Guard::new([(Predicate::Writable(PortId(0)), true)]).unwrap(),
                Product::new(vec![product.components()[0].clone()]).unwrap(),
            ),
            Lane::guarded(
                Guard::new([(Predicate::Writable(PortId(2)), true)]).unwrap(),
                Product::new(vec![product.components()[1].clone()]).unwrap(),
            ),
            Lane::guarded(guard, Product::default()),
        ]);
        for success in [flat, factored] {
            let facts = TypedCallAllocationFacts {
                success,
                ..TypedCallAllocationFacts::default()
            };
            assert_eq!(facts.validate(&shape).is_err(), holds);
        }
    }
}

#[test]
fn typed_exact_cell_absence_is_not_preserve_or_a_scalar() {
    let shape = Shape {
        parameters: &[PublicCallParameterAccess::Mutable],
        ports: &[
            EntryPort::Terminal(0),
            EntryPort::Value {
                parameter: 0,
                path: Box::new([]),
            },
        ],
        support_count: 1,
        success_slots: Some(0),
        error_slot: false,
    };
    let lane = |contents| {
        Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![Post {
                    cells: vec![(CellPort::Terminal(PortId(0)), CellPost::Replace(contents))],
                    ..Post::default()
                }],
            }])
            .unwrap(),
        )
    };
    let value = Some(ValueRef {
        source: ValueSource::Allocation(ObjectRef::Entry(PortId(1))),
        access: PathAccess {
            restriction: Some(Permission::ReadOnly),
            derived_from: None,
        },
        dependencies: vec![],
    });
    let erased = lane(vec![None]);
    let mixed = lane(vec![None, value.clone()]);
    let preserve = Lane::Returning(Product::default());
    assert_ne!(erased, preserve);
    assert_ne!(mixed, lane(vec![value]));
    for (success, valid) in [(erased, true), (mixed, true), (lane(vec![]), false)] {
        assert_eq!(
            TypedCallAllocationFacts {
                success,
                ..TypedCallAllocationFacts::default()
            }
            .validate(&shape)
            .is_ok(),
            valid
        );
    }
}

#[test]
fn typed_projected_routes_keep_their_own_loans_and_retained_derivation() {
    let ports = [
        EntryPort::Wrapper(0),
        EntryPort::Wrapper(1),
        EntryPort::Terminal(2),
        EntryPort::Value {
            parameter: 3,
            path: Box::new([]),
        },
        EntryPort::Value {
            parameter: 4,
            path: Box::new([]),
        },
    ];
    let shape = Shape {
        parameters: &[PublicCallParameterAccess::Mutable; 5],
        ports: &ports,
        support_count: 1,
        success_slots: Some(0),
        error_slot: false,
    };
    let anchor = ObjectRef::Exact(ExportPort::PrivateTerminal(2));
    let route = |receiver| {
        BindingPost::Projected(
            CellPort::Terminal(PortId(2)),
            RetainedRoute {
                access: PathAccess {
                    restriction: Some(Permission::ReadOnly),
                    derived_from: Some(Derivation::Retained(anchor.clone().into())),
                },
                dependencies: vec![ReceiverDependency::Known(vec![ObjectRef::Entry(PortId(
                    receiver,
                ))])],
            },
        )
    };
    let mut post = Post {
        bindings: vec![
            (ObjectRef::Entry(PortId(0)), route(3)),
            (ObjectRef::Entry(PortId(1)), route(4)),
        ],
        retained: vec![(
            anchor.clone(),
            Some(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::String)),
        )],
        ..Post::default()
    };
    assert_ne!(post.bindings[0].1, post.bindings[1].1);
    let facts = |post| TypedCallAllocationFacts {
        success: Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![post],
            }])
            .unwrap(),
        ),
        ..TypedCallAllocationFacts::default()
    };
    assert!(facts(post.clone()).validate(&shape).is_ok());
    post.retained.clear();
    assert!(facts(post).validate(&shape).is_err());
}

fn parameter(
    access: PublicCallParameterAccess,
    mutation: PublicCallMutationEffect,
) -> PublicCallParameterSummary {
    PublicCallParameterSummary { access, mutation }
}

fn summary(
    parameters: Vec<PublicCallParameterSummary>,
    return_alias: FunctionReturnAliasSummary,
) -> PublicCallSummary {
    PublicCallSummary {
        parameters,
        allocation_declaration: None,
        return_alias,
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
    }
}

fn allocation_row(
    parameters: &[PublicCallParameterAccess],
    facts: Option<TypedCallAllocationFacts>,
) -> PublicCallSummary {
    summary(
        parameters
            .iter()
            .map(|&access| parameter(access, PublicCallMutationEffect::NoWrite))
            .collect(),
        facts.map_or(FunctionReturnAliasSummary::Pending, |facts| {
            FunctionReturnAliasSummary::Known(Box::new(facts))
        }),
    )
}

#[test]
fn identical_summary_is_an_unchanged_transition() {
    let current = summary(
        vec![parameter(
            PublicCallParameterAccess::Mutable,
            PublicCallMutationEffect::NoWrite,
        )],
        known_empty_success(),
    );

    assert_eq!(
        validate_public_call_summary_transition(&current, &current).unwrap(),
        PublicCallSummaryTransition::Unchanged
    );
}

#[test]
fn raw_public_allocation_transition_rejects_equal_malformed_rows() {
    let malformed = summary(
        vec![],
        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            may_retain: vec![0],
            ..Default::default()
        })),
    );
    let error = validate_public_call_summary_transition(&malformed, &malformed).unwrap_err();
    assert!(error.message.contains("invalid executed retention set"));
}

#[test]
fn builtin_failure_bit_widens_but_never_narrows() {
    let initial = summary(vec![], known_empty_success());
    let mut escaping = initial.clone();
    escaping.escapes_builtin_failure = true;

    assert_eq!(
        validate_public_call_summary_transition(&initial, &escaping).unwrap(),
        PublicCallSummaryTransition::Widened
    );
    assert_eq!(
        validate_public_call_summary_transition(&escaping, &escaping).unwrap(),
        PublicCallSummaryTransition::Unchanged
    );
    assert!(validate_public_call_summary_transition(&escaping, &initial).is_err());
}

#[test]
fn mutation_effect_widens_but_does_not_narrow() {
    let no_write = summary(
        vec![parameter(
            PublicCallParameterAccess::Mutable,
            PublicCallMutationEffect::NoWrite,
        )],
        known_empty_success(),
    );
    let writes = summary(
        vec![parameter(
            PublicCallParameterAccess::Mutable,
            PublicCallMutationEffect::Writes,
        )],
        known_empty_success(),
    );

    assert_eq!(
        validate_public_call_summary_transition(&no_write, &writes).unwrap(),
        PublicCallSummaryTransition::Widened
    );
    assert!(validate_public_call_summary_transition(&writes, &no_write).is_err());
}

fn known_empty_success() -> FunctionReturnAliasSummary {
    FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        success: Lane::Returning(Product::default()),
        ..Default::default()
    }))
}

#[test]
fn allocation_transition_distinguishes_pending_bottom_and_empty_success() {
    let pending = summary(vec![], FunctionReturnAliasSummary::Pending);
    let bottom = summary(vec![], FunctionReturnAliasSummary::Known(Box::default()));
    let empty = summary(vec![], known_empty_success());

    for (previous, next) in [(&pending, &bottom), (&bottom, &empty)] {
        assert_eq!(
            validate_public_call_summary_transition(previous, next).unwrap(),
            PublicCallSummaryTransition::Widened
        );
        assert!(validate_public_call_summary_transition(next, previous).is_err());
    }
}

#[test]
fn result_slots_and_reachable_lanes_follow_the_callable_contract() {
    let returning = |slot| {
        Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![Post {
                    results: vec![(slot, scalar(ScalarSource::Independent))],
                    ..Default::default()
                }],
            }])
            .unwrap(),
        )
    };
    let success = TypedCallAllocationFacts {
        support_count: 1,
        success: returning(0),
        ..Default::default()
    };
    assert!(
        success
            .validate(&success.shape(&[], Some(1), false))
            .is_ok()
    );
    assert!(
        success
            .validate(&success.shape(&[], Some(2), false))
            .is_err()
    );
    assert!(success.validate(&success.shape(&[], None, false)).is_err());
    let no_results = summary(vec![], known_empty_success());
    let single_result = summary(vec![], FunctionReturnAliasSummary::Known(Box::new(success)));
    for (before, after) in [(&no_results, &single_result), (&single_result, &no_results)] {
        let error = validate_public_call_summary_transition(before, after).unwrap_err();
        assert!(error.message.contains("missing result descriptors"));
    }

    let error = TypedCallAllocationFacts {
        support_count: 1,
        error: returning(0),
        ..Default::default()
    };
    assert!(error.validate(&error.shape(&[], Some(0), true)).is_ok());
    assert!(error.validate(&error.shape(&[], Some(0), false)).is_err());
    let wrong_slot = TypedCallAllocationFacts {
        error: returning(1),
        ..error
    };
    assert!(
        wrong_slot
            .validate(&wrong_slot.shape(&[], Some(0), true))
            .is_err()
    );
}

#[test]
fn inferred_success_arity_can_grow_from_typed_bottom() {
    let access = [PublicCallParameterAccess::Mutable; 2];
    let parents = Predicate::Equal(IdentityKind::Allocation, PortId(4), PortId(5));
    let children = Predicate::Equal(IdentityKind::Allocation, PortId(2), PortId(3));
    let old = TypedCallAllocationFacts {
        ports: named_projection_ports(CallField::Field(0)),
        support_count: 1,
        success: Lane::compose_supports(vec![reach_arm(children, false), reach_arm(parents, true)]),
        ..Default::default()
    };
    let new = TypedCallAllocationFacts {
        success: Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![Post {
                    results: vec![(0, scalar(ScalarSource::Independent))],
                    ..Default::default()
                }],
            }])
            .unwrap(),
        ),
        ..old.clone()
    };
    let previous = allocation_row(&access, Some(old));
    let next = allocation_row(&access, Some(new));

    assert_eq!(
        validate_public_call_summary_transition(&previous, &next).unwrap(),
        PublicCallSummaryTransition::Widened
    );
}

#[test]
fn invariant_parameter_access_cannot_change() {
    let mutable = summary(
        vec![parameter(
            PublicCallParameterAccess::Mutable,
            PublicCallMutationEffect::NoWrite,
        )],
        known_empty_success(),
    );
    let shared = summary(
        vec![parameter(
            PublicCallParameterAccess::Shared,
            PublicCallMutationEffect::NoWrite,
        )],
        known_empty_success(),
    );

    assert!(validate_public_call_summary_transition(&mutable, &shared).is_err());
}

#[test]
fn parameter_count_change_is_rejected() {
    let current = summary(
        vec![parameter(
            PublicCallParameterAccess::Mutable,
            PublicCallMutationEffect::NoWrite,
        )],
        known_empty_success(),
    );

    let extra_parameter = parameter(
        PublicCallParameterAccess::Mutable,
        PublicCallMutationEffect::NoWrite,
    );
    assert!(
        validate_public_call_summary_transition(
            &current,
            &summary(
                vec![current.parameters[0].clone(), extra_parameter],
                current.return_alias.clone(),
            )
        )
        .is_err()
    );
}

#[test]
fn field_ordinals_resolve_to_the_consumer_local_hir_ids() {
    let register = |types: &mut TypeEnvironment| {
        let member = types.builtins().string;
        let (_, record) = types.register_nominal_struct(StructTypeDefinition {
            id: NominalTypeId(0),
            path: PathId::ROOT,
            fields: Box::new([FieldDefinition {
                name: PathId::ROOT,
                type_id: member,
                span: None,
            }]),
            generic_parameters: None,
            const_record: false,
        });
        (record, member)
    };
    let mut provider_types = TypeEnvironment::new();
    let (provider_record, provider_member) = register(&mut provider_types);
    let mut consumer_types = TypeEnvironment::new();
    let padding = consumer_types.builtins().bool;
    consumer_types.intern_option(padding);
    let (record, member) = register(&mut consumer_types);
    assert_ne!(provider_record, record);

    let layout = |record, member, id| HirStruct {
        id: StructId(1),
        frontend_type_id: record,
        fields: vec![HirField {
            id: FieldId(id),
            ty: member,
        }],
    };
    let selector = CallField::Field(0);
    let provider_layouts = [layout(provider_record, provider_member, 7)];
    let consumer_layouts = [layout(record, member, 42)];
    assert!(matches!(
        selector.hir_child(provider_record, &provider_types, &provider_layouts, &[]),
        Some((CallFieldHir::Field(7), ty)) if ty == provider_member
    ));
    assert!(matches!(
        selector.hir_child(record, &consumer_types, &consumer_layouts, &[]),
        Some((CallFieldHir::Field(42), ty)) if ty == member
    ));
    assert!(matches!(
        selector.hir_child(record, &consumer_types, &[], &[]),
        Some((CallFieldHir::UnmaterializedField(0), ty)) if ty == member
    ));
    assert!(
        CallField::Field(42)
            .hir_child(record, &consumer_types, &consumer_layouts, &[])
            .is_none()
    );
    assert!(
        CallEndpoint::hir(member, &consumer_types)
            .unwrap()
            .allocation
    );
    assert!(
        !CallEndpoint::hir(padding, &consumer_types)
            .unwrap()
            .allocation
    );
}

fn sealed_row(
    seal: &Arc<AllocationDeclaration>,
    parameter_count: usize,
    facts: Option<TypedCallAllocationFacts>,
) -> PublicCallSummary {
    let mut row = summary(
        vec![
            parameter(
                PublicCallParameterAccess::Mutable,
                PublicCallMutationEffect::NoWrite
            );
            parameter_count
        ],
        facts.map_or(FunctionReturnAliasSummary::Pending, |facts| {
            FunctionReturnAliasSummary::Known(Box::new(facts))
        }),
    );
    row.allocation_declaration = Some(Arc::clone(seal));
    row
}

fn sealed_facts(seal: &AllocationDeclaration, success: Lane) -> TypedCallAllocationFacts {
    TypedCallAllocationFacts {
        ports: seal.ports.to_vec(),
        support_count: seal.support_count,
        success,
        ..TypedCallAllocationFacts::default()
    }
}

fn require_sealed_receipts(
    row: &PublicCallSummary,
    slots: Option<usize>,
    error_slot: bool,
    rejection: Option<&str>,
) {
    for previous in [None, Some(row)] {
        let result = validate_call_allocation_transition(previous, row, Some((slots, error_slot)));
        if let Some(message) = rejection {
            let error = result.unwrap_err();
            assert!(error.message.contains(message), "{}", error.message);
        } else {
            result.unwrap();
        }
    }
}

fn sealed_product(posts: impl IntoIterator<Item = (u32, Post)>) -> Product {
    Product::new(
        posts
            .into_iter()
            .map(|(support, post)| Component {
                support: SupportId(support),
                alternatives: vec![post],
            })
            .collect(),
    )
    .unwrap()
}

fn sealed_component(
    supports: &[u32],
    alternatives: impl IntoIterator<Item = (Lane, Post)>,
) -> BoundaryComponent {
    BoundaryComponent {
        supports: supports.iter().copied().map(SupportId).collect(),
        alternatives: alternatives
            .into_iter()
            .map(|(condition, post)| BoundaryWitness { condition, post })
            .collect(),
    }
}

fn returning_reach() -> Lane {
    Lane::Returning(Product::default())
}

fn value_ports(count: usize) -> Box<[EntryPort]> {
    (0..count)
        .map(|parameter| EntryPort::Value {
            parameter,
            path: Box::new([]),
        })
        .collect()
}

#[test]
fn semantic_delivery_rejects_malformed_pending_and_seal_changes() {
    let seal = Arc::new(AllocationDeclaration {
        outcome_reach: [returning_reach(), Lane::Bottom],
        ..AllocationDeclaration::default()
    });
    let malformed = Arc::new(AllocationDeclaration {
        ports: Box::new([EntryPort::Terminal(1)]),
        ..AllocationDeclaration::default()
    });
    require_sealed_receipts(
        &sealed_row(&malformed, 0, None),
        Some(0),
        false,
        Some("invalid or duplicate typed entry port"),
    );
    let malformed_witness = Arc::new(AllocationDeclaration {
        support_count: 1,
        boundary: [
            vec![sealed_component(
                &[0],
                [(returning_reach(), binary_effect(0))],
            )],
            vec![],
        ],
        ..(*seal).clone()
    });
    require_sealed_receipts(
        &sealed_row(&malformed_witness, 0, None),
        Some(0),
        false,
        Some("invalid typed postcondition shape"),
    );
    let overlapping = Arc::new(AllocationDeclaration {
        support_count: 1,
        boundary: [
            vec![
                sealed_component(&[0], [(returning_reach(), Post::default())]),
                sealed_component(&[0], [(returning_reach(), Post::default())]),
            ],
            vec![],
        ],
        ..(*seal).clone()
    });
    require_sealed_receipts(
        &sealed_row(&overlapping, 0, None),
        Some(0),
        false,
        Some("overlapping declared boundary support"),
    );

    let post_as_reach = Arc::new(AllocationDeclaration {
        ports: Box::new([EntryPort::Terminal(0)]),
        port_supports: [SupportId(0)].into(),
        support_count: 1,
        outcome_reach: [
            Lane::Returning(sealed_product([(0, binary_effect(0))])),
            Lane::Bottom,
        ],
        ..AllocationDeclaration::default()
    });
    require_sealed_receipts(
        &sealed_row(&post_as_reach, 1, None),
        Some(0),
        false,
        Some("declared reach condition contains posts"),
    );

    let replacement = Arc::new(AllocationDeclaration {
        executed_retention: [(0, returning_reach())].into(),
        ..(*seal).clone()
    });
    for facts in [None, Some(sealed_facts(&seal, returning_reach()))] {
        let sealed = sealed_row(&seal, 1, facts);
        require_sealed_receipts(&sealed, Some(0), false, None);
        let mut unsealed = sealed.clone();
        unsealed.allocation_declaration = None;
        let mut replaced = sealed.clone();
        replaced.allocation_declaration = Some(Arc::clone(&replacement));
        require_sealed_receipts(&replaced, Some(0), false, None);
        for (before, after) in [
            (&unsealed, &sealed),
            (&sealed, &unsealed),
            (&sealed, &replaced),
        ] {
            let error =
                validate_call_allocation_transition(Some(before), after, Some((Some(0), false)))
                    .unwrap_err();
            assert!(
                error
                    .message
                    .contains("changed within its structural epoch"),
                "{}",
                error.message
            );
        }
    }
}

#[test]
fn sealed_admission_checks_whole_choices_before_equality() {
    let equal = |a, b| Predicate::Equal(IdentityKind::Allocation, PortId(a), PortId(b));
    let (ab, bc, ac) = (equal(0, 1), equal(1, 2), equal(0, 2));
    let returned = |port| Post {
        results: vec![(0, scalar(ScalarSource::EntryValue(PortId(port))))],
        ..Post::default()
    };
    let fresh = ObjectRef::Exact(ExportPort::Result(CallResultPath {
        slot: 0,
        path: vec![],
    }));
    let fresh_result = Post {
        results: vec![(
            0,
            ValueRef {
                source: ValueSource::Allocation(fresh.clone()),
                ..scalar(ScalarSource::Independent)
            },
        )],
        retained: vec![(
            fresh,
            Some(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::String)),
        )],
        ..Post::default()
    };
    let yes = reach_arm(ab, true).append_reach(reach_arm(bc, true));
    let no = reach_arm(ab, false);
    let success_reach = yes.clone().union(&no);
    let seal = Arc::new(AllocationDeclaration {
        ports: value_ports(4),
        port_supports: [SupportId(0); 4].into(),
        support_count: 2,
        observations: [(
            SupportId(0),
            EntryObservations {
                identities: vec![ab, bc],
                ..EntryObservations::default()
            },
        )]
        .into(),
        result_supports: [((false, 0), SupportId(0)), ((true, 0), SupportId(1))].into(),
        outcome_reach: [success_reach.clone(), returning_reach()],
        boundary: [
            vec![
                sealed_component(&[0], [(yes, returned(3)), (no, fresh_result.clone())]),
                sealed_component(&[1], [(success_reach, Post::default())]),
            ],
            vec![sealed_component(
                &[1],
                [(
                    returning_reach(),
                    Post {
                        results: vec![(0, scalar(ScalarSource::Independent))],
                        ..Default::default()
                    },
                )],
            )],
        ],
        ..AllocationDeclaration::default()
    });
    let arm = |literals, support, post| {
        Lane::guarded(
            Guard::new(literals).unwrap(),
            sealed_product([(support, post)]),
        )
    };
    let canonical = [(ab, true), (ac, true)];
    let first = arm(canonical, 0, returned(3));
    let fresh_arm = |post| {
        Lane::guarded(
            Guard::new([(ab, false)]).unwrap(),
            sealed_product([(0, post)]),
        )
    };
    let cases = [
        (first.union(&fresh_arm(fresh_result.clone())), None),
        (
            arm([(ac, true), (bc, false)], 0, returned(3)),
            Some("undeclared typed guard comparison"),
        ),
        (
            arm([(ab, true), (bc, false)], 0, returned(3)),
            Some("exceeds declared reach"),
        ),
        (
            arm(canonical, 1, returned(3)),
            Some("crosses declared support or outcome"),
        ),
        (
            arm(canonical, 0, returned(1)),
            Some("lacks a compatible declared boundary witness"),
        ),
        (
            arm(canonical, 0, fresh_result),
            Some("lacks a compatible declared boundary witness"),
        ),
    ];
    for (success, rejection) in cases {
        require_sealed_receipts(
            &sealed_row(&seal, 4, Some(sealed_facts(&seal, success))),
            Some(1),
            true,
            rejection,
        );
    }
    let mut valid_error = sealed_facts(&seal, Lane::Bottom);
    valid_error.error = Lane::Returning(sealed_product([(
        1,
        Post {
            results: vec![(0, scalar(ScalarSource::Independent))],
            ..Default::default()
        },
    )]));
    require_sealed_receipts(
        &sealed_row(&seal, 4, Some(valid_error)),
        Some(1),
        true,
        None,
    );
    let mut wrong_outcome = sealed_facts(&seal, Lane::Bottom);
    wrong_outcome.error = first;
    require_sealed_receipts(
        &sealed_row(&seal, 4, Some(wrong_outcome)),
        Some(1),
        true,
        Some("undeclared typed boundary support"),
    );
}

#[test]
fn sealed_admission_keeps_exact_anchor_uses_joint_across_factors() {
    let result_at = |slot, naming_slot| {
        let anchor = ObjectRef::Exact(ExportPort::Result(CallResultPath {
            slot: naming_slot,
            path: vec![],
        }));
        let value = ValueRef {
            source: ValueSource::Allocation(anchor.clone()),
            ..scalar(ScalarSource::Independent)
        };
        (
            (slot, value),
            (
                anchor,
                Some(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::String)),
            ),
        )
    };
    let post = |slots: &[usize], anchors: &[usize]| {
        let (results, mut retained): (Vec<_>, Vec<_>) = slots
            .iter()
            .zip(anchors)
            .map(|(&slot, &anchor)| result_at(slot, anchor))
            .unzip();
        retained.sort_unstable();
        retained.dedup();
        Post {
            results,
            retained,
            ..Post::default()
        }
    };
    let ab = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
    let bc = Predicate::Equal(IdentityKind::Allocation, PortId(1), PortId(2));
    let reach = Lane::guarded(
        Guard::new([(ab, true), (bc, true)]).unwrap(),
        Product::default(),
    );
    let seal = Arc::new(AllocationDeclaration {
        ports: value_ports(3),
        port_supports: [SupportId(0); 3].into(),
        observations: [(
            SupportId(0),
            EntryObservations {
                identities: vec![ab, bc],
                ..EntryObservations::default()
            },
        )]
        .into(),
        support_count: 3,
        result_supports: (0..3)
            .map(|slot| ((false, slot), SupportId(slot as u32)))
            .collect(),
        outcome_reach: [reach.clone(), Lane::Bottom],
        boundary: [
            vec![sealed_component(
                &[0, 1, 2],
                [
                    (reach.clone(), post(&[0, 1, 2], &[0, 0, 2])),
                    (reach, post(&[0, 1, 2], &[0, 1, 0])),
                ],
            )],
            vec![],
        ],
        ..AllocationDeclaration::default()
    });
    let factor = |slot, anchor, test| {
        Lane::guarded(
            Guard::new([(test, true)]).unwrap(),
            sealed_product([(slot as u32, post(&[slot], &[anchor]))]),
        )
    };
    for (anchors, rejection) in [
        ([0, 0, 2], None),
        ([0, 1, 0], None),
        (
            [0, 0, 0],
            Some("lacks a compatible declared boundary witness"),
        ),
    ] {
        // Each differing result can select a witness on its own, but the two must agree.
        let lane = Lane::compose_supports(vec![
            Lane::Returning(sealed_product([(0, post(&[0], &[anchors[0]]))])),
            factor(1, anchors[1], ab),
            factor(2, anchors[2], bc),
        ]);
        assert!(lane.factors().len() > 1);
        require_sealed_receipts(
            &sealed_row(&seal, 3, Some(sealed_facts(&seal, lane))),
            Some(3),
            false,
            rejection,
        );
    }
}

#[test]
fn sealed_admission_distinguishes_projected_destination_and_source_owners() {
    let field = CallField::Field(0);
    let edge = CellPort::Edge(ObjectRef::Entry(PortId(1)), field);
    let value = Some(scalar(ScalarSource::Independent));
    let weak = Post {
        cells: vec![(edge.clone(), CellPost::WeakJoin(vec![value.clone()]))],
        ..Post::default()
    };
    let compatible = Post {
        bindings: vec![(
            ObjectRef::Entry(PortId(0)),
            BindingPost::Projected(
                edge.clone(),
                RetainedRoute {
                    access: PathAccess {
                        restriction: Some(Permission::ReadOnly),
                        derived_from: None,
                    },
                    dependencies: vec![],
                },
            ),
        )],
        ..Post::default()
    };
    let mut kept_route = compatible.clone();
    kept_route.cells.clone_from(&weak.cells);
    let seal = Arc::new(AllocationDeclaration {
        ports: Box::new([
            EntryPort::Wrapper(0),
            value_ports(2)[1].clone(),
            EntryPort::Edge(PortId(1), field),
        ]),
        port_supports: [SupportId(0), SupportId(0), SupportId(1)].into(),
        support_count: 2,
        outcome_reach: [returning_reach(), Lane::Bottom],
        boundary: [
            vec![sealed_component(&[0, 1], [(returning_reach(), kept_route)])],
            vec![],
        ],
        ..AllocationDeclaration::default()
    });
    let strong = Post {
        cells: vec![(edge, CellPost::Replace(vec![value]))],
        ..Post::default()
    };
    let mut changed_access = compatible.clone();
    if let BindingPost::Projected(_, route) = &mut changed_access.bindings[0].1 {
        route.access.restriction = Some(Permission::Writable);
    }
    for (lane, rejection) in [
        (
            Lane::Returning(sealed_product([(0, compatible.clone()), (1, weak.clone())])),
            None,
        ),
        (
            Lane::Returning(sealed_product([(0, weak)])),
            Some("crosses declared support or outcome"),
        ),
        (
            Lane::Returning(sealed_product([(1, compatible)])),
            Some("crosses declared support or outcome"),
        ),
        (
            Lane::Returning(sealed_product([(1, strong)])),
            Some("lacks a compatible declared boundary witness"),
        ),
        (
            Lane::Returning(sealed_product([(0, changed_access)])),
            Some("lacks a compatible declared boundary witness"),
        ),
    ] {
        require_sealed_receipts(
            &sealed_row(&seal, 2, Some(sealed_facts(&seal, lane))),
            Some(0),
            false,
            rejection,
        );
    }
}

#[test]
fn sealed_admission_checks_opaque_tags_and_root_type_pairs() {
    let bool_type = CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool);
    let string_type = CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::String);
    let bound = |roots, mut types: Vec<_>| {
        types.sort_unstable();
        OpaqueSource::Reach(ReachBound {
            roots,
            types,
            region: ReachKind::EntryStructure,
        })
    };
    let first = bound(vec![PortId(1)], vec![bool_type.clone()]);
    let second = bound(vec![PortId(2)], vec![string_type.clone()]);
    let terminal = OpaqueDestination::Location(OutputPort::Cell(CellPort::Terminal(PortId(0))));
    let unresolved = |destination, values, dependencies| Post {
        coverage: Coverage::Unresolved(vec![OpaqueClause {
            access: PathAccess {
                restriction: Some(Permission::ReadOnly),
                derived_from: None,
            },
            destination,
            sources: OpaqueSources {
                values,
                dependencies,
                ..OpaqueSources::default()
            },
        }]),
        ..Post::default()
    };
    let seal = Arc::new(AllocationDeclaration {
        ports: Box::new([
            EntryPort::Terminal(0),
            value_ports(3)[1].clone(),
            value_ports(3)[2].clone(),
        ]),
        port_supports: [SupportId(0); 3].into(),
        support_count: 1,
        outcome_reach: [returning_reach(), Lane::Bottom],
        boundary: [
            vec![sealed_component(
                &[0],
                [(
                    returning_reach(),
                    unresolved(
                        terminal.clone(),
                        vec![first.clone(), second.clone()],
                        vec![],
                    ),
                )],
            )],
            vec![],
        ],
        ..AllocationDeclaration::default()
    });
    let crossed = bound(vec![PortId(1), PortId(2)], vec![bool_type, string_type]);
    let missing = Some("lacks a compatible declared boundary witness");
    let mut widened = unresolved(terminal.clone(), vec![first.clone()], vec![]);
    let Coverage::Unresolved(clauses) = &mut widened.coverage else {
        unreachable!("the terminal edit is opaque");
    };
    clauses[0].access.restriction = Some(Permission::Writable);
    assert_ne!(
        widened,
        unresolved(terminal.clone(), vec![first.clone()], vec![]),
        "permission participates in the canonical boundary post identity"
    );
    for (post, rejection) in [
        (unresolved(terminal.clone(), vec![second], vec![]), None),
        (
            unresolved(terminal.clone(), vec![first.clone()], vec![]),
            None,
        ),
        (unresolved(terminal.clone(), vec![crossed], vec![]), missing),
        (unresolved(terminal, vec![], vec![first]), missing),
        (widened, missing),
    ] {
        let facts = sealed_facts(&seal, Lane::Returning(sealed_product([(0, post)])));
        require_sealed_receipts(
            &sealed_row(&seal, 3, Some(facts)),
            Some(0),
            false,
            rejection,
        );
    }
}

#[test]
fn sealed_permission_prefixes_and_retention_admit_before_bottom() {
    let role = Predicate::Role(PortId(0), Role::Slot);
    let observed_read = Predicate::Writable(PortId(2));
    let requirement = |prefix| PermissionRequirement {
        target: PermissionTarget::Cell(PortId(1)),
        guard: Guard::default(),
        prefix,
    };
    let seal = Arc::new(AllocationDeclaration {
        ports: Box::new([
            EntryPort::Wrapper(0),
            EntryPort::Terminal(0),
            value_ports(2)[1].clone(),
            EntryPort::Wrapper(1),
        ]),
        port_supports: [SupportId(0); 4].into(),
        support_count: 1,
        observations: [(
            SupportId(0),
            EntryObservations {
                wrappers: vec![(PortId(0), 0)],
                identities: vec![observed_read],
            },
        )]
        .into(),
        permissions: vec![requirement(Some(reach_arm(role, true)))],
        executed_retention: [(0, Lane::Bottom), (1, reach_arm(role, true))].into(),
        ..AllocationDeclaration::default()
    });
    let bottom = sealed_facts(&seal, Lane::Bottom);
    let initial = sealed_row(&seal, 2, Some(bottom.clone()));
    require_sealed_receipts(&initial, None, false, None);
    let has_transfer = |row: &PublicCallSummary| {
        CallAllocationAdmission::new(
            &row.parameters,
            row.allocation_declaration.as_ref(),
            row.return_alias.facts(),
            Some((None, false)),
            None,
        )
        .unwrap()
        .has_transfer()
    };
    assert!(!has_transfer(&initial));
    let positive = requirement(Some(reach_arm(role, true)));
    let equivalent = PermissionRequirement {
        guard: Guard::new([(role, true)]).unwrap(),
        ..requirement(None)
    };
    let observed_without_permission = PermissionRequirement {
        target: PermissionTarget::Referent(PortId(2)),
        guard: Guard::new([(observed_read, true)]).unwrap(),
        prefix: None,
    };
    let unseen_role = Predicate::Role(PortId(3), Role::Slot);
    let role_narrowing = requirement(Some(
        reach_arm(role, true).append_reach(reach_arm(unseen_role, true)),
    ));
    let uncovered = Some("undeclared executed permission or prefix");
    for (permissions, may_retain, rejection) in [
        (vec![positive.clone()], vec![], None),
        (vec![], vec![1], None),
        (vec![positive.clone()], vec![1], None),
        (vec![equivalent], vec![1], None),
        (vec![requirement(None)], vec![1], uncovered),
        (
            vec![requirement(Some(reach_arm(role, false)))],
            vec![1],
            uncovered,
        ),
        (
            vec![role_narrowing],
            vec![1],
            Some("undeclared typed guard comparison"),
        ),
        (vec![observed_without_permission], vec![1], uncovered),
        (
            vec![positive],
            vec![0, 1],
            Some("undeclared executed retention"),
        ),
    ] {
        let row = sealed_row(
            &seal,
            2,
            Some(TypedCallAllocationFacts {
                permissions,
                may_retain,
                ..bottom.clone()
            }),
        );
        require_sealed_receipts(&row, None, false, rejection);
        if rejection.is_none() {
            assert!(has_transfer(&row));
            assert_eq!(
                validate_call_allocation_transition(Some(&initial), &row, Some((None, false)))
                    .unwrap(),
                PublicCallSummaryTransition::Widened
            );
        }
    }
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn sealed_congruent_cell_limit_requires_covering_permission_under_the_prefix() {
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };

    let field = CallField::Field(0);
    let requested = PortId(2);
    let alternate = PortId(3);
    let holders_equal = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
    let writable = Predicate::Writable(alternate);
    let equal_prefix = reach_arm(holders_equal, true);
    let writable_prefix = reach_arm(writable, true);
    let permission = |port, prefix| PermissionRequirement {
        target: PermissionTarget::Cell(port),
        guard: Guard::default(),
        prefix,
    };

    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    for (prefix, witness_prefix, expected) in [
        (equal_prefix.clone(), None, 1),
        (equal_prefix.union(&writable_prefix), None, 0),
        (equal_prefix, Some(writable_prefix), 0),
    ] {
        let mut ports = value_ports(2).into_vec();
        ports.extend([
            EntryPort::Edge(PortId(0), field),
            EntryPort::Edge(PortId(1), field),
        ]);
        let seal = Arc::new(AllocationDeclaration {
            ports: ports.into_boxed_slice(),
            port_supports: [SupportId(0); 4].into(),
            support_count: 1,
            observations: [(
                SupportId(0),
                EntryObservations {
                    identities: vec![holders_equal, writable],
                    ..EntryObservations::default()
                },
            )]
            .into(),
            permissions: vec![permission(alternate, witness_prefix)],
            ..AllocationDeclaration::default()
        });
        let mut facts = sealed_facts(&seal, Lane::Bottom);
        facts.permissions.push(permission(requested, Some(prefix)));
        let row = sealed_row(&seal, 2, Some(facts));
        reset_frontend_counters();
        let error = CallAllocationAdmission::new(
            &row.parameters,
            row.allocation_declaration.as_ref(),
            row.return_alias.facts(),
            Some((None, false)),
            None,
        )
        .err()
        .expect("permission for a different route cannot admit the write");
        assert!(
            error
                .message
                .contains("undeclared executed permission or prefix")
        );
        assert_eq!(
            frontend_counter_test_values(&[FrontendCounter::BorrowAuthoredPermissionCongruentCell]),
            [expected]
        );
    }
}

#[test]
fn sealed_boundary_requires_one_witness_across_independent_post_groups() {
    let test = |slot| Predicate::Writable(PortId(slot as u32));
    let value = |slot, transported| {
        scalar(if transported {
            ScalarSource::EntryValue(PortId(slot as u32))
        } else {
            ScalarSource::Independent
        })
    };
    let condition = reach_arm(test(0), false).append_reach(reach_arm(test(1), false));
    let authored = |transported| Post {
        results: (0..2)
            .map(|slot| (slot, value(slot, slot == transported)))
            .collect(),
        ..Default::default()
    };
    let seal = Arc::new(AllocationDeclaration {
        ports: value_ports(2),
        port_supports: [SupportId(0), SupportId(1)].into(),
        observations: (0..2)
            .map(|slot| {
                (
                    SupportId(slot as u32),
                    EntryObservations {
                        identities: vec![test(slot)],
                        ..Default::default()
                    },
                )
            })
            .collect(),
        support_count: 2,
        result_supports: [((false, 0), SupportId(0)), ((false, 1), SupportId(1))].into(),
        outcome_reach: [condition.clone(), Lane::Bottom],
        boundary: [
            vec![sealed_component(
                &[0, 1],
                [(condition.clone(), authored(0)), (condition, authored(1))],
            )],
            vec![],
        ],
        ..Default::default()
    });
    for (transport, rejection) in [
        ([true, false], None),
        ([false, true], None),
        (
            [true, true],
            Some("lacks a compatible declared boundary witness"),
        ),
    ] {
        let factors = transport
            .into_iter()
            .enumerate()
            .map(|(slot, transported)| {
                let post = Post {
                    results: vec![(slot, value(slot, transported))],
                    ..Default::default()
                };
                Lane::guarded(
                    Guard::new([(test(slot), false)]).unwrap(),
                    sealed_product([(slot as u32, post)]),
                )
            });
        let success = Lane::compose_supports(factors.collect());
        assert_eq!(success.factors().len(), 2);
        require_sealed_receipts(
            &sealed_row(&seal, 2, Some(sealed_facts(&seal, success))),
            Some(2),
            false,
            rejection,
        );
    }
}

#[test]
fn sealed_witness_matching_keeps_cut_and_receiver_loan_choices_joint() {
    let cut = |source| Post {
        coverage: Coverage::Unresolved(vec![OpaqueClause {
            access: Default::default(),
            destination: OpaqueDestination::Location(OutputPort::Cell(CellPort::Terminal(PortId(
                0,
            )))),
            sources: OpaqueSources {
                values: vec![OpaqueSource::Value(PortId(source))],
                ..Default::default()
            },
        }]),
        ..Default::default()
    };
    let loan = |receiver| {
        let mut value = scalar(ScalarSource::Independent);
        value.dependencies = vec![ReceiverDependency::Known(vec![ObjectRef::Entry(PortId(
            receiver,
        ))])];
        Post {
            cells: vec![(
                CellPort::Terminal(PortId(3)),
                CellPost::Replace(vec![Some(value)]),
            )],
            ..Default::default()
        }
    };
    let joint = |mut cut: Post, loan: Post| {
        cut.cells = loan.cells;
        cut
    };
    let cut_test = Predicate::Writable(PortId(1));
    let loan_test = Predicate::Writable(PortId(4));
    let cut_reach = reach_arm(cut_test, true);
    let loan_reach = reach_arm(loan_test, true);
    let (selected_cut, selected_loan) = (cut(1), loan(4));
    let mut ports = value_ports(6);
    ports[0] = EntryPort::Terminal(0);
    ports[3] = EntryPort::Terminal(3);
    let coupled = Arc::new(AllocationDeclaration {
        ports,
        port_supports: [
            SupportId(0),
            SupportId(0),
            SupportId(0),
            SupportId(1),
            SupportId(1),
            SupportId(1),
        ]
        .into(),
        support_count: 2,
        observations: [(SupportId(0), cut_test), (SupportId(1), loan_test)]
            .into_iter()
            .map(|(support, test)| {
                (
                    support,
                    EntryObservations {
                        identities: vec![test],
                        ..Default::default()
                    },
                )
            })
            .collect(),
        outcome_reach: [returning_reach(), Lane::Bottom],
        boundary: [
            vec![sealed_component(
                &[0, 1],
                [
                    (cut_reach.clone(), joint(selected_cut.clone(), loan(5))),
                    (loan_reach.clone(), joint(cut(2), selected_loan.clone())),
                ],
            )],
            vec![],
        ],
        ..Default::default()
    });
    let factored = Arc::new(AllocationDeclaration {
        boundary: [
            vec![
                sealed_component(&[0], [(cut_reach.clone(), selected_cut.clone())]),
                sealed_component(&[1], [(loan_reach.clone(), selected_loan.clone())]),
            ],
            vec![],
        ],
        ..coupled.as_ref().clone()
    });

    let diamond = |test, support, post| {
        Lane::guarded(
            Guard::new([(test, true)]).unwrap(),
            sealed_product([(support, post)]),
        )
        .union(&reach_arm(test, false))
    };
    let cut_row = diamond(cut_test, 0, selected_cut.clone());
    let loan_row = diamond(loan_test, 1, selected_loan.clone());
    let both = Lane::compose_supports(vec![cut_row.clone(), loan_row.clone()]);
    assert_eq!(both.factors().len(), 2);
    for (seal, lane, rejection) in [
        (&coupled, cut_row, None),
        (&coupled, loan_row, None),
        (
            &coupled,
            both.clone(),
            Some("lacks a compatible declared boundary witness"),
        ),
        (&factored, both, None),
    ] {
        require_sealed_receipts(
            &sealed_row(seal, 6, Some(sealed_facts(seal, lane))),
            Some(0),
            false,
            rejection,
        );
    }

    let rows = [
        (SupportId(1), &selected_loan),
        (SupportId(0), &selected_cut),
    ];
    let facts = GuardFacts::default();
    assert!(
        !coupled.visit_matched_witnesses(false, &rows, &facts, |_, _| {
            panic!("neither witness covers both selected columns");
        })
    );
    let mut conditions = Vec::new();
    assert!(
        factored.visit_matched_witnesses(false, &rows, &facts, |group, witness| {
            conditions.push((group.supports.as_ref(), &witness.condition));
        })
    );
    assert_eq!(
        conditions,
        vec![
            (&[SupportId(0)][..], &cut_reach),
            (&[SupportId(1)][..], &loan_reach),
        ],
    );

    let cut_disproved = ProjectionCongruence::new(&coupled.ports)
        .close(&[(cut_test, false)])
        .unwrap();
    assert!(
        !coupled.visit_matched_witnesses(false, &rows[1..], &cut_disproved, |_, _| panic!(
            "the only witness covering the selected cut has a disproved condition"
        ),)
    );
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn sealed_boundary_admission_keeps_independent_conditions_linear() {
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };
    let _lock = lock_counter_test();
    let _capture = capture_counters_for_test();
    let measured = [
        FrontendCounter::BorrowAllocationAdmissions,
        FrontendCounter::BorrowAllocationSeals,
        FrontendCounter::BorrowAllocationPreflights,
        FrontendCounter::BorrowAllocationWitnessAttempts,
        FrontendCounter::BorrowAllocationJointBranches,
        FrontendCounter::BorrowAllocationFactorVisits,
    ];
    let result = Post {
        results: vec![(0, scalar(ScalarSource::Independent))],
        ..Default::default()
    };
    let offered = sealed_product([(0, result.clone())]);
    let condition = |port| Predicate::Writable(PortId(port));
    let guard = Guard::new([(condition(0), false)]).unwrap();
    let prerequisite = reach_arm(condition(0), false);
    for width in [4, 8, 16, 32] {
        let mut ports = value_ports(width).into_vec();
        ports.push(EntryPort::Terminal(width));
        let seal = AllocationDeclaration {
            ports: ports.into_boxed_slice(),
            port_supports: vec![SupportId(0); width + 1].into(),
            support_count: 1,
            observations: [(
                SupportId(0),
                EntryObservations {
                    identities: (0..width as u32).map(condition).collect(),
                    ..Default::default()
                },
            )]
            .into(),
            result_supports: [((false, 0), SupportId(0))].into(),
            outcome_reach: [returning_reach(), Lane::Bottom],
            boundary: [
                vec![sealed_component(
                    &[0],
                    (0..width as u32)
                        .map(|port| (reach_arm(condition(port), false), result.clone())),
                )],
                vec![],
            ],
            permissions: vec![PermissionRequirement {
                target: PermissionTarget::Cell(PortId(width as u32)),
                guard: Guard::default(),
                prefix: Some(prerequisite.clone()),
            }],
            executed_retention: [(0, prerequisite.clone())].into(),
            ..Default::default()
        };
        let mut guarded_pending = seal.clone();
        guarded_pending.outcome_reach[0] = prerequisite.clone();
        guarded_pending.boundary[0][0].alternatives.truncate(1);
        let guarded_pending = Arc::new(guarded_pending);
        let pending = sealed_row(&guarded_pending, width + 1, None);
        reset_frontend_counters();
        validate_call_allocation_transition(None, &pending, Some((Some(1), false))).unwrap();
        assert_eq!(frontend_counter_test_values(&measured), [0, 1, 1, 0, 1, 26]);

        let seal = Arc::new(seal);
        let pending = sealed_row(&seal, width + 1, None);
        for (lane, rejection, expected) in [
            (None, false, [0, 1, 1, 0, 0, 4 * width + 18]),
            (
                Some(Lane::guarded(guard.clone(), offered.clone())),
                false,
                [1, 1, 1, width, 2 * width + 1, 7 * width + 23],
            ),
            (
                Some(Lane::Returning(offered.clone())),
                true,
                [1, 1, 1, width, 5 * width + 2, 7 * width + 24],
            ),
        ] {
            let row = sealed_row(&seal, width + 1, lane.map(|lane| sealed_facts(&seal, lane)));
            reset_frontend_counters();
            let validation =
                validate_call_allocation_transition(Some(&pending), &row, Some((Some(1), false)));
            if rejection {
                let error = validation.expect_err("the all-writable presentation has no witness");
                assert!(
                    error
                        .message
                        .contains("lacks a compatible declared boundary witness"),
                    "{error:?}"
                );
            } else {
                validation.unwrap();
            }
            assert_eq!(
                frontend_counter_test_values(&measured),
                expected,
                "width {width}, rejection {rejection}"
            );
        }
    }
}

fn independent_scalar_result() -> Post {
    Post {
        results: vec![(0, scalar(ScalarSource::Independent))],
        ..Default::default()
    }
}

fn scalar_result_witness_seal(
    parameter_count: usize,
    conditions: impl IntoIterator<Item = Lane>,
) -> Arc<AllocationDeclaration> {
    let result = independent_scalar_result();
    Arc::new(AllocationDeclaration {
        ports: value_ports(parameter_count),
        port_supports: vec![SupportId(0); parameter_count].into(),
        support_count: 1,
        observations: [(
            SupportId(0),
            EntryObservations {
                identities: (0..parameter_count as u32)
                    .map(|port| Predicate::Writable(PortId(port)))
                    .collect(),
                ..Default::default()
            },
        )]
        .into(),
        result_supports: [((false, 0), SupportId(0))].into(),
        outcome_reach: [returning_reach(), Lane::Bottom],
        boundary: [
            vec![sealed_component(
                &[0],
                conditions
                    .into_iter()
                    .map(|condition| (condition, result.clone())),
            )],
            vec![],
        ],
        ..Default::default()
    })
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn sealed_boundary_admission_keeps_complementary_witness_pairs_linear() {
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };
    let _lock = lock_counter_test();
    let _capture = capture_counters_for_test();
    let measured = [
        FrontendCounter::BorrowAllocationFactorVisits,
        FrontendCounter::BorrowAllocationWitnessAttempts,
        FrontendCounter::BorrowAllocationJointBranches,
    ];
    for width in [4, 8, 16, 32] {
        // Each independent predicate supplies a complete proof by itself.
        let conditions = (0..width as u32).flat_map(|port| {
            [false, true].map(|truth| reach_arm(Predicate::Writable(PortId(port)), truth))
        });
        let seal = scalar_result_witness_seal(width, conditions);
        let [component] = seal.boundary[0].as_slice() else {
            panic!("expected a single boundary component");
        };
        assert_eq!(component.alternatives.len(), 2 * width);
        assert!(component.alternatives.iter().all(|witness| {
            witness.condition.factors().len() == 1 && witness.condition.decision_count() == 1
        }));
        let success = Lane::Returning(sealed_product([(0, independent_scalar_result())]));
        let row = sealed_row(&seal, width, Some(sealed_facts(&seal, success)));

        reset_frontend_counters();
        validate_call_allocation_transition(None, &row, Some((Some(1), false))).unwrap();

        let limits = [24 * width + 16, 4 * width, 8 * width + 8];
        for (index, (work, limit)) in frontend_counter_test_values(&measured)
            .into_iter()
            .zip(limits)
            .enumerate()
        {
            assert!(
                (1..=limit).contains(&work),
                "counter {index}: width {width}, observed {work}, limit {limit}"
            );
        }
    }
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn pending_seal_keeps_disjunctive_witness_shape_validation_factored() {
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };
    let _lock = lock_counter_test();
    let _capture = capture_counters_for_test();
    for width in [4, 8, 16, 32] {
        let condition = Lane::compose_supports(
            (0..width as u32)
                .map(|pair| {
                    reach_arm(Predicate::Writable(PortId(2 * pair)), true)
                        .union(&reach_arm(Predicate::Writable(PortId(2 * pair + 1)), true))
                })
                .collect(),
        );
        assert_eq!(condition.factors().len(), width);
        assert!(
            condition
                .factors()
                .iter()
                .all(|factor| factor.decision_count() == 2)
        );
        let seal = scalar_result_witness_seal(2 * width, [condition]);
        let pending = sealed_row(&seal, 2 * width, None);

        reset_frontend_counters();
        validate_call_allocation_transition(None, &pending, Some((Some(1), false))).unwrap();

        let counts = frontend_counter_test_values(&[
            FrontendCounter::BorrowAllocationFactorVisits,
            FrontendCounter::BorrowAllocationWitnessAttempts,
        ]);
        let limit = 16 * width + 16;
        assert!(
            (1..=limit).contains(&counts[0]),
            "width {width}, observed {} factor visits, limit {limit}",
            counts[0]
        );
        assert_eq!(counts[1], 0, "pending has no candidate posts to match");
    }
}

#[test]
fn sealed_boundary_admission_rejects_a_certificate_requiring_multiple_groups() {
    let a = Predicate::Writable(PortId(0));
    let b = Predicate::Writable(PortId(1));
    // These conditions cover every presentation together, but neither group
    // can prove coverage without the other group's guard.
    let neither = Lane::compose_supports(vec![reach_arm(a, false), reach_arm(b, false)]);
    assert_eq!(neither.factors().len(), 2);
    let seal = scalar_result_witness_seal(2, [reach_arm(a, true), reach_arm(b, true), neither]);
    let success = Lane::Returning(sealed_product([(0, independent_scalar_result())]));
    require_sealed_receipts(
        &sealed_row(&seal, 2, Some(sealed_facts(&seal, success))),
        Some(1),
        false,
        Some("lacks a compatible declared boundary witness"),
    );
}

#[test]
fn sealed_gateway_rejects_duplicate_terminal_replacements_as_shape() {
    let replacement = binary_effect(0);
    let seal = Arc::new(AllocationDeclaration {
        ports: Box::new([EntryPort::Terminal(0)]),
        port_supports: [SupportId(0)].into(),
        support_count: 1,
        outcome_reach: [returning_reach(), Lane::Bottom],
        boundary: [
            vec![sealed_component(
                &[0],
                [(returning_reach(), replacement.clone())],
            )],
            vec![],
        ],
        ..AllocationDeclaration::default()
    });
    // The same witness covers each edit in isolation, but the candidate can
    // only replace a terminal once in a single post.
    let mut duplicate = replacement.clone();
    duplicate.cells.extend_from_slice(&replacement.cells);
    for (post, rejection) in [
        (replacement, None),
        (
            duplicate,
            Some("invalid typed postcondition shape or reference"),
        ),
    ] {
        let success = Lane::Returning(sealed_product([(0, post)]));
        require_sealed_receipts(
            &sealed_row(&seal, 1, Some(sealed_facts(&seal, success))),
            Some(0),
            false,
            rejection,
        );
    }
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn pending_seal_checks_guarded_terminal_edit_with_disjoint_factors() {
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };
    let _lock = lock_counter_test();
    let _capture = capture_counters_for_test();
    for width in [4, 8, 16, 32] {
        let locals = 2 * (width - 1);
        let mut ports = value_ports(locals).into_vec();
        ports.push(EntryPort::Terminal(locals));
        let parameter_count = ports.len();
        let terminal = locals as u32;
        let writable = |port| Predicate::Writable(PortId(port));
        let local_factors = (0..terminal).step_by(2).map(|port| {
            reach_arm(writable(port), true).union(&reach_arm(writable(port + 1), true))
        });
        let seal = AllocationDeclaration {
            ports: ports.into_boxed_slice(),
            port_supports: vec![SupportId(0); parameter_count].into(),
            support_count: 1,
            observations: [(
                SupportId(0),
                EntryObservations {
                    identities: (0..=terminal).map(writable).collect(),
                    ..Default::default()
                },
            )]
            .into(),
            outcome_reach: [returning_reach(), Lane::Bottom],
            ..Default::default()
        };
        for terminal_writable in [true, false] {
            let condition = Lane::compose_supports(
                std::iter::once(reach_arm(writable(terminal), terminal_writable))
                    .chain(local_factors.clone())
                    .collect(),
            );
            assert_eq!(condition.factors().len(), width);
            let mut seal = seal.clone();
            seal.boundary[0] = vec![sealed_component(
                &[0],
                [(condition, binary_effect(terminal))],
            )];
            let pending = sealed_row(&Arc::new(seal), parameter_count, None);

            reset_frontend_counters();
            let result =
                validate_call_allocation_transition(None, &pending, Some((Some(0), false)));
            if terminal_writable {
                result.unwrap();
            } else {
                let error = result.expect_err("the witness replaces a read-only terminal");
                assert!(
                    error
                        .message
                        .contains("invalid typed postcondition shape or reference"),
                    "{error:?}"
                );
            }
            let counts = frontend_counter_test_values(&[
                FrontendCounter::BorrowAllocationFactorVisits,
                FrontendCounter::BorrowAllocationWitnessAttempts,
            ]);
            let factor_visits = counts[0];
            // Each local factor is visited in three incidence passes and at
            // all three cursor leaves. Only the terminal needs a shape walk.
            assert!(
                (6 * (width - 1) + 8..=16 * width + 16).contains(&factor_visits),
                "width {width}, writable {terminal_writable}: {factor_visits} factor visits"
            );
            assert_eq!(counts[1], 0, "pending has no candidate posts to match");
        }
    }
}
