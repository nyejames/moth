//! Typed source-call dependencies of staged initializers and defaults.
//!
//! The declaration scheduler follows each executable's own edges separately. Effective TIR
//! sites and expression children are read from the same owners that will execute them.

use super::ConstValueStore;
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView, SourceConstCall,
};
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrStore, TemplateTirReference, TirView, walk_tir_view_expression_payloads,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::TypeMismatchContext;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::type_mismatch;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::headers::RequiredDependency;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::type_coercion::compatibility::is_type_compatible;
use rustc_hash::FxHashSet;
use std::ops::ControlFlow;

/// Synthetic content can reach TIR preparation before it has an enclosing expression row.
pub(crate) enum ConstDependencyRoot {
    Expression(ExprId),
    Template(TemplateTirReference),
}

impl From<ExprId> for ConstDependencyRoot {
    fn from(id: ExprId) -> Self {
        Self::Expression(id)
    }
}

impl From<TemplateTirReference> for ConstDependencyRoot {
    fn from(reference: TemplateTirReference) -> Self {
        Self::Template(reference)
    }
}

/// Sparse source calls retain supplied slot indices. A receiver occupies slot zero
/// but isn't part of the argument list. No dependencies arise from supplied slots.
pub(crate) fn visit_call_dependencies(
    call: SourceConstCall<'_>,
    site: Option<SourceSpan>,
    scope: Option<&ScopeContext>,
    mut visit: impl FnMut(RequiredDependency) -> ControlFlow<()>,
) -> ControlFlow<()> {
    visit(RequiredDependency {
        path: call.path,
        site,
        header_const_body: false,
    })?;
    let Some(early) = scope.and_then(|s| s.shared.early_const_function_signatures.as_ref()) else {
        return ControlFlow::Continue(());
    };
    let early = early.borrow();
    if early.pending_defaults.is_empty() {
        return ControlFlow::Continue(());
    }
    let Some(resolved) = early.signatures.get(&call.path) else {
        return ControlFlow::Continue(());
    };
    let parameters = &resolved.signature.parameters[usize::from(call.receiver.is_some())..];
    if parameters.len() != call.arguments.len() {
        let mut supplied = call.arguments.iter().peekable();
        for (index, parameter) in parameters.iter().enumerate() {
            if supplied
                .next_if(|argument| argument.metadata().parameter_slot == Some(index as u32))
                .is_none()
                && early.pending_defaults.contains_key(&parameter.id)
            {
                visit(RequiredDependency {
                    path: parameter.id,
                    site,
                    header_const_body: false,
                })?;
            }
        }
    }
    ControlFlow::Continue(())
}

/// Dependencies of a routed initializer include pending constants introduced by omitted defaults.
pub(crate) fn required_const_dependencies(
    root: ExprId,
    expressions: &AstExpressionBuilder,
    context: &ScopeContext,
    paths: &PathInternerFork,
) -> Result<Vec<RequiredDependency>, InfrastructureFailure> {
    let mut dependencies = Vec::new();
    let mut seen = FxHashSet::default();
    let store = context.template_ir_store.borrow();
    let _ = visit_required_calls(
        root.into(),
        expressions,
        &store,
        Some((context, Some(paths))),
        false,
        |dependency| {
            if seen.insert(dependency.path) {
                dependencies.push(dependency);
            }
            ControlFlow::Continue(())
        },
    )?;
    Ok(dependencies)
}

pub(crate) fn has_deferred_required_call(
    root: impl Into<ConstDependencyRoot>,
    expressions: &AstExpressionBuilder,
    context: &ScopeContext,
) -> Result<bool, InfrastructureFailure> {
    let scheduled = context.schedules_required_calls() || context.is_const_body();
    if !scheduled && !context.retains_required_calls() {
        return Ok(false);
    }
    Ok(visit_required_calls(
        root.into(),
        expressions,
        &context.template_ir_store.borrow(),
        scheduled.then_some((context, None)),
        true,
        |_| ControlFlow::Break(()),
    )?
    .is_break())
}

pub(crate) fn has_required_call(
    root: impl Into<ConstDependencyRoot>,
    expressions: &AstExpressionBuilder,
    store: &TemplateIrStore,
) -> Result<bool, InfrastructureFailure> {
    Ok(
        visit_required_calls(root.into(), expressions, store, None, false, |_| {
            ControlFlow::Break(())
        })?
        .is_break(),
    )
}

