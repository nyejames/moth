//! Stateful AST-to-HIR lowering builder.
//!
//! WHAT: lowers typed AST nodes into backend-facing HIR by allocating IDs,
//! registering declarations, constructing explicit blocks/regions/locals, and
//! attaching source mappings to the HIR side table.
//! WHY: HIR is the compiler boundary consumed by borrow validation and backend
//! lowering, so this builder owns construction state but not borrow facts,
//! ownership eligibility, or backend-specific output decisions.
//!
//! ## Diagnostic boundary
//!
//! `InfrastructureFailure::hir_transformation` in this module means an internal
//! HIR transformation or lowering invariant failure only. The typed construction lane also
//! carries source diagnostics when authored input exceeds compact HIR store capacity; other
//! source failures are emitted by AST or earlier stages.

use crate::compiler_frontend::arena::FrontendArenaCapacityEstimate;
use crate::compiler_frontend::ast::ast_nodes::AstNode;
use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::{ExprId, ExpressionStore};
use crate::compiler_frontend::ast::generic_functions::registered_type_projection;
use crate::compiler_frontend::ast::{Ast, AstImportedFunctionContract, can_root_ordered_formal};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{CompilerStage, DiagnosticBag, PreparedFailure};
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::CallbackContractId;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalPackageRegistry};
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::hir::blocks::HirBlock;
#[cfg(test)]
use crate::compiler_frontend::hir::expression_store::HirExpressionStoreTestLimits;
use crate::compiler_frontend::hir::expression_store::{HirConstructionFailure, HirExpressionStore};
use crate::compiler_frontend::hir::failure_facts::{
    HirFastUseProvenance, HirSkippedSourceEvidence,
};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionOriginLookup};
use crate::compiler_frontend::hir::hir_expression::closures::{
    Capture, FormedClosure, UnformedClosure,
};
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::hir::hir_side_table::CallOperandStageKind;
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandDispatch, CallOperandEdge, CallOperandSuccessor, HirLocation, HirSideTable,
};
use crate::compiler_frontend::hir::ids::{
    BlockId, ChoiceId, FieldId, FunctionId, HirNodeId, LocalId, RegionId, StructId,
};
use crate::compiler_frontend::hir::module::{HirModule, OrderedFormalAbi};
use crate::compiler_frontend::hir::statements::{CallOperandSiteId, HirStatement};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::hir::utils::{is_terminal, try_for_each_call_operand_successor};
use crate::compiler_frontend::hir::validation::validate_hir_module;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, add_frontend_counter, frontend_counters_active,
};
use crate::compiler_frontend::module_metadata::{HirLoweringMetadata, HirLoweringResult};
use crate::compiler_frontend::paths::module_resources::{ModuleResourceTable, ResourceId};
use crate::compiler_frontend::paths::resource_identity::StableResourceOriginId;
use crate::compiler_frontend::public_call_summary::{
    CallAllocationAdmission, FunctionReturnAliasSummary, PublicCallParameterAccess,
    allocation_error,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedFunctionIdentity, ModulePrivateExecutableIdentity, OriginFunctionId,
};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan, SpanResolutionSources};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use rustc_hash::FxHashMap;
use std::{cell::RefCell, rc::Rc, sync::Arc};

mod metadata;

// -----------
// Entry Point
// -----------
#[cfg(test)]
pub(in crate::compiler_frontend) fn lower_module(
    ast: Ast,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    function_origin_lookup: HirFunctionOriginLookup,
    module_resources: Option<Rc<RefCell<ModuleResourceTable>>>,
    capacity_estimate: FrontendArenaCapacityEstimate,
    external_packages: &ExternalPackageRegistry,
) -> Result<HirLoweringResult, PreparedFailure> {
    lower_module_with_owner(
        ast,
        string_table,
        path_fork,
        function_origin_lookup,
        module_resources,
        capacity_estimate,
        external_packages,
        None,
        None,
        SpanResolutionSources::empty(),
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "HIR lowering keeps the AST, mutable string and path tables, origin lookup, module resources, arena estimate, external packages and the owner that failures capture against separate"
)]
pub(in crate::compiler_frontend) fn lower_module_with_owner<'a>(
    mut ast: Ast,
    string_table: &'a mut StringTable,
    path_fork: &'a mut PathInternerFork,
    function_origin_lookup: HirFunctionOriginLookup,
    module_resources: Option<Rc<RefCell<ModuleResourceTable>>>,
    capacity_estimate: FrontendArenaCapacityEstimate,
    external_packages: &ExternalPackageRegistry,
    frozen_identity_handle: Option<&FrozenIdentityHandle>,
    prior_diagnostics: Option<&'a mut DiagnosticBag>,
    span_sources: SpanResolutionSources<'_>,
) -> Result<HirLoweringResult, PreparedFailure> {
    // The builder owns the module environment for lowering and publication; `build_hir_module`
    // never reads the AST copy, so take it instead of cloning every module-local type table.
    let type_environment = std::mem::take(&mut ast.type_environment);
    let mut ctx = HirBuilder::new(
        string_table,
        path_fork,
        type_environment,
        function_origin_lookup,
        capacity_estimate,
    );
    ctx.set_prior_diagnostics(prior_diagnostics);

    ctx.set_frozen_identity_handle(frozen_identity_handle.cloned());
    ctx.set_module_resources(module_resources);
    ctx.build_hir_module(ast, external_packages, span_sources)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct LoopTargets {
    pub break_target: BlockId,
    pub continue_target: BlockId,
    /// Whether a `break` was lowered for this loop while its targets were active.
    ///
    /// WHY: a folded-true loop's exit is reachable only through a self-targeting break. Recording
    /// the fact as the break is lowered avoids rescanning every module block at the loop boundary.
    pub saw_break: bool,
}

/// Whether a folded-true condition may prove this loop's continuation unreachable.
///
/// WHAT: a statement loop shares the AST constant-store fact with the exit owner, while a runtime
/// template loop shares the CFG builder without that AST terminality contract.
/// WHY: template loops must keep the ordinary two-way header even when their condition folds to
/// `true`, because their continuation is owned by the template emitter and has no terminality
/// analysis behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoopExitPolicy {
    /// A statement loop consumes the AST terminality proof for its body.
    Statement,
    /// A runtime template loop keeps the ordinary two-way header.
    Template,
}

#[derive(Clone)]
enum CallOperandSites {
    Inline {
        sites: [CallOperandSiteId; 4],
        len: usize,
    },
    Spilled(Vec<CallOperandSiteId>),
}

impl Default for CallOperandSites {
    fn default() -> Self {
        Self::Inline {
            sites: [CallOperandSiteId(0); 4],
            len: 0,
        }
    }
}

impl CallOperandSites {
    fn as_slice(&self) -> &[CallOperandSiteId] {
        match self {
            Self::Inline { sites, len } => &sites[..*len],
            Self::Spilled(sites) => sites,
        }
    }

