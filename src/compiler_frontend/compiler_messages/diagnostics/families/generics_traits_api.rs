//! Family rows for generics, traits and API diagnostics.
//!
//! WHAT: compact rows, constructors, typed views, and renderers for generics, traits, and API diagnostics.
//! WHY: related diagnostics share one schema table.

use super::super::schema::DiagnosticCategory;
use super::calls_data::CastConversionTargetFact;
use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastFallibility, BuiltinCastTarget,
};
use crate::compiler_frontend::builtins::casts::traits::core_cast_trait_for_target_and_fallibility;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostic_types::TypeDisplayId;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::facts::{
    CountFact, FactCapacityError, FactCodec, IdRemap, OptStringFact, OptTokenFact, OptTypeFact,
    PathFact, StringFact, TypeFact, UnitCode, UnitFact, unit_code,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::{
    LabelDraftMessage, LabelMessageCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::schema::{
    FamilyRow, diagnostic_family,
};
use crate::compiler_frontend::compiler_messages::render::{
    render_case_conflicting_public_export_route, render_duplicate_public_export,
    render_duplicate_trait_requirement, render_generic_bound_private_surface_leak,
    render_invalid_function_signature, render_invalid_generic_application,
    render_invalid_generic_instantiation, render_invalid_generic_parameter,
    render_invalid_receiver_declaration, render_invalid_this_usage,
    render_invalid_trait_conformance, render_invalid_trait_keyword_usage,
    render_numeric_family_diagnostic, render_private_type_in_exported_api, render_title_only,
    render_trait_name_used_as_type, render_trait_private_surface_leak, render_unknown_trait,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticOperator, DiagnosticSeverity, GenericApplicationErrorReason, GenericInferenceSubject,
    InvalidFunctionSignatureReason, InvalidGenericInstantiationReason,
    InvalidGenericParameterReason, InvalidReceiverDeclarationReason, InvalidThisUsageReason,
    InvalidTraitConformanceReason, InvalidTraitKeywordUsageReason, PublicGenericOwnerKind,
};
use crate::compiler_frontend::datatypes::generic_bindings::BindingConflict;
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::numeric_operators::GenericNumericError;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;

unit_code! {
    impl InvalidTraitKeywordUsageReason {
        MustOutsideTraitSyntax = 1,
        ThisOutsideTraitSyntax = 2,
    }
}

unit_code! {
    impl PublicGenericOwnerKind {
        Function = 1,
        ReceiverMethod = 2,
        Custom = 3,
    }
}

unit_code! {
    impl GenericApplicationErrorReason {
        OnNonNamedType = 1,
        EmptyArgumentList = 2,
        MissingArgumentAfterComma = 3,
        NestedApplication = 4,
    }
}

unit_code! {
    pub(crate) enum InvalidGenericParameterCode {
        EmptyParameterList = 1,
        InvalidToken = 4,
    }
}

impl InvalidGenericParameterCode {
    pub(crate) fn of(reason: &InvalidGenericParameterReason) -> Self {
        match reason {
            InvalidGenericParameterReason::EmptyParameterList => Self::EmptyParameterList,
            InvalidGenericParameterReason::InvalidToken { .. } => Self::InvalidToken,
        }
    }

    fn split(
        reason: &InvalidGenericParameterReason,
    ) -> (
        Self,
        Option<crate::compiler_frontend::compiler_messages::DiagnosticToken>,
    ) {
        match reason {
            InvalidGenericParameterReason::InvalidToken { found } => {
                (Self::InvalidToken, Some(*found))
            }
            _ => (Self::of(reason), None),
        }
    }

    pub(crate) fn to_reason(
        self,
        found: Option<crate::compiler_frontend::compiler_messages::DiagnosticToken>,
    ) -> Option<InvalidGenericParameterReason> {
        Some(match self {
            Self::EmptyParameterList => InvalidGenericParameterReason::EmptyParameterList,
            Self::InvalidToken => InvalidGenericParameterReason::InvalidToken { found: found? },
        })
    }
}

unit_code! {
    pub(crate) enum InvalidThisUsageCode {
        NotInReceiverMethod = 1,
        LoopBinding = 3,
        DeclarationBinding = 4,
        DuplicateThis = 5,
        NotFirstParameter = 6,
        OutsideTraitDeclaration = 7,
    }
}

impl InvalidThisUsageCode {
    pub(crate) fn of(reason: &InvalidThisUsageReason) -> Self {
        Self::split(*reason).0
    }

    fn split(reason: InvalidThisUsageReason) -> (Self, Option<StringId>) {
        use InvalidThisUsageReason as Reason;
        match reason {
            Reason::NotInReceiverMethod => (Self::NotInReceiverMethod, None),
            Reason::LoopBinding => (Self::LoopBinding, None),
            Reason::DeclarationBinding => (Self::DeclarationBinding, None),
            Reason::DuplicateThis { function_name } => (Self::DuplicateThis, Some(function_name)),
            Reason::NotFirstParameter { function_name } => {
                (Self::NotFirstParameter, Some(function_name))
            }
            Reason::OutsideTraitDeclaration => (Self::OutsideTraitDeclaration, None),
        }
    }

    pub(crate) fn to_reason(
        self,
        function_name: Option<StringId>,
    ) -> Option<InvalidThisUsageReason> {
        use InvalidThisUsageReason as Reason;
        Some(match self {
            Self::NotInReceiverMethod => Reason::NotInReceiverMethod,
            Self::LoopBinding => Reason::LoopBinding,
            Self::DeclarationBinding => Reason::DeclarationBinding,
            Self::DuplicateThis => Reason::DuplicateThis {
                function_name: function_name?,
            },
            Self::NotFirstParameter => Reason::NotFirstParameter {
                function_name: function_name?,
            },
            Self::OutsideTraitDeclaration => Reason::OutsideTraitDeclaration,
        })
    }
}

unit_code! {
    pub(crate) enum InvalidReceiverDeclarationCode {
        NonlocalSourceType = 2,
        BuiltinScalarType = 3,
        ExternalOpaqueType = 4,
        FieldNameConflict = 5,
        DuplicateMethod = 6,
        GenericReceiverType = 8,
        UnsupportedType = 9,
        ReceiverMethodImportOrExportNotAllowed = 10,
        GenericOwnerAlignment = 11,
        GenericParameterAlignment = 12,
        MethodSelectionRequiresPublishedNominal = 13,
        MethodSelectionForeignNominal = 14,
        MethodSelectionIsField = 15,
        MethodSelectionUnknownMethod = 16,
        DuplicateMethodSelection = 17,
        PairedFacadeMethodSelectionMismatch = 18,
    }
}

impl InvalidReceiverDeclarationCode {
    pub(crate) fn of(reason: &InvalidReceiverDeclarationReason) -> Self {
        Self::split(*reason).0
    }

    fn split(reason: InvalidReceiverDeclarationReason) -> (Self, Option<StringId>, Option<TypeId>) {
        use InvalidReceiverDeclarationReason as Reason;
        match reason {
            Reason::NonlocalSourceType => (Self::NonlocalSourceType, None, None),
            Reason::BuiltinScalarType => (Self::BuiltinScalarType, None, None),
            Reason::ExternalOpaqueType => (Self::ExternalOpaqueType, None, None),
            Reason::FieldNameConflict => (Self::FieldNameConflict, None, None),
            Reason::DuplicateMethod => (Self::DuplicateMethod, None, None),
            Reason::GenericReceiverType {
                function_name,
                type_id,
            } => (
                Self::GenericReceiverType,
                Some(function_name),
                Some(type_id),
            ),
            Reason::UnsupportedType {
                function_name,
                type_id,
            } => (Self::UnsupportedType, Some(function_name), Some(type_id)),
            Reason::ReceiverMethodImportOrExportNotAllowed => {
                (Self::ReceiverMethodImportOrExportNotAllowed, None, None)
            }
            Reason::GenericOwnerAlignment => (Self::GenericOwnerAlignment, None, None),
            Reason::GenericParameterAlignment => (Self::GenericParameterAlignment, None, None),
            Reason::MethodSelectionRequiresPublishedNominal => {
                (Self::MethodSelectionRequiresPublishedNominal, None, None)
            }
            Reason::MethodSelectionForeignNominal => {
                (Self::MethodSelectionForeignNominal, None, None)
            }
            Reason::MethodSelectionIsField => (Self::MethodSelectionIsField, None, None),
            Reason::MethodSelectionUnknownMethod => {
                (Self::MethodSelectionUnknownMethod, None, None)
            }
            Reason::DuplicateMethodSelection => (Self::DuplicateMethodSelection, None, None),
            Reason::PairedFacadeMethodSelectionMismatch => {
                (Self::PairedFacadeMethodSelectionMismatch, None, None)
            }
        }
    }
}

unit_code! {
    pub(crate) enum InvalidFunctionSignatureCode {
        MissingArrowOrColon = 1,
        UnexpectedEndAfterParameters = 2,
        MissingReturnType = 3,
        MissingTraitRequirementReturnType = 4,
        MissingColonAfterReturns = 8,
        UnexpectedArrowInReturns = 9,
        MissingCommaOrColon = 10,
        VoidNotAllowed = 11,
        MultipleErrorReturnSlots = 12,
        ErrorSlotNotLast = 13,
        GenericWhereConstraintsUnsupported = 14,
        NeverCannotCombine = 15,
    }
}

impl InvalidFunctionSignatureCode {
    pub(crate) fn of(reason: &InvalidFunctionSignatureReason) -> Self {
        Self::split(reason).0
    }

    fn split(
        reason: &InvalidFunctionSignatureReason,
    ) -> (
        Self,
        Option<crate::compiler_frontend::compiler_messages::DiagnosticToken>,
    ) {
        use InvalidFunctionSignatureReason as Reason;
        match reason {
            Reason::MissingArrowOrColon { found } => (Self::MissingArrowOrColon, Some(*found)),
            Reason::UnexpectedEndAfterParameters => (Self::UnexpectedEndAfterParameters, None),
            Reason::MissingReturnType => (Self::MissingReturnType, None),
            Reason::MissingTraitRequirementReturnType => {
                (Self::MissingTraitRequirementReturnType, None)
            }
            Reason::MissingColonAfterReturns => (Self::MissingColonAfterReturns, None),
            Reason::UnexpectedArrowInReturns => (Self::UnexpectedArrowInReturns, None),
            Reason::MissingCommaOrColon { found } => (Self::MissingCommaOrColon, Some(*found)),
            Reason::VoidNotAllowed => (Self::VoidNotAllowed, None),
            Reason::MultipleErrorReturnSlots => (Self::MultipleErrorReturnSlots, None),
            Reason::ErrorSlotNotLast => (Self::ErrorSlotNotLast, None),
            Reason::GenericWhereConstraintsUnsupported => {
                (Self::GenericWhereConstraintsUnsupported, None)
            }
            Reason::NeverCannotCombine { found } => (Self::NeverCannotCombine, Some(*found)),
        }
    }

    pub(crate) fn to_reason(
        self,
        found: Option<crate::compiler_frontend::compiler_messages::DiagnosticToken>,
    ) -> Option<InvalidFunctionSignatureReason> {
        use InvalidFunctionSignatureReason as Reason;
        Some(match self {
            Self::MissingArrowOrColon => Reason::MissingArrowOrColon { found: found? },
            Self::UnexpectedEndAfterParameters => Reason::UnexpectedEndAfterParameters,
            Self::MissingReturnType => Reason::MissingReturnType,
            Self::MissingTraitRequirementReturnType => Reason::MissingTraitRequirementReturnType,
            Self::MissingColonAfterReturns => Reason::MissingColonAfterReturns,
            Self::UnexpectedArrowInReturns => Reason::UnexpectedArrowInReturns,
            Self::MissingCommaOrColon => Reason::MissingCommaOrColon { found: found? },
            Self::VoidNotAllowed => Reason::VoidNotAllowed,
            Self::MultipleErrorReturnSlots => Reason::MultipleErrorReturnSlots,
            Self::ErrorSlotNotLast => Reason::ErrorSlotNotLast,
            Self::GenericWhereConstraintsUnsupported => Reason::GenericWhereConstraintsUnsupported,
            Self::NeverCannotCombine => Reason::NeverCannotCombine { found: found? },
        })
    }
}

unit_code! {
    impl GenericInferenceSubject {
        Function = 1,
        NominalType = 2,
    }
}

unit_code! {
    pub(crate) enum InvalidGenericInstantiationCode {
        WrongArgumentCount = 1,
        TypeDoesNotAcceptArguments = 2,
        OptionTypeSyntaxNotSupported = 3,
        ResultTypeSyntaxNotSupported = 4,
        ExternalTypeArgumentsUnsupported = 5,
        MissingTypeArguments = 6,
        CannotInferArguments = 7,
        CannotInferFunctionArguments = 8,
        ConflictingInference = 9,
        MissingTraitEvidence = 10,
        MissingNominalTraitEvidence = 11,
        RecursiveFunctionInstantiation = 12,
        ExplicitCallTypeArgumentsUnsupported = 13,
        GenericFunctionValueDeferred = 14,
    }
}

impl InvalidGenericInstantiationCode {
    pub(crate) fn of(reason: &InvalidGenericInstantiationReason) -> Self {
        use InvalidGenericInstantiationReason as Reason;
        match reason {
            Reason::WrongArgumentCount { .. } => Self::WrongArgumentCount,
            Reason::TypeDoesNotAcceptArguments => Self::TypeDoesNotAcceptArguments,
            Reason::OptionTypeSyntaxNotSupported => Self::OptionTypeSyntaxNotSupported,
            Reason::ResultTypeSyntaxNotSupported => Self::ResultTypeSyntaxNotSupported,
            Reason::ExternalTypeArgumentsUnsupported => Self::ExternalTypeArgumentsUnsupported,
            Reason::MissingTypeArguments => Self::MissingTypeArguments,
            Reason::CannotInferArguments { .. } => Self::CannotInferArguments,
            Reason::CannotInferFunctionArguments { .. } => Self::CannotInferFunctionArguments,
            Reason::ConflictingInference { .. } => Self::ConflictingInference,
            Reason::MissingTraitEvidence { .. } => Self::MissingTraitEvidence,
            Reason::MissingNominalTraitEvidence { .. } => Self::MissingNominalTraitEvidence,
            Reason::RecursiveFunctionInstantiation => Self::RecursiveFunctionInstantiation,
            Reason::ExplicitCallTypeArgumentsUnsupported => {
                Self::ExplicitCallTypeArgumentsUnsupported
            }
            Reason::GenericFunctionValueDeferred => Self::GenericFunctionValueDeferred,
        }
    }
}

/// WHAT: one generic-instantiation reason shape, parameterized by raw or captured type identity.
/// WHY: the family uses four words across several layouts, so each code determines its typed words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GenericInstantiationShape<Type> {
    WrongArgumentCount {
        type_name: Option<StringId>,
        expected: usize,
        found: usize,
    },
    TypeDoesNotAcceptArguments {
        type_name: Option<StringId>,
    },
    OptionTypeSyntaxNotSupported {
        type_name: Option<StringId>,
    },
    ResultTypeSyntaxNotSupported {
        type_name: Option<StringId>,
    },
    ExternalTypeArgumentsUnsupported {
        type_name: Option<StringId>,
    },
    MissingTypeArguments {
        type_name: Option<StringId>,
    },
    CannotInferArguments {
        type_name: Option<StringId>,
    },
    CannotInferFunctionArguments {
        type_name: Option<StringId>,
    },
    ConflictingInference {
        subject: GenericInferenceSubject,
        existing_type: Type,
        replacement_type: Type,
    },
    MissingTraitEvidence {
        type_name: Option<StringId>,
        concrete_type: Type,
    },
    MissingNominalTraitEvidence {
        type_name: Option<StringId>,
        concrete_type: Type,
    },
    RecursiveFunctionInstantiation {
        type_name: Option<StringId>,
    },
    ExplicitCallTypeArgumentsUnsupported {
        type_name: Option<StringId>,
    },
    GenericFunctionValueDeferred {
        type_name: Option<StringId>,
    },
}

impl<Type> GenericInstantiationShape<Type> {
    pub(crate) fn code(&self) -> InvalidGenericInstantiationCode {
        match self {
            Self::WrongArgumentCount { .. } => InvalidGenericInstantiationCode::WrongArgumentCount,
            Self::TypeDoesNotAcceptArguments { .. } => {
                InvalidGenericInstantiationCode::TypeDoesNotAcceptArguments
            }
            Self::OptionTypeSyntaxNotSupported { .. } => {
                InvalidGenericInstantiationCode::OptionTypeSyntaxNotSupported
            }
            Self::ResultTypeSyntaxNotSupported { .. } => {
                InvalidGenericInstantiationCode::ResultTypeSyntaxNotSupported
            }
            Self::ExternalTypeArgumentsUnsupported { .. } => {
                InvalidGenericInstantiationCode::ExternalTypeArgumentsUnsupported
            }
            Self::MissingTypeArguments { .. } => {
                InvalidGenericInstantiationCode::MissingTypeArguments
            }
            Self::CannotInferArguments { .. } => {
                InvalidGenericInstantiationCode::CannotInferArguments
            }
            Self::CannotInferFunctionArguments { .. } => {
                InvalidGenericInstantiationCode::CannotInferFunctionArguments
            }
            Self::ConflictingInference { .. } => {
                InvalidGenericInstantiationCode::ConflictingInference
            }
            Self::MissingTraitEvidence { .. } => {
                InvalidGenericInstantiationCode::MissingTraitEvidence
            }
            Self::MissingNominalTraitEvidence { .. } => {
                InvalidGenericInstantiationCode::MissingNominalTraitEvidence
            }
            Self::RecursiveFunctionInstantiation { .. } => {
                InvalidGenericInstantiationCode::RecursiveFunctionInstantiation
            }
            Self::ExplicitCallTypeArgumentsUnsupported { .. } => {
                InvalidGenericInstantiationCode::ExplicitCallTypeArgumentsUnsupported
            }
            Self::GenericFunctionValueDeferred { .. } => {
                InvalidGenericInstantiationCode::GenericFunctionValueDeferred
            }
        }
    }

    pub(crate) fn type_name(&self) -> Option<StringId> {
        match self {
            Self::WrongArgumentCount { type_name, .. }
            | Self::TypeDoesNotAcceptArguments { type_name }
            | Self::OptionTypeSyntaxNotSupported { type_name }
            | Self::ResultTypeSyntaxNotSupported { type_name }
            | Self::ExternalTypeArgumentsUnsupported { type_name }
            | Self::MissingTypeArguments { type_name }
            | Self::CannotInferArguments { type_name }
            | Self::CannotInferFunctionArguments { type_name }
            | Self::MissingTraitEvidence { type_name, .. }
            | Self::MissingNominalTraitEvidence { type_name, .. }
            | Self::RecursiveFunctionInstantiation { type_name }
            | Self::ExplicitCallTypeArgumentsUnsupported { type_name }
            | Self::GenericFunctionValueDeferred { type_name } => *type_name,
            Self::ConflictingInference { .. } => None,
        }
    }
}

/// Stores the reason tag and variant words; dynamic type words are limited to positions 2 and 3.
pub(crate) struct GenericInstantiationFact;

impl FactCodec for GenericInstantiationFact {
    type Draft = GenericInstantiationShape<TypeId>;
    type Durable = GenericInstantiationShape<TypeDisplayId>;
    const WORDS: usize = 4;
    const PENDING_MASK: u8 = 0b1100;

    fn pending_mask(draft: &Self::Draft) -> u8 {
        match draft {
            GenericInstantiationShape::ConflictingInference { .. } => 0b1100,
            GenericInstantiationShape::MissingTraitEvidence { .. }
            | GenericInstantiationShape::MissingNominalTraitEvidence { .. } => 0b0100,
            _ => 0,
        }
    }

    fn encode(draft: &Self::Draft, words: &mut [u32]) -> Result<(), FactCapacityError> {
        words.fill(0);
        UnitFact::<InvalidGenericInstantiationCode>::encode(&draft.code(), &mut words[0..1])?;
        match draft {
            GenericInstantiationShape::WrongArgumentCount {
                type_name,
                expected,
                found,
            } => {
                CountFact::encode(expected, &mut words[1..2])?;
                CountFact::encode(found, &mut words[2..3])?;
                OptStringFact::encode(type_name, &mut words[3..4])?;
            }
            GenericInstantiationShape::ConflictingInference {
                subject,
                existing_type,
                replacement_type,
            } => {
                UnitFact::<GenericInferenceSubject>::encode(subject, &mut words[1..2])?;
                TypeFact::encode(existing_type, &mut words[2..3])?;
                TypeFact::encode(replacement_type, &mut words[3..4])?;
            }
            GenericInstantiationShape::MissingTraitEvidence {
                type_name,
                concrete_type,
            }
            | GenericInstantiationShape::MissingNominalTraitEvidence {
                type_name,
                concrete_type,
            } => {
                OptStringFact::encode(type_name, &mut words[1..2])?;
                TypeFact::encode(concrete_type, &mut words[2..3])?;
            }
            shape => {
                let type_name = shape.type_name();
                OptStringFact::encode(&type_name, &mut words[1..2])?;
            }
        }
        Ok(())
    }

    fn decode(words: &[u32]) -> Option<Self::Durable> {
        let code = InvalidGenericInstantiationCode::from_code(*words.first()?)?;
        match code {
            InvalidGenericInstantiationCode::WrongArgumentCount => {
                Some(GenericInstantiationShape::WrongArgumentCount {
                    expected: CountFact::decode(words.get(1..2)?)?,
                    found: CountFact::decode(words.get(2..3)?)?,
                    type_name: OptStringFact::decode(words.get(3..4)?)?,
                })
            }
            InvalidGenericInstantiationCode::ConflictingInference => {
                Some(GenericInstantiationShape::ConflictingInference {
                    subject: UnitFact::<GenericInferenceSubject>::decode(words.get(1..2)?)?,
                    existing_type: TypeFact::decode(words.get(2..3)?)?,
                    replacement_type: TypeFact::decode(words.get(3..4)?)?,
                })
            }
            InvalidGenericInstantiationCode::MissingTraitEvidence => {
                Some(GenericInstantiationShape::MissingTraitEvidence {
                    type_name: OptStringFact::decode(words.get(1..2)?)?,
                    concrete_type: TypeFact::decode(words.get(2..3)?)?,
                })
            }
            InvalidGenericInstantiationCode::MissingNominalTraitEvidence => {
                Some(GenericInstantiationShape::MissingNominalTraitEvidence {
                    type_name: OptStringFact::decode(words.get(1..2)?)?,
                    concrete_type: TypeFact::decode(words.get(2..3)?)?,
                })
            }
            code => {
                let type_name = OptStringFact::decode(words.get(1..2)?)?;
                Some(match code {
                    InvalidGenericInstantiationCode::TypeDoesNotAcceptArguments => {
                        GenericInstantiationShape::TypeDoesNotAcceptArguments { type_name }
                    }
                    InvalidGenericInstantiationCode::OptionTypeSyntaxNotSupported => {
                        GenericInstantiationShape::OptionTypeSyntaxNotSupported { type_name }
                    }
                    InvalidGenericInstantiationCode::ResultTypeSyntaxNotSupported => {
                        GenericInstantiationShape::ResultTypeSyntaxNotSupported { type_name }
                    }
                    InvalidGenericInstantiationCode::ExternalTypeArgumentsUnsupported => {
                        GenericInstantiationShape::ExternalTypeArgumentsUnsupported { type_name }
                    }
                    InvalidGenericInstantiationCode::MissingTypeArguments => {
                        GenericInstantiationShape::MissingTypeArguments { type_name }
                    }
                    InvalidGenericInstantiationCode::CannotInferArguments => {
                        GenericInstantiationShape::CannotInferArguments { type_name }
                    }
                    InvalidGenericInstantiationCode::CannotInferFunctionArguments => {
                        GenericInstantiationShape::CannotInferFunctionArguments { type_name }
                    }
                    InvalidGenericInstantiationCode::RecursiveFunctionInstantiation => {
                        GenericInstantiationShape::RecursiveFunctionInstantiation { type_name }
                    }
                    InvalidGenericInstantiationCode::ExplicitCallTypeArgumentsUnsupported => {
                        GenericInstantiationShape::ExplicitCallTypeArgumentsUnsupported {
                            type_name,
                        }
                    }
                    InvalidGenericInstantiationCode::GenericFunctionValueDeferred => {
                        GenericInstantiationShape::GenericFunctionValueDeferred { type_name }
                    }
                    InvalidGenericInstantiationCode::WrongArgumentCount
                    | InvalidGenericInstantiationCode::ConflictingInference
                    | InvalidGenericInstantiationCode::MissingTraitEvidence
                    | InvalidGenericInstantiationCode::MissingNominalTraitEvidence => {
                        crate::compiler_bug!(
                            CompilerStage::DiagnosticReporting,
                            "specialized generic-instantiation codes were decoded above"
                        )
                    }
                })
            }
        }
    }

    fn remap_ids(words: &mut [u32], remap: IdRemap<'_>) -> Result<(), FactCapacityError> {
        let code = InvalidGenericInstantiationCode::from_code(words[0])
            .expect("a stored generic instantiation names a valid code");
        match code {
            // Two count words precede the type name in a wrong-argument-count shape.
            InvalidGenericInstantiationCode::WrongArgumentCount => {
                OptStringFact::remap_ids(&mut words[3..4], remap)
            }
            // Inference evidence holds unit and type words only.
            InvalidGenericInstantiationCode::ConflictingInference => Ok(()),
            // Every other shape keeps its optional type name in word 1.
            _ => OptStringFact::remap_ids(&mut words[1..2], remap),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GenericInstantiationExtra<'a> {
    None,
    MissingParameters(&'a [StringId]),
    ConflictingInference {
        parameter_name: StringId,
        type_name: Option<StringId>,
    },
    MissingTraitEvidence {
        parameter_name: StringId,
        trait_name: StringId,
        // A builtin conversion bound has no user-implementable receiver member.
        member_name: Option<StringId>,
    },
}

/// Decodes the variant's StringIds suffix: missing parameters, inference names or no suffix.
pub(crate) fn decode_generic_instantiation_extra(
    code: InvalidGenericInstantiationCode,
    ids: &[StringId],
) -> Option<GenericInstantiationExtra<'_>> {
    use GenericInstantiationExtra as Extra;
    use InvalidGenericInstantiationCode as Code;
    match (code, ids) {
        (Code::CannotInferArguments | Code::CannotInferFunctionArguments, ids) => {
            Some(Extra::MissingParameters(ids))
        }
        (Code::ConflictingInference, [parameter_name]) => Some(Extra::ConflictingInference {
            parameter_name: *parameter_name,
            type_name: None,
        }),
        (Code::ConflictingInference, [parameter_name, type_name]) => {
            Some(Extra::ConflictingInference {
                parameter_name: *parameter_name,
                type_name: Some(*type_name),
            })
        }
        (
            Code::MissingTraitEvidence | Code::MissingNominalTraitEvidence,
            [parameter_name, trait_name, member @ ..],
        ) if member.len() <= 1 => Some(Extra::MissingTraitEvidence {
            parameter_name: *parameter_name,
            trait_name: *trait_name,
            member_name: member.first().copied(),
        }),
        (_, []) => Some(Extra::None),
        _ => None,
    }
}

fn split_generic_instantiation(
    type_name: Option<StringId>,
    reason: InvalidGenericInstantiationReason,
) -> (GenericInstantiationShape<TypeId>, Vec<StringId>) {
    use InvalidGenericInstantiationReason as Reason;
    let mut ids = Vec::new();
    let shape = match reason {
        Reason::WrongArgumentCount { expected, found } => {
            GenericInstantiationShape::WrongArgumentCount {
                type_name,
                expected,
                found,
            }
        }
        Reason::TypeDoesNotAcceptArguments => {
            GenericInstantiationShape::TypeDoesNotAcceptArguments { type_name }
        }
        Reason::OptionTypeSyntaxNotSupported => {
            GenericInstantiationShape::OptionTypeSyntaxNotSupported { type_name }
        }
        Reason::ResultTypeSyntaxNotSupported => {
            GenericInstantiationShape::ResultTypeSyntaxNotSupported { type_name }
        }
        Reason::ExternalTypeArgumentsUnsupported => {
            GenericInstantiationShape::ExternalTypeArgumentsUnsupported { type_name }
        }
        Reason::MissingTypeArguments => {
            GenericInstantiationShape::MissingTypeArguments { type_name }
        }
        Reason::CannotInferArguments { missing_parameters } => {
            ids = missing_parameters;
            GenericInstantiationShape::CannotInferArguments { type_name }
        }
        Reason::CannotInferFunctionArguments { missing_parameters } => {
            ids = missing_parameters;
            GenericInstantiationShape::CannotInferFunctionArguments { type_name }
        }
        Reason::ConflictingInference {
            subject,
            parameter_name,
            existing_type_id,
            replacement_type_id,
            ..
        } => {
            ids.push(parameter_name);
            if let Some(type_name) = type_name {
                ids.push(type_name);
            }
            GenericInstantiationShape::ConflictingInference {
                subject,
                existing_type: existing_type_id,
                replacement_type: replacement_type_id,
            }
        }
        Reason::MissingTraitEvidence {
            parameter_name,
            trait_name,
            concrete_type_id,
            member_name,
        } => {
            ids.extend([parameter_name, trait_name]);
            ids.extend(member_name);
            GenericInstantiationShape::MissingTraitEvidence {
                type_name,
                concrete_type: concrete_type_id,
            }
        }
        Reason::MissingNominalTraitEvidence {
            parameter_name,
            trait_name,
            concrete_type_id,
            member_name,
        } => {
            ids.extend([parameter_name, trait_name]);
            ids.extend(member_name);
            GenericInstantiationShape::MissingNominalTraitEvidence {
                type_name,
                concrete_type: concrete_type_id,
            }
        }
        Reason::RecursiveFunctionInstantiation => {
            GenericInstantiationShape::RecursiveFunctionInstantiation { type_name }
        }
        Reason::ExplicitCallTypeArgumentsUnsupported => {
            GenericInstantiationShape::ExplicitCallTypeArgumentsUnsupported { type_name }
        }
        Reason::GenericFunctionValueDeferred => {
            GenericInstantiationShape::GenericFunctionValueDeferred { type_name }
        }
    };
    (shape, ids)
}

diagnostic_family! {
    INVALID_GENERIC_INSTANTIATION {
        internal: 3057,
        stable: "MOTH-RULE-0057",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid generic instantiation",
        facts: [shape: GenericInstantiationFact],
        labels: [LabelMessageCode::GENERIC_INFERENCE_PREVIOUS_EVIDENCE, LabelMessageCode::TRAIT_REQUIREMENT_SITE],
        extra: StringIds,
        ctor: manual,
        reason_key: shape,
        view: InvalidGenericInstantiationView,
        render: render_invalid_generic_instantiation,
    }
}

diagnostic_family! {
    INVALID_GENERIC_APPLICATION {
        internal: 1015,
        stable: "MOTH-SYNTAX-0015",
        category: DiagnosticCategory::Syntax,
        severity: DiagnosticSeverity::Error,
        title: "Invalid generic application",
        facts: [reason: UnitFact<GenericApplicationErrorReason>],
        labels: [],
        extra: None,
        ctor: generated invalid_generic_application,
        reason_key: reason,
        view: InvalidGenericApplicationView,
        render: render_invalid_generic_application,
    }
}

diagnostic_family! {
    INVALID_GENERIC_PARAMETER {
        internal: 1020,
        stable: "MOTH-SYNTAX-0020",
        category: DiagnosticCategory::Syntax,
        severity: DiagnosticSeverity::Error,
        title: "Invalid generic parameter",
        facts: [code: UnitFact<InvalidGenericParameterCode>, found: OptTokenFact],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: code,
        view: InvalidGenericParameterView,
        render: render_invalid_generic_parameter,
    }
}

diagnostic_family! {
    INVALID_THIS_USAGE {
        internal: 3040,
        stable: "MOTH-RULE-0040",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid this usage",
        facts: [code: UnitFact<InvalidThisUsageCode>, function_name: OptStringFact],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: code,
        view: InvalidThisUsageView,
        render: render_invalid_this_usage,
    }
}

diagnostic_family! {
    INVALID_RECEIVER_DECLARATION {
        internal: 3041,
        stable: "MOTH-RULE-0041",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid receiver declaration",
        facts: [
            code: UnitFact<InvalidReceiverDeclarationCode>,
            function_name: OptStringFact,
            type_id: OptTypeFact,
        ],
        labels: [LabelMessageCode::PREVIOUS_DECLARATION],
        extra: None,
        ctor: manual,
        reason_key: code,
        view: InvalidReceiverDeclarationView,
        render: render_invalid_receiver_declaration,
    }
}

diagnostic_family! {
    INVALID_FUNCTION_SIGNATURE {
        internal: 3062,
        stable: "MOTH-RULE-0062",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid function signature",
        facts: [code: UnitFact<InvalidFunctionSignatureCode>, found: OptTokenFact],
        labels: [LabelMessageCode::PREVIOUS_DECLARATION],
        extra: None,
        ctor: manual,
        reason_key: code,
        view: InvalidFunctionSignatureView,
        render: render_invalid_function_signature,
    }
}

diagnostic_family! {
    UNKNOWN_TRAIT {
        internal: 3069,
        stable: "MOTH-RULE-0069",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Unknown trait",
        facts: [name: StringFact],
        labels: [],
        extra: None,
        ctor: generated unknown_trait,
        view: UnknownTraitView,
        render: render_unknown_trait,
    }
}

diagnostic_family! {
    DUPLICATE_TRAIT_REQUIREMENT {
        internal: 3070,
        stable: "MOTH-RULE-0070",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Duplicate trait requirement",
        facts: [trait_name: StringFact, requirement_name: StringFact],
        labels: [LabelMessageCode::PREVIOUS_DECLARATION],
        extra: None,
        ctor: manual,
        view: DuplicateTraitRequirementView,
        render: render_duplicate_trait_requirement,
    }
}

diagnostic_family! {
    TRAIT_PRIVATE_SURFACE_LEAK {
        internal: 3071,
        stable: "MOTH-RULE-0071",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Private type exposed by trait",
        facts: [trait_name: StringFact, surface_type: TypeFact],
        labels: [],
        extra: None,
        ctor: generated trait_private_surface_leak,
        view: TraitPrivateSurfaceLeakView,
        render: render_trait_private_surface_leak,
    }
}

unit_code! {
    pub(crate) enum InvalidTraitConformanceCode {

        MissingMethod = 10,
        ReceiverMutabilityMismatch = 11,
        ParameterCountMismatch = 12,
        ParameterModeMismatch = 13,
        ParameterTypeMismatch = 15,
        ReturnCountMismatch = 16,
        ReturnTypeMismatch = 17,
        ReturnChannelMismatch = 18,
        InferredFailureInInfallibleCast = 19,
        ReturnContractMismatch = 20,
        CallbackAccessMismatch = 21,
        CallbackGuaranteeMismatch = 22,
        FieldTypeMismatch = 23,
        MethodInsteadOfField = 24,
        FieldInsteadOfMethod = 25,
    }
}

impl InvalidTraitConformanceCode {
    pub(crate) fn of(reason: &InvalidTraitConformanceReason) -> Self {
        use InvalidTraitConformanceReason as Reason;
        match reason {
            Reason::MissingMethod { .. } => Self::MissingMethod,
            Reason::MethodInsteadOfField { .. } => Self::MethodInsteadOfField,
            Reason::FieldInsteadOfMethod { .. } => Self::FieldInsteadOfMethod,
            Reason::FieldTypeMismatch { .. } => Self::FieldTypeMismatch,
            Reason::ReceiverMutabilityMismatch { .. } => Self::ReceiverMutabilityMismatch,
            Reason::ParameterCountMismatch { .. } => Self::ParameterCountMismatch,
            Reason::ParameterModeMismatch { .. } => Self::ParameterModeMismatch,
            Reason::CallbackAccessMismatch { .. } => Self::CallbackAccessMismatch,
            Reason::CallbackGuaranteeMismatch { .. } => Self::CallbackGuaranteeMismatch,
            Reason::ParameterTypeMismatch { .. } => Self::ParameterTypeMismatch,
            Reason::ReturnCountMismatch { .. } => Self::ReturnCountMismatch,
            Reason::ReturnTypeMismatch { .. } => Self::ReturnTypeMismatch,
            Reason::ReturnChannelMismatch { .. } => Self::ReturnChannelMismatch,
            Reason::ReturnContractMismatch { .. } => Self::ReturnContractMismatch,
        }
    }
}

/// Word 0 stores the reason code. The conformance checks use the remaining words for indexes,
/// counts and types. Member kind and field type mismatches store the applied receiver in word 1.
/// The conversion effect check uses word 1 for the target and word 2 for the exact receiver type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InvalidTraitConformanceShape<Type> {
    MissingMethod,
    MethodInsteadOfField {
        receiver_type: Type,
    },
    FieldInsteadOfMethod {
        receiver_type: Type,
    },
    FieldTypeMismatch {
        receiver_type: Type,
        expected_type: Type,
        found_type: Type,
    },
    ReceiverMutabilityMismatch,
    ParameterCountMismatch {
        expected: usize,
        found: usize,
    },
    ParameterModeMismatch {
        parameter_index: usize,
    },
    CallbackAccessMismatch {
        parameter_index: usize,
    },
    CallbackGuaranteeMismatch {
        parameter_index: usize,
    },
    ParameterTypeMismatch {
        parameter_index: usize,
        expected_type: Type,
        found_type: Type,
    },
    ReturnCountMismatch {
        expected: usize,
        found: usize,
    },
    ReturnTypeMismatch {
        return_index: usize,
        expected_type: Type,
        found_type: Type,
    },
    ReturnChannelMismatch {
        return_index: usize,
    },
    ReturnContractMismatch,
    InferredFailureInInfallibleCast {
        receiver_type: Type,
        target: BuiltinCastTarget,
    },
}

impl<Type> InvalidTraitConformanceShape<Type> {
    pub(crate) fn code(&self) -> InvalidTraitConformanceCode {
        use InvalidTraitConformanceShape as Shape;
        match self {
            Shape::MissingMethod => InvalidTraitConformanceCode::MissingMethod,
            Shape::MethodInsteadOfField { .. } => InvalidTraitConformanceCode::MethodInsteadOfField,
            Shape::FieldInsteadOfMethod { .. } => InvalidTraitConformanceCode::FieldInsteadOfMethod,
            Shape::FieldTypeMismatch { .. } => InvalidTraitConformanceCode::FieldTypeMismatch,
            Shape::ReceiverMutabilityMismatch => {
                InvalidTraitConformanceCode::ReceiverMutabilityMismatch
            }
            Shape::ParameterCountMismatch { .. } => {
                InvalidTraitConformanceCode::ParameterCountMismatch
            }
            Shape::ParameterModeMismatch { .. } => {
                InvalidTraitConformanceCode::ParameterModeMismatch
            }
            Shape::CallbackAccessMismatch { .. } => {
                InvalidTraitConformanceCode::CallbackAccessMismatch
            }
            Shape::CallbackGuaranteeMismatch { .. } => {
                InvalidTraitConformanceCode::CallbackGuaranteeMismatch
            }
            Shape::ParameterTypeMismatch { .. } => {
                InvalidTraitConformanceCode::ParameterTypeMismatch
            }
            Shape::ReturnCountMismatch { .. } => InvalidTraitConformanceCode::ReturnCountMismatch,
            Shape::ReturnTypeMismatch { .. } => InvalidTraitConformanceCode::ReturnTypeMismatch,
            Shape::ReturnChannelMismatch { .. } => {
                InvalidTraitConformanceCode::ReturnChannelMismatch
            }
            Shape::ReturnContractMismatch => InvalidTraitConformanceCode::ReturnContractMismatch,
            Shape::InferredFailureInInfallibleCast { .. } => {
                InvalidTraitConformanceCode::InferredFailureInInfallibleCast
            }
        }
    }
}

/// Stores the reason code and the variant's index, counts or types.
pub(crate) struct InvalidTraitConformanceFact;

impl FactCodec for InvalidTraitConformanceFact {
    type Draft = InvalidTraitConformanceShape<TypeId>;
    type Durable = InvalidTraitConformanceShape<TypeDisplayId>;
    const WORDS: usize = 4;
    const PENDING_MASK: u8 = 0b1110;

    fn pending_mask(draft: &Self::Draft) -> u8 {
        match draft {
            InvalidTraitConformanceShape::MethodInsteadOfField { .. }
            | InvalidTraitConformanceShape::FieldInsteadOfMethod { .. } => 0b0010,
            InvalidTraitConformanceShape::FieldTypeMismatch { .. } => 0b1110,
            InvalidTraitConformanceShape::ParameterTypeMismatch { .. }
            | InvalidTraitConformanceShape::ReturnTypeMismatch { .. } => 0b1100,
            InvalidTraitConformanceShape::InferredFailureInInfallibleCast { .. } => 0b0100,
            _ => 0,
        }
    }

    fn encode(draft: &Self::Draft, words: &mut [u32]) -> Result<(), FactCapacityError> {
        words.fill(0);
        UnitFact::<InvalidTraitConformanceCode>::encode(&draft.code(), &mut words[0..1])?;
        match draft {
            InvalidTraitConformanceShape::MethodInsteadOfField { receiver_type }
            | InvalidTraitConformanceShape::FieldInsteadOfMethod { receiver_type } => {
                TypeFact::encode(receiver_type, &mut words[1..2])?;
            }
            InvalidTraitConformanceShape::FieldTypeMismatch {
                receiver_type,
                expected_type,
                found_type,
            } => {
                TypeFact::encode(receiver_type, &mut words[1..2])?;
                TypeFact::encode(expected_type, &mut words[2..3])?;
                TypeFact::encode(found_type, &mut words[3..4])?;
            }
            InvalidTraitConformanceShape::ParameterCountMismatch { expected, found }
            | InvalidTraitConformanceShape::ReturnCountMismatch { expected, found } => {
                CountFact::encode(expected, &mut words[1..2])?;
                CountFact::encode(found, &mut words[2..3])?;
            }
            InvalidTraitConformanceShape::ParameterModeMismatch { parameter_index }
            | InvalidTraitConformanceShape::CallbackAccessMismatch { parameter_index }
            | InvalidTraitConformanceShape::CallbackGuaranteeMismatch { parameter_index } => {
                CountFact::encode(parameter_index, &mut words[1..2])?;
            }
            InvalidTraitConformanceShape::ParameterTypeMismatch {
                parameter_index,
                expected_type,
                found_type,
            } => {
                CountFact::encode(parameter_index, &mut words[1..2])?;
                TypeFact::encode(expected_type, &mut words[2..3])?;
                TypeFact::encode(found_type, &mut words[3..4])?;
            }
            InvalidTraitConformanceShape::ReturnTypeMismatch {
                return_index,
                expected_type,
                found_type,
            } => {
                CountFact::encode(return_index, &mut words[1..2])?;
                TypeFact::encode(expected_type, &mut words[2..3])?;
                TypeFact::encode(found_type, &mut words[3..4])?;
            }
            InvalidTraitConformanceShape::ReturnChannelMismatch { return_index } => {
                CountFact::encode(return_index, &mut words[1..2])?;
            }
            InvalidTraitConformanceShape::InferredFailureInInfallibleCast {
                receiver_type,
                target,
            } => {
                CastConversionTargetFact::encode(target, &mut words[1..2])?;
                TypeFact::encode(receiver_type, &mut words[2..3])?;
            }
            _ => {}
        }
        Ok(())
    }

    fn decode(words: &[u32]) -> Option<Self::Durable> {
        use InvalidTraitConformanceCode as Code;
        use InvalidTraitConformanceShape as Shape;
        let code = Code::from_code(*words.first()?)?;
        Some(match code {
            Code::MissingMethod => Shape::MissingMethod,
            Code::MethodInsteadOfField => Shape::MethodInsteadOfField {
                receiver_type: TypeFact::decode(words.get(1..2)?)?,
            },
            Code::FieldInsteadOfMethod => Shape::FieldInsteadOfMethod {
                receiver_type: TypeFact::decode(words.get(1..2)?)?,
            },
            Code::FieldTypeMismatch => Shape::FieldTypeMismatch {
                receiver_type: TypeFact::decode(words.get(1..2)?)?,
                expected_type: TypeFact::decode(words.get(2..3)?)?,
                found_type: TypeFact::decode(words.get(3..4)?)?,
            },
            Code::ReceiverMutabilityMismatch => Shape::ReceiverMutabilityMismatch,
            Code::ParameterCountMismatch => Shape::ParameterCountMismatch {
                expected: CountFact::decode(words.get(1..2)?)?,
                found: CountFact::decode(words.get(2..3)?)?,
            },
            Code::ParameterModeMismatch => Shape::ParameterModeMismatch {
                parameter_index: CountFact::decode(words.get(1..2)?)?,
            },
            Code::CallbackAccessMismatch => Shape::CallbackAccessMismatch {
                parameter_index: CountFact::decode(words.get(1..2)?)?,
            },
            Code::CallbackGuaranteeMismatch => Shape::CallbackGuaranteeMismatch {
                parameter_index: CountFact::decode(words.get(1..2)?)?,
            },
            Code::ParameterTypeMismatch => Shape::ParameterTypeMismatch {
                parameter_index: CountFact::decode(words.get(1..2)?)?,
                expected_type: TypeFact::decode(words.get(2..3)?)?,
                found_type: TypeFact::decode(words.get(3..4)?)?,
            },
            Code::ReturnCountMismatch => Shape::ReturnCountMismatch {
                expected: CountFact::decode(words.get(1..2)?)?,
                found: CountFact::decode(words.get(2..3)?)?,
            },
            Code::ReturnTypeMismatch => Shape::ReturnTypeMismatch {
                return_index: CountFact::decode(words.get(1..2)?)?,
                expected_type: TypeFact::decode(words.get(2..3)?)?,
                found_type: TypeFact::decode(words.get(3..4)?)?,
            },
            Code::ReturnChannelMismatch => Shape::ReturnChannelMismatch {
                return_index: CountFact::decode(words.get(1..2)?)?,
            },
            Code::ReturnContractMismatch => Shape::ReturnContractMismatch,
            Code::InferredFailureInInfallibleCast => Shape::InferredFailureInInfallibleCast {
                receiver_type: TypeFact::decode(words.get(2..3)?)?,
                target: CastConversionTargetFact::decode(words.get(1..2)?)?,
            },
        })
    }

    fn remap_ids(_words: &mut [u32], _remap: IdRemap<'_>) -> Result<(), FactCapacityError> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InvalidTraitConformanceNames {
    pub(crate) target_name: StringId,
    pub(crate) requirement_name: StringId,
    pub(crate) trait_name: Option<StringId>,
}

pub(crate) fn decode_invalid_trait_conformance_names(
    ids: &[StringId],
) -> Option<InvalidTraitConformanceNames> {
    let [target_name, requirement_name, tail @ ..] = ids else {
        return None;
    };
    let trait_name = match tail {
        [] => None,
        [name] => Some(*name),
        _ => return None,
    };
    Some(InvalidTraitConformanceNames {
        target_name: *target_name,
        requirement_name: *requirement_name,
        trait_name,
    })
}

fn split_invalid_trait_conformance(
    reason: InvalidTraitConformanceReason,
) -> (InvalidTraitConformanceShape<TypeId>, StringId) {
    use InvalidTraitConformanceReason as Reason;
    use InvalidTraitConformanceShape as Shape;
    let reason_name;
    let shape = match reason {
        Reason::MissingMethod { requirement_name } => {
            reason_name = requirement_name;
            Shape::MissingMethod
        }
        Reason::MethodInsteadOfField {
            requirement_name,
            receiver_type,
        } => {
            reason_name = requirement_name;
            Shape::MethodInsteadOfField { receiver_type }
        }
        Reason::FieldInsteadOfMethod {
            requirement_name,
            receiver_type,
        } => {
            reason_name = requirement_name;
            Shape::FieldInsteadOfMethod { receiver_type }
        }
        Reason::FieldTypeMismatch {
            requirement_name,
            receiver_type,
            expected_type,
            found_type,
        } => {
            reason_name = requirement_name;
            Shape::FieldTypeMismatch {
                receiver_type,
                expected_type,
                found_type,
            }
        }
        Reason::ReceiverMutabilityMismatch { requirement_name } => {
            reason_name = requirement_name;
            Shape::ReceiverMutabilityMismatch
        }
        Reason::ParameterCountMismatch {
            requirement_name,
            expected,
            found,
        } => {
            reason_name = requirement_name;
            Shape::ParameterCountMismatch { expected, found }
        }
        Reason::ParameterModeMismatch {
            requirement_name,
            parameter_index,
        } => {
            reason_name = requirement_name;
            Shape::ParameterModeMismatch { parameter_index }
        }
        Reason::CallbackAccessMismatch {
            requirement_name,
            parameter_index,
        } => {
            reason_name = requirement_name;
            Shape::CallbackAccessMismatch { parameter_index }
        }
        Reason::CallbackGuaranteeMismatch {
            requirement_name,
            parameter_index,
        } => {
            reason_name = requirement_name;
            Shape::CallbackGuaranteeMismatch { parameter_index }
        }
        Reason::ParameterTypeMismatch {
            requirement_name,
            parameter_index,
            expected_type,
            found_type,
        } => {
            reason_name = requirement_name;
            Shape::ParameterTypeMismatch {
                parameter_index,
                expected_type,
                found_type,
            }
        }
        Reason::ReturnCountMismatch {
            requirement_name,
            expected,
            found,
        } => {
            reason_name = requirement_name;
            Shape::ReturnCountMismatch { expected, found }
        }
        Reason::ReturnTypeMismatch {
            requirement_name,
            return_index,
            expected_type,
            found_type,
        } => {
            reason_name = requirement_name;
            Shape::ReturnTypeMismatch {
                return_index,
                expected_type,
                found_type,
            }
        }
        Reason::ReturnChannelMismatch {
            requirement_name,
            return_index,
        } => {
            reason_name = requirement_name;
            Shape::ReturnChannelMismatch { return_index }
        }
        Reason::ReturnContractMismatch { requirement_name } => {
            reason_name = requirement_name;
            Shape::ReturnContractMismatch
        }
    };
    (shape, reason_name)
}

pub(crate) fn invalid_trait_conformance(
    target_name: StringId,
    trait_name: Option<StringId>,
    reason: InvalidTraitConformanceReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let mut string_ids = Vec::with_capacity(3);
    string_ids.push(target_name);
    let (shape, reason_name) = split_invalid_trait_conformance(reason);
    string_ids.push(reason_name);
    if let Some(trait_name) = trait_name {
        string_ids.push(trait_name);
    }
    DiagnosticDraft::with_facts(&INVALID_TRAIT_CONFORMANCE, span, |cursor| {
        cursor.push::<InvalidTraitConformanceFact>(&shape)
    })
    .with_string_ids(string_ids)
}

pub(crate) fn infallible_conversion_failure(
    receiver_type: TypeId,
    target: BuiltinCastTarget,
    signature_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let shape = InvalidTraitConformanceShape::InferredFailureInInfallibleCast {
        receiver_type,
        target,
    };
    let method =
        core_cast_trait_for_target_and_fallibility(target, BuiltinCastFallibility::Infallible)
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "infallible conversion failure requires a source conversion target"
                )
            });
    DiagnosticDraft::with_facts(&INVALID_TRAIT_CONFORMANCE, signature_span, |cursor| {
        cursor.push::<InvalidTraitConformanceFact>(&shape)
    })
    .with_primary_label(LabelDraftMessage::ConversionMethod {
        method,
        receiver_type: Some(receiver_type),
    })
}

