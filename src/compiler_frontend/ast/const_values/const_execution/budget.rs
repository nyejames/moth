//! Bounded work, allocation and text-growth accounting for const execution.
//!
//! WHAT: owns the per-attempt execution budget and its aggregate module meter.
//! WHY:  the executor, required-call rewriting and bounded template folding must consume the same
//!       allowance without duplicating limit constants or accounting state. Interpreter control
//!       and recovery state lives in `state`, so this type answers only "how much work may this
//!       attempt still spend".

use super::values::{hard_limit_error, limit_error};
use super::{
    ConstExecutionMeter, ConstStringValue, ConstValueId, ConstValuePayload, ConstValueStore,
    PathId, Rc, SourceSpan, TemplateOutputLimits, TemplateOutputMeter, TemplateWorkBudget,
};
use crate::compiler_frontend::ast::const_eval::{
    ConstBudgetCategory, ConstBudgetUnit, ConstantFoldError,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstAttemptCounters, ConstMemoryCharge, ConstStringPiece, ConstValue, ConstValueField,
    ConstValueMetadata, StagedDestination, StagedValueBudget,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::folded_template::LocalTemplateSites;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::hash::Hash;
use std::ops::{Deref, DerefMut};

/// Hard structural bound that configured work limits do not raise.
pub(super) const MAX_LOOP_ITERATIONS: usize = 1_000_000;
pub(super) const MAX_CALL_DEPTH: usize = 64;
pub(super) const MAX_EXPRESSION_DEPTH: usize = 256;
pub(super) const MAX_HANDLER_DEPTH: usize = 64;
pub(crate) const MAX_PROJECTION_DEPTH: usize = 256;
pub(super) const MAX_RETAINED_VALUES: usize = 1_000_000;
pub(super) const MAX_TOTAL_RETAINED_VALUES: usize = MAX_RETAINED_VALUES * 8;

pub(super) struct ExecutionBudget {
    /// Shared aggregate accounting owned by the module const-value store.
    pub(super) meter: Rc<RefCell<ConstExecutionMeter>>,
    /// Last operation reached, so a budget refusal still points at the source that spent it.
    pub(super) span: Option<SourceSpan>,
    /// Live cells, aggregate edges and folded value slots retained by this attempt.
    pub(super) retained_values: usize,
    /// Work steps and live bytes for this attempt, shared with template folds and scratch.
    pub(super) attempt: Rc<ConstAttemptCounters>,
    /// The attempt's live arena is discarded at the rewrite boundary. Published values and
    /// their destination backing can outlive it in the module store.
    arena_bytes: usize,
    arena_values: usize,
    /// Contiguous const-value index range charged in this attempt.
    pub(super) charged_values: Option<(usize, usize)>,
    /// Active interpreted function calls with their call sites, outermost first.
    ///
    /// Call depth is a resource bound and the chain labels escaping diagnostics, so it stays with
    /// the budget rather than with control-flow state. A frame keeps only compact body paths;
    /// owned donor handles are resolved when a diagnostic escapes.
    pub(super) call_stack: Vec<ConstCallFrame>,
}

/// Charges eager ordered publication using the enclosing fold's counters.
/// Temporary accounting is refunded unless its completed payload is published.
pub(crate) struct EagerOrderedPublication {
    execution: ExecutionBudget,
    scratch: usize,
    // The caller keeps its prior slots. Only this transaction's reservations roll back.
    initial_slots: usize,
}

impl EagerOrderedPublication {
    pub(crate) fn new(work: &TemplateWorkBudget, span: Option<SourceSpan>) -> Self {
        let execution = ExecutionBudget {
            meter: Rc::clone(&work.meter),
            attempt: Rc::clone(&work.attempt),
            span: span.or(work.span),
            retained_values: 0,
            charged_values: None,
            arena_bytes: 0,
            arena_values: 0,
            call_stack: Vec::new(),
        };
        Self {
            execution,
            scratch: 0,
            initial_slots: 0,
        }
    }

    pub(super) fn within_attempt(execution: &ExecutionBudget, span: Option<SourceSpan>) -> Self {
        let mut transaction = Self::new(&execution.template_work(span), span);
        transaction.initial_slots = execution.retained_values;
        transaction.execution.retained_values = execution.retained_values;
        transaction
    }

    /// Default staging promotes every cloned row, including edges to reused children.
    pub(crate) fn reserve_default_slots(&mut self, edges: usize) -> Result<(), TemplateError> {
        Ok(self
            .execution
            .retain_values(edges.saturating_add(1), self.execution.span)?)
    }

    pub(crate) fn push<T>(&mut self, values: &mut Vec<T>, value: T) -> Result<(), TemplateError> {
        if values.len() == values.capacity() {
            let old = values.capacity();
            let new = (old * 2).max(4);
            let size = std::mem::size_of::<T>();
            self.charge_scratch(new * size)?;
            values.reserve_exact(new - old);
            self.release_scratch(old * size);
        }
        values.push(value);
        Ok(())
    }

    pub(crate) fn reserve_map<K: Eq + Hash, V>(
        &mut self,
        table: &mut FxHashMap<K, V>,
        held: &mut usize,
    ) -> Result<(), TemplateError> {
        let previous = *held;
        self.execution.reserve_table_scratch(table, held)?;
        self.scratch += *held - previous;
        Ok(())
    }

    pub(crate) fn retain_text_value(
        &mut self,
        value: &ConstStringValue,
        strings: &StringTable,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<(), TemplateError> {
        let backing = match value {
            ConstStringValue::Text(_) => 0,
            ConstStringValue::Pieces(pieces) => {
                pieces.capacity() * std::mem::size_of::<ConstStringPiece>()
            }
        };
        self.charge_scratch(
            backing
                .saturating_add(string_bytes(value, strings))
                .saturating_add(provenance.owned_allocation_bytes()),
        )
    }

    pub(super) fn publish(
        mut self,
        constants: &mut ConstValueStore,
        metadata: ConstValueMetadata,
        payload: ConstValuePayload,
    ) -> Result<ConstValueId, TemplateError> {
        let value = constants.insert_budgeted_value(metadata, payload, &mut self)?;
        self.commit();
        Ok(value)
    }

    /// Carry the live backing's charge into a later publication boundary.
    pub(crate) fn into_memory_charge(mut self) -> Option<ConstMemoryCharge> {
        let bytes = std::mem::take(&mut self.scratch);
        (bytes != 0).then(|| self.execution.memory_charge(bytes))
    }

    pub(crate) fn commit(mut self) -> usize {
        // The staging walk has released its row backing and traversal scratch.
        // The remaining charges belong to the promoted payloads.
        self.scratch = 0;
        self.initial_slots = self.execution.retained_values;
        self.initial_slots
    }
}

impl Drop for EagerOrderedPublication {
    fn drop(&mut self) {
        self.execution.release_memory_bytes(self.scratch);
        self.execution
            .release_values(self.execution.retained_values - self.initial_slots);
    }
}

impl StagedValueBudget<TemplateError> for EagerOrderedPublication {
    fn step(&mut self) -> Result<(), TemplateError> {
        Ok(self.execution.step()?)
    }

    fn charge_scratch(&mut self, bytes: usize) -> Result<(), TemplateError> {
        Ok(self.execution.charge_scratch(&mut self.scratch, bytes)?)
    }

    fn release_scratch(&mut self, bytes: usize) {
        self.scratch -= bytes;
        self.execution.release_memory_bytes(bytes);
    }

    fn prepare_destinations(
        &mut self,
        destinations: &mut [StagedDestination<'_>],
    ) -> Result<(), TemplateError> {
        Ok(self.execution.prepare_destinations(destinations)?)
    }
}

/// One active interpreted call: where it is written and which body contains that site.
///
/// WHY: the interpreter resolves the owning body's donor handle from the executables table only
///      when a call chain escapes. Storing the compact path here avoids cloning an Arc-backed
///      handle on every successful call.
pub(super) struct ConstCallFrame {
    /// Authored call site in the caller's source.
    pub(super) span: Option<SourceSpan>,
    /// Body that contains `span`; `None` means consumer-local source.
    pub(super) owner_body: Option<PathId>,
}

/// A call refused by the hard call-depth bound.
///
/// WHY: the budget owns the limit, but only the interpreter can resolve a body's donor identity
///      into the diagnostic's owned handles.
#[derive(Debug)]
pub(super) struct CallDepthRefusal {
    pub(super) span: Option<SourceSpan>,
    pub(super) owner_body: Option<PathId>,
}

const _: () = assert!(
    std::mem::size_of::<ConstCallFrame>() == 12,
    "the call stack is entered on every interpreted call; growing its frame needs a measured reason"
);

impl ExecutionBudget {
    pub(super) fn new(meter: Rc<RefCell<ConstExecutionMeter>>) -> Self {
        Self {
            meter,
            span: None,
            retained_values: 0,
            attempt: Rc::new(ConstAttemptCounters::default()),
            charged_values: None,
            arena_bytes: 0,
            arena_values: 0,
            call_stack: Vec::new(),
        }
    }

    pub(super) fn meter(&self) -> &Rc<RefCell<ConstExecutionMeter>> {
        &self.meter
    }

    pub(super) fn step(&mut self) -> Result<(), ConstantFoldError> {
        let span = self.span;
        self.meter
            .borrow_mut()
            .charge_step(&self.attempt.steps, span)
            .map_err(ConstantFoldError::Budget)
    }

    pub(super) fn retain_values(
        &mut self,
        count: usize,
        span: Option<SourceSpan>,
    ) -> Result<(), ConstantFoldError> {
        let attempt = self.retained_values.saturating_add(count);
        let mut meter = self.meter.borrow_mut();
        let total = meter.retained_values.saturating_add(count);
        Self::check_retained_values(attempt, total, span)?;
        self.retained_values = attempt;
        meter.retained_values = total;
        Ok(())
    }

    fn check_retained_values(
        attempt: usize,
        total: usize,
        span: Option<SourceSpan>,
    ) -> Result<(), ConstantFoldError> {
        if attempt > MAX_RETAINED_VALUES {
            return Err(hard_limit_error(
                span,
                ConstBudgetCategory::Memory,
                ConstBudgetUnit::RetainedValues,
                MAX_RETAINED_VALUES,
            ));
        }
        if total > MAX_TOTAL_RETAINED_VALUES {
            return Err(limit_error(
                span,
                ConstBudgetCategory::Memory,
                ConstBudgetUnit::RetainedValues,
                MAX_TOTAL_RETAINED_VALUES as u64,
                None,
            ));
        }
        Ok(())
    }

    /// Remaining output ceilings for one bounded template fold.
    pub(super) fn template_output_limits(&self, span: Option<SourceSpan>) -> TemplateOutputLimits {
        let meter = self.meter.borrow();
        let attempt_bytes = meter
            .limits
            .max_attempt_memory_bytes
            .saturating_sub(self.retained_memory_bytes());
        let total_bytes = meter
            .limits
            .max_total_memory_bytes
            .saturating_sub(meter.retained_memory_bytes);
        let attempt_pieces = MAX_RETAINED_VALUES.saturating_sub(self.retained_values);
        let total_pieces = MAX_TOTAL_RETAINED_VALUES.saturating_sub(meter.retained_values);
        TemplateOutputLimits {
            max_bytes: attempt_bytes.min(total_bytes),
            byte_limit: if total_bytes < attempt_bytes {
                meter.limits.max_total_memory_bytes
            } else {
                meter.limits.max_attempt_memory_bytes
            },
            max_structural_pieces: attempt_pieces.min(total_pieces),
            piece_limit: if total_pieces < attempt_pieces {
                MAX_TOTAL_RETAINED_VALUES
            } else {
                MAX_RETAINED_VALUES
            },
            span,
            meter: Rc::new(TemplateOutputMeter::default()),
        }
    }

    /// Share this attempt's step meter with one bounded template fold.
    pub(super) fn template_work(&self, span: Option<SourceSpan>) -> TemplateWorkBudget {
        TemplateWorkBudget {
            meter: Rc::clone(self.meter()),
            attempt: Rc::clone(&self.attempt),
            span,
        }
    }

    pub(super) fn retained_memory_bytes(&self) -> usize {
        self.attempt.memory_bytes.get()
    }

    pub(super) fn retain_memory_bytes(
        &mut self,
        bytes: usize,
        span: Option<SourceSpan>,
    ) -> Result<(), ConstantFoldError> {
        Self::retain_attempt_memory(&self.meter, &self.attempt, bytes, span)
    }

    pub(super) fn retain_attempt_memory(
        meter: &Rc<RefCell<ConstExecutionMeter>>,
        counters: &ConstAttemptCounters,
        bytes: usize,
        span: Option<SourceSpan>,
    ) -> Result<(), ConstantFoldError> {
        let mut meter = meter.borrow_mut();
        let attempt = counters.memory_bytes.get().saturating_add(bytes);
        let total = meter.retained_memory_bytes.saturating_add(bytes);
        Self::check_memory_bytes(&meter, attempt, total, span)?;
        counters.memory_bytes.set(attempt);
        meter.retained_memory_bytes = total;
        Ok(())
    }

    pub(super) fn check_text_bytes(
        &self,
        bytes: usize,
        span: Option<SourceSpan>,
    ) -> Result<(), ConstantFoldError> {
        let meter = self.meter.borrow();
        Self::check_memory_bytes(
            &meter,
            self.attempt.memory_bytes.get().saturating_add(bytes),
            meter.retained_memory_bytes.saturating_add(bytes),
            span,
        )
    }

    fn check_memory_bytes(
        meter: &ConstExecutionMeter,
        attempt: usize,
        total: usize,
        span: Option<SourceSpan>,
    ) -> Result<(), ConstantFoldError> {
        if attempt > meter.limits.max_attempt_memory_bytes {
            return Err(limit_error(
                span,
                ConstBudgetCategory::Memory,
                ConstBudgetUnit::Mib,
                meter.limits.max_attempt_memory_bytes as u64,
                Some("const_memory_limit_mb"),
            ));
        }
        if total > meter.limits.max_total_memory_bytes {
            return Err(limit_error(
                span,
                ConstBudgetCategory::Memory,
                ConstBudgetUnit::Mib,
                meter.limits.max_total_memory_bytes as u64,
                Some("const_memory_limit_mb"),
            ));
        }
        Ok(())
    }

    fn add_memory_bytes(&self, meter: &mut ConstExecutionMeter, bytes: usize) {
        self.attempt
            .memory_bytes
            .set(self.retained_memory_bytes() + bytes);
        meter.retained_memory_bytes += bytes;
    }

    /// Check the whole peak before an occurrence copy can allocate or grow its destination.
    pub(super) fn append_checked_occurrence(
        &mut self,
        constants: &mut ConstValueStore,
        string_table: &StringTable,
        (mut bytes, mut slots): (usize, usize),
        source: ConstValueId,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<ConstValueId, ConstantFoldError> {
        let index = constants.value_count();
        let (start, end) = self.charged_values.unwrap_or((index, index));
        debug_assert!(end <= index);
        for pending in end..index {
            let value = constants
                .value_id_at(pending)
                .expect("existing constant row");
            let (row_bytes, row_slots) = value_own_allocation(constants, string_table, value);
            bytes = bytes.saturating_add(row_bytes);
            slots = slots.saturating_add(row_slots);
        }

        let (attempt_credit, total_credit) = constants.next_row_spare_credit(&self.attempt);
        let growth = constants.next_row_growth();
        let retained = bytes.saturating_add(growth.map_or(0, |plan| plan.spare_bytes));
        let peak = retained.saturating_add(growth.map_or(0, |plan| plan.overlap_bytes));
        let attempt_slots = self.retained_values.saturating_add(slots);
        let total_slots = {
            let meter = self.meter.borrow();
            Self::check_memory_bytes(
                &meter,
                (self.retained_memory_bytes() - attempt_credit).saturating_add(peak),
                (meter.retained_memory_bytes - total_credit).saturating_add(peak),
                self.span,
            )?;
            let total_slots = meter.retained_values.saturating_add(slots);
            Self::check_retained_values(attempt_slots, total_slots, self.span)?;
            total_slots
        };

        let value = constants.append_checked_occurrence(source, provenance, growth)?;
        debug_assert_eq!(value.index(), index);
        // Old backing has dropped, and the push already released any reused spare.
        {
            let mut meter = self.meter.borrow_mut();
            self.add_memory_bytes(&mut meter, retained);
            meter.retained_values = total_slots;
        }
        if let Some(growth) = growth {
            constants.track_row_spare(self.memory_charge(growth.spare_bytes));
        }
        self.retained_values = attempt_slots;
        self.charged_values = Some((start, index + 1));
        Ok(value)
    }

    pub(super) fn prepare_destinations(
        &mut self,
        destinations: &mut [StagedDestination<'_>],
    ) -> Result<(), ConstantFoldError> {
        // Each reallocation finishes before the next one starts. Keep old charges in
        // the peak until their backing is replaced or their spare is consumed.
        let mut attempt_credit = 0usize;
        let mut total_credit = 0usize;
        let mut retained = 0usize;
        let mut attempt_peak = 0;
        let mut total_peak = 0;
        let meter = self.meter.borrow();
        let attempt_memory = self.retained_memory_bytes();
        for destination in destinations.iter() {
            if let Some(spare) = destination.previous_spare.as_ref() {
                let reused = spare.bytes() - destination.preserved_spare();
                attempt_credit += reused.min(spare.attempt_bytes(&self.attempt));
                total_credit += reused;
            }
            let geometry = destination.geometry;
            retained = retained.saturating_add(destination.live_bytes);
            if geometry.grows {
                retained = retained.saturating_add(geometry.spare_bytes);
            }
            let overlap = retained.saturating_add(geometry.overlap_bytes);
            attempt_peak =
                attempt_peak.max((attempt_memory - attempt_credit).saturating_add(overlap));
            total_peak = total_peak
                .max((meter.retained_memory_bytes - total_credit).saturating_add(overlap));
        }
        Self::check_memory_bytes(&meter, attempt_peak, total_peak, self.span)?;
        drop(meter);

        // No operation after admission can refuse. Commit only retained backing;
        // the temporary overlap ends within the caller's consecutive reserves.
        for destination in destinations {
            let preserved = destination.preserved_spare();
            if let Some(spare) = destination.previous_spare.as_mut() {
                spare.release_to(preserved);
            }
            let geometry = destination.geometry;
            if geometry.grows {
                *destination.previous_spare =
                    (geometry.spare_bytes != 0).then(|| self.memory_charge(geometry.spare_bytes));
            }
        }
        self.add_memory_bytes(&mut self.meter.borrow_mut(), retained);
        Ok(())
    }

    pub(super) fn memory_charge(&self, charged_bytes: usize) -> ConstMemoryCharge {
        ConstMemoryCharge::new(&self.meter, &self.attempt, charged_bytes)
    }

    pub(super) fn charge_scratch(
        &mut self,
        held: &mut usize,
        bytes: usize,
    ) -> Result<(), ConstantFoldError> {
        if bytes != 0 {
            self.retain_memory_bytes(bytes, self.span)?;
            *held += bytes;
        }
        Ok(())
    }

    pub(super) fn reserve_scratch<T>(
        &mut self,
        buffer: &mut Vec<T>,
        additional: usize,
        held: &mut usize,
    ) -> Result<(), ConstantFoldError> {
        let required = buffer.len().saturating_add(additional);
        if required > buffer.capacity() {
            let target = required.max(buffer.capacity().saturating_mul(2)).max(4);
            *held += self.grow_vec(buffer, target)?;
        }
        Ok(())
    }

    /// The old backing can remain allocated while its replacement is being obtained.
    fn grow_vec<T>(
        &mut self,
        buffer: &mut Vec<T>,
        target: usize,
    ) -> Result<usize, ConstantFoldError> {
        let old = buffer.capacity() * size_of::<T>();
        let new = target.saturating_mul(size_of::<T>());
        self.retain_memory_bytes(new, self.span)?;
        buffer.reserve_exact(target - buffer.len());
        debug_assert_eq!(buffer.capacity(), target);
        self.release_memory_bytes(old);
        Ok(new - old)
    }

    pub(super) fn reserve_arena<T>(
        &mut self,
        buffer: &mut Vec<T>,
        additional: usize,
    ) -> Result<(), ConstantFoldError> {
        let required = buffer.len().saturating_add(additional);
        if required > buffer.capacity() {
            // Constructors know the full initial edge count. Later pushes grow a full buffer.
            let target = if buffer.capacity() == 0 {
                required
            } else {
                required.checked_next_power_of_two().unwrap_or(required)
            };
            self.arena_bytes += self.grow_vec(buffer, target)?;
        }
        Ok(())
    }

    pub(super) fn reserve_arena_table<K: Eq + Hash, V>(
        &mut self,
        table: &mut FxHashMap<K, V>,
    ) -> Result<(), ConstantFoldError> {
        if table.len() == table.capacity() {
            self.arena_bytes += self.grow_table(table)?;
        }
        Ok(())
    }

    pub(super) fn release_arena_bytes(&mut self, bytes: usize) {
        self.arena_bytes -= bytes;
        self.release_memory_bytes(bytes);
    }

    pub(super) fn check_arena_values(&self, values: usize) -> Result<(), ConstantFoldError> {
        Self::check_retained_values(
            self.retained_values.saturating_add(values),
            self.meter.borrow().retained_values.saturating_add(values),
            self.span,
        )
    }

    /// Reserve logical slots across fallible preparation that may itself construct other
    /// arena rows. Completed subsidiary work keeps its backing and its own charges.
    pub(super) fn with_arena_values<T>(
        &mut self,
        count: usize,
        prepare: impl FnOnce(&mut Self) -> Result<T, ConstantFoldError>,
    ) -> Result<T, ConstantFoldError> {
        self.retain_arena_values(count)?;
        let result = prepare(self);
        if result.is_err() {
            self.release_arena_values(count);
        }
        result
    }

    pub(super) fn retain_arena_values(&mut self, values: usize) -> Result<(), ConstantFoldError> {
        self.retain_values(values, self.span)?;
        self.arena_values += values;
        Ok(())
    }

    pub(super) fn release_arena_values(&mut self, values: usize) {
        self.arena_values -= values;
        self.release_values(values);
    }

    /// Preflight the replacement backing of an insert-only Fx table before growing it.
    pub(super) fn reserve_table_scratch<K: Eq + Hash, V>(
        &mut self,
        table: &mut FxHashMap<K, V>,
        held: &mut usize,
    ) -> Result<(), ConstantFoldError> {
        let len = table.len();
        if len == table.capacity() {
            *held += self.grow_table(table)?;
        }
        Ok(())
    }

    #[cold]
    fn grow_table<K: Eq + Hash, V>(
        &mut self,
        table: &mut FxHashMap<K, V>,
    ) -> Result<usize, ConstantFoldError> {
        // std's SwissTable uses 4 and 8 buckets for the first two allocations,
        // then powers of two with a 7/8 load bound. These tables never remove entries.
        let old_capacity = table.capacity();
        let old_buckets = if old_capacity == 0 {
            0
        } else {
            (old_capacity + 1).next_power_of_two()
        };
        let buckets = old_buckets.saturating_mul(2).max(4);
        let entry = std::mem::size_of::<(K, V)>();
        // Include the control bytes, trailing group and alignment, bounding the
        // group at 16 bytes independently of the target's SIMD implementation.
        let bytes = |buckets: usize| {
            if buckets == 0 {
                return 0;
            }
            let align = std::mem::align_of::<(K, V)>().max(16);
            let entries = buckets.saturating_mul(entry);
            let aligned = entries.saturating_add(align - 1) & !(align - 1);
            aligned.saturating_add(buckets).saturating_add(16)
        };
        let new = bytes(buckets);
        self.retain_memory_bytes(new, self.span)?;
        table.reserve(1);
        debug_assert_eq!((table.capacity() + 1).next_power_of_two(), buckets);
        let old_bytes = bytes(old_buckets);
        self.release_memory_bytes(old_bytes);
        Ok(new - old_bytes)
    }

    pub(super) fn with_scratch<T>(
        &mut self,
        run: impl FnOnce(&mut Self, &mut usize) -> Result<T, ConstantFoldError>,
    ) -> Result<T, ConstantFoldError> {
        let mut held = 0;
        let result = run(self, &mut held);
        self.release_memory_bytes(held);
        result
    }

    pub(super) fn release_memory_bytes(&mut self, bytes: usize) {
        if bytes != 0 {
            self.attempt
                .memory_bytes
                .set(self.retained_memory_bytes() - bytes);
            self.meter.borrow_mut().retained_memory_bytes -= bytes;
        }
    }

    pub(super) fn release_values(&mut self, count: usize) {
        if count != 0 {
            self.retained_values -= count;
            self.meter.borrow_mut().retained_values -= count;
        }
    }

    pub(super) fn enter_call(
        &mut self,
        span: Option<SourceSpan>,
        owner_body: Option<PathId>,
    ) -> Result<(), CallDepthRefusal> {
        if self.call_stack.len() >= MAX_CALL_DEPTH {
            return Err(CallDepthRefusal { span, owner_body });
        }
        self.call_stack.push(ConstCallFrame { span, owner_body });
        #[cfg(test)]
        {
            self.meter.borrow_mut().entered_calls += 1;
        }
        Ok(())
    }

    pub(super) fn leave_call(&mut self) {
        self.call_stack.pop();
    }
}

impl Drop for ExecutionBudget {
    fn drop(&mut self) {
        self.release_memory_bytes(self.arena_bytes);
        self.release_values(self.arena_values);
    }
}

/// Temporary slots (or frames) that carry their existing charge when forwarded.
/// Field order drops the buffer before releasing the charge on every exit path.
#[derive(Debug)]
pub(super) struct ScratchVec<T> {
    items: Vec<T>,
    charge: Option<ConstMemoryCharge>,
}

impl<T> ScratchVec<T> {
    pub(super) const fn new() -> Self {
        Self {
            items: Vec::new(),
            charge: None,
        }
    }

    pub(super) fn with_capacity(
        capacity: usize,
        budget: &mut ExecutionBudget,
    ) -> Result<Self, ConstantFoldError> {
        let bytes = capacity.saturating_mul(std::mem::size_of::<T>());
        let charge = if bytes == 0 {
            None
        } else {
            budget.retain_memory_bytes(bytes, budget.span)?;
            Some(budget.memory_charge(bytes))
        };
        let items = Vec::with_capacity(capacity);
        debug_assert!(std::mem::size_of::<T>() == 0 || items.capacity() == capacity);
        Ok(Self { items, charge })
    }

    pub(super) fn from_item(
        value: T,
        budget: &mut ExecutionBudget,
    ) -> Result<Self, ConstantFoldError> {
        let mut items = Self::with_capacity(1, budget)?;
        items.push_reserved(value);
        Ok(items)
    }

    fn reserve(
        &mut self,
        additional: usize,
        budget: &mut ExecutionBudget,
    ) -> Result<(), ConstantFoldError> {
        if additional <= self.items.capacity() - self.items.len() {
            return Ok(());
        }
        let mut held = self.charge.as_ref().map_or(0, ConstMemoryCharge::bytes);
        budget.reserve_scratch(&mut self.items, additional, &mut held)?;
        if let Some(charge) = &mut self.charge {
            charge.set_bytes(held);
        } else {
            self.charge = Some(budget.memory_charge(held));
        }
        Ok(())
    }

    pub(super) fn push(
        &mut self,
        value: T,
        budget: &mut ExecutionBudget,
    ) -> Result<(), ConstantFoldError> {
        self.reserve(1, budget)?;
        self.push_reserved(value);
        Ok(())
    }

    pub(super) fn push_reserved(&mut self, value: T) {
        assert!(self.items.len() < self.items.capacity());
        self.items.push(value);
    }

    pub(super) fn extend_from_slice(
        &mut self,
        values: &[T],
        budget: &mut ExecutionBudget,
    ) -> Result<(), ConstantFoldError>
    where
        T: Copy,
    {
        self.reserve(values.len(), budget)?;
        self.items.extend_from_slice(values);
        Ok(())
    }

    pub(super) fn pop(&mut self) -> Option<T> {
        self.items.pop()
    }

    pub(super) fn truncate(&mut self, len: usize) {
        self.items.truncate(len);
    }
}

impl<T> Deref for ScratchVec<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.items
    }
}

impl<T> DerefMut for ScratchVec<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.items
    }
}

/// Charge rows appended since `start`, keeping one contiguous covered range per attempt.
pub(super) fn charge_new_value_text(
    constants: &ConstValueStore,
    string_table: &StringTable,
    start: usize,
    budget: &mut ExecutionBudget,
) -> Result<(), ConstantFoldError> {
    charge_value_range(
        constants,
        string_table,
        start,
        constants.value_count(),
        budget,
    )
}

/// Extend the tracked range over a value whose allocation was checked before insertion.
pub(super) fn register_precharged_value(
    constants: &ConstValueStore,
    string_table: &StringTable,
    index: usize,
    budget: &mut ExecutionBudget,
) -> Result<(), ConstantFoldError> {
    charge_value_range(constants, string_table, index, index, budget)?;
    if let Some((_, end)) = &mut budget.charged_values {
        *end = (*end).max(index + 1);
    }
    Ok(())
}

fn charge_value_range(
    constants: &ConstValueStore,
    string_table: &StringTable,
    start: usize,
    end: usize,
    budget: &mut ExecutionBudget,
) -> Result<(), ConstantFoldError> {
    let (mut from, mut to) = budget.charged_values.unwrap_or((start, start));
    if start < from {
        charge_value_rows(constants, string_table, start, from, budget)?;
        from = start;
    }
    if end > to {
        charge_value_rows(constants, string_table, to, end, budget)?;
        to = end;
    }
    budget.charged_values = Some((from, to));
    Ok(())
}

fn charge_value_rows(
    constants: &ConstValueStore,
    string_table: &StringTable,
    start: usize,
    end: usize,
    budget: &mut ExecutionBudget,
) -> Result<(), ConstantFoldError> {
    for index in start..end {
        let Some(value) = constants.value_id_at(index) else {
            continue;
        };
        let (bytes, pieces) = value_own_allocation(constants, string_table, value);
        let span = constants.metadata(value).and_then(|m| m.span);
        budget.retain_memory_bytes(bytes, span)?;
        budget.retain_values(pieces, span)?;
    }
    Ok(())
}

/// Charges only the payload owned by one newly inserted value.
///
/// WHAT: string bytes, structural string pieces, one row slot and owned aggregate vector slots.
/// WHY: reachable child rows were already charged when their own indices were created. Recursing
///      from every new root would charge a shared child once per parent and make the budget depend
///      on graph shape instead of produced work.
pub(super) fn value_own_allocation(
    constants: &ConstValueStore,
    string_table: &StringTable,
    value: ConstValueId,
) -> (usize, usize) {
    let Some(metadata) = constants.metadata(value) else {
        return (0, 0);
    };
    let row_bytes = std::mem::size_of::<ConstValue>().saturating_add(
        metadata
            .synthetic_interface_provenance
            .owned_allocation_bytes(),
    );
    let Some(payload) = constants.owned_payload(value) else {
        return (row_bytes, 1);
    };
    let (owned_bytes, payload_slots) = value_payload_allocation(payload, string_table);
    (
        row_bytes.saturating_add(owned_bytes),
        payload_slots.saturating_add(1),
    )
}

/// Account for new work: text and inline child links count even though they are not heap backing.
pub(super) fn value_payload_allocation(
    payload: &ConstValuePayload,
    string_table: &StringTable,
) -> (usize, usize) {
    match payload {
        ConstValuePayload::String(string) => (
            string_bytes(string, string_table)
                .saturating_add(string_pieces(string) * std::mem::size_of::<ConstStringPiece>()),
            string_pieces(string),
        ),
        ConstValuePayload::Template { folded, .. } => folded.as_ref().map_or((0, 0), |string| {
            (
                string_bytes(string, string_table).saturating_add(
                    string_pieces(string) * std::mem::size_of::<ConstStringPiece>(),
                ),
                string_pieces(string),
            )
        }),
        ConstValuePayload::Collection(items) => (
            items.len() * std::mem::size_of::<ConstValueId>(),
            items.len(),
        ),
        ConstValuePayload::Map(entries) => {
            (std::mem::size_of_val(entries.as_slice()), entries.len() * 2)
        }
        ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. } => (
            fields.len() * std::mem::size_of::<ConstValueField>(),
            fields.len(),
        ),
        ConstValuePayload::Range { .. } => (2 * std::mem::size_of::<ConstValueId>(), 2),
        ConstValuePayload::Coerced(_) | ConstValuePayload::OptionSome(_) => {
            (std::mem::size_of::<ConstValueId>(), 1)
        }
        ConstValuePayload::Number(_)
        | ConstValuePayload::FixedScalar(_)
        | ConstValuePayload::Bool(_)
        | ConstValuePayload::Char(_)
        | ConstValuePayload::OptionNone => (0, 0),
    }
}

