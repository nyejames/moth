//! Family rows for name and declaration diagnostics.
//!
//! WHAT: compact rows, constructors, typed views and renderers for name and declaration diagnostics.
//! WHY: the group keeps each family beside its stable code, facts, labels, and renderer.

use super::super::schema::DiagnosticCategory;
use super::documentation::misplaced_documentation;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::facts::{
    FactCapacityError, FactCodec, IdRemap, OptStringFact, OptTokenFact, StringFact, UnitFact,
    unit_code,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelMessageCode;
use crate::compiler_frontend::compiler_messages::diagnostics::schema::{
    FamilyRow, diagnostic_family,
};
use crate::compiler_frontend::compiler_messages::render::{
    render_deferred_feature, render_duplicate_declaration, render_identifier_naming_convention,
    render_invalid_assignment_target, render_invalid_declaration, render_invalid_signature_member,
    render_invalid_struct_default_value, render_invalid_type_annotation,
    render_missing_declaration_initializer, render_reserved_builtin_name,
    render_reserved_name_collision, render_title_only, render_type_used_as_value,
    render_unknown_name, render_unknown_namespace_member, render_unknown_type_name,
    render_unknown_value_name, render_unsupported_runtime_member, render_value_used_as_type,
};
use crate::compiler_frontend::compiler_messages::{
    DeferredFeatureReason, DiagnosticCompoundAssignmentOperator, DiagnosticSeverity,
    DiagnosticToken, InvalidAssignmentTargetReason, InvalidDeclarationReason,
    InvalidSignatureMemberReason, InvalidTypeAnnotationReason, NameNamespace, NamespaceMemberRole,
    NamespaceRecordKind, NamingConvention, ReservedNameOwner, TypeAnnotationContext,
    TypeUsedAsValueReason, UnknownTypeNameSite,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

unit_code! {
    impl NameNamespace {
        Value = 1,
        Type = 2,
        Module = 3,
        Field = 4,
        Variant = 5,
        Function = 6,
        Method = 7,
        TemplateSlot = 8,
        ConfigKey = 9,
    }
}
unit_code! {
    impl UnknownTypeNameSite {
        TypeAnnotation = 1,
        NamespaceMember = 2,

    }
}
unit_code! {
    impl NamespaceRecordKind {
        Source = 1,
        ExternalPackage = 2,
    }
}
unit_code! {
    impl NamespaceMemberRole {
        Value = 1,
        Type = 2,
        ChildNamespace = 3,
    }
}
unit_code! {
    impl TypeUsedAsValueReason {
        BareTypeName = 1,
        GenericStructApplication = 2,
        GenericChoiceApplication = 3,
    }
}
unit_code! {
    impl ReservedNameOwner {
        BuiltinType = 1,
        Keyword = 2,
        CoreTrait = 3,
        PredefinedTypeAlias = 4,
        ExecutionConstraint = 5,
        NumericFamily = 6,
    }
}
/// Assignment reasons, including the authored write operator, fit one word.
///
/// The operator belongs to missing-prefix guidance, not to a spare field-name fact. Explicit
/// codes preserve the other reasons and reject unknown or retired encodings.
pub(crate) struct AssignmentTargetReasonFact;

impl FactCodec for AssignmentTargetReasonFact {
    type Draft = InvalidAssignmentTargetReason;
    type Durable = InvalidAssignmentTargetReason;
    const WORDS: usize = 1;

    fn encode(reason: &Self::Draft, words: &mut [u32]) -> Result<(), FactCapacityError> {
        use DiagnosticCompoundAssignmentOperator as Compound;
        use InvalidAssignmentTargetReason as Reason;
        words[0] = match reason {
            Reason::TemporaryNotAssignable => 1,
            Reason::ImmutableBinding => 2,
            Reason::ImmutableFieldRoot => 3,
            Reason::UnavailableInCatchRecovery => 4,
            Reason::CollectionGetTargetNotWritable => 5,
            Reason::MapGetTargetNotWritable => 6,

            Reason::ExpectedAssignmentOperator => 8,
            Reason::MissingWritePrefix { operator } => match operator {
                None => 10,
                Some(Compound::Add) => 11,
                Some(Compound::Subtract) => 12,
                Some(Compound::Multiply) => 13,
                Some(Compound::Divide) => 14,
                Some(Compound::IntDivide) => 15,
                Some(Compound::Modulus) => 16,
                Some(Compound::Exponent) => 17,
            },
            Reason::MutableMarkerRequiresExistingPlace => 18,
        };
        Ok(())
    }

    fn decode(words: &[u32]) -> Option<Self::Durable> {
        use DiagnosticCompoundAssignmentOperator as Compound;
        use InvalidAssignmentTargetReason as Reason;
        Some(match words[0] {
            1 => Reason::TemporaryNotAssignable,
            2 => Reason::ImmutableBinding,
            3 => Reason::ImmutableFieldRoot,
            4 => Reason::UnavailableInCatchRecovery,
            5 => Reason::CollectionGetTargetNotWritable,
            6 => Reason::MapGetTargetNotWritable,

            8 => Reason::ExpectedAssignmentOperator,
            10 => Reason::MissingWritePrefix { operator: None },
            11 => Reason::MissingWritePrefix {
                operator: Some(Compound::Add),
            },
            12 => Reason::MissingWritePrefix {
                operator: Some(Compound::Subtract),
            },
            13 => Reason::MissingWritePrefix {
                operator: Some(Compound::Multiply),
            },
            14 => Reason::MissingWritePrefix {
                operator: Some(Compound::Divide),
            },
            15 => Reason::MissingWritePrefix {
                operator: Some(Compound::IntDivide),
            },
            16 => Reason::MissingWritePrefix {
                operator: Some(Compound::Modulus),
            },
            17 => Reason::MissingWritePrefix {
                operator: Some(Compound::Exponent),
            },
            18 => Reason::MutableMarkerRequiresExistingPlace,
            _ => return None,
        })
    }

    fn remap_ids(_words: &mut [u32], _remap: IdRemap<'_>) -> Result<(), FactCapacityError> {
        Ok(())
    }
}
unit_code! {
    pub(crate) enum InvalidDeclarationCode {
        ReservedBuiltinName = 1,
        DeclarationRequiresModuleTopLevel = 2,
        ConstantCannotBeMutable = 3,
        ExternalTypeLiteralConstruction = 4,
        ParameterizedGenericTypeAlias = 5,
        UnusedGenericParameter = 6,
        RecursiveGenericType = 7,
        RecursiveRuntimeStruct = 8,
        ExternalTypeAlias = 9,
        DuplicateGenericParameter = 11,
        GenericParameterNameCollision = 12,
        ReservedGenericParameterName = 13,
        GenericTraitsUnsupported = 14,
        // Codes 16–19 belonged to the retired trait relationship grammar.
        MissingInitializerExpression = 20,
        ConstFunctionCannotBeGeneric = 21,
        ConstFunctionUnsupportedParameter = 23,
        ConstFunctionCannotReturnError = 24,
        ConstFunctionCannotReturnNever = 25,
        RemovedTraitClaim = 27,
        RemovedTraitExclusion = 28,
        GenericRequiresFileScope = 29,
        GenericMustBePrivate = 30,
        GenericRequiresSingleLimit = 31,
        GenericCannotBeCopied = 32,
        GenericRequiresEquals = 33,
        ExpectedReusableGenericParameter = 34,
        UnlistedNominalGenericParameter = 35,
        GenericParameterOutsideOwner = 36,
        DuplicatePublicConstantOrigin = 37,
    }
}

impl InvalidDeclarationCode {
    pub(crate) fn of(reason: &InvalidDeclarationReason) -> Self {
        Self::split(reason).0
    }

    fn split(reason: &InvalidDeclarationReason) -> (Self, Option<StringId>) {
        match reason {
            InvalidDeclarationReason::ReservedBuiltinName => (Self::ReservedBuiltinName, None),
            InvalidDeclarationReason::DeclarationRequiresModuleTopLevel => {
                (Self::DeclarationRequiresModuleTopLevel, None)
            }
            InvalidDeclarationReason::ConstantCannotBeMutable => {
                (Self::ConstantCannotBeMutable, None)
            }
            InvalidDeclarationReason::ExternalTypeLiteralConstruction => {
                (Self::ExternalTypeLiteralConstruction, None)
            }
            InvalidDeclarationReason::ParameterizedGenericTypeAlias => {
                (Self::ParameterizedGenericTypeAlias, None)
            }
            InvalidDeclarationReason::UnusedGenericParameter { parameter_name } => {
                (Self::UnusedGenericParameter, Some(*parameter_name))
            }
            InvalidDeclarationReason::RecursiveGenericType => (Self::RecursiveGenericType, None),
            InvalidDeclarationReason::ExpectedReusableGenericParameter { parameter_name } => (
                Self::ExpectedReusableGenericParameter,
                Some(*parameter_name),
            ),
            InvalidDeclarationReason::UnlistedNominalGenericParameter { parameter_name } => {
                (Self::UnlistedNominalGenericParameter, Some(*parameter_name))
            }
            InvalidDeclarationReason::GenericParameterOutsideOwner { parameter_name } => {
                (Self::GenericParameterOutsideOwner, Some(*parameter_name))
            }
            InvalidDeclarationReason::RecursiveRuntimeStruct { .. } => {
                (Self::RecursiveRuntimeStruct, None)
            }
            InvalidDeclarationReason::ExternalTypeAlias { type_name } => {
                (Self::ExternalTypeAlias, Some(*type_name))
            }
            InvalidDeclarationReason::DuplicateGenericParameter { parameter_name } => {
                (Self::DuplicateGenericParameter, Some(*parameter_name))
            }
            InvalidDeclarationReason::GenericParameterNameCollision { parameter_name } => {
                (Self::GenericParameterNameCollision, Some(*parameter_name))
            }
            InvalidDeclarationReason::ReservedGenericParameterName { parameter_name } => {
                (Self::ReservedGenericParameterName, Some(*parameter_name))
            }
            InvalidDeclarationReason::GenericTraitsUnsupported => {
                (Self::GenericTraitsUnsupported, None)
            }
            InvalidDeclarationReason::GenericRequiresFileScope => {
                (Self::GenericRequiresFileScope, None)
            }
            InvalidDeclarationReason::GenericMustBePrivate => (Self::GenericMustBePrivate, None),
            InvalidDeclarationReason::GenericRequiresSingleLimit => {
                (Self::GenericRequiresSingleLimit, None)
            }
            InvalidDeclarationReason::GenericCannotBeCopied => (Self::GenericCannotBeCopied, None),
            InvalidDeclarationReason::GenericRequiresEquals => (Self::GenericRequiresEquals, None),
            InvalidDeclarationReason::RemovedTraitClaim => (Self::RemovedTraitClaim, None),
            InvalidDeclarationReason::RemovedTraitExclusion => (Self::RemovedTraitExclusion, None),
            InvalidDeclarationReason::MissingInitializerExpression => {
                (Self::MissingInitializerExpression, None)
            }
            InvalidDeclarationReason::ConstFunctionCannotBeGeneric => {
                (Self::ConstFunctionCannotBeGeneric, None)
            }
            InvalidDeclarationReason::ConstFunctionUnsupportedParameter { parameter_name } => (
                Self::ConstFunctionUnsupportedParameter,
                Some(*parameter_name),
            ),
            InvalidDeclarationReason::ConstFunctionCannotReturnError => {
                (Self::ConstFunctionCannotReturnError, None)
            }
            InvalidDeclarationReason::ConstFunctionCannotReturnNever => {
                (Self::ConstFunctionCannotReturnNever, None)
            }
            InvalidDeclarationReason::DuplicatePublicConstantOrigin => {
                (Self::DuplicatePublicConstantOrigin, None)
            }
        }
    }

    fn to_reason(self, detail: Option<StringId>) -> Option<InvalidDeclarationReason> {
        Some(match self {
            Self::ReservedBuiltinName => InvalidDeclarationReason::ReservedBuiltinName,
            Self::DeclarationRequiresModuleTopLevel => {
                InvalidDeclarationReason::DeclarationRequiresModuleTopLevel
            }
            Self::ConstantCannotBeMutable => InvalidDeclarationReason::ConstantCannotBeMutable,
            Self::ExternalTypeLiteralConstruction => {
                InvalidDeclarationReason::ExternalTypeLiteralConstruction
            }
            Self::ParameterizedGenericTypeAlias => {
                InvalidDeclarationReason::ParameterizedGenericTypeAlias
            }
            Self::UnusedGenericParameter => InvalidDeclarationReason::UnusedGenericParameter {
                parameter_name: detail?,
            },
            Self::RecursiveGenericType => InvalidDeclarationReason::RecursiveGenericType,
            Self::ExpectedReusableGenericParameter => {
                InvalidDeclarationReason::ExpectedReusableGenericParameter {
                    parameter_name: detail?,
                }
            }
            Self::UnlistedNominalGenericParameter => {
                InvalidDeclarationReason::UnlistedNominalGenericParameter {
                    parameter_name: detail?,
                }
            }
            Self::GenericParameterOutsideOwner => {
                InvalidDeclarationReason::GenericParameterOutsideOwner {
                    parameter_name: detail?,
                }
            }
            // The cycle is carried separately in this family's `StringIds` extra.
            Self::RecursiveRuntimeStruct => {
                InvalidDeclarationReason::RecursiveRuntimeStruct { cycle: Vec::new() }
            }
            Self::ExternalTypeAlias => {
                InvalidDeclarationReason::ExternalTypeAlias { type_name: detail? }
            }
            Self::DuplicateGenericParameter => {
                InvalidDeclarationReason::DuplicateGenericParameter {
                    parameter_name: detail?,
                }
            }
            Self::GenericParameterNameCollision => {
                InvalidDeclarationReason::GenericParameterNameCollision {
                    parameter_name: detail?,
                }
            }
            Self::ReservedGenericParameterName => {
                InvalidDeclarationReason::ReservedGenericParameterName {
                    parameter_name: detail?,
                }
            }
            Self::GenericTraitsUnsupported => InvalidDeclarationReason::GenericTraitsUnsupported,
            Self::GenericRequiresFileScope => InvalidDeclarationReason::GenericRequiresFileScope,
            Self::GenericMustBePrivate => InvalidDeclarationReason::GenericMustBePrivate,
            Self::GenericRequiresSingleLimit => {
                InvalidDeclarationReason::GenericRequiresSingleLimit
            }
            Self::GenericCannotBeCopied => InvalidDeclarationReason::GenericCannotBeCopied,
            Self::GenericRequiresEquals => InvalidDeclarationReason::GenericRequiresEquals,
            Self::RemovedTraitClaim => InvalidDeclarationReason::RemovedTraitClaim,
            Self::RemovedTraitExclusion => InvalidDeclarationReason::RemovedTraitExclusion,
            Self::MissingInitializerExpression => {
                InvalidDeclarationReason::MissingInitializerExpression
            }
            Self::ConstFunctionCannotBeGeneric => {
                InvalidDeclarationReason::ConstFunctionCannotBeGeneric
            }
            Self::ConstFunctionUnsupportedParameter => {
                InvalidDeclarationReason::ConstFunctionUnsupportedParameter {
                    parameter_name: detail?,
                }
            }
            Self::ConstFunctionCannotReturnError => {
                InvalidDeclarationReason::ConstFunctionCannotReturnError
            }
            Self::ConstFunctionCannotReturnNever => {
                InvalidDeclarationReason::ConstFunctionCannotReturnNever
            }
            Self::DuplicatePublicConstantOrigin => {
                InvalidDeclarationReason::DuplicatePublicConstantOrigin
            }
        })
    }
}

pub(crate) fn decode_invalid_declaration_reason(
    code: InvalidDeclarationCode,
    detail: Option<StringId>,
) -> Option<InvalidDeclarationReason> {
    code.to_reason(detail)
}

unit_code! {
    pub(crate) enum DeferredFeatureCode {
        NamedFeature = 1,
        CaptureTaggedPattern = 2,
        NegatedMatchPattern = 3,
        NestedPayloadPattern = 5,
        GenericReceiverMethod = 7,
        DeclaredRegion = 8,
        CallbackSlot = 12,
        Channels = 13,
    }
}

impl DeferredFeatureCode {
    pub(crate) fn of(reason: &DeferredFeatureReason) -> Self {
        Self::split(reason).0
    }

    fn split(reason: &DeferredFeatureReason) -> (Self, Option<StringId>) {
        match reason {
            DeferredFeatureReason::NamedFeature { feature } => (Self::NamedFeature, Some(*feature)),
            DeferredFeatureReason::CaptureTaggedPattern => (Self::CaptureTaggedPattern, None),
            DeferredFeatureReason::NegatedMatchPattern => (Self::NegatedMatchPattern, None),
            DeferredFeatureReason::NestedPayloadPattern => (Self::NestedPayloadPattern, None),
            DeferredFeatureReason::GenericReceiverMethod => (Self::GenericReceiverMethod, None),
            DeferredFeatureReason::DeclaredRegion => (Self::DeclaredRegion, None),
            DeferredFeatureReason::CallbackSlot => (Self::CallbackSlot, None),
            DeferredFeatureReason::Channels => (Self::Channels, None),
        }
    }

    pub(crate) fn to_reason(self, feature: Option<StringId>) -> Option<DeferredFeatureReason> {
        Some(match self {
            Self::NamedFeature => DeferredFeatureReason::NamedFeature { feature: feature? },
            Self::CaptureTaggedPattern => DeferredFeatureReason::CaptureTaggedPattern,
            Self::NegatedMatchPattern => DeferredFeatureReason::NegatedMatchPattern,
            Self::NestedPayloadPattern => DeferredFeatureReason::NestedPayloadPattern,
            Self::GenericReceiverMethod => DeferredFeatureReason::GenericReceiverMethod,
            Self::DeclaredRegion => DeferredFeatureReason::DeclaredRegion,
            Self::CallbackSlot => DeferredFeatureReason::CallbackSlot,
            Self::Channels => DeferredFeatureReason::Channels,
        })
    }
}
unit_code! {
    impl NamingConvention {
        CamelCase = 1,
        LowercaseWithUnderscores = 2,
        UppercaseWithUnderscores = 3,
        LeadingUnderscoreReservedForFields = 4,
        FieldSnakeCase = 5,
    }
}

unit_code! {
    impl InvalidSignatureMemberReason {
        MutableField = 1,
        CompileTimeParameterDeferred = 3,
        ThisNotAllowed = 4,
        TraitReceiverMustBeThis = 6,
        TraitMutableThisOnlyFirstParameter = 7,
        TraitBareThisOnlyReceiver = 8,
        TraitRequirementDefaultValue = 9,
        MissingDefaultValue = 10,
        ExpectedParameter = 11,
        CallbackNestingLimit = 12,
        ExpectedHeadMemberBoundary = 13,
        ClosureBinderCount = 14,
        ClosureWithoutCallbackSlot = 15,
        ForwardedCallbackFailure = 16,
        ForwardedCallbackAccess = 17,
        ForwardedCallbackFastMath = 18,
        CallbackAsValue = 19,
        GenericDefaultValue = 20,
        TraitFieldDefaultValue = 21,
        TraitFieldAccessMarker = 22,
    }
}

unit_code! {
    impl TypeAnnotationContext {
        DeclarationTarget = 1,
        SignatureParameter = 3,
        SignatureReturn = 4,
        TypeAliasTarget = 5,
        TraitRequirement = 6,
        TraitField = 7,
    }
}

unit_code! {
    /// WHAT: codes invalid type-annotation reasons separately from their optional found token.
    /// WHY: the code owns the stable reason key, keeping the context and token within four words.
    pub(crate) enum InvalidTypeAnnotationCode {
        NoneNotAllowed = 1,
        ReservedTraitKeyword = 2,
        TraitThisMustBeDirect = 3,
        AsNotValidHere = 4,
        UnexpectedColon = 5,
        InvalidTokenAfterName = 6,
        ExpectedTypeAnnotation = 7,
        DuplicateOptional = 8,
        NestedOptional = 9,
        TraitThisInField = 10,
    }
}

impl InvalidTypeAnnotationCode {
    /// Splits a reason into its compact code and optional token fact.
    pub(crate) fn split(reason: &InvalidTypeAnnotationReason) -> (Self, Option<DiagnosticToken>) {
        match reason {
            InvalidTypeAnnotationReason::NoneNotAllowed => (Self::NoneNotAllowed, None),
            InvalidTypeAnnotationReason::ReservedTraitKeyword => (Self::ReservedTraitKeyword, None),
            InvalidTypeAnnotationReason::TraitThisMustBeDirect => {
                (Self::TraitThisMustBeDirect, None)
            }
            InvalidTypeAnnotationReason::TraitThisInField => (Self::TraitThisInField, None),
            InvalidTypeAnnotationReason::AsNotValidHere => (Self::AsNotValidHere, None),
            InvalidTypeAnnotationReason::UnexpectedColon => (Self::UnexpectedColon, None),
            InvalidTypeAnnotationReason::InvalidTokenAfterName { token } => {
                (Self::InvalidTokenAfterName, Some(*token))
            }
            InvalidTypeAnnotationReason::ExpectedTypeAnnotation { found } => {
                (Self::ExpectedTypeAnnotation, Some(*found))
            }
            InvalidTypeAnnotationReason::DuplicateOptional => (Self::DuplicateOptional, None),
            InvalidTypeAnnotationReason::NestedOptional => (Self::NestedOptional, None),
        }
    }

    /// Rebuilds the reason for the existing prose helper.
    pub(crate) fn to_reason(
        self,
        token: Option<DiagnosticToken>,
    ) -> Option<InvalidTypeAnnotationReason> {
        Some(match self {
            Self::NoneNotAllowed => InvalidTypeAnnotationReason::NoneNotAllowed,
            Self::ReservedTraitKeyword => InvalidTypeAnnotationReason::ReservedTraitKeyword,
            Self::TraitThisMustBeDirect => InvalidTypeAnnotationReason::TraitThisMustBeDirect,
            Self::TraitThisInField => InvalidTypeAnnotationReason::TraitThisInField,
            Self::AsNotValidHere => InvalidTypeAnnotationReason::AsNotValidHere,
            Self::UnexpectedColon => InvalidTypeAnnotationReason::UnexpectedColon,
            Self::InvalidTokenAfterName => {
                InvalidTypeAnnotationReason::InvalidTokenAfterName { token: token? }
            }
            Self::ExpectedTypeAnnotation => {
                InvalidTypeAnnotationReason::ExpectedTypeAnnotation { found: token? }
            }
            Self::DuplicateOptional => InvalidTypeAnnotationReason::DuplicateOptional,
            Self::NestedOptional => InvalidTypeAnnotationReason::NestedOptional,
        })
    }
}

diagnostic_family! {
    DUPLICATE_DECLARATION {
        internal: 3002,
        stable: "MOTH-RULE-0002",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Duplicate declaration",
        facts: [name: StringFact],
        labels: [LabelMessageCode::PREVIOUS_DECLARATION],
        extra: None,
        ctor: manual,
        view: DuplicateDeclarationView,
        render: render_duplicate_declaration,
    }
}

diagnostic_family! {
    UNKNOWN_VALUE_NAME {
        internal: 3034,
        stable: "MOTH-RULE-0034",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Unknown value name",
        facts: [
            name: StringFact,
            namespace_alias: OptStringFact,
            package_path: OptStringFact,
        ],
        labels: [],
        extra: None,
        ctor: manual,
        view: UnknownValueNameView,
        render: render_unknown_value_name,
    }
}

/// Ordinary unknown-value draft with no namespace qualification guidance.
pub(crate) fn unknown_value_name(name: StringId, span: Option<SourceSpan>) -> DiagnosticDraft {
    unknown_value_name_with_namespace(name, None, None, span)
}

/// Unknown-value draft that names the one visible namespace exposing this member.
pub(crate) fn unknown_value_name_with_namespace(
    name: StringId,
    namespace_alias: Option<StringId>,
    package_path: Option<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&UNKNOWN_VALUE_NAME, span, |cursor| {
        cursor.push::<StringFact>(&name)?;
        cursor.push::<OptStringFact>(&namespace_alias)?;
        cursor.push::<OptStringFact>(&package_path)?;
        Ok(())
    })
}

diagnostic_family! {
    UNKNOWN_TYPE_NAME {
        internal: 3035,
        stable: "MOTH-RULE-0035",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Unknown type name",
        facts: [name: StringFact, site: UnitFact<UnknownTypeNameSite>],
        labels: [],
        extra: StringIds,
        ctor: manual,
        view: UnknownTypeNameView,
        render: render_unknown_type_name,
    }
}

/// Stores an unknown type-name draft, including visible candidate names as string ids.
pub(crate) fn unknown_type_name(
    name: StringId,
    site: UnknownTypeNameSite,
    candidates: Vec<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&UNKNOWN_TYPE_NAME, span, |cursor| {
        cursor.push::<StringFact>(&name)?;
        cursor.push::<UnitFact<UnknownTypeNameSite>>(&site)
    })
    .with_string_ids(candidates)
}

