//! Call-expression lowering helpers.
//!
//! WHAT: lowers resolved user, external, receiver, and collection calls into explicit HIR call
//! statements and values.
//! WHY: ordinary calls emit preludes, ordered result bindings and fresh mutable argument
//! materialisation. Native error continuations and recovery joins live in `fallible/`.
//!
//! ## Diagnostic boundary
//!
//! `InfrastructureFailure::hir_transformation` in this module means an internal
//! HIR transformation or lowering invariant failure only.

use std::num::NonZeroU32;

use crate::compiler_frontend::ast::expressions::call_argument::{
    CallAccessMode, CallArgument, CallPassingMode,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    ArgumentListView, ArgumentView, CallView, ExpressionStore, ExpressionView,
};
use crate::compiler_frontend::ast::statements::never_call::NeverCall;
use crate::compiler_frontend::builtins::maps::MapBuiltinOp;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::ids::TypeId as FrontendTypeId;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalFunctionId};
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, HirMapOp, ValueKind};
use crate::compiler_frontend::hir::functions::HirFunctionReturnContract;
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::hir_expression::closures::only_replaces_entries;
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandCallee, CallOperandDispatch, CallOperandStage, CallOperandStageKind,
};
use crate::compiler_frontend::hir::ids::{HirNodeId, HirValueId};
use crate::compiler_frontend::hir::statements::{
    CallOperandKey, CallOperandSiteId, HirLocalDestination, HirStatement, HirStatementKind,
};
use crate::compiler_frontend::source::SourceSpan;

use super::{
    LoweredExpression, LoweredResults, OperandPin, authored_operand_order_key,
    restore_operand_slot_order,
};

pub(super) type CallReceiver<'a> = (ExpressionView<'a>, CallAccessMode);

pub(in crate::compiler_frontend::hir) struct LoweredCallOperands {
    pub(in crate::compiler_frontend::hir) prelude: Vec<HirStatement>,
    pub(in crate::compiler_frontend::hir) values: Vec<HirValueId>,
    pub(in crate::compiler_frontend::hir) site: Option<CallOperandSiteId>,
}

struct CallOperandSiteDraft {
    callee: Option<CallOperandCallee>,
    arity: usize,
    authored_slots: Option<Box<[u32]>>,
    id: Option<CallOperandSiteId>,
}

impl CallOperandSiteDraft {
    fn insert(
        &mut self,
        builder: &mut HirBuilder<'_>,
    ) -> Result<CallOperandSiteId, InfrastructureFailure> {
        if let Some(id) = self.id {
            return Ok(id);
        }
        let owner = builder.current_function_id_or_error()?;
        let id = builder.side_table.call_operands_mut().insert_site(
            owner,
            self.callee
                .take()
                .expect("unregistered operand site has its callee"),
            checked_operand_coordinate(self.arity)?,
            self.authored_slots.take(),
        )?;
        self.id = Some(id);
        Ok(id)
    }
}

fn checked_operand_coordinate(index: usize) -> Result<u32, InfrastructureFailure> {
    u32::try_from(index).map_err(|_| {
        InfrastructureFailure::hir_transformation("Call operand coordinate exceeds u32")
    })
}

