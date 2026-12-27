//! Attach member declaration sites in their original source domains.

use crate::compiler_frontend::ast::{ReceiverMethodCatalog, ReceiverMethodEntry};
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::datatypes::definitions::FieldDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;

pub(super) enum MethodLabelSite {
    Declaration,
    Receiver,
}

pub(super) fn with_method_label(
    diagnostic: DiagnosticDraft,
    method: &ReceiverMethodEntry,
    receivers: &ReceiverMethodCatalog,
    site: MethodLabelSite,
) -> DiagnosticDraft {
    let message = Some(LabelDraftMessage::ReceiverMethodSite);
    if let Some((span, owner)) = receivers.imported_method_site(method.function_path) {
        let index = diagnostic.label_count();
        return diagnostic
            .with_label(Some(span), message)
            .with_label_frozen_identity_handle(index, owner);
    }

    if method.imported_origin.is_some() {
        return diagnostic;
    }
    let span = match site {
        MethodLabelSite::Declaration => method.declaration_span,
        MethodLabelSite::Receiver => method
            .signature
            .parameters
            .first()
            .and_then(|parameter| parameter.binding_span)
            .or(method.declaration_span),
    };
    if let Some(span) = span {
        return diagnostic.with_label(Some(span), message);
    }
    diagnostic
}

pub(super) fn with_field_label(
    diagnostic: DiagnosticDraft,
    field: &FieldDefinition,
    types: &TypeEnvironment,
) -> DiagnosticDraft {
    let message = Some(LabelDraftMessage::CommonFieldSite);
    if let Some((span, owner)) = types.imported_field_site(field.name) {
        let index = diagnostic.label_count();
        return diagnostic
            .with_label(Some(*span), message)
            .with_label_frozen_identity_handle(index, owner.clone());
    }
    if let Some(span) = field.span {
        return diagnostic.with_label(Some(span), message);
    }
    diagnostic
}
