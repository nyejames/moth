//! Secondary labels in the compact store, and the draft form that feeds them.
//!
//! WHAT: a draft label carries its span, a message code and two data words. Type words among those data words
//! stay pending until `DiagnosticDraft::capture_types` rewrites them to display IDs. Compaction packs each label
//! into one word, with an optional row in `label_data` for the codes that carry data.
//! WHY: `LabelDraftMessage` carries label inputs, with variable type lists stored in the draft's
//! extra part until compaction moves them into the store.

use super::facts::{
    FactCapacityError, IdRemap, pending_type_word, string_word, type_display_from_word,
};
use super::families::calls_data::{cast_method_from_word, cast_method_word};
use super::foreign::SiteRef;
use super::store::DiagnosticStore;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::build_config::BuildConfigValueOrigin;
use crate::compiler_frontend::builtins::casts::traits::{BUILTIN_CAST_TRAIT_ROWS, CoreCastTrait};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostic_types::TypeDisplayId;
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringId;

/// One compact-owned generic substitution label input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GenericSubstitutionDiagnostic {
    pub(crate) parameter_name: StringId,
    pub(crate) concrete_type_id: TypeId,
}

/// A secondary label message supplied to a compact diagnostic draft.
///
/// A primary label reuses these messages; its span is the record's primary span.
#[derive(Clone, Debug)]
pub(crate) enum LabelDraftMessage<'a> {
    PreviousDeclaration,
    ExpectedTypeOrigin,
    FoundTypeOrigin,
    ConstructorFieldDeclaration,
    EarlierSelectedField,
    EarlierCaptureBinding,
    ConflictingAccess,
    MapKeyUse,
    CapturedValueDeclared,
    /// The earlier entry whose known key a later entry repeats.
    EarlierMapKey,
    ConstReferenceAcquired,
    ConstInvalidatingWrite,
    #[cfg(test)]
    ValueMovedHere,
    ConfigInputOrigin {
        input_name: StringId,
        origin: BuildConfigValueOrigin,
    },
    TraitRequirementSite,
    ReceiverMethodSite,
    CommonFieldSite,
    ReceiverLimitRequirement {
        trait_name: StringId,
        requirement_name: StringId,
    },
    ConversionMethod {
        method: CoreCastTrait,
        receiver_type: Option<TypeId>,
    },
    ConversionCandidate {
        method: CoreCastTrait,
        receiver_type: TypeId,
        evaluation: CallableEvaluation,
        signature: &'a FunctionSignature,
    },
    EarlierDirective,
    EarlierSectionMarker,
    ConstCallSite,
    DependencyCycleParticipant,
    EarlierTemplateHeadItem,
    ConflictsWithEarlierHeadItem,
    TemplateStartsHere,
    SlotLoopStartsHere,
    SlotValueCapturedHere,
    /// The first supply of a slot value which a later one repeats.
    EarlierSlotValue,
    TemplateInsertApplication,
    /// The innermost source scope that the file ended without closing.
    UnclosedScopeStartsHere,
    UnclosedDelimiterStartsHere,
    InnerBlockCloser,
    /// The scope closer before disallowed trailing content.
    ScopeCloserBeforeThis,
    MissingExportDeclaration,
    ExternalImportSite,
    RootLocalDeclarationSite,
    GenericInstantiationBodySite,
    GenericInstantiationDeclarationSite,
    GenericInstantiationSubstitutions {
        substitutions: Vec<GenericSubstitutionDiagnostic>,
    },
    GenericInferencePreviousEvidence,
    ImmutableBindingDeclaration,
    TypedFailureProducer {
        error_type_id: TypeId,
    },
    ImplicitFailureProducer,
    BuiltinFailureCall,
    BuiltinFailureOrigin,
    BuiltinWriteBackOrigin {
        target_type_id: TypeId,
    },
    RequiredConstraint,
    /// The trait name in a conformance whose method fails a guarantee.
    ConformanceConstraint,
    /// The trait's own `must` for the guarantee a conformance requires.
    TraitConstraint,
    ConstraintDemand,
    /// A closure that fails a guarantee it owes.
    ClosureConstraint,
    /// The callback parameter's own `must` for a guarantee a callback owes.
    CallbackConstraint,
    /// The callback input that a closure leaves out.
    UnnamedCallbackInput,
    EarlierConstraint,
    EarlierDocumentation,
    ConstraintEvidence,
    ConstraintCallHop,
}

/// The message of a compact label. Each variant of `LabelDraftMessage` has one code, and a label
/// without a message has `NONE`. Codes are internal to one compiler build and carry no meaning outside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LabelMessageCode(u8);