diagnostic_family! {
    INVALID_TRAIT_CONFORMANCE {
        internal: 3073,
        stable: "MOTH-RULE-0073",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid trait conformance",
        facts: [shape: InvalidTraitConformanceFact],
        labels: [
            LabelMessageCode::PREVIOUS_DECLARATION,
            LabelMessageCode::TRAIT_REQUIREMENT_SITE,
            LabelMessageCode::GENERIC_INSTANTIATION_SUBSTITUTIONS,
            LabelMessageCode::COMMON_FIELD_SITE,
            LabelMessageCode::CONVERSION_METHOD,
            LabelMessageCode::BUILTIN_FAILURE_CALL,
            LabelMessageCode::BUILTIN_FAILURE_ORIGIN,
            LabelMessageCode::BUILTIN_WRITE_BACK_ORIGIN,
        ],
        extra: StringIds,
        ctor: manual,
        reason_key: shape,
        view: InvalidTraitConformanceView,
        render: render_invalid_trait_conformance,
    }
}

diagnostic_family! {
    GENERIC_BOUND_PRIVATE_SURFACE_LEAK {
        internal: 3074,
        stable: "MOTH-RULE-0074",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Private trait exposed by generic bound",
        facts: [
            owner_kind: UnitFact<PublicGenericOwnerKind>,
            owner_name: StringFact,
            trait_name: StringFact,
        ],
        labels: [LabelMessageCode::TRAIT_REQUIREMENT_SITE],
        extra: None,
        ctor: generated generic_bound_private_surface_leak,
        view: GenericBoundPrivateSurfaceLeakView,
        render: render_generic_bound_private_surface_leak,
    }
}

