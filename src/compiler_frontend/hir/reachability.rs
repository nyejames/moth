//! Backend-neutral HIR reachability analysis.
//!
//! WHAT: records direct CFG and call facts per HIR function, then builds exact unions from roots
//! selected by build-owned link planning.
//! WHY: later phases need one retained view of executable runtime facts without re-scanning HIR,
//! dependency syntax, or inventing target-specific reachability rules.
//!
//! This is intentionally a syntactic HIR analysis. It does not fold constants, eliminate dead
//! branches, inspect borrow facts, or perform backend lowering.
use crate::compiler_frontend::ast::const_values::store::ConstStringPiece;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::execution_constraints::SelectedMethodConsumer;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalFunctionId};
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, HirMapOp};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionOrigin};
use crate::compiler_frontend::hir::hir_side_table::HirLocation;
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirValueId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::numeric::{
    HirFastStoreConversion, HirNumericOp, HirNumericOperands, LoopStepFailureCause,
    NumericFailureMode,
};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::terminators::{
    HirAssertionMessageEvaluation, HirFallibleOperation, HirTerminator,
};
use crate::compiler_frontend::hir::utils::for_each_terminator_target;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap};
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceProvenance,
};

use crate::compiler_frontend::paths::module_resources::ResourceId;
use crate::compiler_frontend::semantic_identity::{
    GeneratedFunctionIdentity, ModulePrivateExecutableIdentity, OriginFunctionId,
};

use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;

pub(in crate::compiler_frontend) fn statement_call_target(
    statement: &HirStatementKind,
) -> Option<&CallTarget> {
    match statement {
        HirStatementKind::Call { target, .. } => Some(target),
        _ => None,
    }
}

/// A terminal call contributes a dependency without contributing an edge to a
/// continuation. Keep call discovery independent of successor enumeration.
pub(in crate::compiler_frontend) fn terminator_call_target(
    terminator: &HirTerminator,
) -> Option<&CallTarget> {
    match terminator {
        HirTerminator::Invoke {
            operation: HirFallibleOperation::Call { target, .. },
            ..
        }
        | HirTerminator::NeverCall { target, .. } => Some(target),
        _ => None,
    }
}

/// The first reachable local function with a direct ProjectContext dependency.
///
/// The function ID and direct provenance remain paired so boundary diagnostics identify the
/// offending declaration without reconstructing provenance from a union of all reachable
/// functions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReachableProjectContextFunction {
    function_id: FunctionId,
    synthetic_interface_provenance: SyntheticInterfaceProvenance,
    declaration_span: Option<SourceSpan>,
}

impl ReachableProjectContextFunction {
    #[cfg(test)]
    pub(crate) fn function_id(&self) -> FunctionId {
        self.function_id
    }

    #[cfg(test)]
    pub(crate) fn synthetic_interface_provenance(&self) -> &SyntheticInterfaceProvenance {
        &self.synthetic_interface_provenance
    }

    pub(crate) fn declaration_span(&self) -> Option<SourceSpan> {
        self.declaration_span
    }
}

/// Reachable HIR surface from the selected root functions.
///
/// WHY: later phases need both the user-code slice and the external package calls that are
/// actually reachable, but ownership of artifact planning stays outside HIR.
#[derive(Clone, Debug, Default)]
pub(crate) struct HirReachability {
    pub(crate) reachable_cross_module_functions: FxHashSet<OriginFunctionId>,
    pub(crate) reachable_module_private_functions: FxHashSet<ModulePrivateExecutableIdentity>,
    pub(crate) reachable_generated_functions: FxHashSet<GeneratedFunctionIdentity>,
    pub(crate) reachable_external_functions: FxHashSet<ExternalFunctionId>,
    pub(crate) reachable_external_calls: Vec<ReachableExternalCall>,
    pub(crate) reachable_map_uses: Vec<ReachableMapUse>,
    pub(crate) reachable_resource_uses: Vec<ReachableResourceUse>,
    pub(crate) reachable_site_root_uses: Vec<ReachableSiteRootUse>,
    pub(crate) reachable_generated_links: Vec<ReachableGeneratedLink>,
    pub(crate) reachable_runtime_casts: Vec<ReachableRuntimeCastUse>,
    pub(crate) reachable_numeric_ops: Vec<ReachableNumericOpUse>,
    pub(crate) reachable_fast_store_conversions: Vec<ReachableFastStoreConversionUse>,
    pub(crate) reachable_loop_step_failures: Vec<ReachableLoopStepFailureUse>,
    pub(crate) reachable_float_statements: Vec<ReachableFloatStatementUse>,
    pub(crate) reachable_assertion_messages: Vec<ReachableAssertionMessageUse>,
    reachable_function_provenance: SyntheticInterfaceProvenance,
    first_project_context_function: Option<ReachableProjectContextFunction>,
    backend_selection: HirBackendSelection,
}

/// Deterministic direct link facts for one base HIR function.
///
/// In addition to the entry block, each row carries the complete direct synthetic-interface
/// provenance retained for its local function. Functions with direct ProjectContext provenance
/// also retain their exact declaration span.
#[derive(Clone, Debug)]
pub(crate) struct HirFunctionLinkFacts {
    pub(crate) function_id: FunctionId,
    entry_block: BlockId,
    pub(crate) synthetic_interface_provenance: SyntheticInterfaceProvenance,
    declaration_span: Option<SourceSpan>,
}

/// Deterministic direct link facts for one reachable block inside a base HIR function.
#[derive(Clone, Debug)]
struct HirBlockLinkFacts {
    block_id: BlockId,
    function_id: FunctionId,
    successor_blocks: Vec<BlockId>,
    direct_facts: HirBlockRuntimeFacts,
}

/// Module-local per-function linking authority produced once after HIR validation.
#[derive(Clone, Debug, Default)]
pub(crate) struct HirModuleLinkFacts {
    functions: Vec<HirFunctionLinkFacts>,
    blocks: Vec<HirBlockLinkFacts>,
    closure_bodies: FxHashSet<FunctionId>,
}

/// Executable catch edges not yet installed in the HIR control flow.
pub(in crate::compiler_frontend) struct PendingCatchEdges<'a> {
    pub(crate) hir: &'a HirModule,
    pub(crate) opens_handler: &'a dyn Fn(&CallTarget) -> bool,
}

/// Closed function/block selection derived by build-owned link planning.
///
/// WHY: selected backend modes consume one coherent value, so callers cannot independently alter
/// function and block sets or detach them from the retained per-function facts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HirBackendSelection {
    functions: FxHashSet<FunctionId>,
    blocks: FxHashSet<BlockId>,
    blocks_by_function: Vec<HirSelectedFunctionBlocks>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HirSelectedFunctionBlocks {
    function_id: FunctionId,
    blocks: Vec<BlockId>,
}