    fn push(&mut self, site: CallOperandSiteId) {
        match self {
            Self::Inline { sites, len } if *len < sites.len() => {
                sites[*len] = site;
                *len += 1;
            }
            Self::Inline { sites, .. } => {
                let mut spilled = Vec::with_capacity(sites.len() * 2);
                spilled.extend_from_slice(sites);
                spilled.push(site);
                *self = Self::Spilled(spilled);
            }
            Self::Spilled(sites) => sites.push(site),
        }
    }

    fn truncate(&mut self, len: usize) {
        match self {
            Self::Inline { len: old, .. } => *old = (*old).min(len),
            Self::Spilled(sites) => sites.truncate(len),
        }
    }
}

#[derive(Default)]
struct BlockCallOperandSites {
    entry: CallOperandSites,
    tail: Option<CallOperandSites>,
}

impl BlockCallOperandSites {
    fn at_tail(&self) -> &[CallOperandSiteId] {
        self.tail.as_ref().unwrap_or(&self.entry).as_slice()
    }

    fn tail_mut(&mut self) -> &mut CallOperandSites {
        self.tail.get_or_insert_with(|| self.entry.clone())
    }
}

fn leaving_call_operand_sites(
    source: &[CallOperandSiteId],
    destination: &[CallOperandSiteId],
) -> CallOperandSites {
    let retained = source
        .iter()
        .zip(destination)
        .take_while(|(a, b)| a == b)
        .count();
    let mut leaving = CallOperandSites::default();
    for &site in source[retained..].iter().rev() {
        leaving.push(site);
    }
    leaving
}

#[cfg(test)]
#[path = "tests/hir_builder_test_support.rs"]
mod hir_builder_test_support;
#[cfg(test)]
pub(crate) use hir_builder_test_support::{
    expressions_to_owned_render_node, expressions_to_owned_render_node_with_resources,
    fixture_resource, register_local, runtime_template_expression, setup_builder,
    validate_module_for_tests,
};

// -------------------
// HIR Builder Context
// -------------------
//
// This struct is the main entry point for the HIR builder. It manages the state of the builder
// and provides the lowering logic for each AST node.
//
// The builder is stateful and re-entrant, so it's not safe to use concurrently.

pub struct HirBuilder<'a> {
    // === Result being built ===
    pub(super) module: HirModule,

    // WHAT: resolved documentation fragments pulled from the AST. These are compiler metadata,
    //       not executable HIR state, and are returned through the typed `HirLoweringMetadata`
    //       result boundary.
    pub(super) extracted_metadata: HirLoweringMetadata,

    // === For variable name resolution ===
    pub(super) string_table: &'a mut StringTable,
    /// Module-local path identity table used to resolve all `PathId` names.
    pub(super) path_fork: &'a mut PathInternerFork,
    // === ID Counters ===
    next_block_id: u32,
    next_local_id: u32,
    next_node_id: u32,
    next_region_id: u32,
    next_function_id: u32,
    next_struct_id: u32,
    next_field_id: u32,
    next_choice_id: u32,
    pub(super) temp_local_counter: u32,

    // === Frontend type environment ===
    /// WHAT: carries the AST-built type environment while lowering one module.
    /// WHY: HIR stores frontend `TypeId`s directly and queries this table for type facts.
    pub(super) type_environment: TypeEnvironment,
    /// Names external types when a callback contract lists what it may write.
    pub(super) external_packages: Option<&'a ExternalPackageRegistry>,
    frozen_identity_handle: Option<FrozenIdentityHandle>,
    prior_diagnostics: Option<&'a mut DiagnosticBag>,

    /// Shared module resource table for re-interning handoff resource origins.
    ///
    /// WHAT: the same `Rc` table AST file-value resolution interned origins into, captured so
    ///       owned runtime-template handoff pieces can regain module-local handles.
    /// WHY: the handoff carries `StableResourceOriginId` values, but HIR pieces use module-local
    ///       `ResourceId`s; `intern_origin` is idempotent per origin, so re-interning against
    ///       the issuing table returns the handle AST already minted instead of a duplicate.
    pub(super) module_resources: Option<Rc<RefCell<ModuleResourceTable>>>,

    /// Transient exact-path lookup for public stable function origins.
    ///
    /// The lookup is consumed while lowering declarations. Only the resulting origin/local-ID
    /// maps remain on `HirModule`; donor-local paths never enter completed HIR artefacts.
    pub(super) function_origin_lookup: HirFunctionOriginLookup,

    // === Source / name side table ===
    pub(super) side_table: HirSideTable,

    // === Name resolution tables (filled during declaration pass) ===
    // AST guarantees module-wide unique PathId symbol IDs. HIR keys symbol resolution
    // by full paths, never by scope-local leaf strings.
    pub(super) locals_by_name: FxHashMap<PathId, LocalId>,
    pub(super) functions_by_name: FxHashMap<PathId, FunctionId>,
    pub(super) callbacks_by_name: FxHashMap<PathId, CallbackContractId>,
    pub(super) imported_functions_by_name: FxHashMap<PathId, AstImportedFunctionContract>,
    pub(super) imported_fallible_results_by_origin:
        FxHashMap<OriginFunctionId, CallableReturnShape>,
    pub(super) module_private_fallible_results_by_identity:
        FxHashMap<ModulePrivateExecutableIdentity, CallableReturnShape>,
    pub(super) generated_fallible_results_by_identity:
        FxHashMap<GeneratedFunctionIdentity, CallableReturnShape>,
    pub(super) nominals_by_type: FxHashMap<TypeId, super::hir_expression::types::HirNominalId>,
    pub(super) fields_by_struct_and_name: FxHashMap<(StructId, PathId), FieldId>,
    pub(super) module_const_values: ConstValueStore,

    // === Fast ID -> arena index maps ===
    pub(super) block_index_by_id: FxHashMap<BlockId, usize>,
    pub(super) struct_index_by_id: FxHashMap<StructId, usize>,
    pub(super) function_index_by_id: FxHashMap<FunctionId, usize>,
    pub(super) local_index_by_id: FxHashMap<LocalId, (usize, usize)>,

    /// Closure bodies no expression has formed yet, and those one has.
    pub(super) unformed_closures: FxHashMap<PathId, UnformedClosure>,
    pub(super) formed_closures: FxHashMap<PathId, FormedClosure>,
    /// Effects of closures formed by operands whose call is still being lowered.
    pub(super) pending_closure_effects: Vec<HirStatement>,
    /// Bodies whose lowering waits for a closure they form, outermost first.
    suspended_functions: Vec<SuspendedFunction>,

    // === Current Function State ===
    /// Bindings this closure body took from the bodies around it, in the order it met them.
    pub(super) captures: Vec<Capture>,
    current_function: Option<FunctionId>,
    current_block: Option<BlockId>,
    current_region: Option<RegionId>,
    pub(super) loop_targets: Vec<LoopTargets>,
    // Lexical prefixes define destinations; emitted prefixes also include starts buffered
    // in statements that were lowered before the enclosing call needed to materialise.
    open_call_operand_sites: CallOperandSites,
    block_call_operand_sites: FxHashMap<BlockId, BlockCallOperandSites>,
    has_call_operand_stages: bool,

    /// The runtime fragment vec local inside the compiler-owned entry, if currently lowering it.
    /// Set when entering the compiler-owned entry and cleared on leave.
    pub(super) entry_fragment_vec_local: Option<LocalId>,

    /// Active target for value-block lowering.
    ///
    /// WHAT: when set, `ThenValue` statements inside the current statement-sequence lowering
    ///       assign their produced values to shared result locals and jump to `merge_block`.
    /// WHY: value-producing `if`, match, and catch branches use `ThenValue` to yield their
    ///      results; HIR lowering needs to intercept those statements and wire them to the
    ///      shared merge locals.
    pub(super) active_value_block_target: Option<ValueBlockTarget>,

    /// Expression-local continuation, installed only while protected work is lowered.
    pub(super) active_catch_handler: Option<CatchHandlerTarget>,

    /// Calls emitted while a catch handler protected the surrounding work.
    ///
    /// WHAT: pending records transferred into the module before compaction.
    /// WHY: the lane installer needs the routing captured at lowering time.
    catch_protected_calls: Vec<CatchProtectedCall>,
    /// All handler roots retained until call-summary convergence prunes inactive paths.
    catch_handlers: Vec<CatchHandlerRecord>,

    /// Selected evidence from AST code that lowering intentionally omits.
    ///
    /// WHAT: one accumulator per function for calls and fast-use witnesses that never receive HIR
    ///       nodes, covering skipped catch handlers and statements after a terminator.
    /// WHY: constraint verification needs every selected computation, including code that is
    ///      semantically unreachable but lexically selected. Recording at the skip point keeps
    ///      the optimisations that avoid lowering dead groups of statements.
    pub(super) skipped_source_evidence: FxHashMap<FunctionId, HirSkippedSourceEvidence>,

    /// Reused buffers for the skipped-source expression walk.
    ///
    /// WHAT: the expression roots of one omitted statement sequence in authored order, plus dense
    ///       generation marks for the expression IDs that walk already visited.
    /// WHY: a module can skip hundreds of catch handlers, so a fresh root vector and hash set per
    ///      skip would allocate and hash on a path that only inspects each expression. The marks
    ///      make the visit test one indexed compare, and the buffers keep their capacity between
    ///      skips.
    pub(super) skipped_source_walk: SkippedSourceWalkScratch,
}

