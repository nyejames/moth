//! Solves an inactive source obligation over detached typed failure equations.
//!
//! The module memo owns materialised facts. Each obligation gets fresh inferred bits and
//! changes the static ancestry of its own callable only. No executable request is installed.

use super::GeneratedFunctionTransaction;
use super::materialisation::{
    GeneratedFailureValidation, MaterialisingRequest, SelectedGeneratedFailureFacts,
    expanding_specialization_ancestor, materialise_generated_failure_validation,
};
use super::requests::{GeneratedRequestProjectionFailure, canonicalize_failure_requests};
use super::transaction::GeneratedSpecializationWork;
use crate::compiler_frontend::CompilerFrontend;
use crate::compiler_frontend::ast::ast_nodes::AstFunctionIdentity;
use crate::compiler_frontend::ast::authored_failure_validation::{
    AuthoredFailureCallee, AuthoredFailureValidation,
};
use crate::compiler_frontend::ast::expressions::failure_classification::AuthoredFailureEquation;
use crate::compiler_frontend::ast::generic_functions::{
    ModuleMaterialisationPreparation, recursive_generic_function_instantiation,
};
use crate::compiler_frontend::ast::statements::control_flow_exits::StaticIfArm;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::{
    custom_catch_mixed_failure, invalid_fallible_handling,
};
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, DiagnosticBag, InvalidFallibleHandlingReason, PreparedFailure,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::hir::functions::PrivateFunctionOriginSeed;
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::module_compilation::context::ModuleCompilationContext;
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModulePrivateExecutableIdentity,
    OriginFunctionId, StableModuleOriginIdentity,
};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathId;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use std::sync::Arc;

/// Ordinary paths belong to the base AST. A generated body uses its stable concrete identity
/// because its local paths and branch keys may collide with another AST's keys.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum FailureOwner {
    Ordinary(AstFunctionIdentity),
    Generated(GeneratedFunctionIdentity),
    /// A closure in a generated body, named by its path in that body's AST.
    GeneratedClosure(GeneratedFunctionIdentity, PathId),
}

pub(in crate::compiler_frontend::module_compilation) struct ModuleFailureValidation {
    origin: StableModuleOriginIdentity,
    base: AuthoredFailureValidation,
    source_owner: FrozenIdentityHandle,
    base_requests: FxHashMap<PathId, GeneratedFunctionIdentity>,
    private_ordinary: FxHashSet<AstFunctionIdentity>,
    public_by_origin: FxHashMap<OriginFunctionId, PathId>,
    private_by_origin: FxHashMap<ModulePrivateExecutableIdentity, PathId>,
    generated: FxHashMap<GeneratedFunctionIdentity, GeneratedFailureValidation>,
    specialization_work: GeneratedSpecializationWork,
}

pub(in crate::compiler_frontend::module_compilation) struct FailureValidationInput<
    'a,
    'build,
    'frontend,
> {
    pub(in crate::compiler_frontend::module_compilation) context:
        &'a ModuleCompilationContext<'build>,
    pub(in crate::compiler_frontend::module_compilation) compiler:
        &'a mut CompilerFrontend<'frontend>,
    pub(in crate::compiler_frontend::module_compilation) base_requester:
        Option<&'a ModuleMaterialisationPreparation>,
}

/// Source obligations are separate from a dependency's escape predicate.
#[derive(Clone, Copy)]
enum Obligation {
    Catch(usize),
    Assertion(usize),
}

impl ModuleFailureValidation {
    pub(in crate::compiler_frontend::module_compilation) fn new(
        origin: StableModuleOriginIdentity,
        base: AuthoredFailureValidation,
        source_owner: FrozenIdentityHandle,
        public_by_path: &FxHashMap<PathId, OriginFunctionId>,
        private_origins: &[PrivateFunctionOriginSeed],
    ) -> Self {
        let private_ordinary = base
            .equations
            .keys()
            .copied()
            .filter(|owner| match owner {
                AstFunctionIdentity::Authored(path) => !public_by_path.contains_key(path),
                AstFunctionIdentity::Entry => false,
            })
            .collect();
        Self {
            origin,
            base,
            source_owner,
            base_requests: FxHashMap::default(),
            private_ordinary,
            public_by_origin: public_by_path
                .iter()
                .map(|(path, origin)| (origin.clone(), *path))
                .collect(),
            private_by_origin: private_origins
                .iter()
                .map(|seed| (seed.origin.clone(), seed.path))
                .collect(),
            generated: FxHashMap::default(),
            specialization_work: GeneratedSpecializationWork::default(),
        }
    }

