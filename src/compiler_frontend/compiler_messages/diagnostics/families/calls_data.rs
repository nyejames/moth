//! Family rows for call, data and multi-bind diagnostics.
//!
//! WHAT: compact family rows and constructors for calls, data, and multi-bind diagnostics.
//! WHY: typed facts retain message inputs while stable reason identity follows their reason codes.

use super::super::schema::DiagnosticCategory;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastFallibility, BuiltinCastTarget,
};
use crate::compiler_frontend::builtins::casts::traits::{
    BUILTIN_CAST_TRAIT_ROWS, CoreCastTrait, core_cast_trait_for_target_and_fallibility,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::facts::{
    CountFact, CountPair, FactCapacityError, FactCodec, IdRemap, OptCountFact, OptStringFact,
    OptTypeFact, OptUnitFact, TypeFact, UnitCode, UnitFact, unit_code,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::{
    LabelDraftMessage, LabelMessageCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::schema::{
    FamilyRow, diagnostic_family,
};
use crate::compiler_frontend::compiler_messages::render::{
    render_conversion_conflict, render_invalid_builtin_call, render_invalid_call_shape,
    render_invalid_cast, render_invalid_collection_type, render_invalid_copy_target,
    render_invalid_field_access, render_invalid_loop_operand, render_invalid_map_literal,
    render_invalid_map_type, render_invalid_multi_bind, render_invalid_receiver_call,
    render_invalid_return_shape, render_invalid_value_receiver, render_unavailable_conversion,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticSeverity, InvalidBuiltinCallReason, InvalidCallShapeReason, InvalidCastReason,
    InvalidCollectionTypeReason, InvalidCopyTargetReason, InvalidFieldAccessReason,
    InvalidLoopOperandReason, InvalidMapLiteralReason, InvalidMapTypeReason,
    InvalidMultiBindReason, InvalidReceiverCallReason, InvalidReturnShapeReason, LoopOperandKind,
    ReceiverCallKind, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringId;

unit_code! {
    impl InvalidMapLiteralReason {
        MixedCollectionMapEntries = 1,
        DuplicateKnownKey = 2,
        MissingKeyExpression = 3,
        MissingValueExpression = 4,
        BodyNotAllowed = 5,
        SpreadNotAllowed = 6,
        ChainedArrow = 7,
    }
}

unit_code! {
    impl InvalidBuiltinCallReason {
        MissingParentheses = 1,
        TakesNoArguments = 2,
        NamedArgumentsNotSupported = 3,
        UnhandledFallibleCall = 4,
        DoesNotAcceptMutableAccess = 5,
        CastMissingParentheses = 6,
        CastMissingArgument = 7,
        CastTooManyArguments = 8,
        CastMissingClosingParenthesis = 9,
        MissingArgument = 10,
        TooManyArguments = 11,
        ExpressionPositionNotAllowed = 12,

        ScalarTypeCalledAsFunction = 15,

        ByteReadTypeRequired = 16,
        ByteWriteTypeRequired = 17,
        InvalidByteScalar = 18,
        ByteReceiverRequired = 19,
        ByteReadNotWritable = 20,
    }
}

unit_code! {
    impl InvalidCopyTargetReason {
        FunctionName = 1,
        FunctionCall = 2,
        NonPlace = 3,
        MutableMarkerNotAllowed = 4,
        NonCopyableType = 5,
        GenericCopyNotGuaranteed = 6,
    }
}

unit_code! {
    impl InvalidLoopOperandReason {
        BoundNotNumeric = 1,
        BoundIncompatibleDomain = 2,
        StepNotSignedInteger = 3,
        StepNotConvertibleToFloatCounter = 4,
    }
}

unit_code! {
    impl LoopOperandKind {
        Start = 1,
        End = 2,
        Step = 3,
    }
}

unit_code! {
    impl InvalidCastReason {
        MissingExplicitTarget = 1,
        TargetNotBuiltin = 2,
        TargetIsGenericParameter = 3,
        SameSourceAndTarget = 4,
        SourceIsOptional = 5,
        OperandArityMismatch = 6,
        TargetArityMismatch = 7,
        CastPropagationRemoved = 8,
        NoEvidence = 10,
        BuiltinEvidenceNotConstFoldable = 11,
        UserDefinedEvidenceNotConstFoldable = 12,
        GenericBoundEvidenceNotConstFoldable = 13,
        BuiltinCastFailedInConst = 14,
        BuiltinOnlyTarget = 15,
    }
}

unit_code! {
    impl InvalidReceiverCallReason {
        CalledAsFreeFunction = 1,
        MustUseParentheses = 2,
        MutableReceiverMissingMarker = 4,
        ImmutableReceiverMutableMethod = 5,
        NonPlaceReceiverMutableMethod = 6,
        MutableMarkerOnImmutableReceiver = 7,
        MutableMarkerOnNonPlaceReceiver = 8,
        UnneededMutableAccessMarker = 9,
        MutableMarkerOnNonReceiverCall = 10,
        AmbiguousGenericBoundMethod = 11,
        CoreCastBoundIsNotCallable = 12,
    }
}

unit_code! {
    impl ReceiverCallKind {
        SourceMethod = 1,
        CollectionBuiltin = 2,
        MapBuiltin = 3,
    }
}

unit_code! {
    impl InvalidFieldAccessReason {
        ExpectedNameAfterDot = 1,
        FieldNotMethod = 2,
        ChoicePayloadMutation = 3,
        ChoicePayloadProjection = 4,
        UnknownExternalMember = 5,
        UnknownMember = 6,
        AmbiguousGenericBoundField = 7,
        PrivateField = 8,
        PrivateConstructor = 9,
        PrivateCaptureNeedsAlias = 10,
        UnselectedMethod = 11,
    }
}

unit_code! {
    impl ValueReceiverContext {
        Declaration = 1,
        Assignment = 2,
        Return = 3,
        Then = 4,
        FunctionArgument = 5,
        ConstructorArgument = 6,
        OperatorOperand = 7,
        Condition = 8,
        ReceiverBase = 9,
        CollectionElement = 10,
        MapKey = 11,
        MapValue = 12,
        TemplateInterpolation = 13,
        CastSource = 14,
        MatchScrutinee = 15,
        AssertionArgument = 16,
        General = 17,
    }
}

unit_code! {
    pub(crate) enum InvalidCallShapeCode {
        MissingArgument = 1,
        ExtraPositionalArgument = 2,
        DuplicateArgument = 3,
        NamedArgumentNotFound = 4,
        PositionalAfterNamed = 5,
        NamedArgumentsNotSupported = 6,
        MutableAccessRequired = 13,
        MutableAccessNotAllowed = 14,
        MutableAccessOnNonPlace = 15,
        MutableAccessOnImmutablePlace = 16,
        ImmutablePlaceMutableAccessRequired = 17,
        NeverCallUsedAsValue = 18,
        NeverCallHandled = 19,
    }
}

impl InvalidCallShapeCode {
    pub(crate) fn of(reason: &InvalidCallShapeReason) -> Self {
        match reason {
            InvalidCallShapeReason::MissingArgument { .. } => Self::MissingArgument,
            InvalidCallShapeReason::ExtraPositionalArgument { .. } => Self::ExtraPositionalArgument,
            InvalidCallShapeReason::DuplicateArgument { .. } => Self::DuplicateArgument,
            InvalidCallShapeReason::NamedArgumentNotFound { .. } => Self::NamedArgumentNotFound,
            InvalidCallShapeReason::PositionalAfterNamed => Self::PositionalAfterNamed,
            InvalidCallShapeReason::NamedArgumentsNotSupported => Self::NamedArgumentsNotSupported,
            InvalidCallShapeReason::MutableAccessRequired { .. } => Self::MutableAccessRequired,
            InvalidCallShapeReason::MutableAccessNotAllowed { .. } => Self::MutableAccessNotAllowed,
            InvalidCallShapeReason::MutableAccessOnNonPlace { .. } => Self::MutableAccessOnNonPlace,
            InvalidCallShapeReason::MutableAccessOnImmutablePlace { .. } => {
                Self::MutableAccessOnImmutablePlace
            }
            InvalidCallShapeReason::ImmutablePlaceMutableAccessRequired { .. } => {
                Self::ImmutablePlaceMutableAccessRequired
            }
            InvalidCallShapeReason::NeverCallUsedAsValue => Self::NeverCallUsedAsValue,
            InvalidCallShapeReason::NeverCallHandled => Self::NeverCallHandled,
        }
    }
}
unit_code! {
    pub(crate) enum InvalidCollectionTypeCode {
        NegativeCapacity = 1,
        ShorthandCapacityNotAllowed = 2,
        ZeroCapacity = 3,
        CapacityNotInt = 4,
        CapacityNotConstant = 5,
        CapacityOverflow = 6,
        InitializerExceedsFixedCapacity = 7,
        EmptyImmutableFixedCollection = 8,
        UnprovenFixedCapacity = 9,
    }
}

impl InvalidCollectionTypeCode {
    pub(crate) fn of(reason: &InvalidCollectionTypeReason) -> Self {
        match reason {
            InvalidCollectionTypeReason::NegativeCapacity => Self::NegativeCapacity,
            InvalidCollectionTypeReason::ShorthandCapacityNotAllowed => {
                Self::ShorthandCapacityNotAllowed
            }
            InvalidCollectionTypeReason::ZeroCapacity => Self::ZeroCapacity,
            InvalidCollectionTypeReason::CapacityNotInt => Self::CapacityNotInt,
            InvalidCollectionTypeReason::CapacityNotConstant => Self::CapacityNotConstant,
            InvalidCollectionTypeReason::CapacityOverflow => Self::CapacityOverflow,
            InvalidCollectionTypeReason::InitializerExceedsFixedCapacity { .. } => {
                Self::InitializerExceedsFixedCapacity
            }
            InvalidCollectionTypeReason::UnprovenFixedCapacity { .. } => {
                Self::UnprovenFixedCapacity
            }
            InvalidCollectionTypeReason::EmptyImmutableFixedCollection => {
                Self::EmptyImmutableFixedCollection
            }
        }
    }

    pub(crate) fn to_reason(
        self,
        capacity: Option<usize>,
        length: Option<usize>,
    ) -> InvalidCollectionTypeReason {
        // The in-process family constructor always writes capacity for these two reasons.
        let required_capacity = || {
            capacity.unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::DiagnosticReporting,
                    "collection capacity reason is missing its capacity fact"
                )
            })
        };
        match self {
            Self::NegativeCapacity => InvalidCollectionTypeReason::NegativeCapacity,
            Self::ShorthandCapacityNotAllowed => {
                InvalidCollectionTypeReason::ShorthandCapacityNotAllowed
            }
            Self::ZeroCapacity => InvalidCollectionTypeReason::ZeroCapacity,
            Self::CapacityNotInt => InvalidCollectionTypeReason::CapacityNotInt,
            Self::CapacityNotConstant => InvalidCollectionTypeReason::CapacityNotConstant,
            Self::CapacityOverflow => InvalidCollectionTypeReason::CapacityOverflow,
            Self::InitializerExceedsFixedCapacity => {
                InvalidCollectionTypeReason::InitializerExceedsFixedCapacity {
                    capacity: required_capacity(),
                    length,
                }
            }
            Self::UnprovenFixedCapacity => InvalidCollectionTypeReason::UnprovenFixedCapacity {
                capacity: required_capacity(),
            },
            Self::EmptyImmutableFixedCollection => {
                InvalidCollectionTypeReason::EmptyImmutableFixedCollection
            }
        }
    }
}

unit_code! {
    pub(crate) enum InvalidMapTypeCode {
        UnsupportedKeyType = 1,
        ExcessiveInlineNesting = 2,
        EmptyMapKeyType = 3,
        EmptyMapValueType = 4,
        MultipleMapSeparators = 5,
        FixedCapacityNotAllowed = 6,
    }
}

impl InvalidMapTypeCode {
    pub(crate) fn of(reason: &InvalidMapTypeReason) -> Self {
        match reason {
            InvalidMapTypeReason::UnsupportedKeyType { .. } => Self::UnsupportedKeyType,
            InvalidMapTypeReason::ExcessiveInlineNesting { .. } => Self::ExcessiveInlineNesting,
            InvalidMapTypeReason::EmptyMapKeyType => Self::EmptyMapKeyType,
            InvalidMapTypeReason::EmptyMapValueType => Self::EmptyMapValueType,
            InvalidMapTypeReason::MultipleMapSeparators => Self::MultipleMapSeparators,
            InvalidMapTypeReason::FixedCapacityNotAllowed => Self::FixedCapacityNotAllowed,
        }
    }
}

unit_code! {
    pub(crate) enum InvalidReturnShapeCode {
        BareReturnWithExpectedValues = 1,
        ReturnValuesWithBareSignature = 2,
        TooManyReturnValues = 3,
        TooFewReturnValues = 4,
        MissingReturnBangValue = 5,
        FunctionMayFallThrough = 6,
        NeverBodyMayCompleteNormally = 7,
        NeverBodyReturnsToCaller = 8,
        UnannotatedFunctionAlwaysDiverges = 9,
        NeverProofDependsOnCycle = 10,
    }
}

impl InvalidReturnShapeCode {
    pub(crate) fn of(reason: &InvalidReturnShapeReason) -> Self {
        match reason {
            InvalidReturnShapeReason::BareReturnWithExpectedValues { .. } => {
                Self::BareReturnWithExpectedValues
            }
            InvalidReturnShapeReason::ReturnValuesWithBareSignature => {
                Self::ReturnValuesWithBareSignature
            }
            InvalidReturnShapeReason::TooManyReturnValues { .. } => Self::TooManyReturnValues,
            InvalidReturnShapeReason::TooFewReturnValues { .. } => Self::TooFewReturnValues,
            InvalidReturnShapeReason::MissingReturnBangValue => Self::MissingReturnBangValue,
            InvalidReturnShapeReason::FunctionMayFallThrough => Self::FunctionMayFallThrough,
            InvalidReturnShapeReason::NeverBodyMayCompleteNormally => {
                Self::NeverBodyMayCompleteNormally
            }
            InvalidReturnShapeReason::NeverBodyReturnsToCaller => Self::NeverBodyReturnsToCaller,
            InvalidReturnShapeReason::UnannotatedFunctionAlwaysDiverges => {
                Self::UnannotatedFunctionAlwaysDiverges
            }
            InvalidReturnShapeReason::NeverProofDependsOnCycle => Self::NeverProofDependsOnCycle,
        }
    }

    pub(crate) fn to_reason(
        self,
        expected_count: Option<usize>,
        provided_count: Option<usize>,
    ) -> InvalidReturnShapeReason {
        match self {
            Self::BareReturnWithExpectedValues => {
                InvalidReturnShapeReason::BareReturnWithExpectedValues {
                    expected_count: expected_count
                        .expect("bare return code stores its expected value count"),
                }
            }
            Self::ReturnValuesWithBareSignature => {
                InvalidReturnShapeReason::ReturnValuesWithBareSignature
            }
            Self::TooManyReturnValues => InvalidReturnShapeReason::TooManyReturnValues {
                expected_count: expected_count.expect("too-many code stores expected value count"),
            },
            Self::TooFewReturnValues => InvalidReturnShapeReason::TooFewReturnValues {
                expected_count: expected_count.expect("too-few code stores expected value count"),
                provided_count: provided_count.expect("too-few code stores provided value count"),
            },
            Self::MissingReturnBangValue => InvalidReturnShapeReason::MissingReturnBangValue,
            Self::FunctionMayFallThrough => InvalidReturnShapeReason::FunctionMayFallThrough,
            Self::NeverBodyMayCompleteNormally => {
                InvalidReturnShapeReason::NeverBodyMayCompleteNormally
            }
            Self::NeverBodyReturnsToCaller => InvalidReturnShapeReason::NeverBodyReturnsToCaller,
            Self::UnannotatedFunctionAlwaysDiverges => {
                InvalidReturnShapeReason::UnannotatedFunctionAlwaysDiverges
            }
            Self::NeverProofDependsOnCycle => InvalidReturnShapeReason::NeverProofDependsOnCycle,
        }
    }
}

unit_code! {
    pub(crate) enum InvalidMultiBindCode {
        ThisTargetReserved = 1,
        ExpectedTargetName = 2,
        MissingTargetAfterComma = 3,
        MissingAssignmentOperator = 4,
        InvalidTokenAfterTarget = 5,
        MissingRightHandExpression = 6,
        MultipleRightHandExpressions = 7,
        MutableTargetNeedsExplicitType = 8,
        CompileTimeMarkerOnTarget = 9,
        DuplicateTarget = 10,
        UnsupportedRhs = 11,
        ExistingTargetMutableMarker = 12,
        ExistingTargetImmutable = 13,
        ArityMismatch = 14,
        RhsNotMultiValue = 15,
        ExistingTargetNeedsPrefix = 16,
        UnknownPrefixedTarget = 17,
    }
}

impl InvalidMultiBindCode {
    /// The code for a reason. The arity counts are stored separately, so `ArityMismatch` carries no data here.
    pub(crate) fn of(reason: &InvalidMultiBindReason) -> Self {
        match reason {
            InvalidMultiBindReason::ThisTargetReserved => Self::ThisTargetReserved,
            InvalidMultiBindReason::ExpectedTargetName => Self::ExpectedTargetName,
            InvalidMultiBindReason::MissingTargetAfterComma => Self::MissingTargetAfterComma,
            InvalidMultiBindReason::MissingAssignmentOperator => Self::MissingAssignmentOperator,
            InvalidMultiBindReason::InvalidTokenAfterTarget => Self::InvalidTokenAfterTarget,
            InvalidMultiBindReason::MissingRightHandExpression => Self::MissingRightHandExpression,
            InvalidMultiBindReason::MultipleRightHandExpressions => {
                Self::MultipleRightHandExpressions
            }
            InvalidMultiBindReason::MutableTargetNeedsExplicitType => {
                Self::MutableTargetNeedsExplicitType
            }
            InvalidMultiBindReason::CompileTimeMarkerOnTarget => Self::CompileTimeMarkerOnTarget,
            InvalidMultiBindReason::DuplicateTarget => Self::DuplicateTarget,
            InvalidMultiBindReason::UnsupportedRhs => Self::UnsupportedRhs,
            InvalidMultiBindReason::ExistingTargetMutableMarker => {
                Self::ExistingTargetMutableMarker
            }
            InvalidMultiBindReason::ExistingTargetImmutable => Self::ExistingTargetImmutable,
            InvalidMultiBindReason::ExistingTargetNeedsPrefix => Self::ExistingTargetNeedsPrefix,
            InvalidMultiBindReason::UnknownPrefixedTarget => Self::UnknownPrefixedTarget,
            InvalidMultiBindReason::ArityMismatch { .. } => Self::ArityMismatch,
            InvalidMultiBindReason::RhsNotMultiValue => Self::RhsNotMultiValue,
        }
    }

    /// The reason for this code. The arity counts fill `ArityMismatch`, the only reason that reads them.
    pub(crate) fn to_reason(self, expected: usize, found: usize) -> InvalidMultiBindReason {
        match self {
            Self::ThisTargetReserved => InvalidMultiBindReason::ThisTargetReserved,
            Self::ExpectedTargetName => InvalidMultiBindReason::ExpectedTargetName,
            Self::MissingTargetAfterComma => InvalidMultiBindReason::MissingTargetAfterComma,
            Self::MissingAssignmentOperator => InvalidMultiBindReason::MissingAssignmentOperator,
            Self::InvalidTokenAfterTarget => InvalidMultiBindReason::InvalidTokenAfterTarget,
            Self::MissingRightHandExpression => InvalidMultiBindReason::MissingRightHandExpression,
            Self::MultipleRightHandExpressions => {
                InvalidMultiBindReason::MultipleRightHandExpressions
            }
            Self::MutableTargetNeedsExplicitType => {
                InvalidMultiBindReason::MutableTargetNeedsExplicitType
            }
            Self::CompileTimeMarkerOnTarget => InvalidMultiBindReason::CompileTimeMarkerOnTarget,
            Self::DuplicateTarget => InvalidMultiBindReason::DuplicateTarget,
            Self::UnsupportedRhs => InvalidMultiBindReason::UnsupportedRhs,
            Self::ExistingTargetMutableMarker => {
                InvalidMultiBindReason::ExistingTargetMutableMarker
            }
            Self::ExistingTargetImmutable => InvalidMultiBindReason::ExistingTargetImmutable,
            Self::ExistingTargetNeedsPrefix => InvalidMultiBindReason::ExistingTargetNeedsPrefix,
            Self::UnknownPrefixedTarget => InvalidMultiBindReason::UnknownPrefixedTarget,
            Self::ArityMismatch => InvalidMultiBindReason::ArityMismatch { expected, found },
            Self::RhsNotMultiValue => InvalidMultiBindReason::RhsNotMultiValue,
        }
    }
}

diagnostic_family! {
    INVALID_MULTI_BIND {
        internal: 3045,
        stable: "MOTH-RULE-0045",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid multi-bind",
        facts: [
            reason: UnitFact<InvalidMultiBindCode>,
            target_name: OptStringFact,
            expected: CountFact,
            found: CountFact,
        ],
        labels: [LabelMessageCode::PREVIOUS_DECLARATION],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidMultiBindView,
        render: render_invalid_multi_bind,
    }
}

/// The invalid-multi-bind draft for a rule-kind diagnostic. The arity counts are zero unless the reason is
/// `ArityMismatch`.
pub(crate) fn invalid_multi_bind(
    reason: InvalidMultiBindReason,
    target_name: Option<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (expected, found) = match reason {
        InvalidMultiBindReason::ArityMismatch { expected, found } => (expected, found),
        _ => (0, 0),
    };
    let code = InvalidMultiBindCode::of(&reason);
    DiagnosticDraft::with_facts(&INVALID_MULTI_BIND, span, |cursor| {
        cursor.push::<UnitFact<InvalidMultiBindCode>>(&code)?;
        cursor.push::<OptStringFact>(&target_name)?;
        cursor.push::<CountFact>(&expected)?;
        cursor.push::<CountFact>(&found)?;
        Ok(())
    })
}

/// Builds the compact map-literal diagnostic from its unit reason.
pub(crate) fn invalid_map_literal(
    reason: InvalidMapLiteralReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&INVALID_MAP_LITERAL, span, |cursor| {
        cursor.push::<UnitFact<InvalidMapLiteralReason>>(&reason)?;
        Ok(())
    })
}

