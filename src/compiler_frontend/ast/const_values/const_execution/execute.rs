//! The bounded typed-AST frame machine.
//!
//! WHAT: executes prepared const instructions and typed expressions with explicit heap frames,
//!       call depth and budget charges. It owns expression evaluation, range/collection loop
//!       bindings and the TIR template-folding adapter.
//! WHY: a const call can execute before HIR exists. One frame machine sequences the interpreter
//!      context and reuses declaration-time instruction compilation for every call.
//! MUST NOT: decide whether a body is eligible or rewrite an unreachable AST.

use super::{
    ConstFunctionExecutable, ResolvedPlaceProjection,
    budget::{
        CallDepthRefusal, ExecutionBudget, MAX_CALL_DEPTH, MAX_EXPRESSION_DEPTH, MAX_HANDLER_DEPTH,
        MAX_LOOP_ITERATIONS, ScratchVec, charge_new_value_text,
    },
    instructions::{ConstInstruction, ConstInstructionKind, ConstMatchArm, ValueReceiver},
    labels,
    places::{
        fallible_handler_error_binding, successful_inner_expression, unwrap_fallible_expression,
    },
    rewrite::RewriteOutput,
    state::{
        ActiveHandler, ConstExecutionServices, ConstInterpreter, ExecutionState, FrameBindings,
        FrameOutcome,
    },
    storage::{LiveBinding, LiveValue, Permission},
    values::{
        attach_live_provenance, expression_with_value, hard_limit_error, scalar_result_ast_bytes,
        stage_result_provenance, template_error, unsupported_error,
    },
};
use crate::compiler_frontend::ast::ast_nodes::{LoopBindings, MultiBindTargetKind, RangeLoopSpec};
use crate::compiler_frontend::ast::const_eval::{
    ConstBudgetCategory, ConstBudgetExhaustion, ConstBudgetUnit, ConstantFoldError,
    OwnedConstCallSite,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExprId, ExpressionOperationView, PlaceId, SuccessShape,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::statements::value_production::expression_build::{
    constant_result_block_slots, validate_result_slots,
};
use crate::compiler_frontend::ast::statements::value_production::types::{
    ValueBlock, optional_cast_catch_target,
};
use crate::compiler_frontend::ast::templates::template::TemplateConstValueKind;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    ConstRangeCursor, TemplateBindingValue, const_iteration_index,
};
use crate::compiler_frontend::ast::templates::template_folding::{
    RequiredCallSiteRewriter, TemplateEmission, TirSiteInputs,
};
use crate::compiler_frontend::ast::templates::tir::{
    TemplatePreparationMode, TemplatePreparationOutcome, TemplateTirPhase, TirView,
    fold_prepared_template, prepare_tir_view_with_source_scope_and_bindings,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::invalid_template_structure;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, CompilerStage, InvalidTemplateStructureReason,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::rc::Rc;

/// One suspended loop or program frame in the iterative interpreter.
enum ExecFrame {
    Program {
        instructions: Rc<[ConstInstruction]>,
        ip: usize,
    },
    While {
        condition: ExprId,
        body: Rc<[ConstInstruction]>,
    },
    Range {
        cursor: ConstRangeCursor,
        loop_bindings: Box<LoopBindings>,
        body: Rc<[ConstInstruction]>,
        span: Option<SourceSpan>,
    },
    Collection(CollectionFrame),
    /// The receiver of an active value block. The branch's `then` unwinds to it; `return`,
    /// `break` and `continue` discard it with the frames above their own target.
    ValueBlock(Rc<ValueReceiver>),
}

/// One active collection-loop frame.
struct CollectionFrame {
    iterable: LiveValue,
    next: usize,
    end: usize,
    span: Option<SourceSpan>,
    loop_bindings: Box<LoopBindings>,
    body: Rc<[ConstInstruction]>,
}

/// Why one instruction stream is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameMode {
    /// A const function body: falling off the end without a `return` is an unsupported body.
    FunctionBody,
    /// A selected catch handler body: the enclosing expression owns the continuation.
    HandlerBody,
}

