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

    /// Converts a completed slot application into its exact composed child reference.
    ///
    /// Slot resolution belongs to the application that consumed it, not to the derived wrapper
    /// root. A parsed wrapper cannot authorise structural overlays merely because composition
    /// advances the derived root to `Composed`. Expression overlays also remain owned by the
    /// surrounding structural view rather than becoming wrapper authority.
    pub(crate) fn composed(derived_root: TemplateIrId) -> Self {
        Self::new(
            derived_root,
            TemplateTirPhase::Composed,
            TemplateViewContext::default(),
        )
    }
}