/// The per-function lowering state of a body that is waiting for a closure it forms.
struct SuspendedFunction {
    captures: Vec<Capture>,
    locals_by_name: FxHashMap<PathId, LocalId>,
    function: Option<FunctionId>,
    block: Option<BlockId>,
    region: Option<RegionId>,
    loop_targets: Vec<LoopTargets>,
    open_call_operand_sites: CallOperandSites,
    entry_fragment_vec_local: Option<LocalId>,
    active_value_block_target: Option<ValueBlockTarget>,
    active_catch_handler: Option<CatchHandlerTarget>,
}

/// Reusable traversal state for one skipped-source expression walk.
///
/// WHAT: the pending expression roots and a per-`ExprId` generation mark set.
/// WHY: skipped catch handlers and statements after a terminator are walked one sequence at a
///      time, and each walk must visit an expression at most once even when several edges reach
///      it. A generation tag resets the mark table in constant time and keeps the dense `Vec`
///      allocation across the module's skips.
#[derive(Debug, Default)]
pub(super) struct SkippedSourceWalkScratch {
    roots: Vec<ExprId>,
    visited: Vec<u32>,
    generation: u32,
}

impl SkippedSourceWalkScratch {
    /// Starts one walk and returns the tag [`Self::visit_once`] checks for it.
    ///
    /// The caller owns the pending roots for this walk: it fills them after this call and drains
    /// them before starting the next one, so a nested walk can never inherit them.
    pub(super) fn begin_walk(&mut self) -> u32 {
        debug_assert!(
            self.roots.is_empty(),
            "skipped-source walks must not nest: the outer walk still has pending roots"
        );
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            // One full reset per `u32::MAX` walks keeps the tag space monotone.
            self.visited.fill(0);
            self.generation = 1;
        }
        self.generation
    }

    pub(super) fn push_root(&mut self, id: ExprId) {
        self.roots.push(id);
    }

    pub(super) fn pop_root(&mut self) -> Option<ExprId> {
        self.roots.pop()
    }

    /// Reports whether this walk has not visited `id` yet, marking it when it is fresh.
    pub(super) fn visit_once(&mut self, id: ExprId, generation: u32) -> bool {
        let index = id.index();
        if self.visited.len() <= index {
            self.visited.resize(index + 1, 0);
        }
        if self.visited[index] == generation {
            return false;
        }
        self.visited[index] = generation;
        true
    }
}

/// Target state for value-block lowering inside `HirBuilder`.
///
/// WHAT: carries the result locals and merge block that `ThenValue` statements should use
///       when producing values inside a value-producing control-flow block.
/// WHY: multi-return value blocks need one local per slot; single-return keeps one local.
#[derive(Clone, Debug)]
pub(super) struct ValueBlockTarget {
    pub result_locals: Vec<LocalId>,
    pub merge_block: BlockId,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CatchHandlerTarget {
    pub block: BlockId,
    pub error_local: LocalId,
    pub error_type: TypeId,
}

/// One scalar `Call` statement whose failure edge an active catch owns.
///
/// WHAT: binds the emitted statement id to the handler that protected it and the function
///       under lowering that owns both.
/// WHY: the private-lane installer runs after summary convergence, so lowering can only record
///      where an eligible call's failure edge must go. The installer decides whether the callee
///      actually escapes, so infallible callees record optimistically and stay invisible.
///      Validation treats the recorded handler block as a root of the recorded owner until the
///      installer drains the record.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CatchProtectedCall {
    pub statement: HirNodeId,
    pub handler: CatchHandlerTarget,
    pub owner: FunctionId,
}

/// One lowered catch handler retained until convergence decides whether its route is live.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CatchHandlerRecord {
    pub handler: CatchHandlerTarget,
    pub owner: FunctionId,
    pub scope: Option<PathId>,
}

// WHAT: generates a typed `allocate_*_id` method for each HIR entity kind.
// WHY: all nine allocators share identical logic — bump a u32 counter, wrap in a newtype, return.
//      A module-level macro eliminates the repetition without changing the public API.
//      To add a new entity type: add the counter field to HirBuilder, then invoke this macro.
macro_rules! allocate_id {
    ($method:ident, $counter_field:ident, $id_type:ident) => {
        pub(crate) fn $method(&mut self) -> $id_type {
            let id = $id_type(self.$counter_field);
            self.$counter_field += 1;
            id
        }
    };
}

impl<'a> HirBuilder<'a> {
    // -------------------------
    //  Constructor & Utilities
    // -------------------------