impl LabelMessageCode {
    pub(super) const NONE: Self = Self(0);
    pub(super) const PREVIOUS_DECLARATION: Self = Self(1);
    pub(super) const EARLIER_SELECTED_FIELD: Self = Self(52);
    pub(super) const EARLIER_CAPTURE_BINDING: Self = Self(53);
    pub(super) const EARLIER_CONSTRAINT: Self = Self(54);
    pub(super) const CONFORMANCE_CONSTRAINT: Self = Self(55);
    pub(super) const TRAIT_CONSTRAINT: Self = Self(56);
    pub(super) const EARLIER_DOCUMENTATION: Self = Self(57);
    pub(super) const CLOSURE_CONSTRAINT: Self = Self(58);
    pub(super) const CALLBACK_CONSTRAINT: Self = Self(59);
    pub(super) const CAPTURED_VALUE_DECLARED: Self = Self(60);
    pub(super) const UNNAMED_CALLBACK_INPUT: Self = Self(61);
    pub(super) const CONVERSION_METHOD: Self = Self(62);
    pub(super) const CONVERSION_CANDIDATE: Self = Self(63);
    pub(super) const CONSTRAINT_DEMAND: Self = Self(64);
    pub(super) const COMMON_FIELD_SITE: Self = Self(65);
    pub(super) const RECEIVER_LIMIT_REQUIREMENT: Self = Self(66);
    pub(super) const CONSTRUCTOR_FIELD_DECLARATION: Self = Self(67);
    pub(super) const CONFLICTING_ACCESS: Self = Self(2);
    #[cfg(test)]
    pub(super) const VALUE_MOVED_HERE: Self = Self(3);
    pub(super) const CONFIG_INPUT_ORIGIN: Self = Self(4);
    pub(super) const TRAIT_REQUIREMENT_SITE: Self = Self(5);
    pub(super) const GENERIC_INSTANTIATION_BODY_SITE: Self = Self(6);
    pub(super) const GENERIC_INSTANTIATION_DECLARATION_SITE: Self = Self(7);
    pub(super) const GENERIC_INSTANTIATION_SUBSTITUTIONS: Self = Self(8);
    pub(super) const GENERIC_INFERENCE_PREVIOUS_EVIDENCE: Self = Self(9);
    pub(super) const IMMUTABLE_BINDING_DECLARATION: Self = Self(10);
    pub(super) const TYPED_FAILURE_PRODUCER: Self = Self(11);
    pub(super) const IMPLICIT_FAILURE_PRODUCER: Self = Self(12);
    pub(super) const BUILTIN_FAILURE_CALL: Self = Self(13);
    pub(super) const BUILTIN_FAILURE_ORIGIN: Self = Self(14);
    pub(super) const BUILTIN_WRITE_BACK_ORIGIN: Self = Self(15);
    pub(super) const RECEIVER_METHOD_SITE: Self = Self(16);
    pub(super) const EARLIER_TEMPLATE_HEAD_ITEM: Self = Self(17);
    pub(super) const TEMPLATE_STARTS_HERE: Self = Self(18);
    pub(super) const CONFLICTS_WITH_EARLIER_HEAD_ITEM: Self = Self(19);
    pub(super) const MISSING_EXPORT_DECLARATION: Self = Self(20);
    pub(super) const EXTERNAL_IMPORT_SITE: Self = Self(21);
    pub(super) const ROOT_LOCAL_DECLARATION_SITE: Self = Self(22);
    pub(super) const EARLIER_DIRECTIVE: Self = Self(23);
    pub(super) const EARLIER_SECTION_MARKER: Self = Self(24);
    pub(super) const DEPENDENCY_CYCLE_PARTICIPANT: Self = Self(25);
    pub(super) const CONST_CALL_SITE: Self = Self(26);
    pub(super) const UNCLOSED_SCOPE_STARTS_HERE: Self = Self(27);
    pub(super) const UNCLOSED_DELIMITER_STARTS_HERE: Self = Self(28);
    pub(super) const INNER_BLOCK_CLOSER: Self = Self(29);
    pub(super) const SCOPE_CLOSER_BEFORE_THIS: Self = Self(32);
    pub(super) const REQUIRED_CONSTRAINT: Self = Self(33);
    pub(super) const CONSTRAINT_EVIDENCE: Self = Self(34);
    pub(super) const CONSTRAINT_CALL_HOP: Self = Self(35);
    pub(super) const CONST_REFERENCE_ACQUIRED: Self = Self(36);
    pub(super) const CONST_INVALIDATING_WRITE: Self = Self(37);
    pub(super) const MAP_KEY_USE: Self = Self(38);
    pub(super) const TEMPLATE_INSERT_APPLICATION: Self = Self(39);
    pub(super) const EARLIER_MAP_KEY: Self = Self(40);
    pub(super) const SLOT_LOOP_STARTS_HERE: Self = Self(41);
    pub(super) const EARLIER_SLOT_VALUE: Self = Self(42);
    pub(super) const SLOT_VALUE_CAPTURED_HERE: Self = Self(43);
    pub(super) const EXPECTED_TYPE_ORIGIN: Self = Self(50);
    pub(super) const FOUND_TYPE_ORIGIN: Self = Self(51);

    /// Whether the label keeps a row in `label_data`.
    pub(super) const fn carries_data(self) -> bool {
        matches!(
            self,
            Self::CONFIG_INPUT_ORIGIN
                | Self::RECEIVER_LIMIT_REQUIREMENT
                | Self::GENERIC_INSTANTIATION_SUBSTITUTIONS
                | Self::TYPED_FAILURE_PRODUCER
                | Self::BUILTIN_WRITE_BACK_ORIGIN
                | Self::CONVERSION_METHOD
                | Self::CONVERSION_CANDIDATE
        )
    }

    /// Whether the data row names a range into the shared label type arena.
    pub(super) fn carries_type_list(self) -> bool {
        matches!(
            self,
            Self::GENERIC_INSTANTIATION_SUBSTITUTIONS | Self::CONVERSION_CANDIDATE
        )
    }

    /// Generic instantiation and receiver-limit context can accompany any nested diagnostic.
    /// A message-less label carries no role of its own.
    pub(super) fn is_universal(self) -> bool {
        matches!(
            self,
            Self::NONE
                | Self::GENERIC_INSTANTIATION_BODY_SITE
                | Self::GENERIC_INSTANTIATION_DECLARATION_SITE
                | Self::GENERIC_INSTANTIATION_SUBSTITUTIONS
                | Self::CONST_CALL_SITE
                | Self::RECEIVER_METHOD_SITE
                | Self::RECEIVER_LIMIT_REQUIREMENT
        )
    }

