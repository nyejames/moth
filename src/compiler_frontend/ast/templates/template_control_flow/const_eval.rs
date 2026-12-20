//! Source-constant substitution and binding visibility for template control flow.
//!
//! Substitution shares immutable declaration roots. The expression folder isolates changed
//! operation rows and returns the exact original root whenever opportunistic folding refuses.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::LoopBindings;
use crate::compiler_frontend::ast::const_eval::{BindingFold, fold_expression_with_bindings};
use crate::compiler_frontend::ast::const_values::resolver::classify_template_from_effective_tir;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::statements::match_patterns::MatchPattern;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template_head_parser::resolve_eager_ordered_constant_reference;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;

use super::types::{TemplateBranchSelector, TemplateLoopHeader};

pub(crate) fn inline_source_consts_for_const_required_if_condition(
    condition: TemplateBranchSelector,
    context: &ScopeContext,
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    string_table: &mut StringTable,
    paths: &PathInternerFork,
) -> Result<TemplateBranchSelector, TemplateError> {
    Ok(match condition {
        TemplateBranchSelector::Bool(condition) => {
            TemplateBranchSelector::Bool(inline_source_consts_for_const_required_expression(
                condition,
                context,
                expressions,
                constants,
                string_table,
                paths,
            )?)
        }
        TemplateBranchSelector::Pattern { scrutinee, pattern } => TemplateBranchSelector::Pattern {
            scrutinee: inline_source_consts_for_const_required_expression(
                scrutinee,
                context,
                expressions,
                constants,
                string_table,
                paths,
            )?,
            pattern,
        },
    })
}

pub(crate) fn inline_source_consts_for_const_required_expression(
    expression: ExprId,
    context: &ScopeContext,
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    string_table: &mut StringTable,
    paths: &PathInternerFork,
) -> Result<ExprId, TemplateError> {
    // Imported constants have folded content but no initializer. Use the same
    // occurrence replacement as ordered body operands while scope is available.
    let resolved = resolve_eager_ordered_constant_reference(
        expressions.own(expression),
        context,
        expressions,
        constants,
        paths,
    )?;
    if resolved.id() != expression {
        return Ok(resolved.id());
    }

    // The visibility-filtered declaration table is the source authority. Collect only paths
    // actually reached by this expression, without reconstructing declaration values.
    let mut substitutions = Vec::new();
    let mut pending = Vec::new();
    let mut current = expressions.view(expression)?;
    loop {
        if let ExpressionOperationView::Reference(path) = current.operation()
            && let Some(declaration) = context
                .shared
                .top_level_declarations
                .get_visible_resolved_by_path(&path, context.visible_declaration_ids.as_deref())
            && let Some(initializer) = declaration.value.initializer()
            && expression_is_compile_time_constant_from_effective_tir(
                current.bind(initializer)?,
                context,
                expressions,
                constants,
            )?
        {
            substitutions.push((path, initializer));
        }

        // Preserve authored order without recursing down long operator chains.
        let start = pending.len();
        current.visit_children(|child| pending.push(child));
        pending[start..].reverse();
        let Some(next) = pending.pop() else { break };
        current = next;
    }
    if substitutions.is_empty() {
        return Ok(expression);
    }
    Ok(fold_expression_with_bindings(
        expression,
        expressions,
        constants,
        string_table,
        BindingFold::speculative(
            Some(context),
            Some(context.external_package_registry.as_ref()),
        ),
        |path| {
            substitutions
                .iter()
                .find(|(binding, _)| *binding == path)
                .map(|(_, value)| *value)
        },
    )?
    .expression)
}

pub(crate) fn loop_body_const_evaluation_bindings(
    header: &TemplateLoopHeader,
    inherited_loop_binding_paths: &[PathId],
) -> Vec<PathId> {
    let mut paths = inherited_loop_binding_paths.to_vec();
    match header {
        TemplateLoopHeader::Range { bindings, .. }
        | TemplateLoopHeader::Collection { bindings, .. }
        | TemplateLoopHeader::SlotCollection { bindings } => {
            collect_loop_binding_paths(bindings, &mut paths)
        }
        TemplateLoopHeader::Conditional { .. } => {}
    }
    paths
}

pub(crate) fn collect_pattern_capture_binding_paths(
    pattern: &MatchPattern,
    output: &mut Vec<PathId>,
) {
    match pattern {
        MatchPattern::OptionPresentCapture { binding_path, .. } => output.push(*binding_path),
        MatchPattern::Custom { captures, .. } => {
            output.extend(captures.iter().map(|capture| capture.binding_path));
        }
        _ => {}
    }
}

fn collect_loop_binding_paths(bindings: &LoopBindings, output: &mut Vec<PathId>) {
    if let Some(item) = &bindings.item {
        output.push(item.id);
    }
    if let Some(index) = &bindings.index {
        output.push(index.id);
    }
}

fn expression_is_compile_time_constant_from_effective_tir(
    expression: ExpressionView<'_>,
    context: &ScopeContext,
    expressions: &AstExpressionBuilder,
    constants: &ConstValueStore,
) -> Result<bool, TemplateError> {
    Ok(expression
        .const_value_kind_with_template_classifier(constants, &mut |template| {
            classify_template_from_effective_tir(
                template,
                &context.template_ir_store,
                expressions,
                constants,
                Some(context.external_package_registry.as_ref()),
            )
        })?
        .is_compile_time_value())
}