    pub fn new(
        string_table: &'a mut StringTable,
        path_fork: &'a mut PathInternerFork,
        type_environment: TypeEnvironment,
        function_origin_lookup: HirFunctionOriginLookup,
        capacity_estimate: FrontendArenaCapacityEstimate,
    ) -> HirBuilder<'a> {
        let mut module = HirModule::new();
        module.expressions = HirExpressionStore::with_capacity(
            capacity_estimate.hir_expressions,
            capacity_estimate.expression_items,
        );
        HirBuilder {
            module,

            extracted_metadata: HirLoweringMetadata::default(),

            string_table,
            path_fork,
            type_environment,
            external_packages: None,
            frozen_identity_handle: None,
            prior_diagnostics: None,
            module_resources: None,
            function_origin_lookup,
            next_block_id: 0,
            next_local_id: 0,
            next_node_id: 0,
            next_region_id: 0,
            next_function_id: 0,
            next_struct_id: 0,
            next_field_id: 0,
            next_choice_id: 0,
            temp_local_counter: 0,

            side_table: HirSideTable::default(),

            locals_by_name: FxHashMap::default(),
            functions_by_name: FxHashMap::default(),
            callbacks_by_name: FxHashMap::default(),
            imported_functions_by_name: FxHashMap::default(),
            imported_fallible_results_by_origin: FxHashMap::default(),
            module_private_fallible_results_by_identity: FxHashMap::default(),
            generated_fallible_results_by_identity: FxHashMap::default(),
            nominals_by_type: FxHashMap::default(),
            fields_by_struct_and_name: FxHashMap::default(),
            module_const_values: ConstValueStore::default(),

            block_index_by_id: FxHashMap::default(),
            struct_index_by_id: FxHashMap::default(),
            function_index_by_id: FxHashMap::default(),
            local_index_by_id: FxHashMap::default(),

            unformed_closures: FxHashMap::default(),
            formed_closures: FxHashMap::default(),
            pending_closure_effects: Vec::new(),
            suspended_functions: Vec::new(),
            captures: Vec::new(),
            current_function: None,
            current_block: None,
            current_region: None,
            loop_targets: vec![],
            open_call_operand_sites: CallOperandSites::default(),
            block_call_operand_sites: FxHashMap::default(),
            has_call_operand_stages: false,
            entry_fragment_vec_local: None,
            active_value_block_target: None,
            active_catch_handler: None,
            catch_protected_calls: Vec::new(),
            catch_handlers: Vec::new(),
            skipped_source_evidence: FxHashMap::default(),
            skipped_source_walk: SkippedSourceWalkScratch::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_expression_store_test_limits(
        &mut self,
        limits: HirExpressionStoreTestLimits,
    ) {
        self.module.expressions = HirExpressionStore::with_test_limits(limits);
    }

    /// Records a selected call that lowering intentionally omits from the CFG.
    ///
    /// WHAT: appends one `(target, span)` site to its owning function's skipped-source evidence.
    /// WHY: a statically infallible catch or a statement after a terminator never receives HIR,
    ///      but constraint verification must still treat its calls as selected evidence.
    pub(super) fn record_skipped_call_site(
        &mut self,
        function: FunctionId,
        target: CallTarget,
        span: Option<SourceSpan>,
    ) {
        self.skipped_source_evidence
            .entry(function)
            .or_default()
            .record_call(target, span);
    }

    /// Records a fast-use witness from selected AST code that lowering omits.
    ///
    /// WHAT: appends one provenance/span row to the owning function's evidence.
    /// WHY: a `$fast_math` loop in a skipped handler or after a terminator still selects a fast
    ///      range guard even though it has no HIR statement to project.
    pub(super) fn record_skipped_fast_use(
        &mut self,
        function: FunctionId,
        provenance: HirFastUseProvenance,
        span: Option<SourceSpan>,
    ) {
        self.skipped_source_evidence
            .entry(function)
            .or_default()
            .record_fast_use(provenance, span);
    }

    fn lower_error_messages(
        &mut self,
        error: impl Into<HirConstructionFailure>,
    ) -> PreparedFailure {
        match error.into() {
            HirConstructionFailure::Diagnosed(mut diagnostic) => {
                let warnings = self
                    .prior_diagnostics
                    .take()
                    .map(|diagnostics| {
                        if let Some(handle) = &self.frozen_identity_handle {
                            for warning in diagnostics.iter_mut() {
                                warning.attach_frozen_identity_handle_if_missing(handle.clone());
                            }
                        }
                        diagnostics.take_diagnostics()
                    })
                    .unwrap_or_default();
                if let Some(handle) = &self.frozen_identity_handle {
                    diagnostic.attach_frozen_identity_handle_if_missing(handle.clone());
                }
                let mut diagnostics = DiagnosticBag::from_diagnostics(warnings);
                diagnostics.push(diagnostic);
                PreparedFailure::capture_diagnosed(
                    diagnostics,
                    self.string_table.take_for_handoff(),
                    Some(&self.type_environment),
                    Some(Arc::new(self.path_fork.shared_table())),
                )
            }
            // Infrastructure failures keep no prior warnings: the AST lane never renders warnings
            // beside infrastructure, and the caller's prior bag stays untouched.
            HirConstructionFailure::Infrastructure(error) => PreparedFailure::from(error),
        }
    }

    pub(in crate::compiler_frontend) fn set_frozen_identity_handle(
        &mut self,
        frozen_identity_handle: Option<FrozenIdentityHandle>,
    ) {
        self.frozen_identity_handle = frozen_identity_handle;
    }
    pub(crate) fn set_prior_diagnostics(
        &mut self,
        prior_diagnostics: Option<&'a mut DiagnosticBag>,
    ) {
        self.prior_diagnostics = prior_diagnostics;
    }

    /// Installs the shared module resource table captured by the lowering entry point.
    pub(super) fn set_module_resources(
        &mut self,
        module_resources: Option<Rc<RefCell<ModuleResourceTable>>>,
    ) {
        self.module_resources = module_resources;
    }

    /// Re-intern one handoff resource origin into the issuing module resource table.
    ///
    /// WHAT: returns the module-local handle for a `StableResourceOriginId` carried by an owned
    ///       runtime-template handoff piece, failing the transform when the table is absent.
    /// WHY: handoff pieces cross the AST/HIR boundary with stable origins while HIR string
    ///       pieces carry `ResourceId`s; `intern_origin` is idempotent per origin, so
    ///       re-interning against the table that issued the handle mints nothing new. An absent
    ///       table mirrors the handoff's own absent-table rule, which already refuses to
    ///       materialize a structural string without the issuing table.
    pub(super) fn intern_handoff_resource_origin(
        &mut self,
        origin: &StableResourceOriginId,
        location: &Option<SourceSpan>,
    ) -> Result<ResourceId, InfrastructureFailure> {
        let module_resources = self.module_resources.as_ref().ok_or_else(|| {
            InfrastructureFailure::internal(CompilerStage::HirConstruction,
                "HIR lowering reached a structural string piece without the issuing module resource table.",
            )
        })?;

        Ok(module_resources
            .borrow_mut()
            .intern_origin(origin.clone(), *location))
    }

    /// Runs a lowering closure with `active_value_block_target` set to `target`.
    ///
    /// WHAT: scoped installation of the target consumed by `ThenValue` statements inside the
    /// closure.
    /// WHY: value-if, value-match, and catch recovery all use the same target protocol. Keeping
    /// the save/restore path here prevents leaked target state when nested lowering or early
    /// errors occur.
    pub(in crate::compiler_frontend::hir) fn with_active_value_block_target<T>(
        &mut self,
        target: ValueBlockTarget,
        emit: impl FnOnce(&mut HirBuilder<'_>) -> Result<T, HirConstructionFailure>,
    ) -> Result<T, HirConstructionFailure> {
        let previous_target = self.active_value_block_target.replace(target);

        let result = emit(self);

        self.active_value_block_target = previous_target;

        result
    }

    pub(super) fn with_active_catch_handler<T>(
        &mut self,
        target: CatchHandlerTarget,
        scope: Option<PathId>,
        emit: impl FnOnce(&mut HirBuilder<'_>) -> Result<T, HirConstructionFailure>,
    ) -> Result<T, HirConstructionFailure> {
        if let Some(owner) = self.current_function {
            self.catch_handlers.push(CatchHandlerRecord {
                handler: target,
                owner,
                scope,
            });
        }
        let previous_handler = self.active_catch_handler.replace(target);
        let result = emit(self);
        self.active_catch_handler = previous_handler;
        result
    }

    // -------------------------
    //  Main Build Pipeline
    // -------------------------

    /// Builds an HIR module from an AST, resolving authored spans through the supplied owners.
    /// This is the main entry point for HIR generation.
    pub(in crate::compiler_frontend) fn build_hir_module(
        mut self,
        mut ast: Ast,
        external_packages: &'a ExternalPackageRegistry,
        span_sources: SpanResolutionSources<'_>,
    ) -> Result<HirLoweringResult, PreparedFailure> {
        self.external_packages = Some(external_packages);
        self.module_const_values = std::mem::take(&mut ast.const_values);

        self.imported_functions_by_name = std::mem::take(&mut ast.imported_functions_by_local_path);
        for contract in self.imported_functions_by_name.values() {
            let ordinary = contract.return_contract.ordinary();
            // A Never imported callable owns no success or error channel.
            let Some(returns) = ordinary else {
                continue;
            };
            if !returns.is_fallible() {
                continue;
            }
            let results = returns.clone();
            match &contract.target {
                crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget::Imported { origin, .. } => {
                    self.imported_fallible_results_by_origin.insert(origin.clone(), results);
                }
                crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget::Generated { identity, .. } => {
                    self.generated_fallible_results_by_identity.insert(identity.clone(), results);
                }
                crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget::ModulePrivate { identity, .. } => {
                    self.module_private_fallible_results_by_identity.insert(identity.clone(), results);
                }
                crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget::Local(_) => {}
            }
        }
        self.module.imported_call_summaries = self
            .imported_functions_by_name
            .values()
            .filter_map(|contract| match &contract.target {
                crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget::Imported { origin, .. } => {
                    Some((origin.clone(), contract.summary.clone()))
                }
                crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget::Local(_)
                | crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget::Generated { .. }
                | crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget::ModulePrivate { .. } => None,
            })
            .collect();
        self.module.module_private_call_summaries = self
            .imported_functions_by_name
            .values()
            .filter_map(|contract| match &contract.target {
                crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget::ModulePrivate {
                    identity,
                    ..
                } => Some((identity.clone(), contract.summary.clone())),
                _ => None,
            })
            .collect();
        self.module.generated_call_summaries = self
            .imported_functions_by_name
            .values()
            .filter_map(|contract| match &contract.target {
                crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget::Generated {
                    identity,
                    ..
                } => Some((identity.clone(), contract.summary.clone())),
                _ => None,
            })
            .collect();

        self.take_closure_bodies(&mut ast);

        // 1. Prepare declarations (functions, structs, choices)
        if let Err(error) = self.prepare_hir_declarations(&ast) {
            return Err(self.lower_error_messages(error));
        }

        // 2. Resolve documentation fragments
        self.resolve_doc_fragments(&ast);

        // 3. Lower AST nodes to HIR expressions/statements
        for node in &ast.nodes {
            if matches!(&node.kind, NodeKind::Function(path, ..) if ast.closures.contains(path)) {
                continue;
            }
            if let Err(error) = self.process_ast_node(&ast.expressions, node) {
                return Err(self.lower_error_messages(error));
            }
        }

        // 5. Project semantic failure facts and join exact function origins.
        if let Err(error) = self.project_function_failure_facts(&ast, span_sources) {
            return Err(self.lower_error_messages(error));
        }

        if let Err(error) = self.assign_function_origins() {
            return Err(self.lower_error_messages(error));
        }

        self.module.side_table = self.side_table;
        // Scalar calls recorded under catch handlers keep their handler routes for the lane
        // installer; block ids are remapped like every other terminator target.
        self.module.catch_protected_calls = std::mem::take(&mut self.catch_protected_calls);
        self.module.catch_handlers = std::mem::take(&mut self.catch_handlers);
        // Construction may remove unused scaffolding blocks. Later passes index blocks by id.
        self.module.compact_block_ids();
        Self::install_ordered_call_inputs(
            &mut self.module,
            &self.imported_functions_by_name,
            &self.type_environment,
            external_packages,
        )?;

        if let Err(error) = self.module.refresh_function_provenance_from_blocks() {
            return Err(error.into());
        }

        // 6. Validate the final HIR module. HIR validation checks executable HIR only; non-HIR
        //    compiler metadata (documentation fragments) is validated separately at the module
        //    compilation boundary.
        if let Err(error) =
            validate_hir_module(&self.module, &self.type_environment, external_packages)
        {
            return Err(error.into());
        }

        #[cfg(feature = "benchmark_counters")]
        record_hir_counters(&self.module);

        Ok(HirLoweringResult {
            hir_module: self.module,
            type_environment: self.type_environment,
            metadata: self.extracted_metadata,
        })
    }

    /// Validate cold authority and retain the declaration of any latent Pending candidate.
    /// This inventory is independent of executable calls and their mutable result channels.
    fn install_ordered_call_inputs(
        module: &mut HirModule,
        contracts: &FxHashMap<PathId, AstImportedFunctionContract>,
        types: &TypeEnvironment,
        external_packages: &ExternalPackageRegistry,
    ) -> Result<(), InfrastructureFailure> {
        let projection = registered_type_projection(types, external_packages);
        for contract in contracts.values() {
            let ordinary = contract.return_contract.ordinary();
            let expected = contract.ordered_descriptor.as_ref();
            let facts = contract.summary.return_alias.facts();
            if expected.is_some()
                || facts.is_some_and(|facts| {
                    facts.success.contains_ordered() || facts.error.contains_ordered()
                })
            {
                CallAllocationAdmission::new_with_ordered(
                    &contract.summary.parameters,
                    facts,
                    Some((
                        ordinary.map(|returns| returns.success().len()),
                        ordinary.is_some_and(|returns| returns.is_fallible())
                            || contract.summary.escapes_builtin_failure,
                    )),
                    expected,
                )?;
            }
            let pending = ordinary.is_some()
                && matches!(
                    contract.summary.return_alias,
                    FunctionReturnAliasSummary::Pending
                );
            if expected.is_none() && !pending {
                continue;
            }
            let signature = if let Some(ty) = contract.function_type_id {
                let Some(TypeDefinition::Function(signature)) = types.get(ty) else {
                    return Err(allocation_error(
                        "ordered callable ABI is not a function type",
                    ));
                };
                Some((ty, signature))
            } else {
                None
            };
            if expected.is_none()
                && !signature.is_some_and(|(_, signature)| {
                    contract
                        .summary
                        .parameters
                        .iter()
                        .zip(signature.parameters.iter())
                        .any(|(parameter, formal)| {
                            parameter.access == PublicCallParameterAccess::Mutable
                                && can_root_ordered_formal(types, formal.type_id)
                        })
                })
            {
                continue;
            }
            let target = match &contract.target {
                SourceFunctionTarget::Imported { origin, .. } => {
                    CallTarget::CrossModule(origin.clone())
                }
                SourceFunctionTarget::ModulePrivate { identity, .. } => {
                    CallTarget::ModulePrivate(identity.clone())
                }
                SourceFunctionTarget::Generated { identity, .. } => {
                    CallTarget::Generated(Box::new(identity.clone()))
                }
                SourceFunctionTarget::Local(_) => {
                    if expected.is_some() {
                        return Err(allocation_error("ordered AST input has no stable provider"));
                    }
                    continue;
                }
            };
            let local = module.ordered_defining_function(&target);
            if let Some(descriptor) = expected {
                if !descriptor.provider.matches_target(&target) {
                    return Err(allocation_error(
                        "ordered AST input belongs to a different stable provider",
                    ));
                }
                let abi = if let Some(id) = local {
                    module.ordered_defining_abi(id)?
                } else if let Some((_, signature)) = signature {
                    OrderedFormalAbi::projected(signature)
                } else {
                    return Err(allocation_error(
                        "ordered AST input has no receiver formal declaration",
                    ));
                };
                if abi.returns != ordinary {
                    return Err(allocation_error(
                        "incompatible ordered AST result declaration layout",
                    ));
                }
                abi.validate_layout(types, &projection, &contract.summary, descriptor)?;
            }
            let descriptor_target = if let Some((ty, _)) = signature.filter(|_| local.is_none()) {
                let descriptor_target = expected.map(|_| target.clone());
                match module.ordered_formal_abis.entry(target) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(ty);
                    }
                    std::collections::hash_map::Entry::Occupied(entry) if *entry.get() == ty => {}
                    std::collections::hash_map::Entry::Occupied(_) => {
                        return Err(allocation_error(
                            "conflicting ordered receiver formal declarations",
                        ));
                    }
                }
                descriptor_target
            } else {
                expected.map(|_| target)
            };
            if let (Some(descriptor), Some(target)) = (expected, descriptor_target) {
                match module.ordered_call_descriptors.entry(target) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(descriptor.clone());
                    }
                    std::collections::hash_map::Entry::Occupied(entry)
                        if Arc::ptr_eq(entry.get(), descriptor) => {}
                    std::collections::hash_map::Entry::Occupied(_) => {
                        return Err(allocation_error("conflicting ordered AST input revisions"));
                    }
                }
            }
        }
        Ok(())
    }

    /// Processes a single AST node and generates corresponding HIR.
    fn process_ast_node(
        &mut self,
        expressions: &ExpressionStore,
        node: &AstNode,
    ) -> Result<(), HirConstructionFailure> {
        self.lower_top_level_node(expressions, node)
    }

    // -------------------------
    //  ID Allocation
    // -------------------------

    allocate_id!(allocate_block_id, next_block_id, BlockId);
    allocate_id!(allocate_function_id, next_function_id, FunctionId);
    allocate_id!(allocate_region_id, next_region_id, RegionId);
    allocate_id!(allocate_local_id, next_local_id, LocalId);
    allocate_id!(allocate_node_id, next_node_id, HirNodeId);
    allocate_id!(allocate_struct_id, next_struct_id, StructId);
    allocate_id!(allocate_field_id, next_field_id, FieldId);
    allocate_id!(allocate_choice_id, next_choice_id, ChoiceId);

    // -------------------------
    //  Module Assembly
    // -------------------------

    /// A block inside the current function inherits its open operand scopes. A function
    /// entry starts with none, even when declared while lowering a closure argument.
    pub(super) fn push_body_block(&mut self, block: HirBlock) {
        if !self.open_call_operand_sites.as_slice().is_empty() {
            self.block_call_operand_sites.insert(
                block.id,
                BlockCallOperandSites {
                    entry: self.open_call_operand_sites.clone(),
                    tail: None,
                },
            );
        }
        self.push_block(block);
    }

    pub(super) fn push_block(&mut self, block: HirBlock) {
        let index = self.module.blocks.len();
        self.block_index_by_id.insert(block.id, index);
        self.module.blocks.push(block);
    }

    pub(super) fn discard_block_call_operand_sites(&mut self, block: BlockId) {
        self.block_call_operand_sites.remove(&block);
    }

    pub(super) fn push_function(&mut self, function: HirFunction) {
        let index = self.module.functions.len();
        self.function_index_by_id.insert(function.id, index);
        self.module.functions.push(function);
    }

    /// Records one scalar call emitted while a catch handler protected the work.
    ///
    /// WHAT: binds the statement to the active handler and the function under lowering.
    ///       Infallible callees record optimistically; the lane installer skips records whose
    ///       callee never escapes and prunes handlers no error edge reaches.
    /// WHY: the installer runs after summary convergence and cannot re-derive protection from
    ///      the HIR alone. Validation treats recorded handler blocks as roots of the recorded
    ///      owner until the installer drains the records.
    pub(super) fn record_catch_protected_call(&mut self, statement: HirNodeId) {
        if let (Some(handler), Some(owner)) = (self.active_catch_handler, self.current_function) {
            self.catch_protected_calls.push(CatchProtectedCall {
                statement,
                handler,
                owner,
            });
        }
    }

    pub(super) fn call_operand_scope_depth(&self) -> usize {
        self.open_call_operand_sites.as_slice().len()
    }

    pub(super) fn open_call_operand_scope(&mut self, site: CallOperandSiteId) {
        self.has_call_operand_stages = true;
        self.open_call_operand_sites.push(site);
    }

    pub(super) fn restore_call_operand_scope_depth(&mut self, depth: usize) {
        self.open_call_operand_sites.truncate(depth);
    }

    pub(super) fn bind_call_operand_dispatch(
        &mut self,
        site: Option<CallOperandSiteId>,
        dispatch: CallOperandDispatch,
    ) -> Result<(), InfrastructureFailure> {
        if let Some(site) = site {
            self.side_table
                .call_operands_mut()
                .set_dispatch(site, dispatch)?;
        }
        Ok(())
    }

    fn call_operand_entry_prefix(&self, block: Option<BlockId>) -> &[CallOperandSiteId] {
        block
            .and_then(|block| self.block_call_operand_sites.get(&block))
            .map_or(&[], |sites| sites.entry.as_slice())
    }

    fn call_operand_tail_prefix(&self, block: BlockId) -> &[CallOperandSiteId] {
        self.block_call_operand_sites
            .get(&block)
            .map_or(&[], BlockCallOperandSites::at_tail)
    }

    pub(super) fn note_emitted_call_operand_statement(
        &mut self,
        block: BlockId,
        statement: &HirStatement,
    ) -> Result<(), InfrastructureFailure> {
        if !self.has_call_operand_stages {
            return Ok(());
        }
        if let Some(stage) = self.side_table.call_operands().at_stage(statement.id) {
            let site = stage.key.site;
            let sites = self.block_call_operand_sites.entry(block).or_default();
            if sites.at_tail().last() != Some(&site) {
                sites.tail_mut().push(site);
            }
            return Ok(());
        }

        if let Some(site) = self
            .side_table
            .call_operands()
            .at_dispatch(CallOperandDispatch::Statement(statement.id))
            && let Some(sites) = self.block_call_operand_sites.get_mut(&block)
        {
            let prefix = sites.at_tail();
            if prefix.last() == Some(&site) {
                let retained = prefix.len() - 1;
                sites.tail_mut().truncate(retained);
            }
        }
        let prefix = self.call_operand_tail_prefix(block);
        if prefix.is_empty() || !statement.kind.has_implicit_failure() {
            return Ok(());
        }

        // Call records capture their handler before buffering. The tail prefix instead follows
        // emission order, including any newly inserted starts ahead of the buffered statement.
        let handler = self
            .catch_protected_calls
            .binary_search_by_key(&statement.id, |record| record.statement)
            .ok()
            .map(|index| self.catch_protected_calls[index].handler.block);
        let exits = leaving_call_operand_sites(prefix, self.call_operand_entry_prefix(handler));
        if !exits.as_slice().is_empty() {
            self.side_table
                .call_operands_mut()
                .note_implicit_failure_exits(statement.id, exits.as_slice())?;
        }
        Ok(())
    }

    fn note_call_operand_terminator_exits(
        &mut self,
        block: BlockId,
        terminator: &HirTerminator,
    ) -> Result<(), InfrastructureFailure> {
        if !self.has_call_operand_stages {
            return Ok(());
        }
        let block_sites = &self.block_call_operand_sites;
        let schedule = self.side_table.call_operands_mut();
        let prefix = block_sites
            .get(&block)
            .map_or(&[][..], BlockCallOperandSites::at_tail);
        let prefix = match prefix.split_last() {
            Some((&last, rest))
                if schedule.at_dispatch(CallOperandDispatch::Terminator(block)) == Some(last) =>
            {
                rest
            }
            _ => prefix,
        };
        if prefix.is_empty() {
            return Ok(());
        }
        let mut record_exits = |successor, target: Option<BlockId>| {
            let target_prefix = target
                .and_then(|target| block_sites.get(&target))
                .map_or(&[][..], |sites| sites.entry.as_slice());
            let exits = leaving_call_operand_sites(prefix, target_prefix);
            if !exits.as_slice().is_empty() {
                schedule.set_exits(
                    CallOperandEdge {
                        source: block,
                        successor,
                    },
                    exits.as_slice(),
                )?;
            }
            Ok(())
        };
        if is_terminal(terminator) {
            record_exits(CallOperandSuccessor::Terminal, None)
        } else {
            try_for_each_call_operand_successor(terminator, |successor, target| {
                record_exits(successor, Some(target))
            })
        }
    }

    pub(super) fn push_struct(
        &mut self,
        hir_struct: crate::compiler_frontend::hir::structs::HirStruct,
    ) {
        self.struct_index_by_id
            .insert(hir_struct.id, self.module.structs.len());
        self.module.structs.push(hir_struct);
    }

    pub(super) fn register_local_in_block(
        &mut self,
        block_id: BlockId,
        local: crate::compiler_frontend::hir::blocks::HirLocal,
    ) -> Result<(), InfrastructureFailure> {
        let block_index = self.block_index_or_error(block_id)?;
        let local_index = self.module.blocks[block_index].locals.len();
        self.local_index_by_id
            .insert(local.id, (block_index, local_index));
        self.module.blocks[block_index].locals.push(local);
        Ok(())
    }

    // -------------------------
    //  Resolution & Queries
    // -------------------------

    pub(super) fn local_type_id_or_error(
        &self,
        local_id: LocalId,
    ) -> Result<TypeId, InfrastructureFailure> {
        let Some((block_index, local_index)) = self.local_index_by_id.get(&local_id).copied()
        else {
            return Err(InfrastructureFailure::hir_transformation(format!(
                "Local {:?} is not registered in HIR blocks",
                local_id
            )));
        };

        Ok(self.module.blocks[block_index].locals[local_index].ty)
    }

    pub(super) fn block_index_or_error(
        &self,
        block_id: BlockId,
    ) -> Result<usize, InfrastructureFailure> {
        let Some(index) = self.block_index_by_id.get(&block_id).copied() else {
            return Err(InfrastructureFailure::hir_transformation(format!(
                "Block {:?} is not registered in HIR module",
                block_id
            )));
        };

        Ok(index)
    }

    pub(super) fn function_index_or_error(
        &self,
        function_id: FunctionId,
    ) -> Result<usize, InfrastructureFailure> {
        let Some(index) = self.function_index_by_id.get(&function_id).copied() else {
            return Err(InfrastructureFailure::hir_transformation(format!(
                "Function {:?} is not registered in HIR module",
                function_id
            )));
        };

        Ok(index)
    }

    pub(super) fn block_by_id_or_error(
        &self,
        block_id: BlockId,
    ) -> Result<&HirBlock, InfrastructureFailure> {
        let index = self.block_index_or_error(block_id)?;
        Ok(&self.module.blocks[index])
    }

    pub(super) fn block_mut_by_id_or_error(
        &mut self,
        block_id: BlockId,
    ) -> Result<&mut HirBlock, InfrastructureFailure> {
        let index = self.block_index_or_error(block_id)?;
        Ok(&mut self.module.blocks[index])
    }

    pub(super) fn function_by_id_or_error(
        &self,
        function_id: FunctionId,
    ) -> Result<&HirFunction, InfrastructureFailure> {
        let index = self.function_index_or_error(function_id)?;
        Ok(&self.module.functions[index])
    }

    pub(super) fn function_mut_by_id_or_error(
        &mut self,
        function_id: FunctionId,
    ) -> Result<&mut HirFunction, InfrastructureFailure> {
        let index = self.function_index_or_error(function_id)?;
        Ok(&mut self.module.functions[index])
    }

    // -------------------------
    //  State Management
    // -------------------------

    pub(crate) fn enter_function(
        &mut self,
        function_id: FunctionId,
    ) -> Result<(), InfrastructureFailure> {
        let entry_block = self.function_by_id_or_error(function_id)?.entry;

        self.current_function = Some(function_id);
        self.locals_by_name.clear();
        self.loop_targets.clear();
        self.open_call_operand_sites.truncate(0);
        self.set_current_block(entry_block)
    }

    pub(crate) fn leave_function(&mut self) {
        self.current_function = None;
        self.current_block = None;
        self.current_region = None;
        self.locals_by_name.clear();
        self.loop_targets.clear();
        self.entry_fragment_vec_local = None;
        self.open_call_operand_sites.truncate(0);
    }

    /// Set the current function aside while a closure it forms is lowered.
    pub(super) fn suspend_function(&mut self) {
        self.suspended_functions.push(SuspendedFunction {
            captures: std::mem::take(&mut self.captures),
            locals_by_name: std::mem::take(&mut self.locals_by_name),
            function: self.current_function.take(),
            block: self.current_block.take(),
            region: self.current_region.take(),
            loop_targets: std::mem::take(&mut self.loop_targets),
            open_call_operand_sites: std::mem::take(&mut self.open_call_operand_sites),
            entry_fragment_vec_local: self.entry_fragment_vec_local.take(),
            active_value_block_target: self.active_value_block_target.take(),
            active_catch_handler: self.active_catch_handler.take(),
        });
    }

    /// Return to the suspended function, yielding what the finished closure captured.
    pub(super) fn resume_function(&mut self) -> Result<Vec<Capture>, InfrastructureFailure> {
        let outer = self.suspended_functions.pop().ok_or_else(|| {
            InfrastructureFailure::hir_transformation(
                "a closure body finished without a suspended function",
            )
        })?;
        self.locals_by_name = outer.locals_by_name;
        self.current_function = outer.function;
        self.current_block = outer.block;
        self.current_region = outer.region;
        self.loop_targets = outer.loop_targets;
        self.open_call_operand_sites = outer.open_call_operand_sites;
        self.entry_fragment_vec_local = outer.entry_fragment_vec_local;
        self.active_value_block_target = outer.active_value_block_target;
        self.active_catch_handler = outer.active_catch_handler;
        Ok(std::mem::replace(&mut self.captures, outer.captures))
    }

    /// The nearest surrounding body's local for a binding that a closure reads.
    pub(super) fn surrounding_local(&self, binding: &PathId) -> Option<LocalId> {
        self.suspended_functions
            .iter()
            .rev()
            .find_map(|outer| outer.locals_by_name.get(binding).copied())
    }

    pub(super) fn with_temporary_local_bindings<T>(
        &mut self,
        bindings: impl IntoIterator<Item = (PathId, LocalId)>,
        f: impl FnOnce(&mut Self) -> Result<T, HirConstructionFailure>,
    ) -> Result<T, HirConstructionFailure> {
        let mut previous_bindings = Vec::new();
        for (path, local_id) in bindings {
            let previous = self.locals_by_name.insert(path, local_id);
            previous_bindings.push((path, previous));
        }

        let result = f(self);

        for (path, previous) in previous_bindings.into_iter().rev() {
            self.locals_by_name.remove(&path);
            if let Some(local_id) = previous {
                self.locals_by_name.insert(path, local_id);
            }
        }

        result
    }

    pub(crate) fn set_current_block(
        &mut self,
        block_id: BlockId,
    ) -> Result<(), InfrastructureFailure> {
        let region = self.block_by_id_or_error(block_id)?.region;
        self.current_block = Some(block_id);
        self.current_region = Some(region);
        Ok(())
    }

    pub(crate) fn current_block_id_or_error(&self) -> Result<BlockId, InfrastructureFailure> {
        let Some(block_id) = self.current_block else {
            return Err(InfrastructureFailure::hir_transformation(
                "No current HIR block is active",
            ));
        };

        Ok(block_id)
    }

    pub(crate) fn current_function_id_or_error(&self) -> Result<FunctionId, InfrastructureFailure> {
        let Some(function_id) = self.current_function else {
            return Err(InfrastructureFailure::hir_transformation(
                "No current HIR function is active",
            ));
        };

        Ok(function_id)
    }

    pub(crate) fn current_region_or_error(&self) -> Result<RegionId, InfrastructureFailure> {
        let Some(region) = self.current_region else {
            return Err(InfrastructureFailure::hir_transformation(
                "No current HIR region is active",
            ));
        };

        Ok(region)
    }

    // -------------------------
    //  Terminator Management
    // -------------------------

    pub(crate) fn set_block_terminator(
        &mut self,
        block_id: BlockId,
        terminator: HirTerminator,
        source_location: &Option<SourceSpan>,
    ) -> Result<(), InfrastructureFailure> {
        let operation_source = match &terminator {
            HirTerminator::Invoke { id, span, .. } => Some((*id, *span)),
            _ => None,
        };
        self.note_call_operand_terminator_exits(block_id, &terminator)?;
        {
            let block = self.block_mut_by_id_or_error(block_id)?;
            if !Self::is_placeholder_terminator(&block.terminator) {
                return Err(InfrastructureFailure::hir_transformation(format!(
                    "Block {} already has an explicit terminator",
                    block_id
                )));
            }

            block.terminator = terminator;
        }

        self.side_table.map_terminator(*source_location, block_id);
        if let Some((id, span)) = operation_source {
            let location = HirLocation::Statement(id);
            self.side_table.map_ast_to_hir(*source_location, location);
            self.side_table.map_hir_source_span(location, span);
        }
        Ok(())
    }

    pub(crate) fn block_has_explicit_terminator(
        &self,
        block_id: BlockId,
    ) -> Result<bool, InfrastructureFailure> {
        let block = self.block_by_id_or_error(block_id)?;
        Ok(!Self::is_placeholder_terminator(&block.terminator))
    }

    fn is_placeholder_terminator(terminator: &HirTerminator) -> bool {
        matches!(terminator, HirTerminator::Uninitialized)
    }

    // -------------------------
    //  Diagnostics Support
    // -------------------------
    pub(super) fn symbol_name_for_diagnostics(&self, symbol: &PathId) -> String {
        self.path_fork
            .component(*symbol)
            .map(|component| self.string_table.resolve(component).to_owned())
            .unwrap_or_else(|| format!("{symbol:?}"))
    }
}