    /// The constant's name, as a diagnostic about a missing label role names it.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::NONE => "NONE",
            Self::PREVIOUS_DECLARATION => "PREVIOUS_DECLARATION",
            Self::EXPECTED_TYPE_ORIGIN => "EXPECTED_TYPE_ORIGIN",
            Self::FOUND_TYPE_ORIGIN => "FOUND_TYPE_ORIGIN",
            Self::CONSTRUCTOR_FIELD_DECLARATION => "CONSTRUCTOR_FIELD_DECLARATION",
            Self::EARLIER_SELECTED_FIELD => "EARLIER_SELECTED_FIELD",
            Self::EARLIER_CAPTURE_BINDING => "EARLIER_CAPTURE_BINDING",
            Self::CONFLICTING_ACCESS => "CONFLICTING_ACCESS",
            Self::MAP_KEY_USE => "MAP_KEY_USE",
            Self::CAPTURED_VALUE_DECLARED => "CAPTURED_VALUE_DECLARED",
            Self::CONST_REFERENCE_ACQUIRED => "CONST_REFERENCE_ACQUIRED",
            Self::CONST_INVALIDATING_WRITE => "CONST_INVALIDATING_WRITE",
            #[cfg(test)]
            Self::VALUE_MOVED_HERE => "VALUE_MOVED_HERE",
            Self::CONFIG_INPUT_ORIGIN => "CONFIG_INPUT_ORIGIN",
            Self::TRAIT_REQUIREMENT_SITE => "TRAIT_REQUIREMENT_SITE",
            Self::GENERIC_INSTANTIATION_BODY_SITE => "GENERIC_INSTANTIATION_BODY_SITE",
            Self::GENERIC_INSTANTIATION_DECLARATION_SITE => {
                "GENERIC_INSTANTIATION_DECLARATION_SITE"
            }
            Self::GENERIC_INSTANTIATION_SUBSTITUTIONS => "GENERIC_INSTANTIATION_SUBSTITUTIONS",
            Self::GENERIC_INFERENCE_PREVIOUS_EVIDENCE => "GENERIC_INFERENCE_PREVIOUS_EVIDENCE",
            Self::IMMUTABLE_BINDING_DECLARATION => "IMMUTABLE_BINDING_DECLARATION",
            Self::TYPED_FAILURE_PRODUCER => "TYPED_FAILURE_PRODUCER",
            Self::IMPLICIT_FAILURE_PRODUCER => "IMPLICIT_FAILURE_PRODUCER",
            Self::BUILTIN_FAILURE_CALL => "BUILTIN_FAILURE_CALL",
            Self::BUILTIN_FAILURE_ORIGIN => "BUILTIN_FAILURE_ORIGIN",
            Self::BUILTIN_WRITE_BACK_ORIGIN => "BUILTIN_WRITE_BACK_ORIGIN",
            Self::RECEIVER_METHOD_SITE => "RECEIVER_METHOD_SITE",
            Self::COMMON_FIELD_SITE => "COMMON_FIELD_SITE",
            Self::RECEIVER_LIMIT_REQUIREMENT => "RECEIVER_LIMIT_REQUIREMENT",
            Self::CONVERSION_METHOD => "CONVERSION_METHOD",
            Self::CONVERSION_CANDIDATE => "CONVERSION_CANDIDATE",
            Self::EARLIER_TEMPLATE_HEAD_ITEM => "EARLIER_TEMPLATE_HEAD_ITEM",
            Self::TEMPLATE_STARTS_HERE => "TEMPLATE_STARTS_HERE",
            Self::SLOT_LOOP_STARTS_HERE => "SLOT_LOOP_STARTS_HERE",
            Self::SLOT_VALUE_CAPTURED_HERE => "SLOT_VALUE_CAPTURED_HERE",
            Self::EARLIER_SLOT_VALUE => "EARLIER_SLOT_VALUE",
            Self::TEMPLATE_INSERT_APPLICATION => "TEMPLATE_INSERT_APPLICATION",
            Self::EARLIER_MAP_KEY => "EARLIER_MAP_KEY",
            Self::UNCLOSED_SCOPE_STARTS_HERE => "UNCLOSED_SCOPE_STARTS_HERE",
            Self::UNCLOSED_DELIMITER_STARTS_HERE => "UNCLOSED_DELIMITER_STARTS_HERE",
            Self::INNER_BLOCK_CLOSER => "INNER_BLOCK_CLOSER",
            Self::SCOPE_CLOSER_BEFORE_THIS => "SCOPE_CLOSER_BEFORE_THIS",
            Self::REQUIRED_CONSTRAINT => "REQUIRED_CONSTRAINT",
            Self::CONFORMANCE_CONSTRAINT => "CONFORMANCE_CONSTRAINT",
            Self::TRAIT_CONSTRAINT => "TRAIT_CONSTRAINT",
            Self::CONSTRAINT_DEMAND => "CONSTRAINT_DEMAND",
            Self::CLOSURE_CONSTRAINT => "CLOSURE_CONSTRAINT",
            Self::CALLBACK_CONSTRAINT => "CALLBACK_CONSTRAINT",
            Self::UNNAMED_CALLBACK_INPUT => "UNNAMED_CALLBACK_INPUT",
            Self::EARLIER_CONSTRAINT => "EARLIER_CONSTRAINT",
            Self::EARLIER_DOCUMENTATION => "EARLIER_DOCUMENTATION",
            Self::CONSTRAINT_EVIDENCE => "CONSTRAINT_EVIDENCE",
            Self::CONSTRAINT_CALL_HOP => "CONSTRAINT_CALL_HOP",
            Self::CONFLICTS_WITH_EARLIER_HEAD_ITEM => "CONFLICTS_WITH_EARLIER_HEAD_ITEM",
            Self::MISSING_EXPORT_DECLARATION => "MISSING_EXPORT_DECLARATION",
            Self::EXTERNAL_IMPORT_SITE => "EXTERNAL_IMPORT_SITE",
            Self::ROOT_LOCAL_DECLARATION_SITE => "ROOT_LOCAL_DECLARATION_SITE",
            Self::EARLIER_DIRECTIVE => "EARLIER_DIRECTIVE",
            Self::EARLIER_SECTION_MARKER => "EARLIER_SECTION_MARKER",
            Self::CONST_CALL_SITE => "CONST_CALL_SITE",
            Self::DEPENDENCY_CYCLE_PARTICIPANT => "DEPENDENCY_CYCLE_PARTICIPANT",
            _ => crate::compiler_bug!(
                CompilerStage::DiagnosticReporting,
                "label codes are the constants above"
            ),
        }
    }
}

/// A label as a constructor builds it. `type_words` marks data words that hold a type word, while
/// `pending_types` marks which of those words still hold a raw `TypeId`.
#[derive(Clone, Copy, Debug)]
pub(super) struct DraftLabel {
    pub(super) span: Option<SourceSpan>,
    pub(super) message: LabelMessageCode,
    /// Bit `i` set means `data[i]` holds a type word.
    pub(super) type_words: u8,
    /// Bit `i` set means `data[i]` still holds a raw `TypeId` that needs a display ID.
    pub(super) pending_types: u8,
    pub(super) data: [u32; 2],
}

/// One type in a variable label list. Only a substitution parameter names a string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DraftLabelType {
    pub(super) detail: LabelTypeDetail,
    pub(super) type_word: DraftType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LabelTypeDetail {
    GenericParameter(u32),
    ConversionReceiver {
        method: CoreCastTrait,
        evaluation: CallableEvaluation,
        mutable: bool,
        never_returns: bool,
    },
    ConversionParameter {
        mutable: bool,
    },
    ConversionSuccess,
    ConversionError,
}

/// A type word inside a draft: a raw `TypeId` still to be captured, or a display word already captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DraftType {
    Pending(u32),
    Captured(u32),
}

/// A compact label type. The enclosing label code determines how to interpret `detail`.
#[derive(Clone, Copy, Debug)]
pub(super) struct LabelTypeRecord {
    detail: u32,
    type_word: u32,
}

const _: () = assert!(
    size_of::<LabelTypeRecord>() == 8,
    "label type entries are locked at 8 bytes"
);

// The receiver row combines a core cast catalogue index with three independent display flags.
const RECEIVER_MUTABLE: u32 = 1;
const RECEIVER_CONST: u32 = 2;
const RECEIVER_NEVER: u32 = 4;
const RECEIVER_FLAG_BITS: u32 = 3;
const _: () = assert!(BUILTIN_CAST_TRAIT_ROWS.len() <= 1 << (u32::BITS - RECEIVER_FLAG_BITS));

const SHARED_PARAMETER: u32 = 0;
const MUTABLE_PARAMETER: u32 = 1;
const SUCCESS_SLOT: u32 = 2;
const ERROR_SLOT: u32 = 3;

impl LabelTypeRecord {
    fn type_id(self) -> TypeDisplayId {
        type_display_from_word(self.type_word).expect("captured list types are display ids")
    }
}

