//! Const value resolution logic.
//!
//! WHAT: evaluates whether an AST expression resolves to a compile-time constant
//!       by substituting known const references and reusing the existing constant folder.
//! WHY: one shared resolver avoids duplicating fold/reference logic across config and
//!      AST finalization.

use std::cell::RefCell;
use std::rc::Rc;

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_eval::{
    ConstantFoldError, ConstantValueFold, FoldRequirement, FoldServices, fold_value_with_constants,
};
use crate::compiler_frontend::ast::const_values::store::{ConstValueId, ConstValueStore};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::Template;
use crate::compiler_frontend::ast::templates::template::TemplateConstValueKind;
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrStore, TemplatePreparation, TemplatePreparationMode, TemplateTirPhase, TirView,
    prepare_tir_view, prepare_tir_view_with_source_scope_and_bindings,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::symbols::path_interner::PathId;

use crate::compiler_frontend::symbols::string_interning::StringTable;
use rustc_hash::FxHashMap;

/// Folded lexical bindings share the phase's canonical content owner.
#[derive(Clone, Debug, Default)]
pub struct ConstValueEnvironment {
    module: Rc<FxHashMap<PathId, ConstValueId>>,
    local: FxHashMap<PathId, ConstValueId>,
}

impl ConstValueEnvironment {
    /// Build an environment over a module's authored constants.
    pub(crate) fn with_module_base(module: FxHashMap<PathId, ConstValueId>) -> Self {
        Self {
            module: Rc::new(module),
            local: FxHashMap::default(),
        }
    }

    /// Insert a resolved const binding introduced by the current lexical scope.
    ///
    /// A local binding shadows a module constant of the same path, which is what
    /// [`Self::module_constant`] relies on being consulted second.
    pub(crate) fn insert(&mut self, path: PathId, value: ConstValueId) {
        self.local.insert(path, value);
    }

    /// Look up a binding introduced by this scope or an enclosing one.
    pub(crate) fn lookup_local(&self, path: &PathId) -> Option<ConstValueId> {
        self.local.get(path).copied()
    }

    /// Look up an authored module constant by path.
    pub(crate) fn module_constant(&self, path: &PathId) -> Option<ConstValueId> {
        self.module.get(path).copied()
    }
}

/// Reason why an expression could not be resolved to a compile-time constant.
///
/// WHAT: structured failure cases for const resolution.
/// WHY: callers decide how to report or ignore failures; the resolver does not
///      emit user-facing diagnostics directly.
#[derive(Debug)]
pub enum ConstResolutionError {
    UnresolvedReference,
    NonConstReference,
    NonFoldableRuntimeExpression,
    CallInConstContext,
    NonConstExpression,
    TemplateClassification(TemplateError),
}

impl From<TemplateError> for ConstResolutionError {
    fn from(error: TemplateError) -> Self {
        Self::TemplateClassification(error)
    }
}

impl PartialEq for ConstResolutionError {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::UnresolvedReference, Self::UnresolvedReference)
                | (Self::NonConstReference, Self::NonConstReference)
                | (
                    Self::NonFoldableRuntimeExpression,
                    Self::NonFoldableRuntimeExpression
                )
                | (Self::CallInConstContext, Self::CallInConstContext)
                | (Self::NonConstExpression, Self::NonConstExpression)
                | (
                    Self::TemplateClassification(_),
                    Self::TemplateClassification(_)
                )
        )
    }
}

impl Eq for ConstResolutionError {}

pub(crate) struct ConstValueResolver<'a> {
    string_table: &'a mut StringTable,
    const_values: &'a mut ConstValueStore,
    expression_builder: &'a mut AstExpressionBuilder,
    template_ir_store: Rc<RefCell<TemplateIrStore>>,
    external_package_registry: Option<&'a ExternalPackageRegistry>,
    type_environment: &'a TypeEnvironment,
    // Reuse heap traversal storage across resolutions, including after advisory failures.
    pending_references: Vec<ExprId>,
}

