//! AST node emission.
//!
//! WHAT: iterates sorted headers with full context (resolved signatures, receiver catalog,
//! per-file visibility) and lowers each header into typed AST nodes.
//! WHY: emission is the only AST phase that parses ordinary executable bodies (function bodies,
//! template bodies, entry body). Earlier phases consume header shells without body parsing,
//! except const function bodies, which environment construction prepares early so const calls
//! can execute while later declarations resolve.
//! Top-level declaration shell reparsing does NOT happen here — shells were fully parsed
//! by the header stage and resolved by environment construction.
//!
//! Constants and choices are handled in earlier passes; they do not emit nodes here.
//! Struct node emission reads the resolved field table produced by environment construction.

use crate::compiler_frontend::ast::ast_nodes::{AstFunctionIdentity, AstNode, NodeKind};
use crate::compiler_frontend::ast::const_values::const_execution::{
    ConstBodyPreparationError, ConstBodyReferenceScope, const_body_rejection_diagnostic,
    executable_for_const_declaration,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::function_body_to_ast;
use crate::compiler_frontend::ast::generic_functions::construction_facts::GenericConstructionContext;
use crate::compiler_frontend::ast::generic_functions::{
    GenericFunctionBodyValidationInput, GenericFunctionInstance, GenericFunctionInstanceKey,
    GenericFunctionInstantiationRequest, GenericInstantiationDiagnosticContext, GenericRequestSlot,
    recursive_generic_function_instantiation, substitute_function_signature,
    validate_generic_function_body as validate_generic_body_template,
    with_generic_instantiation_context,
};
use crate::compiler_frontend::ast::module_ast::build_context::AstPhaseContext;
use crate::compiler_frontend::ast::module_ast::environment::TopLevelDeclarationTable;
use crate::compiler_frontend::ast::module_ast::environment::{
    AstModuleEnvironment, PreparedConstFunctionBodies,
};
use crate::compiler_frontend::ast::module_ast::scope_context::{
    ContextKind, EnclosingCallableContract, EnclosingCallableOwner, ScopeContext,
};
use crate::compiler_frontend::ast::statements::body_dispatch::ParsedBody;
use crate::compiler_frontend::ast::statements::collections::check_entry_bracket;
use crate::compiler_frontend::ast::statements::functions::{FunctionParameter, FunctionSignature};
use crate::compiler_frontend::ast::templates::create_template_node::PreparedTemplateConstruction;
use crate::compiler_frontend::ast::templates::create_template_node::TemplatePosition;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{SlotKey, Template, TemplateType};
use crate::compiler_frontend::ast::templates::template_folding::{
    TemplateEmission, TemplateFoldResult,
};
use crate::compiler_frontend::ast::templates::tir::{
    RootDestinations, TemplatePreparation, TemplatePreparationMode, TemplatePreparationOutcome,
    TemplateTirPhase, TemplateViewContext, TirView, fold_prepared_template,
    prepare_tir_view_with_source_scope,
};
use crate::compiler_frontend::ast::templates::top_level_templates::{
    ConstFragmentValue, FoldedConstTemplateResult,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{
    AstConstraintBoundary, AstDocFragment, AstFastOperationWitness,
};
use crate::compiler_frontend::builder_root_slots::ConstFragmentDestination;
use crate::compiler_frontend::builtins::error_type::resolve_builtin_error_type_typed;
use crate::compiler_frontend::compiler_errors::{InfrastructureErrors, InfrastructureFailure};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::is_capacity_exhaustion;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    templates, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticDiscoveryStops, DiagnosticDraft, DiagnosticSeverity,
    GenericSubstitutionDiagnostic, InvalidTemplateStructureReason, PreparedFailure,
};
use crate::compiler_frontend::keywords::PRESENCE_GUARD_SPELLING;
use crate::compiler_frontend::module_compilation::AstRecoveryPolicy;
use crate::compiler_frontend::style_directives::{
    ConstraintDirectiveSpans, SourceConstraintSet, SourceDirectiveKind, SourceOperandFoldResources,
    constraint_directive_spans, fold_source_directive_operand, source_constraints_from_annotations,
};
use std::sync::Arc;

use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::generic_parameters::{
    ActiveGenericTypeContext, GenericParameterScope,
};
use crate::compiler_frontend::datatypes::ids::{
    GenericParameterId, GenericParameterListId, TypeId,
};
use crate::compiler_frontend::datatypes::{
    CallableEvaluation, CallableReturnShape, FunctionReturnContract,
};
use crate::compiler_frontend::headers::SyntheticContentPayload;
use crate::compiler_frontend::headers::binding_environment::FileVisibility;
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::SourceTokens;
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;
use crate::projects::settings;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::rc::Rc;

use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
#[cfg(feature = "detailed_timers")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::timed_stage_attributed_opt;

pub(in crate::compiler_frontend::ast) fn enclosing_callable_contract(
    signature: &FunctionSignature,
    owner: EnclosingCallableOwner,
) -> Rc<EnclosingCallableContract> {
    // A Never callable promises no success or error return to its own body. Body validation
    // proves divergence separately; here the expected return slots are genuinely empty.
    let (success_types, authored_success_slot_count, error_type) = match &signature.return_contract
    {
        FunctionReturnContract::Returns(returns) => (
            returns.success().to_vec(),
            returns.success().len(),
            returns.error(),
        ),
        FunctionReturnContract::Never => (Vec::new(), 0, None),
    };
    Rc::new(EnclosingCallableContract {
        owner,
        success_types,
        authored_success_slot_count,
        error_type,
    })
}

pub(in crate::compiler_frontend::ast) struct AstEmission {
    /// Typed AST nodes emitted for this module (functions, structs, generic instances).
    pub(in crate::compiler_frontend::ast) ast: Vec<AstNode>,
    /// Warnings accumulated during emission (unused variables, deprecated uses, etc.).
    pub(in crate::compiler_frontend::ast) warnings: Vec<DiagnosticDraft>,
    /// Folded top-level const template result records keyed by template declaration path.
    pub(in crate::compiler_frontend::ast) const_templates_by_path:
        FxHashMap<PathId, FoldedConstTemplateResult>,
    /// Concrete generic function instances emitted while lowering visible calls.
    pub(in crate::compiler_frontend::ast) generic_instance_count: usize,
    /// Every generic request slot recorded during emission, in ledger order, including
    /// assertion-validation candidates. Static specialisation addresses slots by position;
    /// finalization partitions executable survivors from witnessed validation-only requests.
    /// Imported calls materialise through the declaring module's generated-function transaction.
    pub(in crate::compiler_frontend::ast) deferred_generic_requests: Vec<GenericRequestSlot>,
    /// Fully validated generic template bodies retained only through static specialisation and
    /// terminality. They never enter executable HIR.
    pub(in crate::compiler_frontend::ast) validated_generic_template_bodies: Vec<AstNode>,
    /// Fully parsed required-const bodies retained only through static specialisation and
    /// terminality. They never enter executable HIR or runtime call lowering.
    pub(in crate::compiler_frontend::ast) const_function_bodies: Vec<AstNode>,
    /// Declaration-attached documentation records folded during emission.
    pub(in crate::compiler_frontend::ast) doc_fragments: Vec<AstDocFragment>,
    /// Lexical constraint attachments recorded for function bodies and statements.
    pub(in crate::compiler_frontend::ast) constraint_boundaries: Vec<AstConstraintBoundary>,
    /// Selected fast numeric operations recorded during expression resolution.
    pub(in crate::compiler_frontend::ast) fast_operation_witnesses: Vec<AstFastOperationWitness>,
}

#[cfg(test)]
#[path = "capacity_budget_tests.rs"]
mod capacity_budget_tests;

/// Shared input used by [`AstEmitter::build_base_scope_context`] to create a
/// [`ScopeContext`] that is identical across function, start, and const-template emission.
struct BaseScopeContextInput<'scope> {
    kind: ContextKind,
    scope: PathId,
    top_level_declarations: &'scope Rc<TopLevelDeclarationTable>,
    visibility: Arc<FileVisibility>,
    declaring_file_id: SourceId,
    source_file_scope: PathId,
    scope_frame_capacity: usize,
}

/// AST-local spender for module-level scope-frame capacity estimates.
///
/// WHAT: divides one module estimate across the root parse contexts known from sorted headers.
/// WHY: `ScopeArena` is owned per parse context, so applying the full module estimate to every
/// root would multiply memory use. This budget spends the estimate once and lets undersized roots
/// grow normally.
struct ScopeFrameCapacityBudget {
    remaining_frames: usize,
    remaining_roots: usize,
}

impl ScopeFrameCapacityBudget {
    fn new(module_frame_estimate: usize, root_count: usize) -> Self {
        Self {
            remaining_frames: module_frame_estimate,
            remaining_roots: root_count,
        }
    }

    fn next_root_capacity(&mut self) -> usize {
        if self.remaining_roots == 0 || self.remaining_frames == 0 {
            self.remaining_roots = self.remaining_roots.saturating_sub(1);
            return 0;
        }

        let capacity = self.remaining_frames.div_ceil(self.remaining_roots);
        self.remaining_frames = self.remaining_frames.saturating_sub(capacity);
        self.remaining_roots -= 1;
        capacity
    }

    /// Returns the reservation for one header metadata fold without spending body capacity.
    ///
    /// WHAT: always zero and deliberately leaves `remaining_frames` and `remaining_roots` alone.
    /// WHY: `$doc`/`$todo` folding owns a separate arena at a non-counted root. Spending a slice
    ///      here would starve the annotated executable root that follows. The metadata arena still
    ///      grows normally when an operand contains control flow; a plain String operand needs its
    ///      single root frame only.
    fn next_metadata_fold_capacity(&mut self) -> usize {
        0
    }
}

