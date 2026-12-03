//! Narrow constness rules shared by TIR preparation and runtime slot planning.
//!
//! This module owns expression-kind constness, exact branch/loop overlay payload
//! selection and the small structural query needed by runtime contribution
//! planning. It does not classify complete template views, slots or insert overlays.

use crate::compiler_frontend::compiler_messages::CompilerStage;
use rustc_hash::FxHashMap;
use std::collections::HashSet;

use crate::compiler_frontend::ast::const_eval::registered_external_const_eval_op;
use crate::compiler_frontend::ast::const_values::const_execution::ConstFunctionExecutable;
use crate::compiler_frontend::ast::const_values::store::{ConstValuePayload, ConstValueStore};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, CallView, ExpressionOperationView, ExpressionView, ResolvedCallableTarget,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::TemplateConstValueKind;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader, collect_option_capture_binding_path,
    loop_body_const_evaluation_bindings,
};
use crate::compiler_frontend::ast::templates::tir::TemplateViewContext;
use crate::compiler_frontend::ast::templates::tir::ids::{
    ExpressionSiteId, TemplateIrId, TemplateIrNodeId,
};
use crate::compiler_frontend::ast::templates::tir::node::{
    TemplateIrNodeKind, TemplateLoopHeaderExpressionSites,
};
use crate::compiler_frontend::ast::templates::tir::refs::TemplateTirReference;
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::ast::templates::tir::view::TirView;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringTable;

pub(crate) fn effective_branch_selector_for_view(
    view: &TirView<'_>,
    expressions: &AstExpressionBuilder,
    selector: &TemplateBranchSelector,
    site_id: ExpressionSiteId,
) -> Result<Option<TemplateBranchSelector>, InfrastructureFailure> {
    let Some(expression) = view.effective_expression_for_site(expressions, site_id)? else {
        return Ok(None);
    };

    Ok(Some(match selector {
        TemplateBranchSelector::Bool(_) => TemplateBranchSelector::Bool(expression.id()),
        TemplateBranchSelector::OptionPresentCapture { pattern, .. } => {
            TemplateBranchSelector::OptionPresentCapture {
                scrutinee: expression.id(),
                pattern: pattern.clone(),
            }
        }
    }))
}

pub(crate) fn effective_loop_header_for_view(
    view: &TirView<'_>,
    expressions: &AstExpressionBuilder,
    header: &TemplateLoopHeader,
    header_sites: TemplateLoopHeaderExpressionSites,
) -> Result<Option<TemplateLoopHeader>, InfrastructureFailure> {
    match (header, header_sites) {
        (
            TemplateLoopHeader::Conditional { condition: _ },
            TemplateLoopHeaderExpressionSites::Conditional { condition: site_id },
        ) => Ok(view
            .effective_expression_for_site(expressions, site_id)?
            .map(|expression| TemplateLoopHeader::Conditional {
                condition: expression.id(),
            })),
        (
            TemplateLoopHeader::Range { bindings, range },
            TemplateLoopHeaderExpressionSites::Range { start, end, step },
        ) => {
            let effective_start = view.effective_expression_for_site(expressions, start)?;
            let effective_end = view.effective_expression_for_site(expressions, end)?;
            let effective_step = match (&range.step, step) {
                (None, None) => None,
                (Some(_), Some(step_site_id)) => {
                    view.effective_expression_for_site(expressions, step_site_id)?
                }
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR range-loop header/site step shape mismatch.",
                    ));
                }
            };

            if effective_start.is_none() && effective_end.is_none() && effective_step.is_none() {
                return Ok(None);
            }

            let mut effective_range = range.as_ref().clone();
            if let Some(expression) = effective_start {
                effective_range.start = expression.id();
            }
            if let Some(expression) = effective_end {
                effective_range.end = expression.id();
            }
            if let Some(expression) = effective_step {
                effective_range.step = Some(expression.id());
            }

            Ok(Some(TemplateLoopHeader::Range {
                bindings: bindings.clone(),
                range: Box::new(effective_range),
            }))
        }
        (
            TemplateLoopHeader::Collection {
                bindings,
                iterable,
                step,
            },
            TemplateLoopHeaderExpressionSites::Collection {
                iterable: iterable_site,
                step: step_site,
            },
        ) => {
            let effective_iterable =
                view.effective_expression_for_site(expressions, iterable_site)?;
            let effective_step = match (step, step_site) {
                (None, None) => None,
                (Some(_), Some(step_site)) => {
                    view.effective_expression_for_site(expressions, step_site)?
                }
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR collection-loop header/site step shape mismatch.",
                    ));
                }
            };

            if effective_iterable.is_none() && effective_step.is_none() {
                return Ok(None);
            }

            Ok(Some(TemplateLoopHeader::Collection {
                bindings: bindings.clone(),
                iterable: effective_iterable
                    .map(|expression| expression.id())
                    .unwrap_or(*iterable),
                step: match (step, effective_step) {
                    (_, Some(expression)) => Some(expression.id()),
                    (Some(original), None) => Some(*original),
                    (None, None) => None,
                },
            }))
        }
        _ => Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR loop header shape does not match its expression sites.",
        )),
    }
}

