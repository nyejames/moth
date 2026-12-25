//! HIR module container.
//!
//! WHAT: the executable/semantic IR payload produced for one Moth module.
//! WHY: backends consume `HirModule` as the stable frontend output after AST lowering and borrow
//! validation.
//!
//! Type identity lives in the frontend `TypeEnvironment` carried beside the module at the
//! compiled-module boundary. HIR nodes store compact frontend `TypeId`s and do not own a separate
//! semantic type table.
//!
//! Successful warnings are retained in a sibling `DiagnosticBag` on `ModuleSemanticResult`;
//! HIR lowering extracts resolved documentation fragments into `HirLoweringMetadata`, which is
//! assembled into `ModuleCompilerMetadata` on the build-system module payload. `HirModule` carries
//! only executable/semantic HIR state.

use crate::compiler_frontend::analysis::borrow_checker::hir_call_allocation_layout;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeProjectionContext, project_type_id_to_canonical_identity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::definitions::{FunctionTypeDefinition, TypeDefinition};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::{CallTarget, CallbackContractId};
use crate::compiler_frontend::hir::blocks::{HirBlock, HirLocal};
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::failure_facts::HirFunctionFailureFacts;
use crate::compiler_frontend::hir::functions::{
    HirFunction, HirFunctionOrigin, HirFunctionReturnContract,
};
use crate::compiler_frontend::hir::hir_builder::{CatchHandlerRecord, CatchProtectedCall};
use crate::compiler_frontend::hir::hir_side_table::HirSideTable;
use crate::compiler_frontend::hir::ids::{BlockId, FieldId, FunctionId};
use crate::compiler_frontend::hir::regions::HirRegion;
use crate::compiler_frontend::hir::structs::HirStruct;
use crate::compiler_frontend::hir::utils::for_each_terminator_target_mut;
use crate::compiler_frontend::public_call_summary::typed::lane::OrderedDescriptor;
use crate::compiler_frontend::public_call_summary::{PublicCallSummary, allocation_error};
use crate::compiler_frontend::semantic_identity::{
    GeneratedFunctionIdentity, ModulePrivateExecutableIdentity, OriginFunctionId,
};
use crate::compiler_frontend::symbols::path_interner::PathIdRemap;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap};
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use rustc_hash::FxHashMap;
use std::ops::Range;
use std::sync::Arc;

// -------------------------
//  Choice Layout Metadata
// -------------------------

/// Lowering-local choice layout entry.
///
/// The row index in `HirModule::choices` is its `ChoiceId`. `frontend_type_id` identifies the
/// semantic type in the paired `TypeEnvironment`, not a position in the HIR layout table.
#[derive(Debug, Clone)]
pub struct HirChoice {
    /// Trace to the canonical frontend `TypeId` in `TypeEnvironment`.
    /// WHY: validation and backend checks use this to confirm HIR layout entries
    ///      still map back to canonical frontend type identity.
    pub frontend_type_id: TypeId,

    /// Fields present in every variant, with the same identities used by place projections.
    pub common_fields: Vec<HirChoiceCommonField>,
    pub variants: Vec<HirChoiceVariant>,
}

#[derive(Debug, Clone)]
pub struct HirChoiceCommonField {
    pub id: FieldId,
    pub name: StringId,
    pub ty: TypeId,
}

#[derive(Debug, Clone)]
pub struct HirChoiceVariant {
    /// The interned variant name from the frontend `TypeEnvironment`.
    /// WHY: reserved for diagnostic rendering and not read outside tests.
    #[allow(dead_code)]
    pub name: StringId,
    pub fields: Vec<HirChoiceField>,
}

#[derive(Debug, Clone)]
pub struct HirChoiceField {
    pub name: StringId,
    pub ty: TypeId,
}

// -------------------------
//  HIR Module Container
// -------------------------

/// What a closure effect in `HirModule::closure_effects` describes.
#[derive(Debug, Clone)]
pub(crate) struct ClosureEffect {
    pub(crate) body: FunctionId,
    /// The body's parameters that hold the effect's exclusive captures, which come first in it.
    pub(crate) captures: Range<usize>,
}

#[derive(Debug, Clone)]
pub struct HirModule {
    pub expressions: HirExpressionStore,
    /// Only nonlocal source/generated targets lacking an accessible defining signature owner.
    /// Imported producer contracts supply these types in this module's TypeEnvironment.
    pub(crate) call_result_contracts: FxHashMap<CallTarget, HirFunctionReturnContract>,
    pub blocks: Vec<HirBlock>,
    pub functions: Vec<HirFunction>,
    pub structs: Vec<HirStruct>,
    pub choices: Vec<HirChoice>,
    pub side_table: HirSideTable,