impl<'a> ConstValueResolver<'a> {
    pub(crate) fn new(
        string_table: &'a mut StringTable,
        const_values: &'a mut ConstValueStore,
        expression_builder: &'a mut AstExpressionBuilder,
        template_ir_store: Rc<RefCell<TemplateIrStore>>,
        type_environment: &'a TypeEnvironment,
        external_package_registry: Option<&'a ExternalPackageRegistry>,
    ) -> Self {
        Self {
            string_table,
            const_values,
            expression_builder,
            template_ir_store,
            type_environment,
            external_package_registry,
            pending_references: Vec::new(),
        }
    }

    pub(crate) fn builder(&self) -> &AstExpressionBuilder {
        self.expression_builder
    }
    pub(crate) fn builder_mut(&mut self) -> &mut AstExpressionBuilder {
        self.expression_builder
    }
    pub(crate) fn const_values(&self) -> &ConstValueStore {
        self.const_values
    }

    pub(crate) fn resolve_expression(
        &mut self,
        expression: ExprId,
        environment: &ConstValueEnvironment,
    ) -> Result<ConstValueId, ConstResolutionError> {
        fn validate_references(
            mut expression: ExpressionView<'_>,
            environment: &ConstValueEnvironment,
            pending: &mut Vec<ExprId>,
        ) -> Result<(), ConstResolutionError> {
            let store = expression.store();
            loop {
                if let ExpressionOperationView::Reference(path) = expression.operation()
                    && environment
                        .lookup_local(&path)
                        .or_else(|| environment.module_constant(&path))
                        .is_none()
                {
                    return Err(ConstResolutionError::UnresolvedReference);
                }
                let children_start = pending.len();
                expression
                    .visit_child_ids(&mut |child| pending.push(child))
                    .map_err(|error| {
                        ConstResolutionError::TemplateClassification(TemplateError::Infrastructure(
                            error.into(),
                        ))
                    })?;
                // Reverse only newly scheduled children to retain authored depth-first order.
                pending[children_start..].reverse();
                let Some(next) = pending.pop() else {
                    return Ok(());
                };
                expression = store.view(next).map_err(|error| {
                    ConstResolutionError::TemplateClassification(TemplateError::Infrastructure(
                        error.into(),
                    ))
                })?;
            }
        }
        self.pending_references.clear();
        let view = self.expression_builder.view(expression).map_err(|error| {
            ConstResolutionError::TemplateClassification(TemplateError::Infrastructure(
                error.into(),
            ))
        })?;
        validate_references(view, environment, &mut self.pending_references)?;
        let fold = fold_value_with_constants(
            expression,
            self.expression_builder,
            self.const_values,
            FoldServices::new(self.string_table, None, self.external_package_registry),
            self.type_environment,
            FoldRequirement::Opportunistic,
            |path| {
                environment
                    .lookup_local(&path)
                    .or_else(|| environment.module_constant(&path))
            },
        )
        .map_err(|error| match error {
            // Capacity exhaustion stays on the template lane: runtime classification would hide it.
            ConstantFoldError::Diagnostic(diagnostic)
            | ConstantFoldError::NumericFailure(diagnostic)
                if diagnostic.code() == "MOTH-SYNTAX-0037" =>
            {
                ConstResolutionError::TemplateClassification(TemplateError::Diagnostic(diagnostic))
            }
            ConstantFoldError::Diagnostic(_) | ConstantFoldError::NumericFailure(_) => {
                ConstResolutionError::NonFoldableRuntimeExpression
            }
            ConstantFoldError::Budget(exhaustion) => {
                ConstResolutionError::TemplateClassification(TemplateError::Budget(exhaustion))
            }
            ConstantFoldError::Infrastructure(error) => {
                ConstResolutionError::TemplateClassification(TemplateError::Infrastructure(error))
            }
        })?;
        match fold {
            ConstantValueFold::Value(value) => return Ok(value),
            ConstantValueFold::NotConstant => {}
            ConstantValueFold::Refused(_) => {
                return Err(ConstResolutionError::NonFoldableRuntimeExpression);
            }
        }
        match view.operation() {
            ExpressionOperationView::Reference(path) => {
                let value = environment
                    .lookup_local(&path)
                    .or_else(|| environment.module_constant(&path))
                    .ok_or(ConstResolutionError::UnresolvedReference)?;
                self.const_values
                    .value(value)
                    .ok_or(ConstResolutionError::NonConstReference)?;
                Ok(value)
            }
            ExpressionOperationView::Template(template) => {
                classify_template_from_effective_tir(
                    template,
                    &self.template_ir_store,
                    self.expression_builder,
                    self.const_values,
                    self.external_package_registry,
                )?;
                Err(ConstResolutionError::NonConstExpression)
            }
            ExpressionOperationView::Call(_)
            | ExpressionOperationView::MethodCall { .. }
            | ExpressionOperationView::CollectionBuiltin { .. }
            | ExpressionOperationView::MapBuiltin { .. } => {
                Err(ConstResolutionError::CallInConstContext)
            }
            _ => Err(ConstResolutionError::NonConstExpression),
        }
    }
}

