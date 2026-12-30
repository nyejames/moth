//! Const-body eligibility policy.
//!
//! WHAT: classifies typed operations the bounded executor can represent and validates every
//!       expression and catch body of a prepared declaration.
//! WHY: declaration preparation needs a source diagnostic for an unsupported body before any call
//!      runs. A declaration also checks that every root reference names a frame-local binding or
//!      an explicit constant. Every expression variant is classified against executor support.
//! MUST NOT: execute a body, charge execution work or rewrite expressions.

use super::labels;
use super::{
    ConstBodyPreparationError, ConstBodyReferenceScope, ConstBodyRejection,
    ConstFunctionExecutable,
    instructions::{ConstInstruction, ConstInstructionKind, ValueReceiver, compile_handler_body},
};
use crate::compiler_frontend::ast::ast_nodes::MultiBindTargetKind;
use crate::compiler_frontend::ast::const_eval::{
    ConstantFoldError, FoldRequirement, const_cast_policy, registered_external_const_eval_op,
};
use crate::compiler_frontend::ast::const_values::required_calls::visit_call_dependencies;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::expressions::expression_types::FallibleHandling;
use crate::compiler_frontend::ast::statements::match_patterns::MatchPattern;
use crate::compiler_frontend::ast::statements::value_production::types::ValueBlock;
use crate::compiler_frontend::ast::templates::tir::{
    TemplatePreparationMode, TemplatePreparationOutcome, TirView,
    prepare_tir_view_with_source_scope_and_bindings, walk_tir_view_expression_payloads,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, templates, types_borrows_targets,
};
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, CompilerStage, DiagnosticPlace, InvalidMutableAccessReason,
};
use crate::compiler_frontend::headers::RequiredDependency;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;

/// One operation-level answer for declaration eligibility.
///
/// WHAT: `Unsupported` names a typed expression form the bounded executor cannot evaluate in any
///       context. Root-reference validation stays separate from operation classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConstExpressionSafety {
    Supported,
    Unsupported(&'static str),
}

pub(crate) fn classify_const_expression(
    operation: ExpressionOperationView<'_>,
) -> ConstExpressionSafety {
    match operation {
        ExpressionOperationView::MethodCall { .. } if operation.source_const_call().is_none() => {
            ConstExpressionSafety::Unsupported(labels::RECEIVER_METHOD_CALL)
        }
        ExpressionOperationView::RuntimeTemplate(_) => {
            ConstExpressionSafety::Unsupported(labels::RUNTIME_TEMPLATE)
        }
        ExpressionOperationView::RuntimeSlotApplication(_) => {
            ConstExpressionSafety::Unsupported(labels::RUNTIME_TEMPLATE_SLOT)
        }
        ExpressionOperationView::Closure(_) => ConstExpressionSafety::Unsupported("closure"),
        ExpressionOperationView::Map(_) => ConstExpressionSafety::Unsupported("map construction"),
        ExpressionOperationView::MapBuiltin { .. } => {
            ConstExpressionSafety::Unsupported("map operation")
        }
        ExpressionOperationView::PropagateOption { .. } => {
            ConstExpressionSafety::Unsupported("option propagation")
        }
        ExpressionOperationView::GenericNumericLiteral => {
            ConstExpressionSafety::Unsupported("generic numeric literal")
        }
        ExpressionOperationView::Constant(_)
        | ExpressionOperationView::Reference(_)
        | ExpressionOperationView::PendingDefault(_)
        | ExpressionOperationView::Copy(_)
        | ExpressionOperationView::FieldAccess { .. }
        | ExpressionOperationView::NumericUnary { .. }
        | ExpressionOperationView::NumericBinary { .. }
        | ExpressionOperationView::LogicalNot { .. }
        | ExpressionOperationView::LogicalBinary { .. }
        | ExpressionOperationView::Compare { .. }
        | ExpressionOperationView::Range { .. }
        | ExpressionOperationView::MethodCall { .. }
        | ExpressionOperationView::Call(_)
        | ExpressionOperationView::CollectionBuiltin { .. }
        | ExpressionOperationView::Cast { .. }
        | ExpressionOperationView::HandleFallible { .. }
        | ExpressionOperationView::Coerce { .. }
        | ExpressionOperationView::Collection(_)
        | ExpressionOperationView::Struct { .. }
        | ExpressionOperationView::Choice { .. }
        | ExpressionOperationView::ValueBlock(_)
        | ExpressionOperationView::Template(_) => ConstExpressionSafety::Supported,
    }
}