diagnostic_family! {
    UNKNOWN_NAMESPACE_MEMBER {
        internal: 3089,
        stable: "MOTH-RULE-0089",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Unknown namespace member",
        facts: [
            namespace: StringFact,
            member: StringFact,
            namespace_kind: UnitFact<NamespaceRecordKind>,
            member_role: UnitFact<NamespaceMemberRole>,
        ],
        labels: [],
        extra: StringIds,
        ctor: manual,
        view: UnknownNamespaceMemberView,
        render: render_unknown_namespace_member,
    }
}

/// Stores an unknown namespace-member draft, including role-filtered candidate names.
pub(crate) fn unknown_namespace_member(
    namespace: StringId,
    member: StringId,
    namespace_kind: NamespaceRecordKind,
    member_role: NamespaceMemberRole,
    mut candidates: Vec<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    candidates.sort_unstable_by_key(|id| id.index());
    candidates.dedup();
    DiagnosticDraft::with_facts(&UNKNOWN_NAMESPACE_MEMBER, span, |cursor| {
        cursor.push::<StringFact>(&namespace)?;
        cursor.push::<StringFact>(&member)?;
        cursor.push::<UnitFact<NamespaceRecordKind>>(&namespace_kind)?;
        cursor.push::<UnitFact<NamespaceMemberRole>>(&member_role)?;
        Ok(())
    })
    .with_string_ids(candidates)
}

