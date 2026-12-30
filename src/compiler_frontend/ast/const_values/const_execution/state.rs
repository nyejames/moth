//! Live interpreter state and the borrowed service context for const execution.
//!
//! WHAT: owns attempt-local storage, prepared catch bodies, active handlers,
//!       pending frame outcomes and nesting depths, and bundles
//!       the compiler services every operation reads.
//! WHY: one context replaces long positional parameter lists, while resource limits stay in
//!       `ExecutionBudget` and frame bindings stay explicit per function frame. Separating state
//!       from the budget keeps "how much work may this attempt spend" distinct from "what is the
//!       interpreter currently doing".
//! MUST NOT: define instruction semantics, budget limits, value projection or eligibility.

use super::budget::{ExecutionBudget, ScratchVec};
use super::instructions::ConstInstruction;
use super::storage::{LiveBinding, LiveStorage, LiveValue};
use super::values::Materialised;
use super::{ConstFunctionExecutable, ExprId, FxHashMap, PathId, Rc};
use crate::compiler_frontend::ast::const_eval::ConstantFoldError;
use crate::compiler_frontend::ast::const_values::store::{
    ConstMemoryCharge, ConstValueId, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;

/// Interpreted names bound in one function frame or handler body.
///
/// Names designate storage shared across the attempt, but this lookup backing is scratch owned
/// by the frame. Template scopes may clear an entry without deleting its authored path, keeping
/// the hash table insert-only so growth can preflight both backings.
#[derive(Default)]
pub(super) struct FrameBindings {
    names: FxHashMap<PathId, Option<LiveBinding>>,
    active: usize,
    charge: Option<ConstMemoryCharge>,
    // Folded local graphs share retained edges in this invocation, not across calls.
    folded_allocations: FxHashMap<ConstValueId, Materialised>,
    folded_allocation_charge: Option<ConstMemoryCharge>,
}

impl FrameBindings {
    pub(super) fn folded_allocation(&self, definition: ConstValueId) -> Option<Materialised> {
        self.folded_allocations.get(&definition).copied()
    }

    pub(super) fn retain_folded_allocation(
        &mut self,
        definition: ConstValueId,
        allocation: Materialised,
        budget: &mut ExecutionBudget,
    ) -> Result<(), ConstantFoldError> {
        if let Some(entry) = self.folded_allocations.get_mut(&definition) {
            *entry = allocation;
            return Ok(());
        }
        let mut held = self
            .folded_allocation_charge
            .as_ref()
            .map_or(0, ConstMemoryCharge::bytes);
        budget.reserve_table_scratch(&mut self.folded_allocations, &mut held)?;
        if let Some(charge) = &mut self.folded_allocation_charge {
            charge.set_bytes(held);
        } else {
            self.folded_allocation_charge = Some(budget.memory_charge(held));
        }
        self.folded_allocations.insert(definition, allocation);
        Ok(())
    }

    pub(super) fn get(&self, path: &PathId) -> Option<&LiveBinding> {
        self.names.get(path)?.as_ref()
    }

    /// Only live names participate in preparation; cleared overlays still own their table keys.
    pub(super) fn sorted_paths(
        &self,
        budget: &mut ExecutionBudget,
    ) -> Result<ScratchVec<PathId>, ConstantFoldError> {
        let mut paths = ScratchVec::with_capacity(self.active, budget)?;
        for (&path, binding) in &self.names {
            if binding.is_some() {
                paths.push_reserved(path);
            }
        }
        paths.sort_unstable();
        Ok(paths)
    }

    /// Preflight backing before the caller allocates a cell or acquires an alias for the name.
    pub(super) fn prepare(
        &mut self,
        path: PathId,
        budget: &mut ExecutionBudget,
    ) -> Result<PreparedFrameBinding<'_>, ConstantFoldError> {
        if self.names.len() == self.names.capacity() && !self.names.contains_key(&path) {
            let mut held = self.charge.as_ref().map_or(0, ConstMemoryCharge::bytes);
            budget.reserve_table_scratch(&mut self.names, &mut held)?;
            if let Some(charge) = &mut self.charge {
                charge.set_bytes(held);
            } else {
                self.charge = Some(budget.memory_charge(held));
            }
        }
        Ok(PreparedFrameBinding { frame: self, path })
    }

    /// Restore an authored name after a temporary shadow or update an already bound slot.
    pub(super) fn restore(&mut self, path: PathId, binding: Option<LiveBinding>) {
        let entry = self.names.get_mut(&path).expect("previously inserted name");
        debug_assert!(entry.is_some());
        self.active -= usize::from(binding.is_none());
        *entry = binding;
    }
}

/// A name whose publication cannot grow the table or refuse after allocating its live binding.
pub(super) struct PreparedFrameBinding<'a> {
    frame: &'a mut FrameBindings,
    path: PathId,
}

impl PreparedFrameBinding<'_> {
    pub(super) fn install(self, binding: LiveBinding) -> Option<LiveBinding> {
        let names = &mut self.frame.names;
        // At capacity, preparation either grew the table or proved this name already exists.
        let previous = if names.len() == names.capacity() {
            names
                .get_mut(&self.path)
                .expect("prepared name in full frame")
                .replace(binding)
        } else {
            names.insert(self.path, Some(binding)).flatten()
        };
        self.frame.active += usize::from(previous.is_none());
        previous
    }
}