/// Encodes one compact-owned label message. A label without a message encodes as `NONE` and keeps its span.
/// Variable type lists are appended to `label_types`, the draft's arena.
///
/// The match is exhaustive on purpose: a new `LabelDraftMessage` variant must choose its code here.
pub(super) fn encode_label(
    span: Option<SourceSpan>,
    message: Option<LabelDraftMessage<'_>>,
    label_types: &mut Vec<DraftLabelType>,
) -> Result<DraftLabel, FactCapacityError> {
    let plain = |code: LabelMessageCode| DraftLabel {
        span,
        message: code,
        type_words: 0,
        pending_types: 0,
        data: [0, 0],
    };
    let Some(message) = message else {
        return Ok(plain(LabelMessageCode::NONE));
    };
    Ok(match message {
        LabelDraftMessage::PreviousDeclaration => plain(LabelMessageCode::PREVIOUS_DECLARATION),
        LabelDraftMessage::ExpectedTypeOrigin => plain(LabelMessageCode::EXPECTED_TYPE_ORIGIN),
        LabelDraftMessage::FoundTypeOrigin => plain(LabelMessageCode::FOUND_TYPE_ORIGIN),
        LabelDraftMessage::ConstructorFieldDeclaration => {
            plain(LabelMessageCode::CONSTRUCTOR_FIELD_DECLARATION)
        }
        LabelDraftMessage::EarlierSelectedField => plain(LabelMessageCode::EARLIER_SELECTED_FIELD),
        LabelDraftMessage::EarlierCaptureBinding => {
            plain(LabelMessageCode::EARLIER_CAPTURE_BINDING)
        }
        LabelDraftMessage::ConflictingAccess => plain(LabelMessageCode::CONFLICTING_ACCESS),
        LabelDraftMessage::MapKeyUse => plain(LabelMessageCode::MAP_KEY_USE),
        LabelDraftMessage::CapturedValueDeclared => {
            plain(LabelMessageCode::CAPTURED_VALUE_DECLARED)
        }
        LabelDraftMessage::EarlierMapKey => plain(LabelMessageCode::EARLIER_MAP_KEY),
        LabelDraftMessage::EarlierSlotValue => plain(LabelMessageCode::EARLIER_SLOT_VALUE),
        LabelDraftMessage::ConstReferenceAcquired => {
            plain(LabelMessageCode::CONST_REFERENCE_ACQUIRED)
        }
        LabelDraftMessage::ConstInvalidatingWrite => {
            plain(LabelMessageCode::CONST_INVALIDATING_WRITE)
        }
        #[cfg(test)]
        LabelDraftMessage::ValueMovedHere => plain(LabelMessageCode::VALUE_MOVED_HERE),
        LabelDraftMessage::ConfigInputOrigin { input_name, origin } => DraftLabel {
            data: [string_word(input_name)?, origin_code(origin)],
            ..plain(LabelMessageCode::CONFIG_INPUT_ORIGIN)
        },
        LabelDraftMessage::TraitRequirementSite => plain(LabelMessageCode::TRAIT_REQUIREMENT_SITE),
        LabelDraftMessage::ReceiverMethodSite => plain(LabelMessageCode::RECEIVER_METHOD_SITE),
        LabelDraftMessage::CommonFieldSite => plain(LabelMessageCode::COMMON_FIELD_SITE),
        LabelDraftMessage::ReceiverLimitRequirement {
            trait_name,
            requirement_name,
        } => DraftLabel {
            data: [string_word(trait_name)?, string_word(requirement_name)?],
            ..plain(LabelMessageCode::RECEIVER_LIMIT_REQUIREMENT)
        },
        LabelDraftMessage::ConversionMethod {
            method,
            receiver_type,
        } => {
            let type_mask = if receiver_type.is_some() { 0b10 } else { 0 };
            DraftLabel {
                data: [
                    cast_method_word(method),
                    receiver_type
                        .map(pending_type_word)
                        .transpose()?
                        .unwrap_or(0),
                ],
                type_words: type_mask,
                pending_types: type_mask,
                ..plain(LabelMessageCode::CONVERSION_METHOD)
            }
        }
        LabelDraftMessage::ConversionCandidate {
            method,
            receiver_type,
            evaluation,
            signature,
        } => DraftLabel {
            data: encode_conversion_candidate(
                label_types,
                method,
                receiver_type,
                evaluation,
                signature,
            )?,
            ..plain(LabelMessageCode::CONVERSION_CANDIDATE)
        },
        LabelDraftMessage::EarlierDirective => plain(LabelMessageCode::EARLIER_DIRECTIVE),
        LabelDraftMessage::EarlierSectionMarker => plain(LabelMessageCode::EARLIER_SECTION_MARKER),
        LabelDraftMessage::DependencyCycleParticipant => {
            plain(LabelMessageCode::DEPENDENCY_CYCLE_PARTICIPANT)
        }
        LabelDraftMessage::EarlierTemplateHeadItem => {
            plain(LabelMessageCode::EARLIER_TEMPLATE_HEAD_ITEM)
        }
        LabelDraftMessage::ConflictsWithEarlierHeadItem => {
            plain(LabelMessageCode::CONFLICTS_WITH_EARLIER_HEAD_ITEM)
        }
        LabelDraftMessage::TemplateStartsHere => plain(LabelMessageCode::TEMPLATE_STARTS_HERE),
        LabelDraftMessage::SlotLoopStartsHere => plain(LabelMessageCode::SLOT_LOOP_STARTS_HERE),
        LabelDraftMessage::SlotValueCapturedHere => {
            plain(LabelMessageCode::SLOT_VALUE_CAPTURED_HERE)
        }
        LabelDraftMessage::TemplateInsertApplication => {
            plain(LabelMessageCode::TEMPLATE_INSERT_APPLICATION)
        }
        LabelDraftMessage::UnclosedScopeStartsHere => {
            plain(LabelMessageCode::UNCLOSED_SCOPE_STARTS_HERE)
        }
        LabelDraftMessage::UnclosedDelimiterStartsHere => {
            plain(LabelMessageCode::UNCLOSED_DELIMITER_STARTS_HERE)
        }
        LabelDraftMessage::InnerBlockCloser => plain(LabelMessageCode::INNER_BLOCK_CLOSER),
        LabelDraftMessage::ScopeCloserBeforeThis => {
            plain(LabelMessageCode::SCOPE_CLOSER_BEFORE_THIS)
        }
        LabelDraftMessage::ConstCallSite => plain(LabelMessageCode::CONST_CALL_SITE),
        LabelDraftMessage::MissingExportDeclaration => {
            plain(LabelMessageCode::MISSING_EXPORT_DECLARATION)
        }
        LabelDraftMessage::ExternalImportSite => plain(LabelMessageCode::EXTERNAL_IMPORT_SITE),
        LabelDraftMessage::RootLocalDeclarationSite => {
            plain(LabelMessageCode::ROOT_LOCAL_DECLARATION_SITE)
        }
        LabelDraftMessage::GenericInstantiationBodySite => {
            plain(LabelMessageCode::GENERIC_INSTANTIATION_BODY_SITE)
        }
        LabelDraftMessage::GenericInstantiationDeclarationSite => {
            plain(LabelMessageCode::GENERIC_INSTANTIATION_DECLARATION_SITE)
        }
        LabelDraftMessage::GenericInstantiationSubstitutions {
            substitutions: entries,
        } => {
            let start = word_index(label_types.len())?;
            let len = word_index(entries.len())?;
            for entry in entries {
                label_types.push(DraftLabelType::pending(
                    LabelTypeDetail::GenericParameter(string_word(entry.parameter_name)?),
                    entry.concrete_type_id,
                )?);
            }
            DraftLabel {
                data: [start, len],
                ..plain(LabelMessageCode::GENERIC_INSTANTIATION_SUBSTITUTIONS)
            }
        }
        LabelDraftMessage::GenericInferencePreviousEvidence => {
            plain(LabelMessageCode::GENERIC_INFERENCE_PREVIOUS_EVIDENCE)
        }
        LabelDraftMessage::ImmutableBindingDeclaration => {
            plain(LabelMessageCode::IMMUTABLE_BINDING_DECLARATION)
        }
        LabelDraftMessage::TypedFailureProducer { error_type_id } => DraftLabel {
            type_words: 0b01,
            pending_types: 0b01,
            data: [pending_type_word(error_type_id)?, 0],
            ..plain(LabelMessageCode::TYPED_FAILURE_PRODUCER)
        },
        LabelDraftMessage::ImplicitFailureProducer => {
            plain(LabelMessageCode::IMPLICIT_FAILURE_PRODUCER)
        }
        LabelDraftMessage::BuiltinFailureCall => plain(LabelMessageCode::BUILTIN_FAILURE_CALL),
        LabelDraftMessage::BuiltinFailureOrigin => plain(LabelMessageCode::BUILTIN_FAILURE_ORIGIN),
        LabelDraftMessage::BuiltinWriteBackOrigin { target_type_id } => DraftLabel {
            type_words: 0b01,
            pending_types: 0b01,
            data: [pending_type_word(target_type_id)?, 0],
            ..plain(LabelMessageCode::BUILTIN_WRITE_BACK_ORIGIN)
        },
        LabelDraftMessage::RequiredConstraint => plain(LabelMessageCode::REQUIRED_CONSTRAINT),
        LabelDraftMessage::ConformanceConstraint => plain(LabelMessageCode::CONFORMANCE_CONSTRAINT),
        LabelDraftMessage::TraitConstraint => plain(LabelMessageCode::TRAIT_CONSTRAINT),
        LabelDraftMessage::ConstraintDemand => plain(LabelMessageCode::CONSTRAINT_DEMAND),
        LabelDraftMessage::ClosureConstraint => plain(LabelMessageCode::CLOSURE_CONSTRAINT),
        LabelDraftMessage::CallbackConstraint => plain(LabelMessageCode::CALLBACK_CONSTRAINT),
        LabelDraftMessage::UnnamedCallbackInput => plain(LabelMessageCode::UNNAMED_CALLBACK_INPUT),
        LabelDraftMessage::EarlierConstraint => plain(LabelMessageCode::EARLIER_CONSTRAINT),
        LabelDraftMessage::EarlierDocumentation => plain(LabelMessageCode::EARLIER_DOCUMENTATION),
        LabelDraftMessage::ConstraintEvidence => plain(LabelMessageCode::CONSTRAINT_EVIDENCE),
        LabelDraftMessage::ConstraintCallHop => plain(LabelMessageCode::CONSTRAINT_CALL_HOP),
    })
}

