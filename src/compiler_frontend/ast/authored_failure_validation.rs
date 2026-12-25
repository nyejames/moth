//! Detaches static-branch validation facts while typed paths still have their AST owner.
//!
//! This side result contains only equations, diagnostic facts and their resolved call or
//! concrete specialization descriptors. Executable request selection has its own ledger.

use crate::compiler_frontend::ast::AstImportedFunctionContract;
use crate::compiler_frontend::ast::ast_nodes::{AstFunctionIdentity, AstNode, NodeKind};
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::expressions::failure_classification::{
    AuthoredFailureEquation, project_failure_equation,
};
use crate::compiler_frontend::ast::generic_functions::{
    GenericFunctionInstantiationRequest, GenericRequestSlot,
};
use crate::compiler_frontend::ast::statements::control_flow_exits::StaticIfSelections;
use crate::compiler_frontend::ast::templates::tir::TemplateIrStore;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::symbols::path_interner::PathId;
use rustc_hash::{FxHashMap, FxHashSet};

pub(crate) struct AuthoredFailureValidation {
    pub(crate) equations: FxHashMap<AstFunctionIdentity, AuthoredFailureEquation>,
    pub(crate) callees: FxHashMap<PathId, AuthoredFailureCallee>,
}

pub(crate) enum AuthoredFailureCallee {
    Bound {
        target: SourceFunctionTarget,
        imported_escape: Option<bool>,
    },
    /// A callback whose slot has no error channel, so a failure takes the private lane.
    Callback,
    /// Checked AST call rows awaiting canonical type and evidence identity projection.
    Generated(Vec<GenericFunctionInstantiationRequest>),
    Unavailable,
}

impl AuthoredFailureValidation {
    pub(crate) fn project(
        nodes: &[AstNode],
        templates: &TemplateIrStore,
        constants: &ConstValueStore,
        expressions: &AstExpressionBuilder,
        selections: &StaticIfSelections,
        imports: &FxHashMap<PathId, AstImportedFunctionContract>,
        request_ledger: &[GenericRequestSlot],
    ) -> Result<Self, InfrastructureFailure> {
        let mut equations = FxHashMap::default();
        let mut demanded = FxHashSet::default();
        let mut callbacks = FxHashSet::default();
        for node in nodes {
            let (identity, signature, body) = match &node.kind {
                NodeKind::Function(path, signature, body) => {
                    (AstFunctionIdentity::Authored(*path), signature, body)
                }
                NodeKind::EntryStart(signature, body) => {
                    (AstFunctionIdentity::Entry, signature, body)
                }
                _ => continue,
            };
            let equation = project_failure_equation(
                body,
                &signature.return_contract,
                templates,
                constants,
                expressions,
                selections,
            )?;
            demanded.extend(equation.demanded_paths());
            callbacks.extend(
                signature
                    .parameters
                    .iter()
                    .filter(|parameter| parameter.callback.is_some())
                    .map(|parameter| parameter.id),
            );
            equations.insert(identity, equation);
        }

        // A path can name several occurrences. Preserve every matched row so canonical evidence
        // equality, rather than a path spelling, can later prove these are the same instance.
        let mut requests: FxHashMap<PathId, Vec<GenericFunctionInstantiationRequest>> =
            FxHashMap::default();
        for slot in request_ledger {
            if let GenericRequestSlot::Concrete(request)
            | GenericRequestSlot::AssertionValidation(request) = slot
                && demanded.contains(&request.instance_path)
            {
                requests
                    .entry(request.instance_path)
                    .or_default()
                    .push(request.clone());
            }
        }

        let callees = demanded
            .into_iter()
            .map(|path| {
                let callee = if equations.contains_key(&AstFunctionIdentity::Authored(path)) {
                    AuthoredFailureCallee::Bound {
                        target: SourceFunctionTarget::Local(path),
                        imported_escape: None,
                    }
                } else if let Some(rows) = requests.remove(&path) {
                    AuthoredFailureCallee::Generated(rows)
                } else if let Some(import) = imports.get(&path) {
                    AuthoredFailureCallee::Bound {
                        target: import.target.clone(),
                        imported_escape: Some(import.summary.escapes_builtin_failure),
                    }
                } else if callbacks.contains(&path) {
                    AuthoredFailureCallee::Callback
                } else {
                    AuthoredFailureCallee::Unavailable
                };
                (path, callee)
            })
            .collect();
        Ok(Self { equations, callees })
    }
}

#[cfg(test)]
#[path = "tests/authored_failure_validation_tests.rs"]
mod tests;