#[derive(Clone, Debug, Default)]
struct HirBlockRuntimeFacts {
    direct_user_calls: Vec<FunctionId>,
    direct_cross_module_calls: Vec<OriginFunctionId>,
    direct_module_private_calls: Vec<ModulePrivateExecutableIdentity>,
    direct_generated_calls: Vec<GeneratedFunctionIdentity>,
    reachable_external_functions: FxHashSet<ExternalFunctionId>,
    reachable_external_calls: Vec<ReachableExternalCall>,
    reachable_map_uses: Vec<ReachableMapUse>,
    reachable_resource_uses: Vec<ReachableResourceUse>,
    reachable_site_root_uses: Vec<ReachableSiteRootUse>,
    reachable_generated_links: Vec<ReachableGeneratedLink>,
    reachable_runtime_casts: Vec<ReachableRuntimeCastUse>,
    reachable_numeric_ops: Vec<ReachableNumericOpUse>,
    reachable_fast_store_conversions: Vec<ReachableFastStoreConversionUse>,
    reachable_loop_step_failures: Vec<ReachableLoopStepFailureUse>,
    reachable_float_statements: Vec<ReachableFloatStatementUse>,
    reachable_assertion_messages: Vec<ReachableAssertionMessageUse>,
}

impl HirModuleLinkFacts {
    fn facts_for(&self, function_id: FunctionId) -> Option<&HirFunctionLinkFacts> {
        self.functions
            .binary_search_by_key(&function_id.0, |facts| facts.function_id.0)
            .ok()
            .map(|index| &self.functions[index])
    }

    fn facts_for_block(&self, block_id: BlockId) -> Option<&HirBlockLinkFacts> {
        self.blocks
            .binary_search_by_key(&block_id.0, |facts| facts.block_id.0)
            .ok()
            .map(|index| &self.blocks[index])
    }

    /// Borrow every retained executable external call in deterministic block and call-site order.
    ///
    /// A link target is the only interned name in these facts. The HIR it came from remaps alike.
    pub(crate) fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        for block in &mut self.blocks {
            for link in &mut block.direct_facts.reachable_generated_links {
                link.target = remap.get(link.target);
            }
        }
    }

    /// Candidate metadata needs all functions' direct demand, without selecting entry roots or
    /// rescanning HIR. Repeated calls remain distinct so their source provenance is preserved.
    pub(crate) fn direct_external_calls(&self) -> impl Iterator<Item = &ReachableExternalCall> {
        self.blocks
            .iter()
            .flat_map(|block| block.direct_facts.reachable_external_calls.iter())
    }

    #[cfg(test)]
    pub(crate) fn local_call_edges(&self) -> impl Iterator<Item = (FunctionId, FunctionId)> + '_ {
        self.blocks.iter().flat_map(|block| {
            block
                .direct_facts
                .direct_user_calls
                .iter()
                .map(|&callee| (block.function_id, callee))
        })
    }

    /// Return owners with executable calls to an updated non-local allocation contract.
    #[cfg(test)]
    pub(crate) fn callers_of(
        &self,
        generated: &FxHashSet<&GeneratedFunctionIdentity>,
        public: &FxHashSet<&OriginFunctionId>,
        private: &FxHashSet<&ModulePrivateExecutableIdentity>,
    ) -> FxHashSet<FunctionId> {
        self.blocks
            .iter()
            .filter_map(|block| {
                let facts = &block.direct_facts;
                (facts
                    .direct_generated_calls
                    .iter()
                    .any(|id| generated.contains(id))
                    || facts
                        .direct_cross_module_calls
                        .iter()
                        .any(|id| public.contains(id))
                    || facts
                        .direct_module_private_calls
                        .iter()
                        .any(|id| private.contains(id)))
                .then_some(block.function_id)
            })
            .collect()
    }

    /// Visit executable generated demands without selecting a build entry. All ordinary
    /// callables can be roots, but a closure body needs an incoming edge from executable code.
    pub(in crate::compiler_frontend) fn for_each_executable_generated_call(
        &self,
        pending: Option<PendingCatchEdges<'_>>,
        mut visit: impl FnMut(&GeneratedFunctionIdentity),
    ) {
        self.for_each_executable_block(pending, |_, facts| {
            for identity in &facts.direct_generated_calls {
                visit(identity);
            }
        });
    }

    /// A nominal demand in recovery belongs to the handler's own executable entry.
    /// The same walk follows latent handler edges and closure formations for both consumers.
    pub(in crate::compiler_frontend) fn for_each_executable_method_consumer(
        &self,
        pending: PendingCatchEdges<'_>,
        mut visit: impl FnMut(SelectedMethodConsumer<(&GeneratedFunctionIdentity, Option<SourceSpan>)>),
    ) {
        let handlers = pending
            .hir
            .catch_handlers
            .iter()
            .filter_map(|record| record.scope.map(|scope| (record.handler.block, scope)))
            .collect::<FxHashMap<_, _>>();
        let hir = pending.hir;
        self.for_each_executable_block(Some(pending), |block, facts| {
            if let Some(&scope) = handlers.get(&block) {
                visit(SelectedMethodConsumer::CatchHandler(scope));
            }
            if !facts.direct_generated_calls.is_empty() {
                let block = hir
                    .block(block)
                    .expect("reachable block belongs to this HIR");
                super::constraint_facts::analysis::visit_call_targets(
                    hir,
                    block,
                    |target, span| {
                        if let CallTarget::Generated(identity) = target {
                            visit(SelectedMethodConsumer::Generated((identity, span)));
                        }
                    },
                );
            }
        });
    }

    fn for_each_executable_block(
        &self,
        pending: Option<PendingCatchEdges<'_>>,
        mut visit: impl FnMut(BlockId, &HirBlockRuntimeFacts),
    ) {
        if pending.is_none() && self.closure_bodies.is_empty() {
            for block in &self.blocks {
                visit(block.block_id, &block.direct_facts);
            }
            return;
        }

        let handlers: FxHashMap<_, _> = pending
            .iter()
            .flat_map(|edges| &edges.hir.catch_protected_calls)
            .map(|record| (record.statement, record.handler.block))
            .collect();
        let mut worklist = self
            .functions
            .iter()
            .filter(|function| !self.closure_bodies.contains(&function.function_id))
            .map(|function| (function.function_id, function.entry_block))
            .collect::<Vec<_>>();
        let mut visited = FxHashSet::default();
        let mut latent_local_calls = FxHashSet::default();

        while let Some((owner, block_id)) = worklist.pop() {
            if !visited.insert(block_id) {
                continue;
            }

            let source_block = pending.as_ref().map(|edges| {
                let block = edges.hir.block(block_id).unwrap_or_else(|| {
                    crate::compiler_bug!(
                        CompilerStage::HirConstruction,
                        "Pending catch reachability reached unknown HIR block {block_id:?}"
                    )
                });
                for statement in &block.statements {
                    if let Some(&handler) = handlers.get(&statement.id)
                        && let Some(target) = statement_call_target(&statement.kind)
                        && (edges.opens_handler)(target)
                    {
                        worklist.push((owner, handler));
                    }
                }
                (edges.hir, block)
            });

            let latent_facts;
            let direct_facts = if let Some(block) = self.facts_for_block(block_id) {
                worklist.extend(block.successor_blocks.iter().map(|&id| (owner, id)));
                &block.direct_facts
            } else if let Some((hir, block)) = source_block {
                // A pending edge can expose a block missing from the retained graph. Use the
                // same collector so its closure operands create the same edges as after install.
                latent_local_calls.clear();
                latent_facts =
                    HirBlockLinkCollector::collect(hir, owner, block, &mut latent_local_calls);
                for_each_terminator_target(&block.terminator, |id| worklist.push((owner, id)));
                &latent_facts
            } else {
                crate::compiler_bug!(
                    CompilerStage::HirConstruction,
                    "Executable generated demand reached missing block link facts for {block_id:?}"
                )
            };

            visit(block_id, direct_facts);
            for &called in &direct_facts.direct_user_calls {
                // Ordinary targets have already been seeded independently.
                if self.closure_bodies.contains(&called) {
                    let function = self.facts_for(called).unwrap_or_else(|| {
                        crate::compiler_bug!(
                            CompilerStage::HirConstruction,
                            "Executable generated demand reached missing closure facts for {called:?}"
                        )
                    });
                    worklist.push((called, function.entry_block));
                }
            }
        }
    }

    /// Return retained non-external targets in block order, without an intermediate call list.
    pub(crate) fn direct_call_targets(&self) -> impl Iterator<Item = CallTarget> + '_ {
        self.direct_call_edges().map(|(_, target)| target)
    }

    /// Retain each executable call's owner so convergence can route changes to exact callers.
    pub(crate) fn direct_call_edges(&self) -> impl Iterator<Item = (FunctionId, CallTarget)> + '_ {
        self.blocks.iter().flat_map(|block| {
            let facts = &block.direct_facts;
            facts
                .direct_user_calls
                .iter()
                .copied()
                .map(CallTarget::Local)
                .chain(
                    facts
                        .direct_cross_module_calls
                        .iter()
                        .cloned()
                        .map(CallTarget::CrossModule),
                )
                .chain(
                    facts
                        .direct_module_private_calls
                        .iter()
                        .cloned()
                        .map(CallTarget::ModulePrivate),
                )
                .chain(
                    facts
                        .direct_generated_calls
                        .iter()
                        .cloned()
                        .map(|identity| CallTarget::Generated(Box::new(identity))),
                )
                .map(move |target| (block.function_id, target))
        })
    }
}

