//! Family row for documentation-comment diagnostics.
//!
//! WHAT: the stable code, reason fact, label, view and constructor for a misused `--[...]`.
//! WHY: attachment, placement and folding reject documentation at different stages but report it
//!      in one family.

use super::super::schema::DiagnosticCategory;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::facts::{UnitFact, unit_code};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelMessageCode;
use crate::compiler_frontend::compiler_messages::diagnostics::schema::{
    FamilyRow, diagnostic_family,
};
use crate::compiler_frontend::compiler_messages::render::render_invalid_documentation;
use crate::compiler_frontend::compiler_messages::{DiagnosticSeverity, InvalidDocumentationReason};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;

unit_code! {
    impl InvalidDocumentationReason {
        NoTarget = 1,
        UnsuitableTarget = 2,
        Repeated = 3,
        RepeatedForFile = 4,
        CodeAfterCloser = 5,
        NotFinalText = 6,
    }
}

diagnostic_family! {
    INVALID_DOCUMENTATION {
        internal: 3094,
        stable: "MOTH-RULE-0094",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid documentation comment",
        facts: [reason: UnitFact<InvalidDocumentationReason>],
        labels: [LabelMessageCode::EARLIER_DOCUMENTATION],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidDocumentationView,
        render: render_invalid_documentation,
    }
}

/// Builds one rejected documentation comment. A repeat adds the earlier comment as a label.
pub(crate) fn invalid_documentation(
    reason: InvalidDocumentationReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&INVALID_DOCUMENTATION, span, |cursor| {
        cursor.push::<UnitFact<InvalidDocumentationReason>>(&reason)
    })
}

/// Rejects documentation that stands inside another construct.
///
/// WHAT: returns the unsuitable-target draft when `found` is the `--` of a `--[...]`.
/// WHY: documentation is never part of another construct, so an owner's own error would blame the
///      wrong token. This is the one placement policy. Constructors that receive the found token
///      apply it for every parser that calls them. An owner whose diagnostic has no found token
///      applies it before building that diagnostic.
pub(crate) fn misplaced_documentation(
    found: TokenTag,
    span: Option<SourceSpan>,
) -> Option<DiagnosticDraft> {
    (found == TokenTag::DOC_COMMENT)
        .then(|| invalid_documentation(InvalidDocumentationReason::UnsuitableTarget, span))
}

pub(in crate::compiler_frontend::compiler_messages::diagnostics) const FAMILIES: &[FamilyRow] =
    &[INVALID_DOCUMENTATION];
