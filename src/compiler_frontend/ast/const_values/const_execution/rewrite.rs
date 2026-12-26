//! Required const-call rewriting over typed expressions.
//!
//! WHAT: replaces required source const calls with folded constants, both in ordinary program
//!       expressions and while a prepared const body executes.
//! WHY: folding runs before expression freezing and HIR lowering, so the final AST must already
//!      contain the replacement.
//! MUST NOT: own executable preparation, the executed-frame machine or eligibility policy. It
//!           invokes those owners and keeps only the AST rewrite transaction.

use super::budget::{
    ExecutionBudget, ScratchVec, charge_new_value_text, register_precharged_value,
};
use super::labels;
use super::places::unwrap_fallible_expression;
use super::state::{ConstExecutionServices, ConstInterpreter, ExecutionState, FrameBindings};
use super::storage::{LiveValue, Permission};
use super::values::{
    attach_live_provenance, call_result_ast_bytes, commit_call_result, constant_index,
    expression_with_value, project_constant_value, unsupported_error, validate_call_results,
};
use super::{ConstFunctionExecutable, ProjectedConstant, ResolvedPlaceProjection};
use crate::compiler_frontend::ast::const_eval::{
    ConstantFoldError, ConstantFoldOutcome, FoldRequirement, FoldServices, constant_fold,
    fold_constant_content,
};
use crate::compiler_frontend::ast::const_values::binding::complete_initializer_template;
use crate::compiler_frontend::ast::const_values::required_calls::{
    has_deferred_required_call, has_required_call,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_rewrite::rewrite_expression_children;
use crate::compiler_frontend::ast::expressions::expression_rewrite::{
    promote_replacement, replacement_input,
};
use crate::compiler_frontend::ast::expressions::expression_store::CompletedOperation;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOp, ExpressionOperationView, LogicalOperator,
    OccurrenceFacts, PlaceProjectionView, SuccessShape,
};
use crate::compiler_frontend::ast::expressions::parse_expression_templates::try_fold_template_expression;
use crate::compiler_frontend::ast::statements::collections::check_completed_map_keys;
use crate::compiler_frontend::ast::statements::value_production::types::ValueBlock;
use crate::compiler_frontend::ast::templates::template::TemplateType;
use crate::compiler_frontend::ast::templates::template_control_flow::TemplateFoldBinding;
use crate::compiler_frontend::ast::templates::tir::{
    CapacityProofMode, OrdinaryTemplateCalls, TirView, prove_fixed_template_capacity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompileTimeEvaluationErrorReason;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use std::num::NonZeroU32;

struct ConstCallSite {
    path: PathId,
    span: Option<SourceSpan>,
}

/// Rewrite every required source const call inside one expression into its folded value.
pub(crate) fn rewrite_required_const_calls(
    mut services: ConstExecutionServices<'_>,
    root: ExprId,
    captures: &[TemplateFoldBinding],
) -> Result<ExprId, ConstantFoldError> {
    let mut budget = ExecutionBudget::new(services.constants.execution_meter());
    let mut state = ExecutionState::default();
    let mut interpreter = services.interpreter(&mut budget, &mut state);
    interpreter.rewrite_with_bindings(
        root,
        RewriteMode::RequiredExpression(captures),
        &mut FrameBindings::default(),
    )
}

/// Why one typed-expression rewrite is running.
#[derive(Clone, Copy)]
enum RewriteMode<'a> {
    /// Fold required source calls without completing unrelated runtime expressions.
    RequiredExpression(&'a [TemplateFoldBinding]),
    /// Execute a prepared const body: every completed expression may fold.
    InterpretedBody,
}

impl RewriteMode<'_> {
    /// Whether collection reads, template completion and fallible unwrapping fold on completion.
    fn folds_auxiliary(self) -> bool {
        matches!(self, Self::InterpretedBody)
    }
}

/// A rewrite either leaves an expression for its consumer or delivers a root call's checked slots.
pub(super) enum RewriteOutput {
    Expression(ExprId),
    Value(LiveValue),
    CallResults(ScratchVec<LiveValue>),
}

/// One pending rewriter action.
enum RewriteStep {
    /// Required-call actions in an ordinary AST walk. Their backing is metered independently
    /// of the unrelated runtime expression traversal that resumes after this call.
    RequiredCallSteps(Vec<RewriteStep>),
    TemplateOperand {
        expression: ExprId,
        calls: Box<OrdinaryTemplateCalls>,
    },
    Enter {
        expression: ExprId,
    },
    Complete {
        expression: ExprId,
        base: usize,
    },
    CompleteCall {
        expression: ExprId,
        base: usize,
        argument_base: usize,
        call: ConstCallSite,
    },
    HoldOperand {
        expression: ExprId,
        access: OperandAccess,
    },
    CompleteLogical {
        expression: ExprId,
        base: usize,
        right: ExprId,
        operation: LogicalOperator,
    },
    DecExponent(bool),
    RestoreSlots {
        base: OperandBase,
        slots: Vec<usize>,
    },
}

enum OperandBase {
    Live(usize),
    Replacements(usize),
}

#[derive(Clone, Copy)]
enum OperandAccess {
    SharedArgument,
    StoredValue,
}

/// One iterative typed-expression rewrite.
struct RewriteWalk<'walk, 'services> {
    interpreter: &'walk mut ConstInterpreter<'services>,
    bindings: &'walk mut FrameBindings,
    mode: RewriteMode<'walk>,
    root: ExprId,
    direct_producer: Option<ExprId>,
    steps: Vec<RewriteStep>,
    /// Children execute in authored order. At completion `results[base..]` holds
    /// the direct (original, replacement) pairs in the parent's resolved order.
    /// After inheriting provenance the parent replaces that slice with its own pair.
    results: Vec<(ExprId, ExprId)>,
    live_results: Vec<LiveValue>,
    scratch_bytes: usize,
    dec_depth: u32,
    /// A required argument may contain a template below a constructor or coercion.
    /// Sibling runtime expressions must not inherit that completion requirement.
    argument_depth: usize,
}

