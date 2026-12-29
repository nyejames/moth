//! Source-constraint verification over final HIR.
//!
//! WHAT: after phase B has converged the call-summary bits, checks every
//!       `must NOT_USE_FAST_MATH` and `must NOT_FAIL` function boundary and statement region and
//!       every `must NOT_SUSPEND` function boundary, and builds one typed diagnostic per failed
//!       guarantee.
//! WHY: the guarantees are proved from final lane-delivered HIR and the converged summaries, never
//!       from backend proof tables or AST syntax. A function whose bit is true only through calls
//!       needs a bounded, deterministic witness path; this module owns that walk and the one
//!       projection from facts to diagnostics. Statement regions reuse the post-lane analysis so
//!       both boundary shapes apply the same proof and liveness rules.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;
use crate::compiler_frontend::ast::expressions::failure_facts::MAX_CALL_HOPS;
use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::constraints::invalid_source_constraint;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::diagnostics::reasons::InvalidSourceConstraintReason;
use crate::compiler_frontend::execution_constraints::{
    ConstraintOrigin, ConstraintSite, ExecutionConstraint, SelectedMethod, SelectedMethodConstraint,
};
use crate::compiler_frontend::external_packages::{
    CallTarget, CallbackContractId, ExternalFunctionId, ExternalPackageRegistry, ExternalSuspension,
};
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::hir::constraint_facts::analysis::{
    ConstraintWitness, ConstraintWitnessKind, FunctionConstraintAnalysis, TrapCauseMask,
    analyze_statement_region, collect_function_call_sites, collect_live_call_sites,
};
use crate::compiler_frontend::hir::constraint_facts::{
    ConstraintCalleeFacts, ConstraintSummaryBits, analyze_function,
};
use crate::compiler_frontend::hir::failure_facts::{
    HirConstraintBoundary, HirConstraintEvidence, HirFastUseProvenance, HirFastUseWitness,
    HirSelectedCallSite,
};
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::module_compilation::generated::GeneratedFunctionTransaction;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::semantic_identity::{
    GeneratedFunctionIdentity, ModulePrivateExecutableIdentity, OriginFunctionId,
};
use crate::compiler_frontend::source::{
    FrozenIdentityHandle, SourceDatabase, SourceSpan, SpanResolutionSources,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

/// Which module a verification verdict belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ConstraintModuleSite {
    Base,
    Sidecar(GeneratedFunctionIdentity),
}

/// One Moth-source function in the verification universe.
struct ConstraintFunctionFacts<'hir> {
    module_index: usize,
    function: FunctionId,
    summary: ConstraintSummaryBits,
    analysis: FunctionConstraintAnalysis,
    /// Projected boundaries and fast evidence; verification only reads them.
    constraint_evidence: Option<&'hir HirConstraintEvidence>,
    calls: Vec<HirSelectedCallSite>,
    name_path: Option<PathId>,
    /// The declared name of a generic instance, whose own path is a compiler-made one.
    generated_name: Option<&'hir str>,
}

impl ConstraintFunctionFacts<'_> {
    /// The name the user wrote for this function.
    fn declared_name(&self) -> Option<EvidenceName> {
        self.generated_name
            .map(|name| EvidenceName::Owned(name.to_owned()))
            .or_else(|| self.name_path.map(EvidenceName::Path))
    }

    fn boundaries(&self) -> &[HirConstraintBoundary] {
        self.constraint_evidence
            .map_or(&[], |evidence| evidence.boundaries.as_slice())
    }

    fn fast_use(&self) -> &[HirFastUseWitness] {
        self.constraint_evidence
            .map_or(&[], |evidence| evidence.fast_use.as_slice())
    }
}

/// Evidence owned by a non-local callable.
struct LeafFacts {
    bits: ConstraintSummaryBits,
    name: String,
    /// Whether an external has no trusted numeric contract.
    unknown_numeric: bool,
    /// Whether an external has no registered suspension fact.
    unknown_suspension: bool,
    external: bool,
    /// Whether this is a callback parameter, whose own head states what it guarantees.
    callback: bool,
}

impl LeafFacts {
    /// Evidence for a Moth-source callable whose body belongs to another module.
    fn from_summary(summary: &PublicCallSummary, name: &str) -> Self {
        Self {
            bits: ConstraintSummaryBits::from_summary(summary),
            name: name.to_owned(),
            unknown_numeric: false,
            unknown_suspension: false,
            external: false,
            callback: false,
        }
    }

    fn callee_facts(&self) -> ConstraintCalleeFacts {
        ConstraintCalleeFacts {
            bits: self.bits,
            unknown_external: self.unknown_numeric,
            external_contract: self.external,
        }
    }
}

/// One module's final HIR, functions, summaries and target-related leaf facts.
struct ConstraintModuleFacts<'hir> {
    site: ConstraintModuleSite,
    /// Final HIR retained by reference; verification never re-runs phase B or clones bodies.
    hir: &'hir HirModule,
    /// Declaring-domain spans for a sidecar; `None` for the base module's live database.
    source_owner: Option<FrozenIdentityHandle>,
    functions: Vec<ConstraintFunctionFacts<'hir>>,
    function_by_id: FxHashMap<FunctionId, usize>,
    public_origins: &'hir FxHashMap<OriginFunctionId, FunctionId>,
    private_origins: &'hir FxHashMap<ModulePrivateExecutableIdentity, FunctionId>,
    imported_leaves: FxHashMap<OriginFunctionId, LeafFacts>,
    private_leaves: FxHashMap<ModulePrivateExecutableIdentity, LeafFacts>,
    generated_leaves: FxHashMap<GeneratedFunctionIdentity, LeafFacts>,
    callback_leaves: FxHashMap<CallbackContractId, LeafFacts>,
}

/// A final-HIR, final-summary snapshot used by verification.
pub(crate) struct ConstraintUniverse<'hir> {
    modules: Vec<ConstraintModuleFacts<'hir>>,
    /// Every owned generated root across the base and completed sidecars.
    ///
    /// WHAT: one identity to `(module, function)` row per final HIR that owns the body.
    /// WHY: phase B resolves generated calls through its global node index. Verification needs the
    ///      same ownership to follow a witness into a materialised body instead of stopping at a
    ///      published summary leaf. This is diagnostic metadata only and copies no HIR.
    generated_targets: FxHashMap<GeneratedFunctionIdentity, (usize, usize)>,
    base_public_origins: &'hir FxHashMap<OriginFunctionId, FunctionId>,
    base_private_origins: &'hir FxHashMap<ModulePrivateExecutableIdentity, FunctionId>,
    external_leaves: FxHashMap<ExternalFunctionId, LeafFacts>,
}

/// One module's failed verification and its diagnostics.
pub(crate) struct ConstraintFailure {
    pub(crate) site: ConstraintModuleSite,
    pub(crate) diagnostics: DiagnosticBag,
}