impl HirBackendSelection {
    pub(crate) fn contains_function(&self, function_id: FunctionId) -> bool {
        self.functions.contains(&function_id)
    }

    pub(crate) fn blocks(&self) -> &FxHashSet<BlockId> {
        &self.blocks
    }

    pub(crate) fn functions(&self) -> &FxHashSet<FunctionId> {
        &self.functions
    }

    pub(crate) fn function_count(&self) -> usize {
        self.functions().len()
    }

    pub(crate) fn blocks_for_function(&self, function_id: FunctionId) -> Option<&[BlockId]> {
        self.blocks_by_function
            .iter()
            .find(|selection| selection.function_id == function_id)
            .map(|selection| selection.blocks.as_slice())
    }

    /// Validate that this closed selection belongs to the supplied validated HIR module.
    ///
    /// WHY: physical variants may reuse dense IDs, so backends must reject a selection detached
    /// from its owning module before lowering or host-import planning begins.
    pub(crate) fn validate_for_hir(&self, hir: &HirModule) -> Result<(), InfrastructureFailure> {
        let index = HirReachabilityIndex::new(hir)?;
        let selected_functions = hir
            .functions
            .iter()
            .filter(|function| self.contains_function(function.id))
            .collect::<Vec<_>>();
        if selected_functions.len() != self.function_count() {
            return Err(hir_reachability_error(
                "Backend selection contains an unknown HIR function",
            ));
        }

        let mut assigned_blocks = FxHashSet::default();
        for function in selected_functions {
            let Some(function_blocks) = self.blocks_for_function(function.id) else {
                return Err(hir_reachability_error(format!(
                    "Backend selection has no block assignment for {:?}",
                    function.id
                )));
            };
            let mut actual_blocks = crate::compiler_frontend::hir::utils::collect_reachable_blocks(
                function.entry,
                |block_id, visit| {
                    let block = index.block_by_id.get(&block_id).copied().ok_or_else(|| {
                        hir_reachability_error(format!(
                            "Backend selection could not resolve HIR block {block_id:?}"
                        ))
                    })?;
                    crate::compiler_frontend::hir::utils::for_each_terminator_target(
                        &block.terminator,
                        visit,
                    );
                    Ok::<_, InfrastructureFailure>(())
                },
            )?;
            actual_blocks.sort_by_key(|block_id| block_id.0);
            if actual_blocks != function_blocks {
                return Err(hir_reachability_error(format!(
                    "Backend block selection does not match the CFG for function {:?}",
                    function.id
                )));
            }

            for block_id in function_blocks {
                if !assigned_blocks.insert(*block_id) {
                    return Err(hir_reachability_error(format!(
                        "Backend selection assigns HIR block {block_id:?} more than once"
                    )));
                }

                let block = index.block_by_id[block_id];
                for statement in &block.statements {
                    if let HirStatementKind::Call {
                        target: CallTarget::Local(callee),
                        ..
                    } = &statement.kind
                        && !self.contains_function(*callee)
                    {
                        return Err(hir_reachability_error(format!(
                            "Backend selection omits callee {callee:?} reached from function {:?}",
                            function.id
                        )));
                    }
                }
                if let HirTerminator::Invoke {
                    operation:
                        HirFallibleOperation::Call {
                            target: CallTarget::Local(callee),
                            ..
                        },
                    ..
                }
                | HirTerminator::NeverCall {
                    target: CallTarget::Local(callee),
                    ..
                } = &block.terminator
                    && !self.contains_function(*callee)
                {
                    return Err(hir_reachability_error(format!(
                        "Backend selection omits callee {callee:?} reached from function {:?}",
                        function.id
                    )));
                }
            }
        }

        if assigned_blocks != self.blocks {
            return Err(hir_reachability_error(
                "Backend selection contains an unassigned HIR block",
            ));
        }

        Ok(())
    }
}