    /// Compiler-synthesised entry point for normal roots.
    pub start_function: Option<FunctionId>,
    /// Classification for every function in the module.
    ///
    /// WHY: backends/builders need explicit semantic role tagging to keep
    /// entry/runtime-template behavior stable across lowering passes.
    pub function_origins: FxHashMap<FunctionId, HirFunctionOrigin>,

    /// Stable origin-to-local-function lookup for directly exported non-generic functions and
    /// receiver methods that lower to local HIR.
    ///
    /// WHAT: records the explicit stable-origin-to-local-function relationship produced while
    /// lowering, excluding private functions and the entry.
    /// WHY: public-interface finalization joins borrow summaries to declaration records through
    /// this side table rather than rendered names, paths or declaration order.
    pub function_ids_by_origin: FxHashMap<OriginFunctionId, FunctionId>,
    pub(crate) function_ids_by_private_origin:
        FxHashMap<ModulePrivateExecutableIdentity, FunctionId>,
    pub(crate) function_ids_by_generated: FxHashMap<GeneratedFunctionIdentity, FunctionId>,
    pub(crate) imported_call_summaries: FxHashMap<OriginFunctionId, PublicCallSummary>,
    /// Contracts of callback parameters and of the closure effects listed in `closure_effects`.
    /// HIR lowering fixes both.
    pub(crate) callback_call_summaries: FxHashMap<CallbackContractId, PublicCallSummary>,
    /// The authored name of each callback parameter.
    pub(crate) callback_names: FxHashMap<CallbackContractId, String>,
    /// Contracts for what a closure's body may do to its exclusive captures.
    ///
    /// WHAT: a call to one of these precedes the call that receives the closure. It passes the
    ///       captures without a callee and exists for analysis alone, so targets emit nothing.
    /// WHY: a receiver only knows its slot. The write belongs to the caller, whose own call
    ///      analysis then handles it like any other write through an argument.
    pub(crate) closure_effects: FxHashMap<CallbackContractId, ClosureEffect>,
    pub(crate) module_private_call_summaries:
        FxHashMap<ModulePrivateExecutableIdentity, PublicCallSummary>,
    pub(crate) generated_call_summaries: FxHashMap<GeneratedFunctionIdentity, PublicCallSummary>,
    pub(crate) ordered_call_descriptors: FxHashMap<CallTarget, Arc<OrderedDescriptor>>,
    /// Stable nonlocal ordered inputs borrow the declaration's type in this module's arena.
    /// Pending declarations may acquire authority without ever having an executable call site.
    pub(crate) ordered_formal_abis: FxHashMap<CallTarget, TypeId>,
    pub(crate) ordered_void_helpers: FxHashMap<GeneratedFunctionIdentity, Arc<()>>,

    /// Region tree
    pub regions: Vec<HirRegion>,

    /// Direct synthetic compile-time interface provenance for every local function.
    ///
    /// WHAT: one immutable read-only provenance fact per local `FunctionId`, including an explicit
    /// empty fact for functions with no synthetic-interface dependencies. The fact is the sorted,
    /// duplicate-free union of all expression provenance lowered from the function body. It is a
    /// read-only fact and does not alter HIR control flow.
    /// WHY: the per-function link-fact lane described in the compiler design overview needs stable,
    /// deterministic direct provenance. HIR validation rejects missing, extra or out-of-range
    /// coverage as `InfrastructureFailure`.
    pub function_provenance: FxHashMap<FunctionId, SyntheticInterfaceProvenance>,

    /// Construction-only provenance grouped by the HIR block that lowered each expression.
    ///
    /// A row keyed with `None` preserves provenance lowered before an active block was selected.
    /// The private failure convergence owner finalizes the retained function facts and then
    /// releases this projection, so it is never part of the published executable.
    pub(crate) function_provenance_by_block:
        FxHashMap<(FunctionId, Option<BlockId>), SyntheticInterfaceProvenance>,

    /// Whether the construction block projection has owned the per-function aggregate facts.
    ///
    /// WHAT: set the first time HIR construction supplied block rows and `function_provenance`
    ///       was rebuilt from them.
    /// WHY: an empty projection is ambiguous. When it is construction-owned, finalization must
    ///      rebuild the aggregate to explicit empty facts for every retained function even after
    ///      catch pruning removed the last block row; a directly constructed module that never
    ///      used the projection keeps facts assigned outside it.
    pub(crate) function_provenance_projection_used: bool,

