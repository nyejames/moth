//! Family rows for template diagnostics.
//!
//! WHAT: compact rows, constructors, typed views, and renderers for template diagnostics.
//! WHY: each template diagnostic has one family whose schema owns its facts, labels, and stable code.

use super::super::schema::DiagnosticCategory;
use crate::builder_surface::SourceFileKind;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::facts::{
    FactCapacityError, FactCodec, IdRemap, OptCharFact, OptCountFact, OptStringFact, OptTypeFact,
    StringFact, UnitCode, UnitFact, unit_code,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::{
    LabelDraftMessage, LabelMessageCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::schema::{
    FamilyRow, diagnostic_family,
};
use crate::compiler_frontend::compiler_messages::render::{
    render_invalid_template_directive, render_invalid_template_slot,
    render_invalid_template_structure, render_malformed_css_template,
    render_malformed_html_template, render_unescaped_implicit_template_close,
    render_unknown_directive,
};
use crate::compiler_frontend::compiler_messages::{
    CssTemplateWarning, DiagnosticSeverity, HtmlTemplateWarning, InvalidExportRouteReason,
    InvalidTemplateDirectiveReason, InvalidTemplateSlotReason, InvalidTemplateStructureReason,
    MalformedTemplateReason, OrderedConstructionRestriction, RedundantTemplateBodyRepair,
    RetiredTemplateDirective, SlotLoopOperation, StoredTemplateHeadConflict,
    TemplateHeadConflictOwner, TemplateHeadConflictReason, TemplateHeadItemKind,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::{SourceSpan, SourceSpanCover};
use crate::compiler_frontend::style_directives::DirectiveOccurrence;
use crate::compiler_frontend::symbols::string_interning::StringId;

unit_code! {
    impl DirectiveOccurrence {
        TemplateHead = 1,
        Source = 2,
    }
}

unit_code! {
    impl SourceFileKind {
        Moth = 1,
        MothTemplate = 2,
        PlainMarkdown = 3,
    }
}

unit_code! {
    impl InvalidTemplateSlotReason {
        InsertOutsideParentSlot = 1,
        ExtraLooseContentWithoutDefaultSlot = 2,
        LooseContentWithoutDefaultSlot = 3,
        InsertCannotTargetDefaultSlot = 4,
        InsertTargetsUnknownNamedSlot = 5,
        InsertTargetsUnknownPositionalSlot = 6,
        SlotDefinitionOutsideTemplateBody = 7,
        NamedInsertOutsideParentSlot = 8,
        ArgumentTypeMismatch = 12,
        ConflictingReceivingTypes = 13,
        ReceiverOutputMismatch = 15,
        TextCollectionArgumentMismatch = 16,
        ImportedInsertNonTextOperand = 17,
        ConflictingSlotModes = 18,
        DuplicateValueDefault = 19,
        MissingValue = 20,
        DuplicateValue = 21,
        ValueBodyNotOneExpression = 22,
        ControlledValue = 23,
        OptionalBodyReadsSlot = 24,
        ValueNeedsWholeArgument = 25,
    }
}

unit_code! {
    pub(crate) enum InvalidTemplateDirectiveCode {
        UnknownDirective = 1,
        MissingArgument = 2,
        InvalidArgument = 3,
        DirectiveNotAllowedHere = 4,
        UnexpectedArguments = 5,
        InvalidSlotTarget = 7,
        InvalidInsertTarget = 8,
        InvalidSlotDefault = 10,
        WrongContext = 11,
        DuplicateModifier = 12,
        DanglingModifier = 13,
        WrongTarget = 14,
        MissingSeparator = 15,
        CompileTimeFunctionTarget = 16,
        InvalidSuppliedTarget = 17,
        InvalidSuppliedDefault = 18,
        MissingSuppliedBody = 19,
        InvalidExportRouteOperand = 20,
        InvalidExportRoutePublicRoot = 21,
        InvalidExportRouteCurrentDirectorySegment = 22,
        InvalidExportRouteParentDirectorySegment = 23,
        InvalidExportRouteExtensionSegment = 24,
        MissingDirectiveBody = 25,
        MissingFormatterBody = 26,
        MissingEntryFormatterBody = 28,
        InvalidTypedSlotDefault = 29,
        RetiredSlotDirective = 31,
        RetiredSuppliedDirective = 32,
        RetiredInDirective = 33,
        PipedSlotKey = 34,
        PipedInsertKey = 35,
        PipedGuardKey = 36,
        PipedLoopSlotKey = 37,
        RetiredBeforeDirective = 38,
        RetiredAfterDirective = 39,
        RetiredFreshDirective = 40,
        MissingAppliedFormatterBody = 41,
        MissingInsertOperand = 42,
        WholeInsertNotAlone = 43,
        UnconstrainedStoredInsertOperand = 44,
        MissingSlotType = 45,
        PredicateTypeWithoutTest = 46,
        InvalidPredicateTest = 47,
        MutablePredicateCapture = 48,
        PredicateNeedsOptionalType = 49,
        PredicateNeedsBoolType = 50,
    }
}

impl InvalidTemplateDirectiveCode {
    pub(crate) fn of(reason: &InvalidTemplateDirectiveReason) -> Self {
        Self::split(*reason).0
    }

    pub(crate) fn split(reason: InvalidTemplateDirectiveReason) -> (Self, Option<StringId>) {
        match reason {
            InvalidTemplateDirectiveReason::UnknownDirective => (Self::UnknownDirective, None),
            InvalidTemplateDirectiveReason::MissingArgument => (Self::MissingArgument, None),
            InvalidTemplateDirectiveReason::RetiredDirective { directive } => {
                let code = match directive {
                    RetiredTemplateDirective::Slot => Self::RetiredSlotDirective,
                    RetiredTemplateDirective::Supplied => Self::RetiredSuppliedDirective,
                    RetiredTemplateDirective::In => Self::RetiredInDirective,
                    RetiredTemplateDirective::Before => Self::RetiredBeforeDirective,
                    RetiredTemplateDirective::After => Self::RetiredAfterDirective,
                    RetiredTemplateDirective::Fresh => Self::RetiredFreshDirective,
                };
                (code, None)
            }
            InvalidTemplateDirectiveReason::PipedSlotKey => (Self::PipedSlotKey, None),
            InvalidTemplateDirectiveReason::PipedInsertKey => (Self::PipedInsertKey, None),
            InvalidTemplateDirectiveReason::PipedGuardKey => (Self::PipedGuardKey, None),
            InvalidTemplateDirectiveReason::PipedLoopSlotKey => (Self::PipedLoopSlotKey, None),
            InvalidTemplateDirectiveReason::InvalidArgument { detail } => {
                (Self::InvalidArgument, detail)
            }
            InvalidTemplateDirectiveReason::DirectiveNotAllowedHere => {
                (Self::DirectiveNotAllowedHere, None)
            }
            InvalidTemplateDirectiveReason::UnexpectedArguments => {
                (Self::UnexpectedArguments, None)
            }
            InvalidTemplateDirectiveReason::InvalidExportRouteOperand => {
                (Self::InvalidExportRouteOperand, None)
            }
            InvalidTemplateDirectiveReason::InvalidExportRoute { reason } => match reason {
                InvalidExportRouteReason::PublicRoot => (Self::InvalidExportRoutePublicRoot, None),
                InvalidExportRouteReason::CurrentDirectorySegment => {
                    (Self::InvalidExportRouteCurrentDirectorySegment, None)
                }
                InvalidExportRouteReason::ParentDirectorySegment => {
                    (Self::InvalidExportRouteParentDirectorySegment, None)
                }
                InvalidExportRouteReason::ExtensionSegment => {
                    (Self::InvalidExportRouteExtensionSegment, None)
                }
            },
            InvalidTemplateDirectiveReason::InvalidSlotTarget => (Self::InvalidSlotTarget, None),
            InvalidTemplateDirectiveReason::InvalidSlotDefault => (Self::InvalidSlotDefault, None),
            InvalidTemplateDirectiveReason::InvalidTypedSlotDefault => {
                (Self::InvalidTypedSlotDefault, None)
            }
            InvalidTemplateDirectiveReason::InvalidSuppliedTarget => {
                (Self::InvalidSuppliedTarget, None)
            }
            InvalidTemplateDirectiveReason::InvalidSuppliedDefault => {
                (Self::InvalidSuppliedDefault, None)
            }
            InvalidTemplateDirectiveReason::MissingSuppliedBody => {
                (Self::MissingSuppliedBody, None)
            }
            InvalidTemplateDirectiveReason::MissingDirectiveBody => {
                (Self::MissingDirectiveBody, None)
            }
            InvalidTemplateDirectiveReason::MissingInsertOperand => {
                (Self::MissingInsertOperand, None)
            }
            InvalidTemplateDirectiveReason::WholeInsertNotAlone => {
                (Self::WholeInsertNotAlone, None)
            }
            InvalidTemplateDirectiveReason::MissingSlotType => (Self::MissingSlotType, None),
            InvalidTemplateDirectiveReason::PredicateTypeWithoutTest => {
                (Self::PredicateTypeWithoutTest, None)
            }
            InvalidTemplateDirectiveReason::InvalidPredicateTest => {
                (Self::InvalidPredicateTest, None)
            }
            InvalidTemplateDirectiveReason::MutablePredicateCapture => {
                (Self::MutablePredicateCapture, None)
            }
            InvalidTemplateDirectiveReason::PredicateNeedsOptionalType => {
                (Self::PredicateNeedsOptionalType, None)
            }
            InvalidTemplateDirectiveReason::PredicateNeedsBoolType => {
                (Self::PredicateNeedsBoolType, None)
            }
            InvalidTemplateDirectiveReason::UnconstrainedStoredInsertOperand => {
                (Self::UnconstrainedStoredInsertOperand, None)
            }
            InvalidTemplateDirectiveReason::MissingFormatterBody => {
                (Self::MissingFormatterBody, None)
            }
            InvalidTemplateDirectiveReason::MissingEntryFormatterBody => {
                (Self::MissingEntryFormatterBody, None)
            }
            InvalidTemplateDirectiveReason::MissingAppliedFormatterBody => {
                (Self::MissingAppliedFormatterBody, None)
            }
            InvalidTemplateDirectiveReason::InvalidInsertTarget => {
                (Self::InvalidInsertTarget, None)
            }
            InvalidTemplateDirectiveReason::WrongContext => (Self::WrongContext, None),
            InvalidTemplateDirectiveReason::DuplicateModifier => (Self::DuplicateModifier, None),
            InvalidTemplateDirectiveReason::DanglingModifier => (Self::DanglingModifier, None),
            InvalidTemplateDirectiveReason::WrongTarget => (Self::WrongTarget, None),
            InvalidTemplateDirectiveReason::CompileTimeFunctionTarget => {
                (Self::CompileTimeFunctionTarget, None)
            }
            InvalidTemplateDirectiveReason::MissingSeparator => (Self::MissingSeparator, None),
        }
    }

    pub(crate) fn to_reason(self, detail: Option<StringId>) -> InvalidTemplateDirectiveReason {
        match self {
            Self::UnknownDirective => InvalidTemplateDirectiveReason::UnknownDirective,
            Self::MissingArgument => InvalidTemplateDirectiveReason::MissingArgument,
            Self::RetiredSlotDirective => InvalidTemplateDirectiveReason::RetiredDirective {
                directive: RetiredTemplateDirective::Slot,
            },
            Self::RetiredSuppliedDirective => InvalidTemplateDirectiveReason::RetiredDirective {
                directive: RetiredTemplateDirective::Supplied,
            },
            Self::RetiredInDirective => InvalidTemplateDirectiveReason::RetiredDirective {
                directive: RetiredTemplateDirective::In,
            },
            Self::RetiredBeforeDirective => InvalidTemplateDirectiveReason::RetiredDirective {
                directive: RetiredTemplateDirective::Before,
            },
            Self::RetiredAfterDirective => InvalidTemplateDirectiveReason::RetiredDirective {
                directive: RetiredTemplateDirective::After,
            },
            Self::RetiredFreshDirective => InvalidTemplateDirectiveReason::RetiredDirective {
                directive: RetiredTemplateDirective::Fresh,
            },
            Self::PipedSlotKey => InvalidTemplateDirectiveReason::PipedSlotKey,
            Self::PipedInsertKey => InvalidTemplateDirectiveReason::PipedInsertKey,
            Self::PipedGuardKey => InvalidTemplateDirectiveReason::PipedGuardKey,
            Self::PipedLoopSlotKey => InvalidTemplateDirectiveReason::PipedLoopSlotKey,
            Self::InvalidArgument => InvalidTemplateDirectiveReason::InvalidArgument { detail },
            Self::DirectiveNotAllowedHere => {
                InvalidTemplateDirectiveReason::DirectiveNotAllowedHere
            }
            Self::UnexpectedArguments => InvalidTemplateDirectiveReason::UnexpectedArguments,
            Self::InvalidExportRouteOperand => {
                InvalidTemplateDirectiveReason::InvalidExportRouteOperand
            }
            Self::InvalidExportRoutePublicRoot => {
                InvalidTemplateDirectiveReason::InvalidExportRoute {
                    reason: InvalidExportRouteReason::PublicRoot,
                }
            }
            Self::InvalidExportRouteCurrentDirectorySegment => {
                InvalidTemplateDirectiveReason::InvalidExportRoute {
                    reason: InvalidExportRouteReason::CurrentDirectorySegment,
                }
            }
            Self::InvalidExportRouteParentDirectorySegment => {
                InvalidTemplateDirectiveReason::InvalidExportRoute {
                    reason: InvalidExportRouteReason::ParentDirectorySegment,
                }
            }
            Self::InvalidExportRouteExtensionSegment => {
                InvalidTemplateDirectiveReason::InvalidExportRoute {
                    reason: InvalidExportRouteReason::ExtensionSegment,
                }
            }
            Self::InvalidSlotTarget => InvalidTemplateDirectiveReason::InvalidSlotTarget,
            Self::InvalidSlotDefault => InvalidTemplateDirectiveReason::InvalidSlotDefault,
            Self::InvalidTypedSlotDefault => {
                InvalidTemplateDirectiveReason::InvalidTypedSlotDefault
            }
            Self::InvalidSuppliedTarget => InvalidTemplateDirectiveReason::InvalidSuppliedTarget,
            Self::InvalidSuppliedDefault => InvalidTemplateDirectiveReason::InvalidSuppliedDefault,
            Self::MissingSuppliedBody => InvalidTemplateDirectiveReason::MissingSuppliedBody,
            Self::MissingDirectiveBody => InvalidTemplateDirectiveReason::MissingDirectiveBody,
            Self::MissingInsertOperand => InvalidTemplateDirectiveReason::MissingInsertOperand,
            Self::WholeInsertNotAlone => InvalidTemplateDirectiveReason::WholeInsertNotAlone,
            Self::MissingSlotType => InvalidTemplateDirectiveReason::MissingSlotType,
            Self::PredicateTypeWithoutTest => {
                InvalidTemplateDirectiveReason::PredicateTypeWithoutTest
            }
            Self::InvalidPredicateTest => InvalidTemplateDirectiveReason::InvalidPredicateTest,
            Self::MutablePredicateCapture => {
                InvalidTemplateDirectiveReason::MutablePredicateCapture
            }
            Self::PredicateNeedsOptionalType => {
                InvalidTemplateDirectiveReason::PredicateNeedsOptionalType
            }
            Self::PredicateNeedsBoolType => InvalidTemplateDirectiveReason::PredicateNeedsBoolType,
            Self::UnconstrainedStoredInsertOperand => {
                InvalidTemplateDirectiveReason::UnconstrainedStoredInsertOperand
            }
            Self::MissingFormatterBody => InvalidTemplateDirectiveReason::MissingFormatterBody,
            Self::MissingEntryFormatterBody => {
                InvalidTemplateDirectiveReason::MissingEntryFormatterBody
            }
            Self::MissingAppliedFormatterBody => {
                InvalidTemplateDirectiveReason::MissingAppliedFormatterBody
            }
            Self::InvalidInsertTarget => InvalidTemplateDirectiveReason::InvalidInsertTarget,
            Self::WrongContext => InvalidTemplateDirectiveReason::WrongContext,
            Self::DuplicateModifier => InvalidTemplateDirectiveReason::DuplicateModifier,
            Self::DanglingModifier => InvalidTemplateDirectiveReason::DanglingModifier,
            Self::WrongTarget => InvalidTemplateDirectiveReason::WrongTarget,
            Self::CompileTimeFunctionTarget => {
                InvalidTemplateDirectiveReason::CompileTimeFunctionTarget
            }
            Self::MissingSeparator => InvalidTemplateDirectiveReason::MissingSeparator,
        }
    }
}

unit_code! {
    pub(crate) enum CssTemplateWarningCode {
        MismatchedClosingBrace = 1,
        UnexpectedClosingBrace = 2,
        MismatchedClosingParenthesis = 3,
        UnexpectedClosingParenthesis = 4,
        UnclosedDelimiter = 5,
        InlineSelectorBlock = 6,
        MissingSelectorOrAtRulePrelude = 7,
        NestedBlock = 8,
        TopLevelContent = 9,
        MalformedDeclaration = 10,
        InvalidPropertyName = 11,
        MissingDeclarationValue = 12,
    }
}

impl CssTemplateWarningCode {
    pub(crate) fn of(reason: &CssTemplateWarning) -> Self {
        Self::split(*reason).0
    }

    pub(crate) fn split(reason: CssTemplateWarning) -> (Self, Option<char>, Option<StringId>) {
        match reason {
            CssTemplateWarning::MismatchedClosingBrace { expected } => {
                (Self::MismatchedClosingBrace, Some(expected), None)
            }
            CssTemplateWarning::UnexpectedClosingBrace => {
                (Self::UnexpectedClosingBrace, None, None)
            }
            CssTemplateWarning::MismatchedClosingParenthesis { expected } => {
                (Self::MismatchedClosingParenthesis, Some(expected), None)
            }
            CssTemplateWarning::UnexpectedClosingParenthesis => {
                (Self::UnexpectedClosingParenthesis, None, None)
            }
            CssTemplateWarning::UnclosedDelimiter { opening } => {
                (Self::UnclosedDelimiter, Some(opening), None)
            }
            CssTemplateWarning::InlineSelectorBlock => (Self::InlineSelectorBlock, None, None),
            CssTemplateWarning::MissingSelectorOrAtRulePrelude => {
                (Self::MissingSelectorOrAtRulePrelude, None, None)
            }
            CssTemplateWarning::NestedBlock => (Self::NestedBlock, None, None),
            CssTemplateWarning::TopLevelContent => (Self::TopLevelContent, None, None),
            CssTemplateWarning::MalformedDeclaration => (Self::MalformedDeclaration, None, None),
            CssTemplateWarning::InvalidPropertyName { name } => {
                (Self::InvalidPropertyName, None, Some(name))
            }
            CssTemplateWarning::MissingDeclarationValue => {
                (Self::MissingDeclarationValue, None, None)
            }
        }
    }

    pub(crate) fn to_reason(
        self,
        expected: Option<char>,
        property_name: Option<StringId>,
    ) -> Option<CssTemplateWarning> {
        Some(match self {
            Self::MismatchedClosingBrace => CssTemplateWarning::MismatchedClosingBrace {
                expected: expected?,
            },
            Self::UnexpectedClosingBrace => CssTemplateWarning::UnexpectedClosingBrace,
            Self::MismatchedClosingParenthesis => {
                CssTemplateWarning::MismatchedClosingParenthesis {
                    expected: expected?,
                }
            }
            Self::UnexpectedClosingParenthesis => CssTemplateWarning::UnexpectedClosingParenthesis,
            Self::UnclosedDelimiter => CssTemplateWarning::UnclosedDelimiter { opening: expected? },
            Self::InlineSelectorBlock => CssTemplateWarning::InlineSelectorBlock,
            Self::MissingSelectorOrAtRulePrelude => {
                CssTemplateWarning::MissingSelectorOrAtRulePrelude
            }
            Self::NestedBlock => CssTemplateWarning::NestedBlock,
            Self::TopLevelContent => CssTemplateWarning::TopLevelContent,
            Self::MalformedDeclaration => CssTemplateWarning::MalformedDeclaration,
            Self::InvalidPropertyName => CssTemplateWarning::InvalidPropertyName {
                name: property_name?,
            },
            Self::MissingDeclarationValue => CssTemplateWarning::MissingDeclarationValue,
        })
    }
}

unit_code! {
    pub(crate) enum HtmlTemplateWarningCode {
        ScriptTag = 1,
        JavascriptUrl = 2,
        InlineEventHandler = 3,
    }
}

impl HtmlTemplateWarningCode {
    pub(crate) fn of(reason: &HtmlTemplateWarning) -> Self {
        match reason {
            HtmlTemplateWarning::ScriptTag => Self::ScriptTag,
            HtmlTemplateWarning::JavascriptUrl => Self::JavascriptUrl,
            HtmlTemplateWarning::InlineEventHandler => Self::InlineEventHandler,
        }
    }

    pub(crate) fn to_reason(self) -> HtmlTemplateWarning {
        match self {
            Self::ScriptTag => HtmlTemplateWarning::ScriptTag,
            Self::JavascriptUrl => HtmlTemplateWarning::JavascriptUrl,
            Self::InlineEventHandler => HtmlTemplateWarning::InlineEventHandler,
        }
    }
}

unit_code! {
    impl TemplateHeadConflictReason {
        MultipleFormatters = 1,
        DuplicateExclusiveDirective = 2,
        DiscardedCommentDirectiveMustBeOnlyMeaningfulItem = 3,
        PresenceGuardMustBeExclusive = 4,
        SlotDeclarationMustBeExclusive = 5,
    }
}

unit_code! {
    impl TemplateHeadConflictOwner {
        EarlierItem = 1,
        IncomingItem = 2,
    }
}

unit_code! {
    impl TemplateHeadItemKind {
        Directive = 1,
        Keyword = 2,
        Expression = 3,
        ControlFlow = 4,
    }
}

/// One optional template-head conflict, packed into one word.
///
/// Bits 0-2 hold the conflict reason, bit 3 the rule owner, bits 4-6 the incoming item kind and
/// bits 7-9 the earlier item kind. Zero is absent.
/// Directive names live in the family's string-id list; the kinds say which entries the list
/// holds.
pub(crate) struct OptTemplateHeadConflictFact;

impl FactCodec for OptTemplateHeadConflictFact {
    type Draft = Option<StoredTemplateHeadConflict>;
    type Durable = Option<StoredTemplateHeadConflict>;
    const WORDS: usize = 1;

    fn encode(draft: &Self::Draft, words: &mut [u32]) -> Result<(), FactCapacityError> {
        words[0] = match draft {
            Some(conflict) => {
                debug_assert!(
                    (1..=5).contains(&conflict.reason.code()),
                    "conflict reasons use codes 1 to 5"
                );
                debug_assert!(
                    (1..=2).contains(&conflict.owner.code()),
                    "conflict owners use codes 1 and 2"
                );
                debug_assert!(
                    (1..=4).contains(&conflict.incoming_kind.code()),
                    "head item kinds use codes 1 to 4"
                );
                debug_assert!(
                    (1..=4).contains(&conflict.earlier_kind.code()),
                    "head item kinds use codes 1 to 4"
                );
                conflict.reason.code()
                    | ((conflict.owner.code() - 1) << 3)
                    | (conflict.incoming_kind.code() << 4)
                    | (conflict.earlier_kind.code() << 7)
            }
            None => 0,
        };
        Ok(())
    }

    fn decode(words: &[u32]) -> Option<Self::Durable> {
        let word = words[0];
        if word == 0 {
            return Some(None);
        }
        if word >> 10 != 0 {
            return None;
        }
        Some(Some(StoredTemplateHeadConflict {
            reason: TemplateHeadConflictReason::from_code(word & 0b111)?,
            owner: TemplateHeadConflictOwner::from_code(((word >> 3) & 0b1) + 1)?,
            incoming_kind: TemplateHeadItemKind::from_code((word >> 4) & 0b111)?,
            earlier_kind: TemplateHeadItemKind::from_code((word >> 7) & 0b111)?,
        }))
    }

    fn remap_ids(_words: &mut [u32], _remap: IdRemap<'_>) -> Result<(), FactCapacityError> {
        Ok(())
    }
}

unit_code! {
    pub(crate) enum InvalidTemplateStructureCode {
        MissingClosingBracket = 1,
        SlotInHead = 2,
        MissingHandlerBody = 3,
        InvalidChildDirective = 4,
        NestedTemplateNotAllowed = 5,
        HelperInConstTemplate = 6,
        NonFoldableConstTemplate = 7,
        FallibleValueInTemplateHead = 9,
        UnsupportedTypeInTemplateHead = 10,
        RuntimeTemplateInConst = 11,
        RuntimeValueInConstTemplateHead = 12,
        EmptyPathInTemplateHead = 13,
        IncompatibleHeadItem = 14,
        HelperOutsideWrapperSlot = 15,
        RuntimeControlFlowUnresolvedInsert = 16,
        MissingCommaBeforeControlFlowSuffix = 17,
        ControlFlowSuffixNotFinal = 18,
        MissingTemplateIfCondition = 19,
        MissingTemplateLoopHeader = 20,
        UnexpectedTokenAfterControlFlowSuffix = 21,
        TemplateMatchStyleControlFlowUnsupported = 22,
        TemplateIfConditionNotConst = 23,
        TemplateIfBranchNotConst = 24,
        TemplatePatternSubjectNotConst = 25,
        TemplateLoopRangeBoundsNotConst = 26,
        TemplateLoopSourceNotConst = 27,
        TemplateLoopConditionNotConst = 28,
        TemplateConditionalLoopConstTrue = 29,
        TemplateLoopBodyNotConst = 30,
        TemplateConstLoopExpansionLimitExceeded = 31,
        TemplateLoopStepNotConst = 32,
        TemplateLoopStepIsZero = 33,
        TemplateLoopStepNoProgress = 34,
        BuilderRootSlotNotRegistered = 35,
        InvalidMarkdownSectionMarker = 36,
        DuplicateMarkdownSectionMarker = 37,
        SuppliedGuardAcrossSkippedWrapper = 38,
        EmptyBody = 39,
        OrdinaryEntryFragment = 41,
        RedundantEmptyBody = 42,
        BodyChildMustBeExpression = 43,
        BodyChildMapMustBeOutsideText = 45,
        OrderedConstruction = 46,
        SpreadInSlotArgument = 47,
        SpreadRequiresCollection = 48,
        SpreadRequiresString = 49,
        SpreadRequiresCompletedValue = 50,
        SecondHeadReceiver = 51,
        OpenHeadWrapperNotApplied = 52,
        SlotLoopMissingCollectionType = 53,
        SlotLoopMapSource = 54,
        SlotLoopFixedCapacitySource = 55,
        SlotLoopSourceNotCollection = 56,
        SlotLoopFallbackNotAllowed = 57,
        SlotLoopStepNotSupported = 58,
        SlotLoopUnsupportedOperation = 59,
        SlotLoopSharedHead = 60,
        SlotLoopTextSource = 61,
        SlotLoopMissingItemBinding = 62,
        SlotCaptureUnsupportedOperation = 63,
        MissingRequiredBuilderRootSlot = 64,
    }
}

/// The detail code both slot-operation reasons carry.
fn slot_operation_code(operation: SlotLoopOperation) -> usize {
    match operation {
        SlotLoopOperation::Field => 1,
        SlotLoopOperation::Call => 2,
        SlotLoopOperation::Arithmetic => 3,
        SlotLoopOperation::Condition => 4,
        SlotLoopOperation::Source => 5,
        SlotLoopOperation::Step => 6,
        SlotLoopOperation::Other => 7,
    }
}

fn slot_operation_from_code(code: usize) -> Option<SlotLoopOperation> {
    Some(match code {
        1 => SlotLoopOperation::Field,
        2 => SlotLoopOperation::Call,
        3 => SlotLoopOperation::Arithmetic,
        4 => SlotLoopOperation::Condition,
        5 => SlotLoopOperation::Source,
        6 => SlotLoopOperation::Step,
        7 => SlotLoopOperation::Other,
        _ => return None,
    })
}

impl InvalidTemplateStructureCode {
    pub(crate) fn of(reason: &InvalidTemplateStructureReason) -> Self {
        Self::split(*reason).0
    }

    /// The compact conflict fact for a rejected head-item pair.
    ///
    /// The directive names stay in the family's string-id list, so this fact only carries the
    /// rule identity and both item kinds.
    pub(crate) fn head_conflict(
        reason: &InvalidTemplateStructureReason,
    ) -> Option<StoredTemplateHeadConflict> {
        match reason {
            InvalidTemplateStructureReason::IncompatibleHeadItem { conflict } => {
                Some(StoredTemplateHeadConflict {
                    reason: conflict.reason,
                    owner: conflict.owner,
                    incoming_kind: conflict.incoming.kind(),
                    earlier_kind: conflict.earlier.kind(),
                })
            }
            _ => None,
        }
    }

    pub(crate) fn split(
        reason: InvalidTemplateStructureReason,
    ) -> (Self, Option<TypeId>, Option<usize>) {
        match reason {
            InvalidTemplateStructureReason::MissingClosingBracket => {
                (Self::MissingClosingBracket, None, None)
            }
            InvalidTemplateStructureReason::SlotInHead => (Self::SlotInHead, None, None),
            InvalidTemplateStructureReason::MissingHandlerBody => {
                (Self::MissingHandlerBody, None, None)
            }
            InvalidTemplateStructureReason::InvalidChildDirective => {
                (Self::InvalidChildDirective, None, None)
            }
            InvalidTemplateStructureReason::NestedTemplateNotAllowed => {
                (Self::NestedTemplateNotAllowed, None, None)
            }
            InvalidTemplateStructureReason::HelperInConstTemplate => {
                (Self::HelperInConstTemplate, None, None)
            }
            InvalidTemplateStructureReason::NonFoldableConstTemplate => {
                (Self::NonFoldableConstTemplate, None, None)
            }
            InvalidTemplateStructureReason::FallibleValueInTemplateHead => {
                (Self::FallibleValueInTemplateHead, None, None)
            }
            InvalidTemplateStructureReason::UnsupportedTypeInTemplateHead { type_id } => {
                (Self::UnsupportedTypeInTemplateHead, Some(type_id), None)
            }
            InvalidTemplateStructureReason::RuntimeTemplateInConst => {
                (Self::RuntimeTemplateInConst, None, None)
            }
            InvalidTemplateStructureReason::RuntimeValueInConstTemplateHead => {
                (Self::RuntimeValueInConstTemplateHead, None, None)
            }
            InvalidTemplateStructureReason::EmptyPathInTemplateHead => {
                (Self::EmptyPathInTemplateHead, None, None)
            }
            InvalidTemplateStructureReason::IncompatibleHeadItem { .. } => {
                (Self::IncompatibleHeadItem, None, None)
            }
            InvalidTemplateStructureReason::HelperOutsideWrapperSlot => {
                (Self::HelperOutsideWrapperSlot, None, None)
            }
            InvalidTemplateStructureReason::RuntimeControlFlowUnresolvedInsert => {
                (Self::RuntimeControlFlowUnresolvedInsert, None, None)
            }
            InvalidTemplateStructureReason::MissingCommaBeforeControlFlowSuffix => {
                (Self::MissingCommaBeforeControlFlowSuffix, None, None)
            }
            InvalidTemplateStructureReason::ControlFlowSuffixNotFinal => {
                (Self::ControlFlowSuffixNotFinal, None, None)
            }
            InvalidTemplateStructureReason::MissingTemplateIfCondition => {
                (Self::MissingTemplateIfCondition, None, None)
            }
            InvalidTemplateStructureReason::MissingTemplateLoopHeader => {
                (Self::MissingTemplateLoopHeader, None, None)
            }
            InvalidTemplateStructureReason::UnexpectedTokenAfterControlFlowSuffix => {
                (Self::UnexpectedTokenAfterControlFlowSuffix, None, None)
            }
            InvalidTemplateStructureReason::TemplateMatchStyleControlFlowUnsupported => {
                (Self::TemplateMatchStyleControlFlowUnsupported, None, None)
            }
            InvalidTemplateStructureReason::TemplateIfConditionNotConst => {
                (Self::TemplateIfConditionNotConst, None, None)
            }
            InvalidTemplateStructureReason::TemplateIfBranchNotConst => {
                (Self::TemplateIfBranchNotConst, None, None)
            }
            InvalidTemplateStructureReason::TemplatePatternSubjectNotConst => {
                (Self::TemplatePatternSubjectNotConst, None, None)
            }
            InvalidTemplateStructureReason::TemplateLoopRangeBoundsNotConst => {
                (Self::TemplateLoopRangeBoundsNotConst, None, None)
            }
            InvalidTemplateStructureReason::TemplateLoopSourceNotConst => {
                (Self::TemplateLoopSourceNotConst, None, None)
            }
            InvalidTemplateStructureReason::TemplateLoopStepNotConst => {
                (Self::TemplateLoopStepNotConst, None, None)
            }
            InvalidTemplateStructureReason::TemplateLoopStepIsZero => {
                (Self::TemplateLoopStepIsZero, None, None)
            }
            InvalidTemplateStructureReason::TemplateLoopStepNoProgress => {
                (Self::TemplateLoopStepNoProgress, None, None)
            }
            InvalidTemplateStructureReason::TemplateLoopConditionNotConst => {
                (Self::TemplateLoopConditionNotConst, None, None)
            }
            InvalidTemplateStructureReason::TemplateConditionalLoopConstTrue => {
                (Self::TemplateConditionalLoopConstTrue, None, None)
            }
            InvalidTemplateStructureReason::TemplateLoopBodyNotConst => {
                (Self::TemplateLoopBodyNotConst, None, None)
            }
            InvalidTemplateStructureReason::TemplateConstLoopExpansionLimitExceeded { limit } => (
                Self::TemplateConstLoopExpansionLimitExceeded,
                None,
                Some(limit),
            ),
            InvalidTemplateStructureReason::BuilderRootSlotNotRegistered => {
                (Self::BuilderRootSlotNotRegistered, None, None)
            }
            InvalidTemplateStructureReason::MissingRequiredBuilderRootSlot => {
                (Self::MissingRequiredBuilderRootSlot, None, None)
            }
            InvalidTemplateStructureReason::InvalidMarkdownSectionMarker => {
                (Self::InvalidMarkdownSectionMarker, None, None)
            }
            InvalidTemplateStructureReason::DuplicateMarkdownSectionMarker { .. } => {
                (Self::DuplicateMarkdownSectionMarker, None, None)
            }
            InvalidTemplateStructureReason::SuppliedGuardAcrossSkippedWrapper => {
                (Self::SuppliedGuardAcrossSkippedWrapper, None, None)
            }
            InvalidTemplateStructureReason::EmptyBody { entry_fragment } => {
                (Self::EmptyBody, None, Some(usize::from(entry_fragment)))
            }
            InvalidTemplateStructureReason::RedundantEmptyBody { repair } => {
                let repair = match repair {
                    RedundantTemplateBodyRepair::InterpolateText => 0,
                    RedundantTemplateBodyRepair::ComposeText => 1,
                    RedundantTemplateBodyRepair::SupplyContent => 2,
                    RedundantTemplateBodyRepair::EntryTextBody => 3,
                    RedundantTemplateBodyRepair::PreserveCollection => 4,
                    RedundantTemplateBodyRepair::RemoveCollectionColon => 5,
                };
                (Self::RedundantEmptyBody, None, Some(repair))
            }
            InvalidTemplateStructureReason::BodyChildMustBeExpression => {
                (Self::BodyChildMustBeExpression, None, None)
            }
            InvalidTemplateStructureReason::BodyChildMapMustBeOutsideText => {
                (Self::BodyChildMapMustBeOutsideText, None, None)
            }
            InvalidTemplateStructureReason::OrdinaryEntryFragment => {
                (Self::OrdinaryEntryFragment, None, None)
            }
            InvalidTemplateStructureReason::SpreadInSlotArgument => {
                (Self::SpreadInSlotArgument, None, None)
            }
            InvalidTemplateStructureReason::SpreadRequiresCollection { type_id } => {
                (Self::SpreadRequiresCollection, Some(type_id), None)
            }
            InvalidTemplateStructureReason::SpreadRequiresString { type_id } => {
                (Self::SpreadRequiresString, Some(type_id), None)
            }
            InvalidTemplateStructureReason::SpreadRequiresCompletedValue => {
                (Self::SpreadRequiresCompletedValue, None, None)
            }
            InvalidTemplateStructureReason::SecondHeadReceiver => {
                (Self::SecondHeadReceiver, None, None)
            }
            InvalidTemplateStructureReason::OpenHeadWrapperNotApplied => {
                (Self::OpenHeadWrapperNotApplied, None, None)
            }
            InvalidTemplateStructureReason::SlotLoopMissingCollectionType => {
                (Self::SlotLoopMissingCollectionType, None, None)
            }
            InvalidTemplateStructureReason::SlotLoopMissingItemBinding => {
                (Self::SlotLoopMissingItemBinding, None, None)
            }
            InvalidTemplateStructureReason::SlotLoopMapSource => {
                (Self::SlotLoopMapSource, None, None)
            }
            InvalidTemplateStructureReason::SlotLoopFixedCapacitySource => {
                (Self::SlotLoopFixedCapacitySource, None, None)
            }
            InvalidTemplateStructureReason::SlotLoopSourceNotCollection => {
                (Self::SlotLoopSourceNotCollection, None, None)
            }
            InvalidTemplateStructureReason::SlotLoopFallbackNotAllowed => {
                (Self::SlotLoopFallbackNotAllowed, None, None)
            }
            InvalidTemplateStructureReason::SlotLoopStepNotSupported => {
                (Self::SlotLoopStepNotSupported, None, None)
            }
            InvalidTemplateStructureReason::SlotLoopUnsupportedOperation { operation } => (
                Self::SlotLoopUnsupportedOperation,
                None,
                Some(slot_operation_code(operation)),
            ),
            InvalidTemplateStructureReason::SlotCaptureUnsupportedOperation { operation } => (
                Self::SlotCaptureUnsupportedOperation,
                None,
                Some(slot_operation_code(operation)),
            ),
            InvalidTemplateStructureReason::SlotLoopSharedHead => {
                (Self::SlotLoopSharedHead, None, None)
            }
            InvalidTemplateStructureReason::SlotLoopTextSource => {
                (Self::SlotLoopTextSource, None, None)
            }
            InvalidTemplateStructureReason::OrderedConstruction { restriction } => (
                Self::OrderedConstruction,
                None,
                Some(ordered_construction_restriction_code(restriction)),
            ),
        }
    }

    pub(crate) fn to_reason(
        self,
        type_id: Option<TypeId>,
        limit: Option<usize>,
    ) -> Option<InvalidTemplateStructureReason> {
        Some(match self {
            Self::MissingClosingBracket => InvalidTemplateStructureReason::MissingClosingBracket,
            Self::SlotInHead => InvalidTemplateStructureReason::SlotInHead,
            Self::MissingHandlerBody => InvalidTemplateStructureReason::MissingHandlerBody,
            Self::InvalidChildDirective => InvalidTemplateStructureReason::InvalidChildDirective,
            Self::NestedTemplateNotAllowed => {
                InvalidTemplateStructureReason::NestedTemplateNotAllowed
            }
            Self::HelperInConstTemplate => InvalidTemplateStructureReason::HelperInConstTemplate,
            Self::NonFoldableConstTemplate => {
                InvalidTemplateStructureReason::NonFoldableConstTemplate
            }
            Self::FallibleValueInTemplateHead => {
                InvalidTemplateStructureReason::FallibleValueInTemplateHead
            }
            Self::UnsupportedTypeInTemplateHead => {
                InvalidTemplateStructureReason::UnsupportedTypeInTemplateHead { type_id: type_id? }
            }
            Self::RuntimeTemplateInConst => InvalidTemplateStructureReason::RuntimeTemplateInConst,
            Self::RuntimeValueInConstTemplateHead => {
                InvalidTemplateStructureReason::RuntimeValueInConstTemplateHead
            }
            Self::EmptyPathInTemplateHead => {
                InvalidTemplateStructureReason::EmptyPathInTemplateHead
            }
            // The conflict code renders from its stored conflict fact and item names. The
            // authored locations in the reason payload are not stored in the fact area.
            Self::IncompatibleHeadItem => return None,
            Self::HelperOutsideWrapperSlot => {
                InvalidTemplateStructureReason::HelperOutsideWrapperSlot
            }
            Self::RuntimeControlFlowUnresolvedInsert => {
                InvalidTemplateStructureReason::RuntimeControlFlowUnresolvedInsert
            }
            Self::MissingCommaBeforeControlFlowSuffix => {
                InvalidTemplateStructureReason::MissingCommaBeforeControlFlowSuffix
            }
            Self::ControlFlowSuffixNotFinal => {
                InvalidTemplateStructureReason::ControlFlowSuffixNotFinal
            }
            Self::MissingTemplateIfCondition => {
                InvalidTemplateStructureReason::MissingTemplateIfCondition
            }
            Self::MissingTemplateLoopHeader => {
                InvalidTemplateStructureReason::MissingTemplateLoopHeader
            }
            Self::UnexpectedTokenAfterControlFlowSuffix => {
                InvalidTemplateStructureReason::UnexpectedTokenAfterControlFlowSuffix
            }
            Self::TemplateMatchStyleControlFlowUnsupported => {
                InvalidTemplateStructureReason::TemplateMatchStyleControlFlowUnsupported
            }
            Self::TemplateIfConditionNotConst => {
                InvalidTemplateStructureReason::TemplateIfConditionNotConst
            }
            Self::TemplateIfBranchNotConst => {
                InvalidTemplateStructureReason::TemplateIfBranchNotConst
            }
            Self::TemplatePatternSubjectNotConst => {
                InvalidTemplateStructureReason::TemplatePatternSubjectNotConst
            }
            Self::TemplateLoopRangeBoundsNotConst => {
                InvalidTemplateStructureReason::TemplateLoopRangeBoundsNotConst
            }
            Self::TemplateLoopSourceNotConst => {
                InvalidTemplateStructureReason::TemplateLoopSourceNotConst
            }
            Self::TemplateLoopStepNotConst => {
                InvalidTemplateStructureReason::TemplateLoopStepNotConst
            }
            Self::TemplateLoopStepIsZero => InvalidTemplateStructureReason::TemplateLoopStepIsZero,
            Self::TemplateLoopStepNoProgress => {
                InvalidTemplateStructureReason::TemplateLoopStepNoProgress
            }
            Self::TemplateLoopConditionNotConst => {
                InvalidTemplateStructureReason::TemplateLoopConditionNotConst
            }
            Self::TemplateConditionalLoopConstTrue => {
                InvalidTemplateStructureReason::TemplateConditionalLoopConstTrue
            }
            Self::TemplateLoopBodyNotConst => {
                InvalidTemplateStructureReason::TemplateLoopBodyNotConst
            }
            Self::TemplateConstLoopExpansionLimitExceeded => {
                InvalidTemplateStructureReason::TemplateConstLoopExpansionLimitExceeded {
                    limit: limit?,
                }
            }
            Self::BuilderRootSlotNotRegistered => {
                InvalidTemplateStructureReason::BuilderRootSlotNotRegistered
            }
            Self::MissingRequiredBuilderRootSlot => {
                InvalidTemplateStructureReason::MissingRequiredBuilderRootSlot
            }
            Self::InvalidMarkdownSectionMarker => {
                InvalidTemplateStructureReason::InvalidMarkdownSectionMarker
            }
            // The duplicate marker's earlier location is a label, not a fact word, so the
            // reason cannot be rebuilt from the compact record.
            Self::DuplicateMarkdownSectionMarker => return None,
            Self::SuppliedGuardAcrossSkippedWrapper => {
                InvalidTemplateStructureReason::SuppliedGuardAcrossSkippedWrapper
            }
            Self::EmptyBody => InvalidTemplateStructureReason::EmptyBody {
                entry_fragment: limit? == 1,
            },
            Self::RedundantEmptyBody => InvalidTemplateStructureReason::RedundantEmptyBody {
                repair: match limit? {
                    0 => RedundantTemplateBodyRepair::InterpolateText,
                    1 => RedundantTemplateBodyRepair::ComposeText,
                    2 => RedundantTemplateBodyRepair::SupplyContent,
                    3 => RedundantTemplateBodyRepair::EntryTextBody,
                    4 => RedundantTemplateBodyRepair::PreserveCollection,
                    5 => RedundantTemplateBodyRepair::RemoveCollectionColon,
                    _ => return None,
                },
            },
            Self::BodyChildMustBeExpression => {
                InvalidTemplateStructureReason::BodyChildMustBeExpression
            }
            Self::BodyChildMapMustBeOutsideText => {
                InvalidTemplateStructureReason::BodyChildMapMustBeOutsideText
            }
            Self::OrdinaryEntryFragment => InvalidTemplateStructureReason::OrdinaryEntryFragment,
            Self::SpreadInSlotArgument => InvalidTemplateStructureReason::SpreadInSlotArgument,
            Self::SpreadRequiresCollection => {
                InvalidTemplateStructureReason::SpreadRequiresCollection { type_id: type_id? }
            }
            Self::SpreadRequiresString => {
                InvalidTemplateStructureReason::SpreadRequiresString { type_id: type_id? }
            }
            Self::SpreadRequiresCompletedValue => {
                InvalidTemplateStructureReason::SpreadRequiresCompletedValue
            }
            Self::SecondHeadReceiver => InvalidTemplateStructureReason::SecondHeadReceiver,
            Self::OpenHeadWrapperNotApplied => {
                InvalidTemplateStructureReason::OpenHeadWrapperNotApplied
            }
            Self::SlotLoopMissingCollectionType => {
                InvalidTemplateStructureReason::SlotLoopMissingCollectionType
            }
            Self::SlotLoopMissingItemBinding => {
                InvalidTemplateStructureReason::SlotLoopMissingItemBinding
            }
            Self::SlotLoopMapSource => InvalidTemplateStructureReason::SlotLoopMapSource,
            Self::SlotLoopFixedCapacitySource => {
                InvalidTemplateStructureReason::SlotLoopFixedCapacitySource
            }
            Self::SlotLoopSourceNotCollection => {
                InvalidTemplateStructureReason::SlotLoopSourceNotCollection
            }
            Self::SlotLoopFallbackNotAllowed => {
                InvalidTemplateStructureReason::SlotLoopFallbackNotAllowed
            }
            Self::SlotLoopStepNotSupported => {
                InvalidTemplateStructureReason::SlotLoopStepNotSupported
            }
            Self::SlotLoopUnsupportedOperation => {
                InvalidTemplateStructureReason::SlotLoopUnsupportedOperation {
                    operation: slot_operation_from_code(limit?)?,
                }
            }
            Self::SlotCaptureUnsupportedOperation => {
                InvalidTemplateStructureReason::SlotCaptureUnsupportedOperation {
                    operation: slot_operation_from_code(limit?)?,
                }
            }
            Self::SlotLoopSharedHead => InvalidTemplateStructureReason::SlotLoopSharedHead,
            Self::SlotLoopTextSource => InvalidTemplateStructureReason::SlotLoopTextSource,
            Self::OrderedConstruction => InvalidTemplateStructureReason::OrderedConstruction {
                restriction: ordered_construction_restriction_from_code(limit?)?,
            },
        })
    }
}

fn ordered_construction_restriction_code(restriction: OrderedConstructionRestriction) -> usize {
    match restriction {
        OrderedConstructionRestriction::Formatter => 6,
        OrderedConstructionRestriction::Wrapper => 7,
        OrderedConstructionRestriction::RawText => 8,
        OrderedConstructionRestriction::RawFormatter => 10,
        OrderedConstructionRestriction::ConflictingEvidence => 12,
        OrderedConstructionRestriction::EmptyBody => 13,
        OrderedConstructionRestriction::EmptyScalarChild => 14,
        OrderedConstructionRestriction::MissingEvidence => 15,
    }
}

fn ordered_construction_restriction_from_code(
    code: usize,
) -> Option<OrderedConstructionRestriction> {
    Some(match code {
        6 => OrderedConstructionRestriction::Formatter,
        7 => OrderedConstructionRestriction::Wrapper,
        8 => OrderedConstructionRestriction::RawText,
        10 => OrderedConstructionRestriction::RawFormatter,
        12 => OrderedConstructionRestriction::ConflictingEvidence,
        13 => OrderedConstructionRestriction::EmptyBody,
        14 => OrderedConstructionRestriction::EmptyScalarChild,
        15 => OrderedConstructionRestriction::MissingEvidence,
        _ => return None,
    })
}

diagnostic_family! {
    MALFORMED_CSS_TEMPLATE {
        internal: 1004,
        stable: "MOTH-SYNTAX-0004",
        category: DiagnosticCategory::Syntax,
        severity: DiagnosticSeverity::Warning,
        title: "Malformed CSS template",
        facts: [
            reason: UnitFact<CssTemplateWarningCode>,
            expected: OptCharFact,
            property_name: OptStringFact,
        ],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: MalformedCssTemplateView,
        render: render_malformed_css_template,
    }
}

diagnostic_family! {
    MALFORMED_HTML_TEMPLATE {
        internal: 1005,
        stable: "MOTH-SYNTAX-0005",
        category: DiagnosticCategory::Syntax,
        severity: DiagnosticSeverity::Warning,
        title: "Malformed HTML template",
        facts: [reason: UnitFact<HtmlTemplateWarningCode>],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: MalformedHtmlTemplateView,
        render: render_malformed_html_template,
    }
}

diagnostic_family! {
    UNKNOWN_DIRECTIVE {
        internal: 1010,
        stable: "MOTH-SYNTAX-0010",
        category: DiagnosticCategory::Syntax,
        severity: DiagnosticSeverity::Error,
        title: "Unknown directive",
        facts: [
            directive_name: StringFact,
            supported_directives: StringFact,
            occurrence: UnitFact<DirectiveOccurrence>,
        ],
        labels: [],
        extra: None,
        ctor: generated unknown_directive,
        reason_key: occurrence,
        view: UnknownDirectiveView,
        render: render_unknown_directive,
    }
}

diagnostic_family! {
    INVALID_TEMPLATE_DIRECTIVE {
        internal: 1021,
        stable: "MOTH-SYNTAX-0021",
        category: DiagnosticCategory::Syntax,
        severity: DiagnosticSeverity::Error,
        title: "Invalid template directive",
        facts: [
            directive_name: OptStringFact,
            reason: UnitFact<InvalidTemplateDirectiveCode>,
            detail: OptStringFact,
        ],
        labels: [LabelMessageCode::EARLIER_DIRECTIVE],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidTemplateDirectiveView,
        render: render_invalid_template_directive,
    }
}

diagnostic_family! {
    INVALID_TEMPLATE_STRUCTURE {
        internal: 1022,
        stable: "MOTH-SYNTAX-0022",
        category: DiagnosticCategory::Syntax,
        severity: DiagnosticSeverity::Error,
        title: "Invalid template structure",
        facts: [
            reason: UnitFact<InvalidTemplateStructureCode>,
            type_id: OptTypeFact,
            limit: OptCountFact,
            head_conflict: OptTemplateHeadConflictFact,
        ],
        labels: [
            LabelMessageCode::EARLIER_TEMPLATE_HEAD_ITEM,
            LabelMessageCode::TEMPLATE_STARTS_HERE,
            LabelMessageCode::SLOT_LOOP_STARTS_HERE,
            LabelMessageCode::SLOT_VALUE_CAPTURED_HERE,
            LabelMessageCode::TEMPLATE_INSERT_APPLICATION,
            LabelMessageCode::CONFLICTS_WITH_EARLIER_HEAD_ITEM,
            LabelMessageCode::EARLIER_SECTION_MARKER,
            LabelMessageCode::PREVIOUS_DECLARATION,
        ],
        extra: StringIds,
        ctor: manual,
        reason_key: reason,
        view: InvalidTemplateStructureView,
        render: render_invalid_template_structure,
    }
}

diagnostic_family! {
    UNESCAPED_IMPLICIT_TEMPLATE_CLOSE {
        internal: 1032,
        stable: "MOTH-SYNTAX-0032",
        category: DiagnosticCategory::Syntax,
        severity: DiagnosticSeverity::Error,
        title: "Unescaped implicit template close",
        facts: [source_kind: UnitFact<SourceFileKind>],
        labels: [],
        extra: None,
        ctor: generated unescaped_implicit_template_close,
        view: UnescapedImplicitTemplateCloseView,
        render: render_unescaped_implicit_template_close,
    }
}

diagnostic_family! {
    INVALID_TEMPLATE_SLOT {
        internal: 3052,
        stable: "MOTH-RULE-0052",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid template slot",
        facts: [
            reason: UnitFact<InvalidTemplateSlotReason>,
            slot_name: OptStringFact,
            expected_type: OptTypeFact,
            actual_type: OptTypeFact,
        ],
        labels: [
            LabelMessageCode::PREVIOUS_DECLARATION,
            LabelMessageCode::TEMPLATE_INSERT_APPLICATION,
            LabelMessageCode::EARLIER_SLOT_VALUE,
        ],
        extra: StringIds,
        ctor: manual,
        reason_key: reason,
        view: InvalidTemplateSlotView,
        render: render_invalid_template_slot,
    }
}

pub(crate) fn invalid_template_slot(
    reason: InvalidTemplateSlotReason,
    slot_name: Option<StringId>,
    insert_name: Option<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    invalid_template_slot_with_types(reason, slot_name, insert_name, None, None, span)
}

pub(crate) fn invalid_template_slot_with_types(
    reason: InvalidTemplateSlotReason,
    slot_name: Option<StringId>,
    insert_name: Option<StringId>,
    expected_type: Option<TypeId>,
    actual_type: Option<TypeId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let draft = DiagnosticDraft::with_facts(&INVALID_TEMPLATE_SLOT, span, |cursor| {
        cursor.push::<UnitFact<InvalidTemplateSlotReason>>(&reason)?;
        cursor.push::<OptStringFact>(&slot_name)?;
        cursor.push::<OptTypeFact>(&expected_type)?;
        cursor.push::<OptTypeFact>(&actual_type)
    });
    match insert_name {
        Some(name) => draft.with_string_ids(vec![name]),
        None => draft,
    }
}

/// Builds compact CSS and HTML template warnings from their typed reason inputs.
pub(crate) fn malformed_template(
    reason: MalformedTemplateReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    match reason {
        MalformedTemplateReason::Css(reason) => malformed_css_template(reason, span),
        MalformedTemplateReason::Html(reason) => malformed_html_template(reason, span),
    }
}

fn malformed_css_template(reason: CssTemplateWarning, span: Option<SourceSpan>) -> DiagnosticDraft {
    let (reason, expected, property_name) = CssTemplateWarningCode::split(reason);
    DiagnosticDraft::with_facts(&MALFORMED_CSS_TEMPLATE, span, |cursor| {
        cursor.push::<UnitFact<CssTemplateWarningCode>>(&reason)?;
        cursor.push::<OptCharFact>(&expected)?;
        cursor.push::<OptStringFact>(&property_name)?;
        Ok(())
    })
}

fn malformed_html_template(
    reason: HtmlTemplateWarning,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let reason = HtmlTemplateWarningCode::of(&reason);
    DiagnosticDraft::with_facts(&MALFORMED_HTML_TEMPLATE, span, |cursor| {
        cursor.push::<UnitFact<HtmlTemplateWarningCode>>(&reason)?;
        Ok(())
    })
}

/// Builds the compact template-directive diagnostic from its typed reason and optional detail.
pub(crate) fn invalid_template_directive(
    directive_name: Option<StringId>,
    reason: InvalidTemplateDirectiveReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (reason, detail) = InvalidTemplateDirectiveCode::split(reason);
    DiagnosticDraft::with_facts(&INVALID_TEMPLATE_DIRECTIVE, span, |cursor| {
        cursor.push::<OptStringFact>(&directive_name)?;
        cursor.push::<UnitFact<InvalidTemplateDirectiveCode>>(&reason)?;
        cursor.push::<OptStringFact>(&detail)?;
        Ok(())
    })
}

/// Builds the `$note` placement diagnostic for a note outside a template body.
///
/// WHAT: one constructor for every owner that rejects a parsed root note at its directive.
/// WHY: expression, statement and direct-fragment owners each reject a misplaced note, so the
///      directive name and reason live here once instead of at every site.
pub(crate) fn note_outside_template_body(
    note_name: StringId,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    invalid_template_directive(
        Some(note_name),
        InvalidTemplateDirectiveReason::WrongContext,
        span,
    )
}

/// Builds the `if from` placement diagnostic for a guard outside a template body.
///
/// WHAT: one constructor for every owner that rejects a parsed root guard at its directive.
/// WHY: expression, statement and fragment owners each reject a misplaced guard, so the
///      directive name and reason live here once instead of at every site.
pub(crate) fn presence_guard_outside_template_body(
    guard_name: StringId,
    span: SourceSpanCover,
) -> DiagnosticDraft {
    invalid_template_directive(
        Some(guard_name),
        InvalidTemplateDirectiveReason::WrongContext,
        span.anchor,
    )
    .with_local_primary_span_end(span.end)
}

/// Builds the truncation diagnostic for a template that reaches end of file before its `]`.
///
/// The primary span is the EOF token; the secondary label points at the opening `[` that is still
/// open. Head, body and nested parsers all call this constructor, so nested templates name their
/// own opening bracket rather than an outer one.
pub(crate) fn missing_closing_bracket(
    eof_span: Option<SourceSpan>,
    opening_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let draft = invalid_template_structure(
        InvalidTemplateStructureReason::MissingClosingBracket,
        eof_span,
    );
    match opening_span {
        Some(opening_span) => draft.with_label(
            Some(opening_span),
            Some(LabelDraftMessage::TemplateStartsHere),
        ),
        None => draft,
    }
}

/// Builds the compact template-structure diagnostic from its typed reason.
///
/// The incompatible-head-item reason also stores the earlier item as a secondary label and both
/// directive names in the family's string-id list, in incoming-then-earlier order.
pub(crate) fn invalid_template_structure(
    reason: InvalidTemplateStructureReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let conflict = match reason {
        InvalidTemplateStructureReason::IncompatibleHeadItem { conflict } => Some(conflict),
        _ => None,
    };
    let earlier_marker_span = match reason {
        InvalidTemplateStructureReason::DuplicateMarkdownSectionMarker { earlier_span } => {
            earlier_span
        }
        _ => None,
    };
    let head_conflict = InvalidTemplateStructureCode::head_conflict(&reason);
    let primary_span = conflict.map_or(span, |conflict| conflict.incoming_span.anchor);
    let (reason, type_id, limit) = InvalidTemplateStructureCode::split(reason);
    let draft = DiagnosticDraft::with_facts(&INVALID_TEMPLATE_STRUCTURE, primary_span, |cursor| {
        cursor.push::<UnitFact<InvalidTemplateStructureCode>>(&reason)?;
        cursor.push::<OptTypeFact>(&type_id)?;
        cursor.push::<OptCountFact>(&limit)?;
        cursor.push::<OptTemplateHeadConflictFact>(&head_conflict)
    });
    if let Some(conflict) = conflict {
        return draft
            .with_local_primary_span_end(conflict.incoming_span.end)
            .with_primary_label(LabelDraftMessage::ConflictsWithEarlierHeadItem)
            .with_local_label_cover(
                conflict.earlier_span,
                LabelDraftMessage::EarlierTemplateHeadItem,
            )
            .with_string_ids(conflict.head_item_names());
    }

    match earlier_marker_span {
        Some(earlier_span) => draft.with_label(
            Some(earlier_span),
            Some(LabelDraftMessage::EarlierSectionMarker),
        ),
        None => draft,
    }
}

/// Builds the authored diagnostic for a direct root insert naming an unregistered builder slot.
///
/// WHAT: stores the authored target first, followed by the builder's registered names in
///       deterministic order, in the structure family's string-id list.
/// WHY: the renderer names both the rejected destination and the alternatives without the
///      compiler family depending on any builder-specific slot vocabulary.
pub(crate) fn builder_root_slot_not_registered(
    target: StringId,
    available_names: Vec<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let mut string_ids = Vec::with_capacity(available_names.len() + 1);
    string_ids.push(target);
    string_ids.extend(available_names);
    invalid_template_structure(
        InvalidTemplateStructureReason::BuilderRootSlotNotRegistered,
        span,
    )
    .with_string_ids(string_ids)
}

/// A selected entry leaves destinations unsupplied which the active builder requires.
///
/// WHAT: stores every missing name. The entry has no authored insert, so its start is the site.
pub(crate) fn missing_required_builder_root_slots(
    missing: Vec<StringId>,
    entry_start: Option<SourceSpan>,
) -> DiagnosticDraft {
    invalid_template_structure(
        InvalidTemplateStructureReason::MissingRequiredBuilderRootSlot,
        entry_start,
    )
    .with_string_ids(missing)
}

pub(in crate::compiler_frontend::compiler_messages::diagnostics) const FAMILIES: &[FamilyRow] = &[
    MALFORMED_CSS_TEMPLATE,
    MALFORMED_HTML_TEMPLATE,
    UNKNOWN_DIRECTIVE,
    INVALID_TEMPLATE_DIRECTIVE,
    INVALID_TEMPLATE_STRUCTURE,
    UNESCAPED_IMPLICIT_TEMPLATE_CLOSE,
    INVALID_TEMPLATE_SLOT,
];