    /// The active transaction owns the original environments and materialised source roots.
    /// Pure dependency opens add only equations to this memo and never enter the root list.
    pub(in crate::compiler_frontend::module_compilation) fn validate(
        mut self,
        selected: SelectedGeneratedFailureFacts,
        transaction: &mut GeneratedFunctionTransaction<'_>,
        base_hir: &HirModule,
        base_types: &TypeEnvironment,
        warnings: &mut DiagnosticBag,
        mut input: FailureValidationInput<'_, '_, '_>,
    ) -> Result<(), PreparedFailure> {
        let (mut generated_owners, memo) = selected.into_obligations_and_memo();
        self.generated = memo;
        self.specialization_work = std::mem::take(&mut transaction.specialization_work);
        // Match executable failure validation's callable order, including the entry slot.
        for function in &base_hir.functions {
            let owner = if base_hir.start_function == Some(function.id) {
                AstFunctionIdentity::Entry
            } else if let Some(path) = base_hir.side_table.function_name_path(function.id) {
                AstFunctionIdentity::Authored(path)
            } else {
                continue;
            };
            if !self.base.equations.contains_key(&owner) {
                // HIR also owns synthesized callable helpers with no authored body.
                continue;
            }
            if let Some(draft) = self.first_diagnostic(FailureOwner::Ordinary(owner), &mut input)? {
                return Err(capture_failure(
                    draft,
                    warnings,
                    Some(base_types),
                    None,
                    input.compiler,
                ));
            }
        }
        generated_owners.sort_unstable();
        for (identity, closure) in generated_owners {
            let owner = match closure {
                Some(path) => FailureOwner::GeneratedClosure(identity.clone(), path),
                None => FailureOwner::Generated(identity.clone()),
            };
            if let Some(draft) = self.first_diagnostic(owner, &mut input)? {
                let (sidecar, warnings) = transaction.sidecar_and_warnings_mut(&identity);
                return Err(capture_failure(
                    draft,
                    warnings,
                    Some(&sidecar.module.executable.type_environment),
                    Some(sidecar.source_owner()),
                    input.compiler,
                ));
            }
        }
        Ok(())
    }

    fn first_diagnostic(
        &mut self,
        owner: FailureOwner,
        input: &mut FailureValidationInput<'_, '_, '_>,
    ) -> Result<Option<DiagnosticDraft>, PreparedFailure> {
        let equation = self.equation(&owner)?;
        // Match the active deferred diagnostic order. Catches precede assertion contributors
        // in each body, and the AST producer orders the occurrences within each category.
        let catches = (0..equation.inactive_catches.len()).map(Obligation::Catch);
        let assertions = (0..equation.inactive_assertions.len()).map(Obligation::Assertion);
        for obligation in catches.chain(assertions) {
            if let Some(draft) = self.check(owner.clone(), obligation, input)? {
                return Ok(Some(draft));
            }
        }
        Ok(None)
    }

    fn equation(
        &self,
        owner: &FailureOwner,
    ) -> Result<&AuthoredFailureEquation, InfrastructureFailure> {
        match owner {
            FailureOwner::Ordinary(identity) => self.base.equations.get(identity),
            FailureOwner::Generated(identity) => {
                self.generated.get(identity).map(|facts| &facts.equation)
            }
            FailureOwner::GeneratedClosure(identity, path) => self
                .generated
                .get(identity)
                .and_then(|facts| facts.closures.get(path)),
        }
        .ok_or_else(|| unavailable_fact("required callable has no detached equation"))
    }