/// Rebase each parameter's [`PathId`] from a bare name to a fully qualified path
/// under the given function path.
///
/// WHAT: ensures parameter symbols are module-unique before body parsing.
/// WHY: AST symbol IDs are complete [`PathId`] values, not local-scope names.
fn rebase_signature_parameters(
    signature: &mut FunctionSignature,
    function_path: PathId,
    path_fork: &mut PathInternerFork,
) -> Result<(), DiagnosticDraft> {
    for parameter in &mut signature.parameters {
        let Some(parameter_name) = path_fork.component(parameter.id) else {
            continue;
        };

        parameter.id = path_fork
            .try_intern_child(function_path, parameter_name)
            .ok_or_else(token_lexical::logical_path_capacity)?;
    }
    Ok(())
}

/// Count sorted-header roots that create independent root `ScopeArena`s during emission.
///
/// WHAT: function headers count once whether they emit a concrete body or validate a generic
/// template body; start headers and top-level const templates also parse in their own root
/// contexts.
/// WHY: the module-wide capacity estimate must be distributed over root parse contexts that can
/// consume it once. Metadata-only source-directive folding starts an unreserved arena and is
/// deliberately outside this distribution, so it cannot starve the executable root it annotates.
fn count_root_scope_arena_consumers(headers: &[Header]) -> usize {
    headers
        .iter()
        .filter(|header| {
            matches!(
                header.kind,
                HeaderKind::Function { .. }
                    | HeaderKind::StartFunction { .. }
                    | HeaderKind::ConstTemplate { .. }
            )
        })
        .count()
}
/// One ordinary concrete body's failure, split by whether later bodies may still run.
///
/// WHAT: an authored diagnostic abandons only its own body; every other cause keeps the module's
///       fatal lane exactly as it was before optional recovery.
/// WHY: infrastructure failures, compiler bugs and numeric-deferral leaks mean shared construction
///      state can no longer be trusted, so no later body may run after them.
#[derive(Debug)]
enum FunctionBodyFailure {
    /// An authored user error. The body is abandoned and its draft may join module recovery.
    Diagnosed(DiagnosticDraft),
    DiagnosedBatch(DiagnosticBag),
    /// A fatal lane failure that always wins over collected user diagnostics.
    Fatal(PreparedFailure),
}

/// Additional-body accounting for one module emission pass.
///
/// WHAT: retains one primary draft per failed ordinary body and bounds further admissions with the
///       module error allowance and the compiler-owned token work guard.
/// WHY: each header already owns its bounded body tokens, so recovery needs only scalar counters
///      and one draft bag. Bodies before the first diagnosis keep the ordinary fail-fast path.
struct BodyDiagnosticRecovery {
    errors: DiagnosticBag,
    /// Whether at least one body has been abandoned; later bodies are optional discovery.
    active: bool,
    /// Primary error drafts retained so far, which is the module allowance's unit.
    retained_errors: u32,
    remaining_work_tokens: u32,
    module_error_allowance: Option<std::num::NonZeroU32>,
    stops: DiagnosticDiscoveryStops,
}

impl BodyDiagnosticRecovery {
    fn new(policy: AstRecoveryPolicy) -> Self {
        Self {
            errors: DiagnosticBag::new(),
            active: false,
            retained_errors: 0,
            remaining_work_tokens: policy.body_work_allowance,
            module_error_allowance: policy.module_error_allowance,
            stops: DiagnosticDiscoveryStops::NONE,
        }
    }

    fn is_active(&self) -> bool {
        self.active
    }

    /// Retains one failed body's primary draft and reports whether recovery must end.
    ///
    /// WHAT: counts only primary errors, then recognises a shared-store capacity draft.
    /// WHY: warnings and labels consume no allowance, while a capacity refusal means this body's
    ///      store cannot safely serve later bodies.
    fn record_failed_body(&mut self, diagnostic: DiagnosticDraft) -> bool {
        self.active = true;
        if diagnostic.severity() == DiagnosticSeverity::Error {
            self.retained_errors = self.retained_errors.saturating_add(1);
        }
        let ends_recovery = is_capacity_exhaustion(&diagnostic);
        self.errors.push(diagnostic);
        ends_recovery
    }

    fn error_allowance_exhausted(&self) -> bool {
        self.module_error_allowance
            .is_some_and(|limit| self.retained_errors >= limit.get())
    }

    /// Charges one additional body's retained token length before admitting it.
    ///
    /// WHAT: checks the module allowance first, then the token guard; an exact fit is admitted.
    /// WHY: both limits describe work not yet admitted, so the flag is set only when this body is
    ///      actually skipped.
    fn charge_additional_body(&mut self, body_tokens: u32) -> Option<DiagnosticDiscoveryStops> {
        if self.error_allowance_exhausted() {
            return Some(DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE);
        }
        if body_tokens > self.remaining_work_tokens {
            return Some(DiagnosticDiscoveryStops::AST_RECOVERY_WORK_GUARD);
        }
        self.remaining_work_tokens -= body_tokens;
        None
    }
}

pub(in crate::compiler_frontend::ast) struct AstEmitter<'context, 'services, 'environment> {
    ast: Vec<AstNode>,
    warnings: DiagnosticBag,
    context: &'context mut AstPhaseContext<'services>,
    path_fork: &'context mut PathInternerFork,
    environment: &'environment mut AstModuleEnvironment,
    source_token_owners: crate::compiler_frontend::headers::SourceTokenOwners,
    const_templates_by_path: FxHashMap<PathId, FoldedConstTemplateResult>,
    /// Resolved on the first const template of a module whose builder registers destinations.
    root_destinations: Option<RootDestinations>,
    compatibility_cache: TypeCompatibilityCache,
    generic_function_instantiation_requests: Rc<RefCell<Vec<GenericRequestSlot>>>,
    known_infallible_functions: Rc<RefCell<FxHashSet<PathId>>>,
    generic_function_instances_by_key:
        FxHashMap<GenericFunctionInstanceKey, GenericFunctionInstance>,
    validated_generic_template_bodies: Vec<AstNode>,
    const_function_bodies: PreparedConstFunctionBodies,
    generic_call_site_identity_handle: Option<FrozenIdentityHandle>,
    doc_fragments: Rc<RefCell<Vec<AstDocFragment>>>,
    source_constraint_boundaries: Rc<RefCell<Vec<AstConstraintBoundary>>>,
    fast_operation_witnesses: Rc<RefCell<Vec<AstFastOperationWitness>>>,
    publish_source_docs: bool,
}
impl<'context, 'services, 'environment> AstEmitter<'context, 'services, 'environment> {
    pub(in crate::compiler_frontend::ast) fn new(
        context: &'context mut AstPhaseContext<'services>,
        environment: &'environment mut AstModuleEnvironment,
        header_count: usize,
        path_fork: &'context mut PathInternerFork,
        source_token_owners: crate::compiler_frontend::headers::SourceTokenOwners,
    ) -> Self {
        let lookups = std::rc::Rc::get_mut(&mut environment.lookups)
            .expect("AST environment lookups are uniquely owned before emission");
        let warnings = DiagnosticBag::from_diagnostics(std::mem::take(&mut lookups.warnings));
        let prepared_const_function_bodies =
            std::mem::take(&mut lookups.prepared_const_function_bodies);
        Self {
            context,
            path_fork,
            source_token_owners,
            environment,
            ast: Vec::with_capacity(header_count * settings::TOKEN_TO_NODE_RATIO),
            warnings,
            const_templates_by_path: FxHashMap::default(),
            root_destinations: None,
            compatibility_cache: TypeCompatibilityCache::new(),
            generic_function_instantiation_requests: Rc::new(RefCell::new(Vec::new())),
            known_infallible_functions: Rc::new(RefCell::new(FxHashSet::default())),
            generic_function_instances_by_key: FxHashMap::default(),
            validated_generic_template_bodies: Vec::new(),
            const_function_bodies: prepared_const_function_bodies,
            generic_call_site_identity_handle: None,
            doc_fragments: Rc::new(RefCell::new(Vec::new())),
            source_constraint_boundaries: Rc::new(RefCell::new(Vec::new())),
            fast_operation_witnesses: Rc::new(RefCell::new(Vec::new())),
            publish_source_docs: true,
        }
    }

    pub(in crate::compiler_frontend::ast) fn with_generic_call_site_identity_handle(
        mut self,
        handle: FrozenIdentityHandle,
    ) -> Self {
        self.generic_call_site_identity_handle = Some(handle);
        self
    }

    pub(in crate::compiler_frontend::ast) fn with_source_doc_publication(
        mut self,
        publish: bool,
    ) -> Self {
        self.publish_source_docs = publish;
        self
    }

    fn generic_call_site_identity_handle(&self) -> Option<FrozenIdentityHandle> {
        self.generic_call_site_identity_handle.clone().or_else(|| {
            self.context
                .file_value_resolution
                .as_ref()
                .map(|services| services.frozen_identity_handle.clone())
        })
    }

    pub(in crate::compiler_frontend::ast) fn emit_generated_request(
        mut self,
        request: GenericFunctionInstantiationRequest,
        string_table: &mut StringTable,
    ) -> Result<AstEmission, PreparedFailure> {
        self.emit_generic_function_instance(request, &[], string_table)?;
        let deferred_generic_requests = self.take_generic_request_ledger();

        Ok(AstEmission {
            ast: self.ast,
            warnings: self.warnings.into_diagnostics(),
            const_templates_by_path: self.const_templates_by_path,
            generic_instance_count: self.generic_function_instances_by_key.len(),
            deferred_generic_requests,
            validated_generic_template_bodies: self.validated_generic_template_bodies,
            const_function_bodies: self.const_function_bodies.nodes,
            doc_fragments: std::mem::take(&mut self.doc_fragments.borrow_mut()),
            constraint_boundaries: std::mem::take(
                &mut self.source_constraint_boundaries.borrow_mut(),
            ),
            fast_operation_witnesses: std::mem::take(
                &mut self.fast_operation_witnesses.borrow_mut(),
            ),
        })
    }