/// Required argument classification can see source calls retained for scheduling. Other
/// consumers classify already completed values with their package registry.
pub(crate) enum ConstTemplateScope<'a> {
    Value(Option<&'a ExternalPackageRegistry>),
    Required(&'a ScopeContext),
}

impl<'a> From<Option<&'a ExternalPackageRegistry>> for ConstTemplateScope<'a> {
    fn from(registry: Option<&'a ExternalPackageRegistry>) -> Self {
        Self::Value(registry)
    }
}

/// Classifies one template through its module-local effective TIR view.
///
/// WHAT: validates the module-local reference, phase and overlay identity before
///       using preparation facts from the effective view on the shared module store.
/// WHY: AST const consumers run after composition, so missing or pre-Composed
///      identity is a broken phase invariant rather than permission to recover
///      semantics outside the exact module-local view.
pub(crate) fn classify_template_from_effective_tir<'a>(
    template: &Template,
    store: &Rc<RefCell<TemplateIrStore>>,
    expression_builder: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    scope: impl Into<ConstTemplateScope<'a>>,
) -> Result<TemplateConstValueKind, TemplateError> {
    let reference = &template.tir_reference;
    let store = store.borrow();
    let view = TirView::with_minimum_phase(
        &store,
        reference.root,
        reference.phase,
        TemplateTirPhase::Composed,
        reference.context,
    )?;
    let preparation = match scope.into() {
        ConstTemplateScope::Value(registry) => prepare_tir_view(
            &view,
            expression_builder,
            const_values,
            TemplatePreparationMode::Value,
            registry,
        )?,
        ConstTemplateScope::Required(scope) => {
            let mode = if scope.retains_required_calls() {
                TemplatePreparationMode::ConstRequired
            } else {
                TemplatePreparationMode::Value
            };
            // A nested argument's template view omits its enclosing template
            // loops. Admit their bindings for classification only. The
            // enclosing TIR checks their use at the call itself.
            let bindings: Vec<_> = scope.template_loop_bindings().map(|(id, _)| id).collect();
            let prepared = prepare_required_template(
                &view,
                expression_builder,
                const_values,
                scope,
                mode,
                &bindings,
            )?;
            // The selector can itself be a staged call. Validate an otherwise
            // eligible argument even when selection will skip the callee.
            if scope.stages_expression_calls()
                && mode == TemplatePreparationMode::Value
                && prepared.facts.needs_const_validation
                && prepared.facts.final_value_kind != TemplateConstValueKind::NonConst
            {
                prepare_required_template(
                    &view,
                    expression_builder,
                    const_values,
                    scope,
                    TemplatePreparationMode::ConstRequired,
                    &bindings,
                )?
            } else {
                prepared
            }
        }
    };
    Ok(preparation.facts.final_value_kind)
}

/// An eager argument can retain typed calls in discarded payloads. Its
/// caller has executable evidence, but a runtime operand must still reach
/// the call's nonconstant-argument diagnostic. Scheduled declarations instead
/// check required shape before all their executables are available.
pub(super) fn prepare_required_template(
    view: &TirView<'_>,
    builder: &AstExpressionBuilder,
    constants: &ConstValueStore,
    scope: &ScopeContext,
    mode: TemplatePreparationMode,
    const_bound_paths: &[PathId],
) -> Result<TemplatePreparation, TemplateError> {
    let eager = scope.completes_calls_eagerly();
    let executables = if eager {
        scope.const_function_executables()
    } else {
        None
    };
    let prepared = executables.as_ref().map(|rows| rows.borrow());
    prepare_tir_view_with_source_scope_and_bindings(
        view,
        builder,
        constants,
        mode,
        scope,
        const_bound_paths,
        prepared.as_deref(),
    )
}