pub(crate) fn invalid_collection_type(
    reason: InvalidCollectionTypeReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let code = InvalidCollectionTypeCode::of(&reason);
    let (capacity, length) = match reason {
        InvalidCollectionTypeReason::InitializerExceedsFixedCapacity { capacity, length } => {
            (Some(capacity), length)
        }
        InvalidCollectionTypeReason::UnprovenFixedCapacity { capacity } => (Some(capacity), None),
        _ => (None, None),
    };
    DiagnosticDraft::with_facts(&INVALID_COLLECTION_TYPE, span, |cursor| {
        cursor.push::<UnitFact<InvalidCollectionTypeCode>>(&code)?;
        cursor.push::<OptCountFact>(&capacity)?;
        cursor.push::<OptCountFact>(&length)?;
        Ok(())
    })
}

pub(crate) fn invalid_map_type(
    reason: InvalidMapTypeReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let code = InvalidMapTypeCode::of(&reason);
    let (key_type, depth) = match reason {
        InvalidMapTypeReason::UnsupportedKeyType { key_type } => (Some(key_type), None),
        InvalidMapTypeReason::ExcessiveInlineNesting { depth } => (None, Some(depth)),
        _ => (None, None),
    };
    DiagnosticDraft::with_facts(&INVALID_MAP_TYPE, span, |cursor| {
        cursor.push::<UnitFact<InvalidMapTypeCode>>(&code)?;
        cursor.push::<OptTypeFact>(&key_type)?;
        cursor.push::<OptCountFact>(&depth)?;
        Ok(())
    })
}