/// One active guarantee per callable, independent of import spelling and
/// whether this transaction owns the body or only its published summary.
#[derive(PartialEq, Eq, Hash)]
enum SelectedCallable<'a> {
    Local(PathId),
    Imported(&'a OriginFunctionId),
    Private(&'a ModulePrivateExecutableIdentity),
    Generic(&'a GeneratedFunctionIdentity),
}

/// One callable a call target names.
enum ResolvedTarget<'a> {
    Function { module: usize, index: usize },
    Leaf(&'a LeafFacts),
    Missing { name: String },
}

impl<'a> ResolvedTarget<'a> {
    fn bits(&self, universe: &ConstraintUniverse) -> ConstraintSummaryBits {
        match self {
            Self::Function { module, index } => universe.modules[*module].functions[*index].summary,
            Self::Leaf(leaf) => leaf.bits,
            Self::Missing { .. } => ConstraintSummaryBits::unknown(),
        }
    }

    /// Whether nothing certifies the fact that `guarantee` depends on.
    fn unknown(&self, guarantee: TraceGuarantee) -> bool {
        match self {
            Self::Function { .. } => false,
            Self::Leaf(leaf) => match guarantee {
                TraceGuarantee::Fast | TraceGuarantee::Trap => leaf.unknown_numeric,
                TraceGuarantee::Suspend => leaf.unknown_suspension,
            },
            Self::Missing { .. } => true,
        }
    }

    fn name(&self) -> Option<&str> {
        match self {
            Self::Function { .. } => None,
            Self::Leaf(leaf) => Some(&leaf.name),
            Self::Missing { name, .. } => Some(name.as_str()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Guarantee {
    Fast,
    Trap,
    Fail,
    Suspend,
}

impl Guarantee {
    fn violated(constraint: ExecutionConstraint, bits: ConstraintSummaryBits) -> Option<Self> {
        match constraint {
            ExecutionConstraint::NotUseFastMath if bits.uses_fast_semantics => Some(Self::Fast),
            ExecutionConstraint::NotFail if bits.may_trap => Some(Self::Trap),
            ExecutionConstraint::NotFail if bits.may_fail => Some(Self::Fail),
            ExecutionConstraint::NotSuspend if bits.may_suspend => Some(Self::Suspend),
            _ => None,
        }
    }

    /// A settled summary can give the exact hazard even when the provider body is unavailable.
    fn without_body_reason(self, unknown: bool) -> InvalidSourceConstraintReason {
        match self.trace_guarantee() {
            None => InvalidSourceConstraintReason::EscapingError,
            Some(trace) if unknown => trace.unknown_reason(),
            Some(trace) => trace.unavailable_reason(),
        }
    }

    /// The traceable guarantee, or `None` for a recoverable failure.
    ///
    /// WHY: a failure witness is always the boundary-local escaping edge or call the analyzer
    ///      selected, so `must NOT_FAIL` failure evidence never needs a call-chain walk.
    fn trace_guarantee(self) -> Option<TraceGuarantee> {
        match self {
            Self::Fast => Some(TraceGuarantee::Fast),
            Self::Trap => Some(TraceGuarantee::Trap),
            Self::Suspend => Some(TraceGuarantee::Suspend),
            Self::Fail => None,
        }
    }
}

/// The guarantees whose evidence can lie behind a bounded call chain.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TraceGuarantee {
    Fast,
    Trap,
    Suspend,
}

impl TraceGuarantee {
    fn unknown_reason(self) -> InvalidSourceConstraintReason {
        match self {
            Self::Fast => InvalidSourceConstraintReason::UnknownFastEvidence,
            Self::Trap => InvalidSourceConstraintReason::UnknownTrapEvidence,
            Self::Suspend => InvalidSourceConstraintReason::UnknownSuspension,
        }
    }

    fn unavailable_reason(self) -> InvalidSourceConstraintReason {
        match self {
            Self::Fast => InvalidSourceConstraintReason::UnavailableCalleeFastEvidence,
            Self::Trap => InvalidSourceConstraintReason::UnavailableCalleeTrapEvidence,
            Self::Suspend => InvalidSourceConstraintReason::SuspendingCallee,
        }
    }

    fn callback_reason(self) -> InvalidSourceConstraintReason {
        match self {
            Self::Fast => InvalidSourceConstraintReason::CallbackMayUseFastMath,
            Self::Trap => InvalidSourceConstraintReason::CallbackMayFail,
            Self::Suspend => InvalidSourceConstraintReason::SuspendingCallee,
        }
    }

    fn beyond_bound_reason(self) -> InvalidSourceConstraintReason {
        match self {
            Self::Fast => InvalidSourceConstraintReason::FastEvidenceBeyondWitnessBound,
            Self::Trap => InvalidSourceConstraintReason::TrapEvidenceBeyondWitnessBound,
            Self::Suspend => InvalidSourceConstraintReason::SuspensionBeyondWitnessBound,
        }
    }

    fn recursive_cycle_reason(self) -> InvalidSourceConstraintReason {
        match self {
            Self::Fast => InvalidSourceConstraintReason::FastEvidenceRecursiveCycle,
            Self::Trap => InvalidSourceConstraintReason::TrapEvidenceRecursiveCycle,
            Self::Suspend => InvalidSourceConstraintReason::SuspensionRecursiveCycle,
        }
    }

    fn bit(self, bits: ConstraintSummaryBits) -> bool {
        match self {
            Self::Fast => bits.uses_fast_semantics,
            Self::Trap => bits.may_trap,
            Self::Suspend => bits.may_suspend,
        }
    }

    fn witness(self, analysis: &FunctionConstraintAnalysis) -> Option<ConstraintWitness> {
        match self {
            Self::Fast => analysis.fast_witness,
            Self::Trap => analysis.trap_witness,
            Self::Suspend => analysis.suspend_witness,
        }
    }
}

enum EvidenceName {
    Owned(String),
    Path(PathId),
}

impl EvidenceName {
    fn intern(
        self,
        string_table: &mut StringTable,
        path_fork: &PathInternerFork,
    ) -> Option<StringId> {
        match self {
            Self::Owned(name) => Some(string_table.get_or_intern(name)),
            Self::Path(path) => path_fork.component(path),
        }
    }
}

/// One authored witness span and the verification module whose source domain owns it.
///
/// WHAT: pairs a span with the module whose final HIR produced it.
/// WHY: source identities are only unique inside one identity domain. A witness that crosses a
///      materialised sidecar boundary must render each label through the owning module's frozen
///      source context, not the boundary module's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WitnessSpan {
    module_index: usize,
    span: SourceSpan,
}

/// The demand site and the owner of the guarantee's declaration need not be the same.
struct DiagnosticBoundary<'a> {
    site: ConstraintSite,
    primary_owner: Option<&'a FrozenIdentityHandle>,
    imposed_by_owner: Option<&'a FrozenIdentityHandle>,
}

struct WitnessOutcome {
    reason: InvalidSourceConstraintReason,
    evidence: Option<WitnessSpan>,
    name: Option<EvidenceName>,
    hops: Vec<Option<WitnessSpan>>,
}

/// One bounded witness search result.
enum TracedWitness {
    /// A complete evidence path, ready to render.
    Evidence(WitnessOutcome),
    /// This edge returned to an already visited function without reaching evidence.
    Cycle(WitnessOutcome),
}

impl TracedWitness {
    fn into_outcome(self) -> WitnessOutcome {
        match self {
            Self::Evidence(outcome) | Self::Cycle(outcome) => outcome,
        }
    }
}

impl<'hir> ConstraintUniverse<'hir> {
    /// Snapshot final functions, summaries, boundary rows and call sites.
    ///
    /// WHAT: one borrowed read-only universe over the base module and every completed sidecar, or
    ///       `None` when there is neither an authored boundary nor a selected-method demand.
    /// WHY: statement regions need the final HIR after phase-B write-back, and copying bodies or a
    ///      compact CFG would duplicate the very facts verification must read. Borrowed HIR keeps
    ///      the walk exact without a mutable sidecar borrow. Phase B has already published the
    ///      bits, so a module with no boundary needs no universe and no per-function analysis.
    pub(crate) fn build(
        base_hir: &'hir HirModule,
        base_report: &'hir BorrowCheckReport,
        transaction: &'hir GeneratedFunctionTransaction<'_>,
        external_registry: &'hir ExternalPackageRegistry,
        has_selected_method_constraints: bool,
    ) -> Result<Option<Self>, InfrastructureFailure> {
        let mut sidecar_identities = transaction
            .completed_link_facts()
            .map(|(identity, _)| identity.clone())
            .collect::<Vec<_>>();
        sidecar_identities.sort();
        sidecar_identities.dedup();

        let has_boundaries = has_selected_method_constraints
            || module_has_constraint_boundaries(base_hir)
            || sidecar_identities.iter().any(|identity| {
                module_has_constraint_boundaries(
                    &transaction.sidecar(identity).module.executable.hir,
                )
            });
        if !has_boundaries {
            return Ok(None);
        }

        let mut modules = vec![collect_module(
            0,
            ConstraintModuleSite::Base,
            base_hir,
            base_report,
            None,
        )?];

        for identity in &sidecar_identities {
            let sidecar = transaction.sidecar(identity);
            modules.push(collect_module(
                modules.len(),
                ConstraintModuleSite::Sidecar(identity.clone()),
                &sidecar.module.executable.hir,
                &sidecar.module.executable.borrow_analysis,
                Some(sidecar.source_owner().clone()),
            )?);
        }

        let base_public_origins = modules[0].public_origins;
        let base_private_origins = modules[0].private_origins;

        let generated_targets = collect_generated_targets(&modules);

        let mut universe = Self {
            modules,
            generated_targets,
            base_public_origins,
            base_private_origins,
            external_leaves: collect_external_leaves(external_registry),
        };

        // Resolve every function against the final bits, then store the analyses. The resolver
        // borrows the universe immutably; analyses are collected separately and assigned after.
        let mut analyses = Vec::with_capacity(universe.modules.len());
        for (module_index, module) in universe.modules.iter().enumerate() {
            let mut module_analyses = Vec::with_capacity(module.functions.len());
            for facts in &module.functions {
                module_analyses.push(analyze_function(module.hir, facts.function, |target| {
                    universe.resolve_callee_facts(module_index, target)
                }));
            }
            analyses.push(module_analyses);
        }

        for (module, module_analyses) in universe.modules.iter_mut().zip(analyses) {
            for (facts, analysis) in module.functions.iter_mut().zip(module_analyses) {
                facts.analysis = analysis;
            }
        }

        Ok(Some(universe))
    }

    /// Report the first module with a broken selection, otherwise the first
    /// failed boundary. Each bag refers to one module's type environment.
    pub(crate) fn verify<'checks>(
        &self,
        checks_for: impl Fn(&ConstraintModuleSite) -> &'checks [SelectedMethodConstraint],
        transaction: &GeneratedFunctionTransaction<'_>,
        source_files: &SourceDatabase,
        string_table: &mut StringTable,
        path_fork: &PathInternerFork,
    ) -> Option<ConstraintFailure> {
        let mut first_failure = None;
        for (module_index, module) in self.modules.iter().enumerate() {
            let checks = checks_for(&module.site);
            let locals_by_path = if checks.iter().any(|check| {
                matches!(
                    check.method,
                    SelectedMethod::Source(SourceFunctionTarget::Local(_))
                )
            }) {
                module
                    .functions
                    .iter()
                    .filter_map(|facts| Some((facts.name_path?, facts.function)))
                    .collect()
            } else {
                FxHashMap::default()
            };
            let mut diagnostics = DiagnosticBag::new();
            let mut selected = FxHashSet::default();
            for check in checks {
                let Some(constraint) = check.constraint else {
                    continue;
                };
                let callable = match &check.method {
                    SelectedMethod::Source(SourceFunctionTarget::Local(path)) => {
                        Some(SelectedCallable::Local(*path))
                    }
                    SelectedMethod::Source(SourceFunctionTarget::Imported { origin, .. }) => {
                        Some(SelectedCallable::Imported(origin))
                    }
                    SelectedMethod::Source(SourceFunctionTarget::ModulePrivate {
                        identity,
                        ..
                    }) => Some(SelectedCallable::Private(identity)),
                    SelectedMethod::Generic(identity) => Some(SelectedCallable::Generic(identity)),
                    SelectedMethod::FallibleBuiltin(_)
                    | SelectedMethod::Source(SourceFunctionTarget::Generated { .. }) => None,
                };
                if let Some(callable) = callable
                    && !selected.insert((callable, constraint))
                {
                    continue;
                }
                let mut verify = |resolved: ResolvedTarget<'_>, string_table: &mut StringTable| {
                    if let Some(draft) = self.selected_method_diagnostic(
                        module,
                        check,
                        resolved,
                        string_table,
                        path_fork,
                    ) {
                        diagnostics.push(draft);
                    }
                };
                match &check.method {
                    SelectedMethod::Source(SourceFunctionTarget::Local(path)) => verify(
                        locals_by_path
                            .get(path)
                            .map(|function| self.function_target(module_index, *function))
                            .unwrap_or_else(|| ResolvedTarget::Missing {
                                name: path_fork
                                    .component(*path)
                                    .map_or("<local method>", |name| string_table.resolve(name))
                                    .to_owned(),
                            }),
                        string_table,
                    ),
                    SelectedMethod::Source(SourceFunctionTarget::Imported { origin, .. }) => {
                        verify(
                            self.resolve_target(
                                module_index,
                                &CallTarget::CrossModule(origin.clone()),
                            ),
                            string_table,
                        );
                    }
                    SelectedMethod::Source(SourceFunctionTarget::ModulePrivate {
                        identity,
                        ..
                    }) => {
                        verify(
                            self.resolve_target(
                                module_index,
                                &CallTarget::ModulePrivate(identity.clone()),
                            ),
                            string_table,
                        );
                    }
                    SelectedMethod::Source(SourceFunctionTarget::Generated { .. }) => {
                        crate::compiler_bug!(
                            CompilerStage::GenericMaterialisation,
                            "an ordinary selected method named a generated instance"
                        )
                    }
                    SelectedMethod::FallibleBuiltin(name) => {
                        let failure = WitnessOutcome {
                            reason: InvalidSourceConstraintReason::EscapingError,
                            evidence: None,
                            name: None,
                            hops: Vec::new(),
                        }
                        .into_failure_at(
                            DiagnosticBoundary {
                                site: check.site,
                                primary_owner: module.source_owner.as_ref(),
                                imposed_by_owner: check
                                    .trait_source_owner
                                    .as_ref()
                                    .or(module.source_owner.as_ref()),
                            },
                            self,
                            Some(*name),
                            string_table,
                            path_fork,
                        );
                        diagnostics.push(failure);
                    }
                    SelectedMethod::Generic(identity) => {
                        if let Some(&(module, index)) = self.generated_targets.get(identity) {
                            verify(ResolvedTarget::Function { module, index }, string_table);
                        } else {
                            // A previously published instance is immutable; use its verified summary.
                            let summary = transaction.summary(identity).unwrap_or_else(|| {
                                crate::compiler_bug!(
                                    CompilerStage::GenericMaterialisation,
                                    "a selected generic method has no settled call summary"
                                )
                            });
                            if Guarantee::violated(
                                constraint,
                                ConstraintSummaryBits::from_summary(summary),
                            )
                            .is_some()
                            {
                                let leaf = LeafFacts::from_summary(
                                    summary,
                                    identity.declaration().defining_name(),
                                );
                                verify(ResolvedTarget::Leaf(&leaf), string_table);
                            }
                        }
                    }
                }
            }
            // The failed method also taints every dependent caller's summary.
            // Report the selected methods together, not the resulting cascades.
            if diagnostics.has_errors() {
                return Some(ConstraintFailure {
                    site: module.site.clone(),
                    diagnostics,
                });
            }
            if first_failure.is_some() {
                continue;
            }
            let frozen_context = module.source_owner.as_ref().and_then(|owner| owner.get());
            let sources = SpanResolutionSources::new(Some(source_files), frozen_context);
            for facts in &module.functions {
                for boundary in facts.boundaries() {
                    let failures = match boundary.statement {
                        Some(_) => self.verify_statement_boundary(
                            module,
                            facts,
                            boundary,
                            &sources,
                            string_table,
                            path_fork,
                        ),
                        None => self.verify_whole_function_boundary(
                            facts,
                            boundary,
                            string_table,
                            path_fork,
                        ),
                    };
                    diagnostics.extend(failures.into_iter().flatten());
                }
            }
            if diagnostics.has_errors() {
                let failure = ConstraintFailure {
                    site: module.site.clone(),
                    diagnostics,
                };
                first_failure = Some(failure);
            }
        }
        first_failure
    }

    fn selected_method_diagnostic(
        &self,
        module: &ConstraintModuleFacts<'_>,
        check: &SelectedMethodConstraint,
        resolved: ResolvedTarget<'_>,
        string_table: &mut StringTable,
        path_fork: &PathInternerFork,
    ) -> Option<DiagnosticDraft> {
        let constraint = check.constraint?;
        let guarantee = Guarantee::violated(constraint, resolved.bits(self))?;
        let mut site = check.site;
        let mut primary_owner = module.source_owner.as_ref();
        let (name, outcome) = match resolved {
            ResolvedTarget::Function { module, index } => {
                let facts = &self.modules[module].functions[index];
                // A stated guarantee is nearer than the active demand. Keep the
                // requirement label and both remedies, but report the method only once.
                if let Some(span) = facts
                    .boundaries()
                    .iter()
                    .filter(|boundary| boundary.statement.is_none())
                    .find_map(|boundary| boundary.required.span(constraint))
                    && let ConstraintOrigin::Conformance { trait_span } = site.origin
                {
                    site = ConstraintSite {
                        span,
                        origin: ConstraintOrigin::AuthoredAndRequired { trait_span },
                    };
                    primary_owner = self.modules[module].source_owner.as_ref();
                }
                let name = facts.declared_name();
                let outcome = self.trace_witness(facts, guarantee).unwrap_or_else(|| {
                    crate::compiler_bug!(
                        CompilerStage::ProjectBuildAssembly,
                        "a settled selected-method hazard has no verification witness"
                    )
                });
                (name, outcome)
            }
            _ => {
                let name = resolved.name().map(str::to_owned);
                let unknown = matches!(resolved, ResolvedTarget::Missing { .. });
                let outcome = WitnessOutcome {
                    reason: guarantee.without_body_reason(unknown),
                    evidence: None,
                    name: name.clone().map(EvidenceName::Owned),
                    hops: Vec::new(),
                };
                (name.map(EvidenceName::Owned), outcome)
            }
        };
        let name = name.and_then(|name| name.intern(string_table, path_fork));
        let mut failure = outcome.into_failure_at(
            DiagnosticBoundary {
                site,
                primary_owner,
                imposed_by_owner: check
                    .trait_source_owner
                    .as_ref()
                    .or(module.source_owner.as_ref()),
            },
            self,
            name,
            string_table,
            path_fork,
        );
        if matches!(site.origin, ConstraintOrigin::AuthoredAndRequired { .. }) {
            let index = failure.label_count();
            failure = failure.with_label(
                Some(check.site.span),
                Some(LabelDraftMessage::ConstraintDemand),
            );
            if let Some(owner) = &module.source_owner {
                failure = failure.with_label_frozen_identity_handle(index, owner.clone());
            }
        }
        if let Some((span, owner)) = &check.imported_method_site {
            let index = failure.label_count();
            failure = failure
                .with_label(Some(*span), Some(LabelDraftMessage::ReceiverMethodSite))
                .with_label_frozen_identity_handle(index, owner.clone());
        }
        Some(failure)
    }

    /// Verify one whole-function boundary.
    ///
    /// WHAT: returns at most one failure per guarantee: fast use, then a possible failure, then
    ///       suspension.
    /// WHY: each guarantee labels its violation at the constraint that declared it, and returning
    ///      drafts keeps the diagnostic sink with the caller that owns it.
    fn verify_whole_function_boundary(
        &self,
        facts: &ConstraintFunctionFacts,
        boundary: &HirConstraintBoundary,

        string_table: &mut StringTable,
        path_fork: &PathInternerFork,
    ) -> [Option<DiagnosticDraft>; 3] {
        ExecutionConstraint::ALL.map(|constraint| {
            let site = boundary.required.site(constraint)?;
            let guarantee = Guarantee::violated(constraint, facts.analysis.bits)?;
            self.trace_witness(facts, guarantee)
                .map(|outcome| outcome.into_failure(site, self, facts, string_table, path_fork))
        })
    }

    /// Verify one statement boundary, skipping a boundary whose handler path is dead.
    ///
    /// WHAT: analyses the authored statement region once, then applies the guarantees this run
    ///       declares and returns at most one failure per guarantee.
    /// WHY: the region reuses the converged bits and call summaries, and a draft leaves diagnostic
    ///      emission to the caller instead of threading the bag through the region analysis.
    ///      `NOT_SUSPEND` never prefixes a statement, so the last slot is always empty.
    fn verify_statement_boundary(
        &self,
        module: &ConstraintModuleFacts<'hir>,
        facts: &ConstraintFunctionFacts,
        boundary: &HirConstraintBoundary,
        sources: &SpanResolutionSources<'_>,
        string_table: &mut StringTable,
        path_fork: &PathInternerFork,
    ) -> [Option<DiagnosticDraft>; 3] {
        let Some(statement) = boundary.statement else {
            // Whole-function boundaries are verified by their own path.
            return [None, None, None];
        };
        let region = analyze_statement_region(
            module.hir,
            facts.function,
            statement.start,
            statement.end,
            sources,
            &|target| self.resolve_callee_facts(facts.module_index, target),
        );
        if !region.has_live_region_site {
            return [None, None, None];
        }
        // A guarantee the whole function already requires is checked and reported there, so a
        // statement inside it never repeats the violation.
        let owned_site = |constraint: ExecutionConstraint| {
            let required_by_function = facts.boundaries().iter().any(|enclosing| {
                enclosing.statement.is_none() && enclosing.required.span(constraint).is_some()
            });
            boundary
                .required
                .site(constraint)
                .filter(|_| !required_by_function)
        };
        let no_fast_math = owned_site(ExecutionConstraint::NotUseFastMath);
        let no_failure = owned_site(ExecutionConstraint::NotFail);

        let fast = if let Some(site) = no_fast_math {
            region
                .fast_witness
                .and_then(|witness| self.trace_region_witness(facts, Guarantee::Fast, witness))
                .map(|outcome| outcome.into_failure(site, self, facts, string_table, path_fork))
        } else {
            None
        };
        let failure = if let Some(site) = no_failure {
            let violation = if let Some(witness) = region.trap_witness {
                Some((Guarantee::Trap, witness))
            } else {
                region
                    .fail_witness
                    .map(|witness| (Guarantee::Fail, witness))
            };
            violation
                .and_then(|(guarantee, witness)| {
                    self.trace_region_witness(facts, guarantee, witness)
                })
                .map(|outcome| outcome.into_failure(site, self, facts, string_table, path_fork))
        } else {
            None
        };
        [fast, failure, None]
    }

    /// Follow one guarantee's selected local witness through at most three call hops.
    ///
    /// A recoverable failure witness is already the escaping edge itself, so `Fail` returns it
    /// directly and never walks the call graph.
    fn trace_witness(
        &self,
        facts: &ConstraintFunctionFacts,
        guarantee: Guarantee,
    ) -> Option<WitnessOutcome> {
        let Some(guarantee) = guarantee.trace_guarantee() else {
            return direct_outcome(facts.analysis.fail_witness?, facts.module_index, &[]);
        };
        let mut visited = FxHashSet::default();
        self.trace_witness_from(facts, guarantee, &mut visited, Vec::new())
            .map(TracedWitness::into_outcome)
    }

    fn trace_witness_from(
        &self,
        facts: &ConstraintFunctionFacts,
        guarantee: TraceGuarantee,
        visited: &mut FxHashSet<(usize, FunctionId)>,
        hops: Vec<Option<WitnessSpan>>,
    ) -> Option<TracedWitness> {
        if !visited.insert((facts.module_index, facts.function)) {
            return Some(TracedWitness::Cycle(WitnessOutcome {
                reason: guarantee.recursive_cycle_reason(),
                evidence: None,
                name: facts
                    .declared_name()
                    .or_else(|| Some(EvidenceName::Owned("<recursive function>".to_owned()))),
                hops,
            }));
        }

        // A local fast ledger witness is always direct evidence. Prefer a spaced witness over a
        // generated operation with no authored span so a range guard or write-back is named
        // instead of a generated ordinal with no location.
        if guarantee == TraceGuarantee::Fast
            && let Some(witness) = select_fast_use_witness(facts.fast_use())
        {
            return Some(TracedWitness::Evidence(WitnessOutcome {
                reason: witness.0,
                evidence: witness.1.map(|span| WitnessSpan {
                    module_index: facts.module_index,
                    span,
                }),
                name: None,
                hops,
            }));
        }

        let witness = guarantee.witness(&facts.analysis)?;
        self.trace_witness_kind(facts, guarantee, witness, visited, hops)
    }

    /// Trace one statement-region witness. The region already selected the first local fact, so
    /// only the call-chain continuation is shared with the whole-function path.
    fn trace_region_witness(
        &self,
        facts: &ConstraintFunctionFacts,
        guarantee: Guarantee,
        witness: ConstraintWitness,
    ) -> Option<WitnessOutcome> {
        let Some(guarantee) = guarantee.trace_guarantee() else {
            return direct_outcome(witness, facts.module_index, &[]);
        };
        let mut visited = FxHashSet::default();
        visited.insert((facts.module_index, facts.function));
        self.trace_witness_kind(facts, guarantee, witness, &mut visited, Vec::new())
            .map(TracedWitness::into_outcome)
    }

    fn trace_witness_kind(
        &self,
        facts: &ConstraintFunctionFacts,
        guarantee: TraceGuarantee,
        witness: ConstraintWitness,
        visited: &mut FxHashSet<(usize, FunctionId)>,
        hops: Vec<Option<WitnessSpan>>,
    ) -> Option<TracedWitness> {
        if let Some(outcome) = direct_outcome(witness, facts.module_index, &hops) {
            return Some(TracedWitness::Evidence(outcome));
        }

        if matches!(
            witness.kind,
            ConstraintWitnessKind::FastUnknownExternal | ConstraintWitnessKind::TrapUnknownExternal
        ) {
            let resolved = self.resolve_target_at_span(facts, witness.span, guarantee);
            return Some(TracedWitness::Evidence(self.leaf_outcome(
                resolved,
                guarantee,
                witness.span.map(|span| WitnessSpan {
                    module_index: facts.module_index,
                    span,
                }),
                hops,
            )));
        }

        // The remaining witness kinds name a call. Try the selected site first, then every other
        // call site in this function that carries the guarantee bit, so a recursive cycle on one
        // edge cannot hide a leaf reachable from another. Phase B and this walk use the same
        // resolver, so at least one candidate must carry the bit.
        // Fast use counts in selected dead code, but traps and suspension only where they can run.
        let live_calls;
        let calls = match guarantee {
            TraceGuarantee::Fast => facts.calls.as_slice(),
            TraceGuarantee::Trap | TraceGuarantee::Suspend => {
                live_calls = collect_live_call_sites(
                    self.modules[facts.module_index].hir,
                    facts.function,
                    |target| self.resolve_callee_facts(facts.module_index, target),
                );
                live_calls.as_slice()
            }
        };
        let mut cycle = None;
        for call in self.ordered_call_candidates(facts.module_index, calls, witness.span, guarantee)
        {
            let resolved = self.resolve_target(facts.module_index, &call.target);
            match resolved {
                ResolvedTarget::Function { module, index } => {
                    let callee_facts = &self.modules[module].functions[index];
                    if hops.len() == MAX_CALL_HOPS {
                        return Some(TracedWitness::Evidence(WitnessOutcome {
                            reason: guarantee.beyond_bound_reason(),
                            evidence: None,
                            name: callee_facts.declared_name(),
                            hops,
                        }));
                    }
                    let mut callee_hops = hops.clone();
                    callee_hops.push(call.span.map(|span| WitnessSpan {
                        module_index: facts.module_index,
                        span,
                    }));
                    match self.trace_witness_from(callee_facts, guarantee, visited, callee_hops) {
                        Some(TracedWitness::Evidence(outcome)) => {
                            return Some(TracedWitness::Evidence(outcome));
                        }
                        Some(TracedWitness::Cycle(outcome)) => {
                            cycle.get_or_insert(outcome);
                        }
                        None => {}
                    }
                }
                ResolvedTarget::Leaf(_) | ResolvedTarget::Missing { .. } => {
                    return Some(TracedWitness::Evidence(self.leaf_outcome(
                        resolved,
                        guarantee,
                        call.span.map(|span| WitnessSpan {
                            module_index: facts.module_index,
                            span,
                        }),
                        hops,
                    )));
                }
            }
        }

        if let Some(outcome) = cycle {
            return Some(TracedWitness::Cycle(outcome));
        }
        Some(TracedWitness::Evidence(WitnessOutcome {
            reason: guarantee.unknown_reason(),
            evidence: witness.span.map(|span| WitnessSpan {
                module_index: facts.module_index,
                span,
            }),
            name: None,
            hops,
        }))
    }

    /// Call sites to try for one call witness, most specific first.
    ///
    /// WHAT: calls at the selected witness span that carry the guarantee bit, then every other
    ///       given call site that carries it.
    /// WHY: the analyzer reports the first local call witness. When that edge closes a recursive
    ///      cycle, a later call site can still reach the evidence that made the bit true.
    fn ordered_call_candidates<'a>(
        &self,
        caller_module: usize,
        calls: &'a [HirSelectedCallSite],
        span: Option<SourceSpan>,
        guarantee: TraceGuarantee,
    ) -> Vec<&'a HirSelectedCallSite> {
        let (mut candidates, others): (Vec<_>, Vec<_>) = calls
            .iter()
            .filter(|call| self.call_carries(call, caller_module, guarantee))
            .partition(|call| span.is_some() && call.span == span);
        candidates.extend(others);
        candidates
    }

    fn call_carries(
        &self,
        call: &HirSelectedCallSite,
        caller_module: usize,
        guarantee: TraceGuarantee,
    ) -> bool {
        guarantee.bit(self.resolve_target(caller_module, &call.target).bits(self))
    }

    fn leaf_outcome(
        &self,
        resolved: ResolvedTarget<'_>,
        guarantee: TraceGuarantee,
        evidence: Option<WitnessSpan>,
        hops: Vec<Option<WitnessSpan>>,
    ) -> WitnessOutcome {
        let reason = match &resolved {
            _ if resolved.unknown(guarantee) => guarantee.unknown_reason(),
            ResolvedTarget::Leaf(leaf) if leaf.callback => guarantee.callback_reason(),
            _ => guarantee.unavailable_reason(),
        };
        let name = resolved
            .name()
            .map(|name| EvidenceName::Owned(name.to_owned()));
        WitnessOutcome {
            reason,
            evidence,
            name,
            hops,
        }
    }

    fn resolve_target_at_span(
        &self,
        facts: &ConstraintFunctionFacts,
        span: Option<SourceSpan>,
        guarantee: TraceGuarantee,
    ) -> ResolvedTarget<'_> {
        self.callee_at_span(facts, span, guarantee)
            .unwrap_or_else(|| ResolvedTarget::Missing {
                name: "<unknown callable>".to_owned(),
            })
    }

    fn callee_at_span(
        &self,
        facts: &ConstraintFunctionFacts,
        span: Option<SourceSpan>,
        guarantee: TraceGuarantee,
    ) -> Option<ResolvedTarget<'_>> {
        for call in &facts.calls {
            if span.is_some() && call.span != span {
                continue;
            }
            let resolved = self.resolve_target(facts.module_index, &call.target);
            if guarantee.bit(resolved.bits(self)) {
                return Some(resolved);
            }
        }
        None
    }

    fn resolve_callee_facts(
        &self,
        caller_module: usize,
        target: &CallTarget,
    ) -> ConstraintCalleeFacts {
        match self.resolve_target(caller_module, target) {
            ResolvedTarget::Function { module, index } => {
                ConstraintCalleeFacts::from_bits(self.modules[module].functions[index].summary)
            }
            ResolvedTarget::Leaf(leaf) => leaf.callee_facts(),
            ResolvedTarget::Missing { .. } => ConstraintCalleeFacts::unknown_external(),
        }
    }

    fn resolve_target(&self, caller_module: usize, target: &CallTarget) -> ResolvedTarget<'_> {
        match target {
            CallTarget::Local(function) => self.modules[caller_module]
                .function_by_id
                .get(function)
                .map(|index| ResolvedTarget::Function {
                    module: caller_module,
                    index: *index,
                })
                .unwrap_or_else(|| ResolvedTarget::Missing {
                    name: "<local function>".to_owned(),
                }),
            CallTarget::CrossModule(origin) => {
                if let Some(function) = self.base_public_origins.get(origin) {
                    return self.function_target(0, *function);
                }
                if let Some(leaf) = self.modules[caller_module].imported_leaves.get(origin) {
                    return ResolvedTarget::Leaf(leaf);
                }
                if let Some(leaf) = self.modules[0].imported_leaves.get(origin) {
                    return ResolvedTarget::Leaf(leaf);
                }
                ResolvedTarget::Missing {
                    name: origin.defining_name().to_owned(),
                }
            }
            CallTarget::ModulePrivate(identity) => {
                if let Some(function) = self.modules[caller_module]
                    .private_origins
                    .get(identity)
                    .copied()
                {
                    return self.function_target(caller_module, function);
                }
                if let Some(function) = self.base_private_origins.get(identity) {
                    return self.function_target(0, *function);
                }
                if let Some(leaf) = self.modules[caller_module].private_leaves.get(identity) {
                    return ResolvedTarget::Leaf(leaf);
                }
                if let Some(leaf) = self.modules[0].private_leaves.get(identity) {
                    return ResolvedTarget::Leaf(leaf);
                }
                ResolvedTarget::Missing {
                    name: identity.defining_name().to_owned(),
                }
            }
            CallTarget::Generated(identity) => {
                if let Some((module, index)) =
                    self.generated_targets.get(identity.as_ref()).copied()
                {
                    debug_assert!(
                        self.modules[caller_module]
                            .generated_leaves
                            .get(identity.as_ref())
                            .is_none_or(|leaf| {
                                leaf.bits == self.modules[module].functions[index].summary
                            }),
                        "verification and phase B disagree about {identity:?} converged bits"
                    );
                    return ResolvedTarget::Function { module, index };
                }
                if let Some(leaf) = self.modules[caller_module]
                    .generated_leaves
                    .get(identity.as_ref())
                {
                    return ResolvedTarget::Leaf(leaf);
                }
                ResolvedTarget::Missing {
                    name: identity.declaration().defining_name().to_owned(),
                }
            }
            CallTarget::Callback(contract) => {
                match self.modules[caller_module].callback_leaves.get(contract) {
                    Some(leaf) => ResolvedTarget::Leaf(leaf),
                    None => ResolvedTarget::Missing {
                        name: "<callback>".to_owned(),
                    },
                }
            }
            // An unavailable adapter doesn't change the binding's semantic guarantees.
            CallTarget::External(function) => {
                match self.external_leaves.get(&function.registry_id()) {
                    Some(leaf) => ResolvedTarget::Leaf(leaf),
                    None => ResolvedTarget::Missing {
                        name: function.name().to_owned(),
                    },
                }
            }
        }
    }

    fn function_target(&self, module: usize, function: FunctionId) -> ResolvedTarget<'_> {
        let Some(index) = self.modules[module].function_by_id.get(&function).copied() else {
            return ResolvedTarget::Missing {
                name: "<local function>".to_owned(),
            };
        };
        ResolvedTarget::Function { module, index }
    }
}