/// Build the typed diagnostic for one refused declaration body.
pub(crate) fn const_body_rejection_diagnostic(
    rejection: &ConstBodyRejection,
    fallback_span: Option<SourceSpan>,
    string_table: &mut StringTable,
) -> DiagnosticDraft {
    let operation = string_table.intern(rejection.operation);
    choices_control_flow::compile_time_evaluation_error(
        CompileTimeEvaluationErrorReason::ConstFunctionExecutionUnsupported,
        Some(operation),
        rejection.span.or(fallback_span),
    )
}

fn collect_local_binding_roots(instructions: &[ConstInstruction], roots: &mut FxHashSet<PathId>) {
    for instruction in instructions {
        match &instruction.kind {
            ConstInstructionKind::Bind { path, .. }
            | ConstInstructionKind::BindValue { path, .. } => {
                roots.insert(*path);
            }
            ConstInstructionKind::If {
                then_body,
                else_body,
                ..
            } => {
                collect_local_binding_roots(then_body, roots);
                collect_local_binding_roots(else_body, roots);
            }
            ConstInstructionKind::Match { arms, default, .. } => {
                for arm in arms.iter() {
                    match &arm.pattern {
                        MatchPattern::Custom { captures, .. } => {
                            roots.extend(captures.iter().map(|capture| capture.binding_path));
                        }
                        MatchPattern::OptionPresentCapture { binding_path, .. } => {
                            roots.insert(*binding_path);
                        }
                        MatchPattern::Literal(_)
                        | MatchPattern::OptionNone { .. }
                        | MatchPattern::OptionValue { .. }
                        | MatchPattern::Relational { .. } => {}
                    }
                    collect_local_binding_roots(&arm.body, roots);
                }
                if let Some(default) = default {
                    collect_local_binding_roots(default, roots);
                }
            }
            ConstInstructionKind::While { body, .. } => {
                collect_local_binding_roots(body, roots);
            }
            ConstInstructionKind::Range { bindings, body, .. }
            | ConstInstructionKind::Collection { bindings, body, .. } => {
                if let Some(item) = &bindings.item {
                    roots.insert(item.id);
                }
                if let Some(index) = &bindings.index {
                    roots.insert(index.id);
                }
                collect_local_binding_roots(body, roots);
            }
            ConstInstructionKind::ValueBlock { body, receiver } => {
                collect_receiver_roots(receiver, roots);
                collect_local_binding_roots(body, roots);
            }
            ConstInstructionKind::MultiBind { receiver, .. } => {
                collect_receiver_roots(receiver, roots);
            }
            ConstInstructionKind::Assign { .. }
            | ConstInstructionKind::Eval(_)
            | ConstInstructionKind::Return(_)
            | ConstInstructionKind::Recover(_)
            | ConstInstructionKind::Then(_)
            | ConstInstructionKind::Break
            | ConstInstructionKind::Continue
            | ConstInstructionKind::Assert { .. } => {}
        }
    }
}

fn collect_receiver_roots(receiver: &ValueReceiver, roots: &mut FxHashSet<PathId>) {
    match receiver {
        ValueReceiver::Declaration { path, .. } => {
            roots.insert(*path);
        }
        ValueReceiver::MultiBind(targets) => roots.extend(
            targets
                .iter()
                .filter(|target| matches!(target.kind, MultiBindTargetKind::Declaration))
                .map(|target| target.id),
        ),
        ValueReceiver::Assignment(_) | ValueReceiver::Return => {}
    }
}

/// A declaration may construct folded map data without granting map operations to const bodies.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ConstBodyKind {
    Function,
    Initializer,
}

