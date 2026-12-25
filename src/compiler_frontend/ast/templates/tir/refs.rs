//! Durable module-local TIR references.
//!
//! WHAT: stores the root, phase, and value-carried context needed to resolve a
//! template value inside one module-scoped [`TemplateIrStore`].
//! WHY: every TIR reference is local to the AST module that owns its store, so
//! no store qualification is needed to resolve it.

pub(crate) use super::ids::TemplateIrId;
use super::overlays::TemplateViewContext;
use super::view::TemplateTirPhase;

/// Durable reference to a finalized parser-emitted TIR root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TemplateTirReference {
    pub(crate) root: TemplateIrId,
    pub(crate) phase: TemplateTirPhase,
    pub(crate) context: TemplateViewContext,
}

/// Module-local identity for a child-template occurrence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TemplateTirChildReference {
    pub(crate) root: TemplateIrId,
    pub(crate) phase: TemplateTirPhase,
    pub(crate) context: TemplateViewContext,
}

impl TemplateTirChildReference {
    pub(crate) fn new(
        root: TemplateIrId,
        phase: TemplateTirPhase,
        context: TemplateViewContext,
    ) -> Self {
        Self {
            root,
            phase,
            context,
        }
    }

    pub(crate) fn with_root(self, root: TemplateIrId) -> Self {
        Self { root, ..self }
    }

    pub(crate) fn with_context(self, context: TemplateViewContext) -> Self {
        Self { context, ..self }
    }

    /// Derives the child reference of a completed application of this receiver.
    ///
    /// The derived root keeps the receiver's formatted text, so it keeps the phase which records
    /// that. Falling back to `Composed` would make the enclosing template format the wrapper's
    /// finished output again.
    ///
    /// Slot resolution belongs to the application that consumed it, not to the derived wrapper
    /// root. A parsed wrapper cannot authorise structural overlays merely because composition
    /// advances the derived root to at least `Composed`. Expression overlays also remain owned by the
    /// surrounding structural view rather than becoming wrapper authority.
    pub(crate) fn composed(self, derived_root: TemplateIrId) -> Self {
        Self::new(
            derived_root,
            self.phase.max(TemplateTirPhase::Composed),
            TemplateViewContext::default(),
        )
    }
}