impl ConstInterpreter<'_> {
    /// Rewrite one expression tree, restoring every installed catch handler on any exit.
    fn rewrite_with_bindings(
        &mut self,
        root: ExprId,
        mode: RewriteMode<'_>,
        bindings: &mut FrameBindings,
    ) -> Result<ExprId, ConstantFoldError> {
        let RewriteOutput::Expression(expression) = self.run_rewrite(root, mode, bindings, None)?
        else {
            unreachable!("an AST rewrite does not request direct call results");
        };
        Ok(expression)
    }

    pub(super) fn rewrite_for_value(
        &mut self,
        root: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<RewriteOutput, ConstantFoldError> {
        let producer = unwrap_fallible_expression(root, self.builder)?;
        let producer_view = self.builder.view(producer)?;
        if matches!(
            producer_view.operation(),
            ExpressionOperationView::ValueBlock(ValueBlock::LexicalScope(block))
                if block.folded_result
        ) {
            // The result receiver validates and thaws the whole group. Walking its constant
            // children here would thaw them independently before that validation can run.
            return Ok(RewriteOutput::Expression(root));
        }
        let direct_producer = producer_view
            .operation()
            .source_const_call()
            .map(|_| producer);
        self.run_rewrite(
            root,
            RewriteMode::InterpretedBody,
            bindings,
            direct_producer,
        )
    }

    fn run_rewrite(
        &mut self,
        root: ExprId,
        mode: RewriteMode<'_>,
        bindings: &mut FrameBindings,
        direct_producer: Option<ExprId>,
    ) -> Result<RewriteOutput, ConstantFoldError> {
        self.budget.span = self.builder.view(root)?.span();
        let mut walk = RewriteWalk {
            interpreter: self,
            bindings,
            mode,
            root,
            direct_producer,
            steps: Vec::new(),
            results: Vec::new(),
            live_results: Vec::new(),
            scratch_bytes: 0,
            dec_depth: 0,
            argument_depth: 0,
        };
        let result = walk
            .push_step(RewriteStep::Enter { expression: root })
            .and_then(|()| walk.run());
        walk.interpreter
            .budget
            .release_memory_bytes(walk.scratch_bytes);
        result
    }
}

impl RewriteWalk<'_, '_> {
    fn push_step(&mut self, step: RewriteStep) -> Result<(), ConstantFoldError> {
        if self.mode.folds_auxiliary() {
            self.interpreter
                .budget
                .reserve_scratch(&mut self.steps, 1, &mut self.scratch_bytes)?;
        }
        self.steps.push(step);
        Ok(())
    }

    fn push_live_result(&mut self, value: LiveValue) -> Result<(), ConstantFoldError> {
        self.interpreter.budget.reserve_scratch(
            &mut self.live_results,
            1,
            &mut self.scratch_bytes,
        )?;
        self.live_results.push(value);
        Ok(())
    }

    fn hold_operand(
        &mut self,
        expression: ExprId,
        access: OperandAccess,
    ) -> Result<(), ConstantFoldError> {
        let span = self.interpreter.builder.view(expression)?.span();
        if !self.mode.folds_auxiliary() {
            // Complete each ordinary-program operand at its authored position. The replacement
            // pair stays in the AST walk until dispatch has collected its occurrence provenance.
            let &(_, replacement) = self.results.last().ok_or_else(live_operand_mismatch)?;
            let Some(value) = self
                .interpreter
                .fold_to_constant(replacement, self.bindings)?
            else {
                if self.interpreter.state.outcome.is_some() {
                    return Ok(());
                }
                return Err(ConstantFoldError::Diagnostic(
                    choices_control_flow::compile_time_evaluation_error(
                        CompileTimeEvaluationErrorReason::ConstCallRequiresConstantArguments,
                        None,
                        span,
                    ),
                ));
            };
            let value = self
                .interpreter
                .materialize_value(value, Permission::ReadOnly)?;
            self.push_live_result(value)?;
        }
        let value = self
            .live_results
            .last_mut()
            .ok_or_else(live_operand_mismatch)?;
        *value = match access {
            OperandAccess::SharedArgument => self.interpreter.acquire_shared_value(*value, span)?,
            OperandAccess::StoredValue => {
                self.interpreter.budget.span = span;
                let site = self.interpreter.access_site(span);
                self.interpreter.state.storage.hold_operand(
                    *value,
                    site,
                    self.interpreter.budget,
                )?
            }
        };
        Ok(())
    }

    fn annotate_live_value(
        &mut self,
        expression: ExprId,
        value: ConstValueId,
    ) -> Result<ConstValueId, ConstantFoldError> {
        let view = self.interpreter.builder.view(expression)?;
        let Some(facts) = view.occurrence_facts() else {
            return Ok(value);
        };
        if matches!(view.operation(), ExpressionOperationView::Cast { .. }) {
            // The shared cast fold carries only its evaluated source's dependencies.
            return Ok(value);
        }
        self.interpreter.budget.span = view.span();
        attach_live_provenance(
            self.interpreter.constants,
            self.interpreter.string_table,
            self.interpreter.budget,
            value,
            &facts.provenance,
        )
    }

    fn run(&mut self) -> Result<RewriteOutput, ConstantFoldError> {
        while let Some(step) = self.steps.pop() {
            if self.interpreter.state.outcome.is_some() {
                return Ok(RewriteOutput::Expression(self.root));
            }
            match step {
                RewriteStep::RequiredCallSteps(mut pending) => {
                    let next = pending.pop().ok_or_else(live_operand_mismatch)?;
                    if pending.is_empty() {
                        let bytes = pending.capacity() * size_of::<RewriteStep>();
                        drop(pending);
                        self.scratch_bytes -= bytes;
                        self.interpreter.budget.release_memory_bytes(bytes);
                    } else {
                        self.steps.push(RewriteStep::RequiredCallSteps(pending));
                    }
                    self.steps.push(next);
                }
                RewriteStep::Enter { expression } => self.enter(expression)?,
                RewriteStep::TemplateOperand {
                    expression,
                    mut calls,
                } => {
                    let (original, replacement) =
                        self.results.pop().ok_or_else(live_operand_mismatch)?;
                    calls.complete_operand(original, replacement);
                    self.advance_template(expression, calls)?;
                }
                RewriteStep::Complete { expression, base } => {
                    if self.mode.folds_auxiliary() {
                        self.complete_live(expression, base)?;
                    } else {
                        self.complete(expression, base)?;
                    }
                }
                RewriteStep::CompleteCall {
                    expression,
                    base,
                    argument_base,
                    call,
                } => {
                    self.argument_depth -= 1;
                    if let Some(slots) =
                        self.complete_call(expression, base, argument_base, &call)?
                    {
                        return Ok(RewriteOutput::CallResults(slots));
                    }
                }
                RewriteStep::HoldOperand { expression, access } => {
                    self.hold_operand(expression, access)?
                }
                RewriteStep::CompleteLogical {
                    expression,
                    base,
                    right,
                    operation,
                } => self.complete_logical(expression, base, right, operation)?,
                RewriteStep::DecExponent(enter) => {
                    if enter {
                        self.dec_depth += 1;
                    } else {
                        self.dec_depth -= 1;
                    }
                }
                RewriteStep::RestoreSlots { base, mut slots } => {
                    for source in 0..slots.len() {
                        while slots[source] != source {
                            let destination = slots[source];
                            match base {
                                OperandBase::Live(start) => {
                                    self.live_results.swap(start + source, start + destination)
                                }
                                OperandBase::Replacements(start) => {
                                    self.results.swap(start + source, start + destination)
                                }
                            }
                            slots.swap(source, destination);
                        }
                    }
                    let bytes = slots.len() * std::mem::size_of::<usize>();
                    drop(slots);
                    self.scratch_bytes -= bytes;
                    self.interpreter.budget.release_memory_bytes(bytes);
                }
            }
        }
        if let Some(value) = self.live_results.pop() {
            return Ok(RewriteOutput::Value(value));
        }
        Ok(RewriteOutput::Expression(
            self.results
                .pop()
                .map(|(_, result)| result)
                .unwrap_or(self.root),
        ))
    }

