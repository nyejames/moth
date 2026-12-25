//! Publishes what an invocation through a callback binding may assume.
//!
//! WHAT: turns each callback parameter into the one call contract that HIR calls through it share.
//! WHY: a receiver never knows which body it was given, so its contract comes from the parameter
//!      alone. Every closure admitted there is checked against the same contract.

use rustc_hash::FxHashMap;
use std::collections::hash_map::Entry;

use crate::compiler_frontend::ast::generic_functions::registered_type_projection;
use crate::compiler_frontend::ast::statements::functions::CallbackContract;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeIdentity, project_type_id_to_canonical_identity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::execution_constraints::ExecutionConstraint;
use crate::compiler_frontend::external_packages::{CallTarget, CallbackContractId};
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;
use crate::compiler_frontend::hir::functions::HirFunctionReturnContract;
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::hir_datatypes::{
    HirTypeClass, classify_hir_type, reachable_types,
};
use crate::compiler_frontend::public_call_summary::typed::guard::Guard;
use crate::compiler_frontend::public_call_summary::typed::lane::{Component, Lane, Product};
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, Coverage, EntryPort, ObjectRef, OpaqueClause, OpaqueDestination,
    OpaqueSource, OpaqueSources, OutputPort, PathAccess, Permission, PermissionRequirement,
    PermissionTarget, PortId, Post, ReachBound, ReachKind, ReceiverDependency, ScalarSource,
    SupportId, TypedCallAllocationFacts, ValueRef, ValueSource,
};
use crate::compiler_frontend::public_call_summary::{
    FunctionReturnAliasSummary, PublicCallMutationEffect, PublicCallParameterAccess,
    PublicCallParameterSummary, PublicCallSummary,
};
use crate::compiler_frontend::symbols::path_interner::PathId;