impl ConstInterpreter<'_> {
    /// Run one prepared function body with freshly bound parameters.
    ///
    /// `body` is the executable's identity in the executables table. Call sites inside it resolve
    /// their authored owner through that identity; `None` covers direct executor entry that has no
    /// table row.
    pub(super) fn execute_body(
        &mut self,
        body: Option<PathId>,
        executable: &ConstFunctionExecutable,
        mut parameter_values: FrameBindings,
    ) -> Result<ScratchVec<LiveValue>, ConstantFoldError> {
        let saved_handler_bodies = self.state.handler_bodies.take();
        let saved_body = std::mem::replace(&mut self.state.current_body, body);
        // The budget span names the source that spends the allowance. A callee leaves its last
        // instruction there, and its first frame charges before reading its own instruction span,
        // so enter the callee's source now and restore the caller's span on unwind. Otherwise a
        // refusal on entry or after return pairs one body's span with the other body's donor.
        let saved_span = self.budget.span;
        self.budget.span = executable
            .instructions
            .first()
            .and_then(|instruction| instruction.span);
        self.state.handler_bodies = Some(Rc::clone(&executable.handler_bodies));
        let result = self.execute_frames(
            &executable.instructions,
            FrameMode::FunctionBody,
            &mut parameter_values,
        );
        self.state.handler_bodies = saved_handler_bodies;
        self.state.current_body = saved_body;
        self.budget.span = saved_span;
        let result = result
            .map_err(|error| attach_donor_identity(error, executable.donor_identity.as_ref()))?;
        match result {
            FrameOutcome::Return(slots) => Ok(slots),
            _ => Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "const control transfer escaped its function",
            )
            .into()),
        }
    }

    /// Run a selected catch in isolation, with transfers reported to the enclosing frame.
    pub(super) fn execute_handler_body(
        &mut self,
        instructions: &Rc<[ConstInstruction]>,
        bindings: &mut FrameBindings,
    ) -> Result<FrameOutcome, ConstantFoldError> {
        if self.state.handler_depth >= MAX_HANDLER_DEPTH {
            return Err(hard_limit_error(
                self.budget.span,
                ConstBudgetCategory::Work,
                ConstBudgetUnit::HandlerLevels,
                MAX_HANDLER_DEPTH,
            ));
        }
        self.state.handler_depth += 1;
        let result = self.execute_frames(instructions, FrameMode::HandlerBody, bindings);
        self.state.handler_depth -= 1;
        result
    }

    /// Run one instruction stream with its own expression-recovery context.
    ///
    /// Callers receive any frame outcome explicitly; their in-flight handler state is restored
    /// even on failure. Depths remain shared to bound native recursion.
    fn execute_frames(
        &mut self,
        instructions: &Rc<[ConstInstruction]>,
        mode: FrameMode,
        bindings: &mut FrameBindings,
    ) -> Result<FrameOutcome, ConstantFoldError> {
        let saved_handler = std::mem::take(&mut self.state.active_handler);
        let saved_outcome = self.state.outcome.take();
        let result = self.run_frames(instructions, mode, bindings);
        self.state.active_handler = saved_handler;
        self.state.outcome = saved_outcome;
        result
    }

    /// Run the frame machine until it returns, falls through, or hits a refusal.
    fn run_frames(
        &mut self,
        instructions: &Rc<[ConstInstruction]>,
        mode: FrameMode,
        bindings: &mut FrameBindings,
    ) -> Result<FrameOutcome, ConstantFoldError> {
        let mut frames = ScratchVec::from_item(
            ExecFrame::Program {
                instructions: Rc::clone(instructions),
                ip: 0,
            },
            self.budget,
        )?;

        while let Some(frame) = frames.pop() {
            self.budget.step()?;
            match frame {
                ExecFrame::Program { instructions, ip } => {
                    if ip >= instructions.len() {
                        continue;
                    }
                    let instruction = &instructions[ip];
                    self.budget.span = instruction.span;
                    // The frame just popped already reserved space for this continuation.
                    frames.push_reserved(ExecFrame::Program {
                        instructions: Rc::clone(&instructions),
                        ip: ip + 1,
                    });
                    self.execute_instruction(&instruction.kind, &mut frames, bindings)?;
                }
                ExecFrame::While { condition, body } => {
                    self.run_while_frame(condition, body, &mut frames, bindings)?;
                }
                ExecFrame::Range {
                    cursor,
                    loop_bindings,
                    body,
                    span,
                } => {
                    self.run_range_frame(cursor, loop_bindings, body, span, &mut frames, bindings)?;
                }
                ExecFrame::Collection(frame) => {
                    self.run_collection_frame(frame, &mut frames, bindings)?;
                }
                ExecFrame::ValueBlock(_) => {
                    // The AST rejects a producing branch that can fall through.
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "const value block branch finished without producing its values",
                    )
                    .into());
                }
            }
            if let Some(outcome) = self.state.outcome.take() {
                let keep_loop = match outcome {
                    FrameOutcome::Return(_) | FrameOutcome::Recovered(_) => return Ok(outcome),
                    FrameOutcome::Break => false,
                    FrameOutcome::Continue => true,
                };
                if let Some(index) = nearest_loop(&frames) {
                    frames.truncate(index + usize::from(keep_loop));
                } else {
                    // A handler can target a loop in its enclosing frame stream.
                    return Ok(outcome);
                }
            }
        }

        match mode {
            FrameMode::HandlerBody => Ok(FrameOutcome::Recovered(ScratchVec::new())),
            FrameMode::FunctionBody => Err(unsupported_error(
                labels::WITHOUT_FINAL_RETURN,
                None,
                self.string_table,
            )),
        }
    }

    /// Run one instruction.
    fn execute_instruction(
        &mut self,
        instruction: &ConstInstructionKind,
        frames: &mut ScratchVec<ExecFrame>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        match instruction {
            ConstInstructionKind::Bind {
                path,
                expression,
                value_mode,
            } => self.execute_bind(*path, *expression, *value_mode, bindings)?,
            ConstInstructionKind::BindValue {
                path,
                value,
                value_mode,
            } => {
                let value = self.materialize_value(*value, Permission::from(*value_mode))?;
                self.bind_slot(bindings, *path, value, Permission::from(*value_mode))?;
            }
            ConstInstructionKind::Assign { place, expression } => {
                self.execute_assign(*place, *expression, bindings)?;
            }
            ConstInstructionKind::Eval(expression) => {
                // A collection mutation has at most one slot, so a several-slot statement is a
                // discarded const call.
                let view = self.builder.view(*expression)?;
                if matches!(view.success_shape(), SuccessShape::Multiple(_))
                    || matches!(
                        view.operation(),
                        ExpressionOperationView::ValueBlock(ValueBlock::LexicalScope(block))
                            if block.folded_result
                    )
                {
                    self.evaluate_result_block(*expression, bindings)?;
                } else if !self.execute_collection_mutation(*expression, bindings)? {
                    self.evaluate_expression(*expression, bindings)?;
                }
            }
            ConstInstructionKind::If {
                condition,
                then_body,
                else_body,
            } => self.execute_if(*condition, then_body, else_body, frames, bindings)?,
            ConstInstructionKind::Match {
                scrutinee,
                arms,
                default,
            } => self.execute_match(*scrutinee, arms, default.as_ref(), frames, bindings)?,
            ConstInstructionKind::While { condition, body } => {
                self.execute_while(*condition, body, frames, bindings)?;
            }
            ConstInstructionKind::Range {
                bindings: loop_bindings,
                range,
                body,
                span,
            } => self.execute_range_loop(loop_bindings, range, body, *span, frames, bindings)?,
            ConstInstructionKind::Collection {
                bindings: loop_bindings,
                iterable,
                body,
                span,
            } => self.execute_collection_loop(
                loop_bindings,
                *iterable,
                body,
                *span,
                frames,
                bindings,
            )?,
            ConstInstructionKind::Return(values) | ConstInstructionKind::Recover(values) => {
                if let Some(slots) = self.evaluate_value_slots(values, bindings)? {
                    self.state.outcome = Some(match instruction {
                        ConstInstructionKind::Return(_) => FrameOutcome::Return(slots),
                        _ => FrameOutcome::Recovered(slots),
                    });
                }
            }
            ConstInstructionKind::MultiBind {
                expression,
                receiver,
            } => {
                if let Some(slots) =
                    self.evaluate_value_slots(std::slice::from_ref(expression), bindings)?
                {
                    self.receive_values(receiver, slots, bindings)?;
                }
            }
            ConstInstructionKind::ValueBlock { body, receiver } => {
                frames.push(ExecFrame::ValueBlock(Rc::clone(receiver)), self.budget)?;
                frames.push(
                    ExecFrame::Program {
                        instructions: Rc::clone(body),
                        ip: 0,
                    },
                    self.budget,
                )?;
            }
            ConstInstructionKind::Then(values) => {
                self.execute_then(values, frames, bindings)?;
            }
            ConstInstructionKind::Break => self.state.outcome = Some(FrameOutcome::Break),
            ConstInstructionKind::Continue => self.state.outcome = Some(FrameOutcome::Continue),
            ConstInstructionKind::Assert { condition, message } => {
                self.execute_assert(*condition, *message, bindings)?;
            }
        }
        Ok(())
    }

    /// Bind one declaration, recording a mutable alias target when the value names a place.
    fn execute_bind(
        &mut self,
        path: PathId,
        expression: ExprId,
        value_mode: ValueMode,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let permission = Permission::from(value_mode);
        let span = self.builder.view(expression)?.span();
        if permission.is_writable()
            && let Some((root, place)) = self.resolve_live_place(expression, bindings)?
        {
            self.budget.span = span;
            let target = self
                .state
                .storage
                .check_place(place, self.budget)
                .map_err(|error| self.storage_error(error, span))?;
            if !target.permission.is_writable() {
                return Err(self.mutable_access_error(root, span));
            }
            let entry = bindings.prepare(path, self.budget)?;
            let site = self.access_site(span);
            let alias = self.state.storage.acquire_alias(place, site, self.budget)?;
            entry.install(alias);
        } else if let Some(value) = self.evaluate_expression(expression, bindings)? {
            self.budget.span = span;
            self.bind_slot(bindings, path, value, permission)?;
        }
        Ok(())
    }

    /// Evaluate a place operand once. An independent slot can receive a new
    /// place relationship, while an existing alias always writes through.
    fn execute_assign(
        &mut self,
        place: PlaceId,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let source = self.resolve_live_place(expression, bindings)?;
        let Some(value) = (if let Some((_, source)) = source {
            Some(self.read_place(source, self.builder.view(expression)?.span())?)
        } else {
            self.evaluate_expression(expression, bindings)?
        }) else {
            return Ok(());
        };
        let Some((root, projections)) = self.evaluate_place_projections(place, bindings)? else {
            return Ok(());
        };
        let span = self.builder.place(place)?.metadata().span;
        if projections.is_empty()
            && let Some(LiveBinding::Slot(target)) = bindings.get(&root).copied()
            && let Some((source_root, source)) = source
        {
            if !target.permission.is_writable() || !source.permission.is_writable() {
                return Err(self.mutable_access_error(source_root, span));
            }
            self.budget.span = span;
            let site = self.access_site(span);
            if self
                .state
                .storage
                .rebind_to_place(target, source, site, self.budget)?
            {
                bindings.restore(root, Some(LiveBinding::Alias(target)));
            }
            return Ok(());
        }
        self.validate_live_value(value, span)?;
        self.write_through(root, &projections, value, span, bindings)
    }

    fn assign_value(
        &mut self,
        place: PlaceId,
        value: LiveValue,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let Some((root, projections)) = self.evaluate_place_projections(place, bindings)? else {
            return Ok(());
        };
        let span = self
            .builder
            .place(place)
            .ok()
            .and_then(|view| view.metadata().span);
        self.validate_live_value(value, span)?;
        self.write_through(root, &projections, value, span, bindings)
    }

    /// Replace a cell or an interior edge using its own permission.
    fn write_through(
        &mut self,
        root: PathId,
        projections: &[ResolvedPlaceProjection],
        value: LiveValue,
        span: Option<SourceSpan>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let Some(binding) = bindings.get(&root).copied() else {
            if projections.is_empty() {
                self.budget.span = span;
                return self.install_binding(bindings, root, value, Permission::Writable);
            }
            return Err(unsupported_error(
                labels::ASSIGNMENT_TARGET,
                span,
                self.string_table,
            ));
        };
        let Some(place) = self.project_live_place(binding.place(), projections, span)? else {
            return Err(unsupported_error(
                labels::ASSIGNMENT_TARGET,
                span,
                self.string_table,
            ));
        };
        if !place.permission.is_writable() {
            return Err(self.mutable_access_error(root, span));
        }
        if !self.replace_live_place(place, value, span)? {
            return Err(unsupported_error(
                labels::ASSIGNMENT_TARGET,
                span,
                self.string_table,
            ));
        }
        Ok(())
    }

    /// Complete the innermost value block. Every slot is read before the receiver writes any
    /// target, so a later slot never observes an earlier target's update.
    fn execute_then(
        &mut self,
        values: &[ExprId],
        frames: &mut ScratchVec<ExecFrame>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let Some(slots) = self.evaluate_value_slots(values, bindings)? else {
            return Ok(());
        };
        let receiver = loop {
            match frames.pop() {
                Some(ExecFrame::ValueBlock(receiver)) => break receiver,
                Some(_) => {}
                None => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "const `then` ran outside its value block",
                    )
                    .into());
                }
            }
        };
        self.receive_values(&receiver, slots, bindings)
    }

    /// Deliver a value block's slots to its receiving site. A return receiver ends the frame
    /// stack; every other receiver writes its targets and keeps executing.
    fn receive_values(
        &mut self,
        receiver: &ValueReceiver,
        mut slots: ScratchVec<LiveValue>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        match receiver {
            ValueReceiver::Declaration { path, value_mode } => {
                let [value] = slots[..] else {
                    return Err(receiver_slot_mismatch());
                };
                self.bind_slot(bindings, *path, value, Permission::from(*value_mode))?;
            }
            ValueReceiver::Assignment(place) => {
                let [value] = slots[..] else {
                    return Err(receiver_slot_mismatch());
                };
                self.assign_value(*place, value, bindings)?;
            }
            ValueReceiver::MultiBind(targets) => {
                if targets.len() != slots.len() {
                    return Err(receiver_slot_mismatch());
                }
                // Read the inputs and acquire immutable receivers before
                // any writes. A receiver may invalidate a sibling's witness
                // without error until that sibling is used.
                for (target, value) in targets.iter().zip(slots.iter_mut()) {
                    if matches!(target.kind, MultiBindTargetKind::Declaration)
                        && !target.value_mode.is_mutable()
                    {
                        *value = self.acquire_shared_value(*value, target.span)?;
                    } else {
                        self.validate_live_value(*value, target.span)?;
                    }
                }
                for (target, &value) in targets.iter().zip(slots.iter()) {
                    self.budget.span = target.span;
                    match target.kind {
                        MultiBindTargetKind::Declaration => {
                            self.install_binding(
                                bindings,
                                target.id,
                                value,
                                Permission::from(target.value_mode),
                            )?;
                        }
                        MultiBindTargetKind::Assignment => {
                            self.write_through(target.id, &[], value, target.span, bindings)?;
                        }
                    }
                }
            }
            ValueReceiver::Return => self.state.outcome = Some(FrameOutcome::Return(slots)),
        }
        Ok(())
    }

    fn execute_if(
        &mut self,
        condition: ExprId,
        then_body: &Rc<[ConstInstruction]>,
        else_body: &Rc<[ConstInstruction]>,
        frames: &mut ScratchVec<ExecFrame>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let Some(condition) = self.evaluate_bool(condition, bindings)? else {
            return Ok(());
        };
        let body = if condition { then_body } else { else_body };
        if !body.is_empty() {
            frames.push(
                ExecFrame::Program {
                    instructions: Rc::clone(body),
                    ip: 0,
                },
                self.budget,
            )?;
        }
        Ok(())
    }

    fn execute_match(
        &mut self,
        scrutinee: ExprId,
        arms: &[ConstMatchArm],
        default: Option<&Rc<[ConstInstruction]>>,
        frames: &mut ScratchVec<ExecFrame>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let Some(body) = self.select_match_arm(scrutinee, arms, default, bindings)? else {
            return Ok(());
        };
        if !body.is_empty() {
            frames.push(
                ExecFrame::Program {
                    instructions: body,
                    ip: 0,
                },
                self.budget,
            )?;
        }
        Ok(())
    }

    fn execute_while(
        &mut self,
        condition: ExprId,
        body: &Rc<[ConstInstruction]>,
        frames: &mut ScratchVec<ExecFrame>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        if self.evaluate_bool(condition, bindings)? == Some(true) {
            frames.push(
                ExecFrame::While {
                    condition,
                    body: Rc::clone(body),
                },
                self.budget,
            )?;
            frames.push(
                ExecFrame::Program {
                    instructions: Rc::clone(body),
                    ip: 0,
                },
                self.budget,
            )?;
        }
        Ok(())
    }

    fn execute_range_loop(
        &mut self,
        loop_bindings: &LoopBindings,
        range: &RangeLoopSpec,
        body: &Rc<[ConstInstruction]>,
        span: Option<SourceSpan>,
        frames: &mut ScratchVec<ExecFrame>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let range = self.evaluated_range_spec(range, bindings)?;
        if self.state.outcome.is_some() {
            return Ok(());
        }
        let cursor = ConstRangeCursor::new_lenient(
            &range,
            self.builder,
            self.constants,
            MAX_LOOP_ITERATIONS,
            span,
            None,
        )
        .map_err(template_error)?;
        frames.push(
            ExecFrame::Range {
                cursor,
                loop_bindings: Box::new(loop_bindings.clone()),
                body: Rc::clone(body),
                span,
            },
            self.budget,
        )?;
        Ok(())
    }

    fn execute_collection_loop(
        &mut self,
        loop_bindings: &LoopBindings,
        iterable: ExprId,
        body: &Rc<[ConstInstruction]>,
        span: Option<SourceSpan>,
        frames: &mut ScratchVec<ExecFrame>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let Some(iterable) = self.evaluate_expression(iterable, bindings)? else {
            return Ok(());
        };
        let Some(ConstValuePayload::Collection(_)) = self.constants.payload(iterable.shape) else {
            return Err(unsupported_error(
                labels::COLLECTION_LOOP,
                span,
                self.string_table,
            ));
        };
        let end = iterable.allocation.map_or(0, |allocation| {
            self.state.storage.children(allocation).len()
        });
        if end != 0 {
            // An item cursor retains shared access between visits. A count-only
            // loop uses just the already captured length.
            let iterable = if loop_bindings.item.is_some() {
                self.acquire_shared_value(iterable, span)?
            } else {
                iterable
            };
            frames.push(
                ExecFrame::Collection(CollectionFrame {
                    iterable,
                    next: 0,
                    end,
                    span,
                    loop_bindings: Box::new(loop_bindings.clone()),
                    body: Rc::clone(body),
                }),
                self.budget,
            )?;
        }
        Ok(())
    }

    /// Evaluate `return` or `then` values in order, expanding each multi-result producer into its
    /// slots. A handler transfer interrupts the whole receiving site.
    fn evaluate_value_slots(
        &mut self,
        values: &[ExprId],
        bindings: &mut FrameBindings,
    ) -> Result<Option<ScratchVec<LiveValue>>, ConstantFoldError> {
        match values {
            [] => Ok(Some(ScratchVec::new())),
            [expression] => self.evaluate_single_result_slots(*expression, bindings),
            _ => self.evaluate_mixed_result_slots(values, bindings),
        }
    }

    fn evaluate_single_result_slots(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<Option<ScratchVec<LiveValue>>, ConstantFoldError> {
        if self.has_multiple_success_slots(expression)? {
            return self.evaluate_result_block(expression, bindings);
        }
        let receiver_span = self.budget.span;
        let Some(mut value) = self.evaluate_expression(expression, bindings)? else {
            return Ok(None);
        };
        self.budget.span = receiver_span;
        self.validate_live_value(value, receiver_span)?;
        value.release_operand();
        ScratchVec::from_item(value, self.budget).map(Some)
    }

    fn evaluate_mixed_result_slots(
        &mut self,
        values: &[ExprId],
        bindings: &mut FrameBindings,
    ) -> Result<Option<ScratchVec<LiveValue>>, ConstantFoldError> {
        let receiver_span = self.budget.span;
        let mut slots = ScratchVec::with_capacity(values.len(), self.budget)?;
        for (index, &expression) in values.iter().enumerate() {
            let first = slots.len();
            if self.has_multiple_success_slots(expression)? {
                let Some(produced) = self.evaluate_result_block(expression, bindings)? else {
                    return Ok(None);
                };
                slots.extend_from_slice(&produced, self.budget)?;
            } else {
                let Some(value) = self.evaluate_expression(expression, bindings)? else {
                    return Ok(None);
                };
                slots.push(value, self.budget)?;
            }
            if index + 1 < values.len() {
                let span = self.builder.view(expression)?.span();
                for value in &mut slots[first..] {
                    self.budget.span = span;
                    let site = self.access_site(span);
                    *value = self.state.storage.hold_operand(*value, site, self.budget)?;
                }
            }
        }
        self.budget.span = receiver_span;
        for value in slots.iter_mut() {
            self.validate_live_value(*value, receiver_span)?;
            value.release_operand();
        }
        Ok(Some(slots))
    }

    /// Whether `expression` produces several ordered success slots.
    fn has_multiple_success_slots(&self, expression: ExprId) -> Result<bool, ConstantFoldError> {
        Ok(matches!(
            self.builder.view(expression)?.success_shape(),
            SuccessShape::Multiple(_)
        ))
    }

    fn execute_assert(
        &mut self,
        condition: ExprId,
        message: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let Some(condition_value) = self.evaluate_bool(condition, bindings)? else {
            return Ok(());
        };
        if !condition_value {
            // Runtime assertion lowering evaluates the message only on the failure branch, so a
            // passing assertion must not execute it.
            if self.evaluate_expression(message, bindings)?.is_none() {
                return Ok(());
            }
            return Err(ConstantFoldError::Diagnostic(
                choices_control_flow::compile_time_evaluation_error(
                    CompileTimeEvaluationErrorReason::ConstAssertionFailed,
                    None,
                    self.builder
                        .view(condition)
                        .ok()
                        .and_then(|view| view.span()),
                ),
            ));
        }
        Ok(())
    }

    fn run_while_frame(
        &mut self,
        condition: ExprId,
        body: Rc<[ConstInstruction]>,
        frames: &mut ScratchVec<ExecFrame>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        if self.evaluate_bool(condition, bindings)? == Some(true) {
            frames.push(
                ExecFrame::While {
                    condition,
                    body: Rc::clone(&body),
                },
                self.budget,
            )?;
            frames.push(
                ExecFrame::Program {
                    instructions: body,
                    ip: 0,
                },
                self.budget,
            )?;
        }
        Ok(())
    }

    fn run_range_frame(
        &mut self,
        mut cursor: ConstRangeCursor,
        loop_bindings: Box<LoopBindings>,
        body: Rc<[ConstInstruction]>,
        span: Option<SourceSpan>,
        frames: &mut ScratchVec<ExecFrame>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let Some(counter) = cursor.next_counter().map_err(template_error)? else {
            return Ok(());
        };
        let zero_based_index = cursor.iteration_count() - 1;
        self.bind_range_iteration(&loop_bindings, counter, zero_based_index, bindings)?;
        frames.push(
            ExecFrame::Range {
                cursor,
                loop_bindings,
                body: Rc::clone(&body),
                span,
            },
            self.budget,
        )?;
        frames.push(
            ExecFrame::Program {
                instructions: body,
                ip: 0,
            },
            self.budget,
        )?;
        Ok(())
    }

    fn run_collection_frame(
        &mut self,
        mut frame: CollectionFrame,
        frames: &mut ScratchVec<ExecFrame>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        if frame.next == frame.end {
            return Ok(());
        }
        let count = self.constants.value_count();
        if let Some(item) = &frame.loop_bindings.item {
            self.budget.span = frame.span;
            self.validate_live_value(frame.iterable, frame.span)?;
            let place = self
                .state
                .storage
                .project(frame.iterable, frame.next)?
                .ok_or_else(|| {
                    unsupported_error(
                        labels::COLLECTION_BOUNDS_ERROR,
                        frame.span,
                        self.string_table,
                    )
                })?;
            let value = self.read_place(place, frame.span)?;
            self.bind_slot(bindings, item.id, value, Permission::ReadOnly)?;
        }
        self.bind_iteration_index(&frame.loop_bindings, frame.next, bindings)?;
        charge_new_value_text(self.constants, self.string_table, count, self.budget)?;
        frame.next += 1;
        let body = Rc::clone(&frame.body);
        frames.push(ExecFrame::Collection(frame), self.budget)?;
        frames.push(
            ExecFrame::Program {
                instructions: body,
                ip: 0,
            },
            self.budget,
        )?;
        Ok(())
    }

    /// Evaluate one range bound and replace it with its constant expression.
    fn evaluated_range_spec(
        &mut self,
        range: &RangeLoopSpec,
        bindings: &mut FrameBindings,
    ) -> Result<RangeLoopSpec, ConstantFoldError> {
        Ok(RangeLoopSpec {
            start: self.evaluate_range_bound(range.start, bindings)?,
            end: self.evaluate_range_bound(range.end, bindings)?,
            end_kind: range.end_kind,
            step: range
                .step
                .map(|step| self.evaluate_range_bound(step, bindings))
                .transpose()?,
            domain: range.domain,
            fast_math: range.fast_math,
        })
    }

    fn evaluate_range_bound(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<ExprId, ConstantFoldError> {
        if self.state.outcome.is_some() {
            return Ok(expression);
        }
        let (type_id, span, value_mode) = {
            let view = self.builder.view(expression)?;
            if matches!(view.operation(), ExpressionOperationView::Constant(_)) {
                return Ok(expression);
            }
            let type_id = view.success_shape().single().ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "range bound used before its single numeric slot was available",
                )
            })?;
            (type_id, view.span(), view.value_mode())
        };
        let Some(value) = self.evaluate_expression(expression, bindings)? else {
            return Ok(expression);
        };
        expression_with_value(self.builder, value.shape, type_id, span, value_mode)
    }

    fn bind_range_iteration(
        &mut self,
        loop_bindings: &LoopBindings,
        counter: moth_lexical::numeric::fixed_scalar::FixedScalarValue,
        zero_based_index: usize,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let count = self.constants.value_count();
        if let Some(item) = &loop_bindings.item {
            let value = self.constants.insert_resolved(
                item.type_id,
                ConstValuePayload::FixedScalar(counter),
                item.binding_span,
            )?;
            self.bind_slot(
                bindings,
                item.id,
                LiveValue::leaf(value, Permission::ReadOnly),
                Permission::ReadOnly,
            )?;
        }
        self.bind_iteration_index(loop_bindings, zero_based_index, bindings)?;
        charge_new_value_text(self.constants, self.string_table, count, self.budget)
    }

    fn bind_iteration_index(
        &mut self,
        loop_bindings: &LoopBindings,
        position: usize,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        if let Some(index) = &loop_bindings.index {
            let value =
                const_iteration_index(index, position, self.constants).map_err(template_error)?;
            self.bind_slot(
                bindings,
                index.id,
                LiveValue::leaf(value, Permission::ReadOnly),
                Permission::ReadOnly,
            )?;
        }
        Ok(())
    }

    pub(super) fn evaluate_bool(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<Option<bool>, ConstantFoldError> {
        let Some(value) = self.evaluate_expression(expression, bindings)? else {
            return Ok(None);
        };
        match self.constants.payload(value.shape) {
            Some(ConstValuePayload::Bool(boolean)) => Ok(Some(*boolean)),
            _ => Err(unsupported_error(
                labels::CONDITION,
                self.builder.view(expression)?.span(),
                self.string_table,
            )),
        }
    }

    /// Refuse an expression nested beyond the interpreter's expression-depth bound.
    fn check_expression_depth(&self, expression: ExprId) -> Result<(), ConstantFoldError> {
        if self.state.expression_depth >= MAX_EXPRESSION_DEPTH {
            return Err(hard_limit_error(
                self.builder.view(expression)?.span(),
                ConstBudgetCategory::Work,
                ConstBudgetUnit::ExpressionLevels,
                MAX_EXPRESSION_DEPTH,
            ));
        }
        Ok(())
    }

    /// A recovery belongs to its authored catch, never to a nested operand or a mutation argument.
    fn take_recovery(
        &mut self,
        expression: ExprId,
    ) -> Result<Option<ScratchVec<LiveValue>>, ConstantFoldError> {
        if matches!(self.state.outcome, Some(FrameOutcome::Recovered(_)))
            && self.fallible_handler_instructions(expression)?.is_some()
            && let Some(FrameOutcome::Recovered(slots)) = self.state.outcome.take()
        {
            return Ok(Some(slots));
        }
        Ok(None)
    }

    /// Evaluate one multi-result producer to its ordered slots.
    fn evaluate_result_block(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<Option<ScratchVec<LiveValue>>, ConstantFoldError> {
        self.check_expression_depth(expression)?;
        let value_count = self.constants.value_count();
        self.state.expression_depth += 1;
        let rewritten = self.with_expression_handler(expression, |interpreter| {
            interpreter.rewrite_for_value(expression, bindings)
        });
        self.state.expression_depth -= 1;
        let rewritten = rewritten?;
        charge_new_value_text(self.constants, self.string_table, value_count, self.budget)?;
        if let Some(slots) = self.take_recovery(expression)? {
            return Ok(Some(slots));
        }
        if self.state.outcome.is_some() {
            return Ok(None);
        }
        let rewritten = match rewritten {
            RewriteOutput::CallResults(slots) => return Ok(Some(slots)),
            RewriteOutput::Value(_) => return Err(receiver_slot_mismatch()),
            RewriteOutput::Expression(expression) => expression,
        };
        let original = self.builder.view(expression)?;
        let replacement = self.builder.view(rewritten)?;
        let produced = self
            .builder
            .view(unwrap_fallible_expression(rewritten, self.builder)?)?;
        let Some(rows) = constant_result_block_slots(produced)? else {
            return Err(unsupported_error(
                labels::VALUE_EXPRESSION,
                original.span(),
                self.string_table,
            ));
        };
        // The original typed producer carries the receiver's ordered contract. Compare the
        // types, not the backing TypeRange IDs, since rewriting can rebuild an equivalent range.
        let expected = original.success_types();
        if replacement.success_types() != expected || produced.success_types() != expected {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "const folded result block disagreed with its receiver's success types",
            )
            .into());
        }
        self.budget.span = original.span();
        let mut slots = ScratchVec::with_capacity(rows.len(), self.budget)?;
        for row in rows {
            slots.push(row?, self.budget)?;
        }
        validate_result_slots(expected, slots.iter().copied(), |id| {
            self.constants.metadata(id).map(|metadata| metadata.type_id)
        })?;
        let mut values = self.materialize_result_slots(slots.iter().copied())?;
        if values.is_empty() {
            return Ok(Some(values));
        }

        // Direct call delivery also applies the producer's call-wide evaluation facts to each
        // slot. Follow the successful wrapper spine, without visiting handlers or rewalking slots.
        self.budget.with_scratch(|budget, held| {
            let mut view = self.builder.view(rewritten)?;
            let empty = SyntheticInterfaceProvenance::empty();
            let mut provenance = Cow::Borrowed(&empty);
            loop {
                if let Some(facts) = view.occurrence_facts() {
                    let incoming = &facts.provenance;
                    let old_bytes = *held;
                    if provenance.is_subset_of(incoming) {
                        provenance = Cow::Borrowed(incoming);
                        *held = 0;
                        budget.release_memory_bytes(old_bytes);
                    } else if !incoming.is_subset_of(&provenance) {
                        // The previous union remains live until the new one has been created.
                        budget.charge_scratch(held, provenance.union_allocation_bytes(incoming))?;
                        provenance = Cow::Owned(provenance.union(incoming));
                        *held -= old_bytes;
                        budget.release_memory_bytes(old_bytes);
                    }
                }
                let Some(inner) = successful_inner_expression(view) else {
                    break;
                };
                view = self.builder.view(inner)?;
            }
            if !provenance.is_empty() {
                stage_result_provenance(
                    self.constants,
                    self.string_table,
                    budget,
                    &mut slots,
                    &provenance,
                )?;
                for (value, &shape) in values.iter_mut().zip(slots.iter()) {
                    value.shape = shape;
                }
            }
            Ok(())
        })?;
        Ok(Some(values))
    }

    /// Evaluate one typed expression to a constant value, consuming inherited recovery once.
    pub(super) fn evaluate_expression(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        self.check_expression_depth(expression)?;
        let value_count = self.constants.value_count();
        self.state.expression_depth += 1;
        let result = self.with_expression_handler(expression, |interpreter| {
            interpreter.evaluate_expression_inner(expression, bindings)
        });
        self.state.expression_depth -= 1;
        let result = result?;
        charge_new_value_text(self.constants, self.string_table, value_count, self.budget)?;
        if let Some(slots) = self.take_recovery(expression)? {
            let [value] = slots[..] else {
                return Err(receiver_slot_mismatch());
            };
            drop(slots);
            let value = self.complete_recovered_value(expression, value)?;
            charge_new_value_text(self.constants, self.string_table, value_count, self.budget)?;
            return Ok(Some(value));
        }
        Ok(if self.state.outcome.is_some() {
            None
        } else {
            result
        })
    }

    fn complete_recovered_value(
        &mut self,
        expression: ExprId,
        value: LiveValue,
    ) -> Result<LiveValue, ConstantFoldError> {
        let view = self.builder.view(expression)?;
        let ExpressionOperationView::ValueBlock(ValueBlock::Catch(block)) = view.operation() else {
            return Ok(value);
        };
        let protected = self.builder.view(block.handled_value)?;
        let Some(target) = optional_cast_catch_target(protected) else {
            return Ok(value);
        };
        let recovered = self
            .constants
            .metadata(value.shape)
            .filter(|value| value.type_id == target)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "const catch recovery disagrees with the cast's inner receiving type",
                )
            })?;
        let mut metadata = ConstValueStore::metadata_from_view(view, ConstValueKind::Composite)?;
        metadata.type_id = protected.value_type_id()?;
        metadata
            .synthetic_interface_provenance
            .merge(&recovered.synthetic_interface_provenance);
        let shape = self
            .constants
            .insert_value(metadata, ConstValuePayload::OptionSome(value.shape))?;
        self.state
            .storage
            .allocate(shape, std::iter::once(value), self.budget)
    }

    /// Keep an authored catch active across expression rewriting and evaluation, including
    /// completion of rebuilt expressions. A nested catch installs its own handler.
    pub(super) fn with_expression_handler<T>(
        &mut self,
        expression: ExprId,
        evaluate: impl FnOnce(&mut Self) -> Result<T, ConstantFoldError>,
    ) -> Result<T, ConstantFoldError> {
        let Some(body) = self.fallible_handler_instructions(expression)? else {
            return evaluate(self);
        };
        let error_binding = fallible_handler_error_binding(self.builder, expression)?;
        let inherited_handler = ActiveHandler::replace(self.state, Some(body), error_binding);
        let result = evaluate(self);
        self.state.active_handler = inherited_handler;
        result
    }

    fn evaluate_expression_inner(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        let rewritten = self.rewrite_for_value(expression, bindings)?;
        if self.state.outcome.is_some() {
            return Ok(None);
        }
        match rewritten {
            RewriteOutput::Value(value) => Ok(Some(value)),
            RewriteOutput::CallResults(slots) => {
                let [value] = slots[..] else {
                    return Err(receiver_slot_mismatch());
                };
                Ok(Some(value))
            }
            RewriteOutput::Expression(_) => Err(unsupported_error(
                labels::VALUE_EXPRESSION,
                self.builder.view(expression)?.span(),
                self.string_table,
            )),
        }
    }

    /// Find how a collection failure on this expression must be handled.
    pub(super) fn fallible_handler_instructions(
        &self,
        expression: ExprId,
    ) -> Result<Option<Rc<[ConstInstruction]>>, ConstantFoldError> {
        super::places::fallible_handler_instructions(self.builder, self.state, expression)
    }

    /// Enter one interpreted call, converting a depth refusal into its budget diagnostic.
    ///
    /// WHY: the budget owns the frame stack and its hard bound, while this interpreter owns the
    ///      executables table that resolves each call site's declaring-domain owner.
    pub(super) fn enter_call(&mut self, span: Option<SourceSpan>) -> Result<(), ConstantFoldError> {
        self.budget
            .enter_call(span, self.state.current_body)
            .map_err(|refusal| ConstantFoldError::Budget(self.call_depth_exhaustion(refusal)))
    }

    /// Resolve one body identity's declaring-domain owner.
    ///
    /// Donor handles stay in the executables table; a diagnostic clones one only when it must own
    /// it. An identity without a table row cannot name a donor boundary.
    pub(super) fn body_donor_identity(&self, body: Option<PathId>) -> Option<FrozenIdentityHandle> {
        self.executables
            .get(&body?)
            .and_then(|executable| executable.donor_identity.clone())
    }

    /// Build the owned chain for the active calls, outermost first.
    ///
    /// Only a diagnostic construction path calls this, so a successful call never clones a donor
    /// handle.
    fn active_call_chain(&self) -> Vec<OwnedConstCallSite> {
        let mut chain = Vec::with_capacity(self.budget.call_stack.len());
        for frame in &self.budget.call_stack {
            if let Some(span) = frame.span {
                chain.push(OwnedConstCallSite {
                    span,
                    owner: self.body_donor_identity(frame.owner_body),
                });
            }
        }
        chain
    }

    /// Convert a call-depth refusal into the budget diagnostic the refused call owns.
    fn call_depth_exhaustion(&self, refusal: CallDepthRefusal) -> ConstBudgetExhaustion {
        let owner = self.body_donor_identity(refusal.owner_body);
        let mut call_chain = self.active_call_chain();
        if let Some(span) = refusal.span {
            call_chain.push(OwnedConstCallSite {
                span,
                owner: owner.clone(),
            });
        }
        ConstBudgetExhaustion {
            category: ConstBudgetCategory::Work,
            unit: ConstBudgetUnit::CallFrames,
            limit: MAX_CALL_DEPTH as u64,
            setting: None,
            span: refusal.span,
            span_owner: owner,
            call_chain,
        }
    }

    /// Attach the active call chain to the first escaping diagnostic of this attempt.
    ///
    /// WHY: call labels belong to the diagnostic, while the chain describes budgeted call nesting.
    ///      Reading both owners here keeps the one-shot latch with the state it labels, and stops a
    ///      later attempt from labelling a diagnostic that already escaped.
    pub(super) fn attach_call_chain(&mut self, error: ConstantFoldError) -> ConstantFoldError {
        if self.state.call_chain_attached {
            return error;
        }
        let chain = self.active_call_chain();
        match error {
            ConstantFoldError::Diagnostic(diagnostic) => {
                self.state.call_chain_attached = true;
                ConstantFoldError::Diagnostic(attach_call_site_labels(diagnostic, chain))
            }
            ConstantFoldError::NumericFailure(diagnostic) => {
                self.state.call_chain_attached = true;
                ConstantFoldError::NumericFailure(attach_call_site_labels(diagnostic, chain))
            }
            ConstantFoldError::Budget(mut exhaustion) => {
                if exhaustion.call_chain.is_empty() {
                    exhaustion.call_chain = chain;
                }
                self.state.call_chain_attached = true;
                ConstantFoldError::Budget(exhaustion)
            }
            ConstantFoldError::Infrastructure(error) => ConstantFoldError::Infrastructure(error),
        }
    }

    /// Folds a template expression exposed after call substitution bound its parameter references.
    ///
    /// WHY: expression parsing folds templates whose pieces are already constant. A template that
    /// references a const-function parameter stays durable until the executor binds that
    /// parameter, so the executor re-enters the same TIR preparation and fold authority rather
    /// than reading template syntax itself.
    pub(super) fn fold_template_with_bindings(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<Option<LiveValue>, ConstantFoldError> {
        let (reference, template_span) = {
            let view = self.builder.view(expression)?;
            let ExpressionOperationView::Template(template) = view.operation() else {
                return Ok(None);
            };
            (template.tir_reference, view.span())
        };
        let template_store = self.scope.template_ir_store.borrow();
        let tir_view = TirView::with_minimum_phase(
            &template_store,
            reference.root,
            reference.phase,
            TemplateTirPhase::Composed,
            reference.context,
        )?;
        let bound_paths = bindings.sorted_paths(self.budget)?;
        let preparation = prepare_tir_view_with_source_scope_and_bindings(
            &tir_view,
            self.builder,
            self.constants,
            TemplatePreparationMode::ConstRequired,
            self.scope,
            &bound_paths,
            Some(self.executables),
        )?;
        drop(bound_paths);
        if !matches!(preparation.outcome, TemplatePreparationOutcome::Foldable)
            || matches!(
                preparation.facts.final_value_kind,
                TemplateConstValueKind::WrapperTemplate
            )
        {
            return Ok(None);
        }
        let builder = &mut *self.builder;
        let constants = &mut *self.constants;
        let string_table = &mut *self.string_table;
        let budget = &mut *self.budget;
        let state = &mut *self.state;
        let template_output_limits = budget.template_output_limits(template_span);
        let template_work = budget.template_work(template_span);
        let value_count = constants.value_count();
        let mut site_rewriter = ExecutorSiteRewriter {
            executables: self.executables,
            types: self.types,
            path_fork: self.path_fork,
            budget,
            state,
            live_bindings: bindings,
        };
        let result = {
            let mut fold_context =
                self.scope
                    .new_tir_fold_context(string_table, builder, constants);
            fold_context.template_output_limits = Some(template_output_limits);
            fold_context.template_work = Some(template_work);
            fold_context.required_call_rewriter = Some(&mut site_rewriter);
            fold_prepared_template(&preparation, tir_view, &mut fold_context)?
        };
        let mut result = result;
        if let Some(diagnostic) = result.take_required_diagnostic() {
            return Err(ConstantFoldError::Diagnostic(diagnostic));
        }
        let string_value = match result.emission {
            TemplateEmission::Output(value) => value,
            TemplateEmission::NoOutput => ConstStringValue::Text(string_table.intern("")),
        };
        let mut metadata = {
            let view = builder.view(expression)?;
            ConstValueStore::metadata_from_view(view, ConstValueKind::RenderableTemplate)?
        };
        metadata.synthetic_interface_provenance = metadata
            .synthetic_interface_provenance
            .union(&result.provenance);
        let value = constants.insert_value(metadata, ConstValuePayload::String(string_value))?;
        charge_new_value_text(constants, string_table, value_count, budget)?;
        Ok(Some(LiveValue::leaf(value, Permission::Writable)))
    }
}