#[derive(Clone, Copy)]
enum CallOperand<'a> {
    Stored(ArgumentView<'a>),
    Never(&'a ExpressionStore, &'a CallArgument),
    Receiver(CallReceiver<'a>),
}

impl<'a> CallOperand<'a> {
    fn authored_ordinal(self) -> Option<NonZeroU32> {
        match self {
            Self::Stored(argument) => argument.metadata().authored_ordinal,
            Self::Never(_, argument) => argument.authored_ordinal,
            Self::Receiver(_) => None,
        }
    }

    fn parts(
        self,
    ) -> Result<(ExpressionView<'a>, CallPassingMode, Option<SourceSpan>), HirConstructionFailure>
    {
        Ok(match self {
            Self::Stored(argument) => {
                let metadata = argument.metadata();
                (argument.value(), metadata.passing_mode, metadata.span)
            }
            Self::Never(store, argument) => (
                store.view(argument.value)?,
                argument.passing_mode,
                argument.span,
            ),
            Self::Receiver((receiver, access)) => (
                receiver,
                match access {
                    CallAccessMode::Shared => CallPassingMode::Shared,
                    CallAccessMode::Mutable => CallPassingMode::MutablePlace,
                },
                receiver.span(),
            ),
        })
    }
}

impl<'a> HirBuilder<'a> {
    pub(crate) fn call_target_requires_result_projection(&self, target: &CallTarget) -> bool {
        match target {
            // A callback's receiving slot already published its result contract.
            CallTarget::Local(_) | CallTarget::External(_) | CallTarget::Callback(_) => false,
            CallTarget::CrossModule(origin) => {
                !self.module.function_ids_by_origin.contains_key(origin)
            }
            CallTarget::ModulePrivate(identity) => !self
                .module
                .function_ids_by_private_origin
                .contains_key(identity),
            CallTarget::Generated(identity) => !self
                .module
                .function_ids_by_generated
                .contains_key(identity.as_ref()),
        }
    }

    /// Lowers an external function call whose success return is exactly one binary float, emitting
    /// the raw call and a `ValidateFloat` boundary check directly into the current block.
    ///
    /// WHAT: evaluates arguments, emits the external `Call` to the current block, then emits
    ///       `ValidateFloat` on the raw result and returns the validated finite value at its
    ///       resolved exact type.
    /// WHY: `ValidateFloat` can branch, so it must not be hidden inside a passive expression prelude.
    ///      This helper is used only when the producer's `requires_external_float_validation` fact has
    ///      already opted the call into current-block lowering, and the raw/validated locals must use
    ///      the resolved result type rather than re-deriving a default precision.
    pub(crate) fn lower_validated_external_call_expression(
        &mut self,
        id: ExternalFunctionId,
        args: ArgumentListView<'_>,
        receiver: Option<CallReceiver<'_>>,
        result_type_ids: &[FrontendTypeId],
        span: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        let validation = self.external_float_validation(id)?;

        let target = CallTarget::External(id);
        let LoweredCallOperands {
            mut prelude,
            values,
            site,
        } = self.lower_call_operands(
            CallOperandCallee::Callable(CallTarget::External(id)),
            args,
            receiver,
            span,
        )?;
        self.flush_expression_prelude(&mut prelude)?;

        let result_type = self.lower_call_result_type(result_type_ids)?;
        let result_local = self.allocate_temp_local(result_type, None)?;
        let args = self.module.expressions.append_values(&values, *span)?;

        let call_statement = HirStatement {
            id: self.allocate_node_id(),
            kind: HirStatementKind::Call {
                target,
                args,
                results: vec![HirLocalDestination::Define(result_local)],
            },
            span: *span,
        };
        self.bind_call_operand_dispatch(site, CallOperandDispatch::Statement(call_statement.id))?;
        self.side_table.map_statement(*span, &call_statement);
        self.emit_statement_to_current_block(call_statement)?;

        let region = self.current_region_or_error()?;
        let no_span = None;
        let raw_value =
            self.make_local_load_expression(result_local, result_type, &no_span, region)?;
        let validated_value = self.emit_external_float_validation(raw_value, validation, span)?;

        Ok(LoweredExpression {
            prelude: vec![],
            value: validated_value,
        })
    }

    /// Lowers a compiler-owned map builtin call into a dedicated `MapOp` HIR statement.
    ///
    /// WHAT: converts `map.get`, `map.contains`, `~map.set`, `~map.remove`, `~map.clear`, and
    ///       `map.length` into explicit HIR map operations.
    /// WHY: map builtins are language constructs, not external calls. This keeps lowering,
    ///      borrow validation, and reachability explicit and backend-neutral.
    pub(crate) fn lower_map_builtin_call_results(
        &mut self,
        op: MapBuiltinOp,
        receiver: ExpressionView<'_>,
        receiver_requires_mutable: bool,
        args: ArgumentListView<'_>,
        result_type_ids: &[FrontendTypeId],
        span: &Option<SourceSpan>,
    ) -> Result<LoweredResults, HirConstructionFailure> {
        let hir_op = hir_map_op_from_builtin(op);
        if receiver_requires_mutable != hir_op.requires_mutable_receiver() {
            crate::compiler_bug!(
                CompilerStage::HirConstruction,
                "Map builtin {:?} reached HIR lowering with inconsistent receiver mutability",
                op,
            );
        }

        let LoweredCallOperands {
            mut prelude,
            values,
            site,
        } = self.lower_call_operands(
            CallOperandCallee::Map(hir_op),
            args,
            Some((receiver, receiver_access(receiver_requires_mutable))),
            span,
        )?;
        let (&lowered_receiver, lowered_args) = values.split_first().ok_or_else(|| {
            InfrastructureFailure::hir_transformation("Map call lost its receiver")
        })?;

        let statement_id = self.allocate_node_id();
        let region = self.current_region_or_error()?;
        let result_type = self.lower_call_result_type(result_type_ids)?;

        let result = if result_type == self.type_environment.builtins().none {
            None
        } else {
            Some(self.allocate_temp_local(result_type, None)?)
        };

        let args = self.module.expressions.append_values(lowered_args, *span)?;
        let statement = HirStatement {
            id: statement_id,
            kind: HirStatementKind::MapOp {
                op: hir_op,
                receiver: lowered_receiver,
                args,
                result: result.map(HirLocalDestination::Define),
            },
            span: *span,
        };
        self.bind_call_operand_dispatch(site, CallOperandDispatch::Statement(statement_id))?;

        self.side_table.map_statement(*span, &statement);
        prelude.push(statement);

        let no_span = None;
        let values = if let Some(result_local) = result {
            let value =
                self.make_local_load_expression(result_local, result_type, &no_span, region)?;
            self.log_call_result_binding(span, result, value);
            vec![value]
        } else {
            vec![]
        };
        Ok(LoweredResults { prelude, values })
    }

    pub(crate) fn lower_call_results(
        &mut self,
        target: CallTarget,
        args: ArgumentListView<'_>,
        receiver: Option<CallReceiver<'_>>,
        result_type_ids: &[FrontendTypeId],
        span: &Option<SourceSpan>,
    ) -> Result<LoweredResults, HirConstructionFailure> {
        let LoweredCallOperands {
            prelude,
            values,
            site,
        } = self.lower_call_operands(
            CallOperandCallee::Callable(target.clone()),
            args,
            receiver,
            span,
        )?;
        self.lower_call_results_from_values(target, &values, prelude, site, result_type_ids, span)
    }

    pub(super) fn lower_call_results_from_values(
        &mut self,
        target: CallTarget,
        lowered_args: &[HirValueId],
        mut prelude: Vec<HirStatement>,
        site: Option<CallOperandSiteId>,
        result_type_ids: &[FrontendTypeId],
        span: &Option<SourceSpan>,
    ) -> Result<LoweredResults, HirConstructionFailure> {
        let statement_id = self.allocate_node_id();
        let region = self.current_region_or_error()?;
        let is_external = matches!(target, CallTarget::External(_));
        let types = self.lower_call_result_types(result_type_ids)?;
        if self.call_target_requires_result_projection(&target) {
            self.module.call_result_contracts.insert(
                target.clone(),
                HirFunctionReturnContract::returns(CallableReturnShape::from_slots(
                    types.iter().copied(),
                    None,
                )),
            );
        }
        let mut results = Vec::with_capacity(types.len());
        let mut values = Vec::with_capacity(types.len());
        for ty in types {
            let local = self.allocate_temp_local(ty, None)?;
            results.push(HirLocalDestination::Define(local));
            values.push(self.make_local_load_expression(local, ty, &None, region)?);
        }
        let args = self.module.expressions.append_values(lowered_args, *span)?;
        let statement = HirStatement {
            id: statement_id,
            kind: HirStatementKind::Call {
                target,
                args,
                results,
            },
            span: *span,
        };
        self.bind_call_operand_dispatch(site, CallOperandDispatch::Statement(statement_id))?;
        self.side_table.map_statement(*span, &statement);
        if !is_external {
            self.record_catch_protected_call(statement_id);
        }
        prelude.push(statement);
        Ok(LoweredResults { prelude, values })
    }

    pub(crate) fn lower_call_result_types(
        &mut self,
        result_type_ids: &[FrontendTypeId],
    ) -> Result<Vec<TypeId>, HirConstructionFailure> {
        result_type_ids
            .iter()
            .map(|ty| self.lower_type_id(*ty))
            .collect()
    }

    pub(super) fn lower_call_result_type(
        &mut self,
        result_type_ids: &[FrontendTypeId],
    ) -> Result<TypeId, HirConstructionFailure> {
        match result_type_ids {
            [] => Ok(self.type_environment.builtins().none),
            [ty] => self.lower_type_id(*ty),
            _ => Err(InfrastructureFailure::hir_transformation(
                "Multiple slots reached scalar operation",
            )
            .into()),
        }
    }

    pub(super) fn lower_call_operands(
        &mut self,
        callee: CallOperandCallee,
        args: ArgumentListView<'_>,
        receiver: Option<CallReceiver<'_>>,
        span: &Option<SourceSpan>,
    ) -> Result<LoweredCallOperands, HirConstructionFailure> {
        self.lower_operands_in_authored_order(
            callee,
            args.iter().map(CallOperand::Stored),
            receiver,
            span,
        )
    }

    pub(in crate::compiler_frontend::hir) fn lower_never_call_operands(
        &mut self,
        callee: CallOperandCallee,
        expressions: &ExpressionStore,
        call: &NeverCall,
        span: &Option<SourceSpan>,
    ) -> Result<LoweredCallOperands, HirConstructionFailure> {
        let receiver = call
            .receiver
            .map(|(id, access)| expressions.view(id).map(|view| (view, access)))
            .transpose()?;
        let args = call
            .arguments
            .iter()
            .map(|arg| CallOperand::Never(expressions, arg));
        self.lower_operands_in_authored_order(callee, args, receiver, span)
    }

    fn lower_operands_in_authored_order<'source>(
        &mut self,
        callee: CallOperandCallee,
        args: impl ExactSizeIterator<Item = CallOperand<'source>> + Clone,
        receiver: Option<CallReceiver<'source>>,
        span: &Option<SourceSpan>,
    ) -> Result<LoweredCallOperands, HirConstructionFailure> {
        let offset = usize::from(receiver.is_some());
        let arity = args.len() + offset;
        let receiver = receiver.map(|receiver| (0, CallOperand::Receiver(receiver)));
        let order_key = |(slot, arg): (usize, CallOperand<'source>)| {
            authored_operand_order_key(slot, arg.authored_ordinal())
        };
        let mut draft = CallOperandSiteDraft {
            callee: Some(callee),
            arity,
            authored_slots: None,
            id: None,
        };
        if args.clone().enumerate().map(order_key).is_sorted() {
            let operands = receiver
                .into_iter()
                .chain(args.enumerate().map(|(slot, arg)| (slot + offset, arg)));
            return self.lower_operand_sequence(operands, &mut draft, span);
        }

        let mut ordered: Vec<_> = args.enumerate().collect();
        ordered.sort_unstable_by_key(|&entry| order_key(entry));
        let operands = receiver
            .into_iter()
            .chain(ordered.iter().map(|&(slot, arg)| (slot + offset, arg)));
        draft.authored_slots = Some(
            operands
                .clone()
                .map(|(slot, _)| checked_operand_coordinate(slot))
                .collect::<Result<Box<[_]>, _>>()?,
        );
        let mut lowered = self.lower_operand_sequence(operands, &mut draft, span)?;
        // Return to ABI slot order without evaluating any operand again.
        restore_operand_slot_order(&mut ordered, &mut lowered.values[offset..]);
        Ok(lowered)
    }

    fn lower_operand_sequence<'source>(
        &mut self,
        operands: impl Iterator<Item = (usize, CallOperand<'source>)> + Clone,
        draft: &mut CallOperandSiteDraft,
        span: &Option<SourceSpan>,
    ) -> Result<LoweredCallOperands, HirConstructionFailure> {
        let scope_depth = self.call_operand_scope_depth();
        let outer_effects = self.pending_closure_effects.len();
        let result = (|| {
            let reordered = draft.authored_slots.is_some();
            let mut pending_sources = operands.clone();
            let mut pending_start = 0;
            let mut values = Vec::with_capacity(draft.arity);
            let mut prelude = Vec::new();
            for (slot, argument) in operands {
                let (expression, mode, source_span) = argument.parts()?;
                let mut value = if self.expression_needs_current_block_lowering(expression) {
                    self.drain_pending_call_operands(
                        &mut values[pending_start..],
                        &mut pending_sources,
                        &mut prelude,
                        draft,
                    )?;
                    pending_start = values.len();
                    self.flush_expression_prelude(&mut prelude)?;
                    self.lower_expression_value_to_current_block(expression)?
                } else {
                    let lowered = self.lower_expression(expression)?;
                    let crosses_pending = reordered
                        && !values[pending_start..].is_empty()
                        && lowered.prelude.is_empty()
                        && mode != CallPassingMode::FreshMutableValue
                        && self.call_operand_stage(lowered.value, mode).is_some()
                        && pending_sources.clone().zip(&values[pending_start..]).any(
                            |((earlier_slot, earlier), &value)| {
                                earlier_slot > slot
                                    && earlier.parts().is_ok_and(|(_, mode, _)| {
                                        self.call_operand_stage(value, mode).is_some()
                                    })
                            },
                        );
                    if !lowered.prelude.is_empty()
                        || mode == CallPassingMode::FreshMutableValue
                        || crosses_pending
                    {
                        self.drain_pending_call_operands(
                            &mut values[pending_start..],
                            &mut pending_sources,
                            &mut prelude,
                            draft,
                        )?;
                        pending_start = values.len();
                    }
                    prelude.extend(lowered.prelude);
                    lowered.value
                };

                if mode == CallPassingMode::FreshMutableValue {
                    value = self.stage_fresh_mutable_call_operand(
                        &mut prelude,
                        draft,
                        slot,
                        value,
                        source_span,
                        *span,
                    )?;
                    pending_start = values.len() + 1;
                    let _ = pending_sources.next();
                }
                if mode == CallPassingMode::MutablePlace
                    && let HirExpressionKind::Load(place) =
                        self.module.expressions.expression(value).kind
                {
                    let root = place.root;
                    let edits_entries = match &draft.callee {
                        Some(CallOperandCallee::Map(op)) => op.only_replaces_entries(),
                        Some(CallOperandCallee::Callable(CallTarget::External(id))) => {
                            only_replaces_entries(*id)
                        }
                        _ => false,
                    };
                    if slot == 0 && edits_entries {
                        self.note_capture_entry_write(root, value);
                    } else {
                        self.note_mutable_capture_use(root, value);
                    }
                }
                values.push(value);
            }
            if reordered {
                draft.insert(self)?;
            }
            // The receiver may run a closure at any point, so its writes follow every operand.
            prelude.extend(self.pending_closure_effects.drain(outer_effects..));
            Ok(LoweredCallOperands {
                prelude,
                values,
                site: draft.id,
            })
        })();
        self.restore_call_operand_scope_depth(scope_depth);
        result
    }

    fn stage_fresh_mutable_call_operand(
        &mut self,
        prelude: &mut Vec<HirStatement>,
        draft: &mut CallOperandSiteDraft,
        slot: usize,
        value: HirValueId,
        source_span: Option<SourceSpan>,
        call_span: Option<SourceSpan>,
    ) -> Result<HirValueId, HirConstructionFailure> {
        let data_type = self.module.expressions.expression(value).ty;
        let local = self.allocate_fresh_mutable_call_arg_local(data_type, None, call_span, slot)?;
        // A fresh expression can publish an existing allocation with a final-use load.
        // Finish that read before reserving the new holder, without copying its referents.
        let publishes_with_load = matches!(
            self.module.expressions.expression(value).kind,
            HirExpressionKind::Load(_)
        );
        let presentation_kind = if publishes_with_load {
            ValueKind::Place
        } else {
            ValueKind::RValue
        };
        let (definition, presentation) =
            self.define_operand(prelude, value, local, None, source_span, presentation_kind)?;
        let key = self.begin_call_operand_stage(draft, slot)?;
        let (statement, kind) = if publishes_with_load {
            let reservation =
                self.reserve_whole_call_operand(prelude, key, presentation, source_span);
            (reservation, CallOperandStageKind::Whole)
        } else {
            (definition, CallOperandStageKind::FreshMutableValue)
        };
        self.record_call_operand_stage(key, statement, kind, presentation)?;
        Ok(presentation)
    }

    fn call_operand_stage(
        &self,
        operand: HirValueId,
        mode: CallPassingMode,
    ) -> Option<CallOperandStageKind> {
        use CallOperandStageKind as Stage;
        let expressions = &self.module.expressions;
        let value = expressions.expression(operand);
        if value.value_kind == ValueKind::Const {
            return None;
        }
        let load = if mode == CallPassingMode::Shared {
            self.unwrap_option_some(operand)
        } else {
            operand
        };
        if let HirExpressionKind::Load(place) = expressions.expression(load).kind {
            match mode {
                CallPassingMode::MutablePlace => {
                    return Some(if place.projections.is_empty() {
                        Stage::Whole
                    } else {
                        Stage::ProjectedPin
                    });
                }
                CallPassingMode::Shared if self.load_needs_operand_pin(place) => {
                    return Some(Stage::SharedPin);
                }
                CallPassingMode::Shared | CallPassingMode::FreshMutableValue => {}
            }
        }
        Self::operand_has_deferred_evaluation(&value.kind).then_some(Stage::Value)
    }

    fn drain_pending_call_operands<'source>(
        &mut self,
        values: &mut [HirValueId],
        pending_sources: &mut impl Iterator<Item = (usize, CallOperand<'source>)>,
        prelude: &mut Vec<HirStatement>,
        draft: &mut CallOperandSiteDraft,
    ) -> Result<(), HirConstructionFailure> {
        use CallOperandStageKind as Stage;
        for (operand, (slot, source)) in values.iter_mut().zip(pending_sources) {
            let (_, mode, source_span) = source.parts()?;
            let Some(kind) = self.call_operand_stage(*operand, mode) else {
                continue;
            };
            let key = self.begin_call_operand_stage(draft, slot)?;
            let (statement, presentation) = match kind {
                Stage::Whole => (
                    self.reserve_whole_call_operand(prelude, key, *operand, source_span),
                    *operand,
                ),
                Stage::ProjectedPin | Stage::SharedPin => {
                    let load = self.unwrap_option_some(*operand);
                    let value = self.module.expressions.expression(load);
                    let HirExpressionKind::Load(place) = value.kind else {
                        unreachable!("Pinning requires a load");
                    };
                    let span = value.span.or(source_span);
                    let pin = if kind == Stage::ProjectedPin {
                        OperandPin::MutableCall
                    } else {
                        OperandPin::SharedCall
                    };
                    let (id, captured) = self.pin_operand(prelude, load, place, span, pin)?;
                    (id, self.rewrap_option_some(*operand, load, captured)?)
                }
                Stage::Value => {
                    let span = self
                        .module
                        .expressions
                        .expression(*operand)
                        .span
                        .or(source_span);
                    self.stage_operand_value(prelude, *operand, span)?
                }
                Stage::FreshMutableValue => unreachable!("Fresh operands are already staged"),
            };
            *operand = presentation;
            self.record_call_operand_stage(key, statement, kind, presentation)?;
        }
        Ok(())
    }

    fn reserve_whole_call_operand(
        &mut self,
        prelude: &mut Vec<HirStatement>,
        key: CallOperandKey,
        operand: HirValueId,
        source_span: Option<SourceSpan>,
    ) -> HirNodeId {
        let span = self
            .module
            .expressions
            .expression(operand)
            .span
            .or(source_span);
        let statement = HirStatement {
            id: self.allocate_node_id(),
            kind: HirStatementKind::ReserveCallOperand { key, operand },
            span,
        };
        let id = statement.id;
        self.side_table.map_statement(span, &statement);
        prelude.push(statement);
        id
    }

    fn begin_call_operand_stage(
        &mut self,
        draft: &mut CallOperandSiteDraft,
        slot: usize,
    ) -> Result<CallOperandKey, InfrastructureFailure> {
        let first = draft.id.is_none();
        let site = draft.insert(self)?;
        if first {
            self.open_call_operand_scope(site);
        }
        Ok(CallOperandKey {
            site,
            abi_slot: checked_operand_coordinate(slot)?,
        })
    }

    fn record_call_operand_stage(
        &mut self,
        key: CallOperandKey,
        statement: HirNodeId,
        kind: CallOperandStageKind,
        presentation: HirValueId,
    ) -> Result<(), InfrastructureFailure> {
        self.side_table
            .call_operands_mut()
            .insert_stage(CallOperandStage {
                key,
                statement,
                kind,
                presentation,
            })
    }
}

pub(super) fn method_receiver<'a>(
    receiver: ExpressionView<'a>,
    call: CallView<'a>,
) -> Result<CallReceiver<'a>, HirConstructionFailure> {
    let access = call.metadata().receiver_access.ok_or_else(|| {
        InfrastructureFailure::hir_transformation("Method receiver has no resolved access mode")
    })?;
    Ok((receiver, access))
}

pub(super) fn receiver_access(requires_mutable: bool) -> CallAccessMode {
    if requires_mutable {
        CallAccessMode::Mutable
    } else {
        CallAccessMode::Shared
    }
}

pub(super) fn hir_map_op_from_builtin(op: MapBuiltinOp) -> HirMapOp {
    match op {
        MapBuiltinOp::Get => HirMapOp::Get,
        MapBuiltinOp::Contains => HirMapOp::Contains,
        MapBuiltinOp::Set => HirMapOp::Set,
        MapBuiltinOp::Remove => HirMapOp::Remove,
        MapBuiltinOp::Clear => HirMapOp::Clear,
        MapBuiltinOp::Length => HirMapOp::Length,
    }
}
