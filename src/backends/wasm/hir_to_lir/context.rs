//! Lowering contexts shared across module/function lowering stages.

use crate::backends::wasm::lir::function::{WasmLirBlock, WasmLirFunction, WasmLirFunctionOrigin};
use crate::backends::wasm::lir::instructions::WasmLirTerminator;
use crate::backends::wasm::lir::module::WasmLirModule;
use crate::backends::wasm::lir::types::{
    WasmAbiType, WasmImportId, WasmLirBlockId, WasmLirFunctionId, WasmLirLocal, WasmLirLocalId,
    WasmLirSignature, WasmLocalRole, WasmStaticDataId,
};
use crate::backends::wasm::request::WasmBackendRequest;
use crate::backends::wasm::runtime::imports::WasmHostFunction;
use crate::compiler_frontend::analysis::borrow_checker::BorrowFacts;
use crate::compiler_frontend::analysis::numeric_proofs::NumericProofs;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::hir_datatypes::{HirTypeClass, classify_hir_type};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, LocalId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::symbols::path_interner::PathTable;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use rustc_hash::FxHashMap;

pub(crate) struct WasmLirLoweringContext<'a> {
    /// Immutable semantic input module.
    pub hir_module: &'a HirModule,
    /// Borrow checker side-table facts (never mutates HIR).
    pub borrow_facts: &'a BorrowFacts,
    /// Proven integer operation/narrowing facts for this exact HIR executable (never mutates HIR).
    /// WHY: proven-safe integer operations lower without redundant runtime predicates while
    ///      statement semantics, domain and signedness stay owned by the immutable HIR.
    pub numeric_proofs: &'a NumericProofs,
    /// Builder/backend request contract for this lowering run.
    pub request: &'a WasmBackendRequest,
    /// String table for resolving interned paths (e.g. host function names).
    pub string_table: &'a StringTable,
    /// Path table for resolving semantic `PathId` names.
    pub path_table: &'a PathTable,
    /// Semantic type environment for type fact queries during lowering.
    pub type_environment: &'a TypeEnvironment,

    /// Incrementally built LIR output module.
    pub lir_module: WasmLirModule,

    /// Stable HIR function id -> LIR function id mapping.
    /// WHY: preserves deterministic cross-references during lowering.
    pub function_map: FxHashMap<FunctionId, WasmLirFunctionId>,
    /// Global UTF-8 interning pool keyed by bytes.
    /// WHY: deduplicates static segments before memory-layout planning.
    pub static_string_pool: FxHashMap<Vec<u8>, WasmStaticDataId>,
    /// Host import registry keyed by semantic host function.
    pub host_imports: FxHashMap<WasmHostFunction, WasmImportId>,
}

impl<'a> WasmLirLoweringContext<'a> {
    pub(crate) fn new(
        hir_module: &'a HirModule,
        borrow_facts: &'a BorrowFacts,
        numeric_proofs: &'a NumericProofs,
        request: &'a WasmBackendRequest,
        string_table: &'a StringTable,
        path_table: &'a PathTable,
        type_environment: &'a TypeEnvironment,
    ) -> Self {
        Self {
            hir_module,
            borrow_facts,
            numeric_proofs,
            request,
            string_table,
            path_table,
            type_environment,
            lir_module: WasmLirModule::default(),
            function_map: FxHashMap::default(),
            static_string_pool: FxHashMap::default(),
            host_imports: FxHashMap::default(),
        }
    }
}

pub(crate) struct WasmFunctionLoweringContext<'a, 'b> {
    /// Shared module-level context/state.
    pub module_context: &'a mut WasmLirLoweringContext<'b>,
    /// Current HIR function being lowered.
    pub hir_function: &'a HirFunction,

    /// Current LIR function under construction.
    pub lir_function: WasmLirFunction,

    /// HIR local -> LIR local mapping for this function.
    pub local_map: FxHashMap<LocalId, WasmLirLocalId>,
    /// Scalar index and UTF-8 byte offset per compiler-owned text iteration capture.
    text_cursors: FxHashMap<LocalId, (WasmLirLocalId, WasmLirLocalId)>,
    /// HIR block -> LIR block mapping for this function.
    pub block_map: FxHashMap<BlockId, WasmLirBlockId>,
    /// Fast index lookup for mutable block access.
    pub block_index_by_id: FxHashMap<BlockId, usize>,
    /// O(1) local type lookup populated during `alloc_local`.
    pub local_type_by_id: FxHashMap<WasmLirLocalId, WasmAbiType>,
    /// Local-id allocator state scoped to this function.
    pub next_local_id: u32,
}