    /// Resolve a pending field at its application site. The declaration has already
    /// evaluated the whole prototype, so one graph copy preserves all internal sharing.
    fn omitted_field(
        &mut self,
        path: PathId,
        expression: ExprId,
    ) -> Result<ProjectedConstant, ConstantFoldError> {
        let Some(root) = self
            .interpreter
            .scope
            .published_field_default(path, self.interpreter.path_fork)
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "pending field default has no published value at rewrite time",
            )
            .into());
        };
        let view = self.interpreter.builder.view(expression)?;
        let type_id = view
            .success_shape()
            .single()
            .ok_or_else(live_operand_mismatch)?;
        let span = view.span();
        let value = instantiate_default_in_attempt(
            self.interpreter.constants,
            self.interpreter.string_table,
            self.interpreter.budget,
            root,
            Some((type_id, self.interpreter.types)),
            span,
        )?;
        Ok(ProjectedConstant {
            value,
            type_id,
            span,
            value_mode: view.value_mode(),
        })
    }

    /// Resolve a root that already names one constant value.
    ///
    /// WHAT: a bare reference to an explicit `#` constant, or a `copy` whose root is a frame
    ///       binding or an explicit constant, projected through constant field/index steps.
    /// WHY: expression construction rewrites explicit-constant operands, but a bare return value is
    ///      never an operand. One substitution here covers bare references, `copy` forms and
    ///      module-constant projections before the generic folder sees a non-constant reference.
    fn root_substitution(
        &mut self,
        expression: ExprId,
    ) -> Result<Option<ProjectedConstant>, ConstantFoldError> {
        let view = self.interpreter.builder.view(expression)?;
        let explicit_constant = |path: &PathId| {
            if self.mode.folds_auxiliary()
                && let Some(value) = self
                    .interpreter
                    .scope
                    .prepared_module_constant_value(path, self.interpreter.constants)
            {
                return Some(value);
            }
            self.interpreter.scope.explicit_constant_value(
                path,
                self.interpreter.path_fork,
                self.interpreter.constants,
            )
        };
        let (root_value, projections) = match view.operation() {
            ExpressionOperationView::PendingDefault(path) => {
                return self.omitted_field(path, expression).map(Some);
            }
            ExpressionOperationView::Reference(path) => {
                let Some(value) = explicit_constant(&path) else {
                    return Ok(None);
                };
                (value, Vec::new())
            }
            ExpressionOperationView::Copy(place_view) => {
                let root_value = explicit_constant(&place_view.metadata().root);
                let Some(root_value) = root_value else {
                    return Ok(None);
                };
                let mut projections = Vec::new();
                for projection in place_view.projections() {
                    match projection {
                        PlaceProjectionView::Field { field, .. } => {
                            projections.push(ResolvedPlaceProjection::Field(field));
                        }
                        PlaceProjectionView::Index { index, .. } => {
                            if let ExpressionOperationView::Constant(value) = index.operation()
                                && let Some(index) =
                                    constant_index(self.interpreter.constants, value)
                            {
                                projections.push(ResolvedPlaceProjection::Index(index));
                            } else {
                                return Ok(None);
                            }
                        }
                    }
                }
                (root_value, projections)
            }
            _ => return Ok(None),
        };
        let value = if projections.is_empty() {
            Some(root_value)
        } else {
            project_constant_value(
                self.interpreter.constants,
                root_value,
                &projections,
                self.interpreter.path_fork,
            )
        };
        let Some(value) = value else {
            return Ok(None);
        };
        let type_id = view.success_shape().single().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "constant reference used before its single success slot was available",
            )
        })?;
        // Forward references were validated before selection. Materialise the
        // receiving optional conversion only if this operand is actually evaluated.
        let mut value = value;
        if matches!(view.operation(), ExpressionOperationView::Reference(_)) {
            let metadata = self
                .interpreter
                .constants
                .metadata(value)
                .ok_or_else(live_operand_mismatch)?;
            let actual = metadata.type_id;
            let types = self.interpreter.types;
            if types.option_inner_type(type_id) == Some(actual) {
                let mut promoted = metadata.clone();
                promoted.type_id = type_id;
                promoted.span = view.span();
                promoted.value_kind = crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind::Composite;
                value = self
                    .interpreter
                    .constants
                    .insert_value(promoted, ConstValuePayload::OptionSome(value))?;
            }
        }
        Ok(Some(ProjectedConstant {
            value,
            type_id,
            span: view.span(),
            value_mode: view.value_mode(),
        }))
    }

    fn enter_live(&mut self, expression: ExprId) -> Result<bool, ConstantFoldError> {
        let view = self.interpreter.builder.view(expression)?;
        let span = view.span();
        let value = match view.operation() {
            ExpressionOperationView::PendingDefault(path) => {
                let default = self.omitted_field(path, expression)?;
                Some(
                    self.interpreter
                        .materialize_value(default.value, Permission::Writable)?,
                )
            }
            ExpressionOperationView::Reference(path) => {
                if let Some(binding) = self.bindings.get(&path).copied() {
                    Some(self.interpreter.read_place(binding.place(), span)?)
                } else if let Some(projected) = self.root_substitution(expression)? {
                    Some(
                        self.interpreter
                            .materialize_value(projected.value, Permission::ReadOnly)?,
                    )
                } else {
                    return Ok(false);
                }
            }
            ExpressionOperationView::Copy(place) => {
                let place_id = place.id();
                if let Some((root, projections)) = self
                    .interpreter
                    .evaluate_place_projections(place_id, self.bindings)?
                {
                    if let Some(binding) = self.bindings.get(&root).copied() {
                        let target = self
                            .interpreter
                            .project_live_place(binding.place(), &projections, span)?
                            .ok_or_else(|| {
                                unsupported_error(
                                    super::labels::PROJECTED_READ,
                                    span,
                                    self.interpreter.string_table,
                                )
                            })?;
                        let value = self.interpreter.read_place(target, span)?;
                        Some(self.interpreter.copy_live_value(value)?)
                    } else {
                        let Some(projected) = self.root_substitution(expression)? else {
                            return Ok(false);
                        };
                        let value = self
                            .interpreter
                            .materialize_value(projected.value, Permission::ReadOnly)?;
                        Some(self.interpreter.copy_live_value(value)?)
                    }
                } else {
                    None
                }
            }
            ExpressionOperationView::CollectionBuiltin { .. } => self
                .interpreter
                .evaluate_collection_read(expression, self.bindings)?,
            ExpressionOperationView::Template(_) => self
                .interpreter
                .fold_template_with_bindings(expression, self.bindings)?,
            ExpressionOperationView::ValueBlock(ValueBlock::Catch(_))
                if expression != self.root
                    && self
                        .interpreter
                        .fallible_handler_instructions(expression)?
                        .is_some() =>
            {
                self.interpreter
                    .evaluate_expression(expression, self.bindings)?
            }
            _ => return Ok(false),
        };
        if let Some(mut value) = value {
            value.shape = self.annotate_live_value(expression, value.shape)?;
            self.push_live_result(value)?;
        } else if self.interpreter.state.outcome.is_none() {
            return Err(unsupported_error(
                super::labels::VALUE_EXPRESSION,
                span,
                self.interpreter.string_table,
            ));
        }
        Ok(true)
    }

    fn complete_live(&mut self, expression: ExprId, base: usize) -> Result<(), ConstantFoldError> {
        let view = self.interpreter.builder.view(expression)?;
        let span = view.span();
        self.interpreter.budget.span = span;
        let children = &self.live_results[base..];
        let value = match view.operation() {
            ExpressionOperationView::FieldAccess { field, .. } => {
                let [base] = children else {
                    return Err(live_operand_mismatch());
                };
                let place = self
                    .interpreter
                    .project_live_value(*base, ResolvedPlaceProjection::Field(field), span)?
                    .ok_or_else(|| {
                        unsupported_error(
                            super::labels::PROJECTED_READ,
                            span,
                            self.interpreter.string_table,
                        )
                    })?;
                let mut value = self.interpreter.read_place(place, span)?;
                if let Some(metadata) = self.interpreter.constants.metadata(base.shape)
                    && !metadata.synthetic_interface_provenance.is_empty()
                {
                    let provenance = metadata.synthetic_interface_provenance.clone();
                    value.shape = attach_live_provenance(
                        self.interpreter.constants,
                        self.interpreter.string_table,
                        self.interpreter.budget,
                        value.shape,
                        &provenance,
                    )?;
                }
                Some(value)
            }
            ExpressionOperationView::HandleFallible { .. }
            | ExpressionOperationView::ValueBlock(ValueBlock::Catch(_)) => {
                let [value] = children else {
                    return Err(live_operand_mismatch());
                };
                Some(*value)
            }
            _ => self.interpreter.fold_live_expression(
                expression,
                children,
                self.dec_depth,
                self.bindings,
            )?,
        };
        self.live_results.truncate(base);
        if let Some(mut value) = value {
            value.shape = self.annotate_live_value(expression, value.shape)?;
            self.push_live_result(value)?;
        } else if self.interpreter.state.outcome.is_none() {
            return Err(unsupported_error(
                super::labels::VALUE_EXPRESSION,
                span,
                self.interpreter.string_table,
            ));
        }
        Ok(())
    }

    /// TIR retains typed source sites while the enclosing ordinary expression
    /// is parsed. Resume one selected operand at a time on this same heap stack.
    fn advance_template(
        &mut self,
        expression: ExprId,
        mut calls: Box<OrdinaryTemplateCalls>,
    ) -> Result<(), ConstantFoldError> {
        let services = &mut self.interpreter;
        let store = &services.scope.template_ir_store;
        if let Some(operand) = calls.next_operand(
            &store.borrow(),
            services.builder,
            services.constants,
            services.string_table,
        )? {
            self.steps
                .push(RewriteStep::TemplateOperand { expression, calls });
            self.steps.push(RewriteStep::Enter {
                expression: operand,
            });
            return Ok(());
        }
        self.finish_ordinary_template(expression, Some(*calls))
    }

    fn finish_ordinary_template(
        &mut self,
        expression: ExprId,
        calls: Option<OrdinaryTemplateCalls>,
    ) -> Result<(), ConstantFoldError> {
        let services = &mut self.interpreter;
        let original = services.builder.view(expression)?;
        let ExpressionOperationView::Template(template) = original.operation() else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "ordinary site completion lost its template"
            )
        };
        let intake = template.tir_reference;
        let mut template = template.clone();
        if let Some(calls) = calls {
            let store = &services.scope.template_ir_store;
            let reference = &mut template.tir_reference;
            reference.context = calls.install(&mut store.borrow_mut(), intake.context)?;
            let bound = {
                let store = store.borrow();
                let view =
                    TirView::new(&store, reference.root, reference.phase, reference.context)?;
                prove_fixed_template_capacity(
                    &view,
                    services.types,
                    services.builder,
                    services.constants,
                    services.string_table,
                    CapacityProofMode::Complete,
                )?
                .root_bound
            };
            if let Some(bound) = bound {
                store
                    .borrow_mut()
                    .set_capacity_bound(reference.root, bound)?;
            }
            // A growable root also discharges its original proof obligation.
            services
                .scope
                .numeric_state_mut()
                .retire_capacity_proof(intake);
        }
        let mode = original.value_mode();
        let span = original.span();
        if self.argument_depth == 0
            && let Some(value) = try_fold_template_expression(
                &template,
                span,
                mode,
                services.scope,
                None,
                false,
                services.builder,
                services.constants,
                services.string_table,
                services.types,
            )?
        {
            self.results.push((expression, value.id()));
            return Ok(());
        }
        let replacement = if template.tir_reference.context == intake.context {
            expression
        } else {
            let original = services.builder.view(expression)?;
            let input = replacement_input(original, CompletedOperation::Template(template));
            promote_replacement(services.builder, input)?.id()
        };
        if self.argument_depth != 0 {
            return self.publish_required_template(expression, replacement);
        }
        self.results.push((expression, replacement));
        Ok(())
    }

    fn publish_required_template(
        &mut self,
        expression: ExprId,
        source: ExprId,
    ) -> Result<(), ConstantFoldError> {
        let services = &mut self.interpreter;
        let RewriteMode::RequiredExpression(captures) = self.mode else {
            unreachable!("interpreted templates use live frame bindings");
        };
        let (replacement, skipped) = complete_initializer_template(
            source,
            captures,
            services.builder,
            services.constants,
            services.scope,
            services.string_table,
            services.types,
            services.path_fork,
        )?;
        // Only a direct interpolation consumes a skipped occurrence. A
        // binding or call gets an ordinary empty value, including when the
        // call executes underneath an immutable declaration fold.
        if skipped && matches!(self.steps.last(), Some(RewriteStep::TemplateOperand { .. })) {
            services
                .scope
                .template_ir_store
                .borrow_mut()
                .record_skipped_inline_fold(replacement);
        }
        self.results.push((expression, replacement));
        Ok(())
    }

    fn enter(&mut self, expression: ExprId) -> Result<(), ConstantFoldError> {
        self.interpreter.budget.span = self.interpreter.builder.view(expression)?.span();
        if !self.mode.folds_auxiliary()
            && self.interpreter.scope.completes_calls_eagerly()
            && let ExpressionOperationView::Template(template) =
                self.interpreter.builder.view(expression)?.operation()
        {
            let reference = template.tir_reference;
            let store = self.interpreter.scope.template_ir_store.borrow();
            if has_required_call(reference, self.interpreter.builder, &store)? {
                let view =
                    TirView::new(&store, reference.root, reference.phase, reference.context)?;
                let calls = OrdinaryTemplateCalls::collect(&view, self.interpreter.builder)?;
                drop(store);
                return self.advance_template(expression, Box::new(calls));
            }
            // An unused insert may be the only retained argument evidence.
            // It has no selected call, but its ordered result still belongs
            // to ordinary publication, not the text-only finalizer.
            if self.argument_depth == 0
                && store
                    .get_template(reference.root)
                    .is_some_and(|root| matches!(root.kind, TemplateType::String))
            {
                drop(store);
                return self.finish_ordinary_template(expression, None);
            }
        }
        // A header or required argument must select its own TIR sites before
        // a scalar or composite consumer tries to read the folded value.
        if !self.mode.folds_auxiliary()
            && let ExpressionOperationView::Template(template) =
                self.interpreter.builder.view(expression)?.operation()
            && (self.argument_depth != 0
                || has_deferred_required_call(
                    template.tir_reference,
                    self.interpreter.builder,
                    self.interpreter.scope,
                )?)
        {
            return self.publish_required_template(expression, expression);
        }
        if self.mode.folds_auxiliary() && self.enter_live(expression)? {
            return Ok(());
        }
        // A selected template site may use an enclosing iteration's value.
        // Substitute only when this operand is visited, just like a module constant.
        if let RewriteMode::RequiredExpression(captures) = self.mode
            && !captures.is_empty()
            && let ExpressionOperationView::Reference(path) =
                self.interpreter.builder.view(expression)?.operation()
            && let Some(value) = captures
                .iter()
                .rev()
                .find(|binding| binding.path == path)
                .and_then(|binding| binding.value.folded())
        {
            self.results.push((expression, value));
            return Ok(());
        }
        if !self.mode.folds_auxiliary()
            && let Some(projected) = self.root_substitution(expression)?
        {
            let view = self.interpreter.builder.view(expression)?;
            let metadata = self
                .interpreter
                .constants
                .metadata(projected.value)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "Explicit constant substitution refers to missing value metadata",
                    )
                })?;
            // This path bypasses child completion. Preserve dependencies on the replacement
            // occurrence before a consumer such as TIR treats bare constant text as a literal.
            let stored = &metadata.synthetic_interface_provenance;
            let authored = view.occurrence_facts();
            let mut input = self.interpreter.builder.completed_input(
                ExpressionOp::Constant(projected.value),
                SuccessShape::One(projected.type_id),
                projected.span,
                projected.value_mode,
            )?;
            input.occurrence = if stored.is_empty() {
                authored.cloned()
            } else {
                Some(OccurrenceFacts {
                    provenance: authored
                        .filter(|facts| !facts.provenance.is_empty())
                        .map_or_else(|| stored.clone(), |facts| stored.union(&facts.provenance)),
                    diagnostic_spelling: authored.and_then(|facts| facts.diagnostic_spelling),
                })
            };
            let replacement = self.interpreter.builder.append_completed(input)?.id();
            self.results.push((expression, replacement));
            return Ok(());
        }
        let view = self.interpreter.builder.view(expression)?;
        let base = if self.mode.folds_auxiliary() {
            self.live_results.len()
        } else {
            self.results.len()
        };
        if self.mode.folds_auxiliary() {
            self.interpreter
                .budget
                .reserve_scratch(&mut self.steps, 2, &mut self.scratch_bytes)?;
        }
        // The right operand of a logical operator must not be rewritten until the left operand
        // has failed to short-circuit, so a required call on the inactive side never executes.
        if let ExpressionOperationView::LogicalBinary {
            left,
            right,
            operation,
        } = view.operation()
        {
            self.steps.push(RewriteStep::CompleteLogical {
                expression,
                base,
                right: right.id(),
                operation,
            });
            self.steps.push(RewriteStep::Enter {
                expression: left.id(),
            });
            return Ok(());
        }
        if let Some(call) = view.operation().source_const_call() {
            self.argument_depth += 1;
            let argument_base = self.live_results.len();
            // Only a required call pays for its scheduling in an ordinary expression. Mixing
            // its metered allocations into the outer AST traversal would release uncharged
            // backing when that shared vector grows.
            let mut required_steps = Vec::new();
            let steps = if self.mode.folds_auxiliary() {
                &mut self.steps
            } else {
                &mut required_steps
            };
            let receiver = call.receiver.map(|receiver| receiver.id());
            self.interpreter
                .budget
                .reserve_scratch(steps, 1, &mut self.scratch_bytes)?;
            steps.push(RewriteStep::CompleteCall {
                expression,
                base,
                argument_base,
                call: ConstCallSite {
                    path: call.path,
                    span: view.span(),
                },
            });
            schedule_authored_operands(
                steps,
                self.interpreter.budget,
                &mut self.scratch_bytes,
                OperandBase::Live(argument_base + usize::from(receiver.is_some())),
                Some(OperandAccess::SharedArgument),
                || {
                    call.arguments.iter().map(|argument| {
                        (argument.value().id(), argument.metadata().authored_ordinal)
                    })
                },
            )?;
            if let Some(expression) = receiver {
                // LIFO: acquire the receiver before any explicit argument. The parameter bind
                // revalidates the held value after every later argument has finished.
                self.interpreter
                    .budget
                    .reserve_scratch(steps, 2, &mut self.scratch_bytes)?;
                steps.push(RewriteStep::HoldOperand {
                    expression,
                    access: OperandAccess::SharedArgument,
                });
                steps.push(RewriteStep::Enter { expression });
            }
            if !self.mode.folds_auxiliary() {
                self.steps
                    .push(RewriteStep::RequiredCallSteps(required_steps));
            }
            return Ok(());
        }
        self.steps.push(RewriteStep::Complete { expression, base });
        if !self.mode.folds_auxiliary()
            && let ExpressionOperationView::Call(call)
            | ExpressionOperationView::MethodCall { call, .. } = view.operation()
        {
            let receiver = match view.operation() {
                ExpressionOperationView::MethodCall { receiver, .. } => Some(receiver.id()),
                _ => None,
            };
            let mut steps = Vec::new();
            schedule_authored_operands(
                &mut steps,
                self.interpreter.budget,
                &mut self.scratch_bytes,
                OperandBase::Replacements(base + usize::from(receiver.is_some())),
                None,
                || {
                    call.arguments()
                        .iter()
                        .map(|arg| (arg.value().id(), arg.metadata().authored_ordinal))
                },
            )?;
            if !steps.is_empty() {
                self.steps.push(RewriteStep::RequiredCallSteps(steps));
                if let Some(expression) = receiver {
                    self.steps.push(RewriteStep::Enter { expression });
                }
                return Ok(());
            }
        }
        if let ExpressionOperationView::Struct { fields }
        | ExpressionOperationView::Choice { fields, .. } = view.operation()
        {
            let operands = || {
                fields
                    .iter()
                    .map(|field| (field.value().id(), field.authored_ordinal()))
            };
            if self.mode.folds_auxiliary() {
                return schedule_authored_operands(
                    &mut self.steps,
                    self.interpreter.budget,
                    &mut self.scratch_bytes,
                    OperandBase::Live(base),
                    Some(OperandAccess::StoredValue),
                    operands,
                );
            }
            let mut steps = Vec::new();
            schedule_authored_operands(
                &mut steps,
                self.interpreter.budget,
                &mut self.scratch_bytes,
                OperandBase::Replacements(base),
                None,
                operands,
            )?;
            if !steps.is_empty() {
                self.steps.push(RewriteStep::RequiredCallSteps(steps));
                return Ok(());
            }
        }
        if self.mode.folds_auxiliary() {
            let operands = match view.operation() {
                ExpressionOperationView::Call(call) => {
                    schedule_authored_operands(
                        &mut self.steps,
                        self.interpreter.budget,
                        &mut self.scratch_bytes,
                        OperandBase::Live(base),
                        None,
                        || {
                            call.arguments().iter().map(|argument| {
                                (argument.value().id(), argument.metadata().authored_ordinal)
                            })
                        },
                    )?;
                    true
                }
                ExpressionOperationView::Collection(items) => {
                    schedule_authored_operands(
                        &mut self.steps,
                        self.interpreter.budget,
                        &mut self.scratch_bytes,
                        OperandBase::Live(base),
                        Some(OperandAccess::StoredValue),
                        || items.iter().map(|item| (item.id(), None)),
                    )?;
                    true
                }
                _ => false,
            };
            if operands {
                return Ok(());
            }
        }
        // Children complete from the LIFO stack, so push them in reverse source order to
        // keep the collected replacement rows aligned with the parent's child order.
        if let ExpressionOperationView::NumericBinary { left, right, facts } = view.operation()
            && facts.is_dec_power()
        {
            if self.mode.folds_auxiliary() {
                self.interpreter.budget.reserve_scratch(
                    &mut self.steps,
                    4,
                    &mut self.scratch_bytes,
                )?;
            }
            self.steps.push(RewriteStep::DecExponent(false));
            self.steps.push(RewriteStep::Enter {
                expression: right.id(),
            });
            self.steps.push(RewriteStep::DecExponent(true));
            self.steps.push(RewriteStep::Enter {
                expression: left.id(),
            });
            return Ok(());
        }
        let child_start = self.steps.len();
        if self.mode.folds_auxiliary()
            && let ExpressionOperationView::ValueBlock(ValueBlock::Catch(block)) = view.operation()
        {
            // The selected handler's prepared instructions own its body. Rewriting it on the
            // success path would execute required calls in an inactive handler.
            self.steps.push(RewriteStep::Enter {
                expression: block.handled_value,
            });
        } else {
            let mut reservation = Ok(());
            let budget = &mut *self.interpreter.budget;
            let bounded = self.mode.folds_auxiliary();
            view.visit_children(|child| {
                if bounded && reservation.is_ok() {
                    reservation =
                        budget.reserve_scratch(&mut self.steps, 1, &mut self.scratch_bytes);
                }
                if reservation.is_err() {
                    return;
                }
                self.steps.push(RewriteStep::Enter {
                    expression: child.id(),
                });
            });
            reservation?;
        }
        self.steps[child_start..].reverse();
        Ok(())
    }

    fn complete(&mut self, expression: ExprId, base: usize) -> Result<(), ConstantFoldError> {
        // The stack does not mutate `results` below until it truncates to `base`, so the
        // parent completion can borrow its direct child pairs instead of copying them.
        let replacements = &self.results[base..];
        let rewritten = if replacements
            .iter()
            .all(|(original, result)| original == result)
        {
            expression
        } else {
            let replacement = self.interpreter.builder.own_slice(replacements);
            rewrite_expression_children(
                self.interpreter.builder,
                self.interpreter.builder.own(expression),
                replacement,
            )?
            .id()
        };
        if expression != rewritten
            && let ExpressionOperationView::Map(authored) =
                self.interpreter.builder.view(expression)?.operation()
            && let ExpressionOperationView::Map(entries) =
                self.interpreter.builder.view(rewritten)?.operation()
        {
            // Only a staged key moves the literal's duplicate check. Rewriting
            // an unrelated value or substituting a named reference is not a
            // second key-materialisation boundary.
            for (original, completed) in authored.iter().zip(entries.iter()) {
                if original.key().id() != completed.key().id()
                    && has_required_call(
                        original.key().id(),
                        self.interpreter.builder,
                        &self.interpreter.scope.template_ir_store.borrow(),
                    )?
                {
                    check_completed_map_keys(
                        entries.iter().map(|entry| entry.key()),
                        self.interpreter.constants,
                        self.interpreter.string_table,
                    )?;
                    break;
                }
            }
        }
        // Finish a newly constant operand at its authored position, before
        // visiting a later field or projecting its parent. Runtime expressions
        // stay in the AST and Dec exponents fold with their enclosing power.
        let rewritten = if let Some(projected) =
            self.interpreter.constant_field_projection(rewritten)?
        {
            expression_with_value(
                self.interpreter.builder,
                projected.value,
                projected.type_id,
                projected.span,
                projected.value_mode,
            )?
        } else if expression != rewritten && self.dec_depth == 0 {
            let scope = self.interpreter.scope;
            let work = self
                .interpreter
                .budget
                .template_work(self.interpreter.budget.span);
            let services = FoldServices::new(
                self.interpreter.string_table,
                Some(scope),
                Some(scope.external_package_registry.as_ref()),
            )
            .comparison_work(&work);
            let required = scope.retains_required_calls() || self.argument_depth != 0;
            let outcome = if required {
                fold_constant_content(
                    rewritten,
                    self.interpreter.builder,
                    self.interpreter.constants,
                    services,
                    self.interpreter.types,
                )?
            } else if expression == self.root
                || has_rewritten_runtime_operand(
                    self.interpreter.builder.view(rewritten)?.operation(),
                    replacements,
                )
            {
                // The evaluator owns the root fold after attaching provenance.
                ConstantFoldOutcome::NotConstant(rewritten)
            } else {
                constant_fold(
                    rewritten,
                    self.interpreter.builder,
                    self.interpreter.constants,
                    services,
                    FoldRequirement::Opportunistic,
                )?
            };
            match outcome {
                ConstantFoldOutcome::Folded(root) | ConstantFoldOutcome::NotConstant(root) => root,
                ConstantFoldOutcome::Refused { root, .. } if !required => root,
                ConstantFoldOutcome::Refused { reason, .. } => {
                    return Err(reason.into_draft().into());
                }
            }
        } else {
            rewritten
        };
        let rewritten = inherit_replaced_provenance(
            self.interpreter.builder,
            expression,
            rewritten,
            replacements,
        )?;
        self.results.truncate(base);
        self.results.push((expression, rewritten));
        Ok(())
    }

    fn complete_call(
        &mut self,
        expression: ExprId,
        base: usize,
        argument_base: usize,
        call: &ConstCallSite,
    ) -> Result<Option<ScratchVec<LiveValue>>, ConstantFoldError> {
        self.interpreter.budget.span = call.span;
        let Some(executable) = self.interpreter.executables.get(&call.path) else {
            return Err(required_call_error(call, self.interpreter.string_table));
        };
        let (parameter_values, provenance) =
            self.bind_call_operands(expression, base, argument_base, call, executable)?;
        self.interpreter.enter_call(call.path, call.span)?;
        let returns = self
            .interpreter
            .execute_body(Some(call.path), executable, parameter_values)
            .map_err(|error| self.interpreter.attach_call_chain(error));
        self.interpreter.budget.leave_call();
        self.finish_call(expression, base, executable, returns?, provenance)
    }

    /// Release argument and sparse-default scratch before descending into
    /// the callee, just as publication scratch stays in `finish_call`.
    fn bind_call_operands(
        &mut self,
        expression: ExprId,
        base: usize,
        argument_base: usize,
        call: &ConstCallSite,
        executable: &ConstFunctionExecutable,
    ) -> Result<(FrameBindings, SyntheticInterfaceProvenance), ConstantFoldError> {
        let mut provenance = SyntheticInterfaceProvenance::default();
        let mut parameter_values = FrameBindings::default();
        if !self.mode.folds_auxiliary() {
            for &(original, replacement) in &self.results[base..] {
                for operand in [original, replacement] {
                    if let Some(facts) = self.interpreter.builder.view(operand)?.occurrence_facts()
                    {
                        provenance.merge(&facts.provenance);
                    }
                }
            }
        }
        let arguments = &self.live_results[argument_base..];
        let sparse = arguments.len() != executable.parameters.len();
        let mut supplied = 0;
        for (slot, &(path, default)) in executable.parameters.iter().enumerate() {
            // Early calls retain parameter-slot metadata for supplied arguments. Only inspect it
            // when declaration-time defaults had to wait for another const executable.
            let next_slot = if sparse && supplied < arguments.len() {
                let node = self.interpreter.builder.view(expression)?;
                let site = node
                    .operation()
                    .source_const_call()
                    .ok_or_else(live_operand_mismatch)?;
                let offset = usize::from(site.receiver.is_some());
                if supplied < offset {
                    Some(0)
                } else {
                    site.arguments
                        .iter()
                        .nth(supplied - offset)
                        .and_then(|arg| arg.metadata().parameter_slot)
                        .map(|index| index as usize + offset)
                }
            } else {
                (!sparse).then_some(slot)
            };
            let value = if next_slot == Some(slot) {
                let value = arguments[supplied];
                supplied += 1;
                value
            } else {
                let default = default
                    .ok_or_else(|| required_call_error(call, self.interpreter.string_table))?;
                self.interpreter
                    .materialize_value(default, Permission::ReadOnly)?
            };
            if let Some(metadata) = self.interpreter.constants.metadata(value.shape) {
                provenance.merge(&metadata.synthetic_interface_provenance);
            }
            self.interpreter
                .bind_slot(&mut parameter_values, path, value, Permission::ReadOnly)?;
        }
        if supplied != arguments.len() {
            return Err(required_call_error(call, self.interpreter.string_table));
        }
        self.live_results.truncate(argument_base);
        Ok((parameter_values, provenance))
    }

    /// Do not keep publication scratch on the native stack across a nested call.
    fn finish_call(
        &mut self,
        expression: ExprId,
        base: usize,
        executable: &ConstFunctionExecutable,
        mut returns: ScratchVec<LiveValue>,
        mut provenance: SyntheticInterfaceProvenance,
    ) -> Result<Option<ScratchVec<LiveValue>>, ConstantFoldError> {
        let view = self.interpreter.builder.view(expression)?;
        self.interpreter.budget.span = view.span();
        validate_call_results(
            self.interpreter.constants,
            view.success_types(),
            &executable.return_slots,
            &returns,
        )?;
        if let Some(facts) = view.occurrence_facts() {
            provenance.merge(&facts.provenance);
        }
        for &slot in returns.iter() {
            if let Some(metadata) = self.interpreter.constants.metadata(slot.shape) {
                provenance.merge(&metadata.synthetic_interface_provenance);
            }
        }
        if self.direct_producer == Some(expression) {
            // The only parents bypassed here are fallible wrappers around this successful call.
            // Their handlers are inactive, but their authored occurrence facts still survive.
            let mut wrapper = self.root;
            while wrapper != expression {
                let view = self.interpreter.builder.view(wrapper)?;
                if let Some(facts) = view.occurrence_facts() {
                    provenance.merge(&facts.provenance);
                }
                wrapper = match view.operation() {
                    ExpressionOperationView::HandleFallible { value, .. } => value.id(),
                    ExpressionOperationView::ValueBlock(ValueBlock::Catch(block)) => {
                        block.handled_value
                    }
                    _ => unreachable!("direct producer must be the root or its wrapped call"),
                };
            }
        }
        if self.mode.folds_auxiliary() {
            for slot in returns.iter_mut() {
                slot.shape = attach_live_provenance(
                    self.interpreter.constants,
                    self.interpreter.string_table,
                    self.interpreter.budget,
                    slot.shape,
                    &provenance,
                )?;
            }
            if self.direct_producer == Some(expression) {
                return Ok(Some(returns));
            }
            let [value] = returns[..] else {
                return Err(live_operand_mismatch());
            };
            drop(returns);
            self.push_live_result(value)?;
            return Ok(None);
        }
        let ast_bytes = call_result_ast_bytes(view, returns.len(), &provenance);
        let frozen = self.interpreter.freeze_result_for_ast(
            &returns,
            Some(&executable.return_slots),
            ast_bytes,
            0,
        )?;
        drop(returns);
        let replacement = commit_call_result(
            self.interpreter.builder,
            expression,
            &frozen,
            self.interpreter.scope.scope,
            provenance,
        )?;
        drop(frozen);
        self.results.truncate(base);
        self.results.push((expression, replacement));
        Ok(None)
    }

    fn complete_logical(
        &mut self,
        expression: ExprId,
        base: usize,
        right: ExprId,
        operation: LogicalOperator,
    ) -> Result<(), ConstantFoldError> {
        let left_constant = if self.mode.folds_auxiliary() {
            Some(self.live_results[base].shape)
        } else {
            // Completion already folded a changed left operand under its own
            // policy. Retrying a runtime sibling as required would reject
            // runtime-only evidence, for example a user-defined cast.
            match self
                .interpreter
                .builder
                .view(self.results[base].1)?
                .operation()
            {
                ExpressionOperationView::Constant(value) => Some(value),
                _ => None,
            }
        };
        let left_bool =
            left_constant.and_then(|value| match self.interpreter.constants.payload(value) {
                Some(ConstValuePayload::Bool(value)) => Some(*value),
                _ => None,
            });
        let short_circuits = matches!(
            (operation, left_bool),
            (LogicalOperator::And, Some(false)) | (LogicalOperator::Or, Some(true))
        );
        if short_circuits {
            if self.mode.folds_auxiliary() {
                let value = self.annotate_live_value(expression, self.live_results[base].shape)?;
                self.live_results[base] = LiveValue::leaf(value, Permission::Writable);
                return Ok(());
            }
            let left = self.results[base].1;
            let view = self.interpreter.builder.view(expression)?;
            let result_type = view.success().single().ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "logical expression folded before its single success slot was available",
                )
            })?;
            let value = left_constant.ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "logical short-circuit lost its folded boolean",
                )
            })?;
            let replacement = expression_with_value(
                self.interpreter.builder,
                value,
                result_type,
                view.span(),
                view.value_mode(),
            )?;
            let replacement = inherit_replaced_provenance(
                self.interpreter.builder,
                expression,
                replacement,
                &[(left, left)],
            )?;
            self.results.truncate(base);
            self.results.push((expression, replacement));
            return Ok(());
        }
        self.push_step(RewriteStep::Complete { expression, base })?;
        self.push_step(RewriteStep::Enter { expression: right })
    }
}