    fn source_owner(
        &self,
        owner: &FailureOwner,
    ) -> Result<&FrozenIdentityHandle, InfrastructureFailure> {
        match owner {
            FailureOwner::Ordinary(_) => Ok(&self.source_owner),
            FailureOwner::Generated(identity) | FailureOwner::GeneratedClosure(identity, _) => self
                .generated
                .get(identity)
                .map(|facts| &facts.source_owner)
                .ok_or_else(|| {
                    unavailable_fact("generated equation has no declaring source owner")
                }),
        }
    }

    fn check(
        &mut self,
        owner: FailureOwner,
        obligation: Obligation,
        input: &mut FailureValidationInput<'_, '_, '_>,
    ) -> Result<Option<DiagnosticDraft>, PreparedFailure> {
        let equation = self.equation(&owner)?;
        let (ancestry, candidate_count) = match obligation {
            Obligation::Catch(index) => equation
                .inactive_catches
                .get(index)
                .map(|catch| (&catch.ancestry, catch.check.candidates.len())),
            Obligation::Assertion(index) => equation
                .inactive_assertions
                .get(index)
                .map(|assertion| (&assertion.ancestry, assertion.contributors.len())),
        }
        .ok_or_else(|| unavailable_fact("required authored obligation is missing"))?;

        let mut query = FailureQuery::new(owner.clone(), ancestry.clone(), obligation);
        let mut selected_candidate = None;
        for candidate in 0..candidate_count {
            if query.close_candidate(candidate, self, input)? {
                selected_candidate = Some(candidate);
                break;
            }
        }

        let equation = self.equation(&owner)?;
        let source_owner = self.source_owner(&owner)?;
        let diagnostic = match obligation {
            Obligation::Catch(index) => {
                let check = &equation.inactive_catches[index].check;
                match (check.eligibility_only, selected_candidate) {
                    (true, None) => Some(invalid_fallible_handling(
                        InvalidFallibleHandlingReason::CatchOnNonFallible,
                        check.catch_span,
                    )),
                    (false, Some(candidate)) => Some(custom_catch_mixed_failure(
                        check.catch_span,
                        check.error_type_id,
                        check.typed_producer_span,
                        check.candidates[candidate].span,
                    )),
                    _ => None,
                }
            }
            Obligation::Assertion(index) => selected_candidate.map(|candidate| {
                invalid_fallible_handling(
                    InvalidFallibleHandlingReason::AssertionMessageCannotEscape,
                    equation.inactive_assertions[index].contributors[candidate].span,
                )
            }),
        };
        Ok(diagnostic.map(|mut draft| {
            draft.attach_frozen_identity_handle_if_missing(source_owner.clone());
            draft
        }))
    }

