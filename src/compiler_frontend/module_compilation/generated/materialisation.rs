//! Materialising one concrete generic request to a completed sidecar.
//!
//! WHAT: resolves the declaring template, materialises its AST for the requested identity, drives
//!       nested requests depth-first, lowers and borrow-validates the generated HIR, collects its
//!       link facts and external imports, then completes the request in the module transaction.
//! WHY:  every step here is compiler semantics over compiler state. Stage 0 supplies the immutable
//!       provider-materialisation registry and receives the finished delta; it never mutates
//!       generated HIR or reruns generated borrow analysis.

use crate::compiler_frontend::CompilerFrontend;
use crate::compiler_frontend::analysis::numeric_proofs::NumericProofs;
use crate::compiler_frontend::ast::ast_nodes::AstFunctionIdentity;
use crate::compiler_frontend::ast::authored_failure_validation::{
    AuthoredFailureCallee, AuthoredFailureValidation,
};
use crate::compiler_frontend::ast::expressions::failure_classification::AuthoredFailureEquation;
use crate::compiler_frontend::ast::generic_functions::{
    GenericMaterialisationPurpose, MaterialisedGenericAst, MaterialisedGenericBody,
    ModuleMaterialisationInput, ModuleMaterialisationPreparation,
    recursive_generic_function_instantiation,
};
use crate::compiler_frontend::ast::{Ast, AstBuildResult};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{CompilerStage, DiagnosticBag, PreparedFailure};
use crate::compiler_frontend::execution_constraints::{SelectedMethod, SelectedMethodConstraint};
use crate::compiler_frontend::hir::failure_facts::HirBuiltinFailureBoundary;
use crate::compiler_frontend::hir::functions::HirFunctionOriginLookup;
use crate::compiler_frontend::hir::reachability::{
    collect_module_function_link_facts, collect_reachability_from_function_link_facts,
};
use crate::compiler_frontend::module_compilation::artefact::{
    Module, ModuleCompilerMetadata, ModuleExecutable, ModuleLinkFacts,
};
use crate::compiler_frontend::module_compilation::context::ModuleCompilationContext;
use crate::compiler_frontend::module_compilation::external_imports::{
    collect_external_import_candidates_for_packages, collect_external_import_package_ids,
};
use crate::compiler_frontend::module_compilation::generated::artefacts::GeneratedFunctionSidecar;
use crate::compiler_frontend::module_compilation::generated::convergence::{
    MethodConstraintSelections, generated_root_summary,
};
use crate::compiler_frontend::module_compilation::generated::never_proofs::GeneratedNeverProofs;
use crate::compiler_frontend::module_compilation::generated::provider_materialisations::{
    DeclaringMaterialisation, declaring_materialisation,
};
use crate::compiler_frontend::module_compilation::generated::requests::{
    PendingMethodConstraint, bind_selected_method_consumers, install_generated_request_contracts,
    register_generated_requests,
};
use crate::compiler_frontend::module_compilation::generated::transaction::{
    GeneratedFunctionTransaction, GeneratedRequestEntry, GeneratedRequestFacts, GeneratedRequestId,
    GeneratedRequestVisit,
};
use crate::compiler_frontend::module_compilation::stages::{lower_hir, seed_call_summaries};
use crate::compiler_frontend::module_metadata::HirLoweringResult;
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity,
};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};

use crate::compiler_frontend::symbols::path_interner::PathId;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::Arc;

/// One suspended depth-first visit. Keep the exact requester for nested calls and lower the
/// parent only after its children, without retaining one native frame per instance.
struct PendingGeneratedBody {
    request_id: GeneratedRequestId,
    identity: GeneratedFunctionIdentity,
    generated_ast: Ast,
    module_resources: Rc<RefCell<ModuleResourceTable>>,
    declaring_source_identity_handle: FrozenIdentityHandle,
    instance_path: PathId,
    failure_validation: GeneratedFailureValidation,
    selected_method_constraints: Vec<PendingMethodConstraint>,
    nested: Option<(
        ModuleMaterialisationPreparation,
        std::vec::IntoIter<GeneratedRequestVisit>,
    )>,
    retain_nested_requester: bool,
}

/// The identity and call-site span one generated request needs while materialising.
pub(super) struct MaterialisingRequest {
    pub(super) identity: GeneratedFunctionIdentity,
    pub(super) call_span: Option<SourceSpan>,
    #[cfg(feature = "timers")]
    pub(super) timing_context: Option<crate::timing::TimingContext>,
}

