//! JavaScript value-use lowering and per-function text storage planning.
//!
//! Before emission, retained edges, mutable parameters, shared inputs and return slots,
//! and non-consuming snapshots seed cell-backed storage. HIR transfers and validated call
//! alias facts propagate that storage class to a fixed point. This pass chooses how
//! JavaScript carries validated sharing, not whether that sharing is legal.
//!
//! Moth calls pass binding references as arguments. Results cross without a binding
//! record, but can carry a shared text cell. Assignments and consuming handoffs can
//! forward an existing cell. Computation and host calls read concrete values.
//! Only source `copy` selects deep cloning.

use crate::backends::js::JsEmitter;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, compiler_errors::InfrastructureFailure,
};
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalFunctionId};
use crate::compiler_frontend::hir::expression_store::HirValueRange;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, HirMapOp, ValueKind};
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::hir_side_table::HirLocalOriginKind;
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId, LocalId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::public_call_summary::{PublicCallParameterAccess, PublicCallSummary};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::hash_map::Entry;

/// Context in which a lowered JS expression will be consumed.
///
/// Moth arguments carry references. Host arguments and ordinary expressions read concrete
/// values. Assignment can transport a shared text cell without cloning its contents.
pub(crate) enum JsValueUse {
    /// Ordinary expression position: produces a concrete JS value.
    PlainExpression,

    /// Assignment or write target: produces the concrete JS value to store.
    AssignmentValue,

    /// Argument to a Moth (user-defined or source-backed package) function call.
    /// Places are passed as binding references; rvalues are wrapped in `__moth_binding(...)`.
    MothCallArgument,

    /// Argument to a host or external JS function call.
    /// These cross the Moth-reference ABI boundary and receive raw JS values.
    HostCallArgument,
}

impl<'hir> JsEmitter<'hir> {
    /// Lower a HIR expression according to the consumption context.
    pub(crate) fn lower_expression_for_use(
        &mut self,
        expression_id: HirValueId,
        use_context: JsValueUse,
    ) -> Result<String, InfrastructureFailure> {
        match use_context {
            JsValueUse::PlainExpression | JsValueUse::HostCallArgument => {
                self.lower_concrete_value(expression_id)
            }
            JsValueUse::AssignmentValue => self.lower_text_transport(expression_id),
            JsValueUse::MothCallArgument => self.lower_call_argument_value(expression_id),
        }
    }

    pub(crate) fn lower_moth_return_values(
        &mut self,
        values: &[HirValueId],
    ) -> Result<Vec<String>, InfrastructureFailure> {
        values
            .iter()
            .map(|&value| self.lower_text_transport(value))
            .collect()
    }