/// A reachable map construction or use at the HIR statement or expression that produces it.
///
/// WHY: backend unsupported-feature validation needs to know which map literals and map
///      operations are reachable from entry so it can emit structured diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReachableMapUse {
    pub(crate) kind: ReachableMapUseKind,
    pub(crate) span: Option<SourceSpan>,
}
/// One reachable structural resource anchor and its executable owner.
///
/// WHAT: keeps the module-local `ResourceId`, authored source location and owning HIR function
///       together for one resource use.
/// WHY: resource liveness is selected from executable owners, while the resource table retains
///      only the stable origin behind each dense handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReachableResourceUse {
    pub(crate) resource_id: ResourceId,
    pub(crate) owner: FunctionId,
    pub(crate) span: Option<SourceSpan>,
}

/// One reachable structural site-root anchor and its executable owner.
///
/// WHAT: keeps the authored source location and owning HIR function for one site-root use without
///       inventing a resource identity.
/// WHY: site-root output is liveness-bearing but has no `ResourceId` to enter the resource union.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReachableSiteRootUse {
    pub(crate) owner: FunctionId,
    pub(crate) span: Option<SourceSpan>,
}

/// A reachable link to a generated output. The builder checks each one and supplies its URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReachableGeneratedLink {
    pub(crate) target: StringId,
    pub(crate) span: Option<SourceSpan>,
}

/// A reachable assertion failure message and its HIR evaluation fact.
///
/// WHAT: retains the source location and static/runtime classification selected by HIR lowering.
/// WHY: target validation must reject only reachable runtime message construction without
///      reconstructing assertion semantics from the terminator expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReachableAssertionMessageUse {
    pub(crate) evaluation: HirAssertionMessageEvaluation,
    pub(crate) span: Option<SourceSpan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReachableMapUseKind {
    Literal,
    Operation(HirMapOp),
}

/// A reachable external call at its HIR statement or Invoke terminator.
///
/// WHY: backend validation needs the stable function ID and exact diagnostic location without
///       rescanning HIR after reachability has been selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReachableExternalCall {
    pub(crate) function_id: ExternalFunctionId,
    /// The first operand type of an ordinary statement call, when present.
    pub(crate) first_operand_type: Option<TypeId>,
    pub(crate) generated_collection_call: bool,
    pub(crate) span: Option<SourceSpan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReachableRuntimeCastForm {
    Expression,
    Invoke,
}

/// A reachable compiler-owned builtin runtime cast expression or Invoke operation.
///
/// WHY: some backends (currently HTML-Wasm) cannot lower most runtime casts. Recording the cast
///      site, policy, and HIR form lets backend feature validation reject unsupported casts without
///      re-scanning HIR expressions locally.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReachableRuntimeCastUse {
    pub(crate) span: Option<SourceSpan>,
    pub(crate) policy: BuiltinCastPolicyId,
    pub(crate) form: ReachableRuntimeCastForm,
}

/// Failure delivery retained independently of the exact numeric operation payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReachableNumericDelivery {
    Statement(NumericFailureMode),
    Invoke,
}

/// A reachable compiler-owned checked numeric operation.
///
/// WHY: backends that do not yet implement checked numeric semantics must reject the reachable HIR
///      operation before lowering instead of failing with a backend-internal error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReachableNumericOpUse {
    pub(crate) op: HirNumericOp,
    pub(crate) delivery: ReachableNumericDelivery,
    pub(crate) span: Option<SourceSpan>,
}

/// A reachable fast compound-assignment write-back conversion.
///
/// WHAT: the exact source/target domains and source anchor.
/// WHY: the fast write-back is a distinct statement, not a runtime cast, so backends with narrow
///      or otherwise unsupported domains must reject it explicitly instead of failing inside
///      lowering. Delivery is not retained because it follows from the conversion class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReachableFastStoreConversionUse {
    pub(crate) conversion: HirFastStoreConversion,
    pub(crate) span: Option<SourceSpan>,
}

/// A reachable loop-step failure with its exact failure contract and source anchor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReachableLoopStepFailureUse {
    pub(crate) cause: LoopStepFailureCause,
    pub(crate) delivery: ReachableNumericDelivery,
    pub(crate) span: Option<SourceSpan>,
}

/// A reachable compiler-owned binary-float formatting or validation statement.
///
/// WHY: backend feature validation needs exact delivery and source spans to distinguish
///      supported trap-mode boundary checks from unsupported formatting/recovery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReachableFloatStatementUse {
    pub(crate) kind: ReachableFloatStatementKind,
    pub(crate) delivery: ReachableNumericDelivery,
    pub(crate) span: Option<SourceSpan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReachableFloatStatementKind {
    FormatFloat,
    ValidateFloat,
}

struct HirReachabilityIndex<'hir> {
    hir: &'hir HirModule,
    function_by_id: FxHashMap<FunctionId, &'hir HirFunction>,
    block_by_id: FxHashMap<BlockId, &'hir HirBlock>,
}

struct HirReachabilityContext<'index, 'hir> {
    index: &'index HirReachabilityIndex<'hir>,
    owner_function: FunctionId,
    block_worklist: VecDeque<BlockId>,
    visited_blocks: FxHashSet<BlockId>,
    seen_user_calls: FxHashSet<FunctionId>,
    block_facts: Vec<HirBlockLinkFacts>,
}

struct HirBlockLinkCollector<'hir, 'scratch> {
    hir: &'hir HirModule,
    owner_function: FunctionId,
    seen_user_calls: &'scratch mut FxHashSet<FunctionId>,
    direct_facts: HirBlockRuntimeFacts,
}

/// Record direct CFG and call facts for every function without selecting an entry root.
///
/// Exact source spans are copied from HIR side tables when present. Generated functions and
/// compiler-created declarations carry `None`; no source identity or render table is retained.
pub(crate) fn collect_module_function_link_facts(
    hir: &HirModule,
) -> Result<HirModuleLinkFacts, InfrastructureFailure> {
    let index = HirReachabilityIndex::new(hir)?;
    let mut function_ids = hir
        .functions
        .iter()
        .map(|function| function.id)
        .collect::<Vec<_>>();
    function_ids.sort_by_key(|function_id| function_id.0);

    let mut functions = Vec::with_capacity(function_ids.len());
    let mut blocks = Vec::new();
    let mut closure_bodies = FxHashSet::default();
    for function_id in function_ids {
        let function = index
            .function_by_id
            .get(&function_id)
            .copied()
            .ok_or_else(|| {
                hir_reachability_error(format!(
                    "Unknown HIR function id {function_id:?} reached HIR reachability analysis"
                ))
            })?;
        let synthetic_interface_provenance = hir
            .function_provenance
            .get(&function_id)
            .cloned()
            .ok_or_else(|| {
                hir_reachability_error(format!(
                    "HIR function {function_id:?} is missing a synthetic-interface provenance fact"
                ))
            })?;
        let declaration_span = hir
            .side_table
            .hir_source_span_for_hir(HirLocation::Function(function_id));
        let context = HirReachabilityContext::new(&index, function_id, function.entry);
        let function_block_facts = context.collect()?;
        if matches!(
            hir.function_origins.get(&function_id),
            Some(HirFunctionOrigin::Closure { .. })
        ) {
            closure_bodies.insert(function_id);
        }
        functions.push(HirFunctionLinkFacts {
            function_id,
            entry_block: function.entry,
            synthetic_interface_provenance,
            declaration_span,
        });
        blocks.extend(function_block_facts);
    }

    blocks.sort_by_key(|facts| facts.block_id.0);

    Ok(HirModuleLinkFacts {
        functions,
        blocks,
        closure_bodies,
    })
}