pub(super) struct GeneratedFailureValidation {
    pub(super) instance_path: PathId,
    pub(super) equation: AuthoredFailureEquation,
    /// Closures in the body, by path. The body's own equation leaves them out.
    pub(super) closures: FxHashMap<PathId, AuthoredFailureEquation>,
    pub(super) callees: FxHashMap<PathId, AuthoredFailureCallee>,
    /// Filled only by an inactive failure demand, not by detaching the equation.
    pub(super) projected_requests: FxHashMap<PathId, GeneratedFunctionIdentity>,
    pub(super) requester: Option<ModuleMaterialisationPreparation>,
    pub(super) source_owner: FrozenIdentityHandle,
}

/// A generated body with inactive obligations, or the path of a closure in that body.
pub(super) type GeneratedObligationOwner = (GeneratedFunctionIdentity, Option<PathId>);

/// Proof owner and immediate incoming edge, including intermediate executable calls.
#[derive(Clone, Copy)]
struct MethodProofAncestry {
    root: GeneratedRequestId,
    consumer: Option<GeneratedRequestId>,
}

/// Detached authored facts from every sidecar produced by the existing transaction.
///
/// Both executable and assertion-validation requests materialise source owners. Pure failure
/// demands use the separate detacher and contribute equations without adding source owners here.
pub(in crate::compiler_frontend::module_compilation) struct SelectedGeneratedFailureFacts {
    entries: FxHashMap<GeneratedFunctionIdentity, GeneratedFailureValidation>,
    method_proof_ancestry: FxHashMap<GeneratedRequestId, MethodProofAncestry>,
    /// Each pending selection uses the requester retained in its entry.
    method_constraints: FxHashMap<GeneratedFunctionIdentity, MethodConstraintSelections>,
}

impl SelectedGeneratedFailureFacts {
    pub(in crate::compiler_frontend::module_compilation) fn new() -> Self {
        Self {
            entries: FxHashMap::default(),
            method_proof_ancestry: FxHashMap::default(),
            method_constraints: FxHashMap::default(),
        }
    }

    pub(super) fn has_method_constraints(&self) -> bool {
        !self.method_constraints.is_empty()
    }

    pub(super) fn method_projection_inputs(
        &mut self,
        identity: &GeneratedFunctionIdentity,
    ) -> Option<(&mut MethodConstraintSelections, &GeneratedFailureValidation)> {
        Some((
            self.method_constraints.get_mut(identity)?,
            &self.entries[identity],
        ))
    }