diagnostic_family! {
    TRAIT_NAME_USED_AS_TYPE {
        internal: 3075,
        stable: "MOTH-RULE-0075",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Trait name used as value type",
        facts: [trait_name: StringFact],
        labels: [],
        extra: None,
        ctor: generated trait_name_used_as_type,
        view: TraitNameUsedAsTypeView,
        render: render_trait_name_used_as_type,
    }
}

diagnostic_family! {
    INVALID_TRAIT_KEYWORD_USAGE {
        internal: 3076,
        stable: "MOTH-RULE-0076",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid trait keyword usage",
        facts: [reason: UnitFact<InvalidTraitKeywordUsageReason>],
        labels: [],
        extra: None,
        ctor: generated invalid_trait_keyword_usage,
        reason_key: reason,
        view: InvalidTraitKeywordUsageView,
        render: render_invalid_trait_keyword_usage,
    }
}

diagnostic_family! {
    INVALID_EXPORT_TARGET {
        internal: 3080,
        stable: "MOTH-RULE-0080",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid public re-export target",
        facts: [],
        labels: [],
        extra: None,
        ctor: generated invalid_export_target,
        view: InvalidExportTargetView,
        render: render_title_only,
    }
}

diagnostic_family! {
    DUPLICATE_PUBLIC_EXPORT {
        internal: 3081,
        stable: "MOTH-RULE-0081",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Duplicate public export",
        facts: [name: StringFact],
        labels: [],
        extra: None,
        ctor: manual,
        view: DuplicatePublicExportView,
        render: render_duplicate_public_export,
    }
}

