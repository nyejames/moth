//! Projects shared annotation issues into the existing JavaScript diagnostic contract.

use super::parsed_js_module::{JsDiagnosticKind, JsParserDiagnostic, JsSourceSpan};
use crate::projects::html_project::annotation_signature::{
    AnnotationNameError, SignatureDiagnostic, SignatureDiagnosticKind,
};

impl From<AnnotationNameError> for JsDiagnosticKind {
    fn from(error: AnnotationNameError) -> Self {
        match error {
            AnnotationNameError::Naming { name, expected } => {
                Self::InvalidMothName { name, expected }
            }
            AnnotationNameError::Reserved { name, reserved_by } => {
                Self::ReservedMothName { name, reserved_by }
            }
        }
    }
}

impl From<SignatureDiagnostic> for JsParserDiagnostic {
    fn from(diagnostic: SignatureDiagnostic) -> Self {
        use JsDiagnosticKind::{
            InvalidReceiverParameter, UnsupportedParameterPattern, UnsupportedTypeSyntax,
        };

        let span = JsSourceSpan::range(diagnostic.range.start, diagnostic.range.end);
        let (kind, message) = match diagnostic.kind {
            SignatureDiagnosticKind::Name(error) => (error.into(), ""),
            SignatureDiagnosticKind::MissingHeadOpen => {
                (UnsupportedTypeSyntax, "Signature head must open with `{`.")
            }
            SignatureDiagnosticKind::MissingHeadClose => (
                UnsupportedTypeSyntax,
                "Expected `}` to close the signature head.",
            ),
            SignatureDiagnosticKind::TrailingSyntax => (
                UnsupportedTypeSyntax,
                "Unsupported trailing syntax in Moth JS module signature.",
            ),
            SignatureDiagnosticKind::MissingParameterSeparator => (
                UnsupportedTypeSyntax,
                "Parameters in a signature must be separated by commas.",
            ),
            SignatureDiagnosticKind::RestParameter => (
                UnsupportedParameterPattern,
                "Rest parameters are not supported in Moth JS module signatures.",
            ),
            SignatureDiagnosticKind::DestructuringParameter => (
                UnsupportedParameterPattern,
                "Destructuring parameters are not supported in Moth JS module signatures.",
            ),
            SignatureDiagnosticKind::MissingParameterName => (
                UnsupportedTypeSyntax,
                "Expected a parameter name in the signature head.",
            ),
            SignatureDiagnosticKind::OptionalParameter => (
                UnsupportedParameterPattern,
                "Optional parameters are not supported in Moth JS module signatures.",
            ),
            SignatureDiagnosticKind::MissingParameterType => (
                UnsupportedTypeSyntax,
                "Missing type annotation in signature parameter.",
            ),
            SignatureDiagnosticKind::ReceiverNotFirst => (
                InvalidReceiverParameter,
                "Receiver parameter `this` must be the first parameter in a Moth JS module signature.",
            ),
            SignatureDiagnosticKind::DuplicateReceiver => (
                InvalidReceiverParameter,
                "Receiver parameter `this` may appear at most once in a Moth JS module signature.",
            ),
            SignatureDiagnosticKind::CollectionType => (
                UnsupportedTypeSyntax,
                "Collection types are not supported in Moth JS module signatures yet.",
            ),
            SignatureDiagnosticKind::CallbackType => (
                UnsupportedTypeSyntax,
                "Callback types are not supported in Moth JS module signatures.",
            ),
            SignatureDiagnosticKind::MissingTypeCloser(missing) => {
                return Self {
                    kind: UnsupportedTypeSyntax,
                    span,
                    message: format!("Expected `{missing}` to close the type annotation."),
                };
            }
            SignatureDiagnosticKind::OptionalType => (
                UnsupportedTypeSyntax,
                "Option types are not supported in Moth JS module signatures yet.",
            ),
            SignatureDiagnosticKind::VoidReturn => (
                JsDiagnosticKind::VoidReturn,
                "Void/None/Unit return spellings are not supported. Omit `->` for no success return.",
            ),
            SignatureDiagnosticKind::ErrorReturnNotFinal => (
                UnsupportedTypeSyntax,
                "`Error!` must be the final return slot.",
            ),
            SignatureDiagnosticKind::MultiSuccessReturn => (
                JsDiagnosticKind::MultiSuccessReturn,
                "Multi-success returns are not supported in Moth JS module signatures yet.",
            ),
            SignatureDiagnosticKind::UnexpectedReturnSyntax => (
                UnsupportedTypeSyntax,
                "Unexpected syntax in the signature result list.",
            ),
            SignatureDiagnosticKind::MissingReturnType => {
                (UnsupportedTypeSyntax, "Expected a return type after `->`.")
            }
            SignatureDiagnosticKind::MixedNeverReturnContract => (
                JsDiagnosticKind::MixedNeverReturnContract,
                "`-> !` is a whole return contract and cannot be combined with success returns, `Error!` or return aliases.",
            ),
        };
        Self {
            kind,
            span,
            message: message.to_owned(),
        }
    }
}