impl HirBuilder<'_> {
    pub(super) fn register_callback_contract(
        &mut self,
        binding: PathId,
        type_id: TypeId,
        contract: &CallbackContract,
    ) -> Result<(), HirConstructionFailure> {
        let returns = self.lower_return_contract(&contract.signature.return_contract)?;
        let inputs = contract
            .signature
            .parameters
            .iter()
            .map(|input| (input.type_id, input.value_mode.is_mutable()));
        // A closure may only store an exclusive input in another one. It must copy its captures
        // and the inputs it reads, so neither they nor the callee lend anything.
        let inputs: Vec<_> = std::iter::once((type_id, false))
            .chain(inputs)
            .map(|(ty, is_mutable)| {
                let written = if is_mutable {
                    reachable_types(ty, &self.type_environment)
                } else {
                    Vec::new()
                };
                OpaqueInput {
                    ty,
                    lent: written.clone(),
                    written,
                }
            })
            .collect();
        let mut summary = self.opaque_summary(&inputs, &returns)?;
        let required = contract.constraints;
        summary.may_fail = !required.contains(ExecutionConstraint::NotFail);
        summary.may_trap = summary.may_fail;
        // An invocation that can't fail needs no failure edge, though its result still arrives
        // in the carrier that every callback of this type returns.
        summary.escapes_builtin_failure &= summary.may_fail;
        summary.uses_fast_semantics = !required.contains(ExecutionConstraint::NotUseFastMath);
        let id = self.publish_opaque_contract(summary, returns)?;
        self.module
            .callback_names
            .insert(id, self.symbol_name_for_diagnostics(&binding));
        self.callbacks_by_name.insert(binding, id);
        Ok(())
    }

    pub(in crate::compiler_frontend::hir) fn publish_opaque_contract(
        &mut self,
        summary: PublicCallSummary,
        returns: HirFunctionReturnContract,
    ) -> Result<CallbackContractId, HirConstructionFailure> {
        let id = u32::try_from(self.module.callback_call_summaries.len())
            .map(CallbackContractId)
            .map_err(|_| {
                InfrastructureFailure::internal(
                    CompilerStage::HirConstruction,
                    "a module has too many callback slots",
                )
            })?;
        self.module.callback_call_summaries.insert(id, summary);
        self.module
            .call_result_contracts
            .insert(CallTarget::Callback(id), returns);
        Ok(id)
    }

    /// The effects of a body known only by the types it writes and lends.
    pub(in crate::compiler_frontend::hir) fn opaque_summary(
        &self,
        inputs: &[OpaqueInput],
        returns: &HirFunctionReturnContract,
    ) -> Result<PublicCallSummary, HirConstructionFailure> {
        let mut parameters = Vec::new();
        let mut ports = Vec::new();
        let mut readable = OpaqueSources::default();
        let mut graphs = Vec::new();
        let mut heap = Vec::new();
        let mut callbacks = Vec::new();
        let mut writes = Post::default();
        let mut permissions = Vec::new();
        for (parameter, input) in inputs.iter().enumerate() {
            let exclusive = !input.written.is_empty();
            parameters.push(PublicCallParameterSummary {
                access: if exclusive {
                    PublicCallParameterAccess::Mutable
                } else {
                    PublicCallParameterAccess::Shared
                },
                mutation: if exclusive {
                    PublicCallMutationEffect::Writes
                } else {
                    PublicCallMutationEffect::NoWrite
                },
            });
            let class = classify_hir_type(input.ty, &self.type_environment)?;
            let is_allocation = class.has_in_place_mutation_surface();
            let port = PortId(ports.len() as u32);
            if is_allocation || class == HirTypeClass::Function {
                ports.push(EntryPort::Value {
                    parameter,
                    path: Box::default(),
                });
                readable.dependencies.push(OpaqueSource::Value(port));
                if !is_allocation && !input.lent.is_empty() {
                    callbacks.push((parameter, OpaqueSource::Value(port)));
                }
            } else if exclusive {
                ports.push(EntryPort::Terminal(parameter));
                writes.cells.push((
                    CellPort::Terminal(port),
                    CellPost::WeakJoin(vec![Some(independent_scalar())]),
                ));
                permissions.push(PermissionRequirement {
                    target: PermissionTarget::Cell(port),
                    guard: Guard::default(),
                    prefix: None,
                });
            }
            // A callback lends only what it captured. An argument also lends itself.
            if is_allocation {
                graphs.push(ObjectRef::Entry(port));
                heap.push((parameter, port, input));
            }
        }
        if !graphs.is_empty() {
            readable.loans.push(ReceiverDependency::Graph(graphs));
        }
        let mut stores = Vec::new();
        let mut may_retain = Vec::new();
        if heap.iter().any(|(.., input)| !input.written.is_empty()) {
            self.opaque_stores(
                &heap,
                &callbacks,
                &mut stores,
                &mut permissions,
                &mut may_retain,
            )?;
        }

        let ordinary = returns.ordinary();
        let success = match ordinary {
            Some(returns) => self.opaque_outcome(returns.success(), &readable, &writes, &stores)?,
            None => Lane::Bottom,
        };
        let error = match ordinary.and_then(|returns| returns.error()) {
            Some(error) => self.opaque_outcome(&[error], &readable, &writes, &stores)?,
            None => Lane::Bottom,
        };

        Ok(PublicCallSummary {
            parameters,
            return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports,
                support_count: 1,
                success,
                error,
                may_retain,
                permissions,
            })),
            // The calling convention follows the function type alone. A callback that cannot fail
            // may be forwarded to a slot that allows failure, and both must read one carrier.
            escapes_builtin_failure: ordinary.is_some_and(|returns| !returns.is_fallible()),
            uses_fast_semantics: false,
            may_trap: false,
            may_fail: false,
            may_suspend: false,
        })
    }

    /// Every store that these inputs allow into the ones a body writes.
    ///
    /// WHAT: anywhere an input reaches a type that the body writes, the body may store any value
    ///       of that type that some input lends. It may also store a fresh value around anything
    ///       lent that such a value can contain. What comes from an input that the body only
    ///       reads, or from a callback, can't be written where it is stored. A stored callback
    ///       result also keeps the callback's loans.
    fn opaque_stores(
        &self,
        heap: &[(usize, PortId, &OpaqueInput)],
        callbacks: &[(usize, OpaqueSource)],
        stores: &mut Vec<OpaqueClause>,
        permissions: &mut Vec<PermissionRequirement>,
        may_retain: &mut Vec<usize>,
    ) -> Result<(), HirConstructionFailure> {
        let types = &self.type_environment;
        let external_packages = self.external_packages.ok_or_else(|| {
            InfrastructureFailure::hir_transformation("HIR lowering has no external registry")
        })?;
        let projection = registered_type_projection(types, external_packages);
        let mut names = FxHashMap::default();
        for (.., input) in heap {
            for &ty in input.written.iter().chain(&input.lent) {
                if let Entry::Vacant(name) = names.entry(ty) {
                    let class = classify_hir_type(ty, types)?;
                    let identity = project_type_id_to_canonical_identity(ty, types, &projection)?;
                    name.insert((identity, class.has_in_place_mutation_surface()));
                }
            }
        }
        let bound = |port, mut types: Vec<CanonicalTypeIdentity>| {
            types.sort_unstable();
            ReachBound {
                roots: vec![port],
                region: ReachKind::EntryStructure,
                types,
            }
        };
        for &(root, port, input) in heap {
            if input.written.is_empty() {
                continue;
            }
            let written = input.written.iter().map(|ty| names[ty].0.clone()).collect();
            permissions.push(PermissionRequirement {
                target: PermissionTarget::Reach(bound(port, written)),
                guard: Guard::default(),
                prefix: None,
            });
            let mut scalars = Vec::new();
            for &stored in &input.written {
                let (identity, is_allocation) = &names[&stored];
                if !is_allocation {
                    scalars.push(identity.clone());
                    continue;
                }
                let contents = reachable_types(stored, types);
                let mut values = Vec::new();
                let mut borrowed = Vec::new();
                for &(parameter, source, input) in heap {
                    let shared: Vec<_> = input
                        .lent
                        .iter()
                        .filter(|ty| names[ty].1 && contents.contains(ty))
                        .map(|ty| names[ty].0.clone())
                        .collect();
                    if !shared.is_empty() {
                        // The body only reads this input, so nothing it stores can write it.
                        let sources = if input.written.is_empty() {
                            &mut borrowed
                        } else {
                            &mut values
                        };
                        sources.push(OpaqueSource::Reach(bound(source, shared)));
                        if parameter != root {
                            may_retain.push(parameter);
                        }
                    }
                }
                let destination =
                    OpaqueDestination::WritableReach(bound(port, vec![identity.clone()]));
                if !callbacks.is_empty() || !borrowed.is_empty() {
                    stores.push(OpaqueClause {
                        destination: destination.clone(),
                        access: PathAccess {
                            restriction: Some(Permission::ReadOnly),
                            derived_from: None,
                        },
                        sources: OpaqueSources {
                            values: borrowed,
                            dependencies: callbacks
                                .iter()
                                .map(|(_, loans)| loans.clone())
                                .collect(),
                            ..Default::default()
                        },
                    });
                    may_retain.extend(callbacks.iter().map(|(parameter, _)| *parameter));
                }
                stores.push(OpaqueClause {
                    destination,
                    access: PathAccess::default(),
                    sources: OpaqueSources {
                        values,
                        ..Default::default()
                    },
                });
            }
            if !scalars.is_empty() {
                stores.push(OpaqueClause {
                    destination: OpaqueDestination::WritableReach(bound(port, scalars)),
                    access: PathAccess::default(),
                    sources: OpaqueSources::default(),
                });
            }
        }
        may_retain.sort_unstable();
        may_retain.dedup();
        Ok(())
    }

    /// Writes, and results that may borrow from anything the invocation could read.
    fn opaque_outcome(
        &self,
        results: &[TypeId],
        readable: &OpaqueSources,
        writes: &Post,
        stores: &[OpaqueClause],
    ) -> Result<Lane, HirConstructionFailure> {
        let mut post = writes.clone();
        let mut clauses = stores.to_vec();
        for (slot, ty) in results.iter().enumerate() {
            if classify_hir_type(*ty, &self.type_environment)?.has_in_place_mutation_surface() {
                clauses.push(OpaqueClause {
                    destination: OpaqueDestination::Location(OutputPort::Result(slot)),
                    access: PathAccess {
                        restriction: Some(Permission::ReadOnly),
                        derived_from: None,
                    },
                    sources: readable.clone(),
                });
            } else {
                post.results.push((slot, independent_scalar()));
            }
        }
        clauses.sort_unstable();
        clauses.dedup();
        if !clauses.is_empty() {
            post.coverage = Coverage::Unresolved(clauses);
        }
        Ok(Lane::Returning(Product::from_component(Component {
            support: SupportId(0),
            alternatives: vec![post],
        })))
    }
}

fn independent_scalar() -> ValueRef {
    ValueRef {
        source: ValueSource::Scalar(ScalarSource::Independent),
        access: PathAccess::default(),
        dependencies: Vec::new(),
    }
}

/// What a body that its caller can't see may do with one of its inputs.
pub(in crate::compiler_frontend::hir) struct OpaqueInput {
    pub(in crate::compiler_frontend::hir) ty: TypeId,
    /// Types the body may replace or edit inside this input.
    pub(in crate::compiler_frontend::hir) written: Vec<TypeId>,
    /// Types the body may take from this input and store elsewhere without copying. A callback
    /// lends its results.
    pub(in crate::compiler_frontend::hir) lent: Vec<TypeId>,
}
