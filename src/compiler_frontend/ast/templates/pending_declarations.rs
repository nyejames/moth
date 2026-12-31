//! Ordered declarations that wait for their construction's receiver.
//!
//! WHAT:
//! - Retains slot defaults, ordinary operands, raw text, nested children and
//!   source diagnostics in authored order until the owning construction
//!   settles its output.
//! - Completes the queue in that order, re-queuing a declaration whose operand
//!   suspended the parser so the resumed parse continues at the same item.
//!
//! WHY:
//! - A later body fill can choose the receiver for an earlier head item, so
//!   each declaration must wait for that choice without reordering the
//!   diagnostics it can raise.

use super::error::TemplateError;
use super::template_body_parser::{PendingChild, raw_text_in_ordered_body};
use super::template_build_state::TemplateBuildState;
use super::template_head_parser::complete_receiver_operand;
use super::template_head_parser::core_directives::RetainedTemplateOperand;
use super::tir::{
    ConstructionOutput, ContributionPosition, TemplateConstructionContext, TemplateIrNodeId,
};
use crate::compiler_frontend::ast::numeric_construction::DeferredExpressionServices;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::source::SourceSpan;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

type PendingDeclarationResult<T> = Result<T, TemplateError>;

/// One authored order for declarations that need the same receiver. A default
/// can precede a later child that settles the receiver.
#[derive(Clone, Debug, Default)]
pub(crate) struct PendingDeclarations(Rc<RefCell<VecDeque<PendingDeclaration>>>);

#[derive(Debug)]
enum PendingDeclaration {
    // A later interpolation may fail before an earlier operand has a
    // target. Keep that source error in order, never an operational failure.
    Diagnostic(Option<Box<TemplateError>>),
    RawText(SourceSpan),
    Operand {
        node: TemplateIrNodeId,
        position: ContributionPosition,
        witness: Option<SourceSpan>,
        source: Box<RetainedTemplateOperand>,
    },
    Child(TemplateIrNodeId, Box<PendingChild>),
    Default {
        slot: TemplateIrNodeId,
        target: Option<ConstructionOutput>,
        source: Box<RetainedTemplateOperand>,
    },
}

impl PendingDeclaration {
    fn complete(
        &mut self,
        output: Option<ConstructionOutput>,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> PendingDeclarationResult<()> {
        match self {
            Self::Child(_, child) => child.prepare(services)?,
            Self::RawText(span) => {
                if output.is_some_and(ConstructionOutput::is_ordered) {
                    return Err(raw_text_in_ordered_body(Some(*span)));
                }
            }
            Self::Diagnostic(error) => {
                let Some(error) = error.take() else {
                    crate::compiler_bug!(
                        CompilerStage::AstConstruction,
                        "a retained source diagnostic completed twice"
                    )
                };
                return Err(*error);
            }
            Self::Operand {
                node,
                position,
                witness,
                source,
            } => {
                complete_receiver_operand(
                    *node,
                    *position,
                    *witness,
                    source,
                    output.ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "An ordinary operand lost its projected receiver.",
                        )
                    })?,
                    services,
                )?;
            }
            Self::Default {
                slot,
                target,
                source,
            } => {
                let lane = target.or(output);
                if let Some(value) = source.complete_slot_default(lane, services)? {
                    services
                        .context
                        .template_ir_store
                        .borrow_mut()
                        .install_slot_default(*slot, value, lane)?;
                }
            }
        }
        Ok(())
    }
}

/// The pending declarations outside a possible open operand. A closed child
/// contributes a value, not evidence that its parent is open. Only a surviving
/// slot releases this prefix. Keep each known receiver across row boundaries.
#[derive(Clone, Debug)]
pub(crate) struct HeadDeclarations {
    entries: Rc<[(PendingDeclarations, Option<ConstructionOutput>)]>,
    pub(in crate::compiler_frontend::ast::templates) carries_slots: bool,
}

impl HeadDeclarations {
    /// A head consumes its own receiver. Delay that receiver's declarations
    /// without lending it an ancestor's target or releasing that queue.
    pub(crate) fn for_head(head: &TemplateConstructionContext) -> Option<Self> {
        if let Some(prefix) = &head.head_declarations {
            return Some(Self {
                entries: prefix.entries.clone(),
                carries_slots: false,
            });
        }
        let pending = head.pending_declarations.as_ref()?;
        pending.has_pending().then(|| Self {
            entries: Rc::new([(pending.clone(), None)]),
            carries_slots: head.slot_intake().is_none(),
        })
    }