/// Intern the source-visible dotted namespace path for an unknown-member diagnostic.
///
/// WHAT: one StringId for the root alias plus any walked child segments.
/// WHY: PathFact renders with `/`, which is not the source-visible namespace spelling.
/// A root-only path reuses the existing interned alias.
pub(crate) fn intern_dotted_namespace_path(
    root: StringId,
    child_segments: &[StringId],
    string_table: &mut StringTable,
) -> StringId {
    if child_segments.is_empty() {
        return root;
    }
    let mut display = String::from(string_table.resolve(root));
    for segment in child_segments {
        display.push('.');
        display.push_str(string_table.resolve(*segment));
    }
    string_table.intern(&display)
}

/// The duplicate-declaration draft uses the duplicate site as its primary location.
pub(crate) fn duplicate_declaration(
    name: StringId,
    duplicate_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&DUPLICATE_DECLARATION, duplicate_span, |cursor| {
        cursor.push::<StringFact>(&name)
    })
}

pub(crate) fn invalid_assignment_target(
    reason: InvalidAssignmentTargetReason,
    target_name: Option<StringId>,
    field_name: Option<StringId>,
    root_binding_name: Option<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    DiagnosticDraft::with_facts(&INVALID_ASSIGNMENT_TARGET, span, |cursor| {
        cursor.push::<AssignmentTargetReasonFact>(&reason)?;
        cursor.push::<OptStringFact>(&target_name)?;
        cursor.push::<OptStringFact>(&field_name)?;
        cursor.push::<OptStringFact>(&root_binding_name)
    })
}