pub(crate) fn invalid_return_shape(
    reason: InvalidReturnShapeReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    invalid_return_shape_named(reason, None, span)
}

/// Build a return-shape diagnostic that names the function it belongs to.
///
/// WHAT: carries the callable's authored name alongside the same reason and span.
/// WHY: contract-shape diagnostics point at a declaration, so the message must identify which
///      function's body or omitted contract was rejected after static specialisation.
pub(crate) fn invalid_return_shape_named(
    reason: InvalidReturnShapeReason,
    function_name: Option<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let code = InvalidReturnShapeCode::of(&reason);
    let (expected_count, provided_count) = match reason {
        InvalidReturnShapeReason::BareReturnWithExpectedValues { expected_count }
        | InvalidReturnShapeReason::TooManyReturnValues { expected_count } => {
            (Some(expected_count), None)
        }
        InvalidReturnShapeReason::TooFewReturnValues {
            expected_count,
            provided_count,
        } => (Some(expected_count), Some(provided_count)),
        _ => (None, None),
    };
    DiagnosticDraft::with_facts(&INVALID_RETURN_SHAPE, span, |cursor| {
        cursor.push::<UnitFact<InvalidReturnShapeCode>>(&code)?;
        cursor.push::<OptCountFact>(&expected_count)?;
        cursor.push::<OptCountFact>(&provided_count)?;
        cursor.push::<OptStringFact>(&function_name)?;
        Ok(())
    })
}
pub(crate) fn invalid_builtin_call(
    reason: InvalidBuiltinCallReason,
    builtin_name: Option<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&INVALID_BUILTIN_CALL, span, |cursor| {
        cursor.push::<UnitFact<InvalidBuiltinCallReason>>(&reason)?;
        cursor.push::<OptStringFact>(&builtin_name)?;
        Ok(())
    })
}