    fn bind_call(
        &mut self,
        caller: &FailureOwner,
        demand: CallDemand,
        requests: &mut GeneratedDemandGraph,
        input: &mut FailureValidationInput<'_, '_, '_>,
    ) -> Result<CallBinding, PreparedFailure> {
        let (callees, projected, requester, source_owner) = match caller {
            FailureOwner::Ordinary(_) => (
                &self.base.callees,
                &self.base_requests,
                input.base_requester,
                &self.source_owner,
            ),
            FailureOwner::Generated(owner) | FailureOwner::GeneratedClosure(owner, _) => {
                let facts = self
                    .generated
                    .get(owner)
                    .ok_or_else(|| unavailable_fact("generated caller has no detached bindings"))?;
                (
                    &facts.callees,
                    &facts.projected_requests,
                    facts.requester.as_ref(),
                    &facts.source_owner,
                )
            }
        };
        let rows = match callees.get(&demand.path) {
            Some(AuthoredFailureCallee::Bound {
                target,
                imported_escape,
            }) => return self.bind_source_target(caller, target, *imported_escape),
            // Only callbacks that may fail are recorded, and their failure takes the private lane.
            Some(AuthoredFailureCallee::Callback) => return Ok(CallBinding::Fixed(true)),
            Some(AuthoredFailureCallee::Generated(rows)) => rows,
            _ => return Err(unavailable_fact("required authored call target is missing").into()),
        };
        let requester = requester.ok_or_else(|| {
            unavailable_fact("demanded concrete request has no typed requester preparation")
        })?;
        // The authored equation can retain calls that no counterfactual evaluation reaches.
        // Charge and cache only paths actually read by an inactive obligation.
        let cached = projected.get(&demand.path);
        let identity = if let Some(identity) = cached {
            identity.clone()
        } else {
            canonicalize_failure_requests(rows, requester, &mut self.specialization_work).map_err(
                |failure| {
                    let failure = match failure {
                        GeneratedRequestProjectionFailure::Capacity(span) => {
                            GeneratedRequestProjectionFailure::Capacity(demand.span.or(span))
                        }
                        infrastructure => infrastructure,
                    };
                    failure.prepare(source_owner, input.compiler)
                },
            )?
        };
        let needs_cache = cached.is_none();

        let generated_caller = match caller {
            FailureOwner::Generated(from) | FailureOwner::GeneratedClosure(from, _) => Some(from),
            FailureOwner::Ordinary(_) => None,
        };
        let closes_cycle =
            generated_caller.is_some_and(|from| requests.closes_cycle(from, &identity));
        let new_instance = !self.generated.contains_key(&identity);
        let expanding_ancestor = if new_instance && !closes_cycle {
            let ancestors = requests.ancestors(generated_caller);
            expanding_specialization_ancestor(&identity, ancestors.iter().copied())
        } else {
            None
        };
        let expands_cycle = expanding_ancestor.is_some();
        let expanding_site = expanding_ancestor
            .and_then(|ancestor| requests.first_sites.get(ancestor))
            .cloned();
        let first_request = requests
            .first_sites
            .entry(identity.clone())
            .or_insert_with(|| RequestSite {
                requester: caller.clone(),
                span: demand.span,
            });
        let diagnostic_site = expanding_site.as_ref().unwrap_or(first_request);
        if closes_cycle || expands_cycle {
            // Use the first demand's owner even when the closing edge belongs to another body.
            let display_name = input
                .compiler
                .string_table
                .intern(identity.declaration().defining_name());
            let mut draft =
                recursive_generic_function_instantiation(Some(display_name), diagnostic_site.span);
            draft.attach_frozen_identity_handle_if_missing(
                self.source_owner(&diagnostic_site.requester)?.clone(),
            );
            return Err(capture_failure(
                draft,
                &mut DiagnosticBag::new(),
                None,
                None,
                input.compiler,
            ));
        }

        if new_instance {
            // A check-only module can overlap a previous canonical module's source closure.
            // Globally ready generated bits may then depend on a current ordinary equation.
            let request = MaterialisingRequest {
                identity: identity.clone(),
                call_span: demand.span,
                #[cfg(feature = "timers")]
                timing_context: None,
            };
            let facts = materialise_generated_failure_validation(
                input.context,
                &request,
                requester,
                input.compiler,
            )?;
            self.generated.insert(identity.clone(), facts);
        }
        if needs_cache {
            let projected = match caller {
                FailureOwner::Ordinary(_) => &mut self.base_requests,
                FailureOwner::Generated(owner) | FailureOwner::GeneratedClosure(owner, _) => {
                    &mut self
                        .generated
                        .get_mut(owner)
                        .expect("binding a callee does not remove its caller")
                        .projected_requests
                }
            };
            projected.insert(demand.path, identity.clone());
        }
        self.inferred_binding(FailureOwner::Generated(identity))
    }