    pub(super) fn take_method_constraints(
        &mut self,
    ) -> FxHashMap<GeneratedFunctionIdentity, MethodConstraintSelections> {
        // No owner-local selections outlive the proof-reachability barrier.
        self.method_constraints
            .retain(|_, checks| matches!(checks, MethodConstraintSelections::Resolved(_)));
        std::mem::take(&mut self.method_constraints)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "proof roots reuse the active materialisation transaction and compiler owners"
    )]
    /// Resolve obligations only after callable recursion has unwound and latent catch
    /// edges have settled. A proof may call its consumer without forming a call cycle.
    pub(super) fn materialise_method_proofs(
        &mut self,
        active: &rustc_hash::FxHashSet<GeneratedFunctionIdentity>,
        base_checks: &[SelectedMethodConstraint],
        base_requester: &ModuleMaterialisationPreparation,
        context: &ModuleCompilationContext<'_>,
        transaction: &mut GeneratedFunctionTransaction<'_>,
        never_proofs: &mut GeneratedNeverProofs,
        compiler: &mut CompilerFrontend<'_>,
        #[cfg(feature = "timers")] timing_context: Option<crate::timing::TimingContext>,
    ) -> Result<bool, PreparedFailure> {
        let mut owners = self
            .method_constraints
            .keys()
            .filter(|identity| active.contains(*identity))
            .cloned()
            .collect::<Vec<_>>();
        owners.sort_unstable();
        let mut added = false;
        for owner in std::iter::once(None).chain(owners.iter().map(Some)) {
            let checks = owner.map_or(base_checks, |identity| {
                self.method_constraints[identity].resolved()
            });
            let source_owner = owner.map_or(&base_requester.frozen_identity_handle, |identity| {
                &self.entries[identity].source_owner
            });
            let ids = transaction.register_requests(checks.iter().filter_map(|check| {
                let SelectedMethod::Generic(identity) = &check.method else {
                    return None;
                };
                Some(GeneratedRequestFacts {
                    identity: identity.clone(),
                    display_name: identity.declaration().defining_name().to_owned(),
                    call_span: Some((check.site.span, source_owner)),
                })
            }));
            if ids.is_empty() {
                continue;
            }
            let requester = owner.map(|identity| {
                self.entries
                    .get_mut(identity)
                    .and_then(|entry| entry.requester.take())
                    .expect("selected method retains its requester until proof validation")
            });
            let consumer = owner.and_then(|identity| transaction.request_id(identity));

            for root in ids {
                materialise_generated_request(
                    context,
                    GeneratedRequestVisit {
                        id: root,
                        call_span: None,
                    },
                    transaction,
                    self,
                    requester.as_ref().unwrap_or(base_requester),
                    never_proofs,
                    compiler,
                    Some(MethodProofAncestry { root, consumer }),
                    #[cfg(feature = "timers")]
                    timing_context,
                )?;
            }
            if let Some(identity) = owner {
                self.entries
                    .get_mut(identity)
                    .expect("proof owner remains in the transaction")
                    .requester = requester;
            }
            added = true;
        }
        Ok(added)
    }

    fn expands_method_proof(
        &self,
        request: GeneratedRequestId,
        edge: MethodProofAncestry,
        transaction: &GeneratedFunctionTransaction<'_>,
    ) -> bool {
        debug_assert_eq!(request, edge.root);
        let identity = transaction.identity(request);
        // Compare the whole resolved call path between proof roots. A common
        // relay can be reached by different receiver implementations, each of
        // which is allowed to wrap its input before selecting the next one.
        let callers = |edge: MethodProofAncestry| {
            std::iter::successors(edge.consumer, |id| {
                let parent = self.method_proof_ancestry.get(id)?;
                (parent.root != *id).then_some(parent.consumer).flatten()
            })
            .map(|id| transaction.identity(id).declaration())
        };
        let previous_root = |edge: MethodProofAncestry| {
            self.method_proof_ancestry
                .get(&edge.consumer?)
                .map(|owner| owner.root)
        };
        let ancestors = std::iter::successors(previous_root(edge), |id| {
            previous_root(self.method_proof_ancestry[id])
        });
        let same_path = ancestors.filter_map(|id| {
            let prior = transaction.identity(id);
            (prior.declaration() == identity.declaration()
                && callers(self.method_proof_ancestry[&id]).eq(callers(edge)))
            .then_some(prior)
        });
        has_specialization_growth(identity, same_path)
    }

    pub(super) fn into_obligations_and_memo(
        self,
    ) -> (
        Vec<GeneratedObligationOwner>,
        FxHashMap<GeneratedFunctionIdentity, GeneratedFailureValidation>,
    ) {
        let obligations = self
            .entries
            .iter()
            .flat_map(|(identity, facts)| {
                std::iter::once((None, &facts.equation))
                    .chain(
                        facts
                            .closures
                            .iter()
                            .map(|(path, equation)| (Some(*path), equation)),
                    )
                    .filter(|(_, equation)| {
                        !equation.inactive_catches.is_empty()
                            || !equation.inactive_assertions.is_empty()
                    })
                    .map(|(closure, _)| (identity.clone(), closure))
            })
            .collect();
        (obligations, self.entries)
    }
}

/// Fixed substitutions may propagate through each slot once before the identity repeats.
/// Peeling a finite input can also grow a different slot, so count only strictly growing
/// tuples without a decreasing component. Visit inside nominal wrappers as well.
fn has_specialization_growth<'a>(
    mut later: &'a GeneratedFunctionIdentity,
    earlier: impl Iterator<Item = &'a GeneratedFunctionIdentity>,
) -> bool {
    let mut growth = 0;
    for previous in earlier {
        if specialization_size_change(later, previous) == SpecializationSizeChange::Increases {
            growth += 1;
            if growth > later.type_arguments().len() {
                return true;
            }
            later = previous;
        }
    }
    false
}