/// An attempt-local collection source. Only the executor can inspect its live witness.
pub(crate) struct TirCollectionCapture {
    value: LiveValue,
    expression: ExprId,
    pub(crate) len: usize,
    pub(crate) provenance: SyntheticInterfaceProvenance,
}
/// Selected edge retained only until its enclosing TIR iteration finishes.
#[derive(Clone)]
pub(crate) struct TirLiveItem {
    binding: LiveBinding,
    pub(crate) provenance: SyntheticInterfaceProvenance,
}

/// Executes required const calls at the selected TIR expression site with its active bindings.
struct ExecutorSiteRewriter<'a> {
    executables: &'a FxHashMap<PathId, ConstFunctionExecutable>,
    types: &'a TypeEnvironment,
    path_fork: &'a PathInternerFork,
    budget: &'a mut ExecutionBudget,
    state: &'a mut ExecutionState,
    live_bindings: &'a mut FrameBindings,
}

impl ExecutorSiteRewriter<'_> {
    fn with_bindings<T>(
        &mut self,
        inputs: TirSiteInputs<'_>,
        action: impl FnOnce(
            &mut ConstInterpreter<'_>,
            &mut FrameBindings,
        ) -> Result<T, ConstantFoldError>,
    ) -> Result<T, ConstantFoldError> {
        let TirSiteInputs {
            expression_builder,
            const_values,
            string_table,
            source_scope,
            bindings,
        } = inputs;
        let scope = source_scope.ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "TIR executor callback has no source scope",
            )
        })?;
        let mut services = ConstExecutionServices {
            builder: expression_builder,
            constants: const_values,
            executables: self.executables,
            scope,
            string_table,
            types: self.types,
            path_fork: self.path_fork,
        };
        let mut interpreter = services.interpreter(&mut *self.budget, &mut *self.state);
        let saved_span = interpreter.budget.span;
        let mut saved = Vec::new();
        let mut scratch = 0;
        let result = (|| {
            enum Source {
                Folded(ConstValueId, Option<SourceSpan>),
                Live(LiveBinding),
            }
            for binding in bindings {
                let source = match &binding.value {
                    TemplateBindingValue::Folded(expression) => {
                        let view = interpreter.builder.view(*expression)?;
                        let ExpressionOperationView::Constant(shape) = view.operation() else {
                            continue;
                        };
                        Source::Folded(shape, view.span())
                    }
                    TemplateBindingValue::Live(item) => Source::Live(item.binding),
                };
                interpreter
                    .budget
                    .reserve_scratch(&mut saved, 1, &mut scratch)?;
                let entry = self
                    .live_bindings
                    .prepare(binding.path, interpreter.budget)?;
                let slot = match source {
                    Source::Folded(shape, span) => {
                        let value = interpreter.materialize_value(shape, Permission::ReadOnly)?;
                        let site = interpreter.access_site(span);
                        interpreter.state.storage.bind_slot(
                            value,
                            Permission::ReadOnly,
                            site,
                            interpreter.budget,
                        )?
                    }
                    Source::Live(binding) => binding,
                };
                let previous = entry.install(slot);
                saved.push((binding.path, previous));
            }
            action(&mut interpreter, self.live_bindings)
        })();
        interpreter.budget.span = saved_span;
        for (path, previous) in saved.into_iter().rev() {
            self.live_bindings.restore(path, previous);
        }
        interpreter.budget.release_memory_bytes(scratch);
        result
    }

    fn live_item(
        interpreter: &mut ConstInterpreter<'_>,
        mut value: LiveValue,
        span: Option<SourceSpan>,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<TirLiveItem, ConstantFoldError> {
        interpreter.budget.span = span;
        value.shape = attach_live_provenance(
            interpreter.constants,
            interpreter.string_table,
            interpreter.budget,
            value.shape,
            provenance,
        )?;
        let provenance = interpreter
            .constants
            .metadata(value.shape)
            .map(|metadata| metadata.synthetic_interface_provenance.clone())
            .unwrap_or_default();
        let site = interpreter.access_site(span);
        let binding = interpreter.state.storage.bind_slot(
            value,
            Permission::ReadOnly,
            site,
            interpreter.budget,
        )?;
        Ok(TirLiveItem {
            binding,
            provenance,
        })
    }
}