/// Heap a cloned template's boxed sites own, including the per-occurrence owner handles.
fn template_sites_allocation(sites: &LocalTemplateSites) -> usize {
    std::mem::size_of_val(sites)
        .saturating_add(std::mem::size_of_val(sites.declarations.as_ref()))
        .saturating_add(std::mem::size_of_val(sites.receivers.as_ref()))
}

/// Cloning an occurrence reuses interned text and inline child links but retains structural slots.
pub(in crate::compiler_frontend::ast::const_values) fn occurrence_payload_allocation(
    payload: &ConstValuePayload,
) -> (usize, usize) {
    fn folded_pieces(string: &ConstStringValue) -> (usize, usize) {
        let pieces = string_pieces(string);
        (pieces * std::mem::size_of::<ConstStringPiece>(), pieces)
    }

    match payload {
        ConstValuePayload::String(string) => folded_pieces(string),
        ConstValuePayload::Template { template, folded } => {
            use crate::compiler_frontend::ast::const_values::store::StoredConstTemplate;
            let (bytes, slots) = folded.as_ref().map_or((0, 0), folded_pieces);
            // The AST store owns a local schema allocation before const execution.
            let template_bytes = match template {
                StoredConstTemplate::Portable { pattern, sites, .. } => {
                    std::mem::size_of_val(&**pattern)
                        .saturating_add(pattern.cloned_allocation_bytes())
                        .saturating_add(sites.as_deref().map_or(0, template_sites_allocation))
                }
                StoredConstTemplate::Local { pattern, sites, .. } => {
                    std::mem::size_of_val(&**pattern)
                        .saturating_add(pattern.cloned_allocation_bytes())
                        .saturating_add(template_sites_allocation(sites))
                }
            };
            (bytes.saturating_add(template_bytes), slots)
        }
        ConstValuePayload::Collection(items) => {
            (std::mem::size_of_val(items.as_slice()), items.len())
        }
        ConstValuePayload::Map(entries) => {
            (std::mem::size_of_val(entries.as_slice()), entries.len() * 2)
        }
        ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. } => {
            (std::mem::size_of_val(fields.as_slice()), fields.len())
        }
        ConstValuePayload::Range { .. } => (0, 2),
        ConstValuePayload::Coerced(_) | ConstValuePayload::OptionSome(_) => (0, 1),
        ConstValuePayload::Number(_)
        | ConstValuePayload::FixedScalar(_)
        | ConstValuePayload::Bool(_)
        | ConstValuePayload::Char(_)
        | ConstValuePayload::OptionNone => (0, 0),
    }
}

pub(super) fn string_pieces(string: &ConstStringValue) -> usize {
    match string {
        ConstStringValue::Text(_) => 0,
        ConstStringValue::Pieces(pieces) => pieces.len(),
    }
}

pub(super) fn string_bytes(string: &ConstStringValue, string_table: &StringTable) -> usize {
    match string {
        ConstStringValue::Text(text) => string_table.resolve(*text).len(),
        ConstStringValue::Pieces(pieces) => pieces
            .iter()
            .map(|piece| match piece {
                ConstStringPiece::Text(text) | ConstStringPiece::GeneratedLink(text, _) => {
                    string_table.resolve(*text).len()
                }
                ConstStringPiece::Resource(..) | ConstStringPiece::SiteRoot(_) => 0,
            })
            .sum(),
    }
}