#[cfg(feature = "benchmark_counters")]
fn record_hir_counters(module: &HirModule) {
    if !frontend_counters_active() {
        return;
    }

    add_frontend_counter(FrontendCounter::HirBlockCount, module.blocks.len());
    add_frontend_counter(FrontendCounter::HirFunctionCount, module.functions.len());

    let statement_count = module
        .blocks
        .iter()
        .map(|block| block.statements.len())
        .sum();
    add_frontend_counter(FrontendCounter::HirStatementCount, statement_count);

    let schedule = module.side_table.call_operands();
    if schedule.is_empty() {
        return;
    }
    let mut counts = [0; 4];
    for (_, site) in schedule.sites() {
        for stage in site.stages() {
            counts[match stage.kind {
                CallOperandStageKind::ProjectedPin => 0,
                CallOperandStageKind::SharedPin => 1,
                CallOperandStageKind::Whole => 2,
                CallOperandStageKind::Value | CallOperandStageKind::FreshMutableValue => 3,
            }] += 1;
        }
    }
    for (counter, count) in [
        FrontendCounter::HirAuthoredProjectedPins,
        FrontendCounter::HirAuthoredSharedPins,
        FrontendCounter::HirAuthoredWholeStarts,
        FrontendCounter::HirAuthoredStagedValues,
    ]
    .into_iter()
    .zip(counts)
    {
        if count != 0 {
            add_frontend_counter(counter, count);
        }
    }
}