    fn bind_source_target(
        &self,
        caller: &FailureOwner,
        target: &SourceFunctionTarget,
        imported_escape: Option<bool>,
    ) -> Result<CallBinding, PreparedFailure> {
        match target {
            SourceFunctionTarget::Local(path) => {
                let target = match caller {
                    FailureOwner::Ordinary(_) => {
                        FailureOwner::Ordinary(AstFunctionIdentity::Authored(*path))
                    }
                    FailureOwner::Generated(identity)
                    | FailureOwner::GeneratedClosure(identity, _) => {
                        let Some(facts) = self.generated.get(identity) else {
                            return Err(unavailable_fact(
                                "generated local call has no issuing AST owner",
                            )
                            .into());
                        };
                        if facts.instance_path != *path {
                            return Err(unavailable_fact(
                                "generated local path has no equation in its issuing AST",
                            )
                            .into());
                        }
                        FailureOwner::Generated(identity.clone())
                    }
                };
                self.inferred_binding(target)
            }
            SourceFunctionTarget::Imported { origin, .. } => self.bind_stable_source(
                self.public_by_origin.get(origin).copied(),
                origin.module_origin(),
                imported_escape,
            ),
            SourceFunctionTarget::ModulePrivate { identity, .. } => self.bind_stable_source(
                self.private_by_origin.get(identity).copied(),
                identity.module_origin(),
                imported_escape,
            ),
            SourceFunctionTarget::Generated { identity, .. } => {
                // An installed generated target may share an equation already opened by a
                // concrete request. Its copied summary alone does not close requester evidence.
                let (key, _) = self.generated.get_key_value(identity).ok_or_else(|| {
                    unavailable_fact("bound generated target needs an exact concrete equation")
                })?;
                self.inferred_binding(FailureOwner::Generated(key.clone()))
            }
        }
    }

    fn bind_stable_source(
        &self,
        active_path: Option<PathId>,
        origin: &StableModuleOriginIdentity,
        imported_escape: Option<bool>,
    ) -> Result<CallBinding, PreparedFailure> {
        if let Some(path) = active_path {
            return self
                .inferred_binding(FailureOwner::Ordinary(AstFunctionIdentity::Authored(path)));
        }
        if origin == &self.origin {
            return Err(unavailable_fact(
                "a current-module stable target has no active AST origin",
            )
            .into());
        }
        // The source binding to a completed foreign origin owns this immutable call contract.
        // The same bit for a requester origin is a seed and must never satisfy this query.
        imported_escape.map(CallBinding::Fixed).ok_or_else(|| {
            unavailable_fact("a foreign provider target has no completed call contract").into()
        })
    }

    fn inferred_binding(&self, target: FailureOwner) -> Result<CallBinding, PreparedFailure> {
        let target_equation = self.equation(&target)?;
        let private = match &target {
            FailureOwner::Ordinary(identity) => self.private_ordinary.contains(identity),
            FailureOwner::Generated(identity) => matches!(
                identity.declaration(),
                GeneratedDeclarationIdentity::ModulePrivate(_)
            ),
            // Only a callback invocation reaches a closure, and it relies on the slot's contract.
            FailureOwner::GeneratedClosure(..) => false,
        };
        if private && target_equation.has_ordinary_no_error_return {
            Ok(CallBinding::Inferred(target))
        } else {
            // Explicit error slots are classified as typed producers by AST. Never and
            // exported no-slot declarations have no inferred private builtin channel.
            Ok(CallBinding::Fixed(false))
        }
    }
}

pub(super) fn capture_failure(
    mut draft: DiagnosticDraft,
    warnings: &mut DiagnosticBag,
    types: Option<&TypeEnvironment>,
    source_owner: Option<&FrozenIdentityHandle>,
    compiler: &mut CompilerFrontend<'_>,
) -> PreparedFailure {
    if let Some(owner) = source_owner {
        for pending in warnings.iter_mut() {
            pending.attach_frozen_identity_handle_if_missing(owner.clone());
        }
        draft.attach_frozen_identity_handle_if_missing(owner.clone());
    }
    warnings.push(draft);
    match PreparedDiagnosticBatch::capture_with_required_paths(
        std::mem::take(warnings),
        compiler.string_table.take_for_handoff(),
        types,
        || Some(Arc::new(compiler.path_fork.shared_table())),
    ) {
        Ok(batch) => PreparedFailure::Diagnosed(batch),
        Err(error) => error.into(),
    }
}