/// Exhaustive so a new build-config origin must choose its code here.
fn origin_code(origin: BuildConfigValueOrigin) -> u32 {
    match origin {
        BuildConfigValueOrigin::ExplicitInput => 1,
        BuildConfigValueOrigin::BuilderGlobal => 2,
        BuildConfigValueOrigin::FixedProjectField => 3,
        BuildConfigValueOrigin::DeclarationDefault => 4,
    }
}

/// The origin that `origin_code` wrote for a stored word. A word `origin_code` never writes has no origin.
fn origin_from_code(word: u32) -> Option<BuildConfigValueOrigin> {
    match word {
        1 => Some(BuildConfigValueOrigin::ExplicitInput),
        2 => Some(BuildConfigValueOrigin::BuilderGlobal),
        3 => Some(BuildConfigValueOrigin::FixedProjectField),
        4 => Some(BuildConfigValueOrigin::DeclarationDefault),
        _ => None,
    }
}

fn encode_conversion_candidate(
    label_types: &mut Vec<DraftLabelType>,
    method: CoreCastTrait,
    receiver_type: TypeId,
    evaluation: CallableEvaluation,
    signature: &FunctionSignature,
) -> Result<[u32; 2], FactCapacityError> {
    let Some((receiver, parameters)) = signature.parameters.split_first() else {
        crate::compiler_bug!(
            CompilerStage::DiagnosticReporting,
            "a conversion candidate must have a receiver"
        );
    };
    let returns = signature.return_contract.ordinary();
    let start = label_types.len();
    label_types.push(DraftLabelType::pending(
        LabelTypeDetail::ConversionReceiver {
            method,
            evaluation,
            mutable: receiver.value_mode.is_mutable(),
            never_returns: returns.is_none(),
        },
        receiver_type,
    )?);
    for parameter in parameters {
        label_types.push(DraftLabelType::pending(
            LabelTypeDetail::ConversionParameter {
                mutable: parameter.value_mode.is_mutable(),
            },
            parameter.type_id,
        )?);
    }
    if let Some(returns) = returns {
        for &type_id in returns.success() {
            label_types.push(DraftLabelType::pending(
                LabelTypeDetail::ConversionSuccess,
                type_id,
            )?);
        }
        if let Some(error) = returns.error() {
            label_types.push(DraftLabelType::pending(
                LabelTypeDetail::ConversionError,
                error,
            )?);
        }
    }
    Ok([word_index(start)?, word_index(label_types.len() - start)?])
}

/// A draft-local index or count as a word. Counts beyond `u32::MAX` cannot be stored.
fn word_index(value: usize) -> Result<u32, FactCapacityError> {
    u32::try_from(value).map_err(|_| FactCapacityError)
}

/// One packed label message: an 8-bit message code and a 24-bit `label_data` row index.
///
/// Bits 24-31 hold the message code. Bits 0-23 hold the row index, which is meaningful only when
/// the code carries data. Zero is `NONE`, so a stored primary label is present exactly when its
/// word is not `NONE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LabelWord(u32);