/// Publish a graph in this attempt and extend its charged row range over the promotion.
pub(super) fn instantiate_default_in_attempt(
    constants: &mut ConstValueStore,
    strings: &StringTable,
    budget: &mut ExecutionBudget,
    root: ConstValueId,
    target: Option<(
        crate::compiler_frontend::datatypes::ids::TypeId,
        &crate::compiler_frontend::datatypes::environment::TypeEnvironment,
    )>,
    span: Option<SourceSpan>,
) -> Result<ConstValueId, ConstantFoldError> {
    let start = constants.value_count();
    // Settle any earlier untracked rows before publication, so a refusal cannot leave
    // a newly promoted graph outside the enclosing attempt's charged range.
    charge_new_value_text(constants, strings, start, budget)?;
    let mut publication = super::EagerOrderedPublication::within_attempt(budget, span);
    let value = constants.instantiate_default_with_budget(root, target, span, &mut publication)?;
    budget.retained_values = publication.commit();
    for index in start..constants.value_count() {
        register_precharged_value(constants, strings, index, budget)?;
    }
    Ok(value)
}

// A changed runtime operand rules out a constant result. Avoid rewalking
// that prefix. A Dec power must still check its exponent as a unit.
fn has_rewritten_runtime_operand(
    operation: ExpressionOperationView<'_>,
    replacements: &[(ExprId, ExprId)],
) -> bool {
    let (ExpressionOperationView::NumericBinary { left, right, facts }
    | ExpressionOperationView::Compare { left, right, facts }) = operation
    else {
        return false;
    };
    !facts.is_dec_power()
        && replacements
            .iter()
            .zip([left, right])
            .any(|(&(old, new), operand)| {
                old != new && !matches!(operand.operation(), ExpressionOperationView::Constant(_))
            })
}