impl WitnessOutcome {
    /// Build the failure's diagnostic and point every spanned site at its owning source context.
    ///
    /// WHAT: the boundary's constraint and each label whose module issued it carry that module's
    ///       frozen owner handle.
    /// WHY: the prepared report renders the constraint and its witness in the reporting domain,
    ///      but source identities are only unique inside one domain. Attaching each owner here,
    ///      rather than letting a later pass paint every label with the reporting module's owner,
    ///      keeps a materialised body's evidence in its declaring source file and leaves
    ///      base-module labels on the live database.
    fn into_failure(
        self,
        site: ConstraintSite,
        universe: &ConstraintUniverse<'_>,
        facts: &ConstraintFunctionFacts<'_>,
        string_table: &mut StringTable,
        path_fork: &PathInternerFork,
    ) -> DiagnosticDraft {
        let owner = universe.modules[facts.module_index].source_owner.as_ref();
        let function = facts
            .declared_name()
            .and_then(|name| name.intern(string_table, path_fork));
        self.into_failure_at(
            DiagnosticBoundary {
                site,
                primary_owner: owner,
                imposed_by_owner: owner,
            },
            universe,
            function,
            string_table,
            path_fork,
        )
    }

    fn into_failure_at(
        self,
        boundary: DiagnosticBoundary<'_>,
        universe: &ConstraintUniverse<'_>,
        function: Option<StringId>,
        string_table: &mut StringTable,
        path_fork: &PathInternerFork,
    ) -> DiagnosticDraft {
        let callee = self
            .name
            .and_then(|name| name.intern(string_table, path_fork));
        let hop_spans = self
            .hops
            .iter()
            .map(|hop| hop.map(|hop| hop.span))
            .collect::<Vec<_>>();
        let evidence_span = self.evidence.map(|evidence| evidence.span);
        let mut draft = invalid_source_constraint(
            self.reason,
            callee,
            function,
            boundary.site,
            evidence_span,
            &hop_spans,
        );
        if let Some(owner) = boundary.primary_owner {
            draft.set_primary_frozen_identity_handle_if_missing(owner.clone());
        }
        for (index, hop) in self.hops.iter().enumerate() {
            if let Some(hop) = hop {
                draft = attach_label_owner(draft, index, *hop, |module| {
                    universe.modules[module].source_owner.as_ref()
                });
            }
        }
        if let Some(evidence) = self.evidence {
            draft = attach_label_owner(draft, self.hops.len(), evidence, |module| {
                universe.modules[module].source_owner.as_ref()
            });
        }
        let imposed_by = match boundary.site.origin {
            ConstraintOrigin::Authored => None,
            ConstraintOrigin::Conformance { trait_span }
            | ConstraintOrigin::AuthoredAndRequired { trait_span } => {
                trait_span.map(|span| (span, LabelDraftMessage::TraitConstraint))
            }
            ConstraintOrigin::Closure { parameter_span } => {
                parameter_span.map(|span| (span, LabelDraftMessage::CallbackConstraint))
            }
        };
        if let Some((span, message)) = imposed_by {
            let label = draft.label_count();
            draft = draft.with_label(Some(span), Some(message));
            if let Some(owner) = boundary.imposed_by_owner {
                draft = draft.with_label_frozen_identity_handle(label, owner.clone());
            }
        }
        draft
    }
}

