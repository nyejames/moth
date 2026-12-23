//! Renderer for documentation-comment diagnostics.
//!
//! WHAT: turns each typed reason into its message and guidance.
//! WHY: parsing and folding emit typed facts, and only this renderer owns their prose.

use super::payload::RenderedPayload;
use crate::compiler_frontend::compiler_messages::InvalidDocumentationReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::documentation::InvalidDocumentationView;
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;

/// Renders one documentation comment that is not accepted where it was written.
pub(crate) fn render_invalid_documentation(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidDocumentationView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let (message, guidance) = match view.reason {
        InvalidDocumentationReason::NoTarget => (
            "This documentation has no declaration to describe.",
            "Put it directly above a declaration with no blank line between them. Write `-- [` for an ordinary comment.",
        ),
        InvalidDocumentationReason::UnsuitableTarget => (
            "Documentation cannot describe this item.",
            "It describes a function, type, trait, constant or local declaration, or the whole file when it comes first and a blank line follows it. Write `-- [` for an ordinary comment.",
        ),
        InvalidDocumentationReason::Repeated => (
            "This documentation follows another comment for the same item.",
            "Join the two comments into one `--[...]`.",
        ),
        InvalidDocumentationReason::RepeatedForFile => (
            "This file already has documentation.",
            "Join the two comments into one `--[...]`, or remove the blank line after this one to document the declaration below it.",
        ),
        InvalidDocumentationReason::CodeAfterCloser => (
            "Code cannot follow documentation on the same line.",
            "Start the code on the next line. Only an ordinary comment may follow the closing `]`.",
        ),
        InvalidDocumentationReason::NotFinalText => (
            "Documentation must be text that is complete during compilation.",
            "Use text and compile-time values. Runtime values, unfilled slots and file links have no final text here.",
        ),
    };
    RenderedPayload {
        message: message.to_owned(),
        guidance: vec![guidance.to_owned()],
    }
}