/// Classifies operation views without reconstructing an expression tree. All
/// children are checked even when an earlier child is runtime-dependent.
pub(crate) fn classify_expression_const_evaluable_with_nested_template(
    expression: ExpressionView<'_>,
    loop_binding_paths: &[PathId],
    external_package_registry: Option<&ExternalPackageRegistry>,
    prepared_const_executables: Option<&FxHashMap<PathId, ConstFunctionExecutable>>,
    nested_template: &mut impl FnMut(TemplateTirReference, &[PathId]) -> Result<bool, TemplateError>,
) -> Result<bool, TemplateError> {
    use ExpressionOperationView as V;
    match expression.operation() {
        V::Constant(_) => Ok(true),
        V::Reference(path) => Ok(loop_binding_paths.contains(&path)),
        V::Template(template) => nested_template(template.tir_reference, loop_binding_paths),
        V::FieldAccess { .. }
        | V::Coerce { .. }
        | V::NumericUnary { .. }
        | V::NumericBinary { .. }
        | V::LogicalNot { .. }
        | V::LogicalBinary { .. }
        | V::Compare { .. }
        | V::Struct { .. }
        | V::Choice { .. }
        | V::Collection(_)
        | V::Range { .. } => {
            let mut evaluable = true;
            let mut result = Ok(());
            expression.visit_children(|child| {
                if result.is_ok() {
                    match classify_expression_const_evaluable_with_nested_template(
                        child,
                        loop_binding_paths,
                        external_package_registry,
                        prepared_const_executables,
                        nested_template,
                    ) {
                        Ok(value) => evaluable &= value,
                        Err(error) => result = Err(error),
                    }
                }
            });
            result?;
            Ok(evaluable)
        }
        V::Call(call)
            if registered_external_const_eval_op(expression, external_package_registry)
                .is_some()
                || call_targets_prepared_const(call, prepared_const_executables) =>
        {
            let mut evaluable = true;
            let mut result = Ok(());
            expression.visit_children(|child| {
                if result.is_ok() {
                    match classify_expression_const_evaluable_with_nested_template(
                        child,
                        loop_binding_paths,
                        external_package_registry,
                        prepared_const_executables,
                        nested_template,
                    ) {
                        Ok(value) => evaluable &= value,
                        Err(error) => result = Err(error),
                    }
                }
            });
            result?;
            Ok(evaluable)
        }
        _ => Ok(false),
    }
}

/// Whether this call resolves to a const executable that preparation already installed.
///
/// WHAT: a source const call is evaluable here only when its callee's executable exists.
/// WHY: `ResolvedCall.evaluation == Const` is not enough. A const body may name a helper that the
///      dependency order has not prepared yet, and structural contribution planning owns no
///      executables at all. Folding such a call cannot run, so classifying it as evaluable would
///      turn a deferred call in an inactive branch into a hard failure.
fn call_targets_prepared_const(
    call: CallView<'_>,
    prepared_const_executables: Option<&FxHashMap<PathId, ConstFunctionExecutable>>,
) -> bool {
    let Some(executables) = prepared_const_executables else {
        return false;
    };
    let ResolvedCallableTarget::Function(path) = call.metadata().target else {
        return false;
    };
    // The map holds const callables only, so membership is also the call's evaluation fact.
    executables.contains_key(&path)
}

