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
        MAX_LOOP_ITERATIONS, ScratchVec, charge_new_value_text, register_precharged_value,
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
        attach_live_provenance, expression_with_value, hard_limit_error,
        publish_live_ordered_string, scalar_result_ast_bytes, stage_result_provenance,
        unsupported_error,
    },
};
use crate::compiler_frontend::ast::ast_nodes::{LoopBindings, MultiBindTargetKind, RangeLoopSpec};
use crate::compiler_frontend::ast::const_eval::{
    ConstBudgetCategory, ConstBudgetExhaustion, ConstBudgetUnit, ConstantFoldError,
    OwnedConstCallSite,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstMemoryCharge, ConstStringValue, ConstValueId, ConstValueMetadata, ConstValuePayload,
    ConstValueStore, PlainTextCursor,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExprId, ExpressionOperationView, PlaceId, SuccessShape,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::statements::match_patterns::MatchPattern;
use crate::compiler_frontend::ast::statements::value_production::expression_build::{
    constant_result_block_slots, validate_result_slots,
};
use crate::compiler_frontend::ast::statements::value_production::types::{
    ValueBlock, optional_cast_catch_target,
};
use crate::compiler_frontend::ast::templates::template::TemplateConstValueKind;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    ConstCollectionCursor, ConstRangeCursor, ConstRangeOperands, TemplateBindingValue,
    TemplateFoldBinding, const_collection_step_value, const_iteration_index,
    const_range_operand_value,
};
use crate::compiler_frontend::ast::templates::template_folding::{
    OrderedTemplateItems, PatternSelection, RequiredCallSiteRewriter, TemplateEmission,
    TirCallExecution, TirSiteInputs,
};
use crate::compiler_frontend::ast::templates::tir::{
    TemplateFoldOutcome, TemplatePreparationMode, TemplatePreparationOutcome, TemplateTirPhase,
    TirView, fold_prepared_live_template, prepare_tir_view_with_source_scope_and_bindings,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::invalid_template_structure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, project_config,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, CompilerStage, InvalidTemplateStructureReason,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringId;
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
    ValueBlock {
        receiver: Rc<ValueReceiver>,
        outer_selection: SyntheticInterfaceProvenance,
    },
}

/// Authored source, optional stride and span of one collection-loop instruction.
struct CollectionLoopSpec {
    iterable: ExprId,
    step: Option<ExprId>,
    span: Option<SourceSpan>,
}