/// Build an exact reachable union from retained per-function facts.
pub(crate) fn collect_reachability_from_function_link_facts(
    function_facts: &HirModuleLinkFacts,
    root_functions: &[FunctionId],
) -> Result<HirReachability, InfrastructureFailure> {
    let mut function_worklist = VecDeque::from(root_functions.to_vec());
    let mut block_worklist = VecDeque::new();
    let mut visited_functions = FxHashSet::default();
    let mut visited_function_order = Vec::new();
    let mut visited_blocks = FxHashSet::default();
    let mut blocks_by_function = FxHashMap::<FunctionId, Vec<BlockId>>::default();
    let mut reachability = HirReachability::default();

    while !function_worklist.is_empty() || !block_worklist.is_empty() {
        while let Some(function_id) = function_worklist.pop_front() {
            if !visited_functions.insert(function_id) {
                continue;
            }

            let Some(function) = function_facts.facts_for(function_id) else {
                return Err(hir_reachability_error(format!(
                    "Function link facts are missing HIR function id {function_id:?}"
                )));
            };
            visited_function_order.push(function_id);
            if reachability.first_project_context_function.is_none()
                && function
                    .synthetic_interface_provenance
                    .contains_class(SyntheticInterfaceClass::ProjectContext)
            {
                reachability.first_project_context_function =
                    Some(ReachableProjectContextFunction {
                        function_id,
                        synthetic_interface_provenance: function
                            .synthetic_interface_provenance
                            .clone(),
                        declaration_span: function.declaration_span,
                    });
            }
            reachability
                .reachable_function_provenance
                .merge(&function.synthetic_interface_provenance);
            block_worklist.push_back(function.entry_block);
        }
        while let Some(block_id) = block_worklist.pop_front() {
            if !visited_blocks.insert(block_id) {
                continue;
            }

            let Some(block) = function_facts.facts_for_block(block_id) else {
                return Err(hir_reachability_error(format!(
                    "Block link facts are missing HIR block id {block_id:?}"
                )));
            };
            if !visited_functions.contains(&block.function_id) {
                return Err(hir_reachability_error(format!(
                    "Block link facts for {block_id:?} were reached before owner {:?}",
                    block.function_id
                )));
            }

            blocks_by_function
                .entry(block.function_id)
                .or_default()
                .push(block_id);
            reachability.merge(&block.direct_facts);

            for called_function in &block.direct_facts.direct_user_calls {
                if !visited_functions.contains(called_function) {
                    function_worklist.push_back(*called_function);
                }
            }
            for successor in &block.successor_blocks {
                if !visited_blocks.contains(successor) {
                    block_worklist.push_back(*successor);
                }
            }
        }
    }

    reachability.backend_selection = HirBackendSelection {
        functions: visited_functions,
        blocks: visited_blocks,
        blocks_by_function: visited_function_order
            .into_iter()
            .map(|function_id| {
                let mut blocks = blocks_by_function.remove(&function_id).unwrap_or_default();
                blocks.sort_by_key(|block_id| block_id.0);
                HirSelectedFunctionBlocks {
                    function_id,
                    blocks,
                }
            })
            .collect(),
    };

    Ok(reachability)
}

impl HirReachability {
    pub(crate) fn backend_selection(&self) -> &HirBackendSelection {
        &self.backend_selection
    }
    /// Test-only provenance union for every local function reached from the selected roots.
    ///
    /// The aggregate verifies that the reachability walk includes helper functions even when they
    /// have no reachable runtime statements.
    #[cfg(test)]
    pub(crate) fn reachable_function_provenance(&self) -> &SyntheticInterfaceProvenance {
        &self.reachable_function_provenance
    }

    /// First reached function whose direct provenance contains ProjectContext.
    pub(crate) fn first_project_context_function(
        &self,
    ) -> Option<&ReachableProjectContextFunction> {
        self.first_project_context_function.as_ref()
    }

    fn merge(&mut self, direct: &HirBlockRuntimeFacts) {
        self.reachable_cross_module_functions
            .extend(direct.direct_cross_module_calls.iter().cloned());
        self.reachable_module_private_functions
            .extend(direct.direct_module_private_calls.iter().cloned());
        self.reachable_generated_functions
            .extend(direct.direct_generated_calls.iter().cloned());
        self.reachable_external_functions
            .extend(direct.reachable_external_functions.iter().copied());
        self.reachable_external_calls
            .extend(direct.reachable_external_calls.iter().cloned());
        self.reachable_map_uses
            .extend(direct.reachable_map_uses.iter().cloned());
        self.reachable_resource_uses
            .extend(direct.reachable_resource_uses.iter().cloned());
        self.reachable_site_root_uses
            .extend(direct.reachable_site_root_uses.iter().cloned());
        self.reachable_generated_links
            .extend_from_slice(&direct.reachable_generated_links);
        self.reachable_runtime_casts
            .extend(direct.reachable_runtime_casts.iter().cloned());
        self.reachable_numeric_ops
            .extend(direct.reachable_numeric_ops.iter().cloned());
        self.reachable_fast_store_conversions
            .extend(direct.reachable_fast_store_conversions.iter().cloned());
        self.reachable_loop_step_failures
            .extend(direct.reachable_loop_step_failures.iter().cloned());
        self.reachable_float_statements
            .extend(direct.reachable_float_statements.iter().cloned());
        self.reachable_assertion_messages
            .extend(direct.reachable_assertion_messages.iter().cloned());
    }
}

impl<'hir> HirReachabilityIndex<'hir> {
    fn new(hir: &'hir HirModule) -> Result<Self, InfrastructureFailure> {
        Ok(Self {
            hir,
            function_by_id: build_function_map(hir)?,
            block_by_id: build_block_map(hir)?,
        })
    }
}

impl<'index, 'hir> HirReachabilityContext<'index, 'hir> {
    fn new(
        index: &'index HirReachabilityIndex<'hir>,
        owner_function: FunctionId,
        entry_block: BlockId,
    ) -> Self {
        let mut block_worklist = VecDeque::new();
        block_worklist.push_back(entry_block);

        Self {
            index,
            owner_function,
            block_worklist,
            visited_blocks: FxHashSet::default(),
            seen_user_calls: FxHashSet::default(),
            block_facts: Vec::new(),
        }
    }