pub(crate) fn invalid_copy_target(
    reason: InvalidCopyTargetReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&INVALID_COPY_TARGET, span, |cursor| {
        cursor.push::<UnitFact<InvalidCopyTargetReason>>(&reason)?;
        Ok(())
    })
}

pub(crate) fn invalid_loop_operand(
    operand: LoopOperandKind,
    found_type: TypeId,
    reason: InvalidLoopOperandReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&INVALID_LOOP_OPERAND, span, |cursor| {
        cursor.push::<UnitFact<LoopOperandKind>>(&operand)?;
        cursor.push::<TypeFact>(&found_type)?;
        cursor.push::<UnitFact<InvalidLoopOperandReason>>(&reason)?;
        Ok(())
    })
}

pub(crate) fn invalid_receiver_call(
    reason: InvalidReceiverCallReason,
    receiver_type: Option<StringId>,
    method_name: Option<StringId>,
    receiver_kind: Option<ReceiverCallKind>,
    receiver_binding_name: Option<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&INVALID_RECEIVER_CALL, span, |cursor| {
        cursor.push::<UnitFact<InvalidReceiverCallReason>>(&reason)?;
        cursor.push::<OptUnitFact<ReceiverCallKind>>(&receiver_kind)?;
        cursor.push::<OptStringFact>(&method_name)?;
        cursor.push::<OptStringFact>(&receiver_type)?;
        Ok(())
    })
    .with_string_ids(receiver_binding_name.into_iter().collect())
}

