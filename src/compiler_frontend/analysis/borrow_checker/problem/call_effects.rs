//! Call-effect summary translation.
//!
//! WHAT: translates retained and external call summaries into normalized argument
//!       access and result provenance.
//! WHY: keeping call-boundary projection separate leaves the problem builder focused on HIR
//!      traversal and event emission.

use super::super::events::AccessKind;
use super::super::origins::{CallResultProvenance, CallResultUnknownReason};
use super::{FunctionProblemBuilder, internal_failure};
use crate::compiler_frontend::builtins::CollectionBuiltinOp;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::external_packages::{
    CallTarget, ExternalAccessKind, ExternalReturnAlias,
};
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::hir_datatypes::classify_hir_type;
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::hir::utils::collect_structural_blocks;
#[cfg(test)]
use crate::compiler_frontend::public_call_summary::CallField;
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, Coverage, EntryPort, ExportPort, ObjectRef, OpaqueDestination, OutputPort, PortId,
    ScalarSource, TypedCallAllocationFacts, ValueSource,
    guard::{IdentityKind, Predicate, ProjectionCongruence},
    lane::{Lane, ReturningFactor},
};
use crate::compiler_frontend::public_call_summary::{
    FunctionReturnAliasSummary, PublicCallParameterAccess,
};

fn visit_selected_factors(
    lane: &Lane,
    congruence: &ProjectionCongruence,
    observe: impl FnMut(Predicate) -> Result<Option<bool>, InfrastructureFailure>,
    mut visit: impl FnMut(ReturningFactor<'_>),
) -> Result<(), InfrastructureFailure> {
    if lane.contains_ordered() {
        Lane::visit_compatible_factors(congruence, [lane], observe, |_, fronts| {
            for front in fronts {
                visit(*front);
            }
            Ok(())
        })
    } else {
        lane.visit_compatible(congruence, observe, |_, product| {
            visit(ReturningFactor::Snapshot(product));
            Ok(())
        })
    }
}

pub(super) fn typed_lane_has_opaque_stores(
    lane: &Lane,
    congruence: &ProjectionCongruence,
    observe: impl FnMut(Predicate) -> Result<Option<bool>, InfrastructureFailure>,
    mut represents_cell: impl FnMut(&CellPort) -> bool,
) -> Result<bool, InfrastructureFailure> {
    let caller_cell = |cell: &CellPort| match cell {
        CellPort::Terminal(_) => true,
        CellPort::Slot(wrapper) | CellPort::Edge(wrapper, _) => {
            matches!(wrapper, ObjectRef::Entry(_))
        }
    };
    let mut refused = false;
    visit_selected_factors(lane, congruence, observe, |front| {
        let product = match front {
            ReturningFactor::Snapshot(product) => product,
            ReturningFactor::Ordered(ordered) => {
                refused |= ordered.stream().operations().any(|(port, _)| {
                    let EntryPort::Edge(holder, selector) =
                        ordered.descriptor.ports[port.0 as usize]
                    else {
                        unreachable!("an admitted ordered stream names entry edges");
                    };
                    !represents_cell(&CellPort::Edge(ObjectRef::Entry(holder), selector))
                });
                return;
            }
        };
        refused |= product
            .components()
            .iter()
            .flat_map(|component| &component.alternatives)
            .any(|post| {
                post.bindings
                    .iter()
                    .any(|(wrapper, _)| matches!(wrapper, ObjectRef::Entry(_)))
                    || post
                        .cells
                        .iter()
                        .any(|(cell, _)| caller_cell(cell) && !represents_cell(cell))
                    || post
                        .families
                        .iter()
                        .any(|(family, _)| matches!(family.receiver, ObjectRef::Entry(_)))
                    || post
                        .coverage
                        .clauses()
                        .iter()
                        .any(|clause| match &clause.destination {
                            OpaqueDestination::WritableReach(_) => true,
                            OpaqueDestination::Location(location) => match location {
                                OutputPort::Result(_) => false,
                                OutputPort::Binding(wrapper) => {
                                    matches!(wrapper, ObjectRef::Entry(_))
                                }
                                OutputPort::Cell(cell) => caller_cell(cell),
                                OutputPort::Family(family) => {
                                    matches!(family.receiver, ObjectRef::Entry(_))
                                }
                            },
                        })
            });
    })?;
    Ok(refused)
}

#[cfg(test)]
#[test]
fn typed_store_refusal_is_limited_to_selected_guard_and_outcome() {
    use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
    use crate::compiler_frontend::public_call_summary::typed::{
        FamilyPort, FamilyPost, OpaqueClause, OpaqueSources, PortId, Post, ReachBound, ReachKind,
        SupportId, TypedCallAllocationFacts,
        guard::Guard,
        lane::{Component, Product},
    };
    let receiver = PortId(0);
    let writable = Predicate::Writable(receiver);
    let family = FamilyPort {
        receiver: ObjectRef::Entry(receiver),
        selector: CallField::Elem,
    };
    let opaque = |destination| Post {
        coverage: Coverage::Unresolved(vec![OpaqueClause {
            destination,
            access: Default::default(),
            sources: OpaqueSources::default(),
        }]),
        ..Default::default()
    };
    for (post, refuses_store) in [
        (
            Post {
                families: vec![(family, FamilyPost::ReplaceAll(Vec::new()))],
                ..Default::default()
            },
            true,
        ),
        (
            opaque(OpaqueDestination::Location(OutputPort::Cell(
                CellPort::Terminal(receiver),
            ))),
            true,
        ),
        (
            opaque(OpaqueDestination::WritableReach(ReachBound {
                roots: vec![receiver],
                region: ReachKind::Cell,
                types: vec![CanonicalTypeIdentity::string()],
            })),
            true,
        ),
        (
            opaque(OpaqueDestination::Location(OutputPort::Result(0))),
            false,
        ),
    ] {
        let product = Product::new(vec![Component {
            support: SupportId(0),
            alternatives: vec![post],
        }])
        .unwrap();
        let returning = Lane::Returning(Product::default());
        let facts = TypedCallAllocationFacts {
            success: Lane::guarded(Guard::new([(writable, true)]).unwrap(), product)
                .union(&returning),
            error: returning,
            ..Default::default()
        };
        for (error, writable, expected) in [
            (false, Some(true), refuses_store),
            (false, Some(false), false),
            (false, None, refuses_store),
            (true, Some(true), false),
        ] {
            assert_eq!(
                typed_lane_has_opaque_stores(
                    facts.lane(error),
                    ProjectionCongruence::empty(),
                    |_| Ok(writable),
                    |_| true
                )
                .unwrap(),
                expected
            );
        }
    }
}

#[cfg(test)]
#[test]
fn ordered_store_observer_refuses_only_reached_unrepresented_edges() {
    use crate::compiler_frontend::hir::ids::FunctionId;
    use crate::compiler_frontend::public_call_summary::typed::{
        SupportId,
        guard::Guard,
        lane::{OrderedDescriptor, OrderedFactor, OrderedProvider, OrderedStream, Product},
    };
    use std::sync::Arc;

    let holder = PortId(0);
    let step = PortId(1);
    let selector = CallField::Field(0);
    let ports = [
        EntryPort::Value {
            parameter: 0,
            path: Box::new([]),
        },
        EntryPort::Edge(holder, selector),
    ];
    let congruence = ProjectionCongruence::new(&ports);
    let ordered = Lane::Ordered(Arc::new(OrderedFactor {
        descriptor: Arc::new(OrderedDescriptor {
            provider: OrderedProvider::Local(FunctionId(0)),
            support_count: 1,
            ports: ports.into(),
            streams: Box::new([OrderedStream::Scalar {
                support: SupportId(0),
                ports: Box::new([step, step]),
                permissions: Box::new([]),
            }]),
            snapshot_cells: Box::new([]),
            result_supports: Box::new([]),
            helpers: Box::new([]),
        }),
        stream: 0,
    }));
    let writable = Predicate::Writable(holder);
    let reach = Lane::guarded(Guard::new([(writable, true)]).unwrap(), Product::default());
    let facts = TypedCallAllocationFacts {
        success: Lane::compose_supports(vec![ordered, reach]),
        support_count: 1,
        error: Lane::Returning(Product::default()),
        ..Default::default()
    };
    let cell = CellPort::Edge(ObjectRef::Entry(holder), selector);
    for (error, truth, represented, expected) in [
        (false, Some(true), false, true),
        (false, Some(true), true, false),
        (false, Some(false), false, false),
        (false, None, false, true),
        (true, Some(true), false, false),
    ] {
        assert_eq!(
            typed_lane_has_opaque_stores(
                facts.lane(error),
                &congruence,
                |_| Ok(truth),
                |actual| {
                    assert_eq!(actual, &cell);
                    represented
                }
            )
            .unwrap(),
            expected
        );
    }
    let reach_only = facts.success.project_components(&[], |_| true).unwrap();
    assert!(
        !typed_lane_has_opaque_stores(&reach_only, &congruence, |_| Ok(Some(true)), |_| false)
            .unwrap()
    );
}

impl<'a> FunctionProblemBuilder<'a> {
    pub(super) fn call_effect(
        &self,
        target: &CallTarget,
        args: &[HirValueId],
        results: &[HirLocalDestination],
        success: bool,
    ) -> Result<(Vec<AccessKind>, CallResultProvenance, bool), InfrastructureFailure> {
        let argument_count = args.len();
        if let CallTarget::External(id) = target {
            let Some(registry) = self.external_registry else {
                return Ok((
                    vec![AccessKind::Exclusive; argument_count],
                    CallResultProvenance::Unknown(CallResultUnknownReason::OpaqueExternal),
                    argument_count != 0,
                ));
            };
            let Some(definition) = registry.get_function_by_id(*id) else {
                return Err(internal_failure(format!(
                    "Boracle problem extraction cannot resolve external call {:?}",
                    id
                )));
            };
            let accesses = definition
                .parameters
                .iter()
                .map(|parameter| match parameter.access_kind {
                    ExternalAccessKind::Shared => AccessKind::Shared,
                    ExternalAccessKind::Mutable => AccessKind::Exclusive,
                })
                .collect::<Vec<_>>();
            if accesses.len() != argument_count {
                return Err(internal_failure(format!(
                    "Boracle external call {:?} has {} arguments but metadata has {} parameters",
                    id,
                    argument_count,
                    accesses.len()
                )));
            }
            let unknown = CallResultProvenance::Unknown(CallResultUnknownReason::OpaqueExternal);
            let provenance = match (success, definition.hir_return_sources()) {
                (true, [slot]) => match &slot.alias {
                    ExternalReturnAlias::Fresh => CallResultProvenance::Fresh,
                    ExternalReturnAlias::AliasArgs(indices) => {
                        CallResultProvenance::AliasParams(indices.as_slice().into())
                    }
                },
                // A single origin cannot model independent or correlated native slots.
                _ => unknown,
            };
            let opaque_stores = match CollectionBuiltinOp::from_external_function_id(*id) {
                // Encoding writes bytes, not edges to any of the operands.
                Some(operation) => {
                    success
                        && operation.requires_mutable_receiver()
                        && !operation.is_byte_encoding()
                }
                None => accesses.contains(&AccessKind::Exclusive),
            };
            return Ok((accesses, provenance, opaque_stores));
        }

        let local = match target {
            CallTarget::Local(id) => self
                .module
                .functions
                .iter()
                .find(|function| function.id == *id),
            _ => None,
        };
        let summary = match target {
            CallTarget::Local(id) => self.local_summaries.and_then(|summaries| summaries.get(id)),
            CallTarget::CrossModule(id) => self.module.imported_call_summaries.get(id),
            CallTarget::ModulePrivate(id) => self.module.module_private_call_summaries.get(id),
            CallTarget::Generated(id) => self.module.generated_call_summaries.get(id.as_ref()),
            CallTarget::Callback(id) => self.module.callback_call_summaries.get(id),
            CallTarget::External(_) => None,
        };
        let Some(summary) = summary else {
            if let CallTarget::CrossModule(id) = target {
                return Err(internal_failure(format!(
                    "Boracle problem extraction is missing the provider call summary for imported function {id:?}"
                )));
            }
            if let Some(function) = local {
                let accesses = self.local_parameter_accesses(function, argument_count)?;
                let opaque_stores = accesses.contains(&AccessKind::Exclusive)
                    && (!results.is_empty()
                        || !self.proves_only_scalar_stores(function, args, &accesses)?);
                return Ok((
                    accesses,
                    CallResultProvenance::Unknown(CallResultUnknownReason::MissingSummary),
                    opaque_stores,
                ));
            }
            return Ok((
                // Missing call metadata must not under-approximate a mutable callee. The
                // reference path prefers conservative false positives over proving that an
                // unresolved boundary is shared.
                vec![AccessKind::Exclusive; argument_count],
                CallResultProvenance::Unknown(CallResultUnknownReason::MissingSummary),
                argument_count != 0,
            ));
        };
        if summary.parameters.len() != argument_count {
            return Err(internal_failure(format!(
                "Boracle call summary for {target:?} has {} parameters but call has {argument_count} arguments",
                summary.parameters.len()
            )));
        }
        let accesses = summary
            .parameters
            .iter()
            .map(|parameter| match parameter.access {
                PublicCallParameterAccess::Mutable => AccessKind::Exclusive,
                PublicCallParameterAccess::Shared => AccessKind::Shared,
            })
            .collect::<Vec<_>>();
        let (provenance, opaque_stores) = match &summary.return_alias {
            FunctionReturnAliasSummary::Known(facts) => {
                let lane = facts.lane(!success);
                let parameter = |port: PortId| port.parameter(&facts.ports);
                let observe = |predicate| {
                    Ok(match predicate {
                        Predicate::Writable(port) => {
                            (accesses[parameter(port)] == AccessKind::Shared).then_some(false)
                        }
                        Predicate::Equal(IdentityKind::Wrapper, left, right) => {
                            let a = self.module.expressions.expression(args[parameter(left)]);
                            let b = self.module.expressions.expression(args[parameter(right)]);
                            match (&a.kind, &b.kind) {
                                (HirExpressionKind::Load(a), HirExpressionKind::Load(b))
                                    if a.root == b.root
                                        && a.projections.is_empty()
                                        && b.projections.is_empty() =>
                                {
                                    Some(true)
                                }
                                _ => None,
                            }
                        }
                        _ => None,
                    })
                };
                let congruence = ProjectionCongruence::new(&facts.ports);
                let provenance = if results.len() == 1 {
                    lane_root_provenance(facts, lane, &congruence, observe)?
                } else {
                    CallResultProvenance::Unknown(CallResultUnknownReason::SummaryUnknown)
                };
                let opaque_stores =
                    typed_lane_has_opaque_stores(lane, &congruence, observe, |cell| {
                        let (CellPort::Terminal(port) | CellPort::Slot(ObjectRef::Entry(port))) =
                            cell
                        else {
                            return false;
                        };
                        self.type_environment.is_some_and(|types| {
                            classify_hir_type(
                                self.module
                                    .expressions
                                    .expression(args[parameter(*port)])
                                    .ty,
                                types,
                            )
                            .is_ok_and(|shape| !shape.has_in_place_mutation_surface())
                        })
                    })?;
                (provenance, opaque_stores)
            }
            FunctionReturnAliasSummary::Pending => (
                CallResultProvenance::Unknown(CallResultUnknownReason::MissingSummary),
                accesses.contains(&AccessKind::Exclusive),
            ),
        };
        Ok((accesses, provenance, opaque_stores))
    }

    /// A summary-less, resultless call can still prove that it only changes scalar
    /// payloads in existing cells. Leave any delegated or graph-changing effect opaque.
    fn proves_only_scalar_stores(
        &self,
        function: &HirFunction,
        args: &[HirValueId],
        accesses: &[AccessKind],
    ) -> Result<bool, InfrastructureFailure> {
        let Some(types) = self.type_environment else {
            return Ok(false);
        };
        for (&argument, &access) in args.iter().zip(accesses) {
            if access == AccessKind::Exclusive
                && classify_hir_type(self.module.expressions.expression(argument).ty, types)?
                    .has_in_place_mutation_surface()
            {
                return Ok(false);
            }
        }
        Ok(collect_structural_blocks(self.module, function.entry)
            .into_iter()
            .all(|id| {
                self.module.block(id).is_some_and(|block| {
                    !matches!(
                        block.terminator,
                        HirTerminator::Invoke {
                            operation: HirFallibleOperation::Call { .. }
                                | HirFallibleOperation::MapOp { .. },
                            ..
                        } | HirTerminator::NeverCall { .. }
                    ) && block
                        .statements
                        .iter()
                        .all(|statement| match statement.kind {
                            HirStatementKind::Call { .. }
                            | HirStatementKind::MapOp { .. }
                            | HirStatementKind::PushRuntimeFragment { .. } => false,
                            HirStatementKind::Write {
                                target: target @ HirWriteTarget::AssignPlace(_),
                                value,
                            } => {
                                let value = self.module.expressions.expression(value);
                                value.value_kind == ValueKind::Const
                                    || matches!(value.kind, HirExpressionKind::FixedScalar(_))
                                    || target.is_direct_self_update_of(value)
                            }
                            _ => true,
                        })
                })
            }))
    }
}

/// The reference event can carry one root origin, not a correlated graph.
fn lane_root_provenance(
    facts: &TypedCallAllocationFacts,
    lane: &Lane,
    congruence: &ProjectionCongruence,
    observe: impl FnMut(Predicate) -> Result<Option<bool>, InfrastructureFailure>,
) -> Result<CallResultProvenance, InfrastructureFailure> {
    let mut fresh = false;
    let mut unknown = false;
    let mut indices = Vec::new();
    visit_selected_factors(lane, congruence, observe, |front| {
        let ReturningFactor::Snapshot(product) = front else {
            // Independent result values, if any, are separate snapshot rows.
            return;
        };
        for post in product
            .components()
            .iter()
            .flat_map(|component| &component.alternatives)
        {
            if !matches!(post.coverage, Coverage::Complete) {
                unknown = true;
                continue;
            }
            for (slot, value) in &post.results {
                if *slot != 0 || !value.dependencies.is_empty() {
                    unknown = true;
                    continue;
                }
                match &value.source {
                    ValueSource::Scalar(ScalarSource::Independent) => fresh = true,
                    ValueSource::Allocation(ObjectRef::Exact(ExportPort::Result(path)))
                        if path.slot == 0 && path.path.is_empty() =>
                    {
                        fresh = true
                    }
                    ValueSource::Allocation(ObjectRef::Entry(port))
                    | ValueSource::Scalar(ScalarSource::EntryValue(port)) => {
                        match &facts.ports[port.0 as usize] {
                            EntryPort::Value { parameter, path } if path.is_empty() => {
                                indices.push(*parameter)
                            }
                            _ => unknown = true,
                        }
                    }
                    _ => unknown = true,
                }
            }
        }
    })?;
    Ok(if !unknown && fresh && indices.is_empty() {
        CallResultProvenance::Fresh
    } else if !unknown && !fresh && !indices.is_empty() {
        indices.sort_unstable();
        indices.dedup();
        CallResultProvenance::AliasParams(indices.into_boxed_slice())
    } else {
        CallResultProvenance::Unknown(CallResultUnknownReason::SummaryUnknown)
    })
}