const CODE_SHIFT: u32 = 24;
const DATA_INDEX_MASK: u32 = (1 << CODE_SHIFT) - 1;

impl LabelWord {
    pub(super) const NONE: Self = Self(0);

    /// Packs a message code with its data row. `data_index` is meaningful only for codes that carry
    /// data; compaction passes 0 otherwise. A primary label never stores `NONE`.
    pub(super) fn pack(code: LabelMessageCode, data_index: u32) -> Self {
        assert!(
            data_index <= DATA_INDEX_MASK,
            "label data rows fit in 24 bits; compaction checks the label_data limit first"
        );
        Self((u32::from(code.0) << CODE_SHIFT) | data_index)
    }

    pub(super) fn is_none(self) -> bool {
        self == Self::NONE
    }

    /// The message code of the stored word.
    pub(super) fn message_code(self) -> LabelMessageCode {
        LabelMessageCode((self.0 >> CODE_SHIFT) as u8)
    }

    /// The `label_data` row of a code that carries data, or `None` for the others.
    pub(super) fn data_index(self) -> Option<usize> {
        self.message_code()
            .carries_data()
            .then_some((self.0 & DATA_INDEX_MASK) as usize)
    }

    /// The message as a renderer reads it: the code's data, decoded from its `label_data` row or
    /// from the substitution arena for the substitution code.
    pub(super) fn message<'a>(self, store: &'a DiagnosticStore) -> DurableLabelMessage<'a> {
        let row = || {
            let index = self
                .data_index()
                .expect("label codes that carry data have a label_data row");
            store.label_data[index]
        };
        let type_word = |word: u32| {
            type_display_from_word(word).expect("captured label type words are display ids")
        };
        let type_list = || {
            let [start, len] = row();
            let start = start as usize;
            &store.substitutions[start..start + len as usize]
        };

        match self.message_code() {
            LabelMessageCode::NONE => DurableLabelMessage::None,
            LabelMessageCode::PREVIOUS_DECLARATION => DurableLabelMessage::PreviousDeclaration,
            LabelMessageCode::EXPECTED_TYPE_ORIGIN => DurableLabelMessage::ExpectedTypeOrigin,
            LabelMessageCode::FOUND_TYPE_ORIGIN => DurableLabelMessage::FoundTypeOrigin,
            LabelMessageCode::CONSTRUCTOR_FIELD_DECLARATION => {
                DurableLabelMessage::ConstructorFieldDeclaration
            }
            LabelMessageCode::EARLIER_SELECTED_FIELD => DurableLabelMessage::EarlierSelectedField,
            LabelMessageCode::EARLIER_CAPTURE_BINDING => DurableLabelMessage::EarlierCaptureBinding,
            LabelMessageCode::CONFLICTING_ACCESS => DurableLabelMessage::ConflictingAccess,
            LabelMessageCode::MAP_KEY_USE => DurableLabelMessage::MapKeyUse,
            LabelMessageCode::CAPTURED_VALUE_DECLARED => DurableLabelMessage::CapturedValueDeclared,
            LabelMessageCode::EARLIER_MAP_KEY => DurableLabelMessage::EarlierMapKey,
            LabelMessageCode::EARLIER_SLOT_VALUE => DurableLabelMessage::EarlierSlotValue,
            LabelMessageCode::CONST_REFERENCE_ACQUIRED => {
                DurableLabelMessage::ConstReferenceAcquired
            }
            LabelMessageCode::CONST_INVALIDATING_WRITE => {
                DurableLabelMessage::ConstInvalidatingWrite
            }
            #[cfg(test)]
            LabelMessageCode::VALUE_MOVED_HERE => DurableLabelMessage::ValueMovedHere,
            LabelMessageCode::CONFIG_INPUT_ORIGIN => {
                let [input_name, origin] = row();
                DurableLabelMessage::ConfigInputOrigin {
                    input_name: StringId::from_index(input_name),
                    origin: origin_from_code(origin)
                        .expect("config origin rows hold a valid origin"),
                }
            }
            LabelMessageCode::TRAIT_REQUIREMENT_SITE => DurableLabelMessage::TraitRequirementSite,
            LabelMessageCode::GENERIC_INSTANTIATION_BODY_SITE => {
                DurableLabelMessage::GenericInstantiationBodySite
            }
            LabelMessageCode::GENERIC_INSTANTIATION_DECLARATION_SITE => {
                DurableLabelMessage::GenericInstantiationDeclarationSite
            }
            LabelMessageCode::GENERIC_INSTANTIATION_SUBSTITUTIONS => {
                DurableLabelMessage::GenericInstantiationSubstitutions(GenericSubstitutions {
                    records: type_list(),
                })
            }
            LabelMessageCode::GENERIC_INFERENCE_PREVIOUS_EVIDENCE => {
                DurableLabelMessage::GenericInferencePreviousEvidence
            }
            LabelMessageCode::IMMUTABLE_BINDING_DECLARATION => {
                DurableLabelMessage::ImmutableBindingDeclaration
            }
            LabelMessageCode::TYPED_FAILURE_PRODUCER => {
                let [error_type, _] = row();
                DurableLabelMessage::TypedFailureProducer {
                    error_type: type_word(error_type),
                }
            }
            LabelMessageCode::IMPLICIT_FAILURE_PRODUCER => {
                DurableLabelMessage::ImplicitFailureProducer
            }
            LabelMessageCode::BUILTIN_FAILURE_CALL => DurableLabelMessage::BuiltinFailureCall,
            LabelMessageCode::BUILTIN_FAILURE_ORIGIN => DurableLabelMessage::BuiltinFailureOrigin,
            LabelMessageCode::BUILTIN_WRITE_BACK_ORIGIN => {
                let [target_type, _] = row();
                DurableLabelMessage::BuiltinWriteBackOrigin {
                    target_type: type_word(target_type),
                }
            }
            LabelMessageCode::RECEIVER_METHOD_SITE => DurableLabelMessage::ReceiverMethodSite,
            LabelMessageCode::COMMON_FIELD_SITE => DurableLabelMessage::CommonFieldSite,
            LabelMessageCode::RECEIVER_LIMIT_REQUIREMENT => {
                let [trait_name, requirement_name] = row();
                DurableLabelMessage::ReceiverLimitRequirement {
                    trait_name: StringId::from_index(trait_name),
                    requirement_name: StringId::from_index(requirement_name),
                }
            }
            LabelMessageCode::CONVERSION_METHOD => {
                let [method, receiver_type] = row();
                DurableLabelMessage::ConversionMethod {
                    method: cast_method_from_word(method)
                        .expect("conversion labels name a core cast catalogue row"),
                    receiver_type: (receiver_type != 0).then(|| type_word(receiver_type)),
                }
            }
            LabelMessageCode::CONVERSION_CANDIDATE => DurableLabelMessage::ConversionCandidate(
                ConversionCandidateSignature::decode(type_list()),
            ),
            LabelMessageCode::EARLIER_DIRECTIVE => DurableLabelMessage::EarlierDirective,
            LabelMessageCode::EARLIER_SECTION_MARKER => DurableLabelMessage::EarlierSectionMarker,
            LabelMessageCode::CONST_CALL_SITE => DurableLabelMessage::ConstCallSite,
            LabelMessageCode::DEPENDENCY_CYCLE_PARTICIPANT => {
                DurableLabelMessage::DependencyCycleParticipant
            }
            LabelMessageCode::EARLIER_TEMPLATE_HEAD_ITEM => {
                DurableLabelMessage::EarlierTemplateHeadItem
            }
            LabelMessageCode::CONFLICTS_WITH_EARLIER_HEAD_ITEM => {
                DurableLabelMessage::ConflictsWithEarlierHeadItem
            }
            LabelMessageCode::TEMPLATE_STARTS_HERE => DurableLabelMessage::TemplateStartsHere,
            LabelMessageCode::SLOT_LOOP_STARTS_HERE => DurableLabelMessage::SlotLoopStartsHere,
            LabelMessageCode::SLOT_VALUE_CAPTURED_HERE => {
                DurableLabelMessage::SlotValueCapturedHere
            }
            LabelMessageCode::TEMPLATE_INSERT_APPLICATION => {
                DurableLabelMessage::TemplateInsertApplication
            }
            LabelMessageCode::UNCLOSED_SCOPE_STARTS_HERE => {
                DurableLabelMessage::UnclosedScopeStartsHere
            }
            LabelMessageCode::UNCLOSED_DELIMITER_STARTS_HERE => {
                DurableLabelMessage::UnclosedDelimiterStartsHere
            }
            LabelMessageCode::INNER_BLOCK_CLOSER => DurableLabelMessage::InnerBlockCloser,
            LabelMessageCode::SCOPE_CLOSER_BEFORE_THIS => {
                DurableLabelMessage::ScopeCloserBeforeThis
            }
            LabelMessageCode::REQUIRED_CONSTRAINT => DurableLabelMessage::RequiredConstraint,
            LabelMessageCode::CONFORMANCE_CONSTRAINT => DurableLabelMessage::ConformanceConstraint,
            LabelMessageCode::TRAIT_CONSTRAINT => DurableLabelMessage::TraitConstraint,
            LabelMessageCode::CONSTRAINT_DEMAND => DurableLabelMessage::ConstraintDemand,
            LabelMessageCode::CLOSURE_CONSTRAINT => DurableLabelMessage::ClosureConstraint,
            LabelMessageCode::CALLBACK_CONSTRAINT => DurableLabelMessage::CallbackConstraint,
            LabelMessageCode::UNNAMED_CALLBACK_INPUT => DurableLabelMessage::UnnamedCallbackInput,
            LabelMessageCode::EARLIER_CONSTRAINT => DurableLabelMessage::EarlierConstraint,
            LabelMessageCode::EARLIER_DOCUMENTATION => DurableLabelMessage::EarlierDocumentation,
            LabelMessageCode::CONSTRAINT_EVIDENCE => DurableLabelMessage::ConstraintEvidence,
            LabelMessageCode::CONSTRAINT_CALL_HOP => DurableLabelMessage::ConstraintCallHop,
            LabelMessageCode::MISSING_EXPORT_DECLARATION => {
                DurableLabelMessage::MissingExportDeclaration
            }
            LabelMessageCode::EXTERNAL_IMPORT_SITE => DurableLabelMessage::ExternalImportSite,
            LabelMessageCode::ROOT_LOCAL_DECLARATION_SITE => {
                DurableLabelMessage::RootLocalDeclarationSite
            }
            _ => crate::compiler_bug!(
                CompilerStage::DiagnosticReporting,
                "label codes are the constants in LabelMessageCode"
            ),
        }
    }
}