    /// Direct unhandled failure producers and source boundary for every local function.
    /// Summary convergence consumes this read-only projection rather than AST or CFG rescans.
    pub(crate) function_failure_facts: FxHashMap<FunctionId, HirFunctionFailureFacts>,

    /// Scalar calls lowered inside catch-protected work.
    ///
    /// WHAT: each record binds one `Call` statement id to the catch handler that owned the
    ///       failure edge at lowering time. Records cover infallible callees optimistically;
    ///       the private-lane installer skips those whose callee never escapes.
    /// WHY: the installer runs after summary convergence and cannot re-derive protection from
    ///      the HIR alone, so lowering records the route once and the installer acts on it.
    pub(crate) catch_protected_calls: Vec<CatchProtectedCall>,
    /// Every lowered catch handler, including handlers with no protected calls.
    pub(crate) catch_handlers: Vec<CatchHandlerRecord>,
}

enum OrderedFormalParameters<'a> {
    Projected(&'a FunctionTypeDefinition),
    Local(&'a HirFunction, &'a [HirLocal]),
}

/// Borrowed declaration-side view; executable actuals and inferred channels are not ABI owners.
pub(crate) struct OrderedFormalAbi<'a> {
    parameters: OrderedFormalParameters<'a>,
    pub(crate) returns: Option<&'a CallableReturnShape>,
}

impl<'a> OrderedFormalAbi<'a> {
    pub(crate) fn projected(signature: &'a FunctionTypeDefinition) -> Self {
        Self {
            parameters: OrderedFormalParameters::Projected(signature),
            returns: signature.return_contract.ordinary(),
        }
    }

    pub(crate) fn parameter_count(&self) -> usize {
        match self.parameters {
            OrderedFormalParameters::Projected(signature) => signature.parameters.len(),
            OrderedFormalParameters::Local(function, _) => function.params.len(),
        }
    }

    pub(crate) fn parameter(&self, index: usize) -> Option<TypeId> {
        match self.parameters {
            OrderedFormalParameters::Projected(signature) => {
                Some(signature.parameters.get(index)?.type_id)
            }
            OrderedFormalParameters::Local(function, locals) => {
                let parameter = *function.params.get(index)?;
                locals
                    .get(index)
                    .filter(|local| local.id == parameter)
                    .or_else(|| locals.iter().find(|local| local.id == parameter))
                    .map(|local| local.ty)
            }
        }
    }

    pub(crate) fn outcomes(&self) -> (Option<usize>, bool) {
        (
            self.returns.map(|returns| returns.success().len()),
            self.returns.is_some_and(CallableReturnShape::is_fallible),
        )
    }

    pub(crate) fn validate_layout(
        &self,
        types: &TypeEnvironment,
        projection: &CanonicalTypeProjectionContext<'_>,
        summary: &PublicCallSummary,
        descriptor: &OrderedDescriptor,
    ) -> Result<(), InfrastructureFailure> {
        if self.parameter_count() != summary.parameters.len() {
            return Err(allocation_error(
                "incompatible ordered parameter declaration arity",
            ));
        }
        let layout = hir_call_allocation_layout(
            types,
            self.parameter_count(),
            |index| self.parameter(index),
            self.returns,
            |ty| project_type_id_to_canonical_identity(ty, types, projection).ok(),
        );
        descriptor.validate_ordered_layout(&layout)
    }
}

/// Maps pre-compaction block IDs to the retained dense layout.
#[derive(Debug, Default)]
pub(crate) struct BlockIdRemap {
    // A dense layout needs no map, but its count still excludes any pruned suffix.
    retained_count: usize,
    before_to_after: FxHashMap<BlockId, BlockId>,
}

impl BlockIdRemap {
    pub(crate) fn get(&self, before: BlockId) -> Option<BlockId> {
        if self.before_to_after.is_empty() {
            ((before.0 as usize) < self.retained_count).then_some(before)
        } else {
            self.before_to_after.get(&before).copied()
        }
    }

    /// Whether any retained block changed ID. Pruning a suffix need not renumber blocks.
    pub(crate) fn renumbered(&self) -> bool {
        !self.before_to_after.is_empty()
    }
}

