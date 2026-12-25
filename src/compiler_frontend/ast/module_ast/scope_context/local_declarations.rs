//! Per-scope local declaration mutation for AST scope contexts.

use super::*;
use crate::compiler_frontend::ast::statements::functions::FunctionParameter;
use std::sync::Arc;

impl ScopeContext {
    // --------------------------
    //  Local mutation
    // --------------------------

    /// Publish a callable's parameters into its body frame, with the contracts of its callbacks.
    pub(crate) fn install_parameters(
        &mut self,
        parameters: &[FunctionParameter],
        path_fork: &PathInternerFork,
        string_table: &StringTable,
    ) -> Result<(), DiagnosticDraft> {
        self.set_local_declarations(
            parameters
                .iter()
                .map(FunctionParameter::to_local_declaration)
                .collect(),
            path_fork,
            string_table,
        )?;
        let mut arena = self.arena.borrow_mut();
        for parameter in parameters {
            if let Some(contract) = &parameter.callback {
                arena.register_callback(parameter.id, parameter.type_id, Arc::clone(contract));
            }
        }
        Ok(())
    }

    /// Replace the declarations in the current scope frame.
    ///
    /// WHAT: validates every parameter's name collision before atomically replacing the frame's
    ///       declarations and rebuilding its name index for a function or entry body.
    pub(crate) fn set_local_declarations(
        &mut self,
        declarations: Vec<Declaration>,
        path_fork: &PathInternerFork,
        string_table: &StringTable,
    ) -> Result<(), DiagnosticDraft> {
        // Check every parameter before publishing the frame so a rejected signature installs none.
        for declaration in &declarations {
            let Some(name) = path_fork.component(declaration.id) else {
                continue;
            };
            if let Some(reference) = self.get_reference(&name) {
                return Err(self.duplicate_declaration(
                    name,
                    declaration.binding_span,
                    reference.binding_span(),
                ));
            }
            if let Some(diagnostic) =
                self.check_body_binding_visibility(name, declaration.binding_span, string_table)
            {
                return Err(diagnostic);
            }
        }
        self.arena
            .borrow_mut()
            .frame_mut(self.current_frame_id)
            .set_local_declarations(declarations, path_fork);
        Ok(())
    }

    pub(crate) fn with_pending_catch_assignment_targets(
        &self,
        target_names: &[StringId],
    ) -> ScopeContext {
        let mut context = self.new_expression_policy_context();
        context
            .pending_catch_assignment_targets
            .extend(target_names.iter().copied());
        context
    }

    pub(crate) fn activate_pending_catch_assignment_targets(&self) -> ScopeContext {
        let mut context = self.new_expression_policy_context();
        context
            .unavailable_assignment_targets
            .extend(self.pending_catch_assignment_targets.iter().copied());
        context
    }

    pub(crate) fn is_assignment_target_unavailable(&self, name: StringId) -> bool {
        self.unavailable_assignment_targets.contains(&name)
    }
}