/// A secondary label as the store keeps it: a span plus one packed message word.
#[derive(Clone, Copy, Debug)]
pub(super) struct SecondaryDiagnosticLabel {
    pub(super) span: Option<SourceSpan>,
    pub(super) message: LabelWord,
}

const _: () = assert!(
    size_of::<SecondaryDiagnosticLabel>() == 12,
    "secondary labels are locked at 12 bytes"
);

impl SecondaryDiagnosticLabel {
    /// Packs a label. `data_index` is meaningful only for codes that carry data; compaction passes 0 otherwise.
    pub(super) fn pack(span: Option<SourceSpan>, code: LabelMessageCode, data_index: u32) -> Self {
        Self {
            span,
            message: LabelWord::pack(code, data_index),
        }
    }

    /// The stored span, if present. A foreign-site record selects the owning context separately.
    pub(super) fn span(self) -> Option<SourceSpan> {
        self.span
    }

    /// The message of this label as a renderer reads it.
    pub(super) fn message<'a>(self, store: &'a DiagnosticStore) -> DurableLabelMessage<'a> {
        self.message.message(store)
    }
}

/// A label's message as a renderer reads it: the code's data, decoded into typed values.
#[derive(Clone, Copy, Debug)]
pub(crate) enum DurableLabelMessage<'a> {
    None,
    PreviousDeclaration,
    ExpectedTypeOrigin,
    FoundTypeOrigin,
    ConstructorFieldDeclaration,
    EarlierSelectedField,
    EarlierCaptureBinding,
    ConflictingAccess,
    MapKeyUse,
    CapturedValueDeclared,
    /// The earlier entry whose known key a later entry repeats.
    EarlierMapKey,
    ConstReferenceAcquired,
    ConstInvalidatingWrite,
    #[cfg(test)]
    ValueMovedHere,
    ConfigInputOrigin {
        input_name: StringId,
        origin: BuildConfigValueOrigin,
    },
    TraitRequirementSite,
    ReceiverMethodSite,
    CommonFieldSite,
    ReceiverLimitRequirement {
        trait_name: StringId,
        requirement_name: StringId,
    },
    ConversionMethod {
        method: CoreCastTrait,
        receiver_type: Option<TypeDisplayId>,
    },
    ConversionCandidate(ConversionCandidateSignature<'a>),
    EarlierDirective,
    EarlierSectionMarker,
    ConstCallSite,
    DependencyCycleParticipant,
    EarlierTemplateHeadItem,
    ConflictsWithEarlierHeadItem,
    TemplateStartsHere,
    SlotLoopStartsHere,
    SlotValueCapturedHere,
    /// The first supply of a slot value which a later one repeats.
    EarlierSlotValue,
    TemplateInsertApplication,
    /// The innermost source scope that the file ended without closing.
    UnclosedScopeStartsHere,
    UnclosedDelimiterStartsHere,
    InnerBlockCloser,
    /// The scope closer before disallowed trailing content.
    ScopeCloserBeforeThis,
    MissingExportDeclaration,
    ExternalImportSite,
    RootLocalDeclarationSite,
    GenericInstantiationBodySite,
    GenericInstantiationDeclarationSite,
    GenericInstantiationSubstitutions(GenericSubstitutions<'a>),
    GenericInferencePreviousEvidence,
    ImmutableBindingDeclaration,
    TypedFailureProducer {
        error_type: TypeDisplayId,
    },
    ImplicitFailureProducer,
    BuiltinFailureCall,
    BuiltinFailureOrigin,
    BuiltinWriteBackOrigin {
        target_type: TypeDisplayId,
    },
    RequiredConstraint,
    ConformanceConstraint,
    TraitConstraint,
    ConstraintDemand,
    ClosureConstraint,
    CallbackConstraint,
    UnnamedCallbackInput,
    EarlierConstraint,
    EarlierDocumentation,
    ConstraintEvidence,
    ConstraintCallHop,
}

/// The actual conversion signature at its related site, with every type captured in the report.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ConversionCandidateSignature<'a> {
    pub(crate) method: CoreCastTrait,
    pub(crate) receiver_type: TypeDisplayId,
    pub(crate) receiver_mutable: bool,
    pub(crate) evaluation: CallableEvaluation,
    pub(crate) never_returns: bool,
    slots: &'a [LabelTypeRecord],
}