/// Validate every typed expression in a const body and every expression-owned catch handler.
///
/// WHAT: checks typed operations and body-local references, including effective TIR sites.
///       TIR owns its loop and capture bindings, so its references stay under TIR preparation.
/// WHY: expression handlers are prepared here, then executed only when their operation fails.
///      Declaration preparation must still prove the whole authored body is representable, or an
///      uncalled const function can carry unsupported statements that only fail after a call.
pub(super) fn validate_const_body_expressions(
    executable: &mut ConstFunctionExecutable,
    expressions: &AstExpressionBuilder,
    references: ConstBodyReferenceScope<'_>,
    kind: ConstBodyKind,
) -> Result<(), ConstBodyPreparationError> {
    let mut local_roots: FxHashSet<PathId> = executable
        .parameters
        .iter()
        .map(|(path, _)| *path)
        .collect();
    collect_local_binding_roots(&executable.instructions, &mut local_roots);
    let mut handler_bodies = FxHashMap::default();
    let mut roots = Vec::new();
    collect_instruction_expression_roots(&executable.instructions, expressions, &mut |id| {
        roots.push((id, false))
    })?;
    roots.reverse();
    let mut visited = FxHashSet::default();
    let mut seen_callees = FxHashSet::default();
    let mut seen_dependencies = FxHashSet::default();
    let scheduling = references.scope.has_active_declaration_schedule();
    let mut initializer_bound_paths = Vec::new();
    while let Some((root, in_tir)) = roots.pop() {
        let children = roots.len();
        if !visited.insert((root, in_tir)) {
            continue;
        }
        let view = expressions.view(root).map_err(|error| {
            ConstBodyPreparationError::Infrastructure(Box::new(
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    format!(
                        "const body eligibility could not read a completed expression: {error:?}"
                    ),
                )
                .into(),
            ))
        })?;
        if let ConstExpressionSafety::Unsupported(operation) =
            classify_const_expression(view.operation())
            && !(kind == ConstBodyKind::Initializer
                && matches!(view.operation(), ExpressionOperationView::Map(_)))
        {
            return Err(ConstBodyPreparationError::Unsupported(ConstBodyRejection {
                operation,
                span: view.span(),
            }));
        }
        if kind == ConstBodyKind::Initializer
            && let ExpressionOperationView::CollectionBuiltin { facts, .. } = view.operation()
            && facts.operation.is_byte_encoding()
        {
            return Err(ConstBodyPreparationError::Unsupported(ConstBodyRejection {
                operation: facts.operation.source_name(),
                span: view.span(),
            }));
        }
        if let Some(call) = view.operation().source_const_call() {
            // The provider closure keeps distinct callable identities. The temporary
            // scheduler edges also include each actually omitted parameter.
            if kind != ConstBodyKind::Initializer && seen_callees.insert(call.path) {
                executable.callees.push(call.path);
            }
            if scheduling {
                let _ =
                    visit_call_dependencies(call, view.span(), Some(references.scope), |edge| {
                        if seen_dependencies.insert(edge.path) {
                            executable.pending_dependencies.push(edge);
                        }
                        std::ops::ControlFlow::Continue(())
                    });
            }
        } else if matches!(view.operation(), ExpressionOperationView::Call(_))
            && registered_external_const_eval_op(
                view,
                Some(references.scope.external_package_registry.as_ref()),
            )
            .is_none()
        {
            return Err(ConstBodyPreparationError::Unsupported(ConstBodyRejection {
                operation: "runtime call",
                span: view.span(),
            }));
        }
        let referenced_path = match view.operation() {
            ExpressionOperationView::PendingDefault(path) => Some(path),
            ExpressionOperationView::Reference(path) => Some(path),
            ExpressionOperationView::Copy(place) => Some(place.metadata().root),
            _ => None,
        };
        if let Some(path) = referenced_path
            && !local_roots.contains(&path)
            && let Some(owner) = references
                .scope
                .pending_value_owner(path, references.path_fork)
            && seen_dependencies.insert(owner)
        {
            executable.pending_dependencies.push(RequiredDependency {
                path: owner,
                site: view.span(),
            });
        }
        if let ExpressionOperationView::Cast { facts, .. } = view.operation()
            && let Err(diagnostic) =
                const_cast_policy(facts, view.span(), FoldRequirement::Required)
        {
            return Err(ConstBodyPreparationError::Diagnostic(diagnostic));
        }
        if !in_tir
            && let Some(operation) = unsupported_root_reference(&view, &local_roots, &references)
        {
            return Err(ConstBodyPreparationError::Unsupported(ConstBodyRejection {
                operation,
                span: view.span(),
            }));
        }
        if let ExpressionOperationView::Template(template) = view.operation() {
            let store = references.scope.template_ir_store.borrow();
            let reference = template.tir_reference;
            let tir_view = TirView::new(&store, reference.root, reference.phase, reference.context)
                .map_err(|error| ConstBodyPreparationError::Infrastructure(error.into()))?;
            if kind == ConstBodyKind::Initializer && !in_tir {
                // Nested template values are prepared by their enclosing TIR with its lexical
                // loop and capture bindings. Only an independent value starts at frame roots.
                if initializer_bound_paths.len() != local_roots.len() {
                    // Catch handler bindings join the roots when its owning expression is read.
                    initializer_bound_paths.clear();
                    initializer_bound_paths.extend(local_roots.iter().copied());
                }
                let preparation = prepare_tir_view_with_source_scope_and_bindings(
                    &tir_view,
                    expressions,
                    references.constants,
                    TemplatePreparationMode::ConstRequired,
                    references.scope,
                    &initializer_bound_paths,
                    None,
                )
                .map_err(|error| match ConstantFoldError::from(error) {
                    ConstantFoldError::Diagnostic(diagnostic)
                    | ConstantFoldError::NumericFailure(diagnostic) => {
                        ConstBodyPreparationError::Diagnostic(diagnostic)
                    }
                    ConstantFoldError::Budget(exhaustion) => {
                        ConstBodyPreparationError::Diagnostic(exhaustion.into_diagnostic())
                    }
                    ConstantFoldError::Infrastructure(error) => {
                        ConstBodyPreparationError::Infrastructure(error)
                    }
                })?;
                if let Some(helper) = preparation.stored_template_kind() {
                    return Err(ConstBodyPreparationError::Diagnostic(
                        templates::invalid_template_structure(helper.escape_reason(), view.span()),
                    ));
                }
                if !matches!(preparation.outcome, TemplatePreparationOutcome::Foldable) {
                    return Err(ConstBodyPreparationError::Unsupported(ConstBodyRejection {
                        operation: labels::RUNTIME_TEMPLATE,
                        span: view.span(),
                    }));
                }
            }
            walk_tir_view_expression_payloads(&tir_view, expressions, &mut |site| {
                roots.push((site.id(), true));
                Ok(())
            })
            .map_err(|error| ConstBodyPreparationError::Infrastructure(error.into()))?;
        }
        view.visit_children(|child| roots.push((child.id(), in_tir)));
        if let ExpressionOperationView::ValueBlock(ValueBlock::Catch(block)) = view.operation()
            && let FallibleHandling::Handler { error, body, .. } = &block.handler
        {
            // The handler contract introduces the error binding; no body statement declares it.
            if let Some(binding) = error {
                local_roots.insert(binding.error_binding);
            }
            let instructions = compile_handler_body(body, expressions)
                .map_err(ConstBodyPreparationError::Unsupported)?;
            collect_local_binding_roots(&instructions, &mut local_roots);
            handler_bodies.insert(root, Rc::clone(&instructions));
            collect_instruction_expression_roots(&instructions, expressions, &mut |id| {
                roots.push((id, in_tir))
            })?;
        }
        // Exhaust this expression before a later statement can claim a repeated
        // omission site. A catch's source operand precedes its handler.
        roots[children..].reverse();
    }
    executable.handler_bodies = Rc::new(handler_bodies);
    Ok(())
}