pub(crate) fn invalid_declaration(
    reason: InvalidDeclarationReason,
    name: Option<StringId>,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (code, detail) = InvalidDeclarationCode::split(&reason);
    let draft = DiagnosticDraft::with_facts(&INVALID_DECLARATION, span, |cursor| {
        cursor.push::<UnitFact<InvalidDeclarationCode>>(&code)?;
        cursor.push::<OptStringFact>(&name)?;
        cursor.push::<OptStringFact>(&detail)
    });
    match reason {
        InvalidDeclarationReason::RecursiveRuntimeStruct { cycle } => draft.with_string_ids(cycle),
        _ => draft,
    }
}

pub(crate) fn deferred_feature(feature: StringId, span: Option<SourceSpan>) -> DiagnosticDraft {
    deferred_feature_reason(DeferredFeatureReason::NamedFeature { feature }, span)
}

pub(crate) fn deferred_feature_reason(
    reason: DeferredFeatureReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (code, feature) = DeferredFeatureCode::split(&reason);
    DiagnosticDraft::with_facts(&DEFERRED_FEATURE, span, |cursor| {
        cursor.push::<UnitFact<DeferredFeatureCode>>(&code)?;
        cursor.push::<OptStringFact>(&feature)
    })
}
/// The invalid-type-annotation draft preserves its context, reason code and optional found token.
pub(crate) fn invalid_type_annotation(
    context: TypeAnnotationContext,
    reason: InvalidTypeAnnotationReason,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let (code, token) = InvalidTypeAnnotationCode::split(&reason);
    if let Some(misplaced) = token.and_then(|found| misplaced_documentation(found.tag(), span)) {
        return misplaced;
    }
    DiagnosticDraft::with_facts(&INVALID_TYPE_ANNOTATION, span, |cursor| {
        cursor.push::<UnitFact<TypeAnnotationContext>>(&context)?;
        cursor.push::<UnitFact<InvalidTypeAnnotationCode>>(&code)?;
        cursor.push::<OptTokenFact>(&token)
    })
}
/// Selects the compact family from the namespace pair.
pub(crate) fn namespace_misuse(
    name: StringId,
    expected: NameNamespace,
    found: NameNamespace,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    match (expected, found) {
        (NameNamespace::Type, NameNamespace::Value) => {
            value_used_as_type_row(name, expected, found, span)
        }
        (NameNamespace::Value, NameNamespace::Type) => type_used_as_value_row(
            name,
            expected,
            found,
            TypeUsedAsValueReason::BareTypeName,
            span,
        ),
        _ => unknown_name_row(name, expected, found, span),
    }
}