    fn collect(mut self) -> Result<Vec<HirBlockLinkFacts>, InfrastructureFailure> {
        while let Some(block_id) = self.block_worklist.pop_front() {
            self.visit_block(block_id)?;
        }

        Ok(self.block_facts)
    }

    fn visit_block(&mut self, block_id: BlockId) -> Result<(), InfrastructureFailure> {
        if !self.visited_blocks.insert(block_id) {
            return Ok(());
        }

        let Some(block) = self.index.block_by_id.get(&block_id).copied() else {
            return Err(hir_reachability_error(format!(
                "Unknown HIR block id {block_id:?} reached HIR reachability analysis"
            )));
        };

        let direct_facts = HirBlockLinkCollector::collect(
            self.index.hir,
            self.owner_function,
            block,
            &mut self.seen_user_calls,
        );
        let successor_blocks = terminator_successors(&block.terminator)?;
        for &successor in &successor_blocks {
            if !self.visited_blocks.contains(&successor) {
                self.block_worklist.push_back(successor);
            }
        }
        self.block_facts.push(HirBlockLinkFacts {
            block_id,
            function_id: self.owner_function,
            successor_blocks,
            direct_facts,
        });

        Ok(())
    }
}

impl<'hir, 'scratch> HirBlockLinkCollector<'hir, 'scratch> {
    fn collect(
        hir: &'hir HirModule,
        owner_function: FunctionId,
        block: &HirBlock,
        seen_user_calls: &'scratch mut FxHashSet<FunctionId>,
    ) -> HirBlockRuntimeFacts {
        let mut collector = Self {
            hir,
            owner_function,
            seen_user_calls,
            direct_facts: HirBlockRuntimeFacts::default(),
        };
        collector.visit_block_statements(block);
        collector.collect_runtime_feature_uses_from_terminator(block);
        collector.direct_facts
    }

    fn visit_block_statements(&mut self, block: &HirBlock) {
        // Both statement calls and Invoke calls contribute the same stable call facts.
        for statement in &block.statements {
            self.collect_runtime_feature_uses_from_statement(statement);

            if let Some(target) = statement_call_target(&statement.kind) {
                let first_operand_type = match &statement.kind {
                    HirStatementKind::Call { args, .. } => {
                        let expressions = &self.hir.expressions;
                        expressions
                            .values(*args)
                            .first()
                            .map(|id| expressions.expression(*id).ty)
                    }
                    _ => None,
                };
                let generated_collection_call = self
                    .hir
                    .side_table
                    .is_generated_collection_call(statement.id);
                self.collect_call_target(
                    target,
                    statement.span,
                    first_operand_type,
                    generated_collection_call,
                );
            }
        }
    }

    fn collect_call_target(
        &mut self,
        target: &CallTarget,
        span: Option<SourceSpan>,
        first_operand_type: Option<TypeId>,
        generated_collection_call: bool,
    ) {
        match target {
            CallTarget::Local(function_id) => {
                if self.seen_user_calls.insert(*function_id) {
                    self.direct_facts.direct_user_calls.push(*function_id);
                }
            }
            CallTarget::CrossModule(origin) => {
                if !self.direct_facts.direct_cross_module_calls.contains(origin) {
                    self.direct_facts
                        .direct_cross_module_calls
                        .push(origin.clone());
                }
            }
            CallTarget::ModulePrivate(identity) => {
                if !self
                    .direct_facts
                    .direct_module_private_calls
                    .contains(identity)
                {
                    self.direct_facts
                        .direct_module_private_calls
                        .push(identity.clone());
                }
            }
            CallTarget::Generated(identity) => {
                if !self
                    .direct_facts
                    .direct_generated_calls
                    .contains(identity.as_ref())
                {
                    self.direct_facts
                        .direct_generated_calls
                        .push(identity.as_ref().clone());
                }
            }
            // The closure expression that formed the callback keeps its body reachable.
            CallTarget::Callback(_) => {}
            CallTarget::External(function_id) => {
                self.direct_facts
                    .reachable_external_functions
                    .insert(*function_id);
                self.direct_facts
                    .reachable_external_calls
                    .push(ReachableExternalCall {
                        function_id: *function_id,
                        first_operand_type,
                        generated_collection_call,
                        span,
                    });
            }
        }
    }

    fn collect_runtime_feature_uses_from_statement(&mut self, statement: &HirStatement) {
        let span = statement.span;
        let expression_collector = RuntimeFeatureUseCollector::new(self.hir, self.owner_function);

        match &statement.kind {
            HirStatementKind::ReserveCallOperand { .. } => {}
            // Expressions and calls: recurse into sub-expressions only.
            HirStatementKind::Write { target, value } => {
                if let HirWriteTarget::AssignPlace(place) = target {
                    expression_collector.collect_place_indexes(
                        &mut self.direct_facts,
                        *place,
                        span,
                    );
                }
                expression_collector.collect(&mut self.direct_facts, *value, span);
            }
            HirStatementKind::Expr(value) => {
                expression_collector.collect(&mut self.direct_facts, *value, span);
            }

            HirStatementKind::Call { args, .. } => {
                for arg in self.hir.expressions.values(*args) {
                    expression_collector.collect(&mut self.direct_facts, *arg, span);
                }
            }

            HirStatementKind::PushRuntimeFragment { value, .. } => {
                expression_collector.collect(&mut self.direct_facts, *value, span);
            }

            // Map operations: record the use, then recurse into receiver and args.
            HirStatementKind::MapOp {
                op, receiver, args, ..
            } => {
                self.direct_facts.reachable_map_uses.push(ReachableMapUse {
                    kind: ReachableMapUseKind::Operation(*op),
                    span,
                });
                expression_collector.collect(&mut self.direct_facts, *receiver, span);
                for arg in self.hir.expressions.values(*args) {
                    expression_collector.collect(&mut self.direct_facts, *arg, span);
                }
            }

            HirStatementKind::RangeCandidate {
                current, step, end, ..
            } => {
                expression_collector.collect(&mut self.direct_facts, *current, span);
                expression_collector.collect(&mut self.direct_facts, *step, span);
                expression_collector.collect(&mut self.direct_facts, *end, span);
            }

            HirStatementKind::NumericOp {
                op,
                failure_mode,
                operands,
                ..
            } => {
                self.direct_facts
                    .reachable_numeric_ops
                    .push(ReachableNumericOpUse {
                        op: *op,
                        delivery: ReachableNumericDelivery::Statement(*failure_mode),
                        span,
                    });

                match operands {
                    HirNumericOperands::Unary { operand } => {
                        expression_collector.collect(&mut self.direct_facts, *operand, span);
                    }
                    HirNumericOperands::Binary { left, right } => {
                        expression_collector.collect(&mut self.direct_facts, *left, span);
                        expression_collector.collect(&mut self.direct_facts, *right, span);
                    }
                }
            }

            HirStatementKind::FastStoreConversion {
                conversion, source, ..
            } => {
                self.direct_facts.reachable_fast_store_conversions.push(
                    ReachableFastStoreConversionUse {
                        conversion: *conversion,
                        span,
                    },
                );
                expression_collector.collect(&mut self.direct_facts, *source, span);
            }

            HirStatementKind::LoopStepFailure {
                cause, semantics, ..
            } => {
                self.direct_facts
                    .reachable_loop_step_failures
                    .push(ReachableLoopStepFailureUse {
                        cause: *cause,
                        delivery: ReachableNumericDelivery::Statement(
                            NumericFailureMode::range_guard(*semantics),
                        ),
                        span,
                    });
            }

            HirStatementKind::FormatFloat {
                source,
                failure_mode,
                ..
            } => {
                self.direct_facts
                    .reachable_float_statements
                    .push(ReachableFloatStatementUse {
                        kind: ReachableFloatStatementKind::FormatFloat,
                        delivery: ReachableNumericDelivery::Statement(*failure_mode),
                        span,
                    });
                expression_collector.collect(&mut self.direct_facts, *source, span);
            }

            HirStatementKind::ValidateFloat {
                source,
                failure_mode,
                ..
            } => {
                self.direct_facts
                    .reachable_float_statements
                    .push(ReachableFloatStatementUse {
                        kind: ReachableFloatStatementKind::ValidateFloat,
                        delivery: ReachableNumericDelivery::Statement(*failure_mode),
                        span,
                    });
                expression_collector.collect(&mut self.direct_facts, *source, span);
            }
        }
    }