/// Point one label at the frozen source context of the module that owns its span.
///
/// WHAT: attaches the owner handle for the label's own module whenever that module has one.
/// WHY: the diagnostic's labels each carry a span from one verification module. The boundary
///      module's handle is the same declaring-domain handle convergence attaches to the primary
///      directive, so attaching it per label here keeps one owner rule instead of relying on a
///      blanket pass. Base-module labels have no handle because their spans resolve against the
///      report's live source database. A sidecar can reach a base-owned span only through a base
///      local function of its own declaring module, whose sources its frozen context covers, so a
///      handle-free base label still resolves in the right domain.
fn attach_label_owner<'a>(
    draft: DiagnosticDraft,
    label_index: usize,
    span: WitnessSpan,
    owner_of: impl Fn(usize) -> Option<&'a FrozenIdentityHandle>,
) -> DiagnosticDraft {
    let Some(owner) = owner_of(span.module_index) else {
        return draft;
    };
    draft.with_label_frozen_identity_handle(label_index, owner.clone())
}

/// Choose the most informative selected fast-use witness for a diagnostic.
///
/// WHAT: the first witness with an authored span, or the first witness when every row is generated.
/// WHY: a fast range loop also generates an ordinal operation with no authored span. The range
///      guard or write-back is the evidence the user can act on, so a spaced row wins.
fn select_fast_use_witness(
    fast_use: &[HirFastUseWitness],
) -> Option<(InvalidSourceConstraintReason, Option<SourceSpan>)> {
    let witness = fast_use
        .iter()
        .find(|witness| witness.span.is_some())
        .or_else(|| fast_use.first())?;
    let reason = match witness.provenance {
        HirFastUseProvenance::AuthoredArithmetic => InvalidSourceConstraintReason::FastOperation,
        HirFastUseProvenance::RangeGuard => InvalidSourceConstraintReason::FastRangeGuard,
        HirFastUseProvenance::StoreConversion => InvalidSourceConstraintReason::FastWriteBack,
    };
    Some((reason, witness.span))
}