pub(crate) fn invalid_field_access(
    reason: InvalidFieldAccessReason,
    field_name: Option<StringId>,
    receiver_type: Option<TypeId>,
    known_fields: Vec<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&INVALID_FIELD_ACCESS, span, |cursor| {
        cursor.push::<UnitFact<InvalidFieldAccessReason>>(&reason)?;
        cursor.push::<OptStringFact>(&field_name)?;
        cursor.push::<OptTypeFact>(&receiver_type)?;
        Ok(())
    })
    .with_string_ids(known_fields)
}

pub(crate) fn invalid_call_shape(
    reason: InvalidCallShapeReason,
    callee_name: Option<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let code = InvalidCallShapeCode::of(&reason);
    let extra_positional_counts = match &reason {
        InvalidCallShapeReason::ExtraPositionalArgument {
            expected_count,
            provided_count,
        } => Some(CountPair {
            expected: *expected_count,
            provided: *provided_count,
        }),
        _ => None,
    };
    let (parameter_name, count, string_ids) = match reason {
        InvalidCallShapeReason::MissingArgument {
            parameter_name,
            parameter_index,
        }
        | InvalidCallShapeReason::DuplicateArgument {
            parameter_name,
            parameter_index,
        }
        | InvalidCallShapeReason::MutableAccessRequired {
            parameter_name,
            parameter_index,
        }
        | InvalidCallShapeReason::MutableAccessNotAllowed {
            parameter_name,
            parameter_index,
        }
        | InvalidCallShapeReason::MutableAccessOnNonPlace {
            parameter_name,
            parameter_index,
        } => (parameter_name, Some(parameter_index), Vec::new()),
        InvalidCallShapeReason::ExtraPositionalArgument { .. } => (None, None, Vec::new()),
        InvalidCallShapeReason::NamedArgumentNotFound {
            name,
            known_parameters,
        } => {
            let mut string_ids = Vec::with_capacity(known_parameters.len() + 1);
            string_ids.push(name);
            string_ids.extend(known_parameters);
            (None, None, string_ids)
        }
        InvalidCallShapeReason::MutableAccessOnImmutablePlace {
            parameter_name,
            parameter_index,
            binding_name,
        }
        | InvalidCallShapeReason::ImmutablePlaceMutableAccessRequired {
            parameter_name,
            parameter_index,
            binding_name,
        } => (
            parameter_name,
            Some(parameter_index),
            binding_name.into_iter().collect(),
        ),
        InvalidCallShapeReason::PositionalAfterNamed
        | InvalidCallShapeReason::NamedArgumentsNotSupported
        | InvalidCallShapeReason::NeverCallUsedAsValue
        | InvalidCallShapeReason::NeverCallHandled => (None, None, Vec::new()),
    };
    DiagnosticDraft::with_facts(&INVALID_CALL_SHAPE, span, |cursor| {
        let count = match extra_positional_counts {
            Some(pair) => Some(pair.pack()?),
            None => count,
        };
        cursor.push::<UnitFact<InvalidCallShapeCode>>(&code)?;
        cursor.push::<OptStringFact>(&callee_name)?;
        cursor.push::<OptStringFact>(&parameter_name)?;
        cursor.push::<OptCountFact>(&count)?;
        Ok(())
    })
    .with_string_ids(string_ids)
}

pub(crate) fn invalid_cast(
    reason: InvalidCastReason,
    source_type: Option<TypeId>,
    target_type: Option<TypeId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&INVALID_CAST, span, |cursor| {
        cursor.push::<UnitFact<InvalidCastReason>>(&reason)?;
        cursor.push::<OptTypeFact>(&source_type)?;
        cursor.push::<OptTypeFact>(&target_type)?;
        Ok(())
    })
}

unit_code! {
    pub(crate) enum ConversionConflictCode {
        Declaration = 1,
        Application = 2,
    }
}