/// One active collection-loop frame.
struct CollectionFrame {
    iterable: LiveValue,
    /// The text snapshot and seekable cursor of a text source whose scalars are bound. A stride
    /// jumps between scalar indices, so each visit seeks rather than scanning forward.
    text: Option<(StringId, PlainTextCursor)>,
    /// The shared signed-step walk over the source indices captured at loop entry.
    cursor: ConstCollectionCursor,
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
        let saved_selection = std::mem::take(&mut self.state.selection_provenance);
        let saved_writes = std::mem::take(&mut self.state.write_provenance);
        // The budget span names the source that spends the allowance. A callee leaves its last
        // instruction there, and its first frame charges before reading its own instruction span,
        // so enter the callee's source now and restore the caller's span on unwind. Otherwise a
        // refusal on entry or after return pairs one body's span with the other body's donor.
        let saved_span = self.budget.span;
        let first_imported_value = executable
            .donor_identity
            .as_ref()
            .filter(|donor| self.body_donor_identity(saved_body).as_ref() != Some(*donor))
            .map(|_| self.constants.value_count());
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
        let mut body_selection =
            std::mem::replace(&mut self.state.selection_provenance, saved_selection);
        let writes = std::mem::replace(&mut self.state.write_provenance, saved_writes);
        body_selection.merge(&writes);
        self.finish_body(
            result,
            first_imported_value,
            executable.donor_identity.as_ref(),
            saved_span,
            &body_selection,
        )
    }

    // Keep result publication and diagnostic temporaries off the recursive call path.
    fn finish_body(
        &mut self,
        mut result: Result<FrameOutcome, ConstantFoldError>,
        first_imported_value: Option<usize>,
        donor: Option<&FrozenIdentityHandle>,
        saved_span: Option<SourceSpan>,
        body_selection: &SyntheticInterfaceProvenance,
    ) -> Result<ScratchVec<LiveValue>, ConstantFoldError> {
        if let (Some(first), Some(donor)) = (first_imported_value, donor) {
            if result.is_ok()
                && let Err(error) = self.detach_imported_result_sites(first, donor)
            {
                result = Err(error);
            }
            if result.is_err() {
                self.constants.clear_imported_spans(first);
            }
        }
        self.budget.span = saved_span;
        let result = result.map_err(|error| attach_donor_identity(error, donor))?;
        match result {
            FrameOutcome::Return(mut slots) => {
                self.attach_selection_provenance(&mut slots, body_selection)?;
                Ok(slots)
            }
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
                ExecFrame::ValueBlock { .. } => {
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
                step,
                body,
                span,
            } => self.execute_collection_loop(
                loop_bindings,
                CollectionLoopSpec {
                    iterable: *iterable,
                    step: *step,
                    span: *span,
                },
                body,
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
                let outer_selection = self.state.selection_provenance.clone();
                frames.push(
                    ExecFrame::ValueBlock {
                        receiver: Rc::clone(receiver),
                        outer_selection,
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
        let view = self.builder.view(expression)?;
        let span = view.span();
        if let ExpressionOperationView::Constant(shape) = view.operation()
            && let Some(first_local_definition) = self.constants.first_local_definition(path, shape)
            && self.constants.shared_allocation(shape).is_some()
        {
            self.budget.span = span;
            self.budget.step()?;
            let value =
                self.materialize_folded_local(shape, permission, first_local_definition, bindings)?;
            return self.bind_slot(bindings, path, value, permission);
        }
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
        let Some(mut slots) = self.evaluate_value_slots(values, bindings)? else {
            return Ok(());
        };
        let (receiver, outer_selection) = loop {
            match frames.pop() {
                Some(ExecFrame::ValueBlock {
                    receiver,
                    outer_selection,
                }) => break (receiver, outer_selection),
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
        let block_selection =
            std::mem::replace(&mut self.state.selection_provenance, outer_selection);
        self.attach_selection_provenance(&mut slots, &block_selection)?;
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
        // Evaluate the authored slots before checking the bounds or step. A control
        // transfer from any slot skips the remaining slots and the loop.
        let Some(start) = self.evaluate_range_bound(range.start, bindings)? else {
            return Ok(());
        };
        let Some(end) = self.evaluate_range_bound(range.end, bindings)? else {
            return Ok(());
        };
        let step = if let Some(expression) = range.step {
            let Some(value) = self.evaluate_range_bound(expression, bindings)? else {
                return Ok(());
            };
            Some((expression, value))
        } else {
            None
        };
        let step_span = range
            .step
            .map(|step| self.builder.view(step))
            .transpose()?
            .and_then(|step| step.span())
            .or(span);
        let operand = |expression, value| -> Result<_, ConstantFoldError> {
            let span = self.builder.view(expression)?.span();
            Ok(const_range_operand_value(value, self.constants, span)?)
        };
        let operands = ConstRangeOperands {
            start: operand(range.start, start)?,
            end: operand(range.end, end)?,
            step: step
                .map(|(expression, value)| operand(expression, value))
                .transpose()?,
        };
        let cursor =
            ConstRangeCursor::for_execution(range, operands, MAX_LOOP_ITERATIONS, span, step_span)?;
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
        spec: CollectionLoopSpec,
        body: &Rc<[ConstInstruction]>,
        frames: &mut ScratchVec<ExecFrame>,
        bindings: &mut FrameBindings,
    ) -> Result<(), ConstantFoldError> {
        let CollectionLoopSpec {
            iterable,
            step,
            span,
        } = spec;
        let Some(iterable) = self.evaluate_expression(iterable, bindings)? else {
            return Ok(());
        };
        self.record_selection_provenance(iterable.shape);
        if !matches!(
            self.constants.payload(iterable.shape),
            Some(ConstValuePayload::Collection(_) | ConstValuePayload::String(_))
        ) {
            return Err(unsupported_error(
                labels::COLLECTION_LOOP,
                span,
                self.string_table,
            ));
        }
        let end = self.live_collection_length(iterable, span)?;

        // The step follows the source and its captured length. The cursor refuses a zero step
        // before the empty-source shortcut, as runtime lowering does.
        let (step, step_span) = match step {
            Some(expression) => {
                let Some(value) = self.evaluate_range_bound(expression, bindings)? else {
                    return Ok(());
                };
                let step_span = self.builder.view(expression)?.span().or(span);
                (
                    const_collection_step_value(value, self.constants, step_span)?,
                    step_span,
                )
            }
            None => (1, span),
        };
        let cursor = ConstCollectionCursor::new(end, step, MAX_LOOP_ITERATIONS, step_span, span)?;
        if end != 0 {
            // An item cursor retains shared access between visits. A count-only
            // loop uses just the already captured length.
            let binds_items = loop_bindings.item.is_some();
            let iterable = if binds_items {
                self.acquire_shared_value(iterable, span)?
            } else {
                iterable
            };
            let text = if binds_items && self.is_live_text(iterable) {
                Some((
                    self.observed_text(iterable, span)?,
                    PlainTextCursor::default(),
                ))
            } else {
                None
            };
            frames.push(
                ExecFrame::Collection(CollectionFrame {
                    iterable,
                    text,
                    cursor,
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
        let Some(counter) = cursor.next_counter()? else {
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
        let Some(index) = frame.cursor.next_index()? else {
            return Ok(());
        };
        let count = self.constants.value_count();
        if let Some(item) = &frame.loop_bindings.item {
            self.budget.span = frame.span;
            let value = match &mut frame.text {
                Some((text, cursor)) => self.live_collection_seek_text_item(
                    frame.iterable,
                    index,
                    *text,
                    cursor,
                    frame.span,
                )?,
                None => self.live_collection_item(frame.iterable, index, frame.span)?,
            }
            .ok_or_else(|| {
                unsupported_error(
                    labels::COLLECTION_BOUNDS_ERROR,
                    frame.span,
                    self.string_table,
                )
            })?;
            self.bind_slot(bindings, item.id, value, Permission::ReadOnly)?;
        }
        self.bind_iteration_index(&frame.loop_bindings, index, bindings)?;
        charge_new_value_text(self.constants, self.string_table, count, self.budget)?;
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

    fn evaluate_range_bound(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<Option<ConstValueId>, ConstantFoldError> {
        let view = self.builder.view(expression)?;
        if let ExpressionOperationView::Constant(value) = view.operation() {
            self.record_selection_provenance(value);
            return Ok(Some(value));
        }
        if view.success_shape().single().is_none() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "range bound used before its single numeric slot was available",
            )
            .into());
        }
        Ok(self
            .evaluate_expression(expression, bindings)?
            .map(|value| {
                self.record_selection_provenance(value.shape);
                value.shape
            }))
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
            let value = const_iteration_index(index, position, self.constants)?;
            self.bind_slot(
                bindings,
                index.id,
                LiveValue::leaf(value, Permission::ReadOnly),
                Permission::ReadOnly,
            )?;
        }
        Ok(())
    }

    pub(super) fn record_selection_provenance(&mut self, value: ConstValueId) {
        if let Some(metadata) = self.constants.metadata(value)
            && !metadata.synthetic_interface_provenance.is_empty()
        {
            self.state
                .selection_provenance
                .merge(&metadata.synthetic_interface_provenance);
        }
    }

    pub(super) fn attach_selection_provenance(
        &mut self,
        slots: &mut [LiveValue],
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<(), ConstantFoldError> {
        if provenance.is_empty() {
            return Ok(());
        }
        for slot in slots {
            slot.shape = attach_live_provenance(
                self.constants,
                self.string_table,
                self.budget,
                slot.shape,
                provenance,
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
        self.record_selection_provenance(value.shape);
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

    /// Enter an acyclic call, checking the hard depth bound on the existing frame stack.
    ///
    /// WHY: the budget owns the frame stack and its hard bound, while this interpreter owns the
    ///      executables table that resolves each call site's declaring-domain owner.
    pub(super) fn enter_call(
        &mut self,
        callee: PathId,
        span: Option<SourceSpan>,
    ) -> Result<(), ConstantFoldError> {
        // An initializer can execute while declarations are still being prepared. A repeated
        // active body is already an exact cycle, even before the module-wide graph is complete.
        if self.state.current_body == Some(callee)
            || self
                .budget
                .call_stack
                .iter()
                .any(|frame| frame.owner_body == Some(callee))
        {
            return Err(ConstantFoldError::Diagnostic(
                project_config::circular_dependency(callee, span),
            ));
        }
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
            fold_context.eager_ordered_types = Some(self.types);
            fold_context.template_output_limits = Some(template_output_limits);
            fold_context.template_work = Some(template_work);
            fold_context.required_call_rewriter = Some(TirCallExecution::Body(&mut site_rewriter));
            fold_prepared_live_template(&preparation, tir_view, &mut fold_context)?
        };
        drop(template_store);
        let TemplateFoldOutcome::Completed(mut result) = result else {
            if self.state.outcome.is_none() {
                crate::compiler_bug!(
                    CompilerStage::ConstantEvaluation,
                    "A live template transferred without a const execution outcome"
                );
            }
            return Ok(None);
        };
        if let Some(diagnostic) = result.take_required_diagnostic() {
            return Err(ConstantFoldError::Diagnostic(diagnostic));
        }
        match result.emission {
            TemplateEmission::Collection {
                items: OrderedTemplateItems::Live(items),
                collection_type,
                ..
            } => {
                let mut metadata = {
                    let view = builder.view(expression)?;
                    ConstValueStore::metadata_from_view(view, ConstValueKind::Composite)?
                };
                metadata.type_id = collection_type;
                metadata.synthetic_interface_provenance = metadata
                    .synthetic_interface_provenance
                    .union(&result.provenance);
                charge_new_value_text(constants, string_table, value_count, budget)?;
                Ok(Some(self.seal_ordered_items(metadata, items)?))
            }
            TemplateEmission::Collection {
                items: OrderedTemplateItems::Folded(_),
                ..
            } => Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "Required ordered template lost its live members.",
            )
            .into()),
            emission => {
                let string_value = match emission {
                    TemplateEmission::Output(value) => value,
                    TemplateEmission::NoOutput => ConstStringValue::Text(string_table.intern("")),
                    TemplateEmission::Collection { .. } => unreachable!(),
                };
                let mut metadata = {
                    let view = builder.view(expression)?;
                    ConstValueStore::metadata_from_view(view, ConstValueKind::RenderableTemplate)?
                };
                metadata.synthetic_interface_provenance = metadata
                    .synthetic_interface_provenance
                    .union(&result.provenance);
                let value =
                    constants.insert_value(metadata, ConstValuePayload::String(string_value))?;
                charge_new_value_text(constants, string_table, value_count, budget)?;
                Ok(Some(self.materialize_value(value, Permission::Writable)?))
            }
        }
    }

    fn seal_ordered_items(
        &mut self,
        metadata: ConstValueMetadata,
        items: Vec<TirOrderedValue>,
    ) -> Result<LiveValue, ConstantFoldError> {
        for item in &items {
            self.validate_live_value(item.0, metadata.span)?;
        }
        if metadata.type_id == crate::compiler_frontend::datatypes::builtin_type_ids::STRING {
            self.budget
                .check_text_bytes(items.len().saturating_mul(4), metadata.span)?;
            let mut text = String::with_capacity(items.len());
            for item in items {
                let Some(ConstValuePayload::Char(scalar)) = self.constants.payload(item.0.shape)
                else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "Ordered text retained a non-character element.",
                    )
                    .into());
                };
                text.push(*scalar);
            }
            let value = ConstStringValue::Text(self.string_table.get_or_intern(text));
            let shape = super::values::publish_live_ordered_string(
                self.constants,
                self.string_table,
                self.budget,
                metadata,
                value,
            )?;
            return self.materialize_value(shape, Permission::Writable);
        }
        self.precharge_live_constructor(
            items.len(),
            std::mem::size_of::<ConstValueId>(),
            metadata.span,
        )?;
        let index = self.constants.value_count();
        let shape = self.constants.insert_value(
            metadata,
            ConstValuePayload::Collection(items.iter().map(|item| item.0.shape).collect()),
        )?;
        register_precharged_value(self.constants, self.string_table, index, self.budget)?;
        self.state
            .storage
            .allocate(shape, items.into_iter().map(|item| item.0), self.budget)
    }
}

/// An attempt-local collection source. Only the executor can inspect its live witness.
pub(crate) struct TirCollectionCapture {
    value: LiveValue,
    expression: ExprId,
    text_cursor: Option<(
        crate::compiler_frontend::symbols::string_interning::StringId,
        PlainTextCursor,
    )>,
    pub(crate) len: usize,
    pub(crate) provenance: SyntheticInterfaceProvenance,
}
/// Selected edge retained only until its enclosing TIR iteration finishes.
#[derive(Clone)]
pub(crate) struct TirLiveItem {
    binding: LiveBinding,
    pub(crate) provenance: Rc<SyntheticInterfaceProvenance>,
    // Live bindings carry their allocation charge through TIR scope restoration.
    binding_charge: Option<Rc<ConstMemoryCharge>>,
}

/// Attempt-local witness for one evaluated ordered contribution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TirOrderedValue(LiveValue);

impl TirOrderedValue {
    pub(crate) fn folded_scalar(id: ConstValueId) -> Self {
        Self(LiveValue::leaf(id, Permission::Writable))
    }

    /// The stored value this member currently holds.
    pub(crate) fn shape(self) -> ConstValueId {
        self.0.shape
    }
}

fn reserve_live_binding_charge(
    budget: &mut ExecutionBudget,
    count: usize,
    provenance: &SyntheticInterfaceProvenance,
    span: Option<SourceSpan>,
) -> Result<Option<Rc<ConstMemoryCharge>>, ConstantFoldError> {
    if count == 0 {
        return Ok(None);
    }
    let per_item = std::mem::size_of::<TemplateFoldBinding>()
        .saturating_add(std::mem::size_of::<SyntheticInterfaceProvenance>())
        .saturating_add(2 * std::mem::size_of::<usize>())
        .saturating_add(provenance.owned_allocation_bytes());
    let bytes = count.saturating_mul(per_item).saturating_add(
        std::mem::size_of::<ConstMemoryCharge>() + 2 * std::mem::size_of::<usize>(),
    );
    budget.retain_memory_bytes(bytes, span)?;
    Ok(Some(Rc::new(budget.memory_charge(bytes))))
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
                    TemplateBindingValue::LoopItem { .. }
                    | TemplateBindingValue::LoopIndex { .. } => continue,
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
        binding_charge: Option<Rc<ConstMemoryCharge>>,
    ) -> Result<TirLiveItem, ConstantFoldError> {
        interpreter.budget.span = span;
        value.shape = attach_live_provenance(
            interpreter.constants,
            interpreter.string_table,
            interpreter.budget,
            value.shape,
            provenance,
        )?;
        let metadata = interpreter.constants.metadata(value.shape);
        let provenance = metadata
            .map(|metadata| &metadata.synthetic_interface_provenance)
            .unwrap_or(provenance);
        let binding_charge = match binding_charge {
            Some(charge) => Some(charge),
            None => reserve_live_binding_charge(interpreter.budget, 1, provenance, span)?,
        };
        let provenance = provenance.clone();
        let site = interpreter.access_site(span);
        let binding = interpreter.state.storage.bind_slot(
            value,
            Permission::ReadOnly,
            site,
            interpreter.budget,
        )?;
        Ok(TirLiveItem {
            binding,
            provenance: Rc::new(provenance),
            binding_charge,
        })
    }
}

impl RequiredCallSiteRewriter for ExecutorSiteRewriter<'_> {
    fn evaluate_ordered_site(
        &mut self,
        expression: ExprId,
        splice: bool,
        inputs: TirSiteInputs<'_>,
    ) -> Result<Option<(TirOrderedValue, usize, SyntheticInterfaceProvenance)>, ConstantFoldError>
    {
        self.with_bindings(inputs, |interpreter, bindings| {
            let span = interpreter.builder.view(expression)?.span();
            let Some(value) = interpreter.evaluate_expression(expression, bindings)? else {
                return Ok(None);
            };
            interpreter.validate_live_value(value, span)?;
            let count = if splice {
                interpreter.live_collection_length(value, span)?
            } else {
                1
            };
            let provenance = interpreter
                .constants
                .metadata(value.shape)
                .map(|metadata| metadata.synthetic_interface_provenance.clone())
                .unwrap_or_default();
            Ok(Some((TirOrderedValue(value), count, provenance)))
        })
    }

    fn ordered_item(
        &mut self,
        value: TirOrderedValue,
        span: Option<SourceSpan>,
        provenance: &SyntheticInterfaceProvenance,
        inputs: TirSiteInputs<'_>,
    ) -> Result<TirLiveItem, ConstantFoldError> {
        self.with_bindings(
            TirSiteInputs {
                bindings: &[],
                ..inputs
            },
            |interpreter, _| {
                interpreter.budget.span = span;
                interpreter.validate_live_value(value.0, span)?;
                let metadata_provenance = interpreter
                    .constants
                    .metadata(value.0.shape)
                    .map(|metadata| metadata.synthetic_interface_provenance.clone());
                let mut provenance = provenance.clone();
                if let Some(metadata_provenance) = metadata_provenance {
                    provenance.merge(&metadata_provenance);
                }
                Self::live_item(interpreter, value.0, span, &provenance, None)
            },
        )
    }

    fn append_ordered_members(
        &mut self,
        source: TirOrderedValue,
        count: usize,
        span: Option<SourceSpan>,
        destination: &mut Vec<TirOrderedValue>,
        inputs: TirSiteInputs<'_>,
    ) -> Result<(), ConstantFoldError> {
        self.with_bindings(
            TirSiteInputs {
                bindings: &[],
                ..inputs
            },
            |interpreter, _| {
                interpreter.validate_live_value(source.0, span)?;
                if interpreter.is_live_text(source.0) {
                    let text = interpreter.observed_text(source.0, span)?;
                    let mut offset = 0;
                    for _ in 0..count {
                        interpreter.budget.step()?;
                        let scalar = interpreter.string_table.resolve(text)[offset..]
                            .chars()
                            .next()
                            .expect("the validated text member count bounds traversal");
                        offset += scalar.len_utf8();
                        let id = interpreter.insert_char(scalar, span)?;
                        destination
                            .push(TirOrderedValue(LiveValue::leaf(id, Permission::Writable)));
                    }
                    return Ok(());
                }
                let allocation = source
                    .0
                    .allocation
                    .expect("validated ordered splice source");
                let members = interpreter.state.storage.children(allocation);
                debug_assert_eq!(members.len(), count);
                destination.extend(members.map(TirOrderedValue));
                Ok(())
            },
        )
    }

    fn seal_ordered_collection(
        &mut self,
        type_id: TypeId,
        items: Vec<TirOrderedValue>,
        provenance: SyntheticInterfaceProvenance,
        span: Option<SourceSpan>,
        inputs: TirSiteInputs<'_>,
    ) -> Result<TirOrderedValue, ConstantFoldError> {
        self.with_bindings(
            TirSiteInputs {
                bindings: &[],
                ..inputs
            },
            |interpreter, _| {
                let mut metadata =
                    ConstValueMetadata::resolved(type_id, span, ValueMode::ImmutableOwned);
                metadata.value_kind = ConstValueKind::Composite;
                metadata.synthetic_interface_provenance = provenance;
                Ok(TirOrderedValue(
                    interpreter.seal_ordered_items(metadata, items)?,
                ))
            },
        )
    }

    fn seal_ordered_string(
        &mut self,
        value: ConstStringValue,
        inputs: TirSiteInputs<'_>,
    ) -> Result<TirOrderedValue, ConstantFoldError> {
        let metadata = ConstValueMetadata::resolved(
            crate::compiler_frontend::datatypes::ids::builtin_type_ids::STRING,
            self.budget.span,
            ValueMode::ImmutableOwned,
        );
        self.with_bindings(
            TirSiteInputs {
                bindings: &[],
                ..inputs
            },
            |interpreter, _| {
                let value = publish_live_ordered_string(
                    interpreter.constants,
                    interpreter.string_table,
                    interpreter.budget,
                    metadata,
                    value,
                )?;
                Ok(TirOrderedValue(
                    interpreter.materialize_value(value, Permission::Writable)?,
                ))
            },
        )
    }

    fn rewrite_site(
        &mut self,
        expression: ExprId,
        inputs: TirSiteInputs<'_>,
    ) -> Result<Option<ExprId>, ConstantFoldError> {
        if inputs.source_scope.is_none() {
            return Ok(Some(expression));
        }
        // TIR owns nested template traversal and constant expressions already have values.
        if matches!(
            inputs.expression_builder.view(expression)?.operation(),
            ExpressionOperationView::Template(_) | ExpressionOperationView::Constant(_)
        ) {
            return Ok(Some(expression));
        }
        self.with_bindings(inputs, |interpreter, bindings| {
            let Some(value) = interpreter.evaluate_expression(expression, bindings)? else {
                return Ok(None);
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
            Ok(Some(
                interpreter
                    .builder
                    .with_synthetic_interface_provenance(
                        interpreter.builder.own(replacement),
                        provenance,
                    )?
                    .id(),
            ))
        })
    }

    fn capture_collection(
        &mut self,
        expression: ExprId,
        needs_items: bool,
        inputs: TirSiteInputs<'_>,
    ) -> Result<Option<TirCollectionCapture>, ConstantFoldError> {
        self.with_bindings(inputs, |interpreter, bindings| {
            let Some(mut value) = interpreter.evaluate_expression(expression, bindings)? else {
                return Ok(None);
            };
            if !matches!(
                interpreter.constants.payload(value.shape),
                Some(ConstValuePayload::Collection(_) | ConstValuePayload::String(_))
            ) {
                let span = interpreter.builder.view(expression)?.span();
                return Err(ConstantFoldError::Diagnostic(invalid_template_structure(
                    InvalidTemplateStructureReason::TemplateLoopSourceNotConst,
                    span,
                )));
            };
            let span = interpreter.builder.view(expression)?.span();
            let len = interpreter.live_collection_length(value, span)?;
            let provenance = interpreter
                .constants
                .metadata(value.shape)
                .map(|metadata| metadata.synthetic_interface_provenance.clone())
                .unwrap_or_default();
            if needs_items && len != 0 {
                value = interpreter.acquire_shared_value(value, span)?;
            }
            let text_cursor = if needs_items && interpreter.is_live_text(value) {
                Some((
                    interpreter.observed_text(value, span)?,
                    PlainTextCursor::default(),
                ))
            } else {
                None
            };
            Ok(Some(TirCollectionCapture {
                value,
                expression,
                text_cursor,
                len,
                provenance,
            }))
        })
    }

    fn collection_item(
        &mut self,
        capture: &mut TirCollectionCapture,
        index: usize,
        span: Option<SourceSpan>,
        provenance: &SyntheticInterfaceProvenance,
        inputs: TirSiteInputs<'_>,
    ) -> Result<TirLiveItem, ConstantFoldError> {
        self.with_bindings(inputs, |interpreter, _| {
            let span = span.or(interpreter.builder.view(capture.expression)?.span());
            let value = if let Some((text, cursor)) = &mut capture.text_cursor {
                interpreter.live_collection_seek_text_item(
                    capture.value,
                    index,
                    *text,
                    cursor,
                    span,
                )
            } else {
                interpreter.live_collection_item(capture.value, index, span)
            }?
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "TIR collection index left the captured source",
                )
            })?;
            Self::live_item(interpreter, value, span, provenance, None)
        })
    }

    fn capture_pattern(
        &mut self,
        expression: ExprId,
        pattern: &MatchPattern,
        source_provenance: &SyntheticInterfaceProvenance,
        inputs: TirSiteInputs<'_>,
    ) -> Result<Option<PatternSelection>, ConstantFoldError> {
        self.with_bindings(inputs, |interpreter, bindings| {
            let span = interpreter.builder.view(expression)?.span();
            let Some((value, _, _)) = interpreter.select_subject(expression, bindings)? else {
                return Ok(None);
            };
            let mut provenance = interpreter
                .constants
                .metadata(value.shape)
                .map(|metadata| metadata.synthetic_interface_provenance.clone())
                .unwrap_or_default();
            let mut captures = ScratchVec::new();
            // Guard views belong to this selection only. The TIR body installs
            // its returned bindings separately for each selected scope.
            let mut selection_bindings = FrameBindings::default();
            if !interpreter.pattern_matches(
                pattern,
                value,
                &mut selection_bindings,
                &mut captures,
            )? {
                return Ok(Some((None, provenance)));
            }
            provenance.merge(source_provenance);
            for capture in captures.iter() {
                if let Some(metadata) = interpreter.constants.metadata(capture.value.shape) {
                    provenance.merge(&metadata.synthetic_interface_provenance);
                }
            }
            let count = captures.len();
            let charge = reserve_live_binding_charge(interpreter.budget, count, &provenance, span)?;
            let mut items = Vec::with_capacity(count);
            for capture in captures.iter() {
                let mut item = if capture.mutable {
                    let site = interpreter.access_site(span);
                    let binding = interpreter.state.storage.acquire_alias(
                        capture.place,
                        site,
                        interpreter.budget,
                    )?;
                    TirLiveItem {
                        binding,
                        provenance: Rc::new(provenance.clone()),
                        binding_charge: None,
                    }
                } else {
                    Self::live_item(
                        interpreter,
                        capture.value,
                        span,
                        &provenance,
                        charge.clone(),
                    )?
                };
                item.binding_charge = charge.clone();
                items.push(TemplateFoldBinding {
                    path: capture.path,
                    value: TemplateBindingValue::Live(item),
                });
            }
            Ok(Some((Some(items), provenance)))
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
#[path = "tests/result_accounting.rs"]
mod result_accounting_tests;