impl RequiredCallSiteRewriter for ExecutorSiteRewriter<'_> {
    fn rewrite_site(
        &mut self,
        expression: ExprId,
        inputs: TirSiteInputs<'_>,
    ) -> Result<ExprId, ConstantFoldError> {
        if inputs.source_scope.is_none() {
            return Ok(expression);
        }
        // TIR owns nested template traversal and constant expressions already have values.
        if matches!(
            inputs.expression_builder.view(expression)?.operation(),
            ExpressionOperationView::Template(_) | ExpressionOperationView::Constant(_)
        ) {
            return Ok(expression);
        }
        self.with_bindings(inputs, |interpreter, bindings| {
            let Some(value) = interpreter.evaluate_expression(expression, bindings)? else {
                return Ok(expression);
            };
            let view = interpreter.builder.view(expression)?;
            let (type_id, span, value_mode) =
                (view.value_type_id()?, view.span(), view.value_mode());
            let provenance_bytes = interpreter
                .constants
                .metadata(value.shape)
                .map(|metadata| &metadata.synthetic_interface_provenance)
                .filter(|provenance| !provenance.is_empty())
                .map(SyntheticInterfaceProvenance::cloned_allocation_bytes);
            interpreter.budget.span = span;
            let mut roots = interpreter.freeze_result_for_ast(
                &[value],
                None,
                scalar_result_ast_bytes(provenance_bytes),
                1,
            )?;
            let frozen = roots.pop().expect("one frozen template result");
            drop(roots);
            let provenance = interpreter
                .constants
                .metadata(frozen)
                .map(|metadata| metadata.synthetic_interface_provenance.clone())
                .unwrap_or_default();
            let replacement =
                expression_with_value(interpreter.builder, frozen, type_id, span, value_mode)?;
            Ok(interpreter
                .builder
                .with_synthetic_interface_provenance(
                    interpreter.builder.own(replacement),
                    provenance,
                )?
                .id())
        })
    }

    fn capture_collection(
        &mut self,
        expression: ExprId,
        needs_items: bool,
        inputs: TirSiteInputs<'_>,
    ) -> Result<TirCollectionCapture, ConstantFoldError> {
        self.with_bindings(inputs, |interpreter, bindings| {
            let value = interpreter.evaluate_expression(expression, bindings)?;
            let Some(mut value) = value.filter(|value| {
                matches!(
                    interpreter.constants.payload(value.shape),
                    Some(ConstValuePayload::Collection(_))
                )
            }) else {
                let span = interpreter.builder.view(expression)?.span();
                return Err(ConstantFoldError::Diagnostic(invalid_template_structure(
                    InvalidTemplateStructureReason::TemplateLoopSourceNotConst,
                    span,
                )));
            };
            let len = value.allocation.map_or(0, |allocation| {
                interpreter.state.storage.children(allocation).len()
            });
            let span = interpreter.builder.view(expression)?.span();
            let provenance = interpreter
                .constants
                .metadata(value.shape)
                .map(|metadata| metadata.synthetic_interface_provenance.clone())
                .unwrap_or_default();
            if needs_items && len != 0 {
                value = interpreter.acquire_shared_value(value, span)?;
            }
            Ok(TirCollectionCapture {
                value,
                expression,
                len,
                provenance,
            })
        })
    }

    fn collection_item(
        &mut self,
        capture: &TirCollectionCapture,
        index: usize,
        span: Option<SourceSpan>,
        provenance: &SyntheticInterfaceProvenance,
        inputs: TirSiteInputs<'_>,
    ) -> Result<TirLiveItem, ConstantFoldError> {
        self.with_bindings(inputs, |interpreter, _| {
            let span = span.or(interpreter.builder.view(capture.expression)?.span());
            interpreter.validate_live_value(capture.value, span)?;
            let place = interpreter
                .state
                .storage
                .project(capture.value, index)?
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "TIR collection index left the captured source",
                    )
                })?;
            let value = interpreter.read_place(place, span)?;
            Self::live_item(interpreter, value, span, provenance)
        })
    }

    fn capture_option(
        &mut self,
        expression: ExprId,
        source_provenance: &SyntheticInterfaceProvenance,
        inputs: TirSiteInputs<'_>,
    ) -> Result<(Option<TirLiveItem>, SyntheticInterfaceProvenance), ConstantFoldError> {
        self.with_bindings(inputs, |interpreter, bindings| {
            let span = interpreter.builder.view(expression)?.span();
            let value = interpreter.evaluate_expression(expression, bindings)?;
            let Some(value) = value else {
                return Err(ConstantFoldError::Diagnostic(invalid_template_structure(
                    InvalidTemplateStructureReason::TemplateOptionCaptureConstDeferred,
                    span,
                )));
            };
            interpreter.validate_live_value(value, span)?;
            let mut provenance = interpreter
                .constants
                .metadata(value.shape)
                .map(|metadata| metadata.synthetic_interface_provenance.clone())
                .unwrap_or_default();
            match interpreter.constants.payload(value.shape) {
                Some(ConstValuePayload::OptionNone) => Ok((None, provenance)),
                Some(ConstValuePayload::OptionSome(_) | ConstValuePayload::Coerced(_)) => {
                    let place = interpreter
                        .state
                        .storage
                        .project(value, 0)?
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::ConstantEvaluation,
                                "TIR option capture has no payload",
                            )
                        })?;
                    let value = interpreter.read_place(place, span)?;
                    if let Some(metadata) = interpreter.constants.metadata(value.shape) {
                        provenance.merge(&metadata.synthetic_interface_provenance);
                    }
                    provenance.merge(source_provenance);
                    let item = Self::live_item(interpreter, value, span, &provenance)?;
                    Ok((Some(item), provenance))
                }
                _ => Err(ConstantFoldError::Diagnostic(invalid_template_structure(
                    InvalidTemplateStructureReason::TemplateOptionCaptureConstDeferred,
                    span,
                ))),
            }
        })
    }
}