    fn collect_runtime_feature_uses_from_invoke(
        &mut self,
        operation: &HirFallibleOperation,
        span: Option<SourceSpan>,
    ) {
        match operation {
            HirFallibleOperation::Call { .. } => {}
            HirFallibleOperation::MapOp { op, .. } => {
                self.direct_facts.reachable_map_uses.push(ReachableMapUse {
                    kind: ReachableMapUseKind::Operation(*op),
                    span,
                });
            }
            HirFallibleOperation::NumericOp { op, .. } => {
                self.direct_facts
                    .reachable_numeric_ops
                    .push(ReachableNumericOpUse {
                        op: *op,
                        delivery: ReachableNumericDelivery::Invoke,
                        span,
                    });
            }
            HirFallibleOperation::CastOp { policy, .. } => {
                self.direct_facts
                    .reachable_runtime_casts
                    .push(ReachableRuntimeCastUse {
                        span,
                        policy: *policy,
                        form: ReachableRuntimeCastForm::Invoke,
                    });
            }
            HirFallibleOperation::LoopStepFailure { cause } => {
                self.direct_facts
                    .reachable_loop_step_failures
                    .push(ReachableLoopStepFailureUse {
                        cause: *cause,
                        delivery: ReachableNumericDelivery::Invoke,
                        span,
                    });
            }
            HirFallibleOperation::FormatFloat { .. }
            | HirFallibleOperation::ValidateFloat { .. } => {
                let kind = match operation {
                    HirFallibleOperation::FormatFloat { .. } => {
                        ReachableFloatStatementKind::FormatFloat
                    }
                    _ => ReachableFloatStatementKind::ValidateFloat,
                };
                self.direct_facts
                    .reachable_float_statements
                    .push(ReachableFloatStatementUse {
                        kind,
                        delivery: ReachableNumericDelivery::Invoke,
                        span,
                    });
            }
        }
        let collector = RuntimeFeatureUseCollector::new(self.hir, self.owner_function);
        for operand in operation.operands(&self.hir.expressions) {
            collector.collect(&mut self.direct_facts, operand, span);
        }
    }

    fn collect_runtime_feature_uses_from_terminator(&mut self, block: &HirBlock) {
        let fallback_span = self.hir.side_table.terminator_span(block.id).copied();
        if let Some(target) = terminator_call_target(&block.terminator) {
            let span = match &block.terminator {
                HirTerminator::Invoke { span, .. } => span.or(fallback_span),
                _ => fallback_span,
            };
            self.collect_call_target(target, span, None, false);
        }
        let expression_collector = RuntimeFeatureUseCollector::new(self.hir, self.owner_function);

        match &block.terminator {
            // Terminators that carry a sub-expression to inspect.
            HirTerminator::If { condition, .. } => {
                expression_collector.collect(&mut self.direct_facts, *condition, fallback_span);
            }

            HirTerminator::Invoke {
                operation, span, ..
            } => {
                let span = span.or(fallback_span);
                self.collect_runtime_feature_uses_from_invoke(operation, span);
            }

            HirTerminator::Match { scrutinee, arms } => {
                expression_collector.collect(&mut self.direct_facts, *scrutinee, fallback_span);
                for arm in arms {
                    if let Some(value) = arm.pattern.value() {
                        expression_collector.collect(&mut self.direct_facts, value, fallback_span);
                    }
                }
            }

            HirTerminator::Return(values) => {
                for value in self.hir.expressions.values(*values) {
                    expression_collector.collect(&mut self.direct_facts, *value, fallback_span);
                }
            }
            HirTerminator::ReturnError(value) => {
                expression_collector.collect(&mut self.direct_facts, *value, fallback_span);
            }

            HirTerminator::NeverCall { args, .. } => {
                // The terminal site still evaluates its inputs, without a receiving value.
                for value in self.hir.expressions.values(*args) {
                    expression_collector.collect(&mut self.direct_facts, *value, fallback_span);
                }
            }

            // Jump operands transfer locals, not new expression graphs.
            HirTerminator::Jump { .. }
            | HirTerminator::Break { .. }
            | HirTerminator::Continue { .. }
            | HirTerminator::RuntimeFailure { .. }
            | HirTerminator::Uninitialized => {}

            HirTerminator::AssertFailure {
                message,
                message_evaluation,
            } => {
                let span = self
                    .hir
                    .expressions
                    .expression(*message)
                    .span
                    .or(fallback_span);
                self.direct_facts
                    .reachable_assertion_messages
                    .push(ReachableAssertionMessageUse {
                        evaluation: *message_evaluation,
                        span,
                    });
                expression_collector.collect(&mut self.direct_facts, *message, fallback_span);
            }
        }
    }
}

/// One expression still to record, with the span it inherits when it has none of its own.
#[derive(Clone, Copy)]
struct PendingExpression {
    expression_id: HirValueId,
    fallback_span: Option<SourceSpan>,
}

struct RuntimeFeatureUseCollector<'hir> {
    hir: &'hir HirModule,
    owner_function: FunctionId,
}