/// Stores the duplicate name and its message-less prior-declaration label.
pub(crate) fn duplicate_public_export(
    name: StringId,
    previous_span: Option<SourceSpan>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let draft = DiagnosticDraft::with_facts(&DUPLICATE_PUBLIC_EXPORT, span, |cursor| {
        cursor.push::<StringFact>(&name)?;
        Ok(())
    });
    match previous_span {
        Some(previous_span) => draft.with_label(Some(previous_span), None),
        None => draft,
    }
}

diagnostic_family! {
    CASE_CONFLICTING_PUBLIC_EXPORT_ROUTE {
        internal: 3092,
        stable: "MOTH-RULE-0092",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Case-conflicting public export routes",
        facts: [route: PathFact, previous_route: PathFact],
        labels: [LabelMessageCode::PREVIOUS_DECLARATION],
        extra: None,
        ctor: manual,
        view: CaseConflictingPublicExportRouteView,
        render: render_case_conflicting_public_export_route,
    }
}

/// Store one case-only public route conflict and the earlier route operand site.
pub(crate) fn case_conflicting_public_export_route(
    route: PathId,
    previous_route: PathId,
    previous_span: Option<SourceSpan>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let draft =
        DiagnosticDraft::with_facts(&CASE_CONFLICTING_PUBLIC_EXPORT_ROUTE, span, |cursor| {
            cursor.push::<PathFact>(&route)?;
            cursor.push::<PathFact>(&previous_route)
        });
    draft.with_label(previous_span, Some(LabelDraftMessage::PreviousDeclaration))
}

