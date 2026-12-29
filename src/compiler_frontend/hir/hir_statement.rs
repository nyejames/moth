//! HIR Statement Lowering
//!
//! Lowers AST statements and control-flow nodes into explicit HIR blocks, statements, and
//! terminators.
//!
//! ## Diagnostic boundary
//!
//! `InfrastructureFailure::hir_transformation` in this module means an internal
//! HIR transformation or lowering invariant failure only. Function-body terminality is owned by
//! AST; a fallthrough that reaches HIR lowering indicates a compiler invariant failure.

use crate::compiler_frontend::ast::ast_nodes::{
    AstNode, LoopBindings, MultiBindTarget, MultiBindTargetKind, NodeKind, RangeLoopSpec,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExprId, ExpressionStore, ExpressionView, PlaceView,
};

use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalFunctionId};
use crate::compiler_frontend::hir::expression_store::{HirConstructionFailure, HirValueRange};
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatement, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::{
    HirTerminator, classify_assertion_message_evaluation,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;

use crate::hir_log;

pub(super) mod callbacks;
mod control_flow;
mod declarations;
mod entry_start;
pub(super) mod loop_lowering;
mod match_captures;
mod never_call;
mod returns;
mod value_blocks;

#[derive(Clone, Copy)]
pub(super) enum CapturePhase {
    Guard,
    Body,
}

impl CapturePhase {
    fn allows_mutation(self, requested: bool) -> bool {
        requested && matches!(self, Self::Body)
    }
}

impl<'a> HirBuilder<'a> {
    // -------------------------
    //  Top-Level Lowering
    // -------------------------

    // WHAT: routes one top-level AST node into the HIR lowering path that owns it.
    // WHY: declaration registration already built the symbol tables, so top-level lowering should
    //      only accept nodes that materially contribute module/runtime semantics.
    pub(super) fn lower_top_level_node(
        &mut self,
        expressions: &ExpressionStore,
        node: &AstNode,
    ) -> Result<(), HirConstructionFailure> {
        match &node.kind {
            NodeKind::Function(name, signature, body) => {
                self.lower_function_body(expressions, name, signature, body, &node.span)
            }

            NodeKind::EntryStart(signature, body) => {
                self.lower_entry_start_body(expressions, signature, body, &node.span)
            }

            NodeKind::StructDefinition(_, _) => Ok(()),

            NodeKind::Return(_) | NodeKind::ReturnError(_) => Err(InfrastructureFailure::hir_transformation(
                "HIR invariant: Top-level return reached HIR lowering. Returns must appear inside function bodies in well-formed AST.",
            )
            .into()),

            _ => Err(InfrastructureFailure::hir_transformation(format!(
                "HIR invariant: unsupported top-level AST node reached HIR lowering: {:?}",
                node.kind
            ))
            .into()),
        }
    }

    // -------------------------
    //  Function Body Lowering
    // -------------------------

    // WHAT: enters one function's lowering context, lowers its body, then restores builder state.
    // WHY: function lowering needs lexical scope/region/current-function state that must not leak
    //      into the next function.
    pub(super) fn lower_function_body(
        &mut self,
        expressions: &ExpressionStore,
        function_name: &PathId,
        signature: &FunctionSignature,
        body: &[AstNode],
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let function_id = self.resolve_function_id_or_error(function_name)?;

        self.lower_resolved_function_body(expressions, function_id, signature, body, span)
    }

    /// Lower the compiler-owned entry body into its pre-allocated HIR function.
    ///
    /// WHAT: uses the entry `FunctionId` HIR declaration preparation stored on the module.
    /// WHY: the entry has no declaration path, so its body cannot be resolved through the
    ///      name-indexed function table like an authored function.
    pub(super) fn lower_entry_start_body(
        &mut self,
        expressions: &ExpressionStore,
        signature: &FunctionSignature,
        body: &[AstNode],
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let Some(function_id) = self.module.start_function else {
            return Err(InfrastructureFailure::hir_transformation(
                "HIR invariant: the entry body reached HIR lowering without an allocated entry function",
            )
            .into());
        };

        self.lower_resolved_function_body(expressions, function_id, signature, body, span)
    }

    /// Lowers one already-resolved function through the full enter/init/leave lifecycle.
    pub(super) fn lower_resolved_function_body(
        &mut self,
        expressions: &ExpressionStore,
        function_id: FunctionId,
        signature: &FunctionSignature,
        body: &[AstNode],
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        self.enter_function(function_id)?;

        // WHAT: for the entry, allocate the Vec<String> fragment accumulator before lowering.
        // WHY: PushStartRuntimeFragment nodes in the body push to this local; the implicit return
        //      at end of the entry body loads it as the function result.
        self.maybe_initialize_entry_fragment_accumulator(function_id, span)?;

        let lower_result =
            self.lower_function_body_inner(expressions, function_id, signature, body, span);
        self.leave_function();

        lower_result
    }

    fn lower_function_body_inner(
        &mut self,
        expressions: &ExpressionStore,
        function_id: FunctionId,
        signature: &FunctionSignature,
        body: &[AstNode],
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        self.lower_parameter_locals(function_id, signature)?;
        self.lower_statement_sequence(expressions, body)?;

        let current_block = self.current_block_id_or_error()?;
        if self.block_has_explicit_terminator(current_block)? {
            return Ok(());
        }

        // A declared Never body must diverge. AST terminality validation rejects fallthrough, so
        // no implicit return is emitted here: a surviving fallthrough is an internal invariant
        // failure rather than an ordinary empty success return.
        if self
            .function_by_id_or_error(function_id)?
            .return_contract
            .is_never()
        {
            return Err(InfrastructureFailure::hir_transformation(
                "HIR lowering reached a Never function body after AST terminality validation",
            )
            .into());
        }

        if self
            .function_by_id_or_error(function_id)?
            .return_contract
            .ordinary()
            .is_some_and(|returns| returns.success().is_empty())
        {
            self.emit_terminator(
                current_block,
                HirTerminator::Return(HirValueRange::empty()),
                span,
            )?;
            return Ok(());
        }

        // WHAT: the compiler-owned entry has an implicit return of the fragment vec accumulator.
        // WHY: the body contains only PushStartRuntimeFragment nodes with no explicit return;
        //      the return type is Vec<String> which the builder consumes as the fragment list.
        if self.maybe_emit_entry_fragment_return(function_id, current_block, span)? {
            return Ok(());
        }

        // AST terminality validation should have rejected any function that can reach this point.
        // A fallthrough here is therefore an internal compiler invariant failure, not a user
        // diagnostic.
        Err(InfrastructureFailure::hir_transformation(
            "HIR lowering reached a non-terminal function body after AST terminality validation",
        )
        .into())
    }

    // -------------------------
    //  Statement Lowering
    // -------------------------

    // WHAT: lowers a run of AST statements until a terminating control-flow edge is emitted.
    // WHY: once a block has an explicit terminator, later statements in the sequence are dead for
    //      the current CFG path and must not be appended. They remain selected source, so their
    //      calls and fast range guards are recorded as constraint evidence before the sequence
    //      stops lowering.
    pub(crate) fn lower_statement_sequence(
        &mut self,
        expressions: &ExpressionStore,
        nodes: &[AstNode],
    ) -> Result<(), HirConstructionFailure> {
        for (index, node) in nodes.iter().enumerate() {
            let current_block = self.current_block_id_or_error()?;
            if self.block_has_explicit_terminator(current_block)? {
                self.record_skipped_statement_evidence(expressions, &nodes[index..])?;
                break;
            }

            self.lower_statement_node(expressions, node)?;
        }

        Ok(())
    }

    // WHAT: lowers one AST statement node into HIR statements, blocks, or terminators.
    // WHY: statement lowering is the control-flow dispatcher for the builder and centralizes the
    //      mapping from AST statement kinds to explicit HIR form.
    pub(crate) fn lower_statement_node(
        &mut self,
        expressions: &ExpressionStore,
        node: &AstNode,
    ) -> Result<(), HirConstructionFailure> {
        self.log_statement_input(node);

        let result = match &node.kind {
            NodeKind::VariableDeclaration(var) => {
                self.lower_variable_declaration_statement(expressions, var, &node.span, node.span)
            }

            NodeKind::Assignment { target, value } => self.lower_assignment_statement(
                expressions.place(*target)?,
                expressions.view(*value)?,
                &node.span,
                node.span,
            ),

            NodeKind::MultiBind { targets, value } => {
                self.lower_multi_bind_statement(targets, expressions.view(*value)?, node.span)
            }

            NodeKind::ExpressionStatement(expr) => {
                self.lower_expression_statement(expressions.view(*expr)?, &node.span, node.span)
            }

            NodeKind::NeverCall(call) => {
                self.lower_never_call_statement(expressions, call, node.span)
            }

            NodeKind::Return(values) => {
                self.lower_return_statement(expressions, values, &node.span, node.span)
            }

            NodeKind::ReturnError(value) => {
                self.lower_error_return_statement(expressions.view(*value)?, &node.span, node.span)
            }

            NodeKind::If(condition, then_body, else_body, _) => self.lower_if_statement(
                expressions,
                expressions.view(*condition)?,
                then_body,
                else_body.as_deref(),
                &node.span,
                node.span,
            ),

            NodeKind::WhileLoop(condition, body) => self.lower_while_statement(
                expressions,
                expressions.view(*condition)?,
                body,
                &node.span,
                node.span,
            ),

            NodeKind::Break => self.lower_break_statement(&node.span, node.span),

            NodeKind::Continue => self.lower_continue_statement(&node.span, node.span),

            NodeKind::Match {
                scrutinee,
                arms,
                default,
                exhaustiveness,
            } => self.lower_match_statement(
                expressions,
                expressions.view(*scrutinee)?,
                arms,
                default.as_deref(),
                *exhaustiveness,
                &node.span,
                node.span,
            ),

            NodeKind::LexicalScope {
                body,
                condition_provenance,
            } => self.lower_lexical_scope(expressions, body, condition_provenance, &node.span),

            NodeKind::StructDefinition(_, _) => Ok(()),

            NodeKind::RangeLoop {
                bindings,
                range,
                body,
            } => self.lower_range_loop_statement(
                expressions,
                bindings,
                range,
                body,
                &node.span,
                node.span,
            ),

            NodeKind::CollectionLoop {
                bindings,
                iterable,
                step,
                body,
            } => self.lower_collection_loop_statement(
                bindings,
                expressions.view(*iterable)?,
                *step,
                body,
                &node.span,
                node.span,
            ),

            NodeKind::ThenValue(produced_values) => {
                self.lower_then_value_statement(expressions, produced_values, &node.span, node.span)
            }

            NodeKind::Assert { condition, message } => self.lower_assert_statement(
                expressions.view(*condition)?,
                expressions.view(*message)?,
                &node.span,
                node.span,
            ),

            NodeKind::PushStartRuntimeFragment(expr) => {
                // WHAT: lower a top-level runtime template push into a PushRuntimeFragment HIR statement.
                // WHY: the fragment accumulator local was allocated at function entry; each
                //      PushStartRuntimeFragment appends one evaluated string to it.
                let Some(vec_local) = self.entry_fragment_vec_local else {
                    return Err(InfrastructureFailure::hir_transformation("PushStartRuntimeFragment encountered outside the compiler-owned entry — no fragment vec local is active").into());
                };

                let value =
                    self.lower_expression_value_to_current_block(expressions.view(*expr)?)?;
                self.emit_statement_kind_with_span(
                    HirStatementKind::PushRuntimeFragment { vec_local, value },
                    &node.span,
                    node.span,
                )
            }

            _ => {
                return Err(InfrastructureFailure::hir_transformation(format!(
                    "Unsupported AST statement node during HIR lowering: {:?}",
                    node.kind
                ))
                .into());
            }
        };

        if result.is_ok() {
            self.log_statement_output(node);
        }

        result
    }

    // -------------------------
    //  Variable Lowering
    // -------------------------

    fn lower_assignment_statement(
        &mut self,
        target: PlaceView<'_>,
        value: ExpressionView<'_>,
        span: &Option<SourceSpan>,
        statement_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let (target_prelude, target_place) = self.lower_place_expression_to_hir_place(target)?;

        for prelude in target_prelude {
            self.emit_statement_to_current_block(prelude)?;
        }

        // A compound-assignment target is a side-effect-free local/field place. Its synthetic
        // RHS reads that place once; checked arithmetic or store conversion may split control
        // flow, so this single update is emitted only in the success continuation.
        let lowered_value = self.lower_expression_value_to_current_block(value)?;

        // Authored assignment: the statement span covers the whole `target = value` operation.
        // Place-lowering preludes above keep their own expression spans; only this Write
        // carries the statement span.
        self.emit_statement_kind_with_span(
            HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(target_place),
                value: lowered_value,
            },
            span,
            statement_span,
        )
    }

    fn lower_multi_bind_statement(
        &mut self,
        targets: &[MultiBindTarget],
        value: ExpressionView<'_>,
        statement_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        // Save every RHS slot before changing existing targets, preserving swaps and aliases.
        if targets.len() < 2 {
            return Err(InfrastructureFailure::hir_transformation(
                "Single-target bind unexpectedly reached multi-bind lowering",
            )
            .into());
        }

        let rhs_values = self.lower_expression_results_to_current_block(value)?;
        let success_types = value.success_types();

        if success_types.len() != targets.len() || rhs_values.len() != targets.len() {
            return Err(InfrastructureFailure::hir_transformation(
                "Multi-bind slot arity does not match lowered result channels",
            )
            .into());
        }

        let mut write_targets = Vec::with_capacity(targets.len());
        let mut staged_results = Vec::with_capacity(targets.len());
        for (slot_index, bind_target) in targets.iter().enumerate() {
            let slot_type = self.lower_type_id(success_types[slot_index])?;
            let target_type = self.lower_type_id(bind_target.type_id)?;

            if slot_type != target_type {
                return Err(InfrastructureFailure::hir_transformation(format!(
                    "Lowered multi-bind slot type mismatch at index {}",
                    slot_index
                ))
                .into());
            }

            let target = match bind_target.kind {
                MultiBindTargetKind::Declaration => self
                    .allocate_named_local(
                        bind_target.id.to_owned(),
                        target_type,
                        bind_target.value_mode.is_mutable(),
                        bind_target.span,
                    )
                    .map(HirWriteTarget::DefineLocal)?,
                MultiBindTargetKind::Assignment => {
                    let Some(local_id) = self.local_for(&bind_target.id)? else {
                        return Err(InfrastructureFailure::hir_transformation(format!(
                            "Multi-bind assignment target '{}' is missing from local bindings",
                            self.symbol_name_for_diagnostics(&bind_target.id)
                        ))
                        .into());
                    };
                    self.note_capture_write(local_id, &[target_type]);

                    let Some((block_index, local_index)) =
                        self.local_index_by_id.get(&local_id).copied()
                    else {
                        return Err(InfrastructureFailure::hir_transformation(
                            "Multi-bind assignment target local is not registered in HIR blocks",
                        )
                        .into());
                    };

                    let local = &self.module.blocks[block_index].locals[local_index];
                    if !local.mutable {
                        return Err(InfrastructureFailure::hir_transformation(format!(
                            "Multi-bind assignment target '{}' lowered as immutable local",
                            self.symbol_name_for_diagnostics(&bind_target.id)
                        ))
                        .into());
                    }

                    if local.ty != target_type {
                        return Err(InfrastructureFailure::hir_transformation(format!(
                            "Multi-bind assignment target '{}' lowered with mismatched local type",
                            self.symbol_name_for_diagnostics(&bind_target.id)
                        ))
                        .into());
                    }

                    HirWriteTarget::AssignPlace(HirPlace::local(local_id))
                }
            };

            let slot_region = self.current_region_or_error()?;
            let slot_value = rhs_values[slot_index];

            let staged_local = self.allocate_temp_local(slot_type, None)?;
            self.emit_statement_kind(
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(staged_local),
                    value: slot_value,
                },
                &bind_target.span,
            )?;
            let staged_value = self.make_expression(
                &bind_target.span,
                HirExpressionKind::Load(HirPlace::local(staged_local)),
                slot_type,
                ValueKind::RValue,
                slot_region,
            )?;

            write_targets.push(target);
            staged_results.push(staged_value);
        }

        // Evaluate every result slot into a fresh temporary before updating any existing target.
        // This preserves simultaneous multi-bind reads when an earlier write aliases a later
        // result's allocation.
        for (bind_target, (target, value)) in targets
            .iter()
            .zip(write_targets.into_iter().zip(staged_results))
        {
            // Authored per-slot bind: each target carries its own binding span. Fall back
            // to the statement span only when the target is identity-free.
            self.emit_statement_kind_with_span(
                HirStatementKind::Write { target, value },
                &bind_target.span,
                bind_target.span.or(statement_span),
            )?;
        }

        Ok(())
    }

    fn lower_expression_statement(
        &mut self,
        expression: ExpressionView<'_>,
        span: &Option<SourceSpan>,
        statement_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let values = self.lower_expression_results_to_current_block(expression)?;
        for value in values {
            self.emit_statement_kind_with_span(
                HirStatementKind::Expr(value),
                span,
                statement_span.or(expression.span()),
            )?;
        }
        Ok(())
    }

    /// Reads a statement condition's folded `Bool` value from the shared constant store.
    ///
    /// WHY: HIR lowering must classify assertion, `if` and loop conditions exactly as AST
    /// selection and exit analysis did, through the same folded-Bool authority.
    pub(super) fn folded_bool_condition(&self, condition: ExpressionView<'_>) -> Option<bool> {
        self.module_const_values.folded_bool_value(condition)
    }

    // -------------------------
    //  Assert Statement
    // -------------------------

    /// Lower an `assert` statement into HIR control flow.
    ///
    /// WHAT: turns `assert(condition)` or `assert(condition, "message")` into explicit CFG.
    /// WHY: `assert(false, ...)` must be statically terminal; dynamic conditions branch to a
    ///      failure block that terminates with `AssertFailure`.
    fn lower_assert_statement(
        &mut self,
        condition: ExpressionView<'_>,
        message: ExpressionView<'_>,
        span: &Option<SourceSpan>,
        statement_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        // Statically known false → immediate assertion failure, no pass block needed.
        if self.folded_bool_condition(condition) == Some(false) {
            let message_value = self.lower_expression_value_to_current_block(message)?;
            let failure_block = self.current_block_id_or_error()?;
            return self.emit_terminator_with_span(
                failure_block,
                HirTerminator::AssertFailure {
                    message_evaluation: classify_assertion_message_evaluation(
                        &self.module.expressions,
                        message_value,
                    ),
                    message: message_value,
                },
                span,
                statement_span,
            );
        }

        // Statically known true → no runtime effect.
        if self.folded_bool_condition(condition) == Some(true) {
            return Ok(());
        }

        // Dynamic condition: lower it, then branch to pass / failure blocks.
        let condition_value = self.lower_expression_value_to_current_block(condition)?;
        let condition_block = self.current_block_id_or_error()?;

        let parent_region = self.current_region_or_error()?;
        let pass_region = self.create_child_region(parent_region);
        let failure_region = self.create_child_region(parent_region);
        let pass_block = self.create_block(pass_region, span, "assert-pass");
        let failure_block = self.create_block(failure_region, span, "assert-fail");

        // Authored assert header: the condition branch carries the statement span so
        // diagnostics can point at the authored `assert(...)`.
        self.emit_terminator_with_span(
            condition_block,
            HirTerminator::If {
                condition: condition_value,
                then_block: pass_block,
                else_block: failure_block,
            },
            span,
            statement_span.or(condition.span()),
        )?;
        self.log_control_flow_edge(condition_block, pass_block, "assert.true");
        self.log_control_flow_edge(condition_block, failure_block, "assert.false");

        self.set_current_block(failure_block)?;
        let message_value = self.lower_expression_value_to_current_block(message)?;
        let failure_tail_block = self.current_block_id_or_error()?;
        self.emit_terminator_with_span(
            failure_tail_block,
            HirTerminator::AssertFailure {
                message_evaluation: classify_assertion_message_evaluation(
                    &self.module.expressions,
                    message_value,
                ),
                message: message_value,
            },
            span,
            statement_span,
        )?;

        Ok(self.set_current_block(pass_block)?)
    }

    // -------------------------
    //  Loop Statements
    // -------------------------

    fn lower_range_loop_statement(
        &mut self,
        expressions: &ExpressionStore,
        bindings: &LoopBindings,
        range: &RangeLoopSpec,
        body: &[AstNode],
        span: &Option<SourceSpan>,
        statement_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        // Loop lowering is intentionally split into a dedicated submodule to keep this file
        // focused on statement dispatch and shared lowering helpers.
        self.lower_range_loop_statement_impl(
            expressions,
            bindings,
            range,
            body,
            span,
            statement_span,
        )
    }

    fn lower_collection_loop_statement(
        &mut self,
        bindings: &LoopBindings,
        iterable: ExpressionView<'_>,
        step: Option<ExprId>,
        body: &[AstNode],
        span: &Option<SourceSpan>,
        statement_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        self.lower_collection_loop_statement_impl(
            bindings,
            iterable,
            step,
            body,
            span,
            statement_span,
        )
    }

    // -------------------------
    //  Statement Emission
    // -------------------------

    pub(super) fn emit_statement_kind(
        &mut self,
        kind: HirStatementKind,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        self.emit_statement_kind_with_span(kind, span, None)
    }

    pub(super) fn emit_statement_kind_with_span(
        &mut self,
        kind: HirStatementKind,
        span: &Option<SourceSpan>,
        authored_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let statement = self.make_statement_with_span(kind, *span, authored_span);
        self.emit_statement_to_current_block(statement)
    }

    pub(super) fn emit_generated_collection_call(
        &mut self,
        operation: ExternalFunctionId,
        args: HirValueRange,
        results: Vec<HirLocalDestination>,
        span: Option<SourceSpan>,
        authored_span: Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let statement = self.make_statement_with_span(
            HirStatementKind::Call {
                target: CallTarget::External(operation),
                args,
                results,
            },
            span,
            authored_span,
        );
        self.side_table
            .record_generated_collection_call(statement.id);
        self.emit_statement_to_current_block(statement)
    }

    fn make_statement_with_span(
        &mut self,
        kind: HirStatementKind,
        span: Option<SourceSpan>,
        authored_span: Option<SourceSpan>,
    ) -> HirStatement {
        let statement = HirStatement {
            id: self.allocate_node_id(),
            kind,
            span: authored_span,
        };

        // A generated statement becomes authored when the operation it realises names a source
        // position, so that position is also its reversible AST origin. Authored statements keep
        // their AST node span as the origin and carry the exact diagnostic span separately.
        self.side_table
            .map_statement(span.or(authored_span), &statement);
        statement
    }

    // -------------------------
    //  Diagnostics & Logging
    // -------------------------

    fn log_statement_input(&self, _node: &AstNode) {
        hir_log!(format!("[HIR][Stmt] Lowering {:?}", _node.kind));
    }

    fn log_statement_output(&self, _node: &AstNode) {
        hir_log!(format!("[HIR][Stmt] Lowered {:?}", _node.kind));
    }

    fn log_block_created(&self, _block_id: BlockId, _label: &str, _span: &Option<SourceSpan>) {
        hir_log!(format!(
            "[HIR][CFG] Created block {} ({}) @ {:?}",
            _block_id, _label, _span
        ));
    }

    fn log_control_flow_edge(&self, _from: BlockId, _to: BlockId, _label: &str) {
        hir_log!(format!("[HIR][CFG] Edge {} -> {} ({})", _from, _to, _label));
    }

    fn log_terminator_emitted(
        &self,
        _block_id: BlockId,
        _terminator: &HirTerminator,
        _span: &Option<SourceSpan>,
    ) {
        hir_log!(format!(
            "[HIR][CFG] Terminator for {} @ {:?}: {}",
            _block_id,
            _span,
            _terminator.display_with_context(
                &crate::compiler_frontend::hir::hir_display::HirDisplayContext::new(
                    self.string_table,
                    self.path_fork,
                )
                .with_side_table(&self.side_table)
                .with_type_environment(&self.type_environment),
                &self.module.expressions,
            )
        ));
    }
}