fn unavailable_fact(message: &'static str) -> InfrastructureFailure {
    InfrastructureFailure::internal(CompilerStage::GenericMaterialisation, message)
}

enum CallBinding {
    Fixed(bool),
    Inferred(FailureOwner),
}

#[derive(Clone, Copy)]
struct CallDemand {
    path: PathId,
    span: Option<SourceSpan>,
}

#[derive(Clone, Copy)]
enum CallValue {
    Fixed(bool),
    Inferred(usize),
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum QueryNodeId {
    Candidate,
    Callable(usize),
}

struct QueryNode {
    owner: FailureOwner,
    escapes: bool,
    queued: bool,
    waiters: Vec<QueryNodeId>,
}

enum ObservationOrder {
    ResumeDemand,
    RecheckDependants,
}

/// Inferred bits start at false. Exhausting the queue proves a false candidate; a true candidate
/// is final immediately because AST's predicates only test positive failure dependencies.
struct FailureQuery {
    owner: FailureOwner,
    ancestry: Box<[StaticIfArm]>,
    obligation: Obligation,
    candidate_queued: bool,
    owners: FxHashMap<FailureOwner, usize>,
    nodes: Vec<QueryNode>,
    bindings: FxHashMap<FailureOwner, FxHashMap<PathId, CallValue>>,
    wait_edges: FxHashSet<(usize, QueryNodeId)>,
    pending: VecDeque<QueryNodeId>,
    requests: GeneratedDemandGraph,
}

impl FailureQuery {
    fn new(owner: FailureOwner, ancestry: Box<[StaticIfArm]>, obligation: Obligation) -> Self {
        Self {
            owner,
            ancestry,
            obligation,
            candidate_queued: false,
            owners: FxHashMap::default(),
            nodes: Vec::new(),
            bindings: FxHashMap::default(),
            wait_edges: FxHashSet::default(),
            pending: VecDeque::new(),
            requests: GeneratedDemandGraph::default(),
        }
    }

    fn close_candidate(
        &mut self,
        candidate: usize,
        facts: &mut ModuleFailureValidation,
        input: &mut FailureValidationInput<'_, '_, '_>,
    ) -> Result<bool, PreparedFailure> {
        self.schedule(QueryNodeId::Candidate, ObservationOrder::ResumeDemand);
        while let Some(observer) = self.pending.pop_front() {
            let owner = match observer {
                QueryNodeId::Candidate => {
                    self.candidate_queued = false;
                    self.owner.clone()
                }
                QueryNodeId::Callable(index) => {
                    let node = &mut self.nodes[index];
                    node.queued = false;
                    if node.escapes {
                        continue;
                    }
                    node.owner.clone()
                }
            };
            let ancestry = if owner == self.owner {
                &*self.ancestry
            } else {
                &[]
            };
            let equation = facts.equation(&owner)?;
            let mut lookup = |path: PathId, span: Option<SourceSpan>| match self
                .bindings
                .get(&owner)
                .and_then(|rows| rows.get(&path))
                .copied()
            {
                Some(CallValue::Fixed(value)) => Ok(value),
                Some(CallValue::Inferred(index)) => {
                    let node = &mut self.nodes[index];
                    if !node.escapes && self.wait_edges.insert((index, observer)) {
                        node.waiters.push(observer);
                    }
                    Ok(node.escapes)
                }
                None => Err(CallDemand { path, span }),
            };
            let mut evaluation = equation.evaluator(ancestry, &mut lookup);
            let observation = match observer {
                QueryNodeId::Candidate => match self.obligation {
                    Obligation::Catch(check) => evaluation.catch_candidate(check, candidate),
                    Obligation::Assertion(check) => {
                        evaluation.assertion_candidate(check, candidate)
                    }
                },
                QueryNodeId::Callable(_) => evaluation.escape().map(Some),
            };
            match observation {
                Ok(Some(false)) => {}
                Ok(Some(true)) => match observer {
                    QueryNodeId::Candidate => return Ok(true),
                    QueryNodeId::Callable(index) => {
                        let node = &mut self.nodes[index];
                        node.escapes = true;
                        let waiters = std::mem::take(&mut node.waiters);
                        for waiter in waiters {
                            self.schedule(waiter, ObservationOrder::RecheckDependants);
                        }
                    }
                },
                Ok(None) => {
                    return Err(unavailable_fact(
                        "authored obligation is missing a candidate predicate",
                    )
                    .into());
                }
                Err(demand) => {
                    let binding = facts.bind_call(&owner, demand, &mut self.requests, input)?;
                    self.schedule(observer, ObservationOrder::ResumeDemand);
                    let value = self.install_call(binding);
                    self.bindings
                        .entry(owner)
                        .or_default()
                        .insert(demand.path, value);
                }
            }
        }
        Ok(false)
    }