diagnostic_family! {
    PRIVATE_TYPE_IN_EXPORTED_API {
        internal: 3082,
        stable: "MOTH-RULE-0082",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Private type exposed by exported API",
        facts: [exported_name: StringFact, private_type: TypeFact],
        labels: [],
        extra: None,
        ctor: generated private_type_in_exported_api,
        view: PrivateTypeInExportedApiView,
        render: render_private_type_in_exported_api,
    }
}

pub(crate) fn invalid_generic_parameter(
    reason: InvalidGenericParameterReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (code, found) = InvalidGenericParameterCode::split(&reason);
    DiagnosticDraft::with_facts(&INVALID_GENERIC_PARAMETER, span, |cursor| {
        cursor.push::<UnitFact<InvalidGenericParameterCode>>(&code)?;
        cursor.push::<OptTokenFact>(&found)
    })
}

pub(crate) fn invalid_this_usage(
    reason: InvalidThisUsageReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (code, function_name) = InvalidThisUsageCode::split(reason);
    DiagnosticDraft::with_facts(&INVALID_THIS_USAGE, span, |cursor| {
        cursor.push::<UnitFact<InvalidThisUsageCode>>(&code)?;
        cursor.push::<OptStringFact>(&function_name)
    })
}

pub(crate) fn invalid_receiver_declaration(
    reason: InvalidReceiverDeclarationReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (code, function_name, type_id) = InvalidReceiverDeclarationCode::split(reason);
    DiagnosticDraft::with_facts(&INVALID_RECEIVER_DECLARATION, span, |cursor| {
        cursor.push::<UnitFact<InvalidReceiverDeclarationCode>>(&code)?;
        cursor.push::<OptStringFact>(&function_name)?;
        cursor.push::<OptTypeFact>(&type_id)
    })
}