unit_code! {
    pub(crate) enum UnavailableConversionCode {
        Missing = 1,
        Access = 2,
        Constant = 3,
        Parameters = 4,
        Returns = 5,
        ErrorType = 6,
        Opposite = 7,
    }
}

unit_code! {
    impl BuiltinCastFallibility {
        Infallible = 1,
        Fallible = 2,
    }
}

/// The first exact requirement the candidate method does not meet.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ConversionMismatch {
    Access,
    Constant,
    Parameters,
    Returns(Option<TypeId>),
    ErrorType(Option<TypeId>),
    Opposite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConversionAttempt {
    pub(crate) reason: UnavailableConversionCode,
    pub(crate) requested: Option<BuiltinCastFallibility>,
    pub(crate) candidate: Option<BuiltinCastFallibility>,
}

/// Catalogue order is local to the diagnostic store, not a source or interface identity.
pub(in crate::compiler_frontend::compiler_messages::diagnostics) fn cast_method_word(
    method: CoreCastTrait,
) -> u32 {
    BUILTIN_CAST_TRAIT_ROWS
        .iter()
        .position(|row| row.kind == method)
        .expect("every core cast method has a catalogue row") as u32
}

pub(in crate::compiler_frontend::compiler_messages::diagnostics) fn cast_method_from_word(
    word: u32,
) -> Option<CoreCastTrait> {
    BUILTIN_CAST_TRAIT_ROWS
        .get(word as usize)
        .map(|row| row.kind)
}

pub(crate) fn cast_conversion_method(
    target: BuiltinCastTarget,
    fallibility: BuiltinCastFallibility,
) -> CoreCastTrait {
    core_cast_trait_for_target_and_fallibility(target, fallibility).unwrap_or_else(|| {
        crate::compiler_bug!(
            CompilerStage::DiagnosticReporting,
            "source conversion diagnostics require a core cast target, found {target:?}"
        )
    })
}

/// A source conversion target, keyed by its infallible catalogue row.
pub(crate) struct CastConversionTargetFact;

impl FactCodec for CastConversionTargetFact {
    type Draft = BuiltinCastTarget;
    type Durable = BuiltinCastTarget;
    const WORDS: usize = 1;

    fn encode(target: &BuiltinCastTarget, words: &mut [u32]) -> Result<(), FactCapacityError> {
        let index = BUILTIN_CAST_TRAIT_ROWS
            .iter()
            .position(|row| {
                row.target == *target && row.fallibility == BuiltinCastFallibility::Infallible
            })
            .ok_or(FactCapacityError)?;
        words[0] = u32::try_from(index).map_err(|_| FactCapacityError)?;
        Ok(())
    }

    fn decode(words: &[u32]) -> Option<BuiltinCastTarget> {
        let row = BUILTIN_CAST_TRAIT_ROWS.get(words[0] as usize)?;
        (row.fallibility == BuiltinCastFallibility::Infallible).then_some(row.target)
    }

    fn remap_ids(_words: &mut [u32], _remap: IdRemap<'_>) -> Result<(), FactCapacityError> {
        Ok(())
    }
}

/// Combine request and candidate fallibility with the reason, leaving separate type words for
/// the concrete receiver and the result or error type that did not match.
pub(crate) struct ConversionAttemptFact;

impl FactCodec for ConversionAttemptFact {
    type Draft = ConversionAttempt;
    type Durable = ConversionAttempt;
    const WORDS: usize = 1;

    fn encode(attempt: &ConversionAttempt, words: &mut [u32]) -> Result<(), FactCapacityError> {
        let requested = attempt.requested.map_or(0, UnitCode::code);
        let candidate = attempt.candidate.map_or(0, UnitCode::code);
        words[0] = (attempt.reason.code() << 4) | (candidate << 2) | requested;
        Ok(())
    }

    fn decode(words: &[u32]) -> Option<ConversionAttempt> {
        fn fallibility(word: u32) -> Option<Option<BuiltinCastFallibility>> {
            match word {
                0 => Some(None),
                word => BuiltinCastFallibility::from_code(word).map(Some),
            }
        }

        let word = words[0];
        let reason = UnavailableConversionCode::from_code(word >> 4)?;
        let requested = fallibility(word & 0b11)?;
        let candidate = fallibility((word >> 2) & 0b11)?;
        if (reason == UnavailableConversionCode::Missing) != candidate.is_none()
            || (reason == UnavailableConversionCode::Opposite
                && (requested.is_none() || requested == candidate))
        {
            return None;
        }

        Some(ConversionAttempt {
            reason,
            requested,
            candidate,
        })
    }

    fn remap_ids(_words: &mut [u32], _remap: IdRemap<'_>) -> Result<(), FactCapacityError> {
        Ok(())
    }
}

pub(crate) fn conversion_conflict(
    source: TypeId,
    target: BuiltinCastTarget,
    applied: bool,
    site: Option<SourceSpan>,
    infallible: Option<SourceSpan>,
    fallible: Option<SourceSpan>,
) -> DiagnosticDraft {
    let reason = if applied {
        ConversionConflictCode::Application
    } else {
        ConversionConflictCode::Declaration
    };
    // Preserve both slots in fallibility order so the caller can attach an imported site's owner.
    conversion_conflict_draft(reason, source, target, site)
        .with_label(
            infallible,
            Some(LabelDraftMessage::ConversionMethod {
                method: cast_conversion_method(target, BuiltinCastFallibility::Infallible),
                receiver_type: Some(source),
            }),
        )
        .with_label(
            fallible,
            Some(LabelDraftMessage::ConversionMethod {
                method: cast_conversion_method(target, BuiltinCastFallibility::Fallible),
                receiver_type: Some(source),
            }),
        )
}

pub(crate) struct NearConversion<'a> {
    pub(crate) fallibility: BuiltinCastFallibility,
    pub(crate) mismatch: ConversionMismatch,
    pub(crate) signature: &'a FunctionSignature,
    pub(crate) evaluation: CallableEvaluation,
    pub(crate) site: Option<SourceSpan>,
}