    pub(in crate::compiler_frontend::ast::templates) fn through_body(
        &self,
        parent: &TemplateConstructionContext,
    ) -> Self {
        let output = parent.output();
        let local = parent
            .pending_declarations
            .as_ref()
            .filter(|queue| queue.has_pending());
        if local.is_none()
            && (output.is_none()
                || self
                    .entries
                    .last()
                    .is_some_and(|(_, target)| target.is_some()))
        {
            return self.clone();
        }
        let inherited = self
            .entries
            .iter()
            .map(|(queue, target)| (queue.clone(), target.or(output)));
        Self {
            entries: inherited
                .chain(local.map(|queue| (queue.clone(), output)))
                .collect(),
            carries_slots: self.carries_slots,
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn complete(
        &self,
        output: Option<ConstructionOutput>,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> PendingDeclarationResult<()> {
        for (queue, target) in self.entries.iter() {
            queue.complete(target.or(output), services)?;
        }
        Ok(())
    }
}

impl PendingDeclarations {
    pub(in crate::compiler_frontend::ast::templates) fn retain_raw_text(&self, span: SourceSpan) {
        self.0
            .borrow_mut()
            .push_back(PendingDeclaration::RawText(span));
    }

    pub(in crate::compiler_frontend::ast::templates) fn retain_diagnostic(
        &self,
        error: TemplateError,
    ) {
        self.0
            .borrow_mut()
            .push_back(PendingDeclaration::Diagnostic(Some(Box::new(error))));
    }

    pub(in crate::compiler_frontend::ast::templates) fn retain_operand(
        &self,
        node: TemplateIrNodeId,
        position: ContributionPosition,
        witness: Option<SourceSpan>,
        source: RetainedTemplateOperand,
    ) {
        self.0.borrow_mut().push_back(PendingDeclaration::Operand {
            node,
            position,
            witness,
            source: Box::new(source),
        });
    }

    pub(in crate::compiler_frontend::ast::templates) fn retain_child(
        &self,
        node: TemplateIrNodeId,
        child: Box<PendingChild>,
    ) {
        self.0
            .borrow_mut()
            .push_back(PendingDeclaration::Child(node, child));
    }

    pub(in crate::compiler_frontend::ast::templates) fn retain_default(
        &self,
        slot: TemplateIrNodeId,
        target: Option<ConstructionOutput>,
        source: Box<RetainedTemplateOperand>,
    ) {
        self.0.borrow_mut().push_back(PendingDeclaration::Default {
            slot,
            target,
            source,
        });
    }

    pub(in crate::compiler_frontend::ast::templates) fn has_pending(&self) -> bool {
        !self.0.borrow().is_empty()
    }

    pub(in crate::compiler_frontend::ast::templates) fn complete(
        &self,
        output: Option<ConstructionOutput>,
        services: &mut DeferredExpressionServices<'_, '_>,
    ) -> PendingDeclarationResult<()> {
        // Never borrow the queue while an operand can suspend the parser.
        while let Some(mut declaration) = {
            let mut queue = self.0.borrow_mut();
            queue.pop_front()
        } {
            if let Err(error) = declaration.complete(output, services) {
                if matches!(error, TemplateError::DirectiveOperand(_)) {
                    self.0.borrow_mut().push_front(declaration);
                }
                return Err(error);
            }
            if let PendingDeclaration::Child(node, child) = declaration {
                child.finish(node, services)?;
            }
        }
        Ok(())
    }
}

/// Completes a construction's own queue once its receiver is known. A head
/// that lends its declarations to an enclosing operand completes them there.
pub(crate) fn complete_pending_declarations(
    build: &TemplateBuildState,
    construction: &TemplateConstructionContext,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> PendingDeclarationResult<()> {
    let output = construction
        .output()
        .filter(|_| construction.head_declarations.is_none());
    if let Some(pending) = &construction.pending_declarations
        && (output.is_some() || build.unbound_named_insert)
    {
        pending.complete(
            output.filter(|_| !construction.is_slot_insert_head),
            services,
        )?;
    }
    Ok(())
}