impl<'hir> RuntimeFeatureUseCollector<'hir> {
    fn new(hir: &'hir HirModule, owner_function: FunctionId) -> Self {
        Self {
            hir,
            owner_function,
        }
    }

    /// Records the runtime facts of `expression_id` and of every expression it evaluates.
    ///
    /// WHY: nested expressions are walked from an explicit work list instead of native recursion,
    /// so expression depth cannot consume the compiler's main-thread stack.
    fn collect(
        &self,
        direct_facts: &mut HirBlockRuntimeFacts,
        expression_id: HirValueId,
        fallback_span: Option<SourceSpan>,
    ) {
        let mut pending = Vec::new();
        let mut next = Some(PendingExpression {
            expression_id,
            fallback_span,
        });
        while let Some(entry) = next.take().or_else(|| pending.pop()) {
            next = self.collect_expression(direct_facts, entry, &mut pending);
        }
    }

    /// Records the facts owned by one expression row and returns its first child to visit next.
    ///
    /// WHY: the other children are queued last-first so `pop` visits them in source order after
    /// the first child's subtree. A chain of single-operand expressions never touches the queue.
    fn collect_expression(
        &self,
        direct_facts: &mut HirBlockRuntimeFacts,
        entry: PendingExpression,
        pending: &mut Vec<PendingExpression>,
    ) -> Option<PendingExpression> {
        let expression = self.hir.expressions.expression(entry.expression_id);
        let expression_span = expression.span.or(entry.fallback_span);

        match &expression.kind {
            // A callback may run wherever it flows, so forming one keeps its body reachable.
            HirExpressionKind::Closure { body, .. } => {
                if !direct_facts.direct_user_calls.contains(body) {
                    direct_facts.direct_user_calls.push(*body);
                }
            }
            HirExpressionKind::MapLiteral(_) => {
                direct_facts.reachable_map_uses.push(ReachableMapUse {
                    kind: ReachableMapUseKind::Literal,
                    span: expression_span,
                });
            }
            HirExpressionKind::Cast { policy, .. } => {
                direct_facts
                    .reachable_runtime_casts
                    .push(ReachableRuntimeCastUse {
                        span: expression_span,
                        policy: *policy,
                        form: ReachableRuntimeCastForm::Expression,
                    });
            }
            HirExpressionKind::StructuralString { pieces } => {
                for piece in self.hir.expressions.string_pieces(*pieces) {
                    match piece {
                        ConstStringPiece::Text(_) => {}
                        ConstStringPiece::Resource(resource_id, _) => {
                            direct_facts
                                .reachable_resource_uses
                                .push(ReachableResourceUse {
                                    resource_id: *resource_id,
                                    owner: self.owner_function,
                                    span: expression_span,
                                });
                        }
                        ConstStringPiece::SiteRoot(_) => {
                            direct_facts
                                .reachable_site_root_uses
                                .push(ReachableSiteRootUse {
                                    owner: self.owner_function,
                                    span: expression_span,
                                });
                        }
                        ConstStringPiece::GeneratedLink(target, _) => direct_facts
                            .reachable_generated_links
                            .push(ReachableGeneratedLink {
                                target: *target,
                                span: expression_span,
                            }),
                    }
                }
            }
            // These kinds record no facts of their own; their children are visited below.
            HirExpressionKind::FixedScalar(_)
            | HirExpressionKind::Bool(_)
            | HirExpressionKind::Char(_)
            | HirExpressionKind::StringLiteral(_)
            | HirExpressionKind::Number(_)
            | HirExpressionKind::Load(_)
            | HirExpressionKind::Copy(_)
            | HirExpressionKind::BinOp { .. }
            | HirExpressionKind::UnaryOp { .. }
            | HirExpressionKind::StructConstruct { .. }
            | HirExpressionKind::Collection(_)
            | HirExpressionKind::Range { .. }
            | HirExpressionKind::VariantConstruct { .. }
            | HirExpressionKind::OptionPayloadGet { .. } => {}
        }

        self.hir.expressions.push_child_values_in_source_order(
            entry.expression_id,
            pending,
            |child| PendingExpression {
                expression_id: child,
                fallback_span: expression_span,
            },
        )
    }

    /// Visits the index expressions a place evaluates.
    ///
    /// WHY: a write target has no value row of its own, but `a[i] = v` still evaluates `i`.
    fn collect_place_indexes(
        &self,
        direct_facts: &mut HirBlockRuntimeFacts,
        place: HirPlace,
        fallback_span: Option<SourceSpan>,
    ) {
        for index in self.hir.expressions.place_index_values(place) {
            self.collect(direct_facts, index, fallback_span);
        }
    }
}

fn terminator_successors(
    terminator: &HirTerminator,
) -> Result<Vec<BlockId>, InfrastructureFailure> {
    let successors = match terminator {
        HirTerminator::Jump { target, .. } => vec![*target],
        HirTerminator::If {
            then_block,
            else_block,
            ..
        } => vec![*then_block, *else_block],
        HirTerminator::Invoke {
            success, failure, ..
        } => vec![*success, *failure],
        HirTerminator::Match { arms, .. } => arms.iter().map(|arm| arm.body).collect(),
        HirTerminator::Break { target } | HirTerminator::Continue { target } => vec![*target],
        HirTerminator::Return(_)
        | HirTerminator::ReturnError(_)
        | HirTerminator::NeverCall { .. }
        | HirTerminator::RuntimeFailure { .. }
        | HirTerminator::AssertFailure { .. } => Vec::new(),
        HirTerminator::Uninitialized => {
            return Err(hir_reachability_error(
                "Uninitialized HIR terminator reached HIR reachability analysis",
            ));
        }
    };

    Ok(successors)
}

fn build_function_map(
    hir: &HirModule,
) -> Result<FxHashMap<FunctionId, &HirFunction>, InfrastructureFailure> {
    let mut function_by_id = FxHashMap::default();

    for function in &hir.functions {
        if function_by_id.insert(function.id, function).is_some() {
            return Err(hir_reachability_error(format!(
                "Duplicate HIR function id {:?} reached HIR reachability analysis",
                function.id
            )));
        }
    }

    Ok(function_by_id)
}

fn build_block_map(
    hir: &HirModule,
) -> Result<FxHashMap<BlockId, &HirBlock>, InfrastructureFailure> {
    let mut block_by_id = FxHashMap::default();

    for block in &hir.blocks {
        if block_by_id.insert(block.id, block).is_some() {
            return Err(hir_reachability_error(format!(
                "Duplicate HIR block id {:?} reached HIR reachability analysis",
                block.id
            )));
        }
    }

    Ok(block_by_id)
}

fn hir_reachability_error(message: impl Into<Box<str>>) -> InfrastructureFailure {
    InfrastructureFailure::hir_transformation(message)
}