pub(crate) fn unavailable_conversion(
    source: TypeId,
    target: BuiltinCastTarget,
    requested: Option<BuiltinCastFallibility>,
    near: Option<NearConversion<'_>>,
    site: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (reason, found_type) = match near.as_ref().map(|candidate| candidate.mismatch) {
        None => (UnavailableConversionCode::Missing, None),
        Some(ConversionMismatch::Access) => (UnavailableConversionCode::Access, None),
        Some(ConversionMismatch::Constant) => (UnavailableConversionCode::Constant, None),
        Some(ConversionMismatch::Parameters) => (UnavailableConversionCode::Parameters, None),
        Some(ConversionMismatch::Returns(found)) => (UnavailableConversionCode::Returns, found),
        Some(ConversionMismatch::ErrorType(found)) => (UnavailableConversionCode::ErrorType, found),
        Some(ConversionMismatch::Opposite) => (UnavailableConversionCode::Opposite, None),
    };
    let attempt = ConversionAttempt {
        reason,
        requested,
        candidate: near.as_ref().map(|candidate| candidate.fallibility),
    };
    let draft = unavailable_conversion_draft(attempt, source, target, found_type, site);

    let Some(candidate) = near else {
        return draft;
    };
    draft.with_label(
        candidate.site,
        Some(LabelDraftMessage::ConversionCandidate {
            method: cast_conversion_method(target, candidate.fallibility),
            receiver_type: source,
            evaluation: candidate.evaluation,
            signature: candidate.signature,
        }),
    )
}

pub(crate) fn invalid_value_receiver(
    receiver: ValueReceiverContext,
    target_count: usize,
    produced_count: usize,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&INVALID_VALUE_RECEIVER, span, |cursor| {
        cursor.push::<UnitFact<ValueReceiverContext>>(&receiver)?;
        cursor.push::<CountFact>(&target_count)?;
        cursor.push::<CountFact>(&produced_count)?;
        Ok(())
    })
}

diagnostic_family! {
    INVALID_COLLECTION_TYPE {
        internal: 1016,
        stable: "MOTH-SYNTAX-0016",
        category: DiagnosticCategory::Syntax,
        severity: DiagnosticSeverity::Error,
        title: "Invalid collection type",
        facts: [
            reason: UnitFact<InvalidCollectionTypeCode>,
            capacity: OptCountFact,
            length: OptCountFact,
        ],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidCollectionTypeView,
        render: render_invalid_collection_type,
    }
}

diagnostic_family! {
    INVALID_MAP_LITERAL {
        internal: 1033,
        stable: "MOTH-SYNTAX-0033",
        category: DiagnosticCategory::Syntax,
        severity: DiagnosticSeverity::Error,
        title: "Invalid map literal",
        facts: [reason: UnitFact<InvalidMapLiteralReason>],
        labels: [LabelMessageCode::EARLIER_MAP_KEY],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidMapLiteralView,
        render: render_invalid_map_literal,
    }
}

diagnostic_family! {
    INVALID_MAP_TYPE {
        internal: 1039,
        stable: "MOTH-SYNTAX-0016-MAP",
        category: DiagnosticCategory::Syntax,
        severity: DiagnosticSeverity::Error,
        title: "Invalid map type",
        facts: [
            reason: UnitFact<InvalidMapTypeCode>,
            key_type: OptTypeFact,
            depth: OptCountFact,
        ],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidMapTypeView,
        render: render_invalid_map_type,
    }
}

diagnostic_family! {
    INVALID_BUILTIN_CALL {
        internal: 3046,
        stable: "MOTH-RULE-0046",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid builtin call",
        facts: [
            reason: UnitFact<InvalidBuiltinCallReason>,
            builtin_name: OptStringFact,
        ],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidBuiltinCallView,
        render: render_invalid_builtin_call,
    }
}

diagnostic_family! {
    INVALID_RECEIVER_CALL {
        internal: 3047,
        stable: "MOTH-RULE-0047",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid receiver call",
        facts: [
            reason: UnitFact<InvalidReceiverCallReason>,
            receiver_kind: OptUnitFact<ReceiverCallKind>,
            method_name: OptStringFact,
            receiver_type: OptStringFact,
        ],
        labels: [],
        extra: StringIds,
        ctor: manual,
        reason_key: reason,
        view: InvalidReceiverCallView,
        render: render_invalid_receiver_call,
    }
}

/// Decodes the optional receiver binding name stored in the family string list.
pub(crate) fn invalid_receiver_call_binding_name(string_ids: &[StringId]) -> Option<StringId> {
    match string_ids {
        [] => None,
        [name] => Some(*name),
        _ => crate::compiler_bug!(
            CompilerStage::DiagnosticReporting,
            "receiver call stores at most one binding name"
        ),
    }
}

diagnostic_family! {
    INVALID_FIELD_ACCESS {
        internal: 3048,
        stable: "MOTH-RULE-0048",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid field access",
        facts: [
            reason: UnitFact<InvalidFieldAccessReason>,
            field_name: OptStringFact,
            receiver_type: OptTypeFact,
        ],
        labels: [],
        extra: StringIds,
        ctor: manual,
        reason_key: reason,
        view: InvalidFieldAccessView,
        render: render_invalid_field_access,
    }
}

diagnostic_family! {
    INVALID_CALL_SHAPE {
        internal: 3054,
        stable: "MOTH-RULE-0054",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid call shape",
        facts: [
            reason: UnitFact<InvalidCallShapeCode>,
            callee_name: OptStringFact,
            parameter_name: OptStringFact,
            count: OptCountFact,
        ],
        labels: [],
        extra: StringIds,
        ctor: manual,
        reason_key: reason,
        view: InvalidCallShapeView,
        render: render_invalid_call_shape,
    }
}

