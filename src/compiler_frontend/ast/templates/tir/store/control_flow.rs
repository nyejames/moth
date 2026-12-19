//! Checked body and loop aggregate-wrapper mutation on `TemplateIrStore`.

use super::TemplateIrStore;
use crate::compiler_frontend::ast::templates::tir::ids::TemplateIrNodeId;
use crate::compiler_frontend::ast::templates::tir::node::TemplateIrNodeKind;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;

/// Identifies the body inside a control-flow TIR node that receives a
/// prepared TIR root.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ControlFlowBodyKind {
    ConditionalBody,
    LoopBody,
}

impl TemplateIrStore {
    pub(crate) fn replace_control_flow_body(
        &mut self,
        control_flow_node_id: TemplateIrNodeId,
        body_kind: ControlFlowBodyKind,
        new_body_root: TemplateIrNodeId,
    ) -> Result<(), InfrastructureFailure> {
        if self.get_node(new_body_root).is_none() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "Control-flow body replacement cannot install missing body root {new_body_root}."
                ),
            ));
        }

        let control_flow_node = self.node_mut(control_flow_node_id)?;

        match (&mut control_flow_node.kind, body_kind) {
            (
                TemplateIrNodeKind::Conditional { body, .. },
                ControlFlowBodyKind::ConditionalBody,
            ) => {
                *body = new_body_root;
                Ok(())
            }

            (TemplateIrNodeKind::Loop { body, .. }, ControlFlowBodyKind::LoopBody) => {
                *body = new_body_root;
                Ok(())
            }

            _ => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "Control-flow body replacement targeted a non-matching node {control_flow_node_id}."
                ),
            )),
        }
    }

    pub(crate) fn replace_loop_aggregate_wrapper(
        &mut self,
        control_flow_node_id: TemplateIrNodeId,
        new_aggregate_wrapper_root: TemplateIrNodeId,
    ) -> Result<(), InfrastructureFailure> {
        if self.get_node(new_aggregate_wrapper_root).is_none() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "Loop aggregate-wrapper installation cannot use missing root {new_aggregate_wrapper_root}."
                ),
            ));
        }

        let control_flow_node = self.node_mut(control_flow_node_id)?;

        match &mut control_flow_node.kind {
            TemplateIrNodeKind::Loop {
                aggregate_wrapper, ..
            } => {
                *aggregate_wrapper = Some(new_aggregate_wrapper_root);
                Ok(())
            }
            _ => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "Loop aggregate-wrapper installation targeted a non-loop node {control_flow_node_id}."
                ),
            )),
        }
    }
}