diagnostic_family! {
    INVALID_TYPE_ANNOTATION {
        internal: 1014,
        stable: "MOTH-SYNTAX-0014",
        category: DiagnosticCategory::Syntax,
        severity: DiagnosticSeverity::Error,
        title: "Invalid type annotation",
        facts: [
            context: UnitFact<TypeAnnotationContext>,
            code: UnitFact<InvalidTypeAnnotationCode>,
            token: OptTokenFact,
        ],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: code,
        view: InvalidTypeAnnotationView,
        render: render_invalid_type_annotation,
    }
}

diagnostic_family! {
    UNKNOWN_NAME {
        internal: 3001,
        stable: "MOTH-RULE-0001",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Unknown name",
        facts: [
            name: StringFact,
            expected: UnitFact<NameNamespace>,
            found: UnitFact<NameNamespace>,
        ],
        labels: [],
        extra: None,
        ctor: generated unknown_name_row,
        view: UnknownNameView,
        render: render_unknown_name,
    }
}

diagnostic_family! {
    IDENTIFIER_NAMING_CONVENTION {
        internal: 3021,
        stable: "MOTH-RULE-0021",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Identifier naming convention",
        facts: [
            name: StringFact,
            expected_style: UnitFact<NamingConvention>,
        ],
        labels: [LabelMessageCode::EXTERNAL_IMPORT_SITE],
        extra: None,
        ctor: generated identifier_naming_convention,
        view: IdentifierNamingConventionView,
        render: render_identifier_naming_convention,
    }
}