/// Identify the older instance on a path that keeps expanding after its arguments could settle.
/// All frames in a repeated path must be non-decreasing: a relay can grow while a method
/// elsewhere in the cycle consumes a finite nested input.
pub(super) fn expanding_specialization_ancestor<'a>(
    identity: &'a GeneratedFunctionIdentity,
    ancestors: impl ExactSizeIterator<Item = &'a GeneratedFunctionIdentity> + Clone,
) -> Option<&'a GeneratedFunctionIdentity> {
    let path = std::iter::once(identity).chain(ancestors);
    for (distance, prior) in path.clone().enumerate().skip(1) {
        if prior.declaration() != identity.declaration() {
            continue;
        }

        let mut aligned = path
            .clone()
            .zip(path.clone().skip(distance))
            .take_while(|(later, earlier)| later.declaration() == earlier.declaration());
        let mut growth = 0;
        while let Some((later, earlier)) = aligned.next() {
            let head_change = specialization_size_change(later, earlier);
            if head_change == SpecializationSizeChange::Decreases
                || !(1..distance).all(|_| {
                    aligned.next().is_some_and(|(later, earlier)| {
                        specialization_size_change(later, earlier)
                            != SpecializationSizeChange::Decreases
                    })
                })
            {
                break;
            }
            if head_change == SpecializationSizeChange::Increases {
                growth += 1;
                if growth > identity.type_arguments().len() {
                    return Some(earlier);
                }
            }
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpecializationSizeChange {
    Decreases,
    Unchanged,
    Increases,
}

/// A decrease in any slot can drive finite dispatch, even if another slot grows faster.
fn specialization_size_change(
    later: &GeneratedFunctionIdentity,
    earlier: &GeneratedFunctionIdentity,
) -> SpecializationSizeChange {
    let mut change = SpecializationSizeChange::Unchanged;
    for (before, after) in earlier
        .type_argument_sizes()
        .iter()
        .zip(later.type_argument_sizes())
    {
        match after.cmp(before) {
            Ordering::Less => return SpecializationSizeChange::Decreases,
            Ordering::Greater => change = SpecializationSizeChange::Increases,
            Ordering::Equal => {}
        }
    }
    change
}

/// Detach a concrete failure equation without entering the executable transaction.
pub(super) fn materialise_generated_failure_validation(
    context: &ModuleCompilationContext<'_>,
    request: &MaterialisingRequest,
    requester_context: &ModuleMaterialisationPreparation,
    compiler: &mut CompilerFrontend<'_>,
) -> Result<GeneratedFailureValidation, PreparedFailure> {
    let (_, materialised) = materialise_declaring_ast(
        context,
        request,
        requester_context,
        compiler,
        GenericMaterialisationPurpose::FailureValidation,
    )?;
    let MaterialisedGenericBody::FailureValidation {
        validation,
        requester: capture,
        instance_path,
        source_owner,
    } = materialised
    else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Generated failure demand returned an executable AST",
        )
        .into());
    };
    let mut facts = detach_generated_failure_validation(validation, instance_path, source_owner)?;
    if let Some(capture) = capture {
        facts.requester = Some(capture.builder.finish_preparation(
            &capture.constants,
            &capture.resources.borrow(),
            &compiler.path_fork,
        )?);
    }
    Ok(facts)
}

/// Detach equations and typed request rows without projecting undemanded call keys.
fn detach_generated_failure_validation(
    mut validation: AuthoredFailureValidation,
    instance_path: PathId,
    source_owner: FrozenIdentityHandle,
) -> Result<GeneratedFailureValidation, InfrastructureFailure> {
    let equation = validation
        .equations
        .remove(&AstFunctionIdentity::Authored(instance_path))
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Generated failure demand omitted its root equation",
            )
        })?;
    let closures = validation
        .equations
        .into_iter()
        .filter_map(|(owner, equation)| match owner {
            AstFunctionIdentity::Authored(path) => Some((path, equation)),
            AstFunctionIdentity::Entry => None,
        })
        .collect();
    Ok(GeneratedFailureValidation {
        instance_path,
        equation,
        closures,
        callees: validation.callees,
        projected_requests: FxHashMap::default(),
        requester: None,
        source_owner,
    })
}

#[cfg(test)]
#[path = "tests/materialisation_tests.rs"]
mod tests;

/// Materialise every request this module emitted from its own AST.
///
/// `never_proofs` already holds the requester's translated exact-target Never nodes and receives
/// each completed sidecar's nodes in materialisation order. The caller checks the accumulated
/// graph once every request has completed. The separate failure collector retains authored
/// equations from those bodies before HIR consumes their ASTs.
#[allow(
    clippy::too_many_arguments,
    reason = "the root driver keeps the executable transaction, authored failure facts and Never proof accumulator separate from the compiler and requester context"
)]
pub(in crate::compiler_frontend::module_compilation) fn materialise_generated_request_roots<
    'build,
