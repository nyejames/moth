//! Narrow constness rules shared by TIR preparation and runtime slot planning.
//!
//! This module owns expression-kind constness, exact branch/loop overlay payload
//! selection and the small structural query needed by runtime contribution
//! planning. It does not classify complete template views, slots or insert overlays.

use crate::compiler_frontend::compiler_messages::CompilerStage;
use std::collections::HashSet;

use super::capacity_proof::KnownSequence;
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_eval::{
    FoldRequirement, const_cast_policy, registered_external_const_eval_op,
};
use crate::compiler_frontend::ast::const_values::store::{ConstValuePayload, ConstValueStore};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredRangeHeader, NumericRecipe, StatementExpression,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::TemplateConstValueKind;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader, TemplateLoopHeaderDraft,
    collect_pattern_capture_binding_paths, constant_range_count,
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
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastFallibility;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringTable;

// Read only already-decided operands. Intake uses the authored selector;
// runtime handoff uses the effective selector after exhaustive preparation.
impl TemplateBranchSelector {
    pub(in crate::compiler_frontend::ast::templates) fn skips_body(
        &self,
        expressions: &AstExpressionBuilder,
        constants: &ConstValueStore,
    ) -> Result<bool, InfrastructureFailure> {
        self.skips_with_expression(self.condition_expression(), expressions, constants)
    }

    pub(super) fn skips_with_expression(
        &self,
        id: ExprId,
        expressions: &AstExpressionBuilder,
        constants: &ConstValueStore,
    ) -> Result<bool, InfrastructureFailure> {
        let condition = expressions.view(id)?;
        Ok(match self {
            Self::Bool(_) => {
                const_conditional_loop_condition_value(condition, constants) == Some(false)
            }
            Self::Pattern { pattern, .. } => {
                if let (
                    crate::compiler_frontend::ast::statements::match_patterns::MatchPattern::Custom {
                        tag: Some(expected), ..
                    },
                    ExpressionOperationView::Choice { tag, .. },
                ) = (pattern.as_ref(), condition.operation())
                {
                    return Ok(*expected != tag as usize);
                }
                let id = match condition.operation() {
                    ExpressionOperationView::Constant(id) => Some(id),
                    ExpressionOperationView::Reference(path) => constants.value_for_path(&path),
                    _ => None,
                };
                match (pattern.as_ref(), id.and_then(|id| constants.payload(id))) {
                    (crate::compiler_frontend::ast::statements::match_patterns::MatchPattern::OptionPresentCapture { .. }, Some(ConstValuePayload::OptionNone)) => true,
                    (crate::compiler_frontend::ast::statements::match_patterns::MatchPattern::Custom { tag: Some(expected), .. }, Some(ConstValuePayload::Choice { tag, .. })) => expected != tag,
                    _ => false,
                }
            }
        })
    }
}

impl TemplateLoopHeaderDraft {
    pub(in crate::compiler_frontend::ast::templates) fn skips_body(
        &self,
        context: &ScopeContext,
        expressions: &AstExpressionBuilder,
        constants: &ConstValueStore,
        strings: &StringTable,
    ) -> Result<bool, InfrastructureFailure> {
        match self {
            Self::Concrete(header) => header.skips_body(expressions, constants, strings),
            Self::SlotCollection { .. } => Ok(false),
            Self::RetainedCollection {
                iterable: StatementExpression::Built(id),
                ..
            } => Ok(
                KnownSequence::from_expression(expressions.view(*id)?, constants)
                    .is_some_and(|source| source.is_empty(strings)),
            ),
            Self::RetainedRange { header, .. } => match header.as_ref() {
                DeferredRangeHeader::Unbound(range) => {
                    range.equal_exclusive_bounds(expressions, constants)
                }
                DeferredRangeHeader::Bound(counter) => {
                    let state = context.numeric_state();
                    let Some(NumericRecipe::RangeCounter { range }) =
                        &state.binding(counter.counter).recipe
                    else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "a retained range lost its counter recipe before body intake",
                        ));
                    };
                    range.equal_exclusive_bounds(expressions, constants)
                }
                DeferredRangeHeader::Ready { range, .. } => {
                    Ok(constant_range_count(range, expressions, constants)? == Some(0))
                }
            },
            Self::RetainedCollection { .. } | Self::RetainedCondition { .. } => Ok(false),
        }
    }
}

impl TemplateLoopHeader {
    pub(in crate::compiler_frontend::ast::templates) fn skips_body(
        &self,
        expressions: &AstExpressionBuilder,
        constants: &ConstValueStore,
        strings: &StringTable,
    ) -> Result<bool, InfrastructureFailure> {
        Ok(match self {
            Self::Conditional { condition } => {
                const_conditional_loop_condition_value(expressions.view(*condition)?, constants)
                    == Some(false)
            }
            Self::Range { range, .. } => {
                constant_range_count(range, expressions, constants)? == Some(0)
            }
            Self::Collection { iterable, .. } => {
                KnownSequence::from_expression(expressions.view(*iterable)?, constants)
                    .is_some_and(|source| source.is_empty(strings))
            }
            Self::SlotCollection { .. } => false,
        })
    }
}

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
        TemplateBranchSelector::Pattern { pattern, .. } => TemplateBranchSelector::Pattern {
            scrutinee: expression.id(),
            pattern: pattern.clone(),
        },
    }))
}