/// The AST checks every receiving site's arity, so a mismatch here is a compiler bug.
fn receiver_slot_mismatch() -> ConstantFoldError {
    InfrastructureFailure::internal(
        CompilerStage::ConstantEvaluation,
        "const value block produced a slot count its receiver does not accept",
    )
    .into()
}

fn nearest_loop(frames: &[ExecFrame]) -> Option<usize> {
    frames.iter().rposition(|frame| {
        matches!(
            frame,
            ExecFrame::While { .. } | ExecFrame::Range { .. } | ExecFrame::Collection { .. }
        )
    })
}

/// Resolve a foreign body's diagnostic spans against its declaring source domain.
fn attach_donor_identity(
    error: ConstantFoldError,
    donor_identity: Option<&FrozenIdentityHandle>,
) -> ConstantFoldError {
    let Some(donor_identity) = donor_identity else {
        return error;
    };
    match error {
        ConstantFoldError::Diagnostic(diagnostic) => {
            ConstantFoldError::Diagnostic(attach_donor_to_diagnostic(diagnostic, donor_identity))
        }
        ConstantFoldError::NumericFailure(diagnostic) => ConstantFoldError::NumericFailure(
            attach_donor_to_diagnostic(diagnostic, donor_identity),
        ),
        ConstantFoldError::Budget(mut exhaustion) => {
            if exhaustion.span_owner.is_none() {
                exhaustion.span_owner = Some(donor_identity.clone());
            }
            ConstantFoldError::Budget(exhaustion)
        }
        other => other,
    }
}