pub(crate) enum ConversionSignatureSlot {
    Parameter {
        type_id: TypeDisplayId,
        mutable: bool,
    },
    Success(TypeDisplayId),
    Error(TypeDisplayId),
}

impl<'a> ConversionCandidateSignature<'a> {
    fn decode(records: &'a [LabelTypeRecord]) -> Self {
        let (receiver, slots) = records
            .split_first()
            .expect("candidate signatures start with a receiver");
        Self {
            method: cast_method_from_word(receiver.detail >> RECEIVER_FLAG_BITS)
                .expect("conversion labels name a core cast catalogue row"),
            receiver_type: receiver.type_id(),
            receiver_mutable: receiver.detail & RECEIVER_MUTABLE != 0,
            evaluation: if receiver.detail & RECEIVER_CONST != 0 {
                CallableEvaluation::Const
            } else {
                CallableEvaluation::Runtime
            },
            never_returns: receiver.detail & RECEIVER_NEVER != 0,
            slots,
        }
    }

    pub(crate) fn slots(self) -> impl Iterator<Item = ConversionSignatureSlot> + 'a {
        self.slots.iter().map(|slot| {
            let type_id = slot.type_id();
            match slot.detail {
                SHARED_PARAMETER | MUTABLE_PARAMETER => ConversionSignatureSlot::Parameter {
                    type_id,
                    mutable: slot.detail == MUTABLE_PARAMETER,
                },
                SUCCESS_SLOT => ConversionSignatureSlot::Success(type_id),
                ERROR_SLOT => ConversionSignatureSlot::Error(type_id),
                _ => crate::compiler_bug!(
                    CompilerStage::DiagnosticReporting,
                    "candidate signature lists contain only parameters and returns after the receiver"
                ),
            }
        })
    }
}

/// The generic substitutions of one label, borrowed from the store's substitution arena.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GenericSubstitutions<'a> {
    records: &'a [LabelTypeRecord],
}

impl<'a> GenericSubstitutions<'a> {
    /// The substitutions in the order the label names them, with each concrete type decoded.
    pub(crate) fn iter(self) -> impl Iterator<Item = GenericSubstitution> + 'a {
        self.records.iter().map(|record| GenericSubstitution {
            parameter: StringId::from_index(record.detail),
            concrete: record.type_id(),
        })
    }
}

/// One generic substitution: the parameter's name and the concrete type it received.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GenericSubstitution {
    pub(crate) parameter: StringId,
    pub(crate) concrete: TypeDisplayId,
}

/// A secondary label as a renderer reads it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DurableLabel<'a> {
    /// Whether the label stores a source span. A label without one marks no location.
    pub(crate) spanned: bool,
    /// Where the label points: foreign when a foreign-site row names it, otherwise local.
    pub(crate) site: SiteRef<'a>,
    pub(crate) message: DurableLabelMessage<'a>,
}

impl DraftLabel {
    /// Remaps names stored inline. Type words stay pending, and substitution indices are not IDs.
    pub(super) fn remap_ids(&mut self, remap: IdRemap<'_>) -> Result<(), FactCapacityError> {
        match self.message {
            LabelMessageCode::CONFIG_INPUT_ORIGIN => remap.rewrite_string(&mut self.data[0])?,
            LabelMessageCode::RECEIVER_LIMIT_REQUIREMENT => {
                remap.rewrite_string(&mut self.data[0])?;
                remap.rewrite_string(&mut self.data[1])?;
            }
            _ => {}
        }
        Ok(())
    }
}

impl DraftLabelType {
    fn pending(detail: LabelTypeDetail, type_id: TypeId) -> Result<Self, FactCapacityError> {
        Ok(Self {
            detail,
            type_word: DraftType::Pending(pending_type_word(type_id)?),
        })
    }

    /// Only a generic substitution's parameter name is an identity word.
    pub(super) fn remap_ids(&mut self, remap: IdRemap<'_>) -> Result<(), FactCapacityError> {
        if let LabelTypeDetail::GenericParameter(parameter) = &mut self.detail {
            remap.rewrite_string(parameter)?;
        }
        Ok(())
    }

    pub(super) fn compact(self) -> LabelTypeRecord {
        let DraftType::Captured(type_word) = self.type_word else {
            crate::compiler_bug!(
                CompilerStage::DiagnosticReporting,
                "`assert_captured` runs before the write phase"
            )
        };
        let detail = match self.detail {
            LabelTypeDetail::GenericParameter(name) => name,
            LabelTypeDetail::ConversionReceiver {
                method,
                evaluation,
                mutable,
                never_returns,
            } => {
                let mut detail = cast_method_word(method) << RECEIVER_FLAG_BITS;
                if mutable {
                    detail |= RECEIVER_MUTABLE;
                }
                if evaluation == CallableEvaluation::Const {
                    detail |= RECEIVER_CONST;
                }
                if never_returns {
                    detail |= RECEIVER_NEVER;
                }
                detail
            }
            LabelTypeDetail::ConversionParameter { mutable: false } => SHARED_PARAMETER,
            LabelTypeDetail::ConversionParameter { mutable: true } => MUTABLE_PARAMETER,
            LabelTypeDetail::ConversionSuccess => SUCCESS_SLOT,
            LabelTypeDetail::ConversionError => ERROR_SLOT,
        };
        LabelTypeRecord { detail, type_word }
    }
}