pub(crate) fn duplicate_receiver_method(
    first: Option<SourceSpan>,
    second: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (previous, duplicate) = if first <= second {
        (first, second)
    } else {
        (second, first)
    };
    invalid_receiver_declaration(InvalidReceiverDeclarationReason::DuplicateMethod, duplicate)
        .with_label(previous, Some(LabelDraftMessage::PreviousDeclaration))
}

pub(crate) fn invalid_function_signature(
    reason: InvalidFunctionSignatureReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (code, found) = InvalidFunctionSignatureCode::split(&reason);
    DiagnosticDraft::with_facts(&INVALID_FUNCTION_SIGNATURE, span, |cursor| {
        cursor.push::<UnitFact<InvalidFunctionSignatureCode>>(&code)?;
        cursor.push::<OptTokenFact>(&found)
    })
}

pub(crate) fn invalid_generic_instantiation(
    type_name: Option<StringId>,
    reason: InvalidGenericInstantiationReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (shape, extra) = split_generic_instantiation(type_name, reason);
    let draft = DiagnosticDraft::with_facts(&INVALID_GENERIC_INSTANTIATION, span, |cursor| {
        cursor.push::<GenericInstantiationFact>(&shape)
    });
    draft.with_string_ids(extra)
}

pub(crate) fn conflicting_generic_inference(
    type_name: Option<StringId>,
    subject: GenericInferenceSubject,
    conflict: BindingConflict,
    parameter_name: StringId,
    current_evidence_span: Option<SourceSpan>,
    previous_evidence_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let draft = invalid_generic_instantiation(
        type_name,
        InvalidGenericInstantiationReason::ConflictingInference {
            subject,
            parameter_id: conflict.parameter_id,
            parameter_name,
            existing_type_id: conflict.existing_type_id,
            replacement_type_id: conflict.replacement_type_id,
        },
        current_evidence_span,
    );
    match previous_evidence_span {
        Some(span) => draft.with_label(
            Some(span),
            Some(LabelDraftMessage::GenericInferencePreviousEvidence),
        ),
        None => draft,
    }
}