fn visit_required_calls(
    root: ConstDependencyRoot,
    expressions: &AstExpressionBuilder,
    store: &TemplateIrStore,
    pending_constants: Option<(&ScopeContext, Option<&PathInternerFork>)>,
    stop_at_deferred_default: bool,
    mut visit: impl FnMut(RequiredDependency) -> ControlFlow<()>,
) -> Result<ControlFlow<()>, InfrastructureFailure> {
    visit_required_expressions(root, expressions, store, |view| {
        if stop_at_deferred_default
            && let ExpressionOperationView::Struct { fields }
            | ExpressionOperationView::Choice { fields, .. } = view.operation()
            && fields.iter().any(|field| field.deferred_default())
        {
            return ControlFlow::Break(());
        }
        if let Some(call) = view.operation().source_const_call() {
            visit_call_dependencies(
                call,
                view.span(),
                pending_constants.map(|(scope, _)| scope),
                &mut visit,
            )?;
        }
        if let Some((context, paths)) = pending_constants {
            let path = match view.operation() {
                ExpressionOperationView::Reference(path) => Some(path),
                ExpressionOperationView::Copy(place) => Some(place.metadata().root),
                _ => None,
            };
            if let Some(path) = path
                && let Some(owner) = match paths {
                    Some(paths) => context.pending_value_owner(path, paths),
                    None => context.pending_module_constant(&path).then_some(path),
                }
                && visit(RequiredDependency {
                    path: owner,
                    site: view.span(),
                    header_const_body: false,
                })
                .is_break()
            {
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    })
}

/// Forward references take a provisional type from the receiving slot. Check even
/// skipped operands once declarations have published, without evaluating those operands.
pub(crate) fn validate_default_references(
    root: ExprId,
    expressions: &AstExpressionBuilder,
    context: &ScopeContext,
    constants: &ConstValueStore,
    types: &TypeEnvironment,
) -> Result<(), ExpressionParseError> {
    let result = visit_required_expressions(
        root.into(),
        expressions,
        &context.template_ir_store.borrow(),
        |view| {
            if let ExpressionOperationView::Reference(path) = view.operation()
                && let Some(value) = context.prepared_module_constant_value(&path, constants)
                && let Some(metadata) = constants.metadata(value)
                && let Some(expected) = view.success_shape().single()
                && !is_type_compatible(expected, metadata.type_id, types)
            {
                return ControlFlow::Break(type_mismatch(
                    expected,
                    metadata.type_id,
                    TypeMismatchContext::StructFieldDefault,
                    view.span(),
                ));
            }
            ControlFlow::Continue(())
        },
    )?;
    match result {
        ControlFlow::Break(error) => Err(error.into()),
        ControlFlow::Continue(()) => Ok(()),
    }
}

fn visit_required_expressions<B>(
    root: ConstDependencyRoot,
    expressions: &AstExpressionBuilder,
    store: &TemplateIrStore,
    mut visit: impl FnMut(ExpressionView<'_>) -> ControlFlow<B>,
) -> Result<ControlFlow<B>, InfrastructureFailure> {
    let mut work = Vec::new();
    let mut visited = FxHashSet::default();
    let mut next = Some(root);
    while let Some(root) = next.take().or_else(|| work.pop()) {
        let start = work.len();
        let reference = match root {
            ConstDependencyRoot::Expression(id) => {
                let view = expressions.view(id)?;
                if matches!(view.operation(), ExpressionOperationView::Constant(_))
                    || !visited.insert(id)
                {
                    continue;
                }
                if let ControlFlow::Break(result) = visit(view) {
                    return Ok(ControlFlow::Break(result));
                }
                view.visit_child_ids(&mut |child| work.push(child.into()))?;
                let ExpressionOperationView::Template(template) = view.operation() else {
                    work[start..].reverse();
                    continue;
                };
                template.tir_reference
            }
            ConstDependencyRoot::Template(reference) => reference,
        };
        let tir = TirView::new(store, reference.root, reference.phase, reference.context)?;
        walk_tir_view_expression_payloads(&tir, expressions, &mut |payload| {
            work.push(payload.id().into());
            Ok(())
        })?;
        work[start..].reverse();
    }
    Ok(ControlFlow::Continue(()))
}
