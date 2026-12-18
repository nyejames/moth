//! TIR-native child-contribution classification.
//!
//! `ContributionShape` classifies a single TIR contribution node as a
//! potential child-template contribution, capturing whether it represents
//! child output and whether it opts out of parent child wrappers.
//! Control-flow-root classification stays alongside these contribution facts
//! so slot composition and runtime sites share the same decision.
//!
//! Runtime contribution markers store the authored shape and control-flow
//! class they replaced. Both classifiers read those stored facts, so recursive
//! structural named composition reaches the same wrapper decisions as the
//! authored contribution without a parallel marker side table.

use super::node::RetainedNumericIntakeRole;
use crate::compiler_frontend::ast::templates::template::TemplateSegmentOrigin;
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrNodeId, TemplateIrNodeKind, TemplateIrStore,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;

/// Classification of a contribution's relationship to child-template wrapping.
///
/// Non-child contributions cannot opt out of parent wrappers. That combination
/// is unrepresentable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContributionShape {
    Child { skips_parent_child_wrappers: bool },
    Other,
}

impl ContributionShape {
    pub(crate) fn is_child_template_contribution(self) -> bool {
        matches!(self, Self::Child { .. })
    }

    pub(crate) fn skips_parent_child_wrappers(self) -> bool {
        matches!(
            self,
            Self::Child {
                skips_parent_child_wrappers: true
            }
        )
    }
}

/// Classifies a TIR contribution node for child-contribution purposes.
pub(crate) fn classify_tir_contribution_node(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
) -> Result<ContributionShape, InfrastructureFailure> {
    let node = contribution_node(store, node_id)?;

    let shape = match &node.kind {
        // A shared receiver consumes one direct child, not the iterations.
        TemplateIrNodeKind::AggregateOutput => ContributionShape::Child {
            skips_parent_child_wrappers: false,
        },
        TemplateIrNodeKind::ChildTemplate { reference, .. } => {
            let template = store.get_template(reference.root).ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::AstConstruction,
                    "TIR contribution classification: child template ID was not present in the store.",
                )
            })?;

            ContributionShape::Child {
                skips_parent_child_wrappers: template.style.skip_parent_child_wrappers,
            }
        }

        TemplateIrNodeKind::InsertContribution { template } => {
            let referenced_template = store.get_template(*template).ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::AstConstruction,
                    "TIR contribution classification: insert contribution template ID was not present in the store.",
                )
            })?;

            ContributionShape::Child {
                skips_parent_child_wrappers: referenced_template.style.skip_parent_child_wrappers,
            }
        }

        // Runtime planning replaces the authored contribution with a marker so the
        // source is evaluated once. The marker carries the replaced shape because
        // recursive structural named composition can splice it into wrappers away
        // from the source drafts that knew the authored node.
        TemplateIrNodeKind::RuntimeSlotContributionSource { shape, .. } => *shape,

        _ => interpolation_shape(store, node_id, node, false),
    };

    Ok(shape)
}

pub(super) fn contribution_node(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
) -> Result<&super::TemplateIrNode, InfrastructureFailure> {
    store.get_node(node_id).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "Missing TIR node during contribution classification.",
        )
    })
}

/// Ordinary text children already have a child node. Inferred text still
/// has the expression recorded before the receiver was known.
pub(super) fn interpolation_shape(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
    node: &super::TemplateIrNode,
    inferred_text: bool,
) -> ContributionShape {
    let skips_parent_child_wrappers = match &node.kind {
        TemplateIrNodeKind::DynamicExpression {
            origin: TemplateSegmentOrigin::Body,
            expression,
            ..
        } if inferred_text || node.ordered_role.is_some() => store
            .inline_template_root(*expression)
            .is_some_and(|template| template.style.skip_parent_child_wrappers),
        TemplateIrNodeKind::RetainedNumericIntake(RetainedNumericIntakeRole::Expression {
            origin: TemplateSegmentOrigin::Body,
            output,
            routed_argument,
            ..
        }) if inferred_text
            || routed_argument
                .map(|argument| argument.output())
                .or(*output)
                .is_some_and(|output| output.is_ordered()) =>
        {
            // A grouped template keeps its authored wrapper choice while its value is pending.
            store
                .retained_expression_operand(node_id)
                .and_then(super::super::create_template_node::deferred_operand)
                .is_some_and(|template| template.skips_parent_child_wrappers)
        }
        _ => return ContributionShape::Other,
    };
    ContributionShape::Child {
        skips_parent_child_wrappers,
    }
}

/// Returns whether a contribution root makes output conditional on template control flow.
///
/// Direct conditional and loop roots are conditional. A child-template reference is
/// conditional when its owned subtree contains control flow. Other contribution
/// shapes retain their ordinary wrapper behavior.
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

        TemplateIrNodeKind::ChildTemplate { reference, .. } => {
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
        // replaced. Named composition must attach conditional wrappers before
        // runtime evaluation can prove the source emitted nothing.
        TemplateIrNodeKind::RuntimeSlotContributionSource { control_flow, .. } => Ok(*control_flow),

        _ => Ok(false),
    }
}