>(
    context: &ModuleCompilationContext<'build>,
    requests: &[GeneratedRequestVisit],
    transaction: &mut GeneratedFunctionTransaction<'_>,
    selected_failure_facts: &mut SelectedGeneratedFailureFacts,
    requester_context: &ModuleMaterialisationPreparation,
    never_proofs: &mut GeneratedNeverProofs,
    compiler: &mut CompilerFrontend<'_>,
    #[cfg(feature = "timers")] timing_context: Option<crate::timing::TimingContext>,
) -> Result<(), PreparedFailure> {
    for &request in requests {
        materialise_generated_request(
            context,
            request,
            transaction,
            selected_failure_facts,
            requester_context,
            never_proofs,
            compiler,
            None,
            #[cfg(feature = "timers")]
            timing_context,
        )?;
    }
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "one generated request carries the executable transaction, authored failure facts and Never proof accumulator independently"
)]
fn materialise_generated_request<'build>(
    context: &ModuleCompilationContext<'build>,
    mut visit: GeneratedRequestVisit,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    selected_failure_facts: &mut SelectedGeneratedFailureFacts,
    requester_context: &ModuleMaterialisationPreparation,
    never_proofs: &mut GeneratedNeverProofs,
    compiler: &mut CompilerFrontend<'_>,
    method_proof: Option<MethodProofAncestry>,
    #[cfg(feature = "timers")] timing_context: Option<crate::timing::TimingContext>,
) -> Result<(), PreparedFailure> {
    let mut active = Vec::<PendingGeneratedBody>::new();
    loop {
        let next = visit.id;
        let entry = transaction.enter(next);
        if entry != GeneratedRequestEntry::Complete {
            let requester = active
                .last()
                .and_then(|parent| parent.nested.as_ref().map(|(requester, _)| requester))
                .unwrap_or(requester_context);
            let proof_edge = method_proof.map(|mut edge| {
                if let Some(parent) = active.last() {
                    edge.consumer = Some(parent.request_id);
                }
                edge
            });
            let identity = transaction.identity(next);
            let earlier = if entry == GeneratedRequestEntry::Recursive {
                active.iter().find(|parent| parent.request_id == next)
            } else {
                expanding_specialization_ancestor(
                    identity,
                    active.iter().rev().map(|parent| &parent.identity),
                )
                .and_then(|ancestor| {
                    active
                        .iter()
                        .find(|parent| std::ptr::eq(&parent.identity, ancestor))
                })
            };
            let recursive = entry == GeneratedRequestEntry::Recursive
                || earlier.is_some()
                || proof_edge.is_some_and(|edge| {
                    next == edge.root
                        && selected_failure_facts.expands_method_proof(next, edge, transaction)
                });
            if recursive {
                let (display_name, first_site) = transaction.request_facts(next);
                // Ordinary growth retains the authored demand. A method proof has no
                // executable entry, so blame the expanding call that its validation reached.
                // A pending key can have been registered by a different caller already.
                let expands_inside_proof = method_proof.is_some()
                    && entry == GeneratedRequestEntry::Materialise
                    && earlier.is_some();
                let expanding_site = if expands_inside_proof {
                    visit
                        .call_span
                        .map(|span| (span, &requester.frozen_identity_handle))
                } else {
                    None
                };
                let origin = expanding_site.or_else(|| {
                    earlier
                        .and_then(|parent| transaction.request_facts(parent.request_id).1)
                        .or(first_site)
                });
                let span = origin.map(|(span, _)| span);
                let display_name = compiler.string_table.intern(display_name);
                let mut diagnostic =
                    recursive_generic_function_instantiation(Some(display_name), span);
                if let Some((_, owner)) = origin {
                    diagnostic.attach_frozen_identity_handle_if_missing(owner.clone());
                }
                let batch = PreparedDiagnosticBatch::capture_with_required_paths(
                    DiagnosticBag::from(diagnostic),
                    compiler.string_table.take_for_handoff(),
                    None,
                    || Some(Arc::new(compiler.path_fork.shared_table())),
                )?;
                return Err(PreparedFailure::Diagnosed(batch));
            }
            if let Some(edge) = proof_edge {
                // Keep proof ancestry after the executable stack unwinds: convergence can
                // discover a new method selection in this body later.
                selected_failure_facts
                    .method_proof_ancestry
                    .insert(next, edge);
            }
            let request = MaterialisingRequest {
                identity: transaction.identity(next).clone(),
                call_span: transaction.request_facts(next).1.map(|(span, _)| span),
                #[cfg(feature = "timers")]
                timing_context,
            };
            let mut body = prepare_generated_body(
                context,
                next,
                request,
                requester,
                transaction,
                never_proofs,
                compiler,
            )?;
            if let Some(child) = body
                .nested
                .as_mut()
                .and_then(|(_, remaining)| remaining.next())
            {
                active.push(body);
                visit = child;
                continue;
            }
            complete_generated_body(context, body, transaction, selected_failure_facts, compiler)?;
        }

        visit = loop {
            let Some(parent) = active.last_mut() else {
                return Ok(());
            };
            if let Some(sibling) = parent
                .nested
                .as_mut()
                .and_then(|(_, remaining)| remaining.next())
            {
                break sibling;
            }
            let parent = active
                .pop()
                .expect("the finished parent is still on the stack");
            complete_generated_body(
                context,
                parent,
                transaction,
                selected_failure_facts,
                compiler,
            )?;
        };
    }
}