    pub(crate) fn storage_binding(&self, local: LocalId) -> &'static str {
        if self.text_storage.bindings.contains(&local) {
            "__moth_retained_text_binding"
        } else {
            "__moth_binding"
        }
    }

    /// The write plan links direct source and destination locals and seeds projected aliases.
    pub(super) fn text_alias_write_reader(&self, destination: LocalId) -> &'static str {
        if self.text_storage.bindings.contains(&destination) {
            "__moth_retain_text_place"
        } else {
            "__moth_read_retained_place"
        }
    }

    pub(crate) fn text_parameter_binding(&self, local: LocalId) -> &'static str {
        if self.text_storage.mutable_parameters.contains(&local) {
            "__moth_cell_parameter"
        } else if self.text_storage.bindings.contains(&local) {
            // This binding belongs to the callee. Forward an existing carrier, but
            // never change an immutable argument's caller-side binding or slot class.
            "__moth_retain_text_parameter"
        } else {
            "__moth_param_binding"
        }
    }

    /// Lower retained storage. Existing cells pass through and fresh text gets one cell.
    pub(crate) fn lower_retained_edge(
        &mut self,
        expression_id: HirValueId,
    ) -> Result<String, InfrastructureFailure> {
        let expression = self.hir.expressions.expression(expression_id);
        if expression.ty != builtin_type_ids::STRING {
            return self.lower_expr(expression_id);
        }
        if let HirExpressionKind::Load(place) = expression.kind {
            return Ok(format!(
                "__moth_retain_text_place({})",
                self.lower_place(&place)?
            ));
        }
        let value = self.lower_text_transport(expression_id)?;
        Ok(format!("__moth_retained_text({value})"))
    }

    fn lower_text_transport(
        &mut self,
        expression_id: HirValueId,
    ) -> Result<String, InfrastructureFailure> {
        let expression = self.hir.expressions.expression(expression_id);
        if expression.ty == builtin_type_ids::STRING {
            match &expression.kind {
                HirExpressionKind::Load(place) => {
                    return Ok(format!(
                        "__moth_read_retained_place({})",
                        self.lower_place(place)?
                    ));
                }
                HirExpressionKind::OptionPayloadGet { source, .. } => {
                    return self.lower_option_payload_get(*source, true);
                }
                _ => {}
            }
        }
        self.lower_concrete_value(expression_id)
    }

    fn lower_concrete_value(
        &mut self,
        expression_id: HirValueId,
    ) -> Result<String, InfrastructureFailure> {
        let hir = self.hir;
        let expression = hir.expressions.expression(expression_id);
        match &expression.kind {
            HirExpressionKind::Load(place) => {
                Ok(format!("__moth_read({})", self.lower_place(place)?))
            }
            HirExpressionKind::Copy(place) => Ok(format!(
                "__moth_clone_value(__moth_read({}))",
                self.lower_place(place)?
            )),
            _ => self.lower_expr(expression_id),
        }
    }

    fn lower_call_argument_value(
        &mut self,
        expression_id: HirValueId,
    ) -> Result<String, InfrastructureFailure> {
        let hir = self.hir;
        let expression = hir.expressions.expression(expression_id);
        match expression.value_kind {
            ValueKind::Place => {
                let HirExpressionKind::Load(place) = &expression.kind else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::BackendLowering,
                        "JavaScript backend received a place-valued expression without a direct place load",
                    ));
                };
                self.lower_place(place)
            }
            ValueKind::RValue | ValueKind::Const => Ok(format!(
                "__moth_binding({})",
                self.lower_text_transport(expression_id)?
            )),
        }
    }
}