pub(crate) fn duplicate_trait_requirement(
    trait_name: StringId,
    requirement_name: StringId,
    first_span: Option<SourceSpan>,
    duplicate_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let draft =
        DiagnosticDraft::with_facts(&DUPLICATE_TRAIT_REQUIREMENT, duplicate_span, |cursor| {
            cursor.push::<StringFact>(&trait_name)?;
            cursor.push::<StringFact>(&requirement_name)
        });
    if first_span.is_some() {
        draft.with_label(first_span, Some(LabelDraftMessage::PreviousDeclaration))
    } else {
        draft
    }
}

unit_code! {
    impl NumericFamily {
        Numeric = 1,
        Integer = 2,
        SignedInteger = 3,
        Float = 4,
        Dec = 5,
        Int16Plus = 6,
        Int32Plus = 7,
        Float32Plus = 8,
    }
}

unit_code! {
    pub(crate) enum NumericFamilyDiagnosticCode {
        Mismatch = 1,
        UnsupportedOperator = 2,
        VaryingResult = 3,
        InvalidLiteral = 4,
    }
}

/// Typed facts shared by the four numeric-family limit failure shapes of `MOTH-RULE-0099`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GenericNumericShape<Type> {
    FamilyMismatch {
        required: NumericFamily,
        actual: Type,
        witness: Option<NumericScalar>,
    },
    UnsupportedOperator {
        operator: DiagnosticOperator,
        left: Type,
        right: Option<Type>,
        family: NumericFamily,
        left_witness: NumericScalar,
        right_witness: Option<NumericScalar>,
    },
    VaryingResult {
        operator: DiagnosticOperator,
        left: Type,
        right: Option<Type>,
        family: NumericFamily,
        first_result: [NumericScalar; 3],
        second_result: [NumericScalar; 3],
        alternate: Option<NumericScalar>,
    },
    InvalidLiteral {
        text: StringId,
        family: NumericFamily,
        witness: NumericScalar,
    },
}

impl<Type> GenericNumericShape<Type> {
    pub(crate) fn code(&self) -> NumericFamilyDiagnosticCode {
        match self {
            Self::FamilyMismatch { .. } => NumericFamilyDiagnosticCode::Mismatch,
            Self::UnsupportedOperator { .. } => NumericFamilyDiagnosticCode::UnsupportedOperator,
            Self::VaryingResult { .. } => NumericFamilyDiagnosticCode::VaryingResult,
            Self::InvalidLiteral { .. } => NumericFamilyDiagnosticCode::InvalidLiteral,
        }
    }
}

/// Packs two scalar codes into one word in 16-bit slots. `NumericScalar::code` peaks near 269
/// (`FixedScalar::ALL` plus Dec0..=Dec256 with `NumberScale::MAX == 256`), far below `u16::MAX`.
fn encode_scalar_slots(first: NumericScalar, second: Option<NumericScalar>) -> u32 {
    first.code() | (second.map_or(0, UnitCode::code) << 16)
}