    /// Emits AST nodes for each header kind (functions, structs, templates).
    /// Build a base `ScopeContext` with all shared state that is identical across function,
    /// start, and const-template emission.
    ///
    /// WHAT: centralizes the repeated 11-method `ScopeContext` builder chain so each emission
    /// arm only adds emission-specific configuration (parameters for functions, etc.).
    /// WHY: avoids duplicating the same visibility/alias/field/setup sequence in three match arms.
    fn build_base_scope_context(&self, input: BaseScopeContextInput<'_>) -> ScopeContext {
        let mut context = ScopeContext::new(
            input.kind,
            input.scope,
            Rc::clone(input.top_level_declarations),
            Arc::clone(&self.context.external_package_registry),
            input.scope_frame_capacity,
            self.context.template_ir_store.clone(),
        )
        .with_style_directives(self.context.style_directives)
        .with_source_doc_sink(Rc::clone(&self.doc_fragments))
        .with_source_doc_publication(self.publish_source_docs)
        .with_source_constraint_boundary_sink(Rc::clone(&self.source_constraint_boundaries))
        .with_fast_operation_witness_sink(Rc::clone(&self.fast_operation_witnesses))
        .with_template_const_loop_iteration_limit(self.context.template_const_loop_iteration_limit)
        .with_file_visibility(Arc::clone(&input.visibility))
        .with_resolved_type_aliases(Rc::clone(
            &self.environment.lookups.resolved_type_aliases_by_path,
        ))
        .with_generic_declarations(Rc::clone(
            &self.environment.lookups.generic_declarations_by_path,
        ))
        .with_resolved_struct_fields_by_path(Rc::clone(
            &self.environment.lookups.resolved_struct_fields_by_path,
        ))
        .with_generic_function_instantiation_sink(Rc::clone(
            &self.generic_function_instantiation_requests,
        ))
        .with_known_infallible_functions(Rc::clone(&self.known_infallible_functions))
        .with_receiver_methods(Rc::clone(&self.environment.lookups.receiver_methods))
        .with_const_function_executables(Rc::clone(
            &self.environment.lookups.const_function_executables,
        ))
        .with_has_const_functions(self.environment.lookups.has_const_functions)
        .with_lookups(Rc::clone(&self.environment.lookups))
        .with_source_file_scope(input.source_file_scope)
        .with_declaring_file_id(input.declaring_file_id);
        if let Some(services) = &self.context.file_value_resolution {
            context = context.with_file_value_resolution(Rc::clone(services));
        }
        // Body expression evaluation reports source-`$config` provenance for numeric failures,
        // so the resolved map and the bootstrap services travel with the scope the same way
        // they travel with constant-header scopes. Only the two provenance owners are attached;
        // contract names stay a constant-header concern and cost nothing here.
        if !self.context.build_config_values.is_empty() {
            context = context
                .with_source_build_config_values(Arc::clone(&self.context.build_config_values));
        }
        if let Some(services) = &self.context.config_resolution {
            context = context.with_config_resolution(Rc::clone(services));
        }
        context
    }

    /// Applies one callable body's lexical constraints and records its verification boundary.
    ///
    /// WHAT: installs the body identity on the fresh scope, sets the declared constraint set, and
    ///       adds a whole-function boundary fact when at least one constraint is active.
    /// WHY: every function, generic template and generic instance body starts from an independent
    ///      context, so this is the one place a declaration's own constraints enter a body and the
    ///      only place a callee could inherit a caller's set if it were done by mutation.
    fn apply_callable_source_constraints(
        &self,
        context: ScopeContext,
        function: AstFunctionIdentity,
        constraints: SourceConstraintSet,
        directive_spans: ConstraintDirectiveSpans,
    ) -> ScopeContext {
        let context = context.with_constraint_function(function);
        if constraints.is_empty() {
            return context;
        }
        context.set_source_constraints(constraints);
        self.source_constraint_boundaries
            .borrow_mut()
            .push(AstConstraintBoundary {
                function,
                scope: context.scope,
                statement: None,
                constraints,
                directive_spans,
            });
        context
    }

    /// Folds declaration-attached `$doc`/`$todo` operands for one header.
    ///
    /// WHAT: parses each retained operand through the ordinary expression/template pipeline and
    ///       records `$doc` text against the header's declaration path.
    /// WHY: both directives must share constant semantics with every other expression, and only
    ///      documentation with a real target belongs in module metadata. `$todo` is validated and
    ///      dropped until a consumer exists.
    fn fold_header_source_directives(
        &mut self,
        header: &Header,
        source_file_scope: PathId,
        visibility: Arc<FileVisibility>,
        scope_frame_capacity: usize,
        string_table: &mut StringTable,
    ) -> Result<(), PreparedFailure> {
        let source = self
            .canonical_owner_for_header(header)
            .map_err(|error| self.error_messages(error, string_table))?;
        let context = self.build_base_scope_context(BaseScopeContextInput {
            kind: ContextKind::Constant,
            scope: source_file_scope,
            top_level_declarations: &self.environment.lookups.declaration_table,
            visibility,
            declaring_file_id: header.tokens.source(),
            source_file_scope,
            scope_frame_capacity,
        });

        {
            let mut type_interner = AstTypeInterner::new(
                &mut self.environment.type_environment,
                &mut self.compatibility_cache,
            );
            let mut fold_error = None;
            for directive in header.source_directives.iter().filter(|directive| {
                matches!(
                    directive.kind,
                    SourceDirectiveKind::Doc | SourceDirectiveKind::Todo
                )
            }) {
                let folded = fold_source_directive_operand(
                    directive,
                    &source,
                    None,
                    &context,
                    SourceOperandFoldResources {
                        type_interner: &mut type_interner,
                        expression_builder: &mut self.context.expression_builder,
                        const_values: &mut self.context.const_values,
                        string_table,
                        path_fork: &mut *self.path_fork,
                    },
                );
                let (value, span) = match folded {
                    Ok(value) => value,
                    Err(error) => {
                        fold_error = Some(error);
                        break;
                    }
                };
                if directive.kind == SourceDirectiveKind::Doc {
                    self.doc_fragments.borrow_mut().push(AstDocFragment {
                        target: header.declaration_path,
                        value,
                        span: Some(span),
                    });
                }
            }
            if let Some(error) = fold_error {
                return Err(self.expression_error_messages(error, string_table));
            }
        }
        for warning in context.take_emitted_warnings() {
            self.warnings.push(warning);
        }
        Ok(())
    }