diagnostic_family! {
    INVALID_TOP_LEVEL_RUNTIME_STATEMENT {
        internal: 3023,
        stable: "MOTH-RULE-0023",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid top-level runtime statement",
        facts: [],
        labels: [],
        extra: None,
        ctor: generated invalid_top_level_runtime_statement,
        view: InvalidTopLevelRuntimeStatementView,
        render: render_title_only,
    }
}

diagnostic_family! {
    RESERVED_BUILTIN_NAME {
        internal: 3027,
        stable: "MOTH-RULE-0027",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Reserved builtin name",
        facts: [name: StringFact],
        labels: [],
        extra: None,
        ctor: generated reserved_builtin_name,
        view: ReservedBuiltinNameView,
        render: render_reserved_builtin_name,
    }
}

diagnostic_family! {
    INVALID_SIGNATURE_MEMBER {
        internal: 3028,
        stable: "MOTH-RULE-0028",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid signature member",
        facts: [reason: UnitFact<InvalidSignatureMemberReason>],
        labels: [
            LabelMessageCode::CALLBACK_CONSTRAINT,
            LabelMessageCode::UNNAMED_CALLBACK_INPUT,
        ],
        extra: None,
        ctor: generated invalid_signature_member,
        reason_key: reason,
        view: InvalidSignatureMemberView,
        render: render_invalid_signature_member,
    }
}