fn prepare_generated_body(
    context: &ModuleCompilationContext<'_>,
    request_id: GeneratedRequestId,
    request: MaterialisingRequest,
    requester_context: &ModuleMaterialisationPreparation,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    never_proofs: &mut GeneratedNeverProofs,
    compiler: &mut CompilerFrontend<'_>,
) -> Result<PendingGeneratedBody, PreparedFailure> {
    let (declaring_source_identity_handle, materialised) = materialise_declaring_ast(
        context,
        &request,
        requester_context,
        compiler,
        GenericMaterialisationPurpose::Executable,
    )?;
    let MaterialisedGenericAst {
        build_result,
        instance_path,
        source_owner,
    } = materialised.into_executable();
    let AstBuildResult {
        ast: mut generated_ast,
        authored_failure_validation,
        selected_method_constraints,
        materialisation_context: generated_context_builder,
        deferred_generic_requests: nested_requests,
        assertion_validation_generic_requests: nested_validation_requests,
        module_resources,
        exact_never_proofs: sidecar_never_proofs,
        ..
    } = build_result;
    let module_resources = module_resources.ok_or_else(|| {
        PreparedFailure::from(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "generated AST finalization did not retain its sidecar resource table",
        ))
    })?;
    let authored_failure_validation = authored_failure_validation.ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Selected generated AST has no authored failure equation",
        )
    })?;
    let failure_validation = detach_generated_failure_validation(
        authored_failure_validation,
        instance_path,
        source_owner.clone(),
    )?;
    let installed_requests = if let Some(builder) = generated_context_builder.as_ref() {
        install_generated_request_contracts(
            nested_requests
                .iter()
                .chain(nested_validation_requests.iter()),
            builder.context(),
            builder.context().generic_function_templates(),
            context.external_packages.as_ref(),
            &compiler.path_fork,
            &mut generated_ast,
            &mut transaction.specialization_work,
        )
        .map_err(|failure| failure.prepare(&source_owner, compiler))?
    } else {
        Vec::new()
    };
    let selected_method_constraints =
        bind_selected_method_consumers(selected_method_constraints, &generated_ast)?;
    let needs_failure_requester = failure_validation
        .callees
        .values()
        .any(|callee| matches!(callee, AuthoredFailureCallee::Generated(_)));
    // Nested executable requests and inert assertion validation both need their declaring
    // preparation until concrete summaries converge. Only executable reachability publishes
    // their completed sidecars.
    let nested = match generated_context_builder {
        Some(builder) => {
            let nested_requests = installed_requests;
            let generated_context = builder.finish_preparation(
                &generated_ast.const_values,
                &module_resources.borrow(),
                &compiler.path_fork,
            )?;
            let nested_visits = register_generated_requests(
                transaction,
                &nested_requests,
                &compiler.string_table,
                &generated_context.frozen_identity_handle,
            );
            // The sidecar's own nodes translate against this domain's registered spellings, so
            // push after registration and before processing nested materialisation.
            never_proofs.push_sidecar(
                (instance_path, request_id),
                sidecar_never_proofs,
                &nested_requests,
                transaction,
            );
            Some((generated_context, nested_visits.into_iter()))
        }
        None if nested_requests.is_empty() && nested_validation_requests.is_empty() => {
            never_proofs.push_sidecar(
                (instance_path, request_id),
                sidecar_never_proofs,
                &[],
                transaction,
            );
            None
        }
        None => {
            return Err(PreparedFailure::from(InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                "generated AST finalization dropped the requester context of its nested requests",
            )));
        }
    };

    let retain_nested_requester = needs_failure_requester
        || selected_method_constraints
            .iter()
            .any(|check| matches!(check.method, SelectedMethod::Generic(_)));
    Ok(PendingGeneratedBody {
        request_id,
        identity: request.identity,
        generated_ast,
        module_resources,
        declaring_source_identity_handle,
        instance_path,
        failure_validation,
        selected_method_constraints,
        nested,
        retain_nested_requester,
    })
}