pub(crate) fn effective_loop_header_for_view(
    view: &TirView<'_>,
    expressions: &AstExpressionBuilder,
    header: &TemplateLoopHeader,
    header_sites: TemplateLoopHeaderExpressionSites,
) -> Result<Option<TemplateLoopHeader>, InfrastructureFailure> {
    effective_loop_header(header, header_sites, |site| {
        Ok(view
            .effective_expression_for_site(expressions, site)?
            .map(|expression| expression.id()))
    })
}

pub(super) fn effective_loop_header(
    header: &TemplateLoopHeader,
    header_sites: TemplateLoopHeaderExpressionSites,
    effective: impl Fn(ExpressionSiteId) -> Result<Option<ExprId>, InfrastructureFailure>,
) -> Result<Option<TemplateLoopHeader>, InfrastructureFailure> {
    match (header, header_sites) {
        (
            TemplateLoopHeader::Conditional { .. },
            TemplateLoopHeaderExpressionSites::Conditional { condition: site_id },
        ) => Ok(effective(site_id)?.map(|condition| TemplateLoopHeader::Conditional { condition })),
        (
            TemplateLoopHeader::Range { bindings, range },
            TemplateLoopHeaderExpressionSites::Range { start, end, step },
        ) => {
            let effective_start = effective(start)?;
            let effective_end = effective(end)?;
            let effective_step = match (&range.step, step) {
                (None, None) => None,
                (Some(_), Some(step_site_id)) => effective(step_site_id)?,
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
                effective_range.start = expression;
            }
            if let Some(expression) = effective_end {
                effective_range.end = expression;
            }
            if let Some(expression) = effective_step {
                effective_range.step = Some(expression);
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
            let effective_iterable = effective(iterable_site)?;
            let effective_step = match (step, step_site) {
                (None, None) => None,
                (Some(_), Some(step_site)) => effective(step_site)?,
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
                iterable: effective_iterable.unwrap_or(*iterable),
                step: effective_step.or(*step),
            }))
        }
        (
            TemplateLoopHeader::SlotCollection { .. },
            TemplateLoopHeaderExpressionSites::SlotCollection,
        ) => Ok(None),
        _ => Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR loop header shape does not match its expression sites.",
        )),
    }
}

/// A discarded expression can contain typed operations without gaining
/// permission to iterate a named collection in a text template.
#[derive(Clone, Copy, Default)]
pub(super) struct ConstExpressionLane {
    pub(super) named_operands: bool,
    pub(super) typed_operations: bool,
    pub(super) required_casts: bool,
    /// The receiver has no runtime path, so a cast that cannot fail may fold speculatively.
    pub(super) total_casts: bool,
}

/// Classifies operation views without reconstructing an expression tree. All
/// children are checked even when an earlier child is runtime-dependent.
/// A source const call may take a named const record that the call evaluator
/// will resolve. This does not make record references directly renderable.
pub(super) fn classify_expression_const_evaluable_with_nested_template(
    expression: ExpressionView<'_>,
    loop_binding_paths: &[PathId],
    external_package_registry: Option<&ExternalPackageRegistry>,
    source_call_evaluable: &impl Fn(PathId) -> bool,
    source_constant_operand: &impl Fn(PathId) -> bool,
    lane: ConstExpressionLane,
    nested_template: &mut impl FnMut(TemplateTirReference, &[PathId]) -> Result<bool, TemplateError>,
) -> Result<bool, TemplateError> {
    use crate::compiler_frontend::ast::const_values::const_execution::{
        ConstExpressionSafety, classify_const_expression,
    };
    use ExpressionOperationView as V;
    // Carry the call-argument policy down each edge. A source call in one
    // sibling must not grant typed operations to the next sibling.
    let mut evaluable = true;
    let mut pending = Vec::new();
    let mut root = Some((expression, lane));
    while let Some((expression, lane)) = root.take().or_else(|| pending.pop()) {
        let live = lane.typed_operations;
        if live
            && classify_const_expression(expression.operation()) != ConstExpressionSafety::Supported
        {
            evaluable = false;
            continue;
        }
        let operation = expression.operation();
        let source_call = operation
            .source_const_call()
            .is_some_and(|call| source_call_evaluable(call.path));
        match operation {
            V::Constant(_) => continue,
            V::Reference(path) => {
                evaluable &= loop_binding_paths.contains(&path)
                    || (lane.named_operands && source_constant_operand(path));
                continue;
            }
            V::Template(template) => {
                evaluable &= nested_template(template.tir_reference, loop_binding_paths)?;
                continue;
            }
            V::Copy(place) if live => {
                let root = place.metadata().root;
                evaluable &= loop_binding_paths.contains(&root) || source_constant_operand(root);
                continue;
            }
            V::Cast { facts, .. } if live || lane.required_casts => {
                const_cast_policy(facts, expression.span(), FoldRequirement::Required)?;
            }
            V::Cast { facts, .. }
                if lane.total_casts
                    && facts.fallibility == BuiltinCastFallibility::Infallible
                    && const_cast_policy(
                        facts,
                        expression.span(),
                        FoldRequirement::Opportunistic,
                    )?
                    .is_some() => {}
            V::CollectionBuiltin { .. } | V::HandleFallible { .. } if live => {}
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
            | V::Range { .. } => {}
            _ if source_call => {}
            V::Call(_)
                if registered_external_const_eval_op(expression, external_package_registry)
                    .is_some() => {}
            _ => {
                evaluable = false;
                continue;
            }
        }

        let child_lane = ConstExpressionLane {
            named_operands: lane.named_operands || source_call,
            typed_operations: lane.typed_operations || source_call,
            ..lane
        };
        let start = pending.len();
        match operation {
            V::Struct { fields } | V::Choice { fields, .. } => {
                for field in fields.iter() {
                    // The declaration scheduler validates and publishes omitted slots before
                    // execution. They are not source reads of a runtime binding.
                    if field.deferred_default()
                        && live
                        && (lane.required_casts || lane.named_operands)
                    {
                        continue;
                    }
                    pending.push((field.value(), child_lane));
                }
            }
            _ => expression.visit_children(|child| pending.push((child, child_lane))),
        }
        pending[start..].reverse();
    }
    Ok(evaluable)
}