/// Borrowed compiler services required by one const-execution attempt.
///
/// The rewrite entry points build this bundle instead of repeating its field list, and
/// `rewrite_required_const_calls` accepts it so its signature stays stable as the interpreter
/// grows. The caller creates the attempt budget and interpreter state.
pub(crate) struct ConstExecutionServices<'a> {
    pub(crate) builder: &'a mut AstExpressionBuilder,
    pub(crate) constants: &'a mut ConstValueStore,
    pub(crate) executables: &'a FxHashMap<PathId, ConstFunctionExecutable>,
    pub(crate) scope: &'a ScopeContext,
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) types: &'a TypeEnvironment,
    pub(crate) path_fork: &'a PathInternerFork,
}

impl<'services> ConstExecutionServices<'services> {
    /// Borrow these services for one attempt with the caller's budget and state.
    pub(super) fn interpreter<'attempt>(
        &'attempt mut self,
        budget: &'attempt mut ExecutionBudget,
        state: &'attempt mut ExecutionState,
    ) -> ConstInterpreter<'attempt>
    where
        'services: 'attempt,
    {
        ConstInterpreter {
            builder: &mut *self.builder,
            constants: &mut *self.constants,
            executables: self.executables,
            scope: self.scope,
            string_table: &mut *self.string_table,
            types: self.types,
            path_fork: self.path_fork,
            budget,
            state,
        }
    }
}

/// The executor's shared services plus one attempt's resource budget and interpreter state.
///
/// WHAT: the one value threaded through expression evaluation, the frame machine, place handling,
///       rewriting and template folding.
/// WHY: every operation needs the same eight compiler services. Passing them positionally made
///      call sites unreadable and hid which state was frame-local.
pub(super) struct ConstInterpreter<'a> {
    pub(super) builder: &'a mut AstExpressionBuilder,
    pub(super) constants: &'a mut ConstValueStore,
    pub(super) executables: &'a FxHashMap<PathId, ConstFunctionExecutable>,
    pub(super) scope: &'a ScopeContext,
    pub(super) string_table: &'a mut StringTable,
    pub(super) types: &'a TypeEnvironment,
    pub(super) path_fork: &'a PathInternerFork,
    pub(super) budget: &'a mut ExecutionBudget,
    pub(super) state: &'a mut ExecutionState,
}

/// Interpreter control, recovery and frame state for one const-execution attempt.
#[derive(Default)]
pub(super) struct ExecutionState {
    pub(super) storage: LiveStorage,
    /// Prepared catch bodies for the active function frame.
    pub(super) handler_bodies: Option<Rc<FxHashMap<ExprId, Rc<[ConstInstruction]>>>>,
    /// Catch handler currently available to collection failures.
    ///
    /// This is not owned by one collection operation: a larger handled expression installs its
    /// handler while its handled value is evaluated, so nested collection failures can inherit it.
    pub(super) active_handler: ActiveHandler,
    /// Nested selected-handler execution depth.
    pub(super) handler_depth: usize,
    /// Current expression evaluation nesting depth across every running body, bounding native
    /// recursion.
    pub(super) expression_depth: usize,
    /// An outcome from a handler reached through expression evaluation rather than a frame step.
    /// `Recovered` belongs to the protected expression; other outcomes belong to the frame
    /// machine. An empty recovery is still an outcome.
    pub(super) outcome: Option<FrameOutcome>,
    /// Set once an escaping diagnostic has received its call-site labels.
    pub(super) call_chain_attached: bool,
    /// Compact identity of the executable body currently running, if any.
    ///
    /// WHY: a body's donor handle lives in the executables table. Keeping its path here avoids
    ///      cloning an Arc-backed handle on every successful call; diagnostics resolve the handle
    ///      when they need to own it.
    pub(super) current_body: Option<PathId>,
    /// Synthetic-interface provenance accumulated from active control-flow selectors
    /// (conditions, scrutinees, guards, and loop bounds) inside the current body or value block.
    pub(super) selection_provenance: SyntheticInterfaceProvenance,
    /// Dependencies of byte write outcomes that can outlive their value block.
    pub(super) write_provenance: SyntheticInterfaceProvenance,
}

pub(super) enum FrameOutcome {
    Recovered(ScratchVec<LiveValue>),
    Return(ScratchVec<LiveValue>),
    Break,
    Continue,
}
/// The catch handler currently available to fallible collection operations.
///
/// This value is swapped wholesale while an inner operation runs, so a saved copy restores the
/// body and its error binding together.
#[derive(Clone, Default)]
pub(super) struct ActiveHandler {
    /// Body of the handler selected by the nearest enclosing catch.
    pub(super) body: Option<Rc<[ConstInstruction]>>,
    /// Error binding inherited with `body`.
    pub(super) error_binding: Option<PathId>,
}

impl ActiveHandler {
    /// Install a handler for the duration of a protected expression.
    pub(super) fn replace(
        state: &mut ExecutionState,
        body: Option<Rc<[ConstInstruction]>>,
        error_binding: Option<PathId>,
    ) -> Self {
        std::mem::replace(
            &mut state.active_handler,
            ActiveHandler {
                body,
                error_binding,
            },
        )
    }
}
