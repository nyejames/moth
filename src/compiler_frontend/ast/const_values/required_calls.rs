//! Typed source-call dependencies of staged initializers and defaults.
//!
//! The declaration scheduler follows each executable's own edges separately. Effective TIR
//! sites and expression children are read from the same owners that will execute them.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView,
};
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrStore, TemplateTirReference, TirView, walk_tir_view_expression_payloads,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::symbols::path_interner::PathId;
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

pub(crate) fn required_const_callees(
    root: ExprId,
    expressions: &AstExpressionBuilder,
    context: &ScopeContext,
) -> Result<Vec<PathId>, InfrastructureFailure> {
    let mut callees = Vec::new();
    let mut seen = FxHashSet::default();
    let store = context.template_ir_store.borrow();
    let _ = visit_required_calls(root.into(), expressions, &store, |path| {
        if seen.insert(path) {
            callees.push(path);
        }
        ControlFlow::Continue(())
    })?;
    Ok(callees)
}

pub(crate) fn has_deferred_required_call(
    root: impl Into<ConstDependencyRoot>,
    expressions: &AstExpressionBuilder,
    context: &ScopeContext,
) -> Result<bool, InfrastructureFailure> {
    if !context.retains_required_calls() {
        return Ok(false);
    }
    has_required_call(root, expressions, &context.template_ir_store.borrow())
}

pub(crate) fn has_required_call(
    root: impl Into<ConstDependencyRoot>,
    expressions: &AstExpressionBuilder,
    store: &TemplateIrStore,
) -> Result<bool, InfrastructureFailure> {
    Ok(
        visit_required_calls(root.into(), expressions, store, |_| ControlFlow::Break(()))?
            .is_break(),
    )
}

fn visit_required_calls(
    root: ConstDependencyRoot,
    expressions: &AstExpressionBuilder,
    store: &TemplateIrStore,
    mut visit: impl FnMut(PathId) -> ControlFlow<()>,
) -> Result<ControlFlow<()>, InfrastructureFailure> {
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
                if let Some(call) = view.operation().source_const_call()
                    && visit(call.path).is_break()
                {
                    return Ok(ControlFlow::Break(()));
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