/// The direct reason one local witness proves, or `None` when the witness names a call.
fn direct_reason(
    kind: ConstraintWitnessKind,
    trap_causes: TrapCauseMask,
) -> Option<InvalidSourceConstraintReason> {
    use InvalidSourceConstraintReason as Reason;
    Some(match kind {
        ConstraintWitnessKind::FastArithmetic => Reason::FastOperation,
        ConstraintWitnessKind::FastRangeGuard => Reason::FastRangeGuard,
        ConstraintWitnessKind::FastStoreConversion => Reason::FastWriteBack,
        ConstraintWitnessKind::TrapArithmetic => {
            if trap_causes.contains(BuiltinErrorCode::DivideByZero)
                && trap_causes.contains(BuiltinErrorCode::FloatNonFinite)
            {
                Reason::TrapFloatDivision
            } else if trap_causes.contains(BuiltinErrorCode::DivideByZero)
                && trap_causes.contains(BuiltinErrorCode::IntOverflow)
            {
                // Signed `//` carries both causes, so its message must name both.
                Reason::TrapDivision
            } else if trap_causes.contains(BuiltinErrorCode::DivideByZero) {
                Reason::TrapDivideByZero
            } else if trap_causes.contains(BuiltinErrorCode::InvalidExponent) {
                Reason::TrapExponent
            } else if trap_causes.contains(BuiltinErrorCode::FloatNonFinite) {
                Reason::TrapFloatNonFinite
            } else if trap_causes.contains(BuiltinErrorCode::IntOverflow) {
                Reason::TrapOverflow
            } else {
                // The trap-cause tables only emit the four causes handled above, and a witness
                // is recorded only when at least one cause remains.
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "trap arithmetic witness lost its builtin cause"
                )
            }
        }
        ConstraintWitnessKind::TrapRangeGuard => Reason::TrapRangeGuard,
        ConstraintWitnessKind::TrapFastStoreConversion => Reason::TrapWriteBack,
        ConstraintWitnessKind::TrapAssertion => Reason::TrapAssertion,
        ConstraintWitnessKind::TrapFloatValidation => Reason::TrapFloatValidation,
        ConstraintWitnessKind::TrapConversion => Reason::TrapConversion,
        ConstraintWitnessKind::EscapingError => Reason::EscapingError,
        ConstraintWitnessKind::FastCallee
        | ConstraintWitnessKind::FastUnknownExternal
        | ConstraintWitnessKind::TrapCallee
        | ConstraintWitnessKind::TrapUnknownExternal
        | ConstraintWitnessKind::SuspendingCall => return None,
    })
}