/// Attach a provider body's declaring domain to the diagnostic that escaped it.
///
/// The innermost provider body owns its diagnostic before any caller adds call-site labels. Once a
/// primary owner exists, a later provider unwind must leave every label alone: consumer-local call
/// sites deliberately carry no owner and must stay local.
fn attach_donor_to_diagnostic(
    mut diagnostic: DiagnosticDraft,
    donor_identity: &FrozenIdentityHandle,
) -> DiagnosticDraft {
    if diagnostic.primary_frozen_identity_handle().is_none() {
        diagnostic.attach_frozen_identity_handle_if_missing(donor_identity.clone());
    }
    diagnostic
}

/// Label one escaping diagnostic with every active const call site.
fn attach_call_site_labels(
    mut diagnostic: DiagnosticDraft,
    chain: Vec<OwnedConstCallSite>,
) -> DiagnosticDraft {
    for site in chain.into_iter().rev() {
        let index = diagnostic.label_count();
        diagnostic = diagnostic.with_label(Some(site.span), Some(LabelDraftMessage::ConstCallSite));
        if let Some(owner) = site.owner {
            diagnostic = diagnostic.with_label_frozen_identity_handle(index, owner);
        }
    }
    diagnostic
}

#[cfg(test)]
mod result_accounting_tests {
    use super::*;
    use crate::compiler_frontend::ast::const_values::const_execution::tests::{
        empty_module_scope, inline_span, returning,
    };
    use crate::compiler_frontend::ast::expressions::expression_store::{
        AstExpressionBuilder, ExpressionRow, OccurrenceFacts,
    };
    use crate::compiler_frontend::ast::statements::value_production::expression_build::commit_constant_result_block;
    use crate::compiler_frontend::datatypes::CallableEvaluation;
    use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
    use crate::compiler_frontend::symbols::string_interning::StringTable;
    use crate::compiler_frontend::synthetic_interface_provenance::{
        SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity,
    };

