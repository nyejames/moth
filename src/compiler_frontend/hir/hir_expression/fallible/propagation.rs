//! Native fallible call emission and postfix propagation.

use super::super::calls::{CallReceiver, method_receiver, receiver_access};
use super::EmittedFallibleResults;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ArgumentListView, CallView, ExpressionOperationView, ExpressionView, ResolvedCallableTarget,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::expression_store::{HirConstructionFailure, HirValueRange};
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::hir_side_table::CallOperandCallee;
use crate::compiler_frontend::hir::statements::CallOperandSiteId;
use crate::compiler_frontend::hir::terminators::HirFallibleOperation;
use crate::compiler_frontend::source::SourceSpan;

impl<'a> HirBuilder<'a> {
    pub(super) fn lower_invoke_arguments(
        &mut self,
        callee: CallOperandCallee,
        args: ArgumentListView<'_>,
        receiver: Option<CallReceiver<'_>>,
        span: &Option<SourceSpan>,
    ) -> Result<(HirValueRange, Option<CallOperandSiteId>), HirConstructionFailure> {
        let mut lowered = self.lower_call_operands(callee, args, receiver, span)?;
        self.flush_pending_call_prelude(&mut lowered.prelude)?;
        let args = self
            .module
            .expressions
            .append_values(&lowered.values, *span)?;
        Ok((args, lowered.site))
    }

    pub(in crate::compiler_frontend::hir) fn emit_result_call_to_current_block(
        &mut self,
        target: CallTarget,
        args: ArgumentListView<'_>,
        receiver: Option<CallReceiver<'_>>,
        result_type_ids: &[TypeId],
        span: &Option<SourceSpan>,
    ) -> Result<EmittedFallibleResults, HirConstructionFailure> {
        let returns = self.result_call_slots(&target)?;
        let types = returns.success();
        if types != result_type_ids {
            return Err(InfrastructureFailure::hir_transformation(
                "Fallible call success slots mismatch",
            )
            .into());
        }
        let error = returns.error().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::HirConstruction,
                "Fallible call result contract has no error slot",
            )
        })?;
        let (args, site) = self.lower_invoke_arguments(
            CallOperandCallee::Callable(target.clone()),
            args,
            receiver,
            span,
        )?;
        self.emit_fallible_call_operation(
            HirFallibleOperation::Call { target, args },
            site,
            types,
            error,
            span,
        )
    }

    pub(in crate::compiler_frontend::hir::hir_expression) fn emit_result_expression_to_current_block(
        &mut self,
        value: ExpressionView<'_>,
    ) -> Result<EmittedFallibleResults, HirConstructionFailure> {
        let span = value.span();
        match value.operation() {
            ExpressionOperationView::Call(call) => {
                self.emit_resolved_result_call(value, call, None)
            }
            ExpressionOperationView::MethodCall { receiver, call } => {
                self.emit_resolved_result_call(value, call, Some(method_receiver(receiver, call)?))
            }
            ExpressionOperationView::MapBuiltin { receiver, facts, arguments } => {
                let op = super::super::calls::hir_map_op_from_builtin(facts.operation);
                if facts.receiver_requires_mutable != op.requires_mutable_receiver() {
                    return Err(InfrastructureFailure::hir_transformation("Fallible map producer has inconsistent receiver access").into());
                }
                let Some(error_type) = value.error_type() else {
                    return Err(InfrastructureFailure::hir_transformation("Fallible map producer lacks an error channel").into());
                };
                let mut lowered = self.lower_call_operands(
                    CallOperandCallee::Map(op),
                    arguments, Some((receiver, receiver_access(facts.receiver_requires_mutable))), &span,
                )?;
                self.flush_pending_call_prelude(&mut lowered.prelude)?;
                let (&receiver, arguments) = lowered.values.split_first().ok_or_else(|| {
                    InfrastructureFailure::hir_transformation("Fallible map producer lacks a receiver")
                })?;
                let args = self.module.expressions.append_values(arguments, span)?;
                let types = self.lower_call_result_types(value.success_types())?;
                let error = self.lower_type_id(error_type)?;
                self.emit_fallible_call_operation(
                    HirFallibleOperation::MapOp { op, receiver, args }, lowered.site, &types, error, &span,
                )
            }
            ExpressionOperationView::CollectionBuiltin { receiver, facts, arguments } => {
                let Some(error) = value.error_type() else {
                    return Err(InfrastructureFailure::hir_transformation("Fallible collection producer lacks error channel").into());
                };
                self.emit_external_result_call_to_current_block(
                    facts.operation.external_function_id(), arguments,
                    Some((receiver, receiver_access(facts.operation.requires_mutable_receiver()))),
                    value.success_types(), false, error, &span,
                )
            }
            ExpressionOperationView::Cast { source, facts } => match &facts.evidence {
                crate::compiler_frontend::ast::expressions::expression_types::ResolvedCastEvidence::Builtin { policy } =>
                    self.emit_builtin_cast_results(source, facts, *policy, &span),
                crate::compiler_frontend::ast::expressions::expression_types::ResolvedCastEvidence::UserDefined { method_path, .. } => {
                    let target = self.resolve_call_target_or_error(method_path)?;
                    self.emit_user_defined_cast_call_results(target, source, &span)
                }
                _ => Err(InfrastructureFailure::hir_transformation("Unresolved fallible cast evidence").into()),
            },
            _ => Err(InfrastructureFailure::hir_transformation("Unsupported raw fallible producer").into()),
        }
    }

    fn emit_resolved_result_call(
        &mut self,
        value: ExpressionView<'_>,
        call: CallView<'_>,
        receiver: Option<CallReceiver<'_>>,
    ) -> Result<EmittedFallibleResults, HirConstructionFailure> {
        let metadata = call.metadata();
        let span = value.span();
        match metadata.target {
            ResolvedCallableTarget::Function(name) => {
                let target = self.resolve_call_target_or_error(&name)?;
                self.emit_result_call_to_current_block(
                    target,
                    call.arguments(),
                    receiver,
                    value.success_types(),
                    &span,
                )
            }
            ResolvedCallableTarget::Host(id) => {
                let Some(error) = metadata.error_type.or(value.error_type()) else {
                    return Err(InfrastructureFailure::hir_transformation(
                        "Fallible host producer lacks error channel",
                    )
                    .into());
                };
                self.emit_external_result_call_to_current_block(
                    id,
                    call.arguments(),
                    receiver,
                    value.success_types(),
                    metadata.requires_external_float_validation,
                    error,
                    &span,
                )
            }
        }
    }
}