/// Build a direct witness outcome, or `None` when the witness names a call.
fn direct_outcome(
    witness: ConstraintWitness,
    module_index: usize,
    hops: &[Option<WitnessSpan>],
) -> Option<WitnessOutcome> {
    let reason = direct_reason(witness.kind, witness.trap_causes)?;
    Some(WitnessOutcome {
        reason,
        evidence: witness.span.map(|span| WitnessSpan { module_index, span }),
        name: None,
        hops: hops.to_vec(),
    })
}

/// Whether any function in one module carries a source-constraint boundary.
fn module_has_constraint_boundaries(hir: &HirModule) -> bool {
    hir.function_failure_facts
        .values()
        .any(|facts| !facts.constraint.boundaries.is_empty())
}

/// Build the one generated-identity lookup shared by every diagnostic resolution.
///
/// WHAT: copies each final HIR's `function_ids_by_generated` row once, keyed by identity.
/// WHY: an owned generated body can be reached from the base or from any completed sidecar, so a
///      caller-local map cannot decide ownership. Identities absent here name provider-owned or
///      otherwise unavailable leaves, which stay immutable summary evidence.
fn collect_generated_targets(
    modules: &[ConstraintModuleFacts<'_>],
) -> FxHashMap<GeneratedFunctionIdentity, (usize, usize)> {
    let mut targets = FxHashMap::default();
    for (module_index, module) in modules.iter().enumerate() {
        for (identity, function) in module.hir.function_ids_by_generated.iter() {
            if let Some(index) = module.function_by_id.get(function) {
                targets.insert(identity.clone(), (module_index, *index));
            }
        }
    }
    targets
}

fn collect_module<'hir>(
    module_index: usize,
    site: ConstraintModuleSite,
    hir: &'hir HirModule,
    report: &BorrowCheckReport,
    source_owner: Option<FrozenIdentityHandle>,
) -> Result<ConstraintModuleFacts<'hir>, InfrastructureFailure> {
    let mut function_ids = hir
        .functions
        .iter()
        .map(|function| function.id)
        .collect::<Vec<_>>();
    function_ids.sort_unstable_by_key(|function| function.0);

    let mut functions = Vec::with_capacity(function_ids.len());
    let mut function_by_id = FxHashMap::default();
    for function in function_ids {
        let summary = report
            .analysis
            .public_call_summaries
            .get(&function)
            .map(ConstraintSummaryBits::from_summary)
            .ok_or_else(|| missing_call_summary(function))?;
        let constraint_evidence = hir
            .function_failure_facts
            .get(&function)
            .map(|facts| &facts.constraint);
        let index = functions.len();
        function_by_id.insert(function, index);
        functions.push(ConstraintFunctionFacts {
            module_index,
            function,
            summary,
            analysis: FunctionConstraintAnalysis::default(),
            constraint_evidence,
            calls: collect_function_call_sites(hir, function),
            name_path: hir.side_table.function_name_path(function),
            generated_name: None,
        });
    }
    for (identity, function) in &hir.function_ids_by_generated {
        if let Some(index) = function_by_id.get(function) {
            functions[*index].generated_name = Some(identity.declaration().defining_name());
        }
    }

    let imported_leaves = hir
        .imported_call_summaries
        .iter()
        .map(|(origin, summary)| {
            (
                origin.clone(),
                LeafFacts::from_summary(summary, origin.defining_name()),
            )
        })
        .collect();
    let private_leaves = hir
        .module_private_call_summaries
        .iter()
        .map(|(identity, summary)| {
            (
                identity.clone(),
                LeafFacts::from_summary(summary, identity.defining_name()),
            )
        })
        .collect();
    let callback_leaves = hir
        .callback_call_summaries
        .iter()
        .map(|(contract, summary)| {
            let name = hir.callback_names.get(contract);
            let leaf = LeafFacts {
                callback: true,
                ..LeafFacts::from_summary(summary, name.map_or("<closure effect>", String::as_str))
            };
            (*contract, leaf)
        })
        .collect();
    let generated_leaves = hir
        .generated_call_summaries
        .iter()
        .map(|(identity, summary)| {
            (
                identity.clone(),
                LeafFacts::from_summary(summary, identity.declaration().defining_name()),
            )
        })
        .collect();

    Ok(ConstraintModuleFacts {
        site,
        hir,
        source_owner,
        functions,
        function_by_id,
        public_origins: &hir.function_ids_by_origin,
        private_origins: &hir.function_ids_by_private_origin,
        imported_leaves,
        private_leaves,
        generated_leaves,
        callback_leaves,
    })
}

