//! Family rows for execution-constraint diagnostics.
//!
//! WHAT: the stable codes, typed facts, labels, views and constructors for a misused `must NAME`
//!       and for a boundary that fails a required constraint.
//! WHY: parsing owns where a constraint may be written and verification owns the guarantee
//!      verdict, so each keeps its own reason enum in one constraint group.

use super::super::schema::DiagnosticCategory;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::facts::{
    OptStringFact, StringFact, UnitFact, unit_code,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::{
    LabelDraftMessage, LabelMessageCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::schema::{
    FamilyRow, diagnostic_family,
};
use crate::compiler_frontend::compiler_messages::render::{
    render_invalid_constraint_use, render_invalid_source_constraint,
    render_missing_bound_method_guarantee,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticSeverity, InvalidConstraintUseReason, InvalidSourceConstraintReason,
};
use crate::compiler_frontend::execution_constraints::{
    ConstraintOrigin, ConstraintSite, ExecutionConstraint,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringId;

unit_code! {
    impl ExecutionConstraint {
        NotUseFastMath = 1,
        NotFail = 2,
        NotSuspend = 3,
    }
}

unit_code! {
    impl InvalidSourceConstraintReason {
        FastOperation = 1,
        FastRangeGuard = 2,
        FastWriteBack = 3,
        UnknownFastEvidence = 4,
        UnavailableCalleeFastEvidence = 5,
        FastEvidenceBeyondWitnessBound = 6,
        FastEvidenceRecursiveCycle = 25,
        TrapOverflow = 7,
        TrapDivision = 8,
        TrapDivideByZero = 27,
        TrapExponent = 9,
        TrapFloatNonFinite = 10,
        TrapFloatDivision = 11,
        TrapRangeGuard = 12,
        TrapWriteBack = 13,
        TrapAssertion = 14,
        TrapFloatValidation = 15,
        TrapConversion = 16,
        UnknownTrapEvidence = 18,
        UnavailableCalleeTrapEvidence = 19,
        TrapEvidenceBeyondWitnessBound = 20,
        TrapEvidenceRecursiveCycle = 26,
        EscapingError = 21,
        UnknownSuspension = 28,
        SuspendingCallee = 29,
        SuspensionBeyondWitnessBound = 30,
        SuspensionRecursiveCycle = 31,
        CallbackMayFail = 32,
        CallbackMayUseFastMath = 33,
    }
}

unit_code! {
    impl InvalidConstraintUseReason {
        NameExpected = 1,
        UnknownConstraint = 2,
        Duplicate = 3,
        AfterParameters = 4,
        NotOnOwnLine = 5,
        Dangling = 6,
        WrongTarget = 7,
        BelongsInHead = 8,
        CompileTimeTarget = 9,
        SuspensionOnStatement = 10,
        NameUsedAsType = 11,
        NameUsedAsValue = 12,
        NameUsedAsTrait = 13,
        AfterRequirement = 14,
        TraitWithoutRequirement = 15,
        TraitField = 16,
    }
}

diagnostic_family! {
    INVALID_CONSTRAINT_USE {
        internal: 3093,
        stable: "MOTH-RULE-0093",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid constraint use",
        facts: [
            reason: UnitFact<InvalidConstraintUseReason>,
            constraint_name: OptStringFact,
        ],
        labels: [LabelMessageCode::EARLIER_CONSTRAINT],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidConstraintUseView,
        render: render_invalid_constraint_use,
    }
}

diagnostic_family! {
    INVALID_SOURCE_CONSTRAINT {
        internal: 3091,
        stable: "MOTH-RULE-0091",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Source constraint not satisfied",
        facts: [
            reason: UnitFact<InvalidSourceConstraintReason>,
            callee: OptStringFact,
            conforming_method: OptStringFact,
        ],
        labels: [
            LabelMessageCode::REQUIRED_CONSTRAINT,
            LabelMessageCode::CONFORMANCE_CONSTRAINT,
            LabelMessageCode::TRAIT_CONSTRAINT,
            LabelMessageCode::CONSTRAINT_DEMAND,
            LabelMessageCode::RECEIVER_METHOD_SITE,
            LabelMessageCode::CLOSURE_CONSTRAINT,
            LabelMessageCode::CALLBACK_CONSTRAINT,
            LabelMessageCode::CONSTRAINT_EVIDENCE,
            LabelMessageCode::CONSTRAINT_CALL_HOP,
        ],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidSourceConstraintView,
        render: render_invalid_source_constraint,
    }
}

/// Builds one misused constraint diagnostic.
///
/// WHAT: `constraint_name` is the authored spelling, absent only when no name follows `must`.
pub(crate) fn invalid_constraint_use(
    reason: InvalidConstraintUseReason,
    constraint_name: Option<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&INVALID_CONSTRAINT_USE, span, |cursor| {
        cursor.push::<UnitFact<InvalidConstraintUseReason>>(&reason)?;
        cursor.push::<OptStringFact>(&constraint_name)?;
        Ok(())
    })
}

/// Builds one failed source-constraint diagnostic.
///
/// WHAT: the reason, optional unavailable callee name, the name of the method that failed, the
///       site that requires the constraint, offending operation span and the bounded call-hop
///       spans in witness order. The method name is kept only when a conformance requires the
///       guarantee, including one that the method's head states as well.
/// WHY: verification proves the reason and locations; rendering owns only the prose. Hop labels
///       keep one note per rendered call site without a second data channel, and the primary label
///       says whether the boundary or a conformance requires the guarantee.
pub(crate) fn invalid_source_constraint(
    reason: InvalidSourceConstraintReason,
    callee: Option<StringId>,
    function: Option<StringId>,
    site: ConstraintSite,
    evidence_span: Option<SourceSpan>,
    hop_spans: &[Option<SourceSpan>],
) -> DiagnosticDraft {
    let (primary_label, conforming_method) = match site.origin {
        ConstraintOrigin::Authored => (LabelDraftMessage::RequiredConstraint, None),
        ConstraintOrigin::AuthoredAndRequired { .. } => {
            (LabelDraftMessage::RequiredConstraint, function)
        }
        ConstraintOrigin::Conformance { .. } => {
            (LabelDraftMessage::ConformanceConstraint, function)
        }
        ConstraintOrigin::Closure { .. } => (LabelDraftMessage::ClosureConstraint, None),
    };
    let draft =
        DiagnosticDraft::with_facts(&INVALID_SOURCE_CONSTRAINT, Some(site.span), |cursor| {
            cursor.push::<UnitFact<InvalidSourceConstraintReason>>(&reason)?;
            cursor.push::<OptStringFact>(&callee)?;
            cursor.push::<OptStringFact>(&conforming_method)?;
            Ok(())
        })
        .with_primary_label(primary_label);

    let draft = hop_spans.iter().fold(draft, |draft, span| {
        draft.with_label(*span, Some(LabelDraftMessage::ConstraintCallHop))
    });

    if evidence_span.is_some() {
        draft.with_label(evidence_span, Some(LabelDraftMessage::ConstraintEvidence))
    } else {
        draft
    }
}

diagnostic_family! {
    MISSING_BOUND_METHOD_GUARANTEE {
        internal: 3096,
        stable: "MOTH-RULE-0096",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Missing generic method guarantee",
        facts: [
            constraint: UnitFact<ExecutionConstraint>,
            trait_name: StringFact,
            method_name: StringFact,
        ],
        labels: [LabelMessageCode::REQUIRED_CONSTRAINT, LabelMessageCode::TRAIT_REQUIREMENT_SITE],
        extra: None,
        ctor: manual,
        view: MissingBoundMethodGuaranteeView,
        render: render_missing_bound_method_guarantee,
    }
}

pub(crate) fn missing_bound_method_guarantee(
    constraint: ExecutionConstraint,
    trait_name: StringId,
    method_name: StringId,
    call_span: Option<SourceSpan>,
    constraint_span: SourceSpan,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&MISSING_BOUND_METHOD_GUARANTEE, call_span, |cursor| {
        cursor.push::<UnitFact<ExecutionConstraint>>(&constraint)?;
        cursor.push::<StringFact>(&trait_name)?;
        cursor.push::<StringFact>(&method_name)?;
        Ok(())
    })
    .with_label(
        Some(constraint_span),
        Some(LabelDraftMessage::RequiredConstraint),
    )
}

pub(in crate::compiler_frontend::compiler_messages::diagnostics) const FAMILIES: &[FamilyRow] = &[
    INVALID_CONSTRAINT_USE,
    INVALID_SOURCE_CONSTRAINT,
    MISSING_BOUND_METHOD_GUARANTEE,
];
