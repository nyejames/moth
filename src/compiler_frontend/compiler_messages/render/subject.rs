//! One diagnostic as the render boundary reads it.
//!
//! WHAT: answers the questions every renderer asks of a diagnostic (severity, descriptor, primary
//! position, resolved labels and payload) from one frozen report view.
//! WHY: the terminal, terse and dev-server renderers read every record through this seam, so they
//! share one reading of each record.

use super::context::{
    DiagnosticPrimaryPosition, DiagnosticRenderContext, ResolvedDiagnosticLabel,
    compact_label_message_text, resolved_label_fact,
};
use super::payload::RenderedPayload;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::DUPLICATE_DECLARATION;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateStructureCode, InvalidTemplateStructureView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::{DiagnosticDescriptor, DiagnosticSeverity};
use std::path::Path;

/// One diagnostic prepared for a render entry.
///
/// WHAT: wraps the frozen view of one record. Every read in the same render entry goes through
/// this value, so severity, descriptor, position, labels and payload all come from one record.
/// WHY: each renderer reads the record the same way; no read bypasses the frozen view.
pub(crate) struct DiagnosticSubject<'a> {
    view: DiagnosticView<'a>,
}

impl<'a> DiagnosticSubject<'a> {
    /// Wraps the view of one record from a frozen report.
    pub(crate) fn new(view: DiagnosticView<'a>) -> Self {
        Self { view }
    }

    pub(crate) fn severity(&self) -> DiagnosticSeverity {
        self.view.severity()
    }

    pub(crate) fn descriptor(&self) -> DiagnosticDescriptor {
        self.view.family().descriptor()
    }

    pub(crate) fn title(&self) -> &'static str {
        // Both const statement loops and templates use these step diagnostics.
        match self.view.family_view::<InvalidTemplateStructureView>() {
            Some(InvalidTemplateStructureView {
                reason:
                    InvalidTemplateStructureCode::TemplateLoopStepIsZero
                    | InvalidTemplateStructureCode::TemplateLoopStepNoProgress,
                ..
            }) => "Invalid compile-time loop step",
            _ => self.descriptor().title,
        }
    }

    /// The primary source position, resolved through the primary site's identity handle.
    pub(crate) fn primary_position<'r>(
        &'r self,
        context: DiagnosticRenderContext<'r>,
    ) -> Option<DiagnosticPrimaryPosition<'r>> {
        context.site_position(self.view.primary_site())
    }

    /// The message attached to the primary span, rendered for a caret line.
    pub(crate) fn primary_label_text(
        &self,
        context: DiagnosticRenderContext<'_>,
    ) -> Option<String> {
        compact_label_message_text(
            self.view.primary_label_message()?,
            self.view.types(),
            context,
        )
    }

    /// The secondary labels that have a resolvable span or a message, in declaration order.
    pub(crate) fn resolved_labels(
        &self,
        context: DiagnosticRenderContext<'_>,
        root: &Path,
        primary_position: Option<&DiagnosticPrimaryPosition<'_>>,
    ) -> Vec<ResolvedDiagnosticLabel> {
        let types = self.view.types();
        let primary_site = self.view.primary_site();
        self.view
            .durable_labels()
            .filter_map(|label| {
                let position = context.site_position(label.site);
                // File-wide reservation can select a declaration authored after the rejected name.
                // Both sites must belong to the same source in this report before their offsets
                // establish that order.
                let message = if matches!(label.message, DurableLabelMessage::PreviousDeclaration)
                    && self.descriptor().code == DUPLICATE_DECLARATION.descriptor().code
                    && let (SiteRef::Local(primary), SiteRef::Local(related)) =
                        (primary_site, label.site)
                    && primary.source() == related.source()
                    && let (Some(primary_position), Some(related_position)) =
                        (primary_position, position.as_ref())
                    && primary_position.byte_range.start < related_position.byte_range.start
                {
                    Some("conflicting declaration here".to_owned())
                } else {
                    compact_label_message_text(label.message, types, context)
                };
                resolved_label_fact(label.spanned, position, message, root, primary_position)
            })
            .collect()
    }

    /// The primary message and guidance. The record's family row renders them.
    pub(crate) fn payload(&self, context: DiagnosticRenderContext<'_>) -> RenderedPayload {
        let render = self
            .view
            .family()
            .render
            .expect("matched family rows declare a renderer");
        render(&self.view, context)
    }
}