/// Decodes the call-shape string list and rebuilds the reason for its prose helper.
pub(crate) fn invalid_call_shape_reason(
    code: InvalidCallShapeCode,
    parameter_name: Option<StringId>,
    count: Option<usize>,
    string_ids: &[StringId],
) -> InvalidCallShapeReason {
    let parameter_index = || count.expect("call-shape code requires a parameter index");
    match code {
        InvalidCallShapeCode::MissingArgument => InvalidCallShapeReason::MissingArgument {
            parameter_name,
            parameter_index: parameter_index(),
        },
        InvalidCallShapeCode::ExtraPositionalArgument => {
            let CountPair { expected, provided } = CountPair::unpack(parameter_index());
            InvalidCallShapeReason::ExtraPositionalArgument {
                expected_count: expected,
                provided_count: provided,
            }
        }
        InvalidCallShapeCode::DuplicateArgument => InvalidCallShapeReason::DuplicateArgument {
            parameter_name,
            parameter_index: parameter_index(),
        },
        InvalidCallShapeCode::NamedArgumentNotFound => {
            let (name, known_parameters) = string_ids
                .split_first()
                .expect("named-argument code stores its name in the string list");
            InvalidCallShapeReason::NamedArgumentNotFound {
                name: *name,
                known_parameters: known_parameters.to_vec(),
            }
        }
        InvalidCallShapeCode::NeverCallUsedAsValue => InvalidCallShapeReason::NeverCallUsedAsValue,
        InvalidCallShapeCode::NeverCallHandled => InvalidCallShapeReason::NeverCallHandled,
        InvalidCallShapeCode::PositionalAfterNamed => InvalidCallShapeReason::PositionalAfterNamed,
        InvalidCallShapeCode::NamedArgumentsNotSupported => {
            InvalidCallShapeReason::NamedArgumentsNotSupported
        }
        InvalidCallShapeCode::MutableAccessRequired => {
            InvalidCallShapeReason::MutableAccessRequired {
                parameter_name,
                parameter_index: parameter_index(),
            }
        }
        InvalidCallShapeCode::MutableAccessNotAllowed => {
            InvalidCallShapeReason::MutableAccessNotAllowed {
                parameter_name,
                parameter_index: parameter_index(),
            }
        }
        InvalidCallShapeCode::MutableAccessOnNonPlace => {
            InvalidCallShapeReason::MutableAccessOnNonPlace {
                parameter_name,
                parameter_index: parameter_index(),
            }
        }
        InvalidCallShapeCode::MutableAccessOnImmutablePlace
        | InvalidCallShapeCode::ImmutablePlaceMutableAccessRequired => {
            let binding_name = match string_ids {
                [] => None,
                [binding_name] => Some(*binding_name),
                _ => crate::compiler_bug!(
                    CompilerStage::DiagnosticReporting,
                    "call shape stores at most one binding name"
                ),
            };
            let parameter_index = parameter_index();
            match code {
                InvalidCallShapeCode::MutableAccessOnImmutablePlace => {
                    InvalidCallShapeReason::MutableAccessOnImmutablePlace {
                        parameter_name,
                        parameter_index,
                        binding_name,
                    }
                }
                InvalidCallShapeCode::ImmutablePlaceMutableAccessRequired => {
                    InvalidCallShapeReason::ImmutablePlaceMutableAccessRequired {
                        parameter_name,
                        parameter_index,
                        binding_name,
                    }
                }
                _ => crate::compiler_bug!(
                    CompilerStage::DiagnosticReporting,
                    "the call-shape code selects a binding-name variant"
                ),
            }
        }
    }
}

diagnostic_family! {
    INVALID_RETURN_SHAPE {
        internal: 3055,
        stable: "MOTH-RULE-0055",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid return shape",
        facts: [
            reason: UnitFact<InvalidReturnShapeCode>,
            expected_count: OptCountFact,
            provided_count: OptCountFact,
            function_name: OptStringFact,
        ],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidReturnShapeView,
        render: render_invalid_return_shape,
    }
}

diagnostic_family! {
    INVALID_COPY_TARGET {
        internal: 3056,
        stable: "MOTH-RULE-0056",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid copy target",
        facts: [reason: UnitFact<InvalidCopyTargetReason>],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidCopyTargetView,
        render: render_invalid_copy_target,
    }
}

diagnostic_family! {
    INVALID_LOOP_OPERAND {
        internal: 3059,
        stable: "MOTH-RULE-0059",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid loop operand",
        facts: [
            operand: UnitFact<LoopOperandKind>,
            found_type: TypeFact,
            reason: UnitFact<InvalidLoopOperandReason>,
        ],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidLoopOperandView,
        render: render_invalid_loop_operand,
    }
}

diagnostic_family! {
    INVALID_CAST {
        internal: 3083,
        stable: "MOTH-RULE-0083",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid cast",
        facts: [
            reason: UnitFact<InvalidCastReason>,
            source_type: OptTypeFact,
            target_type: OptTypeFact,
        ],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidCastView,
        render: render_invalid_cast,
    }
}

diagnostic_family! {
    INVALID_VALUE_RECEIVER {
        internal: 3087,
        stable: "MOTH-RULE-0087",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid value receiver",
        facts: [
            receiver: UnitFact<ValueReceiverContext>,
            target_count: CountFact,
            produced_count: CountFact,
        ],
        labels: [],
        extra: None,
        ctor: manual,
        view: InvalidValueReceiverView,
        render: render_invalid_value_receiver,
    }
}

diagnostic_family! {
    CONVERSION_CONFLICT {
        internal: 3097,
        stable: "MOTH-RULE-0097",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Conversion conflict",
        facts: [
            reason: UnitFact<ConversionConflictCode>,
            source: TypeFact,
            target: CastConversionTargetFact,
        ],
        labels: [LabelMessageCode::CONVERSION_METHOD],
        extra: None,
        ctor: generated conversion_conflict_draft,
        reason_key: reason,
        view: ConversionConflictView,
        render: render_conversion_conflict,
    }
}

diagnostic_family! {
    UNAVAILABLE_CONVERSION {
        internal: 3098,
        stable: "MOTH-RULE-0098",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Unavailable conversion",
        facts: [
            attempt: ConversionAttemptFact,
            source: TypeFact,
            target: CastConversionTargetFact,
            found_type: OptTypeFact,
        ],
        labels: [LabelMessageCode::CONVERSION_CANDIDATE],
        extra: None,
        ctor: generated unavailable_conversion_draft,
        reason_key: attempt,
        view: UnavailableConversionView,
        render: render_unavailable_conversion,
    }
}

pub(in crate::compiler_frontend::compiler_messages::diagnostics) const FAMILIES: &[FamilyRow] = &[
    INVALID_MULTI_BIND,
    INVALID_COLLECTION_TYPE,
    INVALID_MAP_LITERAL,
    INVALID_MAP_TYPE,
    INVALID_BUILTIN_CALL,
    INVALID_RECEIVER_CALL,
    INVALID_FIELD_ACCESS,
    INVALID_CALL_SHAPE,
    INVALID_RETURN_SHAPE,
    INVALID_COPY_TARGET,
    INVALID_LOOP_OPERAND,
    INVALID_CAST,
    INVALID_VALUE_RECEIVER,
    CONVERSION_CONFLICT,
    UNAVAILABLE_CONVERSION,
];