fn authored_order(value: Option<NonZeroU32>) -> u32 {
    value.map_or(u32::MAX, NonZeroU32::get)
}

/// Evaluate named operands in authored order, then deliver them in resolved
/// slot order. The common in-order path needs no additional scratch.
fn schedule_authored_operands<I: ExactSizeIterator<Item = (ExprId, Option<NonZeroU32>)>>(
    steps: &mut Vec<RewriteStep>,
    budget: &mut ExecutionBudget,
    scratch_bytes: &mut usize,
    base: OperandBase,
    access: Option<OperandAccess>,
    operands: impl Fn() -> I,
) -> Result<(), ConstantFoldError> {
    let count = operands().len();
    let push_operand = |steps: &mut Vec<RewriteStep>, expression, position| {
        steps.push(RewriteStep::Enter { expression });
        if let Some(access) = access
            && (matches!(access, OperandAccess::SharedArgument) || position + 1 < count)
        {
            steps.push(RewriteStep::HoldOperand { expression, access });
        }
    };
    let child_steps = count
        + match access {
            Some(OperandAccess::SharedArgument) => count,
            Some(OperandAccess::StoredValue) => count.saturating_sub(1),
            None => 0,
        };
    if operands()
        .map(|(_, order)| authored_order(order))
        .is_sorted()
    {
        // In-order AST replacements need neither live storage nor a
        // permutation. Leave them to the ordinary child walk.
        if matches!(base, OperandBase::Replacements(_)) {
            return Ok(());
        }
        budget.reserve_scratch(steps, child_steps, scratch_bytes)?;
        let start = steps.len();
        for (position, (expression, _)) in operands().enumerate() {
            push_operand(steps, expression, position);
        }
        steps[start..].reverse();
        return Ok(());
    }
    budget.reserve_scratch(steps, child_steps + 1, scratch_bytes)?;
    let sort_bytes = count * std::mem::size_of::<(u32, usize, ExprId)>();
    let permutation_bytes = count * std::mem::size_of::<usize>();
    budget.charge_scratch(scratch_bytes, sort_bytes + permutation_bytes)?;
    let mut scheduled = operands()
        .enumerate()
        .map(|(slot, (expression, order))| (authored_order(order), slot, expression))
        .collect::<Vec<_>>();
    scheduled.sort_unstable_by_key(|&(order, slot, _)| (order, slot));
    let slots = scheduled.iter().map(|&(_, slot, _)| slot).collect();
    steps.push(RewriteStep::RestoreSlots { base, slots });
    let start = steps.len();
    for (position, (_, _, expression)) in scheduled.into_iter().enumerate() {
        push_operand(steps, expression, position);
    }
    steps[start..].reverse();
    *scratch_bytes -= sort_bytes;
    budget.release_memory_bytes(sort_bytes);
    Ok(())
}