fn complete_generated_body(
    context: &ModuleCompilationContext<'_>,
    body: PendingGeneratedBody,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    selected_failure_facts: &mut SelectedGeneratedFailureFacts,
    compiler: &mut CompilerFrontend<'_>,
) -> Result<(), PreparedFailure> {
    let PendingGeneratedBody {
        request_id,
        identity,
        mut generated_ast,
        module_resources,
        declaring_source_identity_handle,
        instance_path,
        mut failure_validation,
        selected_method_constraints,
        nested,
        retain_nested_requester,
        ..
    } = body;
    if retain_nested_requester && let Some((requester, _)) = nested {
        failure_validation.requester = Some(requester);
    }
    // All visits intern directly into this compiler's tables, so a diagnosed child can still
    // hand off the complete identity domain without merging per-request tables.
    let mut generated_warnings =
        DiagnosticBag::from_diagnostics(std::mem::take(&mut generated_ast.warnings));
    let generated_module = {
        let generated_lowering = lower_hir(
            compiler,
            generated_ast,
            &mut generated_warnings,
            HirFunctionOriginLookup::default(),
            Some(Rc::clone(&module_resources)),
            Some(&declaring_source_identity_handle),
            Default::default(),
        )?;
        let HirLoweringResult {
            mut hir_module,
            type_environment,
            metadata: lowering_metadata,
        } = generated_lowering;
        // Discarded code keeps its closures as separate nodes, but HIR never forms them.
        let lowered_functions: FxHashSet<_> = hir_module
            .functions
            .iter()
            .filter_map(|function| hir_module.side_table.function_name_path(function.id))
            .collect();
        failure_validation
            .closures
            .retain(|path, _| lowered_functions.contains(path));
        let resource_table = Rc::try_unwrap(module_resources)
            .map(|cell| cell.into_inner())
            .map_err(|_| {
                PreparedFailure::from(InfrastructureFailure::internal(CompilerStage::ProjectBuildAssembly, "generated sidecar resource table still has a live shared handle after HIR lowering"))
            })?;
        let function_id = hir_module
            .functions
            .iter()
            .find_map(|function| {
                (hir_module.side_table.function_name_path(function.id) == Some(instance_path))
                    .then_some(function.id)
            })
            .ok_or_else(|| {
                PreparedFailure::from(InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated HIR omitted its requested root function",
                ))
            })?;
        hir_module
            .function_ids_by_generated
            .insert(identity.clone(), function_id);
        let root_failure_facts = hir_module
            .function_failure_facts
            .get_mut(&function_id)
            .ok_or_else(|| {
                PreparedFailure::from(InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated HIR omitted its requested root failure facts",
                ))
            })?;
        if matches!(
            identity.declaration(),
            GeneratedDeclarationIdentity::Public(_)
        ) && root_failure_facts.boundary == HirBuiltinFailureBoundary::InferPrivate
        {
            root_failure_facts.boundary = HirBuiltinFailureBoundary::ExportedNoSlot;
        }
        let borrow_analysis = seed_call_summaries(
            compiler,
            &hir_module,
            &type_environment,
            &mut generated_warnings,
            Some(&declaring_source_identity_handle),
        )?;
        let functions =
            collect_module_function_link_facts(&hir_module).map_err(PreparedFailure::from)?;
        let reachability =
            collect_reachability_from_function_link_facts(&functions, &[function_id])
                .map_err(PreparedFailure::from)?;
        let reachable_package_ids = collect_external_import_package_ids(
            reachability.reachable_external_calls.iter(),
            &context.external_packages,
        );
        let external_import_candidates = collect_external_import_candidates_for_packages(
            &reachable_package_ids,
            context.external_dependency_resolution_table,
            context.builder_runtime_packages,
            &context.external_packages,
        )
        .map_err(PreparedFailure::from)?;
        // The publication owner in convergence computes the paired table from the final HIR.
        // Nothing reads this empty table before then, and an empty table retains every check.
        Module {
            executable: ModuleExecutable {
                hir: hir_module,
                resource_table,
                type_environment,
                borrow_analysis,
                numeric_proofs: NumericProofs::default(),
                path_table: Arc::new(
                    crate::compiler_frontend::symbols::path_interner::PathInternerBuilder::new()
                        .freeze(),
                ),
            },
            link_facts: ModuleLinkFacts {
                external_package_registry: Arc::clone(&context.external_packages),
                external_import_candidates,
                functions,
            },
            // A generated sidecar is a body, not a module with an entry root or fragment schedule.
            metadata: ModuleCompilerMetadata {
                entry: None,
                doc_fragments: lowering_metadata.doc_fragments,
                materialisation_context: None,
            },
        }
    };

    selected_failure_facts
        .entries
        .insert(identity.clone(), failure_validation);
    if !selected_method_constraints.is_empty() {
        selected_failure_facts.method_constraints.insert(
            identity.clone(),
            MethodConstraintSelections::Pending(selected_method_constraints),
        );
    }

    // The boundary install tail replaces each sidecar placeholder with the one final path table
    // after all publications, so successful materialisation does not snapshot the growing table.
    let summary = generated_root_summary(&identity, &generated_module).clone();
    transaction.complete(
        request_id,
        summary,
        GeneratedFunctionSidecar::new(identity, generated_module)
            .with_source_owner(declaring_source_identity_handle),
        generated_warnings,
    );
    Ok(())
}