/// Why one root reference cannot produce an interpretable value.
///
/// WHAT: a `Reference` or `Copy` must name a local binding or an explicit `#` constant.
/// WHY: a template content reference is not a constant the bounded executor can resolve. Rejecting
///      it during preparation stops an uncalled body carrying work that only fails at its first
///      call site.
fn unsupported_root_reference(
    view: &ExpressionView<'_>,
    local_roots: &FxHashSet<PathId>,
    references: &ConstBodyReferenceScope<'_>,
) -> Option<&'static str> {
    if let ExpressionOperationView::PendingDefault(path) = view.operation() {
        return (references
            .scope
            .pending_value_owner(path, references.path_fork)
            .is_none()
            && references
                .scope
                .published_field_default(path, references.path_fork)
                .is_none())
        .then_some(labels::CONTENT_REFERENCE);
    }
    let root = match view.operation() {
        ExpressionOperationView::Reference(path) => path,
        ExpressionOperationView::Copy(place) => place.metadata().root,
        _ => return None,
    };
    if local_roots.contains(&root)
        || references
            .scope
            .pending_value_owner(root, references.path_fork)
            .is_some()
    {
        return None;
    }
    references
        .scope
        .explicit_constant_value(&root, references.path_fork, references.constants)
        .is_none()
        .then_some(labels::CONTENT_REFERENCE)
}