impl HirModule {
    /// Whether a call only describes a closure's writes to its captures.
    pub(crate) fn is_closure_effect(&self, target: &CallTarget) -> bool {
        matches!(target, CallTarget::Callback(contract) if self.closure_effects.contains_key(contract))
    }

    pub fn new() -> Self {
        Self {
            call_result_contracts: FxHashMap::default(),
            expressions: HirExpressionStore::default(),
            blocks: vec![],
            functions: vec![],
            structs: vec![],
            choices: vec![],
            side_table: HirSideTable::default(),
            start_function: None,
            function_origins: FxHashMap::default(),
            function_ids_by_origin: FxHashMap::default(),
            function_ids_by_private_origin: FxHashMap::default(),
            function_ids_by_generated: FxHashMap::default(),
            imported_call_summaries: FxHashMap::default(),
            callback_call_summaries: FxHashMap::default(),
            callback_names: FxHashMap::default(),
            closure_effects: FxHashMap::default(),
            module_private_call_summaries: FxHashMap::default(),
            generated_call_summaries: FxHashMap::default(),
            ordered_call_descriptors: FxHashMap::default(),
            ordered_formal_abis: FxHashMap::default(),
            ordered_void_helpers: FxHashMap::default(),
            regions: vec![],
            function_provenance: FxHashMap::default(),
            function_provenance_by_block: FxHashMap::default(),
            function_provenance_projection_used: false,
            function_failure_facts: FxHashMap::default(),
            catch_protected_calls: vec![],
            catch_handlers: vec![],
        }
    }