pub(crate) fn tir_node_is_const_evaluable_value(
    store: &TemplateIrStore,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    node_id: TemplateIrNodeId,
    staged: bool,
    external_package_registry: Option<&ExternalPackageRegistry>,
) -> Result<bool, TemplateError> {
    let mut query = StructuralConstness {
        staged,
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
    staged: bool,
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
                    if kind.is_compile_time_value() {
                        return Ok(true);
                    }
                    self.pending_expression(expression, bindings)
                } else {
                    self.expression(expression, bindings)
                }
            }
            TemplateIrNodeKind::ChildTemplate { reference } => {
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
                // A slot-loop header is never structurally const, so its source needs no visit.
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
        let staged = self.staged;
        let constants = self.const_values;
        classify_expression_const_evaluable_with_nested_template(
            expression,
            bindings,
            self.external_package_registry,
            &|_| staged,
            &|path| constants.value_for_path(&path).is_some(),
            ConstExpressionLane::default(),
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
            TemplateBranchSelector::Pattern { scrutinee, pattern } => {
                let expression = self.expressions.view(*scrutinee)?;
                let decidable = match expression.operation() {
                    ExpressionOperationView::Constant(id)
                        if matches!(pattern.as_ref(), crate::compiler_frontend::ast::statements::match_patterns::MatchPattern::Custom { .. }) =>
                    {
                        matches!(self.const_values.payload(id), Some(ConstValuePayload::Record(_) | ConstValuePayload::Choice { .. }))
                    }
                    ExpressionOperationView::Struct { .. }
                    | ExpressionOperationView::Choice { .. }
                    | ExpressionOperationView::FieldAccess { .. }
                        if matches!(pattern.as_ref(), crate::compiler_frontend::ast::statements::match_patterns::MatchPattern::Custom { .. }) =>
                    {
                        self.expression(expression, bindings)?
                    }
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
                    operation if operation.source_const_call().is_some() => {
                        self.expression(expression, bindings)?
                    }
                    _ => false,
                };
                if !decidable {
                    return Ok(None);
                }
                let mut body_bindings = bindings.to_vec();
                collect_pattern_capture_binding_paths(pattern, &mut body_bindings);
                Ok(Some(body_bindings))
            }
        }
    }

    // Ordinary typed calls have not executed at routing time. Do not
    // allocate a runtime plan solely because they are waiting for the
    // enclosing expression's declaration prerequisites.
    fn pending_expression(
        &mut self,
        expression: ExpressionView<'_>,
        bindings: &[PathId],
    ) -> Result<bool, TemplateError> {
        use crate::compiler_frontend::ast::const_values::required_calls::has_required_call;
        Ok(self.staged
            && has_required_call(expression.id(), self.expressions, self.store)?
            && self.expression(expression, bindings)?)
    }

    fn header(
        &mut self,
        header: &TemplateLoopHeader,
        bindings: &[PathId],
    ) -> Result<bool, TemplateError> {
        match header {
            TemplateLoopHeader::Conditional { condition } => {
                let value = self.expressions.view(*condition)?;
                Ok(
                    const_conditional_loop_condition_value(value, self.const_values).is_some()
                        || self.pending_expression(value, bindings)?,
                )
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
            TemplateLoopHeader::SlotCollection { .. } => Ok(false),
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
    const_values.folded_bool_value(condition)
}