pub(crate) fn tir_node_is_const_evaluable_value(
    store: &TemplateIrStore,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    node_id: TemplateIrNodeId,
    _string_table: &StringTable,
    external_package_registry: Option<&ExternalPackageRegistry>,
) -> Result<bool, TemplateError> {
    let mut query = StructuralConstness {
        store,
        expressions,
        const_values,
        external_package_registry,
        visiting_templates: HashSet::new(),
    };
    query.tree(node_id, &[], true)
}

/// Structural contribution planning deliberately refuses non-default nested
/// overlays. Preparation owns exact effective-view classification instead.
struct StructuralConstness<'a> {
    store: &'a TemplateIrStore,
    expressions: &'a AstExpressionBuilder,
    const_values: &'a ConstValueStore,
    external_package_registry: Option<&'a ExternalPackageRegistry>,
    visiting_templates: HashSet<TemplateIrId>,
}

impl StructuralConstness<'_> {
    fn tree(
        &mut self,
        node_id: TemplateIrNodeId,
        bindings: &[PathId],
        standalone: bool,
    ) -> Result<bool, TemplateError> {
        let node = self.store.get_node(node_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("TIR runtime contribution constness referenced missing node {node_id}."),
            )
        })?;
        match &node.kind {
            TemplateIrNodeKind::Sequence { children } => {
                for &child in children {
                    if !self.tree(child, bindings, standalone)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            TemplateIrNodeKind::SuppliedGuard { body, .. } => {
                self.tree(*body, bindings, standalone)
            }
            TemplateIrNodeKind::Text { .. }
            | TemplateIrNodeKind::Slot { .. }
            | TemplateIrNodeKind::AggregateOutput
            | TemplateIrNodeKind::Provenance(_) => Ok(true),
            TemplateIrNodeKind::DynamicExpression { expression, .. } => {
                let expression = self.expressions.view(*expression)?;
                if standalone {
                    let kind = expression.const_value_kind_with_template_classifier(
                        self.const_values,
                        &mut |template| {
                            let reference = template.tir_reference;
                            if reference.context != TemplateViewContext::default() {
                                return Ok(TemplateConstValueKind::NonConst);
                            }
                            let result = self.nested(reference.root, &[], true)?;
                            Ok(if result {
                                TemplateConstValueKind::RenderableString
                            } else {
                                TemplateConstValueKind::NonConst
                            })
                        },
                    )?;
                    Ok(kind.is_compile_time_value())
                } else {
                    self.expression(expression, bindings)
                }
            }
            TemplateIrNodeKind::ChildTemplate { reference, .. } => {
                self.nested(reference.root, &[], standalone)
            }
            TemplateIrNodeKind::InsertContribution { template } => {
                self.nested(*template, &[], standalone)
            }
            TemplateIrNodeKind::Conditional { selector, body, .. } => {
                let Some(body_bindings) = self.selector(selector, bindings)? else {
                    return Ok(false);
                };
                self.tree(*body, &body_bindings, false)
            }
            TemplateIrNodeKind::Loop {
                header,
                body,
                aggregate_wrapper,
                ..
            } => {
                if !self.header(header, bindings)? {
                    return Ok(false);
                }
                let body_bindings = loop_body_const_evaluation_bindings(header, bindings);
                if !self.tree(*body, &body_bindings, false)? {
                    return Ok(false);
                }
                if let Some(wrapper) = aggregate_wrapper {
                    return self.tree(*wrapper, if standalone { &[] } else { bindings }, false);
                }
                Ok(true)
            }
            TemplateIrNodeKind::RuntimeSlotSite { .. }
            | TemplateIrNodeKind::RuntimeSlotContributionSource { .. }
            | TemplateIrNodeKind::RetainedNumericIntake(_) => Ok(false),
        }
    }

    fn nested(
        &mut self,
        id: TemplateIrId,
        bindings: &[PathId],
        standalone: bool,
    ) -> Result<bool, TemplateError> {
        let root = self
            .store
            .get_template(id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!("TIR runtime contribution constness referenced missing template {id}."),
                )
            })?
            .root;
        if !self.visiting_templates.insert(id) {
            return Ok(false);
        }
        let result = self.tree(root, bindings, standalone);
        self.visiting_templates.remove(&id);
        result
    }

    fn expression(
        &mut self,
        expression: ExpressionView<'_>,
        bindings: &[PathId],
    ) -> Result<bool, TemplateError> {
        classify_expression_const_evaluable_with_nested_template(
            expression,
            bindings,
            self.external_package_registry,
            None,
            &mut |reference: TemplateTirReference, nested_bindings: &[PathId]| {
                if reference.context != TemplateViewContext::default() {
                    return Ok(false);
                }
                self.nested(reference.root, nested_bindings, false)
            },
        )
    }

    fn selector(
        &mut self,
        selector: &TemplateBranchSelector,
        bindings: &[PathId],
    ) -> Result<Option<Vec<PathId>>, TemplateError> {
        match selector {
            TemplateBranchSelector::Bool(id) => Ok(self
                .expression(self.expressions.view(*id)?, bindings)?
                .then(|| bindings.to_vec())),
            TemplateBranchSelector::OptionPresentCapture { scrutinee, pattern } => {
                let expression = self.expressions.view(*scrutinee)?;
                let decidable = match expression.operation() {
                    ExpressionOperationView::Constant(id) => matches!(
                        self.const_values.payload(id),
                        Some(
                            ConstValuePayload::OptionNone
                                | ConstValuePayload::OptionSome(_)
                                | ConstValuePayload::Coerced(_)
                        )
                    ),
                    ExpressionOperationView::Reference(path) => bindings.contains(&path),
                    ExpressionOperationView::Coerce { value, .. } => {
                        self.expression(value, bindings)?
                    }
                    _ => false,
                };
                if !decidable {
                    return Ok(None);
                }
                let mut body_bindings = bindings.to_vec();
                collect_option_capture_binding_path(pattern, &mut body_bindings);
                Ok(Some(body_bindings))
            }
        }
    }

    fn header(
        &mut self,
        header: &TemplateLoopHeader,
        bindings: &[PathId],
    ) -> Result<bool, TemplateError> {
        match header {
            TemplateLoopHeader::Conditional { condition } => {
                Ok(const_conditional_loop_condition_value(
                    self.expressions.view(*condition)?,
                    self.const_values,
                )
                .is_some())
            }
            TemplateLoopHeader::Range { range, .. } => {
                if !self.expression(self.expressions.view(range.start)?, bindings)?
                    || !self.expression(self.expressions.view(range.end)?, bindings)?
                {
                    return Ok(false);
                }
                match range.step {
                    Some(step) => self.expression(self.expressions.view(step)?, bindings),
                    None => Ok(true),
                }
            }
            TemplateLoopHeader::Collection { iterable, step, .. } => {
                if !self.expression(self.expressions.view(*iterable)?, bindings)? {
                    return Ok(false);
                }
                match step {
                    Some(step) => self.expression(self.expressions.view(*step)?, bindings),
                    None => Ok(true),
                }
            }
        }
    }
}

pub(crate) fn const_conditional_loop_condition_value(
    mut condition: ExpressionView<'_>,
    const_values: &ConstValueStore,
) -> Option<bool> {
    while let ExpressionOperationView::Coerce { value, .. } = condition.operation() {
        condition = value;
    }
    match condition.operation() {
        ExpressionOperationView::Constant(id) => match const_values.payload(id)? {
            ConstValuePayload::Bool(value) => Some(*value),
            _ => None,
        },
        _ => None,
    }
}