diagnostic_family! {
    INVALID_STRUCT_DEFAULT_VALUE {
        internal: 3030,
        stable: "MOTH-RULE-0030",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid struct default value",
        facts: [],
        labels: [],
        extra: None,
        ctor: generated invalid_struct_default_value,
        view: InvalidStructDefaultValueView,
        render: render_invalid_struct_default_value,
    }
}

diagnostic_family! {
    MISSING_DECLARATION_INITIALIZER {
        internal: 3031,
        stable: "MOTH-RULE-0031",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Missing declaration initializer",
        facts: [name: StringFact],
        labels: [],
        extra: None,
        ctor: generated missing_declaration_initializer,
        view: MissingDeclarationInitializerView,
        render: render_missing_declaration_initializer,
    }
}

diagnostic_family! {
    VALUE_USED_AS_TYPE {
        internal: 3036,
        stable: "MOTH-RULE-0036",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Value used as type",
        facts: [
            name: StringFact,
            expected: UnitFact<NameNamespace>,
            found: UnitFact<NameNamespace>,
        ],
        labels: [],
        extra: None,
        ctor: generated value_used_as_type_row,
        view: ValueUsedAsTypeView,
        render: render_value_used_as_type,
    }
}

diagnostic_family! {
    TYPE_USED_AS_VALUE {
        internal: 3037,
        stable: "MOTH-RULE-0037",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Type used as value",
        facts: [
            name: StringFact,
            expected: UnitFact<NameNamespace>,
            found: UnitFact<NameNamespace>,
            reason: UnitFact<TypeUsedAsValueReason>,
        ],
        labels: [],
        extra: None,
        ctor: generated type_used_as_value_row,
        reason_key: reason,
        view: TypeUsedAsValueView,
        render: render_type_used_as_value,
    }
}