    pub(crate) fn ordered_defining_abi(
        &self,
        id: FunctionId,
    ) -> Result<OrderedFormalAbi<'_>, InfrastructureFailure> {
        let function = self
            .functions
            .get(id.0 as usize)
            .filter(|function| function.id == id)
            .or_else(|| self.functions.iter().find(|function| function.id == id))
            .ok_or_else(|| allocation_error("ordered defining declaration is unavailable"))?;
        let entry = self
            .block(function.entry)
            .ok_or_else(|| allocation_error("ordered defining entry block is unavailable"))?;
        Ok(OrderedFormalAbi {
            parameters: OrderedFormalParameters::Local(function, &entry.locals),
            returns: function.return_contract.ordinary(),
        })
    }

    pub(super) fn ordered_defining_function(&self, target: &CallTarget) -> Option<FunctionId> {
        match target {
            CallTarget::Local(id) => Some(*id),
            CallTarget::CrossModule(origin) => self.function_ids_by_origin.get(origin).copied(),
            CallTarget::ModulePrivate(origin) => {
                self.function_ids_by_private_origin.get(origin).copied()
            }
            CallTarget::Generated(identity) => self
                .function_ids_by_generated
                .get(identity.as_ref())
                .copied(),
            CallTarget::External(_) | CallTarget::Callback(_) => None,
        }
    }

    pub(crate) fn ordered_formal_abi<'a>(
        &'a self,
        target: &CallTarget,
        types: &'a TypeEnvironment,
    ) -> Result<OrderedFormalAbi<'a>, InfrastructureFailure> {
        if let Some(function) = self.ordered_defining_function(target) {
            return self.ordered_defining_abi(function);
        }
        let signature = self
            .ordered_formal_abis
            .get(target)
            .and_then(|&ty| types.get(ty));
        let Some(TypeDefinition::Function(signature)) = signature else {
            return Err(allocation_error(
                "ordered receiver formal declaration is unavailable",
            ));
        };
        Ok(OrderedFormalAbi::projected(signature))
    }

    pub(crate) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.side_table.remap_path_ids(remap);
    }

    /// Rebuild function provenance from retained HIR construction blocks.
    ///
    /// WHAT: recomputes one fact per function as the union of the surviving block rows and reports
    ///       whether the aggregate changed.
    /// WHY: block pruning can remove the last row of a projection that still owns the aggregate,
    ///      so a construction-produced empty projection must settle to explicit empty facts for
    ///      every retained function instead of leaving the pre-pruning aggregate in place. Directly
    ///      constructed modules that never used the projection keep their own facts.
    pub(crate) fn refresh_function_provenance_from_blocks(
        &mut self,
    ) -> Result<bool, InfrastructureFailure> {
        if self.function_provenance_by_block.is_empty() && !self.function_provenance_projection_used
        {
            return Ok(false);
        }
        self.function_provenance_projection_used = true;
        let mut provenance_by_function = self
            .functions
            .iter()
            .map(|function| (function.id, SyntheticInterfaceProvenance::empty()))
            .collect::<FxHashMap<_, _>>();
        for ((function_id, _), provenance) in &self.function_provenance_by_block {
            let Some(function_provenance) = provenance_by_function.get_mut(function_id) else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::HirConstruction,
                    format!("HIR block provenance references unknown function {function_id:?}"),
                ));
            };
            function_provenance.merge(provenance);
        }
        let changed = self.function_provenance != provenance_by_function;
        self.function_provenance = provenance_by_function;
        Ok(changed)
    }

    /// Rebuild final function provenance from retained HIR construction blocks.
    ///
    /// WHAT: rebuilds the aggregate, then replaces the construction-only projection with a fresh
    ///       empty map.
    /// WHY: construction is complete and the projection has no later reader, so dropping the map
    ///      releases its backing allocation instead of retaining capacity for rows that can never
    ///      be added again.
    pub(crate) fn finalize_function_provenance_after_rewrites(
        &mut self,
    ) -> Result<bool, InfrastructureFailure> {
        let changed = self.refresh_function_provenance_from_blocks()?;
        self.function_provenance_by_block = FxHashMap::default();
        Ok(changed)
    }

    /// Renumber blocks so `blocks[index].id == BlockId(index)` and return the retained mapping.
    ///
    /// HIR construction removes unused scaffolding blocks after other blocks already exist,
    /// which leaves gaps. The builder calls this once construction is done, before validation.
    pub(crate) fn compact_block_ids(&mut self) -> BlockIdRemap {
        let retained_count = self.blocks.len();
        if self
            .blocks
            .iter()
            .enumerate()
            .all(|(index, block)| block.id == BlockId(index as u32))
        {
            return BlockIdRemap {
                retained_count,
                before_to_after: FxHashMap::default(),
            };
        }

        let remap = self
            .blocks
            .iter()
            .enumerate()
            .map(|(index, block)| (block.id, BlockId(index as u32)))
            .collect::<FxHashMap<_, _>>();
        for block in &mut self.blocks {
            block.id = remap[&block.id];
            // Removed blocks have no incoming edges. Any unknown target is left for validation.
            for_each_terminator_target_mut(&mut block.terminator, |target| {
                *target = remap.get(target).copied().unwrap_or(*target);
            });
        }
        for function in &mut self.functions {
            function.entry = remap
                .get(&function.entry)
                .copied()
                .unwrap_or(function.entry);
        }
        for record in &mut self.catch_protected_calls {
            record.handler.block = remap
                .get(&record.handler.block)
                .copied()
                .unwrap_or(record.handler.block);
        }
        for record in &mut self.catch_handlers {
            record.handler.block = remap
                .get(&record.handler.block)
                .copied()
                .unwrap_or(record.handler.block);
        }
        self.function_provenance_by_block = std::mem::take(&mut self.function_provenance_by_block)
            .into_iter()
            .filter_map(|((function_id, block_id), provenance)| {
                let block_id = match block_id {
                    Some(block_id) => remap.get(&block_id).copied().map(Some)?,
                    None => None,
                };
                Some(((function_id, block_id), provenance))
            })
            .collect();
        self.side_table.remap_block_ids(&remap);
        BlockIdRemap {
            retained_count,
            before_to_after: remap,
        }
    }

    /// Resolve one block through the dense post-construction block-id layout.
    ///
    /// WHAT: an indexed lookup that also proves the stored row owns `block_id`.
    /// WHY: `compact_block_ids` renumbers blocks so `blocks[index].id == BlockId(index)`; every
    ///      post-lane analysis and backend lowering needs that exact mapping, and the identity
    ///      check keeps a stale or detached id from reading a different block.
    pub fn block(&self, block_id: BlockId) -> Option<&HirBlock> {
        self.blocks
            .get(block_id.0 as usize)
            .filter(|block| block.id == block_id)
    }

    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.expressions.remap_string_ids(remap);

        for choice in &mut self.choices {
            for field in &mut choice.common_fields {
                field.name = remap.get(field.name);
            }
            for variant in &mut choice.variants {
                variant.name = remap.get(variant.name);
                for field in &mut variant.fields {
                    field.name = remap.get(field.name);
                }
            }
        }
    }

    pub(crate) fn require_start_function(
        &self,
        owner: &str,
    ) -> Result<FunctionId, InfrastructureFailure> {
        self.start_function.ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::HirConstruction,
                format!("{owner} requires a normal module with a compiler-owned entry"),
            )
        })
    }
}