    fn source_path_for_header(&self, header: &Header) -> Result<PathId, InfrastructureFailure> {
        let ownerless_synthetic_constant = matches!(
            header.synthetic_content_payload,
            Some(SyntheticContentPayload::RenderedHtml(_))
        ) && header.tokens.is_empty()
            && header.token_sequence.is_none()
            && header.name_span.is_none()
            && matches!(header.kind, HeaderKind::Constant { .. });
        if !self
            .source_token_owners
            .contains_key(&header.tokens.source())
            && !ownerless_synthetic_constant
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "header source path has no canonical prepared source token owner",
            ));
        }
        self.environment
            .lookups
            .module_symbols
            .source_path_for_header(header)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "header source path was not retained by the prepared source identity",
                )
            })
    }

    fn canonical_owner_for_header(
        &self,
        header: &Header,
    ) -> Result<Arc<SourceTokens>, InfrastructureFailure> {
        let owner = self
            .source_token_owners
            .get(&header.tokens.source())
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "header body range has no canonical prepared source stream",
                )
            })?;
        Ok(Arc::clone(owner.tokens()))
    }

    /// The body token length the recovery work guard charges for one admitted body.
    ///
    /// WHAT: contiguous bodies use their retained body range; a segmented body charges the total
    ///       retained sequence length, which is the syntax its cursor parses.
    /// WHY: the guard must bound admitted syntax from facts the header stage already retained,
    ///      without rescanning tokens or materialising ranges.
    fn retained_body_token_count(&self, header: &Header) -> Result<u32, InfrastructureFailure> {
        let Some(sequence) = header.token_sequence else {
            return Ok(header.tokens.len());
        };
        let source = self.canonical_owner_for_header(header)?;
        let view = source.token_sequence(sequence).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "retained body token sequence is invalid for the recovery work guard: {error:?}"
                ),
            )
        })?;
        u32::try_from(view.len()).map_err(|_| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "retained body token sequence length does not fit the recovery work guard",
            )
        })
    }

    /// Emits every header that ordinary compilation reaches.
    ///
    /// WHAT: after the first ordinary body diagnosis, optional discovery admits only eligible
    ///       concrete function bodies within the supplied recovery policy.
    /// WHY: a failed body must not hide independent errors in later bodies, while shared-store
    ///      capacity faults, non-eligible semantic producers and fatal lanes end discovery before
    ///      they can read or publish broken state.
    pub(in crate::compiler_frontend::ast) fn emit(
        mut self,
        sorted_headers: Vec<Header>,
        string_table: &mut StringTable,
    ) -> Result<AstEmission, PreparedFailure> {
        // The environment owns the single resolved declaration table. Body contexts clone only
        // the Rc pointer so declaration metadata is not rebuilt during emission.
        let top_level_declarations = Rc::clone(&self.environment.lookups.declaration_table);

        #[cfg(feature = "detailed_timers")]
        let mut function_headers_emitted = 0usize;
        #[cfg(feature = "detailed_timers")]
        let mut start_headers_emitted = 0usize;
        #[cfg(feature = "detailed_timers")]
        let mut const_templates_emitted = 0usize;

        let root_scope_consumer_count = count_root_scope_arena_consumers(&sorted_headers);
        let mut scope_frame_capacity_budget = ScopeFrameCapacityBudget::new(
            self.context.capacity_estimate.scope_frames,
            root_scope_consumer_count,
        );
        let mut recovery = BodyDiagnosticRecovery::new(self.context.recovery_policy);

        for header in sorted_headers {
            if recovery.is_active() {
                match &header.kind {
                    HeaderKind::Function {
                        generic_parameters, ..
                    } if generic_parameters.is_empty() => {
                        let body_tokens = self
                            .retained_body_token_count(&header)
                            .map_err(|error| self.error_messages(error, string_table))?;
                        if let Some(stop) = recovery.charge_additional_body(body_tokens) {
                            recovery.stops.insert(stop);
                            return Err(self.capture_recovered_failure(recovery, string_table));
                        }
                    }

                    // These producers run shared semantic work of their own. Optional discovery
                    // ends before them so their fail-fast boundaries are unchanged.
                    HeaderKind::Function { .. }
                    | HeaderKind::StartFunction { .. }
                    | HeaderKind::ConstTemplate { .. } => {
                        return Err(self.capture_recovered_failure(recovery, string_table));
                    }

                    // Headers with no remaining AST body work are passed over without resolving
                    // their source scope or visibility.
                    HeaderKind::Custom { .. }
                    | HeaderKind::Constant { .. }
                    | HeaderKind::TypeAlias { .. }
                    | HeaderKind::Trait { .. }
                    | HeaderKind::TraitConformance { .. }
                    | HeaderKind::TraitIncompatibility { .. } => continue,
                }
            }

            let source_file_scope = self
                .source_path_for_header(&header)
                .map_err(|error| self.error_messages(error, string_table))?;
            let visibility = Arc::clone(
                self.environment
                    .lookups
                    .binding_environment
                    .visibility_for(&source_file_scope)
                    .map_err(|error| self.error_messages(error, string_table))?,
            );

            if header.source_directives.iter().any(|directive| {
                matches!(
                    directive.kind,
                    SourceDirectiveKind::Doc | SourceDirectiveKind::Todo
                )
            }) {
                self.fold_header_source_directives(
                    &header,
                    source_file_scope,
                    Arc::clone(&visibility),
                    scope_frame_capacity_budget.next_metadata_fold_capacity(),
                    string_table,
                )?;
            }

            match &header.kind {
                HeaderKind::Function {
                    generic_parameters, ..
                } => {
                    if !generic_parameters.is_empty() {
                        self.validate_generic_function_body(
                            header,
                            visibility,
                            source_file_scope,
                            scope_frame_capacity_budget.next_root_capacity(),
                            string_table,
                        )?;
                        continue;
                    }

                    match self.emit_function(
                        header,
                        visibility,
                        source_file_scope,
                        scope_frame_capacity_budget.next_root_capacity(),
                        string_table,
                    ) {
                        Ok(()) => {
                            #[cfg(feature = "detailed_timers")]
                            {
                                function_headers_emitted += 1;
                            }
                        }
                        Err(FunctionBodyFailure::Diagnosed(diagnostic)) => {
                            if recovery.record_failed_body(diagnostic) {
                                return Err(self.capture_recovered_failure(recovery, string_table));
                            }
                        }
                        Err(FunctionBodyFailure::DiagnosedBatch(diagnostics)) => {
                            for diagnostic in diagnostics.into_diagnostics() {
                                if recovery.error_allowance_exhausted() {
                                    recovery
                                        .stops
                                        .insert(DiagnosticDiscoveryStops::MODULE_ERROR_ALLOWANCE);
                                    return Err(
                                        self.capture_recovered_failure(recovery, string_table)
                                    );
                                }
                                if recovery.record_failed_body(diagnostic) {
                                    return Err(
                                        self.capture_recovered_failure(recovery, string_table)
                                    );
                                }
                            }
                        }
                        // Infrastructure, compiler bugs and numeric-deferral leaks dominate any
                        // user diagnostics already collected.
                        Err(FunctionBodyFailure::Fatal(failure)) => return Err(failure),
                    }
                }

                HeaderKind::StartFunction { .. } => {
                    self.emit_start(
                        header,
                        visibility,
                        source_file_scope,
                        scope_frame_capacity_budget.next_root_capacity(),
                        string_table,
                    )?;
                    #[cfg(feature = "detailed_timers")]
                    {
                        start_headers_emitted += 1;
                    }
                }

                HeaderKind::Custom {
                    generic_parameters,
                    members,
                } => {
                    if !generic_parameters.is_empty() || !members.variants.is_empty() {
                        continue;
                    }

                    self.emit_struct(header)?;
                }

                // Constants are fully handled during environment construction.
                HeaderKind::Constant { .. } => {}
                HeaderKind::ConstTemplate { .. } => {
                    let template_path = header.declaration_path;
                    let template_source = self
                        .canonical_owner_for_header(&header)
                        .map_err(|error| self.error_messages(error, string_table))?;
                    let mut context = self.build_base_scope_context(BaseScopeContextInput {
                        kind: ContextKind::Constant,
                        scope: template_path,
                        top_level_declarations: &top_level_declarations,
                        visibility,
                        declaring_file_id: header.tokens.source(),
                        source_file_scope,
                        scope_frame_capacity: scope_frame_capacity_budget.next_root_capacity(),
                    });

                    if context.has_const_functions() {
                        context.retain_declaration_calls();
                    }
                    let template = timed_stage_attributed_opt!(
                        self.context.timing_metric_family.const_template_parse(),
                        self.context.timing_context,
                        self.parse_const_template(
                            &header,
                            &template_source,
                            &context,
                            string_table
                        )?
                    );
                    for warning in context.take_emitted_warnings() {
                        self.warnings.push(warning);
                    }

                    let folded_result = timed_stage_attributed_opt!(
                        self.context.timing_metric_family.const_template_fold(),
                        self.context.timing_context,
                        self.fold_const_template(template, &context, string_table)?
                    );
                    #[cfg(feature = "detailed_timers")]
                    {
                        const_templates_emitted += 1;
                    }

                    self.const_templates_by_path
                        .insert(template_path, folded_result);
                }

                // --------------------------
                //  Type aliases (no runtime emission)
                // --------------------------
                HeaderKind::TypeAlias { .. } => {
                    // Type aliases are compile-time-only metadata; they do not emit runtime nodes.
                }

                HeaderKind::Trait { .. }
                | HeaderKind::TraitConformance { .. }
                | HeaderKind::TraitIncompatibility { .. } => {
                    // Trait metadata is compile-time-only. AST environment construction has
                    // already resolved trait identities, evidence, and incompatibility relations
                    // before body emission.
                }
            }
        }

        // A recovered module returns before draining the generic request ledger and before
        // finalization, so a failed body's provisional requests stay an inert ledger suffix.
        if recovery.is_active() {
            return Err(self.capture_recovered_failure(recovery, string_table));
        }

        let deferred_generic_requests = self.take_generic_request_ledger();

        #[cfg(feature = "detailed_timers")]
        {
            add_frontend_counter(
                FrontendCounter::AstFunctionBodyRootCount,
                function_headers_emitted,
            );
            add_frontend_counter(
                FrontendCounter::AstStartBodyRootCount,
                start_headers_emitted,
            );
            add_frontend_counter(
                FrontendCounter::AstConstTemplateFoldedCount,
                const_templates_emitted,
            );
            add_frontend_counter(
                FrontendCounter::AstRootScopeArenaCount,
                root_scope_consumer_count,
            );
        }

        Ok(AstEmission {
            ast: self.ast,
            warnings: self.warnings.into_diagnostics(),
            const_templates_by_path: self.const_templates_by_path,
            generic_instance_count: self.generic_function_instances_by_key.len(),
            deferred_generic_requests,
            validated_generic_template_bodies: self.validated_generic_template_bodies,
            const_function_bodies: self.const_function_bodies.nodes,
            doc_fragments: std::mem::take(&mut self.doc_fragments.borrow_mut()),
            constraint_boundaries: std::mem::take(
                &mut self.source_constraint_boundaries.borrow_mut(),
            ),
            fast_operation_witnesses: std::mem::take(
                &mut self.fast_operation_witnesses.borrow_mut(),
            ),
        })
    }

    // --------------------------
    //  Emit function bodies
    // --------------------------

    /// Drains the module-wide generic request ledger exactly once, at emission finish.
    ///
    /// WHAT: returns every slot in recording order and registers only executable concrete keys
    ///       as known instances. Assertion-validation candidates stay owned by their ledger slots.
    /// WHY: static-if ranges and tickets address stable positions, so the ledger is never drained
    ///      mid-emission. Every provisional origin survives until specialization removes inactive
    ///      ranges and finalization selects retained assertion witnesses. Deduplicating earlier
    ///      would lose an active duplicate whose first call was inactive or validation-only.
    fn take_generic_request_ledger(&mut self) -> Vec<GenericRequestSlot> {
        let slots = std::mem::take(&mut *self.generic_function_instantiation_requests.borrow_mut());

        for slot in &slots {
            if let GenericRequestSlot::Concrete(request) = slot
                && !self
                    .generic_function_instances_by_key
                    .contains_key(&request.key)
            {
                self.generic_function_instances_by_key.insert(
                    request.key.clone(),
                    GenericFunctionInstance {
                        instance_path: request.instance_path,
                        key: request.key.clone(),
                    },
                );
            }
        }

        slots
    }

    /// Rebuilds the body-local generic type context from canonical type metadata.
    ///
    /// WHAT: exposes generic parameter names while parsing a generic function
    /// body and optionally supplies concrete substitutions for an emitted
    /// instance.
    /// WHY: signature resolution owns canonical parameter allocation; body
    /// parsing must consume that canonical identity instead of reconstructing
    /// parser-local parameter IDs.
    fn build_active_generic_type_context(
        &self,
        parameter_list_id: GenericParameterListId,
        substitutions: Option<FxHashMap<GenericParameterId, TypeId>>,
        source_parameter_by_rebased_path: FxHashMap<PathId, GenericParameterId>,
    ) -> Result<ActiveGenericTypeContext, InfrastructureFailure> {
        let Some(parameter_list) = self
            .environment
            .type_environment
            .generic_parameters(parameter_list_id)
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Generic function body requested an unknown generic parameter list.",
            ));
        };

        Ok(ActiveGenericTypeContext {
            parameter_scope: GenericParameterScope::from_canonical_parameter_list(parameter_list),
            substitutions,
            source_parameter_by_rebased_path,
        })
    }

    fn source_parameter_origins_for_signature(
        &self,
        source_signature: &FunctionSignature,
        emitted_signature: &FunctionSignature,
    ) -> FxHashMap<PathId, GenericParameterId> {
        let mut origins = FxHashMap::default();

        for (source_parameter, emitted_parameter) in source_signature
            .parameters
            .iter()
            .zip(emitted_signature.parameters.iter())
        {
            let Some(TypeDefinition::GenericParameter(parameter)) = self
                .environment
                .type_environment
                .get(source_parameter.type_id)
            else {
                continue;
            };

            origins.insert(emitted_parameter.id, parameter.id);
        }

        origins
    }

    fn generic_substitution_diagnostics(
        &self,
        parameter_list_id: GenericParameterListId,
        type_arguments: &[TypeId],
    ) -> Vec<GenericSubstitutionDiagnostic> {
        let Some(parameter_list) = self
            .environment
            .type_environment
            .generic_parameters(parameter_list_id)
        else {
            return Vec::new();
        };

        parameter_list
            .parameters
            .iter()
            .zip(type_arguments.iter())
            .map(
                |(parameter, concrete_type_id)| GenericSubstitutionDiagnostic {
                    parameter_name: parameter.name,
                    concrete_type_id: *concrete_type_id,
                },
            )
            .collect()
    }

    fn emit_generic_function_instance(
        &mut self,
        request: GenericFunctionInstantiationRequest,
        active_stack: &[GenericFunctionInstanceKey],
        string_table: &mut StringTable,
    ) -> Result<(), PreparedFailure> {
        // --------------------------
        //  Deduplication and recursion guard
        // --------------------------
        if let Some(existing_instance) = self.generic_function_instances_by_key.get(&request.key) {
            debug_assert_eq!(existing_instance.key, request.key);
            debug_assert_eq!(existing_instance.instance_path, request.instance_path);
            return Ok(());
        }

        if active_stack
            .iter()
            .any(|active_key| active_key == &request.key)
        {
            let mut diagnostic = recursive_generic_function_instantiation(
                self.path_fork.component(request.key.function_path),
                request.call_span,
            );
            if request.call_span.is_some()
                && let Some(handle) = self.generic_call_site_identity_handle()
            {
                diagnostic = diagnostic.with_primary_frozen_identity_handle(handle);
            }
            return Err(self.diagnostic_messages(diagnostic, string_table));
        }

        // --------------------------
        //  Resolve template and substitute signature
        // --------------------------
        let Some(template) = self
            .environment
            .lookups
            .generic_function_templates_by_path
            .get(&request.key.function_path)
            .cloned()
        else {
            return Err(self.error_messages(
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Generic function instance requested for an unknown template.",
                ),
                string_table,
            ));
        };

        let Some(body) = template.body_tokens.clone() else {
            let instance = GenericFunctionInstance {
                instance_path: request.instance_path,
                key: request.key.clone(),
            };
            self.generic_function_instances_by_key
                .insert(request.key.clone(), instance);
            self.generic_function_instantiation_requests
                .borrow_mut()
                .push(GenericRequestSlot::Concrete(request));
            return Ok(());
        };
        let parse_owner = body.parse_owner();
        let (mut body_cursor, body_source_id) = parse_owner
            .cursor()
            .map_err(|error| self.error_messages(error, string_table))?;
        let frozen_identity_handle = body.frozen_identity_handle().cloned();

        let Some(mapping) = self.environment.type_environment.build_parameter_mapping(
            template.generic_parameter_list_id,
            request.key.type_arguments.as_ref(),
        ) else {
            return Err(self.error_messages(
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Generic function instance request did not match its template parameter list.",
                ),
                string_table,
            ));
        };
        let substitution_diagnostics = self.generic_substitution_diagnostics(
            template.generic_parameter_list_id,
            request.key.type_arguments.as_ref(),
        );

        let mut signature = substitute_function_signature(
            &template.signature,
            &mapping,
            &mut self.environment.type_environment,
        );
        rebase_signature_parameters(&mut signature, request.instance_path, &mut *self.path_fork)
            .map_err(|diagnostic| {
                // Parameter rebasing only produces a pathless capacity draft with no identity facts.
                PreparedFailure::capture_diagnosed(
                    DiagnosticBag::from(diagnostic),
                    StringTable::new(),
                    None,
                    None,
                )
            })?;
        let generic_type_context = self.build_active_generic_type_context(
            template.generic_parameter_list_id,
            Some(mapping),
            self.source_parameter_origins_for_signature(&template.signature, &signature),
        )?;

        // --------------------------
        //  Build body parsing context
        // --------------------------
        let visibility = Arc::clone(
            self.environment
                .lookups
                .binding_environment
                .visibility_for(&template.source_file)
                .map_err(|error| self.error_messages(error, string_table))?,
        );

        let mut active_instance_stack = active_stack.to_vec();
        active_instance_stack.push(request.key.clone());

        let mut context = self
            .apply_callable_source_constraints(
                self.build_base_scope_context(BaseScopeContextInput {
                    kind: ContextKind::Function,
                    scope: request.instance_path,
                    top_level_declarations: &Rc::clone(&self.environment.lookups.declaration_table),
                    visibility,
                    // Materialised bodies carry their retained donor owner; the scope threads it so
                    // Stage 0 lookups validate against the frozen facts owner and never alias the
                    // requester call-site source.
                    declaring_file_id: body_source_id,
                    source_file_scope: template.source_file,
                    scope_frame_capacity: 0,
                }),
                AstFunctionIdentity::Authored(request.instance_path),
                template.source_constraints,
                template.constraint_directive_spans,
            )
            .with_active_generic_type_context(generic_type_context)
            .with_generic_function_instantiation_stack(active_instance_stack.clone());
        if let Some(facts) = body.construction_facts() {
            context.generic_construction = Some(GenericConstructionContext::Replay {
                facts: Arc::clone(facts),
                arguments: Rc::from(request.key.type_arguments.as_ref()),
            });
        }
        if let Some(facts) = body.resolution_facts() {
            let Some(services) = self.context.file_value_resolution.as_ref() else {
                return Err(self.error_messages(
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Materialised generic body has Stage 0 facts but no file-value services",
                    ),
                    string_table,
                ));
            };
            context = context.with_file_value_resolution(
                services.with_stage0_resolution_facts(Arc::clone(facts)),
            );
        }
        if let Some(frozen_identity_handle) = frozen_identity_handle.as_ref() {
            context = context.with_frozen_identity_handle(frozen_identity_handle.clone());
        }
        context.enclosing_callable = Some(enclosing_callable_contract(
            &signature,
            EnclosingCallableOwner::Function,
        ));
        context
            .set_local_declarations(
                signature
                    .parameters
                    .iter()
                    .map(FunctionParameter::to_local_declaration)
                    .collect(),
                &*self.path_fork,
                string_table,
            )
            .map_err(|diagnostic| self.diagnostic_messages(diagnostic, string_table))?;
        // --------------------------
        //  Parse body and materialize nested instances
        // --------------------------
        let mut type_interner = AstTypeInterner::new(
            &mut self.environment.type_environment,
            &mut self.compatibility_cache,
        );
        let mut body_warnings = DiagnosticBag::new();
        let body_result = function_body_to_ast(
            &mut body_cursor,
            context,
            None,
            &mut type_interner,
            &mut self.context.expression_builder,
            &mut self.context.const_values,
            &mut body_warnings,
            string_table,
            &mut *self.path_fork,
        );
        if matches!(&body_result, Ok(ParsedBody::Complete(_)))
            && let Some(frozen_identity_handle) = frozen_identity_handle.as_ref()
        {
            for warning in body_warnings.iter_mut() {
                warning.attach_frozen_identity_handle_if_missing(frozen_identity_handle.clone());
            }
        }
        self.warnings.append(body_warnings);
        let body = match body_result {
            Ok(ParsedBody::Complete(body)) => body,
            Ok(ParsedBody::Draft(_)) => {
                return Err(self.error_messages(
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "a materialised generic function body returned an unresolved numeric draft",
                    ),
                    string_table,
                ));
            }
            Err(ExpressionParseError::Diagnostic(diagnostic))
            | Err(ExpressionParseError::NonConstantReferenceInConstant(diagnostic)) => {
                let diagnostic = with_generic_instantiation_context(
                    diagnostic,
                    GenericInstantiationDiagnosticContext {
                        call_span: request.call_span,
                        declaration_span: template.declaration_span,
                        frozen_identity_handle: frozen_identity_handle.clone(),
                        call_site_frozen_identity_handle: if request.call_span.is_some() {
                            self.generic_call_site_identity_handle()
                        } else {
                            None
                        },
                        substitutions: substitution_diagnostics,
                    },
                );
                return Err(self.diagnostic_messages(diagnostic, string_table));
            }
            Err(ExpressionParseError::Diagnostics(mut diagnostics)) => {
                if let Some(handle) = frozen_identity_handle {
                    for diagnostic in diagnostics.iter_mut() {
                        diagnostic.attach_frozen_identity_handle_if_missing(handle.clone());
                    }
                }
                return Err(self.diagnostic_bag_messages(diagnostics, string_table));
            }
            Err(error) => return Err(self.expression_error_messages(error, string_table)),
        };

        // Nested calls remain stable requests. The generated-function transaction materialises
        // their bodies, records dependency edges and detects indirect request cycles.

        // --------------------------
        //  Register instance and emit AST node
        // --------------------------
        self.generic_function_instances_by_key.insert(
            request.key.clone(),
            GenericFunctionInstance {
                instance_path: request.instance_path,
                key: request.key,
            },
        );
        self.ast.push(AstNode {
            kind: NodeKind::Function(request.instance_path, signature, body),
            // Generated instance has no consumer-local authored declaration range.
            span: None,
            scope: request.instance_path,
        });

        Ok(())
    }

    fn validate_generic_function_body(
        &mut self,
        header: Header,
        visibility: Arc<FileVisibility>,
        source_file_scope: PathId,
        scope_frame_capacity: usize,
        string_table: &mut StringTable,
    ) -> Result<(), PreparedFailure> {
        // --------------------------
        //  Retrieve resolved signature and template
        // --------------------------
        let Some(resolved_signature) = self
            .environment
            .lookups
            .resolved_function_signatures_by_path
            .get(&header.declaration_path)
            .cloned()
        else {
            return Err(self.error_messages(
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Generic function signature was not resolved before body validation.",
                ),
                string_table,
            ));
        };

        let Some(template) = self
            .environment
            .lookups
            .generic_function_templates_by_path
            .get(&header.declaration_path)
            .cloned()
        else {
            return Err(self.error_messages(
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Generic function template was not stored before body validation.",
                ),
                string_table,
            ));
        };

        // --------------------------
        //  Build validation context and run check
        // --------------------------
        let mut context = self.build_base_scope_context(BaseScopeContextInput {
            kind: ContextKind::Function,
            scope: header.declaration_path,
            top_level_declarations: &Rc::clone(&self.environment.lookups.declaration_table),
            visibility,
            declaring_file_id: header.tokens.source(),
            source_file_scope,
            scope_frame_capacity,
        });
        context = self.apply_callable_source_constraints(
            context,
            AstFunctionIdentity::Authored(header.declaration_path),
            template.source_constraints,
            ConstraintDirectiveSpans::default(),
        );
        let generic_type_context = self.build_active_generic_type_context(
            template.generic_parameter_list_id,
            None,
            FxHashMap::default(),
        )?;
        context = context.with_active_generic_type_context(generic_type_context);
        context.enclosing_callable = Some(enclosing_callable_contract(
            &resolved_signature.signature,
            EnclosingCallableOwner::Function,
        ));
        context
            .set_local_declarations(
                resolved_signature
                    .signature
                    .parameters
                    .iter()
                    .map(FunctionParameter::to_local_declaration)
                    .collect(),
                &*self.path_fork,
                string_table,
            )
            .map_err(|diagnostic| self.diagnostic_messages(diagnostic, string_table))?;

        let mut type_interner = AstTypeInterner::new(
            &mut self.environment.type_environment,
            &mut self.compatibility_cache,
        );
        let body = validate_generic_body_template(GenericFunctionBodyValidationInput {
            template: &template,
            context,
            type_interner: &mut type_interner,
            expression_builder: &mut self.context.expression_builder,
            const_values: &mut self.context.const_values,
            warnings: &mut self.warnings,
            string_table,
            path_fork: &mut *self.path_fork,
        })
        .map_err(|error| self.expression_error_messages(error, string_table))?;

        self.validated_generic_template_bodies.push(AstNode {
            kind: NodeKind::Function(template.function_path, resolved_signature.signature, body),
            // Generic body validation retains no consumer-local authored declaration range.
            span: None,
            scope: header.declaration_path,
        });
        Ok(())
    }

    /// Emits one ordinary concrete function body.
    ///
    /// WHAT: an authored body diagnostic returns as [`FunctionBodyFailure::Diagnosed`] before any
    ///       destructive capture, so the emitter can retain it and continue.
    /// WHY: freezing this body immediately would consume the string table handoff and discard every
    ///      later independent diagnosis. Infrastructure and invariant failures stay fatal.
    fn emit_function(
        &mut self,
        header: Header,
        visibility: Arc<FileVisibility>,
        source_file_scope: PathId,
        scope_frame_capacity: usize,
        string_table: &mut StringTable,
    ) -> Result<(), FunctionBodyFailure> {
        // --------------------------
        //  Resolve signature
        // --------------------------
        let Some(resolved_signature) = self
            .environment
            .lookups
            .resolved_function_signatures_by_path
            .get(&header.declaration_path)
            .cloned()
        else {
            return Err(FunctionBodyFailure::Fatal(self.error_messages(
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Function signature was not resolved before AST emission.",
                ),
                string_table,
            )));
        };

        let is_const = resolved_signature.evaluation == CallableEvaluation::Const;
        if is_const
            && self
                .const_function_bodies
                .local_prepared_const_body_index(
                    header.declaration_path,
                    &self.environment.lookups.const_function_executables,
                )
                .is_some()
        {
            return Ok(());
        }

        // --------------------------
        //  Build body parsing context
        // --------------------------
        // Top-level declarations are shared via Rc (no data copy). Parameters live in the
        // function's current scope frame, so the file-visible gate stays the shared header-built
        // set and copies only when a body-local declaration mutates it.
        let mut context = self.build_base_scope_context(BaseScopeContextInput {
            kind: ContextKind::Function,
            scope: header.declaration_path,
            top_level_declarations: &Rc::clone(&self.environment.lookups.declaration_table),
            visibility,
            declaring_file_id: header.tokens.source(),
            source_file_scope,
            scope_frame_capacity,
        });
        context = self.apply_callable_source_constraints(
            context,
            AstFunctionIdentity::Authored(header.declaration_path),
            source_constraints_from_annotations(&header.source_directives),
            constraint_directive_spans(&header.source_directives),
        );
        context.enclosing_callable = Some(enclosing_callable_contract(
            &resolved_signature.signature,
            EnclosingCallableOwner::Function,
        ));
        context
            .set_local_declarations(
                resolved_signature
                    .signature
                    .parameters
                    .iter()
                    .map(FunctionParameter::to_local_declaration)
                    .collect(),
                &*self.path_fork,
                string_table,
            )
            .map_err(FunctionBodyFailure::Diagnosed)?;
        if is_const {
            context = context.with_const_body(header.name_span);
        }

        // --------------------------
        //  Parse body and emit node
        // --------------------------
        // Direct canonical body cursor: share the prepared-source owner over the
        // bounded canonical source-token range. Segmented headers use the retained
        // sequence; contiguous headers use the range. Loop/template windows and
        // explicit synthetic streams use their own explicit cursors.
        let body_source = self.canonical_owner_for_header(&header).map_err(|error| {
            FunctionBodyFailure::Fatal(self.error_messages(error, string_table))
        })?;
        let function_scope = context.scope;
        let mut body_cursor = match header.token_sequence {
            Some(sequence) => AstCursor::from_source_sequence(&body_source, sequence),
            None => AstCursor::from_source_tokens(&body_source, header.tokens),
        }
        .map_err(|error| FunctionBodyFailure::Fatal(self.error_messages(error, string_table)))?;
        let mut type_interner = AstTypeInterner::new(
            &mut self.environment.type_environment,
            &mut self.compatibility_cache,
        );
        let mut body_warnings = DiagnosticBag::new();
        // Validation needs the declaration scope after the body parse consumes it. The clone shares
        // the module tables and allocates one sibling frame, so body locals never leak into the
        // reference check. Ordinary bodies do not pay for it.
        let reference_scope = is_const.then(|| context.clone());
        let body_result = function_body_to_ast(
            &mut body_cursor,
            context,
            None,
            &mut type_interner,
            &mut self.context.expression_builder,
            &mut self.context.const_values,
            &mut body_warnings,
            string_table,
            &mut *self.path_fork,
        );
        self.warnings.append(body_warnings);

        let body = body_result
            .and_then(|parsed| parsed.expect_complete_nodes("a source function body"))
            .map_err(Self::split_expression_failure)?;

        if let Some(reference_scope) = reference_scope.as_ref() {
            Self::validate_const_declaration_body(
                &resolved_signature.signature,
                &body,
                &self.context.expression_builder,
                ConstBodyReferenceScope {
                    scope: reference_scope,
                    path_fork: &*self.path_fork,
                    constants: &self.context.const_values,
                },
                header.name_span,
                string_table,
            )?;
        }

        // AST symbol IDs are stored as complete PathId values and are unique
        // module-wide, not only within a local scope.
        //
        // A const function has no runtime body. Its parsed executable is retained by the
        // compiler-only const preparation owner, never as a runtime function node.
        let node = AstNode {
            kind: NodeKind::Function(header.declaration_path, resolved_signature.signature, body),
            span: header.name_span,
            scope: function_scope,
        };
        if is_const {
            // A body whose early preparation needed contracts that resolve after the constant
            // walk is parsed here with the complete environment and still never enters runtime
            // output.
            self.const_function_bodies.nodes.push(node);
            increment_ast_counter(AstCounter::ConstFunctionBodiesPrepared);
        } else {
            self.ast.push(node);
        }

        Ok(())
    }

    /// Prove that one parsed const declaration body compiles into a const executable.
    ///
    /// WHAT: prepares the body's executable only to validate it, mapping an unsupported operation to
    ///       the const-body diagnostic and an infrastructure fault to a fatal failure.
    /// WHY: the body is retained by the const preparation owner and never emitted as a runtime node,
    ///      so emission's only remaining job is to reject a body the executor cannot compile.
    fn validate_const_declaration_body(
        signature: &FunctionSignature,
        body: &[AstNode],
        expression_builder: &AstExpressionBuilder,
        references: ConstBodyReferenceScope<'_>,
        declaration_span: Option<SourceSpan>,
        string_table: &mut StringTable,
    ) -> Result<(), FunctionBodyFailure> {
        match executable_for_const_declaration(signature, body, expression_builder, references) {
            Ok(_) => Ok(()),
            Err(ConstBodyPreparationError::Unsupported(rejection)) => {
                Err(FunctionBodyFailure::Diagnosed(
                    const_body_rejection_diagnostic(&rejection, declaration_span, string_table),
                ))
            }
            Err(ConstBodyPreparationError::Diagnostic(diagnostic)) => {
                Err(FunctionBodyFailure::Diagnosed(diagnostic))
            }
            Err(ConstBodyPreparationError::Infrastructure(error)) => Err(
                FunctionBodyFailure::Fatal(PreparedFailure::Infrastructure(error)),
            ),
        }
    }

    // --------------------------
    //  Emit start function bodies
    // --------------------------

    fn emit_start(
        &mut self,
        header: Header,
        visibility: Arc<FileVisibility>,
        source_file_scope: PathId,
        scope_frame_capacity: usize,
        string_table: &mut StringTable,
    ) -> Result<(), PreparedFailure> {
        // The synthetic signature owns the same propagation context as an authored
        // function. Keep Module parsing rules for root declarations and fragments.
        let mut context = self.build_base_scope_context(BaseScopeContextInput {
            kind: ContextKind::Module,
            scope: header.declaration_path,
            top_level_declarations: &Rc::clone(&self.environment.lookups.declaration_table),
            visibility,
            declaring_file_id: header.tokens.source(),
            source_file_scope,
            scope_frame_capacity,
        });
        context = context.with_constraint_function(AstFunctionIdentity::Entry);

        let error_type = resolve_builtin_error_type_typed(&context, None, string_table)
            .map_err(|error| self.error_messages(error, string_table))?
            .type_id;
        let builtin_string_type_id = self.environment.type_environment.builtins().string;
        let start_return_type_id = self
            .environment
            .type_environment
            .intern_collection(builtin_string_type_id, None);
        let start_signature = FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [start_return_type_id],
                Some(error_type),
            )),
        };
        // Root initializers infer their own success types. The fragment collection
        // is an implicit HIR return, not a receiving expectation for those values.
        context.enclosing_callable = Some(enclosing_callable_contract(
            &start_signature,
            EnclosingCallableOwner::EntryStart,
        ));

        let start_source = self
            .canonical_owner_for_header(&header)
            .map_err(|error| self.error_messages(error, string_table))?;
        let start_scope = context.scope;
        let HeaderKind::StartFunction { runs } = header.kind else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "entry emission received a non-start header"
            );
        };
        let mut runs = runs.into_iter();
        let mut body_cursor = match header.token_sequence {
            Some(sequence) => AstCursor::from_source_sequence(&start_source, sequence),
            None => AstCursor::from_source_tokens(&start_source, header.tokens),
        }
        .map_err(|error| self.error_messages(error, string_table))?;
        let mut type_interner = AstTypeInterner::new(
            &mut self.environment.type_environment,
            &mut self.compatibility_cache,
        );
        body_cursor.set_entry_runs(&mut runs);
        let mut body_warnings = DiagnosticBag::new();
        let body_result = function_body_to_ast(
            &mut body_cursor,
            context,
            None,
            &mut type_interner,
            &mut self.context.expression_builder,
            &mut self.context.const_values,
            &mut body_warnings,
            string_table,
            &mut *self.path_fork,
        );
        self.warnings.append(body_warnings);

        let body = body_result
            .and_then(|parsed| parsed.expect_complete_nodes("the compiler-owned entry body"))
            .map_err(|error| self.expression_error_messages(error, string_table))?;

        // --------------------------
        //  Emit the compiler-owned entry without changing root selection or activation.
        //  The entry is a typed node, not a named declaration, so it never enters the
        //  declaration table, exports or dependency binding.
        self.ast.push(AstNode {
            kind: NodeKind::EntryStart(start_signature, body),
            // The implicit entry has no authored declaration span.
            span: None,
            scope: start_scope,
        });

        Ok(())
    }

    // --------------------------
    //  Emit struct definitions
    // --------------------------

    fn emit_struct(&mut self, header: Header) -> Result<(), InfrastructureFailure> {
        let fields = self
            .environment
            .lookups
            .resolved_struct_fields_by_path
            .get(&header.declaration_path)
            .cloned()
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Struct fields were not resolved before AST emission.",
                )
            })?;

        self.ast.push(AstNode {
            kind: NodeKind::StructDefinition(header.declaration_path.to_owned(), fields),
            span: header.name_span,
            scope: header.declaration_path,
        });

        Ok(())
    }

    // --------------------------
    //  Const template helpers
    // --------------------------

    fn parse_const_template(
        &mut self,
        header: &Header,
        template_source: &Arc<SourceTokens>,
        context: &ScopeContext,
        string_table: &mut StringTable,
    ) -> Result<PreparedTemplateConstruction, PreparedFailure> {
        let source_path = context.scope;
        let mut template_cursor = match header.token_sequence {
            Some(sequence) => AstCursor::from_source_sequence(template_source, sequence),
            None => AstCursor::from_source_tokens(template_source, header.tokens),
        }
        .map_err(|error| self.error_messages(error, string_table))?;
        let mut type_interner = AstTypeInterner::new(
            &mut self.environment.type_environment,
            &mut self.compatibility_cache,
        );
        if self.root_destinations.is_none()
            && let Some(slots) = self.context.builder_root_slots
        {
            match RootDestinations::new(
                slots,
                &self.environment.root_receiver_types,
                &mut type_interner,
                string_table,
            ) {
                Ok(destinations) => self.root_destinations = Some(destinations),
                Err(error) => return Err(self.error_messages(error, string_table)),
            }
        }
        let receiving = match check_entry_bracket(
            &mut template_cursor,
            context,
            &mut type_interner,
            &mut self.context.expression_builder,
            &mut self.context.const_values,
            string_table,
            &mut *self.path_fork,
            self.root_destinations.as_ref(),
        ) {
            Ok(receiving) => receiving,
            Err(error) => return Err(self.expression_error_messages(error, string_table)),
        };
        let template_result = Template::new_const_required_with_type_interner(
            &mut template_cursor,
            source_path,
            context,
            &mut type_interner,
            &mut self.context.expression_builder,
            &mut self.context.const_values,
            if self.context.builder_root_slots.is_some() {
                TemplatePosition::BuilderRoot
            } else {
                TemplatePosition::EntryFragment
            },
            receiving,
            string_table,
            &mut *self.path_fork,
        );

        let template = template_result
            .map_err(|error| self.expression_error_messages(error.into(), string_table))?;

        Ok(template)
    }

    fn fold_const_template(
        &mut self,
        construction: PreparedTemplateConstruction,
        context: &ScopeContext,
        string_table: &mut StringTable,
    ) -> Result<FoldedConstTemplateResult, PreparedFailure> {
        let PreparedTemplateConstruction {
            template,
            preparation,
            ..
        } = construction;
        let reference = template.tir_reference;

        // A direct active-root `[in name]` is a builder contribution, not an escaped
        // template-composition helper. Recognise only this exact shallow shape before the
        // ordinary helper rejection below; nested and stored helpers keep their existing paths.
        let direct_root_name = self.context.builder_root_slots.and_then(|_| {
            match context
                .template_ir_store
                .borrow()
                .get_template(reference.root)?
                .kind
            {
                TemplateType::SlotInsert(SlotKey::Named(name)) => Some(name),
                _ => None,
            }
        });
        if let Some(name) = direct_root_name {
            return self.fold_root_insert(name, template, preparation, context, string_table);
        }

        let store = context.template_ir_store.borrow();
        let view = TirView::with_minimum_phase(
            &store,
            reference.root,
            reference.phase,
            TemplateTirPhase::Composed,
            reference.context,
        )
        .map_err(|error| self.error_messages(error, string_table))?;

        let root_kind = &view
            .root_template()
            .map_err(|error| self.error_messages(error, string_table))?
            .kind;

        // A `$note` is a discarded child of a template body. A direct source fragment is not a
        // body, so it has to be rejected before folding can publish or drop anything.
        if matches!(root_kind, TemplateType::Comment) {
            let diagnostic = templates::note_outside_template_body(
                string_table.intern("note"),
                template
                    .body_only_directive_span
                    .map_or(template.span, |cover| cover.anchor),
            );
            return Err(self.diagnostic_messages(diagnostic, string_table));
        }

        // A `if from` guard is a child of a template body. A direct source fragment is not a
        // body, so reject it before preparation can fold the guard's selected content as an
        // ordinary root template.
        if matches!(root_kind, TemplateType::Supplied(_)) {
            let diagnostic = templates::presence_guard_outside_template_body(
                string_table.intern(PRESENCE_GUARD_SPELLING),
                template
                    .body_only_directive_span
                    .unwrap_or_else(|| template.span.into()),
            );
            return Err(self.diagnostic_messages(diagnostic, string_table));
        }

        if let Some(kind) = preparation.stored_template_kind()
            && preparation.outcome == TemplatePreparationOutcome::Foldable
        {
            return Err(self.diagnostic_messages(
                templates::invalid_template_structure(kind.escape_reason(), template.span),
                string_table,
            ));
        }

        if !matches!(preparation.outcome, TemplatePreparationOutcome::Foldable) {
            return Err(self.diagnostic_messages(
                match preparation.outcome {
                    TemplatePreparationOutcome::SlotInsertHelper => {
                        templates::invalid_template_structure(
                            InvalidTemplateStructureReason::HelperInConstTemplate,
                            template.span,
                        )
                    }
                    TemplatePreparationOutcome::Runtime(_) => {
                        templates::invalid_template_structure(
                            InvalidTemplateStructureReason::NonFoldableConstTemplate,
                            template.span,
                        )
                    }
                    TemplatePreparationOutcome::Foldable => crate::compiler_bug!(
                        CompilerStage::AstConstruction,
                        "fold_const_template already returned for Foldable; this match only handles non-Foldable outcomes"
                    ),
                },
                string_table,
            ));
        }
        let mut fold_context = context
            .new_tir_fold_context(
                string_table,
                &mut self.context.expression_builder,
                &mut self.context.const_values,
            )
            .for_initializer(&self.environment.type_environment, self.path_fork);
        let mut result = match fold_prepared_template(&preparation, view, &mut fold_context) {
            Ok(result) => result,
            Err(error) => {
                drop(fold_context);
                return Err(self.template_error_messages(error, string_table));
            }
        };
        if let Some(diagnostic) = result.take_required_diagnostic() {
            // A top-level const fragment is rendered text metadata: structural text anchored to a
            // resource or site root has no characters at this boundary.
            drop(fold_context);
            return Err(self.diagnostic_messages(diagnostic, string_table));
        }
        let TemplateFoldResult {
            emission,
            provenance,
            ..
        } = result;
        let value = match emission {
            TemplateEmission::Output(value) => ConstFragmentValue::Text(value),
            TemplateEmission::NoOutput => ConstFragmentValue::empty_text(fold_context.string_table),
            TemplateEmission::Collection { .. } => crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "a body const template has a text receiver, so it cannot fold a collection"
            ),
        };

        Ok(FoldedConstTemplateResult {
            value,
            destination: ConstFragmentDestination::Body,
            value_span: None,
            provenance,
        })
    }

    /// Folds one direct root insert into its registered destination.
    fn fold_root_insert(
        &mut self,
        name: StringId,
        template: Template,
        preparation: TemplatePreparation,
        context: &ScopeContext,
        string_table: &mut StringTable,
    ) -> Result<FoldedConstTemplateResult, PreparedFailure> {
        let Some(schema) = self.context.builder_root_slots else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "a root insert is only recognised for a builder with destinations"
            );
        };
        let authored_name = string_table.resolve(name);
        let Some(slot_name) = schema.resolve(authored_name) else {
            let available_names = schema
                .iter()
                .map(|(available, _)| string_table.intern(available.as_str()))
                .collect();
            let diagnostic =
                templates::builder_root_slot_not_registered(name, available_names, template.span);
            return Err(self.diagnostic_messages(diagnostic, string_table));
        };
        let foldable_helper = !preparation.facts.has_unfilled_slot_occurrences
            && match preparation.outcome {
                TemplatePreparationOutcome::SlotInsertHelper => true,
                TemplatePreparationOutcome::Runtime(_) => false,
                TemplatePreparationOutcome::Foldable => crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "a direct top-level slot insert prepared as an ordinary foldable template"
                ),
            };
        if !foldable_helper {
            return Err(self.diagnostic_messages(
                templates::invalid_template_structure(
                    InvalidTemplateStructureReason::NonFoldableConstTemplate,
                    template.span,
                ),
                string_table,
            ));
        }

        let Some(destinations) = self.root_destinations.as_mut() else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "root destinations are resolved before a root insert is parsed"
            );
        };
        let supply = match destinations.route(
            &mut context.template_ir_store.borrow_mut(),
            template.tir_reference.root,
            &mut self.context.expression_builder,
            &mut self.environment.type_environment,
            context,
            string_table,
        ) {
            Ok(supply) => supply,
            Err(error) => return Err(self.template_error_messages(error, string_table)),
        };

        let store = context.template_ir_store.borrow();
        let view = TirView::with_minimum_phase(
            &store,
            supply.root,
            TemplateTirPhase::Composed,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        )
        .map_err(|error| self.error_messages(error, string_table))?;
        let preparation = match prepare_tir_view_with_source_scope(
            &view,
            &self.context.expression_builder,
            &self.context.const_values,
            TemplatePreparationMode::ConstRequired,
            context,
        ) {
            Ok(preparation) => preparation,
            Err(error) => return Err(self.template_error_messages(error, string_table)),
        };
        if preparation.outcome != TemplatePreparationOutcome::Foldable {
            return Err(self.diagnostic_messages(
                templates::invalid_template_structure(
                    InvalidTemplateStructureReason::NonFoldableConstTemplate,
                    template.span,
                ),
                string_table,
            ));
        }
        let mut fold_context = context
            .new_tir_fold_context(
                string_table,
                &mut self.context.expression_builder,
                &mut self.context.const_values,
            )
            .for_initializer(&self.environment.type_environment, self.path_fork);
        let mut result = match fold_prepared_template(&preparation, view, &mut fold_context) {
            Ok(result) => result,
            Err(error) => {
                drop(fold_context);
                return Err(self.template_error_messages(error, string_table));
            }
        };
        if let Some(diagnostic) = result.take_required_diagnostic() {
            drop(fold_context);
            return Err(self.diagnostic_messages(diagnostic, string_table));
        }
        drop(fold_context);
        let value_span = supply.value_span;
        let provenance = result.provenance.clone();
        let value = match supply.publish(
            result,
            template.span,
            &mut self.context.const_values,
            string_table,
        ) {
            Ok(value) => value,
            Err(error) => return Err(self.template_error_messages(error, string_table)),
        };

        Ok(FoldedConstTemplateResult {
            value,
            destination: ConstFragmentDestination::Named(slot_name),
            value_span,
            provenance,
        })
    }

    /// Routes infrastructure failures through their typed lane.
    fn error_messages(
        &self,
        error: impl Into<Box<InfrastructureErrors>>,
        _string_table: &StringTable,
    ) -> PreparedFailure {
        PreparedFailure::Infrastructure(error.into())
    }

    /// Captures a user-facing diagnostic and accumulated warnings before the environment drops.
    fn diagnostic_messages(
        &mut self,
        diagnostic: DiagnosticDraft,
        string_table: &mut StringTable,
    ) -> PreparedFailure {
        self.diagnostic_bag_messages(DiagnosticBag::from(diagnostic), string_table)
    }

    fn diagnostic_bag_messages(
        &mut self,
        bag: DiagnosticBag,
        string_table: &mut StringTable,
    ) -> PreparedFailure {
        let mut diagnostics = std::mem::take(&mut self.warnings);
        diagnostics.append(bag);
        let stops = diagnostics
            .retain_within_error_allowance(self.context.recovery_policy.module_error_allowance);
        let mut failure = PreparedFailure::capture_diagnosed(
            diagnostics,
            string_table.take_for_handoff(),
            Some(&self.environment.type_environment),
            Some(Arc::new(self.path_fork.shared_table())),
        );
        if let PreparedFailure::Diagnosed(batch) = &mut failure {
            batch.set_discovery_stops(stops);
        }
        failure
    }

    /// Captures one recovered module failure after all independent body diagnostics are known.
    ///
    /// WHAT: prepends accumulated warnings exactly as the ordinary capture path does, attaches the
    ///       recovery stop metadata, and takes the string-table handoff once.
    /// WHY: the emitter must not freeze diagnostics per body. This terminal capture runs before
    ///       the generic request ledger is drained or finalization begins.
    fn capture_recovered_failure(
        &mut self,
        recovery: BodyDiagnosticRecovery,
        string_table: &mut StringTable,
    ) -> PreparedFailure {
        let stops = recovery.stops;
        let mut failure = self.diagnostic_bag_messages(recovery.errors, string_table);
        if let PreparedFailure::Diagnosed(batch) = &mut failure {
            batch.merge_discovery_stops(stops);
        }
        failure
    }

    /// Converts a [`TemplateError`] (which may be user-facing or infrastructure) into the
    /// appropriate AST diagnostic failure lane.
    fn template_error_messages(
        &mut self,
        error: TemplateError,
        string_table: &mut StringTable,
    ) -> PreparedFailure {
        match error {
            TemplateError::Diagnostic(diagnostic)
            | TemplateError::NonConstantReferenceInConstant(diagnostic) => {
                self.diagnostic_messages(diagnostic, string_table)
            }
            TemplateError::Diagnostics(diagnostics) => {
                self.diagnostic_bag_messages(diagnostics, string_table)
            }
            TemplateError::Budget(exhaustion) => {
                self.diagnostic_messages(exhaustion.into_diagnostic(), string_table)
            }
            TemplateError::DeferredConstruction(_) | TemplateError::DirectiveOperand(_) => {
                self.error_messages(TemplateError::unlowered_construction(), string_table)
            }
            TemplateError::Infrastructure(error) => self.error_messages(error, string_table),
        }
    }

    /// Splits one AST expression failure into its recoverable and fatal lanes.
    ///
    /// WHAT: an authored diagnostic becomes [`FunctionBodyFailure::Diagnosed`]; infrastructure and
    ///       numeric-deferral leaks stay fatal.
    /// WHY: an ordinary body may retain a user diagnostic, but it must never downgrade a broken
    ///      construction handoff into a source error.
    fn split_expression_failure(error: ExpressionParseError) -> FunctionBodyFailure {
        match error.at_boundary_without_numeric_retention("the module emitter body boundary") {
            Ok(diagnostic) => FunctionBodyFailure::Diagnosed(diagnostic),
            Err(ExpressionParseError::Diagnostics(diagnostics)) => {
                FunctionBodyFailure::DiagnosedBatch(diagnostics)
            }
            Err(ExpressionParseError::Infrastructure(errors)) => {
                FunctionBodyFailure::Fatal(PreparedFailure::Infrastructure(errors))
            }
            Err(
                ExpressionParseError::Diagnostic(_)
                | ExpressionParseError::NonConstantReferenceInConstant(_)
                | ExpressionParseError::DirectiveOperand(_)
                | ExpressionParseError::NumericDeferral(_),
            ) => crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "module emitter body boundary received an unconverted parse error",
            ),
        }
    }

    /// Converts the AST parser's two-lane failure without downgrading retained-data errors.
    ///
    /// A numeric deferral must never reach the emitter: every retaining lane completes at its
    /// body root, so a leak here is a precise invariant failure naming the boundary.
    fn expression_error_messages(
        &mut self,
        error: ExpressionParseError,
        string_table: &mut StringTable,
    ) -> PreparedFailure {
        match Self::split_expression_failure(error) {
            FunctionBodyFailure::Diagnosed(diagnostic) => {
                self.diagnostic_messages(diagnostic, string_table)
            }
            FunctionBodyFailure::DiagnosedBatch(diagnostics) => {
                self.diagnostic_bag_messages(diagnostics, string_table)
            }
            FunctionBodyFailure::Fatal(failure) => failure,
        }
    }
}