diagnostic_family! {
    RESERVED_NAME_COLLISION {
        internal: 3039,
        stable: "MOTH-RULE-0039",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Reserved name collision",
        facts: [
            name: StringFact,
            reserved_by: UnitFact<ReservedNameOwner>,
        ],
        labels: [LabelMessageCode::EXTERNAL_IMPORT_SITE],
        extra: None,
        ctor: generated reserved_name_collision,
        view: ReservedNameCollisionView,
        render: render_reserved_name_collision,
    }
}

// For RecursiveRuntimeStruct, StringIds stores each cycle path's final component in traversal
// order, without a repeated closing entry.
diagnostic_family! {
    INVALID_DECLARATION {
        internal: 3043,
        stable: "MOTH-RULE-0043",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid declaration",
        facts: [
            code: UnitFact<InvalidDeclarationCode>,
            name: OptStringFact,
            detail: OptStringFact,
        ],
        labels: [LabelMessageCode::PREVIOUS_DECLARATION],
        extra: StringIds,
        ctor: manual,
        reason_key: code,
        view: InvalidDeclarationView,
        render: render_invalid_declaration,
    }
}

diagnostic_family! {
    INVALID_ASSIGNMENT_TARGET {
        internal: 3044,
        stable: "MOTH-RULE-0044",
        category: DiagnosticCategory::Rule,
        severity: DiagnosticSeverity::Error,
        title: "Invalid assignment target",
        facts: [
            reason: AssignmentTargetReasonFact,
            target_name: OptStringFact,
            field_name: OptStringFact,
            root_binding_name: OptStringFact,
        ],
        labels: [LabelMessageCode::IMMUTABLE_BINDING_DECLARATION],
        extra: None,
        ctor: manual,
        reason_key: reason,
        view: InvalidAssignmentTargetView,
        render: render_invalid_assignment_target,
    }
}

diagnostic_family! {
    ANONYMOUS_TYPE_BOUNDARY {
        internal: 2008,
        stable: "MOTH-TYPE-0008",
        category: DiagnosticCategory::Type,
        severity: DiagnosticSeverity::Error,
        title: "An anonymous type cannot be inferred as a collection element, map entry or generic argument. Use a named Custom Type instead.",
        facts: [],
        labels: [],
        extra: None,
        ctor: generated anonymous_type_boundary,
        view: AnonymousTypeBoundaryView,
        render: render_title_only,
    }
}

diagnostic_family! {
    UNSUPPORTED_RUNTIME_MEMBER {
        internal: 2007,
        stable: "MOTH-TYPE-0007",
        category: DiagnosticCategory::Type,
        severity: DiagnosticSeverity::Error,
        title: "Constant member cannot be materialised at runtime",
        facts: [path: StringFact],
        labels: [],
        extra: None,
        ctor: generated unsupported_runtime_member,
        view: UnsupportedRuntimeMemberView,
        render: render_unsupported_runtime_member,
    }
}

diagnostic_family! {
    MISSING_ANONYMOUS_RECEIVER {
        internal: 2006,
        stable: "MOTH-TYPE-0006",
        category: DiagnosticCategory::Type,
        severity: DiagnosticSeverity::Error,
        title: "Runtime anonymous literal requires an established receiving type",
        facts: [],
        labels: [],
        extra: None,
        ctor: generated missing_anonymous_receiver,
        view: MissingAnonymousReceiverView,
        render: render_title_only,
    }
}

diagnostic_family! {
    DEFERRED_FEATURE {
        internal: 7001,
        stable: "MOTH-DEFERRED-0001",
        category: DiagnosticCategory::DeferredFeature,
        severity: DiagnosticSeverity::Error,
        title: "Deferred feature",
        facts: [
            code: UnitFact<DeferredFeatureCode>,
            feature: OptStringFact,
        ],
        labels: [],
        extra: None,
        ctor: manual,
        reason_key: code,
        view: DeferredFeatureView,
        render: render_deferred_feature,
    }
}

pub(in crate::compiler_frontend::compiler_messages::diagnostics) const FAMILIES: &[FamilyRow] = &[
    DUPLICATE_DECLARATION,
    UNKNOWN_VALUE_NAME,
    UNKNOWN_TYPE_NAME,
    UNKNOWN_NAMESPACE_MEMBER,
    INVALID_TYPE_ANNOTATION,
    UNKNOWN_NAME,
    IDENTIFIER_NAMING_CONVENTION,
    INVALID_TOP_LEVEL_RUNTIME_STATEMENT,
    RESERVED_BUILTIN_NAME,
    INVALID_SIGNATURE_MEMBER,
    INVALID_STRUCT_DEFAULT_VALUE,
    MISSING_DECLARATION_INITIALIZER,
    VALUE_USED_AS_TYPE,
    TYPE_USED_AS_VALUE,
    RESERVED_NAME_COLLISION,
    INVALID_DECLARATION,
    INVALID_ASSIGNMENT_TARGET,
    MISSING_ANONYMOUS_RECEIVER,
    UNSUPPORTED_RUNTIME_MEMBER,
    ANONYMOUS_TYPE_BOUNDARY,
    DEFERRED_FEATURE,
];