    fn install_call(&mut self, binding: CallBinding) -> CallValue {
        let owner = match binding {
            CallBinding::Inferred(owner) => owner,
            CallBinding::Fixed(value) => return CallValue::Fixed(value),
        };
        if let Some(&index) = self.owners.get(&owner) {
            return CallValue::Inferred(index);
        }
        let index = self.nodes.len();
        self.owners.insert(owner.clone(), index);
        self.nodes.push(QueryNode {
            owner,
            escapes: false,
            queued: false,
            waiters: Vec::new(),
        });
        // Give a newly demanded equation its first observation before resuming the caller.
        // An already known equation reads its current bit, so recursion can reach its own seed.
        self.schedule(QueryNodeId::Callable(index), ObservationOrder::ResumeDemand);
        CallValue::Inferred(index)
    }

    fn schedule(&mut self, observer: QueryNodeId, order: ObservationOrder) {
        let queued = match observer {
            QueryNodeId::Candidate => &mut self.candidate_queued,
            QueryNodeId::Callable(index) => &mut self.nodes[index].queued,
        };
        if *queued {
            return;
        }
        *queued = true;
        match order {
            ObservationOrder::ResumeDemand => self.pending.push_front(observer),
            ObservationOrder::RecheckDependants => self.pending.push_back(observer),
        }
    }
}

/// Only direct canonical generated requests enter this graph. An ordinary callback can form a
/// valid failure SCC with a concrete generic without creating a materialisation cycle.
#[derive(Default)]
struct GeneratedDemandGraph {
    outgoing: FxHashMap<GeneratedFunctionIdentity, Vec<GeneratedFunctionIdentity>>,
    first_sites: FxHashMap<GeneratedFunctionIdentity, RequestSite>,
}

#[derive(Clone)]
struct RequestSite {
    requester: FailureOwner,
    span: Option<SourceSpan>,
}

impl GeneratedDemandGraph {
    /// Index the borrowed ancestry once: comparing candidate distances must not
    /// look up (and hash) each skipped canonical parent key again.
    fn ancestors<'a>(
        &'a self,
        caller: Option<&'a GeneratedFunctionIdentity>,
    ) -> Vec<&'a GeneratedFunctionIdentity> {
        std::iter::successors(caller, |&current| {
            match &self.first_sites.get(current)?.requester {
                FailureOwner::Generated(previous) | FailureOwner::GeneratedClosure(previous, _) => {
                    Some(previous)
                }
                FailureOwner::Ordinary(_) => None,
            }
        })
        .collect()
    }

    fn closes_cycle(
        &mut self,
        caller: &GeneratedFunctionIdentity,
        callee: &GeneratedFunctionIdentity,
    ) -> bool {
        if self
            .outgoing
            .get(caller)
            .is_some_and(|edges| edges.contains(callee))
        {
            return false;
        }
        let mut pending = vec![callee];
        let mut seen = FxHashSet::default();
        while let Some(next) = pending.pop() {
            if next == caller {
                return true;
            }
            if seen.insert(next)
                && let Some(edges) = self.outgoing.get(next)
            {
                pending.extend(edges);
            }
        }
        self.outgoing
            .entry(caller.clone())
            .or_default()
            .push(callee.clone());
        false
    }
}

#[cfg(test)]
#[path = "tests/failure_validation_tests.rs"]
mod tests;