    #[test]
    fn refused_frame_growth_does_not_allocate_a_writable_binding() {
        use super::super::storage::LiveStorage;

        let mut constants = ConstValueStore::default();
        let shape = constants
            .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
            .expect("scalar");
        let value = LiveValue::leaf(shape, Permission::Writable);
        let mut cell_budget = ExecutionBudget::new(ConstValueStore::default().execution_meter());
        LiveStorage::default()
            .bind_slot(
                value,
                Permission::Writable,
                Default::default(),
                &mut cell_budget,
            )
            .expect("size a writable slot without a frame");
        let meter = constants.execution_meter();
        meter.borrow_mut().limits.max_attempt_memory_bytes = cell_budget.retained_memory_bytes();
        let mut budget = ExecutionBudget::new(meter.clone());
        let mut builder = AstExpressionBuilder::new().expect("builder");
        let mut state = ExecutionState::default();
        let mut bindings = FrameBindings::default();
        let mut services = ConstExecutionServices {
            builder: &mut builder,
            constants: &mut constants,
            executables: &FxHashMap::default(),
            scope: &empty_module_scope(),
            string_table: &mut StringTable::new(),
            types: &TypeEnvironment::default(),
            path_fork: &PathInternerFork::empty(),
        };
        let refusal = services
            .interpreter(&mut budget, &mut state)
            .install_binding(&mut bindings, PathId::ROOT, value, Permission::Writable);
        assert!(matches!(
            refusal,
            Err(ConstantFoldError::Budget(exhaustion))
                if exhaustion.category == ConstBudgetCategory::Memory
        ));
        assert!(bindings.get(&PathId::ROOT).is_none());
        assert_eq!(budget.retained_values, 0);
        assert_eq!(budget.retained_memory_bytes(), 0);
        assert_eq!(meter.borrow().retained_values, 0);
        assert_eq!(meter.borrow().retained_memory_bytes, 0);
    }

    #[test]
    fn selected_template_scalar_publication_retains_only_ast_rows() {
        let mut builder = AstExpressionBuilder::new().expect("builder");
        let mut constants = ConstValueStore::default();
        let meter = constants.execution_meter();
        let mut strings = StringTable::new();
        let scope = empty_module_scope();
        let types = TypeEnvironment::default();
        let paths = PathInternerFork::empty();
        let mut state = ExecutionState::default();
        let mut bindings = FrameBindings::default();
        let mut budget = ExecutionBudget::new(meter.clone());
        let member = SyntheticInterfaceMemberIdentity::new(
            SyntheticInterfaceClass::ProjectContext,
            "source-config",
            "enabled",
        );
        let provenance = SyntheticInterfaceProvenance::single(member);
        let output = [builtin_type_ids::BOOL];
        let plain = constants
            .insert_resolved(output[0], ConstValuePayload::Bool(true), None)
            .expect("scalar");
        let configured = constants
            .with_synthetic_interface_provenance(plain, &provenance)
            .expect("configured scalar");
        for (shape, has_provenance) in [(plain, false), (configured, true)] {
            let literal = builder
                .constant(shape, output[0], None, ValueMode::ImmutableOwned)
                .expect("returned constant")
                .id();
            let path = PathId::try_from_index(1).expect("function path");
            let executables = FxHashMap::from_iter([(
                path,
                returning(
                    Rc::from([ConstInstruction {
                        kind: ConstInstructionKind::Return(vec![literal]),
                        span: None,
                    }]),
                    &output,
                ),
            )]);
            let call = builder
                .function_call_with_evaluation_and_typed_arguments(
                    path,
                    CallableEvaluation::Const,
                    vec![],
                    output.to_vec(),
                    None,
                )
                .expect("selected template call")
                .id();
            let retained_bytes = if has_provenance {
                2 * std::mem::size_of::<ExpressionRow>()
                    + std::mem::size_of::<OccurrenceFacts>()
                    + provenance.clone().owned_allocation_bytes()
            } else {
                std::mem::size_of::<ExpressionRow>()
            };
            for _ in 0..3 {
                let before_bytes = budget.retained_memory_bytes();
                let before_rows = builder.len();
                let before_values = constants.value_count();
                let replacement = ExecutorSiteRewriter {
                    executables: &executables,
                    types: &types,
                    path_fork: &paths,
                    budget: &mut budget,
                    state: &mut state,
                    live_bindings: &mut bindings,
                }
                .rewrite_site(
                    call,
                    TirSiteInputs {
                        expression_builder: &mut builder,
                        const_values: &mut constants,
                        string_table: &mut strings,
                        source_scope: Some(&scope),
                        bindings: &[],
                    },
                )
                .expect("publish selected template scalar");
                assert!(matches!(
                    builder.view(replacement).expect("replacement").operation(),
                    ExpressionOperationView::Constant(value) if value == shape
                ));
                assert_eq!(builder.len() - before_rows, 1 + usize::from(has_provenance));
                assert_eq!(constants.value_count(), before_values);
                assert_eq!(
                    budget.retained_memory_bytes() - before_bytes,
                    retained_bytes
                );
                assert_eq!(
                    meter.borrow().retained_memory_bytes,
                    budget.retained_memory_bytes()
                );
            }
        }
    }