fn live_operand_mismatch() -> ConstantFoldError {
    InfrastructureFailure::internal(
        CompilerStage::ConstantEvaluation,
        "prepared const expression lost its live operand slots",
    )
    .into()
}

/// Keep synthetic-interface provenance when an expression replaces its children.
///
/// WHAT: unions the original expression, its completed replacement and every rewritten child onto
///       the surviving expression.
/// WHY: folding a child into a constant removes the call or projection that originally carried the
///      dependency. Later link facts inspect the surviving expression tree, so an intermediate
///      binary, field access or fallback call must carry that provenance onward.
pub(super) fn inherit_replaced_provenance(
    builder: &mut AstExpressionBuilder,
    original: ExprId,
    rewritten: ExprId,
    replacements: &[(ExprId, ExprId)],
) -> Result<ExprId, ConstantFoldError> {
    if rewritten == original
        && replacements
            .iter()
            .all(|(previous, replacement)| previous == replacement)
    {
        return Ok(rewritten);
    }
    let mut provenance = builder
        .view(original)?
        .occurrence_facts()
        .map(|facts| facts.provenance.clone())
        .unwrap_or_default();
    if rewritten != original
        && let Some(facts) = builder.view(rewritten)?.occurrence_facts()
    {
        provenance.merge(&facts.provenance);
    }
    for (_, replacement) in replacements {
        if let Some(facts) = builder.view(*replacement)?.occurrence_facts() {
            provenance.merge(&facts.provenance);
        }
    }
    let rewritten =
        builder.with_synthetic_interface_provenance(builder.own(rewritten), provenance)?;
    Ok(rewritten.id())
}

/// A required call whose declaration body the current executor cannot represent.
fn required_call_error(call: &ConstCallSite, string_table: &mut StringTable) -> ConstantFoldError {
    unsupported_error(labels::REQUIRED_CALL, call.span, string_table)
}