fn decode_scalar_slots(word: u32) -> Option<(NumericScalar, Option<NumericScalar>)> {
    let first = NumericScalar::from_code(word & 0xFFFF)?;
    let second_code = word >> 16;
    let second = if second_code == 0 {
        None
    } else {
        Some(NumericScalar::from_code(second_code)?)
    };
    Some((first, second))
}

// A varying result is possible only on fixed-width pairs: decimal mixes
// either preserve their scale or have an unsupported substitution. Each
// 16-bit example holds three fixed-scalar codes (left, right and result).
fn encode_example(example: [NumericScalar; 3]) -> u32 {
    let [left, right, result] = example.map(|value| {
        let code = value.code();
        assert!(code <= 0x1f);
        code
    });
    left | right << 5 | result << 10
}

fn decode_example(word: u32) -> Option<[NumericScalar; 3]> {
    Some([
        NumericScalar::from_code(word & 0x1f)?,
        NumericScalar::from_code((word >> 5) & 0x1f)?,
        NumericScalar::from_code((word >> 10) & 0x1f)?,
    ])
}

fn decode_optional_scalar(code: u32) -> Option<Option<NumericScalar>> {
    if code == 0 {
        return Some(None);
    }
    NumericScalar::from_code(code).map(Some)
}

/// Tagged four-word storage for all four numeric-family shapes, keeping type facts in words 2 and 3
/// (`PENDING_MASK = 0b1100`). Word 0 packs its tag in bits `0..8`; remaining byte/halfword fields never overlap.
pub(crate) struct GenericNumericFact;

impl FactCodec for GenericNumericFact {
    type Draft = GenericNumericShape<TypeId>;
    type Durable = GenericNumericShape<TypeDisplayId>;
    const WORDS: usize = 4;
    const PENDING_MASK: u8 = 0b1100;

    fn pending_mask(draft: &Self::Draft) -> u8 {
        match draft {
            GenericNumericShape::FamilyMismatch { .. } => 0b0100,
            GenericNumericShape::UnsupportedOperator { .. }
            | GenericNumericShape::VaryingResult { .. } => 0b1100,
            GenericNumericShape::InvalidLiteral { .. } => 0,
        }
    }

    fn encode(draft: &Self::Draft, words: &mut [u32]) -> Result<(), FactCapacityError> {
        words.fill(0);
        let tag = draft.code().code();
        match draft {
            GenericNumericShape::FamilyMismatch {
                required,
                actual,
                witness,
            } => {
                words[0] = tag | (required.code() << 8) | (witness.map_or(0, UnitCode::code) << 16);
                TypeFact::encode(actual, &mut words[2..3])?;
            }
            GenericNumericShape::UnsupportedOperator {
                operator,
                left,
                right,
                family,
                left_witness,
                right_witness,
            } => {
                words[0] = tag | (operator.code() << 8) | (family.code() << 16);
                words[1] = encode_scalar_slots(*left_witness, *right_witness);
                TypeFact::encode(left, &mut words[2..3])?;
                OptTypeFact::encode(right, &mut words[3..4])?;
            }
            GenericNumericShape::VaryingResult {
                operator,
                left,
                right,
                family,
                first_result,
                second_result,
                alternate,
            } => {
                words[0] = tag
                    | (operator.code() << 8)
                    | (family.code() << 16)
                    | (alternate.map_or(0, UnitCode::code) << 24);
                words[1] = encode_example(*first_result) | (encode_example(*second_result) << 16);
                TypeFact::encode(left, &mut words[2..3])?;
                OptTypeFact::encode(right, &mut words[3..4])?;
            }
            GenericNumericShape::InvalidLiteral {
                text,
                family,
                witness,
            } => {
                words[0] = tag | (family.code() << 8) | (witness.code() << 16);
                StringFact::encode(text, &mut words[1..2])?;
            }
        }
        Ok(())
    }

    fn decode(words: &[u32]) -> Option<Self::Durable> {
        let header = *words.first()?;
        let tag = NumericFamilyDiagnosticCode::from_code(header & 0xFF)?;
        match tag {
            NumericFamilyDiagnosticCode::Mismatch => Some(GenericNumericShape::FamilyMismatch {
                required: NumericFamily::from_code((header >> 8) & 0xFF)?,
                actual: TypeFact::decode(words.get(2..3)?)?,
                witness: decode_optional_scalar(header >> 16)?,
            }),
            NumericFamilyDiagnosticCode::UnsupportedOperator => {
                let (left_witness, right_witness) = decode_scalar_slots(*words.get(1)?)?;
                Some(GenericNumericShape::UnsupportedOperator {
                    operator: DiagnosticOperator::from_code((header >> 8) & 0xFF)?,
                    left: TypeFact::decode(words.get(2..3)?)?,
                    right: OptTypeFact::decode(words.get(3..4)?)?,
                    family: NumericFamily::from_code((header >> 16) & 0xFF)?,
                    left_witness,
                    right_witness,
                })
            }
            NumericFamilyDiagnosticCode::VaryingResult => {
                let examples = *words.get(1)?;
                Some(GenericNumericShape::VaryingResult {
                    operator: DiagnosticOperator::from_code((header >> 8) & 0xFF)?,
                    left: TypeFact::decode(words.get(2..3)?)?,
                    right: OptTypeFact::decode(words.get(3..4)?)?,
                    family: NumericFamily::from_code((header >> 16) & 0xFF)?,
                    first_result: decode_example(examples)?,
                    second_result: decode_example(examples >> 16)?,
                    alternate: decode_optional_scalar(header >> 24)?,
                })
            }
            NumericFamilyDiagnosticCode::InvalidLiteral => {
                Some(GenericNumericShape::InvalidLiteral {
                    text: StringFact::decode(words.get(1..2)?)?,
                    family: NumericFamily::from_code((header >> 8) & 0xFF)?,
                    witness: NumericScalar::from_code(header >> 16)?,
                })
            }
        }
    }

    fn remap_ids(words: &mut [u32], remap: IdRemap<'_>) -> Result<(), FactCapacityError> {
        if NumericFamilyDiagnosticCode::from_code(words[0] & 0xFF)
            == Some(NumericFamilyDiagnosticCode::InvalidLiteral)
        {
            return StringFact::remap_ids(&mut words[1..2], remap);
        }
        Ok(())
    }
}

diagnostic_family! {
    NUMERIC_FAMILY {
        internal: 3099,
        stable: "MOTH-RULE-0099",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Numeric family limit not satisfied",
        facts: [shape: GenericNumericFact],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: shape,
        view: NumericFamilyView,
        render: render_numeric_family_diagnostic,
    }
}

pub(crate) fn numeric_family_mismatch(
    required: NumericFamily,
    actual: TypeId,
    witness: Option<NumericScalar>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&NUMERIC_FAMILY, span, |cursor| {
        cursor.push::<GenericNumericFact>(&GenericNumericShape::FamilyMismatch {
            required,
            actual,
            witness,
        })
    })
}

pub(crate) fn generic_numeric_operator(
    operator: DiagnosticOperator,
    left: TypeId,
    right: Option<TypeId>,
    family: NumericFamily,
    error: GenericNumericError,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let shape = match error {
        GenericNumericError::Unsupported {
            left: left_witness,
            right: right_witness,
        } => GenericNumericShape::UnsupportedOperator {
            operator,
            left,
            right,
            family,
            left_witness,
            right_witness,
        },
        GenericNumericError::VaryingResult {
            left: first_result,
            right: second_result,
            alternate,
        } => GenericNumericShape::VaryingResult {
            operator,
            left,
            right,
            family,
            first_result,
            second_result,
            alternate,
        },
    };
    DiagnosticDraft::with_facts(&NUMERIC_FAMILY, span, |cursor| {
        cursor.push::<GenericNumericFact>(&shape)
    })
}

pub(crate) fn generic_numeric_literal(
    text: StringId,
    family: NumericFamily,
    witness: NumericScalar,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&NUMERIC_FAMILY, span, |cursor| {
        cursor.push::<GenericNumericFact>(&GenericNumericShape::InvalidLiteral {
            text,
            family,
            witness,
        })
    })
}

pub(in crate::compiler_frontend::compiler_messages::diagnostics) const FAMILIES: &[FamilyRow] = &[
    INVALID_GENERIC_APPLICATION,
    INVALID_GENERIC_PARAMETER,
    INVALID_THIS_USAGE,
    INVALID_RECEIVER_DECLARATION,
    INVALID_GENERIC_INSTANTIATION,
    INVALID_FUNCTION_SIGNATURE,
    UNKNOWN_TRAIT,
    DUPLICATE_TRAIT_REQUIREMENT,
    TRAIT_PRIVATE_SURFACE_LEAK,
    INVALID_TRAIT_CONFORMANCE,
    GENERIC_BOUND_PRIVATE_SURFACE_LEAK,
    TRAIT_NAME_USED_AS_TYPE,
    INVALID_TRAIT_KEYWORD_USAGE,
    INVALID_EXPORT_TARGET,
    DUPLICATE_PUBLIC_EXPORT,
    CASE_CONFLICTING_PUBLIC_EXPORT_ROUTE,
    PRIVATE_TYPE_IN_EXPORTED_API,
    NUMERIC_FAMILY,
];