    #[test]
    fn folded_result_decoder_memory_refusal_uses_producer_span_instead_of_stale_span() {
        let producer_span = Some(inline_span(24, 3));
        let mut builder = AstExpressionBuilder::new().expect("builder");
        let mut constants = ConstValueStore::default();
        let slots = [true, false].map(|value| {
            constants
                .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(value), None)
                .expect("scalar result")
        });
        let call = builder
            .function_call_with_typed_arguments(
                PathId::ROOT,
                Vec::new(),
                vec![builtin_type_ids::BOOL; slots.len()],
                producer_span,
            )
            .expect("typed producer")
            .id();
        let carrier = commit_constant_result_block(&mut builder, call, &slots, PathId::ROOT, None)
            .expect("marked result carrier")
            .id();
        let meter = constants.execution_meter();
        let ceiling = slots.len() * std::mem::size_of::<ConstValueId>() - 1;
        meter.borrow_mut().limits.max_attempt_memory_bytes = ceiling;
        let mut budget = ExecutionBudget::new(meter);
        budget.span = Some(inline_span(80, 4));
        let mut state = ExecutionState::default();
        let mut services = ConstExecutionServices {
            builder: &mut builder,
            constants: &mut constants,
            executables: &FxHashMap::default(),
            scope: &empty_module_scope(),
            string_table: &mut StringTable::new(),
            types: &TypeEnvironment::default(),
            path_fork: &PathInternerFork::empty(),
        };
        // Enter the decoder directly: no frame allocation or earlier charge can refuse first.
        let error = services
            .interpreter(&mut budget, &mut state)
            .evaluate_result_block(carrier, &mut FrameBindings::default())
            .expect_err("the decoder ID vector exceeds the attempt ceiling by one byte");
        let ConstantFoldError::Budget(exhaustion) = error else {
            panic!("expected a decoder memory refusal, got {error:?}");
        };
        assert_eq!(exhaustion.category, ConstBudgetCategory::Memory);
        assert_eq!(exhaustion.span, producer_span);
        assert_eq!(budget.retained_memory_bytes(), 0);
    }

    #[test]
    fn folded_result_decoder_meters_the_live_wrapper_union() {
        use crate::compiler_frontend::ast::expressions::expression_types::FallibleHandling;
        use crate::compiler_frontend::ast::statements::value_production::types::ValueCatchBlock;

        let [outer, inner, common] = ["outer", "inner", "common"].map(|member| {
            SyntheticInterfaceMemberIdentity::new(
                SyntheticInterfaceClass::ProjectContext,
                "source-config",
                member,
            )
        });
        let outer = SyntheticInterfaceProvenance::from_members(vec![outer, common.clone()]);
        let inner = SyntheticInterfaceProvenance::from_members(vec![inner, common]);
        let union = outer.union(&inner);
        assert!(
            union
                .source_config_member_names()
                .eq(["common", "inner", "outer"])
        );
        let mut builder = AstExpressionBuilder::new().expect("builder");
        let mut constants = ConstValueStore::default();
        let slots = [true, false].map(|value| {
            let row = constants
                .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(value), None)
                .expect("scalar result");
            constants
                .with_synthetic_interface_provenance(row, &union)
                .expect("result already carries all facts")
        });
        let result_types = vec![builtin_type_ids::BOOL; slots.len()];
        let call = builder
            .function_call_with_typed_arguments(
                PathId::ROOT,
                Vec::new(),
                result_types.clone(),
                None,
            )
            .expect("typed producer")
            .id();
        let carrier = commit_constant_result_block(&mut builder, call, &slots, PathId::ROOT, None)
            .expect("marked carrier");
        let carrier = builder
            .with_synthetic_interface_provenance(carrier, inner)
            .expect("carrier facts")
            .id();
        let success = builder
            .view(carrier)
            .expect("carrier contract")
            .success_shape();
        let wrapper = builder
            .value_block(
                ValueBlock::Catch(ValueCatchBlock {
                    handled_value: carrier,
                    handler: FallibleHandling::Handler {
                        error: None,
                        body: Vec::new(),
                    },
                    result_type_ids: result_types,
                }),
                None,
                success,
                ValueMode::ImmutableOwned,
            )
            .expect("successful wrapper");
        let wrapped = builder
            .with_synthetic_interface_provenance(wrapper, outer)
            .expect("wrapper facts")
            .id();
        let before = constants.value_count();
        let meter = constants.execution_meter();
        let mut budget = ExecutionBudget::new(meter.clone());
        let mut state = ExecutionState::default();
        let mut services = ConstExecutionServices {
            builder: &mut builder,
            constants: &mut constants,
            executables: &FxHashMap::default(),
            scope: &empty_module_scope(),
            string_table: &mut StringTable::new(),
            types: &TypeEnvironment::default(),
            path_fork: &PathInternerFork::empty(),
        };
        let peak = slots.len()
            * (std::mem::size_of::<ConstValueId>() + std::mem::size_of::<LiveValue>())
            + union.owned_allocation_bytes();
        for limit in [peak - 1, peak] {
            meter.borrow_mut().limits.max_attempt_memory_bytes = limit;
            let result = services
                .interpreter(&mut budget, &mut state)
                .evaluate_result_block(wrapped, &mut FrameBindings::default());
            if limit < peak {
                assert!(matches!(
                    result,
                    Err(ConstantFoldError::Budget(exhaustion))
                        if exhaustion.category == ConstBudgetCategory::Memory
                ));
            } else {
                let decoded = result
                    .expect("wrapper union fits exactly")
                    .expect("success");
                assert!(decoded.iter().map(|slot| slot.shape).eq(slots));
            }
            assert_eq!(services.constants.value_count(), before);
            assert_eq!(budget.retained_memory_bytes(), 0);
            assert_eq!(meter.borrow().retained_memory_bytes, 0);
        }
    }

    #[test]
    fn catch_recovery_requires_and_releases_its_frame_backing() {
        use crate::compiler_frontend::ast::expressions::expression_types::FallibleHandling;
        use crate::compiler_frontend::ast::statements::value_production::types::ValueCatchBlock;
        use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;

        let mut builder = AstExpressionBuilder::new().expect("builder");
        let mut constants = ConstValueStore::default();
        let handled_value = builder
            .bool(&mut constants, true, None, ValueMode::ImmutableOwned)
            .expect("protected expression")
            .id();
        let catch = builder
            .value_block(
                ValueBlock::Catch(ValueCatchBlock {
                    handled_value,
                    handler: FallibleHandling::Handler {
                        error: None,
                        body: Vec::new(),
                    },
                    result_type_ids: Vec::new(),
                }),
                None,
                SuccessShape::Zero,
                ValueMode::ImmutableOwned,
            )
            .expect("catch receiver")
            .id();
        let handler: Rc<[ConstInstruction]> = Rc::from([ConstInstruction {
            kind: ConstInstructionKind::Recover(Vec::new()),
            span: None,
        }]);
        let mut state = ExecutionState {
            handler_bodies: Some(Rc::new(FxHashMap::from_iter([(catch, handler)]))),
            ..ExecutionState::default()
        };
        let meter = constants.execution_meter();
        let mut budget = ExecutionBudget::new(meter.clone());
        let mut services = ConstExecutionServices {
            builder: &mut builder,
            constants: &mut constants,
            executables: &FxHashMap::default(),
            scope: &empty_module_scope(),
            string_table: &mut StringTable::new(),
            types: &TypeEnvironment::default(),
            path_fork: &PathInternerFork::empty(),
        };
        let mut interpreter = services.interpreter(&mut budget, &mut state);
        let mut bindings = FrameBindings::default();
        let frame_bytes = std::mem::size_of::<ExecFrame>();
        for ceiling in [frame_bytes - 1, frame_bytes] {
            meter.borrow_mut().limits.max_attempt_memory_bytes = ceiling;
            let result = interpreter.with_expression_handler(catch, |interpreter| {
                interpreter.execute_builtin_handler(
                    BuiltinErrorCode::CollectionIndexOutOfBounds,
                    None,
                    None,
                    &mut bindings,
                )
            });
            if ceiling < frame_bytes {
                assert!(matches!(result, Err(ConstantFoldError::Budget(_))));
                assert!(interpreter.state.outcome.is_none());
            } else {
                result.expect("one recovery frame fits exactly");
                let slots = interpreter
                    .take_recovery(catch)
                    .expect("read the authored catch outcome")
                    .expect("the recovery reaches its catch receiver");
                assert!(slots.is_empty());
            }
            assert_eq!(interpreter.budget.retained_memory_bytes(), 0);
            assert_eq!(meter.borrow().retained_memory_bytes, 0);
        }
    }
}