impl<'a, 'b> WasmFunctionLoweringContext<'a, 'b> {
    pub(crate) fn new(
        module_context: &'a mut WasmLirLoweringContext<'b>,
        hir_function: &'a HirFunction,
        id: WasmLirFunctionId,
        debug_name: String,
        origin: WasmLirFunctionOrigin,
        signature: WasmLirSignature,
    ) -> Self {
        Self {
            module_context,
            hir_function,
            lir_function: WasmLirFunction {
                id,
                debug_name,
                origin,
                signature,
                locals: Vec::new(),
                blocks: Vec::new(),
                linkage: crate::backends::wasm::lir::linkage::WasmFunctionLinkage::Internal,
            },
            local_map: FxHashMap::default(),
            text_cursors: FxHashMap::default(),
            block_map: FxHashMap::default(),
            block_index_by_id: FxHashMap::default(),
            local_type_by_id: FxHashMap::default(),
            next_local_id: 0,
        }
    }

    pub(crate) fn alloc_local(
        &mut self,
        name: Option<String>,
        ty: WasmAbiType,
        role: WasmLocalRole,
    ) -> WasmLirLocalId {
        let local_id = WasmLirLocalId(self.next_local_id);
        self.next_local_id += 1;

        self.local_type_by_id.insert(local_id, ty);
        self.lir_function.locals.push(WasmLirLocal {
            id: local_id,
            name,
            ty,
            role,
        });

        local_id
    }

    pub(crate) fn alloc_temp(&mut self, ty: WasmAbiType) -> WasmLirLocalId {
        self.alloc_local(None, ty, WasmLocalRole::Temp)
    }

    pub(crate) fn text_cursor(&mut self, source: LocalId) -> (WasmLirLocalId, WasmLirLocalId) {
        if let Some(cursor) = self.text_cursors.get(&source) {
            return *cursor;
        }
        let cursor = (
            self.alloc_temp(WasmAbiType::I32),
            self.alloc_temp(WasmAbiType::I32),
        );
        self.text_cursors.insert(source, cursor);
        cursor
    }

    pub(crate) fn alloc_block(&mut self, source_block: BlockId) -> WasmLirBlockId {
        // WHAT: pre-allocate every reachable block before lowering statements/terminators.
        // WHY: branch/jump lowering only needs O(1) id lookup and never forward-fills.
        let block_id = WasmLirBlockId(self.lir_function.blocks.len() as u32);
        let index = self.lir_function.blocks.len();

        self.block_map.insert(source_block, block_id);
        self.block_index_by_id.insert(source_block, index);

        self.lir_function.blocks.push(WasmLirBlock {
            id: block_id,
            statements: Vec::new(),
            terminator: WasmLirTerminator::Trap,
        });

        block_id
    }

    pub(crate) fn block_mut(&mut self, source_block: BlockId) -> Option<&mut WasmLirBlock> {
        let index = self.block_index_by_id.get(&source_block).copied()?;
        self.lir_function.blocks.get_mut(index)
    }

    /// Returns true if the given LIR local has handle ABI type.
    /// WHY: handle-sensitive logic (drops, ownership) uses this to filter non-handle locals.
    pub(crate) fn is_handle_local(&self, local_id: WasmLirLocalId) -> bool {
        self.local_type_by_id.get(&local_id).copied() == Some(WasmAbiType::Handle)
    }
}

/// Canonical HIR type -> Wasm ABI type mapping used by all lowering stages.
///
/// The carriers are the Wasm value types that can hold each scalar without loss: 8/16/32-bit
/// integers and `Byte` ride in I32, 64-bit integers in I64, 16/32-bit floats in F32, and 64-bit
/// floats in F64. Every builtin numeric identity is an exact fixed scalar, so the scalar owns its
/// own carrier instead of reading a compilation-boundary width.
pub(crate) fn lower_type_to_abi(
    context: &WasmLirLoweringContext<'_>,
    type_id: TypeId,
) -> WasmAbiType {
    match classify_hir_type(type_id, context.type_environment).unwrap_or_else(|error| {
        crate::compiler_bug!(CompilerStage::BackendLowering, "{}", error.message)
    }) {
        HirTypeClass::Unit => WasmAbiType::Void,
        HirTypeClass::Bool | HirTypeClass::Char => WasmAbiType::I32,
        HirTypeClass::FixedScalar(scalar) => match scalar {
            FixedScalar::I8
            | FixedScalar::I16
            | FixedScalar::I32
            | FixedScalar::U8
            | FixedScalar::U16
            | FixedScalar::U32
            | FixedScalar::Byte => WasmAbiType::I32,
            FixedScalar::I64 | FixedScalar::U64 => WasmAbiType::I64,
            FixedScalar::F16 | FixedScalar::F32 => WasmAbiType::F32,
            FixedScalar::F64 => WasmAbiType::F64,
        },
        HirTypeClass::Number(_) => {
            crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "reachable Number values must be rejected by Wasm feature validation"
            )
        }
        HirTypeClass::Function | HirTypeClass::HeapAllocated => WasmAbiType::Handle,
    }
}