impl JsEmitter<'_> {
    pub(crate) fn collect_text_storage(
        &self,
        function: &HirFunction,
        declarations: &[BlockId],
        live_blocks: &[BlockId],
    ) -> Result<TextStorage, InfrastructureFailure> {
        let mut plan = TextStoragePlan::default();
        for &block in declarations {
            for local in &self.block_by_id(block)?.locals {
                if local.ty == builtin_type_ids::STRING {
                    plan.text.insert(local.id);
                    if function.params.contains(&local.id) {
                        plan.parameters.insert(local.id);
                        if local.mutable {
                            plan.cells.insert(local.id);
                            plan.mutable_parameters.insert(local.id);
                        }
                    }
                }
            }
        }
        if plan.text.is_empty() {
            return Ok(TextStorage::default());
        }

        for &block in live_blocks {
            let block = self.block_by_id(block)?;
            for statement in &block.statements {
                match &statement.kind {
                    HirStatementKind::Write { target, value } => plan.write(self, *target, *value),
                    HirStatementKind::Call {
                        target,
                        args,
                        results,
                    } => {
                        plan.call(
                            self,
                            target,
                            *args,
                            |slot| results.get(slot).map(|result| result.local()),
                            None,
                        );
                    }
                    HirStatementKind::MapOp {
                        op, receiver, args, ..
                    } => {
                        plan.map(self, *op, *receiver, *args);
                    }
                    HirStatementKind::Expr(value)
                    | HirStatementKind::PushRuntimeFragment { value, .. } => {
                        plan.aggregate_edges(self, *value);
                    }
                    _ => {}
                }
            }
            match &block.terminator {
                HirTerminator::Jump { args, .. } => {
                    for argument in args {
                        plan.transfer(argument.source, argument.destination);
                    }
                }
                HirTerminator::Invoke {
                    operation,
                    success_results,
                    error_result,
                    ..
                } => match operation {
                    HirFallibleOperation::Call { target, args } => plan.call(
                        self,
                        target,
                        *args,
                        |slot| success_results.get(slot).copied(),
                        Some(*error_result),
                    ),
                    HirFallibleOperation::MapOp { op, receiver, args } => {
                        plan.map(self, *op, *receiver, *args);
                    }
                    _ => {}
                },
                HirTerminator::NeverCall { target, args } => {
                    plan.call(self, target, *args, |_| None, None)
                }
                HirTerminator::Return(values) => {
                    plan.return_slots(self, block.id, self.hir.expressions.values(*values))?
                }
                HirTerminator::ReturnError(value) => plan.aggregate_edges(self, *value),
                HirTerminator::If { condition, .. } => plan.aggregate_edges(self, *condition),
                HirTerminator::Match { scrutinee, .. } => plan.aggregate_edges(self, *scrutinee),
                HirTerminator::AssertFailure { message, .. } => {
                    plan.aggregate_edges(self, *message)
                }
                _ => {}
            }
        }
        Ok(plan.finish())
    }

    fn text_call_summary(&self, target: &CallTarget) -> Option<&PublicCallSummary> {
        match target {
            CallTarget::Local(id) => self.config.borrow_facts?.public_call_summaries.get(id),
            CallTarget::CrossModule(origin) => self.hir.imported_call_summaries.get(origin),
            CallTarget::ModulePrivate(identity) => {
                self.hir.module_private_call_summaries.get(identity)
            }
            CallTarget::Generated(identity) => {
                self.hir.generated_call_summaries.get(identity.as_ref())
            }
            CallTarget::Callback(contract) => self.hir.callback_call_summaries.get(contract),
            CallTarget::External(_) => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct TextStorage {
    bindings: FxHashSet<LocalId>,
    mutable_parameters: FxHashSet<LocalId>,
}

#[derive(Default)]
struct TextStoragePlan {
    text: FxHashSet<LocalId>,
    mutable_parameters: FxHashSet<LocalId>,
    parameters: FxHashSet<LocalId>,
    cells: FxHashSet<LocalId>,
    links: FxHashMap<LocalId, Vec<LocalId>>,
    joint_inputs: Vec<Vec<LocalId>>,
    expression_stack: Vec<HirValueId>,
}

impl TextStoragePlan {
    fn transfer(&mut self, source: LocalId, destination: LocalId) {
        if source != destination && self.text.contains(&source) && self.text.contains(&destination)
        {
            self.links.entry(source).or_default().push(destination);
            self.links.entry(destination).or_default().push(source);
        }
    }

    fn text_load(emitter: &JsEmitter<'_>, value: HirValueId) -> Option<HirPlace> {
        let expression = emitter.hir.expressions.expression(value);
        match expression.kind {
            HirExpressionKind::Load(place) if expression.ty == builtin_type_ids::STRING => {
                Some(place)
            }
            _ => None,
        }
    }

    fn text_local_load(emitter: &JsEmitter<'_>, value: HirValueId) -> Option<LocalId> {
        let place = Self::text_load(emitter, value)?;
        place.projections.is_empty().then_some(place.root)
    }

    fn named_source(emitter: &JsEmitter<'_>, source: LocalId) -> bool {
        emitter.hir.side_table.local_origin_kind(source) == Some(HirLocalOriginKind::User)
    }

    fn retain(&mut self, emitter: &JsEmitter<'_>, value: HirValueId) {
        if let Some(local) = Self::text_local_load(emitter, value)
            && self.text.contains(&local)
        {
            self.cells.insert(local);
        }
    }

    fn write(&mut self, emitter: &JsEmitter<'_>, target: HirWriteTarget, value: HirValueId) {
        self.aggregate_edges(emitter, value);
        let destination = match target {
            HirWriteTarget::DefineLocal(destination) => destination,
            HirWriteTarget::AssignPlace(place) if place.projections.is_empty() => place.root,
            HirWriteTarget::AssignPlace(_) => {
                self.retain(emitter, value);
                return;
            }
        };
        let Some(source) = Self::text_load(emitter, value) else {
            return;
        };
        if !source.projections.is_empty() {
            // A local alias or snapshot of a retained aggregate slot inherits that carrier.
            self.cells.insert(destination);
            return;
        }
        self.transfer(source.root, destination);
        if source.root != destination
            && emitter.hir.expressions.expression(value).value_kind == ValueKind::RValue
            && Self::named_source(emitter, source.root)
        {
            self.cells.insert(source.root);
        }
    }

    fn aggregate_edges(&mut self, emitter: &JsEmitter<'_>, value: HirValueId) {
        let expressions = &emitter.hir.expressions;
        self.expression_stack.push(value);
        while let Some(value) = self.expression_stack.pop() {
            match &expressions.expression(value).kind {
                HirExpressionKind::Closure { captures, .. } => {
                    // Captures are whole-binding loads. Shared captures cross in separate
                    // argument bindings, so any common text carrier must exist before binding.
                    let mut roots = expressions
                        .values(*captures)
                        .iter()
                        .filter_map(|&capture| Self::text_local_load(emitter, capture));
                    if let (Some(first), Some(second)) = (roots.next(), roots.next()) {
                        let mut joint = vec![first, second];
                        joint.extend(roots);
                        self.joint_inputs.push(joint);
                    }
                }
                HirExpressionKind::MapLiteral(entries) => {
                    for entry in expressions.map_entries(*entries) {
                        self.retain(emitter, entry.value);
                        self.expression_stack.push(entry.value);
                    }
                }
                kind if kind.is_aggregate_construction() => {
                    for child in expressions.child_values(value) {
                        self.retain(emitter, child);
                        self.expression_stack.push(child);
                    }
                }
                _ => self
                    .expression_stack
                    .extend(expressions.child_values(value)),
            }
        }
    }

    fn map(
        &mut self,
        emitter: &JsEmitter<'_>,
        op: HirMapOp,
        receiver: HirValueId,
        args: HirValueRange,
    ) {
        self.aggregate_edges(emitter, receiver);
        for (index, &value) in emitter.hir.expressions.values(args).iter().enumerate() {
            self.aggregate_edges(emitter, value);
            if op == HirMapOp::Set && index == 1 {
                self.retain(emitter, value);
            }
        }
    }

    fn call(
        &mut self,
        emitter: &JsEmitter<'_>,
        target: &CallTarget,
        args: HirValueRange,
        success: impl Fn(usize) -> Option<LocalId>,
        error: Option<LocalId>,
    ) {
        let args = emitter.hir.expressions.values(args);
        for &value in args {
            self.aggregate_edges(emitter, value);
        }
        if let CallTarget::External(id) = target {
            let index = match id {
                ExternalFunctionId::CollectionPushGrowable
                | ExternalFunctionId::CollectionPushFixed
                | ExternalFunctionId::CollectionAppendProven => 1,
                ExternalFunctionId::CollectionSet => 2,
                _ => return,
            };
            if let Some(&value) = args.get(index) {
                self.retain(emitter, value);
            }
            return;
        }
        let Some(summary) = emitter.text_call_summary(target) else {
            return;
        };
        let mut text_arguments = args
            .iter()
            .enumerate()
            .filter_map(|(index, &value)| {
                Self::text_local_load(emitter, value).map(|root| (index, root))
            })
            .peekable();
        if text_arguments.peek().is_none() {
            return;
        }
        let facts = summary.return_alias.facts();
        let mut aliases = facts
            .map(|facts| facts.return_alias_slots())
            .unwrap_or_default()
            .into_iter()
            .peekable();
        let mut first_root = None;
        let mut roots = Vec::new();
        for (index, root) in text_arguments {
            match first_root {
                None => first_root = Some(root),
                Some(first) if roots.is_empty() => roots.extend([first, root]),
                Some(_) => roots.push(root),
            }
            let mut retaining = summary
                .parameters
                .get(index)
                .is_some_and(|param| param.access == PublicCallParameterAccess::Mutable)
                || facts.is_some_and(|facts| facts.executed_may_retain(index));
            while let Some((parameter, error_lane, slot, nested)) =
                aliases.next_if(|&(parameter, _, _, _)| parameter <= index)
            {
                if parameter < index {
                    continue;
                }
                let result = if error_lane { error } else { success(slot) };
                if let Some(result) = result {
                    if nested {
                        retaining = true;
                        continue;
                    }
                    self.transfer(root, result);
                    retaining |= self.text.contains(&result)
                        && Self::named_source(emitter, root)
                        && !self.parameters.contains(&root);
                }
            }
            if retaining {
                self.cells.insert(root);
            }
        }
        if roots.len() > 1 {
            self.joint_inputs.push(roots);
        }
    }

    fn return_slots(
        &mut self,
        emitter: &JsEmitter<'_>,
        block: BlockId,
        values: &[HirValueId],
    ) -> Result<(), InfrastructureFailure> {
        for &value in values {
            self.aggregate_edges(emitter, value);
        }
        if values.len() < 2 {
            return Ok(());
        }
        // Borrow checking can stop at a call that never returns, but JavaScript still emits the
        // return after it. Only a return that was checked must have a fact for each value.
        let site = emitter
            .config
            .borrow_facts
            .and_then(|facts| facts.terminator_facts.get(&block));
        let expressions = &emitter.hir.expressions;
        let mut first_slot = FxHashMap::default();
        for (slot, &value) in values.iter().enumerate() {
            expressions.try_visit_retained_places::<InfrastructureFailure>(value, &mut |place, value| {
                if Self::text_load(emitter, value).is_none() || !place.projections.is_empty() {
                    return Ok(());
                }
                let roots: &[LocalId] = match site {
                    None => &[],
                    Some(site) => match site.values.get(value) {
                        Some(fact) => &fact.roots,
                        None => {
                            return Err(InfrastructureFailure::internal(
                                CompilerStage::BackendLowering,
                                "JavaScript backend is missing the borrow fact of a returned value",
                            ));
                        }
                    },
                };
                for root in std::iter::once(place.root)
                    .chain(roots.iter().copied())
                    .filter(|root| self.text.contains(root))
                {
                    if *first_slot.entry(root).or_insert(slot) != slot {
                        self.cells.insert(root);
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    fn finish(mut self) -> TextStorage {
        // Aliased arguments or captures can reach distinct retained edges even when no
        // edge escapes the callee. This includes repeated uses of the same binding.
        if !self.joint_inputs.is_empty() {
            let mut components = FxHashMap::default();
            let mut pending = Vec::new();
            let mut seen = FxHashSet::default();
            for roots in &self.joint_inputs {
                seen.clear();
                for &root in roots {
                    if let Entry::Vacant(entry) = components.entry(root) {
                        entry.insert(root);
                        pending.push(root);
                        while let Some(local) = pending.pop() {
                            for &neighbour in self.links.get(&local).into_iter().flatten() {
                                if let Entry::Vacant(entry) = components.entry(neighbour) {
                                    entry.insert(root);
                                    pending.push(neighbour);
                                }
                            }
                        }
                    }
                    let component = components[&root];
                    if !seen.insert(component) {
                        self.cells.insert(component);
                    }
                }
            }
        }
        let mut pending = self.cells.iter().copied().collect::<Vec<_>>();
        while let Some(local) = pending.pop() {
            if let Some(neighbours) = self.links.remove(&local) {
                pending.extend(
                    neighbours
                        .into_iter()
                        .filter(|local| self.cells.insert(*local)),
                );
            }
        }
        TextStorage {
            bindings: self.cells,
            mutable_parameters: self.mutable_parameters,
        }
    }
}