/// A missing summary is an infrastructure failure, never a default seed.
///
/// WHAT: mirrors phase B's missing-summary handling for the verification snapshot.
/// WHY: `ConstraintSummaryBits::default()` means ordinary, total and failure-free, so defaulting
///      a missing summary would turn absent evidence into a proof of absence.
fn missing_call_summary(function: FunctionId) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::ProjectBuildAssembly,
        format!("constraint verification found no call summary for {function:?}"),
    )
}

fn collect_external_leaves(
    registry: &ExternalPackageRegistry,
) -> FxHashMap<ExternalFunctionId, LeafFacts> {
    registry
        .functions()
        .map(|(id, definition)| {
            let facts = ConstraintCalleeFacts::from_external(definition);
            let name = match (
                registry.resolve_function_package(id),
                registry.resolve_function_symbol_path(id),
            ) {
                (Some(package), Some(path)) => format!("{package}.{}", path.display_text()),
                _ => definition.name.clone(),
            };
            (
                id,
                LeafFacts {
                    bits: facts.bits,
                    name,
                    unknown_numeric: facts.unknown_external,
                    unknown_suspension: definition.suspension == ExternalSuspension::Unknown,
                    external: true,
                    callback: false,
                },
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "tests/constraint_verification_tests.rs"]
mod tests;