/// Open the selected declaring body in the requester's live identity domain.
fn materialise_declaring_ast(
    context: &ModuleCompilationContext<'_>,
    request: &MaterialisingRequest,
    requester_context: &ModuleMaterialisationPreparation,
    compiler: &mut CompilerFrontend<'_>,
    purpose: GenericMaterialisationPurpose,
) -> Result<(FrozenIdentityHandle, MaterialisedGenericBody), PreparedFailure> {
    let declaring_context = declaring_materialisation(
        context.provider_materialisations,
        request.identity.declaration(),
        requester_context,
    )
    .ok_or_else(|| {
        PreparedFailure::from(InfrastructureFailure::internal(CompilerStage::ProjectBuildAssembly, format!(
            "Generated request for '{}' has no completed declaring-module materialisation context",
            request.identity.declaration().defining_name()
        )))
    })?;
    match &declaring_context {
        DeclaringMaterialisation::Prepared(prepared) => {
            let (declaring_context, _) = prepared
                .declaring_context_for_identity(request.identity.declaration())
                .ok_or_else(|| {
                    PreparedFailure::from(InfrastructureFailure::internal(
                        CompilerStage::ProjectBuildAssembly,
                        "Prepared generic request lost its selected declaring context",
                    ))
                })?;
            let declaring_source_identity_handle = declaring_context.frozen_identity_handle();
            let materialised = prepared.materialise_ast_for(
                &request.identity,
                requester_context,
                request.call_span,
                &mut compiler.string_table,
                &mut compiler.path_fork,
                context.provider_materialisations,
                purpose,
                #[cfg(feature = "timers")]
                request.timing_context,
            )?;
            Ok((declaring_source_identity_handle, materialised))
        }
        DeclaringMaterialisation::Published {
            context: declaring_context,
            template_index,
            rebase_required,
        } => {
            let declaring_source_identity_handle = declaring_context.frozen_identity_handle();
            let retained_identity_tables = declaring_context
                .retained_identity_tables()
                .map_err(PreparedFailure::from)?;
            // A same-boundary provider may have been published after this requester's preparation
            // fork was created. Its paths are then in the live boundary domain, but its retained
            // context deliberately has no growing table snapshot. Rebase from the boundary pair
            // for this request; only a completed package retains its own foreign pair.
            let boundary_rebase_available = retained_identity_tables.is_none()
                && context.global_path_table.is_some()
                && context.global_string_table.is_some();
            let materialised = if *rebase_required || boundary_rebase_available {
                let rebased_context = if let Some((path_table, source_strings)) =
                    retained_identity_tables
                {
                    declaring_context.rebased_for_requester_with(
                        path_table,
                        source_strings,
                        &mut compiler.path_fork,
                        &mut compiler.string_table,
                    )
                } else if let (Some(path_table), Some(source_strings)) =
                    (context.global_path_table, context.global_string_table)
                {
                    declaring_context.rebased_for_requester_with(
                        path_table,
                        source_strings,
                        &mut compiler.path_fork,
                        &mut compiler.string_table,
                    )
                } else {
                    declaring_context
                        .rebased_for_requester(&mut compiler.path_fork, &mut compiler.string_table)
                }
                .map_err(PreparedFailure::from)?;
                rebased_context.materialise_ast_at_for(
                    *template_index,
                    ModuleMaterialisationInput {
                        identity: &request.identity,
                        requester_context,
                        requester_call_span: request.call_span,
                        string_table: &mut compiler.string_table,
                        path_fork: &mut compiler.path_fork,
                        external_package_registry: &context.external_packages,
                        style_directives: context.style_directives,
                        provider_materialisations: context.provider_materialisations,
                        template_const_loop_iteration_limit: context
                            .options
                            .template_const_loop_iteration_limit,
                        #[cfg(feature = "timers")]
                        timing_context: request.timing_context,
                    },
                    purpose,
                )
            } else {
                declaring_context.materialise_ast_at_for(
                    *template_index,
                    ModuleMaterialisationInput {
                        identity: &request.identity,
                        requester_context,
                        requester_call_span: request.call_span,
                        string_table: &mut compiler.string_table,
                        path_fork: &mut compiler.path_fork,
                        external_package_registry: &context.external_packages,
                        style_directives: context.style_directives,
                        provider_materialisations: context.provider_materialisations,
                        template_const_loop_iteration_limit: context
                            .options
                            .template_const_loop_iteration_limit,
                        #[cfg(feature = "timers")]
                        timing_context: request.timing_context,
                    },
                    purpose,
                )
            }?;
            Ok((declaring_source_identity_handle, materialised))
        }
    }
}
