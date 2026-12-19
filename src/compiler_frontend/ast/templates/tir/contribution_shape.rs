//! TIR-native control-flow contribution classification.
//!
//! Runtime contribution markers store the control-flow class of the authored
//! contribution they replaced, so slot composition and runtime sites reach the
//! same decision as the authored contribution without a parallel marker side
//! table.

use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrNodeId, TemplateIrNodeKind, TemplateIrStore,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;

/// Returns whether a contribution root makes output conditional on template control flow.
///
/// Direct conditional and loop roots are conditional. A child-template reference is
/// conditional when its owned subtree contains control flow.
pub(crate) fn tir_node_is_control_flow_root(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
) -> Result<bool, InfrastructureFailure> {
    let node = store.get_node(node_id).ok_or_else(|| {
        InfrastructureFailure::internal(CompilerStage::AstConstruction,
            "TIR contribution control-flow classification: contribution node ID was not present in the store.",
        )
    })?;

    match &node.kind {
        TemplateIrNodeKind::Conditional { .. } | TemplateIrNodeKind::Loop { .. } => Ok(true),

        // A retained control-flow position is the `Loop` node it completes into, before body-root
        // completion installs it.
        TemplateIrNodeKind::RetainedNumericIntake(role) => Ok(role.completes_into_control_flow()),
        TemplateIrNodeKind::Provenance(_) => Ok(false),

        TemplateIrNodeKind::ChildTemplate { reference } => {
            let template = store.get_template(reference.root).ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::AstConstruction,
                    "TIR contribution control-flow classification: child template ID was not present in the store.",
                )
            })?;

            Ok(store
                .control_flow_node_id_in_subtree(template.root)?
                .is_some())
        }

        // A runtime source marker answers for the authored contribution it
        // replaced, before runtime evaluation can prove the source emitted nothing.
        TemplateIrNodeKind::RuntimeSlotContributionSource { control_flow, .. } => Ok(*control_flow),

        _ => Ok(false),
    }
}