fn collect_instruction_expression_roots(
    instructions: &[ConstInstruction],
    expressions: &AstExpressionBuilder,
    roots: &mut impl FnMut(ExprId),
) -> Result<(), ConstBodyPreparationError> {
    for instruction in instructions {
        match &instruction.kind {
            ConstInstructionKind::Bind {
                expression,
                value_mode,
                ..
            } => {
                let view = expressions
                    .view(*expression)
                    .map_err(|error| ConstBodyPreparationError::Infrastructure(error.into()))?;
                // Follow only a direct authored field chain. A copy or computed base is fresh
                // or dynamic, and must not be treated as an alias of its operands.
                let mut place = view;
                while let ExpressionOperationView::FieldAccess { base, .. } = place.operation() {
                    place = base;
                }
                if value_mode.is_mutable()
                    && !place.value_mode().is_mutable()
                    && let ExpressionOperationView::Reference(path) = place.operation()
                {
                    return Err(ConstBodyPreparationError::Diagnostic(
                        types_borrows_targets::invalid_mutable_access(
                            DiagnosticPlace::Path(path),
                            InvalidMutableAccessReason::ImmutablePlace,
                            None,
                            None,
                            view.span().or(instruction.span),
                        ),
                    ));
                }
                roots(*expression);
            }
            ConstInstructionKind::MultiBind { expression, .. }
            | ConstInstructionKind::Eval(expression) => roots(*expression),
            ConstInstructionKind::Assign { place, expression } => {
                roots(*expression);
                expressions
                    .store()
                    .visit_place_index_expressions(*place, &mut *roots)
                    .map_err(|error| ConstBodyPreparationError::Infrastructure(error.into()))?;
            }
            ConstInstructionKind::If {
                condition,
                then_body,
                else_body,
            } => {
                roots(*condition);
                collect_instruction_expression_roots(then_body, expressions, roots)?;
                collect_instruction_expression_roots(else_body, expressions, roots)?;
            }
            ConstInstructionKind::Match {
                scrutinee,
                arms,
                default,
            } => {
                roots(*scrutinee);
                for arm in arms.iter() {
                    arm.pattern.visit_expression_ids(&mut *roots);
                    if let Some(guard) = arm.guard {
                        roots(guard);
                    }
                    collect_instruction_expression_roots(&arm.body, expressions, roots)?;
                }
                if let Some(default) = default {
                    collect_instruction_expression_roots(default, expressions, roots)?;
                }
            }
            ConstInstructionKind::While { condition, body } => {
                roots(*condition);
                collect_instruction_expression_roots(body, expressions, roots)?;
            }
            ConstInstructionKind::Range { range, body, .. } => {
                roots(range.start);
                roots(range.end);
                if let Some(step) = range.step {
                    roots(step);
                }
                collect_instruction_expression_roots(body, expressions, roots)?;
            }
            ConstInstructionKind::Collection {
                iterable,
                step,
                body,
                ..
            } => {
                roots(*iterable);
                if let Some(step) = step {
                    roots(*step);
                }
                collect_instruction_expression_roots(body, expressions, roots)?;
            }
            ConstInstructionKind::Return(values)
            | ConstInstructionKind::Recover(values)
            | ConstInstructionKind::Then(values) => {
                for &value in values.iter() {
                    roots(value);
                }
            }
            ConstInstructionKind::ValueBlock { body, receiver } => {
                if let ValueReceiver::Assignment(place) = receiver.as_ref() {
                    expressions
                        .store()
                        .visit_place_index_expressions(*place, &mut *roots)
                        .map_err(|error| ConstBodyPreparationError::Infrastructure(error.into()))?;
                }
                collect_instruction_expression_roots(body, expressions, roots)?;
            }
            ConstInstructionKind::Assert { condition, message } => {
                roots(*condition);
                roots(*message);
            }
            ConstInstructionKind::BindValue { .. }
            | ConstInstructionKind::Break
            | ConstInstructionKind::Continue => {}
        }
    }
    Ok(())
}
