//! Stable reason keys for compact diagnostic facts.
//!
//! WHAT: maps family reason values to their qualified identity and exposes the authored key inventory.
//! WHY: reason keys are compiler-owned identity independent of prose and family storage.

use super::reasons::*;

use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::{
    ConversionAttempt, ConversionConflictCode, InvalidCallShapeCode, InvalidCollectionTypeCode,
    InvalidMapTypeCode, InvalidMultiBindCode, InvalidReturnShapeCode, UnavailableConversionCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::{
    InvalidFallibleHandlingCode, InvalidLoopHeaderCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    GenericInstantiationShape, GenericNumericShape, InvalidTraitConformanceShape,
    NumericFamilyDiagnosticCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    InvalidFunctionSignatureCode, InvalidGenericInstantiationCode, InvalidGenericParameterCode,
    InvalidReceiverDeclarationCode, InvalidThisUsageCode, InvalidTraitConformanceCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports::{
    InvalidExternalModuleCode, InvalidImportPathCode, InvalidWatModuleCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::{
    DeferredFeatureCode, InvalidDeclarationCode, InvalidTypeAnnotationCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    InvalidCompileTimePathCode, InvalidConfigCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    CssTemplateWarningCode, HtmlTemplateWarningCode, InvalidTemplateDirectiveCode,
    InvalidTemplateStructureCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::UnexpectedTokenShape;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    CommonSyntaxMistakeCode, InvalidCharLiteralCode, InvalidStringEscapeCode, NumberLiteralCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::IncompatibleChoiceComparisonCode;
use crate::compiler_frontend::style_directives::DirectiveOccurrence;
use moth_lexical::numeric::parse::NumberLiteralErrorReason;

pub(crate) trait StableReasonKey {
    fn stable_reason_key(&self) -> &'static str;
}

/// A decoded diagnostic fact that may have no stable reason key for some variants.
pub(crate) trait OptionalStableReasonKey {
    fn optional_stable_reason_key(&self) -> Option<&'static str>;
}

impl<T: StableReasonKey> OptionalStableReasonKey for T {
    fn optional_stable_reason_key(&self) -> Option<&'static str> {
        Some(StableReasonKey::stable_reason_key(self))
    }
}

impl StableReasonKey for ConversionAttempt {
    fn stable_reason_key(&self) -> &'static str {
        self.reason.stable_reason_key()
    }
}

impl<Type> StableReasonKey for GenericInstantiationShape<Type> {
    fn stable_reason_key(&self) -> &'static str {
        self.code().stable_reason_key()
    }
}

impl<Type> StableReasonKey for GenericNumericShape<Type> {
    fn stable_reason_key(&self) -> &'static str {
        self.code().stable_reason_key()
    }
}

impl<Type> StableReasonKey for InvalidTraitConformanceShape<Type> {
    fn stable_reason_key(&self) -> &'static str {
        self.code().stable_reason_key()
    }
}

impl OptionalStableReasonKey for UnexpectedTokenShape {
    fn optional_stable_reason_key(&self) -> Option<&'static str> {
        match self {
            UnexpectedTokenShape::Token(_) => None,
            UnexpectedTokenShape::MultiBind { code, .. } => Some(code.stable_reason_key()),
        }
    }
}

macro_rules! define_stable_reason_keys {
    (
        $(
            $reason_type:ident => {
                $(@delegate($delegate_pattern:pat => $delegate_expression:expr);)*
                $($pattern:pat => $key:literal),* $(,)?
            }
        ),+ $(,)?
    ) => {
        $(
            impl StableReasonKey for $reason_type {
                fn stable_reason_key(&self) -> &'static str {
                    match self {
                        $($delegate_pattern => $delegate_expression,)*
                        $($pattern => $key,)*
                    }
                }
            }
        )+

        #[cfg(test)]
        pub(super) fn stable_reason_keys_for_tests() -> &'static [&'static str] {
            &[
                $(
                    $(
                        $key,
                    )*
                )+
            ]
        }
    };
}

define_stable_reason_keys! {
    InvalidConfigReason => {
        @delegate(reason => InvalidConfigCode::of(reason).stable_reason_key());
    },

    InvalidConfigCode => {
        &InvalidConfigCode::DuplicateKey => "invalid_config.duplicate_key",
        &InvalidConfigCode::FunctionUnsupported => "invalid_config.function_unsupported",
        &InvalidConfigCode::TraitDeclarationUnsupported => "invalid_config.trait_declaration_unsupported",
        &InvalidConfigCode::NamedTypeUnsupported => "invalid_config.named_type_unsupported",
        &InvalidConfigCode::MutableBindingUnsupported => "invalid_config.mutable_binding_unsupported",
        &InvalidConfigCode::PlainBindingUnsupported => "invalid_config.plain_binding_unsupported",
        &InvalidConfigCode::UnsupportedStatement => "invalid_config.unsupported_statement",
        &InvalidConfigCode::StandaloneTemplateUnsupported => "invalid_config.standalone_template_unsupported",
        &InvalidConfigCode::EmptyProjectSetting => "invalid_config.empty_project_setting",
        &InvalidConfigCode::ConfigQualifierFixedField => "invalid_config.config_qualifier_fixed_field",
        &InvalidConfigCode::ProjectGlobalsNameReserved => "invalid_config.project_globals_name_reserved",
        &InvalidConfigCode::ConfigContractNameInvalid => "invalid_config.config_contract_name_invalid",
        &InvalidConfigCode::ConfigQualifierInvalidPlacement => "invalid_config.config_qualifier_invalid_placement",
        &InvalidConfigCode::ConfigQualifierUnsupportedType => "invalid_config.config_qualifier_unsupported_type",
        &InvalidConfigCode::ConfigContractConflict => "invalid_config.config_contract_conflict",
        &InvalidConfigCode::UnknownBuildConfigInput => "invalid_config.unknown_build_config_input",
        &InvalidConfigCode::ConfigInputTypeMismatch => "invalid_config.config_input_type_mismatch",
        &InvalidConfigCode::ConfigInputOutOfRangeSeparatorNotBetweenDigits
        | &InvalidConfigCode::ConfigInputOutOfRangeMultipleDecimalPoints
        | &InvalidConfigCode::ConfigInputOutOfRangeDecimalPointNotAfterDigit
        | &InvalidConfigCode::ConfigInputOutOfRangeEndsWithSeparator
        | &InvalidConfigCode::ConfigInputOutOfRangeMissingFractionalDigits
        | &InvalidConfigCode::ConfigInputOutOfRangeUppercaseExponentMarker
        | &InvalidConfigCode::ConfigInputOutOfRangeMissingExponentDigits
        | &InvalidConfigCode::ConfigInputOutOfRangeInvalidExponentSignPlacement
        | &InvalidConfigCode::ConfigInputOutOfRangeInvalidSeparatorPlacement
        | &InvalidConfigCode::ConfigInputOutOfRangeParseOverflow
        | &InvalidConfigCode::ConfigInputOutOfRangeOutsideFixedScalarRange
        | &InvalidConfigCode::ConfigInputOutOfRangeNegativeUnsignedLiteral
        | &InvalidConfigCode::ConfigInputOutOfRangeNonFiniteFixedFloat
        | &InvalidConfigCode::ConfigInputOutOfRangeInexactNumberScale => "invalid_config.config_input_out_of_range",
        &InvalidConfigCode::MissingConfigInput => "invalid_config.missing_config_input",
        &InvalidConfigCode::UnknownKey => "invalid_config.unknown_key",
        &InvalidConfigCode::MissingRequiredSetting => "invalid_config.missing_required_setting",
        &InvalidConfigCode::LegacyConfigRecord => "invalid_config.legacy_config_record",
        &InvalidConfigCode::DependencySettingUnsupported => "invalid_config.dependency_setting_unsupported",
        &InvalidConfigCode::SettingBindingUnsupported => "invalid_config.setting_binding_unsupported",
        &InvalidConfigCode::InvalidProjectSettingValue => "invalid_config.invalid_project_setting_value",
        &InvalidConfigCode::OutputPathConflict => "invalid_config.output_path_conflict",
        &InvalidConfigCode::EntryRootPackagePrefixCollision => "invalid_config.entry_root_package_prefix_collision",
        &InvalidConfigCode::ProjectPackagePrefixCollision => "invalid_config.project_package_prefix_collision",
        &InvalidConfigCode::ReservedPackageNamespaceRootClaim => "invalid_config.reserved_package_namespace_root_claim",
        &InvalidConfigCode::SourcePackageMissingRoot => "invalid_config.source_package_missing_root",
        &InvalidConfigCode::NoRootModuleEntries => "invalid_config.no_root_module_entries",
        &InvalidConfigCode::AliasedModuleRootFiles => "invalid_config.aliased_module_root_files",
        &InvalidConfigCode::ModuleRootFileOutsideClaimingModule => "invalid_config.module_root_file_outside_claiming_module",
        &InvalidConfigCode::ModuleRootFileNotRegularFile => "invalid_config.module_root_file_not_regular_file",
        &InvalidConfigCode::FileValuePathUnsupported => "invalid_config.file_value_path_unsupported",
        &InvalidConfigCode::SourceFileFolderCollision => "invalid_config.source_file_folder_collision",
        &InvalidConfigCode::InvalidModuleRootFileName => "invalid_config.invalid_module_root_file_name",
        &InvalidConfigCode::ResourceRootContent => "invalid_config.resource_root_content",
        &InvalidConfigCode::ResourceRootCollision => "invalid_config.resource_root_collision",
        &InvalidConfigCode::ResourceRootNotRegularFile => "invalid_config.resource_root_not_regular_file",
        &InvalidConfigCode::ResourceRootSelectedAsEntry => "invalid_config.resource_root_selected_as_entry",
        &InvalidConfigCode::ConfigFileSelectedAsEntry => "invalid_config.config_file_selected_as_entry",
        &InvalidConfigCode::InvalidOutputFolderEmpty => "invalid_config.invalid_output_folder.empty",
        &InvalidConfigCode::InvalidOutputFolderNonUtf8 => "invalid_config.invalid_output_folder.non_utf8",
        &InvalidConfigCode::InvalidOutputFolderAbsolutePathWithoutFolder
        | &InvalidConfigCode::InvalidOutputFolderAbsolutePathWithFolder => "invalid_config.invalid_output_folder.absolute_path",
        &InvalidConfigCode::InvalidOutputFolderRootOrPrefix => "invalid_config.invalid_output_folder.root_or_prefix",
        &InvalidConfigCode::InvalidOutputFolderParentDirectorySegmentWithoutFolder
        | &InvalidConfigCode::InvalidOutputFolderParentDirectorySegmentWithFolder => "invalid_config.invalid_output_folder.parent_directory_segment",
        &InvalidConfigCode::InvalidOutputFolderCurrentDirectory => "invalid_config.invalid_output_folder.current_directory",
        &InvalidConfigCode::InvalidOutputFolderInvalidPathComponentWithoutFolder
        | &InvalidConfigCode::InvalidOutputFolderInvalidPathComponentWithFolder => "invalid_config.invalid_output_folder.invalid_path_component",
        &InvalidConfigCode::InvalidOutputFolderVisiblePathWithoutFolder
        | &InvalidConfigCode::InvalidOutputFolderVisiblePathWithFolder => "invalid_config.invalid_output_folder.visible_path",
        &InvalidConfigCode::InvalidOutputFolderResolvesOutsideProjectRootWithoutFolder
        | &InvalidConfigCode::InvalidOutputFolderResolvesOutsideProjectRootWithFolder => "invalid_config.invalid_output_folder.resolves_outside_project_root",
        &InvalidConfigCode::OutputFoldersNotDistinct => "invalid_config.output_folders_not_distinct",
        &InvalidConfigCode::OutputManifestOwnerConflict => "invalid_config.output_manifest_owner_conflict",
        &InvalidConfigCode::InvalidArtefactOutputPathEmpty => "invalid_config.invalid_artefact_output_path.empty",
        &InvalidConfigCode::InvalidArtefactOutputPathNonUtf8 => "invalid_config.invalid_artefact_output_path.non_utf8",
        &InvalidConfigCode::InvalidArtefactOutputPathAbsolutePath => "invalid_config.invalid_artefact_output_path.absolute_path",
        &InvalidConfigCode::InvalidArtefactOutputPathRootOrPrefix => "invalid_config.invalid_artefact_output_path.root_or_prefix",
        &InvalidConfigCode::InvalidArtefactOutputPathParentDirectorySegment => "invalid_config.invalid_artefact_output_path.parent_directory_segment",
        &InvalidConfigCode::InvalidArtefactOutputPathCurrentDirectory => "invalid_config.invalid_artefact_output_path.current_directory",
        &InvalidConfigCode::InvalidArtefactOutputPathInvalidPathComponent => "invalid_config.invalid_artefact_output_path.invalid_path_component",
        &InvalidConfigCode::InvalidArtefactOutputPathVisiblePath => "invalid_config.invalid_artefact_output_path.visible_path",
        &InvalidConfigCode::InvalidArtefactOutputPathResolvesOutsideProjectRoot => "invalid_config.invalid_artefact_output_path.resolves_outside_project_root",
    },

    InvalidOutputFolderReason => {
        @delegate(reason => InvalidConfigCode::output_folder_code(*reason).stable_reason_key());
    },

    InvalidMutableAccessReason => {
    &InvalidMutableAccessReason::ImmutablePlace => "invalid_mutable_access.immutable_place",
    &InvalidMutableAccessReason::OverlappingAccess => "invalid_mutable_access.overlapping_access",
    &InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess => "invalid_mutable_access.aliased_value_requires_exclusive_access",
    &InvalidMutableAccessReason::RetainedMapKey => "invalid_mutable_access.retained_map_key",
    &InvalidMutableAccessReason::RetainedByClosure => "invalid_mutable_access.retained_by_closure",
    &InvalidMutableAccessReason::EditedIndirectlyByClosure => "invalid_mutable_access.edited_indirectly_by_closure",
    },

    InvalidConstAccessReason => {
    &InvalidConstAccessReason::InvalidatedReference => "invalid_const_access.invalidated_reference",
    &InvalidConstAccessReason::ExpiredProjection => "invalid_const_access.expired_projection",
    },

    UnsupportedBackendFeatureReason => {
    &UnsupportedBackendFeatureReason::HashmapConstruction => "unsupported_backend_feature.hashmap_construction",
    &UnsupportedBackendFeatureReason::HashmapOperation => "unsupported_backend_feature.hashmap_operation",
    &UnsupportedBackendFeatureReason::RuntimeCasts => "unsupported_backend_feature.runtime_casts",
    &UnsupportedBackendFeatureReason::CheckedNumericOperations => "unsupported_backend_feature.checked_numeric_operations",
    &UnsupportedBackendFeatureReason::RecoverableNumericFailure => "unsupported_backend_feature.recoverable_numeric_failure",
    &UnsupportedBackendFeatureReason::FloatFormatting => "unsupported_backend_feature.float_formatting",
    &UnsupportedBackendFeatureReason::FloatBoundaryValidation => "unsupported_backend_feature.float_boundary_validation",
    &UnsupportedBackendFeatureReason::GenericRuntimeValues => "unsupported_backend_feature.generic_runtime_values",
    &UnsupportedBackendFeatureReason::FixedWidthScalarValues => "unsupported_backend_feature.fixed_width_scalar_values",
    &UnsupportedBackendFeatureReason::CrossModuleCalls => "unsupported_backend_feature.cross_module_calls",
    &UnsupportedBackendFeatureReason::RuntimeAssertionMessages => "unsupported_backend_feature.runtime_assertion_messages",
    &UnsupportedBackendFeatureReason::ErrorValues => "unsupported_backend_feature.error_values",
    &UnsupportedBackendFeatureReason::FallibleControlFlow => "unsupported_backend_feature.fallible_control_flow",
    &UnsupportedBackendFeatureReason::MutableFunctionParameters => "unsupported_backend_feature.mutable_function_parameters",
    &UnsupportedBackendFeatureReason::MutableLocalBindingAliases => "unsupported_backend_feature.mutable_local_binding_aliases",
    &UnsupportedBackendFeatureReason::NumberValues => "unsupported_backend_feature.number_values",
    &UnsupportedBackendFeatureReason::VariantPayloadValues => "unsupported_backend_feature.variant_payload_values",
    &UnsupportedBackendFeatureReason::UnaryOperators => "unsupported_backend_feature.unary_operators",
    &UnsupportedBackendFeatureReason::NonEmptyCollections => "unsupported_backend_feature.non_empty_collections",
    &UnsupportedBackendFeatureReason::StructRangeVariantPayloadExpressions => "unsupported_backend_feature.struct_range_variant_payload_expressions",
    &UnsupportedBackendFeatureReason::TemplateChunkTypes => "unsupported_backend_feature.template_chunk_types",
    &UnsupportedBackendFeatureReason::ProjectedPlaces => "unsupported_backend_feature.projected_places",
    &UnsupportedBackendFeatureReason::LinkedFunctionTargets => "unsupported_backend_feature.linked_function_targets",
    &UnsupportedBackendFeatureReason::MatchTerminators => "unsupported_backend_feature.match_terminators",
    &UnsupportedBackendFeatureReason::ProjectedAssignmentTargets => "unsupported_backend_feature.projected_assignment_targets",
    &UnsupportedBackendFeatureReason::CustomTypeCopy => "unsupported_backend_feature.custom_type_copy",
    &UnsupportedBackendFeatureReason::CustomTypeEquality => "unsupported_backend_feature.custom_type_equality",
    &UnsupportedBackendFeatureReason::ReverseTextIteration => "unsupported_backend_feature.reverse_text_iteration",
    &UnsupportedBackendFeatureReason::RuntimeHtmlEscaping => "unsupported_backend_feature.runtime_html_escaping",
    &UnsupportedBackendFeatureReason::ByteEncoding => "unsupported_backend_feature.byte_encoding",
    &UnsupportedBackendFeatureReason::PayloadFreeVariantValues => "unsupported_backend_feature.payload_free_variant_values",
    },

    NumberLiteralErrorReason => {
        @delegate(reason => NumberLiteralCode::split(reason).0.stable_reason_key());
    },

    NumberLiteralCode => {
    &NumberLiteralCode::SeparatorNotBetweenDigits => "invalid_number_literal.separator_not_between_digits",
    &NumberLiteralCode::MultipleDecimalPoints => "invalid_number_literal.multiple_decimal_points",
    &NumberLiteralCode::DecimalPointNotAfterDigit => "invalid_number_literal.decimal_point_not_after_digit",
    &NumberLiteralCode::EndsWithSeparator => "invalid_number_literal.ends_with_separator",
    &NumberLiteralCode::MissingFractionalDigits => "invalid_number_literal.missing_fractional_digits",
    &NumberLiteralCode::UppercaseExponentMarker => "invalid_number_literal.uppercase_exponent_marker",
    &NumberLiteralCode::MissingExponentDigits => "invalid_number_literal.missing_exponent_digits",
    &NumberLiteralCode::InvalidExponentSignPlacement => "invalid_number_literal.invalid_exponent_sign_placement",
    &NumberLiteralCode::InvalidSeparatorPlacement => "invalid_number_literal.invalid_separator_placement",
    &NumberLiteralCode::OutsideFixedScalarRange => "invalid_number_literal.outside_fixed_scalar_range",
    &NumberLiteralCode::NegativeUnsignedLiteral => "invalid_number_literal.negative_unsigned_literal",
    &NumberLiteralCode::NonFiniteFixedFloat => "invalid_number_literal.non_finite_float",
    &NumberLiteralCode::InexactNumberScale => "invalid_number_literal.inexact_number_scale",
    &NumberLiteralCode::ParseOverflow => "invalid_number_literal.parse_overflow",
    },
    InvalidStringEscapeReason => {
        @delegate(reason => InvalidStringEscapeCode::of(reason).stable_reason_key());
    },
    InvalidStringEscapeCode => {
    &InvalidStringEscapeCode::UnsupportedEscape => "invalid_string_escape.unsupported_escape",
    &InvalidStringEscapeCode::PhysicalNewline => "invalid_string_escape.physical_newline",
    &InvalidStringEscapeCode::TrailingBackslash => "invalid_string_escape.trailing_backslash",
    },
    InvalidCharLiteralCode => {
    &InvalidCharLiteralCode::Empty => "invalid_char_literal.empty",
    &InvalidCharLiteralCode::MissingClosingQuote => "invalid_char_literal.missing_closing_quote",
    &InvalidCharLiteralCode::UnexpectedScalar => "invalid_char_literal.unexpected_scalar",
    &InvalidCharLiteralCode::UnsupportedEscape => "invalid_char_literal.unsupported_escape",
    &InvalidCharLiteralCode::TrailingBackslash => "invalid_char_literal.trailing_backslash",
    &InvalidCharLiteralCode::PhysicalNewline => "invalid_char_literal.physical_newline",
    &InvalidCharLiteralCode::EscapedPhysicalNewline => "invalid_char_literal.escaped_physical_newline",
    &InvalidCharLiteralCode::MissingClosingQuoteBeforeLineBreak => "invalid_char_literal.missing_closing_quote_before_line_break",
    },

    GenericApplicationErrorReason => {
    &GenericApplicationErrorReason::OnNonNamedType => "invalid_generic_application.on_non_named_type",
    &GenericApplicationErrorReason::EmptyArgumentList => "invalid_generic_application.empty_argument_list",
    &GenericApplicationErrorReason::MissingArgumentAfterComma => "invalid_generic_application.missing_argument_after_comma",
    &GenericApplicationErrorReason::NestedApplication => "invalid_generic_application.nested_application",
    },

    InvalidDependencyClauseReason => {
    &InvalidDependencyClauseReason::MissingPath => "invalid_dependency_clause.missing_path",
    &InvalidDependencyClauseReason::ExpectedPath => "invalid_dependency_clause.expected_path",
    &InvalidDependencyClauseReason::ExpectedSelectionName => "invalid_dependency_clause.expected_selection_name",
    &InvalidDependencyClauseReason::MissingAlias => "invalid_dependency_clause.missing_alias",
    &InvalidDependencyClauseReason::ExpectedAliasName => "invalid_dependency_clause.expected_alias_name",
    &InvalidDependencyClauseReason::DuplicateSelectionName => "invalid_dependency_clause.duplicate_selection_name",
    &InvalidDependencyClauseReason::DuplicateSelectionLocalName => "invalid_dependency_clause.duplicate_selection_local_name",
    &InvalidDependencyClauseReason::MissingSelectionAfterComma => "invalid_dependency_clause.missing_selection_after_comma",
    &InvalidDependencyClauseReason::MissingCommaBetweenSelections => "invalid_dependency_clause.missing_comma_between_selections",
    &InvalidDependencyClauseReason::NamespaceAliasWithSelections => "invalid_dependency_clause.namespace_alias_with_selections",
    &InvalidDependencyClauseReason::InvalidSelectionDelimiter => "invalid_dependency_clause.invalid_selection_delimiter",
    &InvalidDependencyClauseReason::DependencyClauseNotAllowed => "invalid_dependency_clause.dependency_clause_not_allowed",
    &InvalidDependencyClauseReason::ProjectGlobalsPathReserved => "invalid_dependency_clause.project_globals_path_reserved",
    &InvalidDependencyClauseReason::ProjectGlobalsFacadeDependencyNotAllowed => "invalid_dependency_clause.project_globals_facade_dependency_not_allowed",
    &InvalidDependencyClauseReason::ProjectGlobalsReexportNotAllowed => "invalid_dependency_clause.project_globals_reexport_not_allowed",
    &InvalidDependencyClauseReason::ProviderRequiresBinding => "invalid_dependency_clause.provider_requires_binding",
    &InvalidDependencyClauseReason::ContinuationEnteredStatement => "invalid_dependency_clause.continuation_entered_statement",
    &InvalidDependencyClauseReason::BuildQualifierNotAllowed => "invalid_dependency_clause.build_qualifier_not_allowed",
    &InvalidDependencyClauseReason::FileSelectorNotAllowed => "invalid_dependency_clause.file_selector_not_allowed",
    &InvalidDependencyClauseReason::ExpectedBuildQualifier => "invalid_dependency_clause.expected_build_qualifier",
    &InvalidDependencyClauseReason::ExternalPackageNameRequired => "invalid_dependency_clause.external_package_name_required",
    &InvalidDependencyClauseReason::ExternalPackageSelectionsNotAllowed => "invalid_dependency_clause.external_package_selections_not_allowed",
    &InvalidDependencyClauseReason::ReservedExternalPackageRoot => "invalid_dependency_clause.reserved_external_package_root",
    &InvalidDependencyClauseReason::ReservedExternalPackageBindingName => "invalid_dependency_clause.reserved_external_package_binding_name",
    &InvalidDependencyClauseReason::DuplicateExternalPackageName => "invalid_dependency_clause.duplicate_external_package_name",
    &InvalidDependencyClauseReason::DuplicateExternalPackageRoot => "invalid_dependency_clause.duplicate_external_package_root",
    &InvalidDependencyClauseReason::InvalidBuildYear => "invalid_dependency_clause.invalid_build_year",
    &InvalidDependencyClauseReason::InvalidBuildMonth => "invalid_dependency_clause.invalid_build_month",
    &InvalidDependencyClauseReason::InvalidBuildDay => "invalid_dependency_clause.invalid_build_day",
    &InvalidDependencyClauseReason::InvalidBuildMinor => "invalid_dependency_clause.invalid_build_minor",
    &InvalidDependencyClauseReason::InvalidBuildMicro => "invalid_dependency_clause.invalid_build_micro",
    &InvalidDependencyClauseReason::BuildCounterLeadingZero => "invalid_dependency_clause.build_counter_leading_zero",
    &InvalidDependencyClauseReason::BuildCounterOutOfRange => "invalid_dependency_clause.build_counter_out_of_range",
    &InvalidDependencyClauseReason::InvalidBuildLabelStart => "invalid_dependency_clause.invalid_build_label_start",
    &InvalidDependencyClauseReason::InvalidBuildLabelCharacter => "invalid_dependency_clause.invalid_build_label_character",
    &InvalidDependencyClauseReason::InvalidBuildLabelUnderscore => "invalid_dependency_clause.invalid_build_label_underscore",
    },

    InvalidImportPathReason => {
        @delegate(reason => InvalidImportPathCode::of(reason).stable_reason_key());
    },
    InvalidImportPathCode => {
        &InvalidImportPathCode::PublicRoot => "invalid_import_path.public_root",
        &InvalidImportPathCode::CurrentDirectorySegment => "invalid_import_path.current_directory_segment",
        &InvalidImportPathCode::ParentDirectorySegment => "invalid_import_path.parent_directory_segment",
        &InvalidImportPathCode::EscapesProjectRoot => "invalid_import_path.escapes_project_root",
        &InvalidImportPathCode::EscapesSourcePackageRoot => "invalid_import_path.escapes_source_package_root",
        &InvalidImportPathCode::CaseMismatch => "invalid_import_path.case_mismatch",
        &InvalidImportPathCode::HiddenDirectory => "invalid_import_path.hidden_directory",
        &InvalidImportPathCode::ImplicitPackage => "invalid_import_path.implicit_package",
        &InvalidImportPathCode::FilePattern => "invalid_import_path.file_pattern",
    },
    InvalidExternalModuleReason => {
        @delegate(reason => InvalidExternalModuleCode::of(reason).stable_reason_key());
    },
    InvalidExternalModuleCode => {
        &InvalidExternalModuleCode::ReceiverMethod => "invalid_external_module.receiver_method",
        &InvalidExternalModuleCode::ParserDiagnostic => "invalid_external_module.parser_diagnostic",
        &InvalidExternalModuleCode::NonUtf8Source => "invalid_external_module.non_utf8_source",
        &InvalidExternalModuleCode::PathContainsPackageSeparator => "invalid_external_module.path_contains_package_separator",
        &InvalidExternalModuleCode::MissingExportKeyword => "invalid_external_module.missing_export_keyword",
        &InvalidExternalModuleCode::OrphanedAnnotation => "invalid_external_module.orphaned_annotation",
        &InvalidExternalModuleCode::MixedNeverReturnContract => "invalid_external_module.mixed_never_return_contract",
    },
    InvalidWatModuleCode => {
        &InvalidWatModuleCode::NonUtf8Source => "invalid_wat_module.non_utf8_source",
        &InvalidWatModuleCode::ResourceLimit => "invalid_wat_module.resource_limit",
        &InvalidWatModuleCode::ExpectedCoreModule => "invalid_wat_module.expected_core_module",
        &InvalidWatModuleCode::InvalidText => "invalid_wat_module.invalid_text",
        &InvalidWatModuleCode::InvalidAssembly => "invalid_wat_module.invalid_assembly",
        &InvalidWatModuleCode::BinaryValidation => "invalid_wat_module.binary_validation",
        &InvalidWatModuleCode::InvalidAnnotation => "invalid_wat_module.invalid_annotation",
        &InvalidWatModuleCode::InvalidBinding => "invalid_wat_module.invalid_binding",
        &InvalidWatModuleCode::SignatureMismatch => "invalid_wat_module.signature_mismatch",
        &InvalidWatModuleCode::MissingErrorAdapter => "invalid_wat_module.missing_error_adapter",
        &InvalidWatModuleCode::MissingScalarAdapter => "invalid_wat_module.missing_scalar_adapter",
        &InvalidWatModuleCode::UnsupportedProfile => "invalid_wat_module.unsupported_profile",
        &InvalidWatModuleCode::UnregisteredImport => "invalid_wat_module.unregistered_import",
        &InvalidWatModuleCode::InvalidImport => "invalid_wat_module.invalid_import",
    },

    InvalidCompileTimePathReason => {
        @delegate(reason => InvalidCompileTimePathCode::of(reason).stable_reason_key());
    },

    InvalidCompileTimePathCode => {
        &InvalidCompileTimePathCode::MissingTarget => "invalid_compile_time_path.missing_target",
        &InvalidCompileTimePathCode::TargetIsDirectory => "invalid_compile_time_path.target_is_directory",
        &InvalidCompileTimePathCode::TargetNotRegular => "invalid_compile_time_path.target_not_regular",
        &InvalidCompileTimePathCode::CurrentDirectorySegment => "invalid_compile_time_path.current_directory_segment",
        &InvalidCompileTimePathCode::ParentDirectorySegment => "invalid_compile_time_path.parent_directory_segment",
        &InvalidCompileTimePathCode::CaseMismatch => "invalid_compile_time_path.case_mismatch",
        &InvalidCompileTimePathCode::EscapesModuleBoundary => "invalid_compile_time_path.escapes_module_boundary",
        &InvalidCompileTimePathCode::EscapesSymlink => "invalid_compile_time_path.escapes_symlink",
        &InvalidCompileTimePathCode::EscapesProjectRoot => "invalid_compile_time_path.escapes_project_root",
        &InvalidCompileTimePathCode::HiddenPath => "invalid_compile_time_path.hidden_path",
        &InvalidCompileTimePathCode::ReservedConfigFile => "invalid_compile_time_path.reserved_config_file",
        &InvalidCompileTimePathCode::ContentKindMismatch => "invalid_compile_time_path.content_kind_mismatch",
        &InvalidCompileTimePathCode::ExcludedDirectory => "invalid_compile_time_path.excluded_directory",
        &InvalidCompileTimePathCode::TargetNotDirectory => "invalid_compile_time_path.target_not_directory",
        &InvalidCompileTimePathCode::UnportableFileName => "invalid_compile_time_path.unportable_file_name",
        &InvalidCompileTimePathCode::SharedResourceContent => "invalid_compile_time_path.shared_resource_content",
        &InvalidCompileTimePathCode::ProtectedResourceSource => "invalid_compile_time_path.protected_resource_source",
        &InvalidCompileTimePathCode::ReservedResourceMarker => "invalid_compile_time_path.reserved_resource_marker",
        &InvalidCompileTimePathCode::InvalidUtf8 => "invalid_compile_time_path.invalid_utf8",
        &InvalidCompileTimePathCode::PackageLibraryPath => "invalid_compile_time_path.package_library_path",
    },

    InvalidTypeAnnotationReason => {
        @delegate(reason => InvalidTypeAnnotationCode::split(reason).0.stable_reason_key());
    },

    InvalidTypeAnnotationCode => {
    &InvalidTypeAnnotationCode::NoneNotAllowed => "invalid_type_annotation.none_not_allowed",
    &InvalidTypeAnnotationCode::ReservedTraitKeyword => "invalid_type_annotation.reserved_trait_keyword",
    &InvalidTypeAnnotationCode::TraitThisMustBeDirect => "invalid_type_annotation.trait_this_must_be_direct",
    &InvalidTypeAnnotationCode::TraitThisInField => "invalid_type_annotation.trait_this_in_field",
    &InvalidTypeAnnotationCode::AsNotValidHere => "invalid_type_annotation.as_not_valid_here",
    &InvalidTypeAnnotationCode::UnexpectedColon => "invalid_type_annotation.unexpected_colon",
    &InvalidTypeAnnotationCode::InvalidTokenAfterName => "invalid_type_annotation.invalid_token_after_name",
    &InvalidTypeAnnotationCode::ExpectedTypeAnnotation => "invalid_type_annotation.expected_type_annotation",
    &InvalidTypeAnnotationCode::DuplicateOptional => "invalid_type_annotation.duplicate_optional",
    &InvalidTypeAnnotationCode::NestedOptional => "invalid_type_annotation.nested_optional",
    },

    InvalidCollectionTypeReason => {
        @delegate(reason => InvalidCollectionTypeCode::of(reason).stable_reason_key());
    },
    InvalidCollectionTypeCode => {
        &InvalidCollectionTypeCode::NegativeCapacity => "invalid_collection_type.negative_capacity",
        &InvalidCollectionTypeCode::ShorthandCapacityNotAllowed => "invalid_collection_type.shorthand_capacity_not_allowed",
        &InvalidCollectionTypeCode::ZeroCapacity => "invalid_collection_type.zero_capacity",
        &InvalidCollectionTypeCode::CapacityNotInt => "invalid_collection_type.capacity_not_int",
        &InvalidCollectionTypeCode::CapacityNotConstant => "invalid_collection_type.capacity_not_constant",
        &InvalidCollectionTypeCode::CapacityOverflow => "invalid_collection_type.capacity_overflow",
        &InvalidCollectionTypeCode::InitializerExceedsFixedCapacity => "invalid_collection_type.initializer_exceeds_fixed_capacity",
        &InvalidCollectionTypeCode::UnprovenFixedCapacity => "invalid_collection_type.unproven_fixed_capacity",
        &InvalidCollectionTypeCode::EmptyImmutableFixedCollection => "invalid_collection_type.empty_immutable_fixed_collection",
    },

    InvalidMapTypeReason => {
        @delegate(reason => InvalidMapTypeCode::of(reason).stable_reason_key());
    },
    InvalidMapTypeCode => {
        &InvalidMapTypeCode::UnsupportedKeyType => "invalid_map_type.unsupported_key_type",
        &InvalidMapTypeCode::ExcessiveInlineNesting => "invalid_map_type.excessive_inline_nesting",
        &InvalidMapTypeCode::EmptyMapKeyType => "invalid_map_type.empty_map_key_type",
        &InvalidMapTypeCode::EmptyMapValueType => "invalid_map_type.empty_map_value_type",
        &InvalidMapTypeCode::MultipleMapSeparators => "invalid_map_type.multiple_map_separators",
        &InvalidMapTypeCode::FixedCapacityNotAllowed => "invalid_map_type.fixed_capacity_not_allowed",
    },

    InvalidMapLiteralReason => {
    &InvalidMapLiteralReason::MixedCollectionMapEntries => "invalid_map_literal.mixed_collection_map_entries",
    &InvalidMapLiteralReason::DuplicateKnownKey => "invalid_map_literal.duplicate_known_key",
    &InvalidMapLiteralReason::MissingKeyExpression => "invalid_map_literal.missing_key_expression",
    &InvalidMapLiteralReason::MissingValueExpression => "invalid_map_literal.missing_value_expression",
    &InvalidMapLiteralReason::BodyNotAllowed => "invalid_map_literal.body_not_allowed",
    &InvalidMapLiteralReason::SpreadNotAllowed => "invalid_map_literal.spread_not_allowed",
    &InvalidMapLiteralReason::ChainedArrow => "invalid_map_literal.chained_arrow",
    },

    InvalidGenericParameterReason => {
        @delegate(reason => InvalidGenericParameterCode::of(reason).stable_reason_key());
    },
    InvalidGenericParameterCode => {
        &InvalidGenericParameterCode::EmptyParameterList => "invalid_generic_parameter.empty_parameter_list",
        &InvalidGenericParameterCode::InvalidToken => "invalid_generic_parameter.invalid_token",
    },

    InvalidTemplateDirectiveReason => {
        @delegate(reason => InvalidTemplateDirectiveCode::of(reason).stable_reason_key());
    },
    DirectiveOccurrence => {
        &DirectiveOccurrence::TemplateHead => "unknown_directive.template_head",
        &DirectiveOccurrence::Source => "unknown_directive.source",
    },
    InvalidTemplateDirectiveCode => {
        &InvalidTemplateDirectiveCode::UnknownDirective => "invalid_template_directive.unknown_directive",
        &InvalidTemplateDirectiveCode::MissingArgument => "invalid_template_directive.missing_argument",
        &InvalidTemplateDirectiveCode::InvalidArgument => "invalid_template_directive.invalid_argument",
        &InvalidTemplateDirectiveCode::DirectiveNotAllowedHere => "invalid_template_directive.directive_not_allowed_here",
        &InvalidTemplateDirectiveCode::UnexpectedArguments => "invalid_template_directive.unexpected_arguments",
        &InvalidTemplateDirectiveCode::InvalidExportRouteOperand => "invalid_template_directive.invalid_export_route_operand",
        &InvalidTemplateDirectiveCode::InvalidExportRoutePublicRoot => "invalid_template_directive.export_route_public_root",
        &InvalidTemplateDirectiveCode::InvalidExportRouteCurrentDirectorySegment => "invalid_template_directive.export_route_current_directory_segment",
        &InvalidTemplateDirectiveCode::InvalidExportRouteParentDirectorySegment => "invalid_template_directive.export_route_parent_directory_segment",
        &InvalidTemplateDirectiveCode::InvalidExportRouteExtensionSegment => "invalid_template_directive.export_route_extension_segment",
        &InvalidTemplateDirectiveCode::InvalidSlotTarget => "invalid_template_directive.invalid_slot_target",
        &InvalidTemplateDirectiveCode::InvalidSlotDefault
        | &InvalidTemplateDirectiveCode::InvalidTypedSlotDefault => "invalid_template_directive.invalid_slot_default",
        &InvalidTemplateDirectiveCode::InvalidSuppliedTarget => "invalid_template_directive.invalid_supplied_target",
        &InvalidTemplateDirectiveCode::InvalidSuppliedDefault => "invalid_template_directive.invalid_supplied_default",
        &InvalidTemplateDirectiveCode::MissingSuppliedBody => "invalid_template_directive.missing_supplied_body",
        &InvalidTemplateDirectiveCode::MissingDirectiveBody => "invalid_template_directive.missing_directive_body",
        &InvalidTemplateDirectiveCode::MissingInsertOperand => "invalid_template_directive.missing_insert_operand",
        &InvalidTemplateDirectiveCode::MissingSlotType => "invalid_template_directive.missing_slot_type",
        &InvalidTemplateDirectiveCode::PredicateTypeWithoutTest => "invalid_template_directive.predicate_type_without_test",
        &InvalidTemplateDirectiveCode::InvalidPredicateTest => "invalid_template_directive.invalid_predicate_test",
        &InvalidTemplateDirectiveCode::MutablePredicateCapture => "invalid_template_directive.mutable_predicate_capture",
        &InvalidTemplateDirectiveCode::PredicateNeedsOptionalType => "invalid_template_directive.predicate_needs_optional_type",
        &InvalidTemplateDirectiveCode::PredicateNeedsBoolType => "invalid_template_directive.predicate_needs_bool_type",
        &InvalidTemplateDirectiveCode::WholeInsertNotAlone => "invalid_template_directive.whole_insert_not_alone",
        &InvalidTemplateDirectiveCode::UnconstrainedStoredInsertOperand => "invalid_template_directive.unconstrained_stored_insert_operand",
        &InvalidTemplateDirectiveCode::MissingFormatterBody
        | &InvalidTemplateDirectiveCode::MissingEntryFormatterBody
        | &InvalidTemplateDirectiveCode::MissingAppliedFormatterBody => "invalid_template_directive.missing_formatter_body",
        &InvalidTemplateDirectiveCode::InvalidInsertTarget => "invalid_template_directive.invalid_insert_target",
        &InvalidTemplateDirectiveCode::WrongContext => "invalid_template_directive.wrong_context",
        &InvalidTemplateDirectiveCode::DuplicateModifier => "invalid_template_directive.duplicate_modifier",
        &InvalidTemplateDirectiveCode::DanglingModifier => "invalid_template_directive.dangling_modifier",
        &InvalidTemplateDirectiveCode::WrongTarget => "invalid_template_directive.wrong_target",
        &InvalidTemplateDirectiveCode::CompileTimeFunctionTarget => "invalid_template_directive.compile_time_function_target",
        &InvalidTemplateDirectiveCode::MissingSeparator => "invalid_template_directive.missing_separator",
        &InvalidTemplateDirectiveCode::RetiredSlotDirective => "invalid_template_directive.retired_slot_directive",
        &InvalidTemplateDirectiveCode::RetiredSuppliedDirective => "invalid_template_directive.retired_supplied_directive",
        &InvalidTemplateDirectiveCode::RetiredInDirective => "invalid_template_directive.retired_in_directive",
        &InvalidTemplateDirectiveCode::RetiredBeforeDirective => "invalid_template_directive.retired_before_directive",
        &InvalidTemplateDirectiveCode::RetiredAfterDirective => "invalid_template_directive.retired_after_directive",
        &InvalidTemplateDirectiveCode::RetiredFreshDirective => "invalid_template_directive.retired_fresh_directive",
        &InvalidTemplateDirectiveCode::PipedSlotKey => "invalid_template_directive.piped_slot_key",
        &InvalidTemplateDirectiveCode::PipedInsertKey => "invalid_template_directive.piped_insert_key",
        &InvalidTemplateDirectiveCode::PipedGuardKey => "invalid_template_directive.piped_guard_key",
        &InvalidTemplateDirectiveCode::PipedLoopSlotKey => "invalid_template_directive.piped_loop_slot_key",
    },
    CssTemplateWarning => {
        @delegate(reason => CssTemplateWarningCode::of(reason).stable_reason_key());
    },
    CssTemplateWarningCode => {
        &CssTemplateWarningCode::MismatchedClosingBrace => "malformed_template.css.mismatched_closing_brace",
        &CssTemplateWarningCode::UnexpectedClosingBrace => "malformed_template.css.unexpected_closing_brace",
        &CssTemplateWarningCode::MismatchedClosingParenthesis => "malformed_template.css.mismatched_closing_parenthesis",
        &CssTemplateWarningCode::UnexpectedClosingParenthesis => "malformed_template.css.unexpected_closing_parenthesis",
        &CssTemplateWarningCode::UnclosedDelimiter => "malformed_template.css.unclosed_delimiter",
        &CssTemplateWarningCode::InlineSelectorBlock => "malformed_template.css.inline_selector_block",
        &CssTemplateWarningCode::MissingSelectorOrAtRulePrelude => "malformed_template.css.missing_selector_or_at_rule_prelude",
        &CssTemplateWarningCode::NestedBlock => "malformed_template.css.nested_block",
        &CssTemplateWarningCode::TopLevelContent => "malformed_template.css.top_level_content",
        &CssTemplateWarningCode::MalformedDeclaration => "malformed_template.css.malformed_declaration",
        &CssTemplateWarningCode::InvalidPropertyName => "malformed_template.css.invalid_property_name",
        &CssTemplateWarningCode::MissingDeclarationValue => "malformed_template.css.missing_declaration_value",
    },

    HtmlTemplateWarning => {
        @delegate(reason => HtmlTemplateWarningCode::of(reason).stable_reason_key());
    },
    HtmlTemplateWarningCode => {
        &HtmlTemplateWarningCode::ScriptTag => "malformed_template.html.unsafe_script_tag",
        &HtmlTemplateWarningCode::JavascriptUrl => "malformed_template.html.unsafe_javascript_url",
        &HtmlTemplateWarningCode::InlineEventHandler => "malformed_template.html.unsafe_inline_event_handler",
    },

    MalformedTemplateReason => {
        @delegate(&MalformedTemplateReason::Css(reason) => reason.stable_reason_key());
        @delegate(&MalformedTemplateReason::Html(reason) => reason.stable_reason_key());
    },


    InvalidTemplateStructureReason => {
        @delegate(reason => InvalidTemplateStructureCode::of(reason).stable_reason_key());
    },
    InvalidTemplateStructureCode => {
        &InvalidTemplateStructureCode::MissingClosingBracket => "invalid_template_structure.missing_closing_bracket",
        &InvalidTemplateStructureCode::SlotInHead => "invalid_template_structure.slot_in_head",
        &InvalidTemplateStructureCode::MissingHandlerBody => "invalid_template_structure.missing_handler_body",
        &InvalidTemplateStructureCode::InvalidChildDirective => "invalid_template_structure.invalid_child_directive",
        &InvalidTemplateStructureCode::NestedTemplateNotAllowed => "invalid_template_structure.nested_template_not_allowed",
        &InvalidTemplateStructureCode::HelperInConstTemplate => "invalid_template_structure.helper_in_const_template",
        &InvalidTemplateStructureCode::NonFoldableConstTemplate => "invalid_template_structure.non_foldable_const_template",
        &InvalidTemplateStructureCode::FallibleValueInTemplateHead => "invalid_template_structure.fallible_value_in_template_head",
        &InvalidTemplateStructureCode::UnsupportedTypeInTemplateHead => "invalid_template_structure.unsupported_type_in_template_head",
        &InvalidTemplateStructureCode::RuntimeTemplateInConst => "invalid_template_structure.runtime_template_in_const",
        &InvalidTemplateStructureCode::RuntimeValueInConstTemplateHead => "invalid_template_structure.runtime_value_in_const_template_head",
        &InvalidTemplateStructureCode::EmptyPathInTemplateHead => "invalid_template_structure.empty_path_in_template_head",
        &InvalidTemplateStructureCode::IncompatibleHeadItem => "invalid_template_structure.incompatible_head_item",
        &InvalidTemplateStructureCode::HelperOutsideWrapperSlot => "invalid_template_structure.helper_outside_wrapper_slot",
        &InvalidTemplateStructureCode::RuntimeControlFlowUnresolvedInsert => "invalid_template_structure.runtime_control_flow_unresolved_insert",
        &InvalidTemplateStructureCode::MissingCommaBeforeControlFlowSuffix => "invalid_template_structure.missing_comma_before_control_flow_suffix",
        &InvalidTemplateStructureCode::ControlFlowSuffixNotFinal => "invalid_template_structure.control_flow_suffix_not_final",
        &InvalidTemplateStructureCode::MissingTemplateIfCondition => "invalid_template_structure.missing_template_if_condition",
        &InvalidTemplateStructureCode::MissingTemplateLoopHeader => "invalid_template_structure.missing_template_loop_header",
        &InvalidTemplateStructureCode::UnexpectedTokenAfterControlFlowSuffix => "invalid_template_structure.unexpected_token_after_control_flow_suffix",
        &InvalidTemplateStructureCode::TemplateMatchStyleControlFlowUnsupported => "invalid_template_structure.template_match_style_control_flow_unsupported",
        &InvalidTemplateStructureCode::TemplateIfConditionNotConst => "invalid_template_structure.template_if_condition_not_const",
        &InvalidTemplateStructureCode::TemplateIfBranchNotConst => "invalid_template_structure.template_if_branch_not_const",
        &InvalidTemplateStructureCode::TemplatePatternSubjectNotConst => "invalid_template_structure.template_pattern_subject_not_const",
        &InvalidTemplateStructureCode::TemplateLoopRangeBoundsNotConst => "invalid_template_structure.template_loop_range_bounds_not_const",
        &InvalidTemplateStructureCode::TemplateLoopSourceNotConst => "invalid_template_structure.template_loop_source_not_const",
        &InvalidTemplateStructureCode::TemplateLoopStepNotConst => "invalid_template_structure.template_loop_step_not_const",
        &InvalidTemplateStructureCode::TemplateLoopStepIsZero => "invalid_template_structure.template_loop_step_is_zero",
        &InvalidTemplateStructureCode::TemplateLoopStepNoProgress => "invalid_template_structure.template_loop_step_no_progress",
        &InvalidTemplateStructureCode::TemplateLoopConditionNotConst => "invalid_template_structure.template_loop_condition_not_const",
        &InvalidTemplateStructureCode::TemplateConditionalLoopConstTrue => "invalid_template_structure.template_conditional_loop_const_true",
        &InvalidTemplateStructureCode::TemplateLoopBodyNotConst => "invalid_template_structure.template_loop_body_not_const",
        &InvalidTemplateStructureCode::TemplateConstLoopExpansionLimitExceeded => "invalid_template_structure.template_const_loop_expansion_limit_exceeded",
        &InvalidTemplateStructureCode::BuilderRootSlotNotRegistered => "invalid_template_structure.builder_root_slot_not_registered",
        &InvalidTemplateStructureCode::MissingRequiredBuilderRootSlot => "invalid_template_structure.missing_required_builder_root_slot",
        &InvalidTemplateStructureCode::InvalidMarkdownSectionMarker => "invalid_template_structure.invalid_markdown_section_marker",
        &InvalidTemplateStructureCode::DuplicateMarkdownSectionMarker => "invalid_template_structure.duplicate_markdown_section_marker",
        &InvalidTemplateStructureCode::SuppliedGuardAcrossSkippedWrapper => "invalid_template_structure.supplied_guard_across_skipped_wrapper",
        &InvalidTemplateStructureCode::EmptyBody => "invalid_template_structure.empty_body",
        &InvalidTemplateStructureCode::RedundantEmptyBody => "invalid_template_structure.redundant_empty_body",
        &InvalidTemplateStructureCode::BodyChildMustBeExpression
        | &InvalidTemplateStructureCode::BodyChildMapMustBeOutsideText => "invalid_template_structure.body_child_must_be_expression",
        &InvalidTemplateStructureCode::CommentOnlyBrackets => "invalid_template_structure.comment_only_brackets",
        &InvalidTemplateStructureCode::OrdinaryEntryFragment => "invalid_template_structure.ordinary_entry_fragment",
        &InvalidTemplateStructureCode::SpreadInSlotArgument => "invalid_template_structure.spread_in_slot_argument",
        &InvalidTemplateStructureCode::SpreadRequiresCollection => "invalid_template_structure.spread_requires_collection",
        &InvalidTemplateStructureCode::SpreadRequiresString => "invalid_template_structure.spread_requires_string",
        &InvalidTemplateStructureCode::SpreadRequiresCompletedValue => "invalid_template_structure.spread_requires_completed_value",
        &InvalidTemplateStructureCode::SecondHeadReceiver => "invalid_template_structure.second_head_receiver",
        &InvalidTemplateStructureCode::OpenHeadWrapperNotApplied => "invalid_template_structure.open_head_wrapper_not_applied",
        &InvalidTemplateStructureCode::SlotLoopMissingCollectionType => "invalid_template_structure.slot_loop_missing_collection_type",
        &InvalidTemplateStructureCode::SlotLoopMissingItemBinding => "invalid_template_structure.slot_loop_missing_item_binding",
        &InvalidTemplateStructureCode::SlotLoopMapSource => "invalid_template_structure.slot_loop_map_source",
        &InvalidTemplateStructureCode::SlotLoopFixedCapacitySource => "invalid_template_structure.slot_loop_fixed_capacity_source",
        &InvalidTemplateStructureCode::SlotLoopSourceNotCollection => "invalid_template_structure.slot_loop_source_not_collection",
        &InvalidTemplateStructureCode::SlotLoopFallbackNotAllowed => "invalid_template_structure.slot_loop_fallback_not_allowed",
        &InvalidTemplateStructureCode::SlotLoopStepNotConstant => "invalid_template_structure.slot_loop_step_not_constant",
        &InvalidTemplateStructureCode::SlotLoopUnsupportedOperation => "invalid_template_structure.slot_loop_unsupported_operation",
        &InvalidTemplateStructureCode::SlotCaptureUnsupportedOperation => "invalid_template_structure.slot_capture_unsupported_operation",
        &InvalidTemplateStructureCode::SlotLoopSharedHead => "invalid_template_structure.slot_loop_shared_head",
        &InvalidTemplateStructureCode::OrderedConstruction => "invalid_template_structure.ordered_construction",
    },

    InvalidSignatureMemberReason => {
    &InvalidSignatureMemberReason::MutableField => "invalid_signature_member.mutable_field",
    &InvalidSignatureMemberReason::CompileTimeParameterDeferred => "invalid_signature_member.compile_time_parameter_deferred",
    &InvalidSignatureMemberReason::ThisNotAllowed => "invalid_signature_member.this_not_allowed",
    &InvalidSignatureMemberReason::TraitReceiverMustBeThis => "invalid_signature_member.trait_receiver_must_be_this",
    &InvalidSignatureMemberReason::TraitMutableThisOnlyFirstParameter => "invalid_signature_member.trait_mutable_this_only_first_parameter",
    &InvalidSignatureMemberReason::TraitBareThisOnlyReceiver => "invalid_signature_member.trait_bare_this_only_receiver",
    &InvalidSignatureMemberReason::TraitRequirementDefaultValue => "invalid_signature_member.trait_requirement_default_value",
    &InvalidSignatureMemberReason::TraitFieldDefaultValue => "invalid_signature_member.trait_field_default_value",
    &InvalidSignatureMemberReason::TraitFieldAccessMarker => "invalid_signature_member.trait_field_access_marker",
    &InvalidSignatureMemberReason::GenericDefaultValue => "invalid_signature_member.generic_default_value",
    &InvalidSignatureMemberReason::MissingDefaultValue => "invalid_signature_member.missing_default_value",
    &InvalidSignatureMemberReason::ExpectedParameter => "invalid_signature_member.expected_parameter",
    &InvalidSignatureMemberReason::CallbackNestingLimit => "invalid_signature_member.callback_nesting_limit",
    &InvalidSignatureMemberReason::ExpectedHeadMemberBoundary => "invalid_signature_member.expected_head_member_boundary",
    &InvalidSignatureMemberReason::ClosureBinderCount => "invalid_signature_member.closure_binder_count",
    &InvalidSignatureMemberReason::ClosureWithoutCallbackSlot => "invalid_signature_member.closure_without_callback_slot",
    &InvalidSignatureMemberReason::ForwardedCallbackFailure => "invalid_signature_member.forwarded_callback_failure",
    &InvalidSignatureMemberReason::ForwardedCallbackFastMath => "invalid_signature_member.forwarded_callback_fast_math",
    &InvalidSignatureMemberReason::CallbackAsValue => "invalid_signature_member.callback_as_value",
    &InvalidSignatureMemberReason::ForwardedCallbackAccess => "invalid_signature_member.forwarded_callback_access",
    },

    InvalidFunctionSignatureReason => {
        @delegate(reason => InvalidFunctionSignatureCode::of(reason).stable_reason_key());
    },
    InvalidFunctionSignatureCode => {
        &InvalidFunctionSignatureCode::MissingArrowOrColon => "invalid_function_signature.missing_arrow_or_colon",
        &InvalidFunctionSignatureCode::UnexpectedEndAfterParameters => "invalid_function_signature.unexpected_end_after_parameters",
        &InvalidFunctionSignatureCode::MissingReturnType => "invalid_function_signature.missing_return_type",
        &InvalidFunctionSignatureCode::MissingTraitRequirementReturnType => "invalid_function_signature.missing_trait_requirement_return_type",
        &InvalidFunctionSignatureCode::MissingColonAfterReturns => "invalid_function_signature.missing_colon_after_returns",
        &InvalidFunctionSignatureCode::UnexpectedArrowInReturns => "invalid_function_signature.unexpected_arrow_in_returns",
        &InvalidFunctionSignatureCode::MissingCommaOrColon => "invalid_function_signature.missing_comma_or_colon",
        &InvalidFunctionSignatureCode::VoidNotAllowed => "invalid_function_signature.void_not_allowed",
        &InvalidFunctionSignatureCode::MultipleErrorReturnSlots => "invalid_function_signature.multiple_error_return_slots",
        &InvalidFunctionSignatureCode::ErrorSlotNotLast => "invalid_function_signature.error_slot_not_last",
        &InvalidFunctionSignatureCode::GenericWhereConstraintsUnsupported => "invalid_function_signature.generic_where_constraints_unsupported",
        &InvalidFunctionSignatureCode::NeverCannotCombine => "invalid_function_signature.never_cannot_combine",
    },

    InvalidChoiceVariantReason => {
    &InvalidChoiceVariantReason::EmptyRecordBody => "invalid_choice_variant.empty_record_body",
    &InvalidChoiceVariantReason::RecursiveDeclaration => "invalid_choice_variant.recursive_declaration",
    &InvalidChoiceVariantReason::MissingVariants => "invalid_choice_variant.missing_variants",
    &InvalidChoiceVariantReason::UnknownVariant => "invalid_choice_variant.unknown_variant",
    &InvalidChoiceVariantReason::UnitVariantWithParentheses => "invalid_choice_variant.unit_variant_with_parentheses",
    &InvalidChoiceVariantReason::UnitVariantAsConstructor => "invalid_choice_variant.unit_variant_as_constructor",
    &InvalidChoiceVariantReason::FieldOnlyQualifier => "invalid_choice_variant.field_only_qualifier",
    &InvalidChoiceVariantReason::MissingVariant => "invalid_choice_variant.missing_variant",
    &InvalidChoiceVariantReason::AliasConstructor => "invalid_choice_variant.alias_constructor",
    &InvalidChoiceVariantReason::UnreceivedVariant => "invalid_choice_variant.unreceived_variant",
    &InvalidChoiceVariantReason::VariantMissingParentheses => "invalid_choice_variant.variant_missing_parentheses",
    },

    InvalidFileSelectorReason => {
        &InvalidFileSelectorReason::Detached => "invalid_file_selector.detached",
        &InvalidFileSelectorReason::UnknownSelector => "invalid_file_selector.unknown_selector",
        &InvalidFileSelectorReason::UrlNeedsRecord => "invalid_file_selector.url_needs_record",
        &InvalidFileSelectorReason::RecordNeedsParentheses => "invalid_file_selector.record_needs_parentheses",
        &InvalidFileSelectorReason::ArgumentsNotAllowed => "invalid_file_selector.arguments_not_allowed",
        &InvalidFileSelectorReason::UnknownRepresentation => "invalid_file_selector.unknown_representation",
        &InvalidFileSelectorReason::DuplicateRepresentation => "invalid_file_selector.duplicate_representation",
        &InvalidFileSelectorReason::ExpectedCommaOrClose => "invalid_file_selector.expected_comma_or_close",
        &InvalidFileSelectorReason::Chained => "invalid_file_selector.chained",
    },

    InvalidScopeLayoutReason => {
        &InvalidScopeLayoutReason::ContentAfterCloser => "invalid_scope_layout.content_after_closer",
    },

    SourceScopeConstruct => {
        &SourceScopeConstruct::PlainScope => "unclosed_source_scope.plain_scope",
        &SourceScopeConstruct::FunctionBody => "unclosed_source_scope.function_body",
        &SourceScopeConstruct::IfBlock => "unclosed_source_scope.if_block",
        &SourceScopeConstruct::LoopBlock => "unclosed_source_scope.loop_block",
        &SourceScopeConstruct::CatchHandler => "unclosed_source_scope.catch_handler",
        &SourceScopeConstruct::MatchBlock => "unclosed_source_scope.match_block",
        &SourceScopeConstruct::TraitDeclaration => "unclosed_source_scope.trait_declaration",
    },

    InvalidThisUsageReason => {
        @delegate(reason => InvalidThisUsageCode::of(reason).stable_reason_key());
    },
    InvalidThisUsageCode => {
        &InvalidThisUsageCode::NotInReceiverMethod => "invalid_this_usage.not_in_receiver_method",
        &InvalidThisUsageCode::LoopBinding => "invalid_this_usage.loop_binding",
        &InvalidThisUsageCode::DeclarationBinding => "invalid_this_usage.declaration_binding",
        &InvalidThisUsageCode::DuplicateThis => "invalid_this_usage.duplicate_this",
        &InvalidThisUsageCode::NotFirstParameter => "invalid_this_usage.not_first_parameter",
        &InvalidThisUsageCode::OutsideTraitDeclaration => "invalid_this_usage.outside_trait_declaration",
    },

    InvalidTraitKeywordUsageReason => {
    &InvalidTraitKeywordUsageReason::MustOutsideTraitSyntax => "invalid_trait_keyword_usage.must_outside_trait_syntax",
    &InvalidTraitKeywordUsageReason::ThisOutsideTraitSyntax => "invalid_trait_keyword_usage.this_outside_trait_syntax",
    },

    InvalidReceiverDeclarationReason => {
        @delegate(reason => InvalidReceiverDeclarationCode::of(reason).stable_reason_key());
    },
    InvalidReceiverDeclarationCode => {
        &InvalidReceiverDeclarationCode::NonlocalSourceType => "invalid_receiver_declaration.nonlocal_source_type",
        &InvalidReceiverDeclarationCode::BuiltinScalarType => "invalid_receiver_declaration.builtin_scalar_type",
        &InvalidReceiverDeclarationCode::ExternalOpaqueType => "invalid_receiver_declaration.external_opaque_type",
        &InvalidReceiverDeclarationCode::FieldNameConflict => "invalid_receiver_declaration.field_name_conflict",
        &InvalidReceiverDeclarationCode::DuplicateMethod => "invalid_receiver_declaration.duplicate_method",
        &InvalidReceiverDeclarationCode::GenericReceiverType => "invalid_receiver_declaration.generic_receiver_type",
        &InvalidReceiverDeclarationCode::UnsupportedType => "invalid_receiver_declaration.unsupported_type",
        &InvalidReceiverDeclarationCode::ReceiverMethodImportOrExportNotAllowed => "invalid_receiver_declaration.receiver_method_import_or_export_not_allowed",
        &InvalidReceiverDeclarationCode::GenericOwnerAlignment => "invalid_receiver_declaration.generic_owner_alignment",
        &InvalidReceiverDeclarationCode::GenericParameterAlignment => "invalid_receiver_declaration.generic_parameter_alignment",
        &InvalidReceiverDeclarationCode::MethodSelectionRequiresPublishedNominal => "invalid_receiver_declaration.method_selection_requires_published_nominal",
        &InvalidReceiverDeclarationCode::MethodSelectionForeignNominal => "invalid_receiver_declaration.method_selection_foreign_nominal",
        &InvalidReceiverDeclarationCode::MethodSelectionIsField => "invalid_receiver_declaration.method_selection_is_field",
        &InvalidReceiverDeclarationCode::MethodSelectionUnknownMethod => "invalid_receiver_declaration.method_selection_unknown_method",
        &InvalidReceiverDeclarationCode::DuplicateMethodSelection => "invalid_receiver_declaration.duplicate_method_selection",
        &InvalidReceiverDeclarationCode::PairedFacadeMethodSelectionMismatch => "invalid_receiver_declaration.paired_facade_method_selection_mismatch",
    },

    InvalidControlFlowStatementReason => {
    &InvalidControlFlowStatementReason::ElseOutsideIfOrMatch => "invalid_control_flow_statement.else_outside_if_or_match",
    &InvalidControlFlowStatementReason::ElseIfUnsupported => "invalid_control_flow_statement.else_if_unsupported",
    &InvalidControlFlowStatementReason::BreakOutsideLoop => "invalid_control_flow_statement.break_outside_loop",
    &InvalidControlFlowStatementReason::ContinueOutsideLoop => "invalid_control_flow_statement.continue_outside_loop",
    &InvalidControlFlowStatementReason::ReturnOutsideFunction => "invalid_control_flow_statement.return_outside_function",
    &InvalidControlFlowStatementReason::ReturnBangOutsideErrorFunction => "invalid_control_flow_statement.return_bang_outside_error_function",
    &InvalidControlFlowStatementReason::ExpectedConditionAfterIf => "invalid_control_flow_statement.expected_condition_after_if",
    &InvalidControlFlowStatementReason::CaseRequiredBeforeElse => "invalid_control_flow_statement.case_required_before_else",
    &InvalidControlFlowStatementReason::DuplicateElseArm => "invalid_control_flow_statement.duplicate_else_arm",
    &InvalidControlFlowStatementReason::ExpectedOpeningBraceAfterCondition => "invalid_control_flow_statement.expected_opening_brace_after_condition",
    &InvalidControlFlowStatementReason::ExpectedCaseOrWhenAfterIf => "invalid_control_flow_statement.expected_case_or_when_after_if",
    &InvalidControlFlowStatementReason::OrderedDecisionMissingElse => "invalid_control_flow_statement.ordered_decision_missing_else",
    &InvalidControlFlowStatementReason::ReadinessSelectionAsValue => "invalid_control_flow_statement.readiness_selection_as_value",
    &InvalidControlFlowStatementReason::WhenArmRequiresSubjectlessIf => "invalid_control_flow_statement.when_arm_requires_subjectless_if",
    &InvalidControlFlowStatementReason::SiblingNeedsNewLine => "invalid_control_flow_statement.sibling_needs_new_line",
    &InvalidControlFlowStatementReason::ExpectedChannelDispatchCall => "invalid_control_flow_statement.expected_channel_dispatch_call",
    &InvalidControlFlowStatementReason::ExpectedChannelEndpoint => "invalid_control_flow_statement.expected_channel_endpoint",
    &InvalidControlFlowStatementReason::ExpectedChannelOffer => "invalid_control_flow_statement.expected_channel_offer",
    &InvalidControlFlowStatementReason::InlineValueIfMultiline => "invalid_control_flow_statement.inline_value_if_multiline",
    &InvalidControlFlowStatementReason::InlineValueIfElseThen => "invalid_control_flow_statement.inline_value_if_else_then",
    &InvalidControlFlowStatementReason::ValueIfMissingElse => "invalid_control_flow_statement.value_if_missing_else",
    &InvalidControlFlowStatementReason::ValueIfBranchFallsThrough => "invalid_control_flow_statement.value_if_branch_falls_through",
    &InvalidControlFlowStatementReason::ValueIfNoProducingPath => "invalid_control_flow_statement.value_if_no_producing_path",
    &InvalidControlFlowStatementReason::ValueBlockOutsideReceiver => "invalid_control_flow_statement.value_block_outside_receiver",
    &InvalidControlFlowStatementReason::ValueIfOptionNonePredicate => "invalid_control_flow_statement.value_if_option_none_predicate",
    &InvalidControlFlowStatementReason::ValueIfOptionLiteralPredicate => "invalid_control_flow_statement.value_if_option_literal_predicate",
    &InvalidControlFlowStatementReason::ExpectedValueAfterThen => "invalid_control_flow_statement.expected_value_after_then",
    &InvalidControlFlowStatementReason::ExpectedValueAfterElse => "invalid_control_flow_statement.expected_value_after_else",
    },

    InvalidDeclarationReason => {
        @delegate(reason => InvalidDeclarationCode::of(reason).stable_reason_key());
    },

    InvalidDeclarationCode => {
        &InvalidDeclarationCode::ReservedBuiltinName => "invalid_declaration.reserved_builtin_name",
        &InvalidDeclarationCode::DeclarationRequiresModuleTopLevel => "invalid_declaration.declaration_requires_module_top_level",
        &InvalidDeclarationCode::ConstantCannotBeMutable => "invalid_declaration.constant_cannot_be_mutable",
        &InvalidDeclarationCode::ExternalTypeLiteralConstruction => "invalid_declaration.external_type_literal_construction",
        &InvalidDeclarationCode::ParameterizedGenericTypeAlias => "invalid_declaration.parameterized_generic_type_alias",
        &InvalidDeclarationCode::UnusedGenericParameter => "invalid_declaration.unused_generic_parameter",
        &InvalidDeclarationCode::ExpectedReusableGenericParameter => "invalid_declaration.expected_reusable_generic_parameter",
        &InvalidDeclarationCode::UnlistedNominalGenericParameter => "invalid_declaration.unlisted_nominal_generic_parameter",
        &InvalidDeclarationCode::GenericParameterOutsideOwner => "invalid_declaration.generic_parameter_outside_owner",
        &InvalidDeclarationCode::RecursiveGenericType => "invalid_declaration.recursive_generic_type",
        &InvalidDeclarationCode::RecursiveRuntimeStruct => "invalid_declaration.recursive_runtime_struct",
        &InvalidDeclarationCode::ExternalTypeAlias => "invalid_declaration.external_type_alias",
        &InvalidDeclarationCode::DuplicateGenericParameter => "invalid_declaration.duplicate_generic_parameter",
        &InvalidDeclarationCode::GenericParameterNameCollision => "invalid_declaration.generic_parameter_name_collision",
        &InvalidDeclarationCode::ReservedGenericParameterName => "invalid_declaration.reserved_generic_parameter_name",
        &InvalidDeclarationCode::GenericTraitsUnsupported => "invalid_declaration.generic_traits_unsupported",
        &InvalidDeclarationCode::GenericRequiresFileScope => "invalid_declaration.generic_requires_file_scope",
        &InvalidDeclarationCode::GenericMustBePrivate => "invalid_declaration.generic_must_be_private",
        &InvalidDeclarationCode::GenericRequiresSingleLimit => "invalid_declaration.generic_requires_single_limit",
        &InvalidDeclarationCode::GenericCannotBeCopied => "invalid_declaration.generic_cannot_be_copied",
        &InvalidDeclarationCode::GenericRequiresEquals => "invalid_declaration.generic_requires_equals",
        &InvalidDeclarationCode::RemovedTraitClaim => "invalid_declaration.removed_trait_claim",
        &InvalidDeclarationCode::RemovedTraitExclusion => "invalid_declaration.removed_trait_exclusion",
        &InvalidDeclarationCode::MissingInitializerExpression => "invalid_declaration.missing_initializer_expression",
        &InvalidDeclarationCode::ConstFunctionCannotBeGeneric => "invalid_declaration.const_function_cannot_be_generic",
        &InvalidDeclarationCode::ConstFunctionUnsupportedParameter => "invalid_declaration.const_function_unsupported_parameter",
        &InvalidDeclarationCode::ConstFunctionCannotReturnError => "invalid_declaration.const_function_cannot_return_error",
        &InvalidDeclarationCode::ConstFunctionCannotReturnNever => "invalid_declaration.const_function_cannot_return_never",
        &InvalidDeclarationCode::DuplicatePublicConstantOrigin => "invalid_declaration.duplicate_public_constant_origin",
    },



    InvalidTraitConformanceReason => {
        @delegate(reason => InvalidTraitConformanceCode::of(reason).stable_reason_key());
    },

    InvalidTraitConformanceCode => {

        &InvalidTraitConformanceCode::MissingMethod => "invalid_trait_conformance.missing_method",
        &InvalidTraitConformanceCode::MethodInsteadOfField => "invalid_trait_conformance.method_instead_of_field",
        &InvalidTraitConformanceCode::FieldInsteadOfMethod => "invalid_trait_conformance.field_instead_of_method",
        &InvalidTraitConformanceCode::FieldTypeMismatch => "invalid_trait_conformance.field_type_mismatch",
        &InvalidTraitConformanceCode::ReceiverMutabilityMismatch => "invalid_trait_conformance.receiver_mutability_mismatch",
        &InvalidTraitConformanceCode::ParameterCountMismatch => "invalid_trait_conformance.parameter_count_mismatch",
        &InvalidTraitConformanceCode::ParameterModeMismatch => "invalid_trait_conformance.parameter_mode_mismatch",
        &InvalidTraitConformanceCode::CallbackAccessMismatch => "invalid_trait_conformance.callback_access_mismatch",
        &InvalidTraitConformanceCode::CallbackGuaranteeMismatch => "invalid_trait_conformance.callback_guarantee_mismatch",
        &InvalidTraitConformanceCode::ParameterTypeMismatch => "invalid_trait_conformance.parameter_type_mismatch",
        &InvalidTraitConformanceCode::ReturnCountMismatch => "invalid_trait_conformance.return_count_mismatch",
        &InvalidTraitConformanceCode::ReturnTypeMismatch => "invalid_trait_conformance.return_type_mismatch",
        &InvalidTraitConformanceCode::ReturnChannelMismatch => "invalid_trait_conformance.return_channel_mismatch",
        &InvalidTraitConformanceCode::ReturnContractMismatch => "invalid_trait_conformance.return_contract_mismatch",
        &InvalidTraitConformanceCode::InferredFailureInInfallibleCast => "invalid_trait_conformance.inferred_failure_in_infallible_cast",
    },

    InvalidAssignmentTargetReason => {
    &InvalidAssignmentTargetReason::TemporaryNotAssignable => "invalid_assignment_target.temporary_not_assignable",
    &InvalidAssignmentTargetReason::ImmutableBinding => "invalid_assignment_target.immutable_binding",
    &InvalidAssignmentTargetReason::ImmutableFieldRoot => "invalid_assignment_target.immutable_field_root",
    &InvalidAssignmentTargetReason::UnavailableInCatchRecovery => "invalid_assignment_target.unavailable_in_catch_recovery",
    &InvalidAssignmentTargetReason::CollectionGetTargetNotWritable => "invalid_assignment_target.collection_get_target_not_writable",
    &InvalidAssignmentTargetReason::MapGetTargetNotWritable => "invalid_assignment_target.map_get_target_not_writable",

    &InvalidAssignmentTargetReason::ExpectedAssignmentOperator => "invalid_assignment_target.expected_assignment_operator",
    &InvalidAssignmentTargetReason::MissingWritePrefix { .. } => "invalid_assignment_target.missing_write_prefix",
    &InvalidAssignmentTargetReason::MutableMarkerRequiresExistingPlace => "invalid_assignment_target.mutable_marker_requires_existing_place",
    },

    InvalidMultiBindCode => {
    &InvalidMultiBindCode::ThisTargetReserved => "invalid_multi_bind.this_target_reserved",
    &InvalidMultiBindCode::ExpectedTargetName => "invalid_multi_bind.expected_target_name",
    &InvalidMultiBindCode::MissingTargetAfterComma => "invalid_multi_bind.missing_target_after_comma",
    &InvalidMultiBindCode::MissingAssignmentOperator => "invalid_multi_bind.missing_assignment_operator",
    &InvalidMultiBindCode::InvalidTokenAfterTarget => "invalid_multi_bind.invalid_token_after_target",
    &InvalidMultiBindCode::MissingRightHandExpression => "invalid_multi_bind.missing_right_hand_expression",
    &InvalidMultiBindCode::MultipleRightHandExpressions => "invalid_multi_bind.multiple_right_hand_expressions",
    &InvalidMultiBindCode::MutableTargetNeedsExplicitType => "invalid_multi_bind.mutable_target_needs_explicit_type",
    &InvalidMultiBindCode::CompileTimeMarkerOnTarget => "invalid_multi_bind.compile_time_marker_on_target",
    &InvalidMultiBindCode::DuplicateTarget => "invalid_multi_bind.duplicate_target",
    &InvalidMultiBindCode::UnsupportedRhs => "invalid_multi_bind.unsupported_rhs",
    &InvalidMultiBindCode::ExistingTargetMutableMarker => "invalid_multi_bind.existing_target_mutable_marker",
    &InvalidMultiBindCode::ExistingTargetImmutable => "invalid_multi_bind.existing_target_immutable",
    &InvalidMultiBindCode::ExistingTargetNeedsPrefix => "invalid_multi_bind.existing_target_needs_prefix",
    &InvalidMultiBindCode::UnknownPrefixedTarget => "invalid_multi_bind.unknown_prefixed_target",
    &InvalidMultiBindCode::ArityMismatch => "invalid_multi_bind.arity_mismatch",
    &InvalidMultiBindCode::RhsNotMultiValue => "invalid_multi_bind.rhs_not_multi_value",
    },

    InvalidMultiBindReason => {
        @delegate(reason => InvalidMultiBindCode::of(reason).stable_reason_key());
    },

    InvalidBuiltinCallReason => {
    &InvalidBuiltinCallReason::MissingParentheses => "invalid_builtin_call.missing_parentheses",
    &InvalidBuiltinCallReason::TakesNoArguments => "invalid_builtin_call.takes_no_arguments",
    &InvalidBuiltinCallReason::NamedArgumentsNotSupported => "invalid_builtin_call.named_arguments_not_supported",
    &InvalidBuiltinCallReason::UnhandledFallibleCall => "invalid_builtin_call.unhandled_fallible_call",
    &InvalidBuiltinCallReason::DoesNotAcceptMutableAccess => "invalid_builtin_call.does_not_accept_mutable_access",
    &InvalidBuiltinCallReason::CastMissingParentheses => "invalid_builtin_call.cast_missing_parentheses",
    &InvalidBuiltinCallReason::CastMissingArgument => "invalid_builtin_call.cast_missing_argument",
    &InvalidBuiltinCallReason::CastTooManyArguments => "invalid_builtin_call.cast_too_many_arguments",
    &InvalidBuiltinCallReason::CastMissingClosingParenthesis => "invalid_builtin_call.cast_missing_closing_parenthesis",
    &InvalidBuiltinCallReason::MissingArgument => "invalid_builtin_call.missing_argument",
    &InvalidBuiltinCallReason::TooManyArguments => "invalid_builtin_call.too_many_arguments",
    &InvalidBuiltinCallReason::ExpressionPositionNotAllowed => "invalid_builtin_call.expression_position_not_allowed",

    &InvalidBuiltinCallReason::ScalarTypeCalledAsFunction => "invalid_builtin_call.scalar_type_called_as_function",

    &InvalidBuiltinCallReason::ByteReadTypeRequired => "invalid_builtin_call.byte_read_type_required",
    &InvalidBuiltinCallReason::ByteWriteTypeRequired => "invalid_builtin_call.byte_write_type_required",
    &InvalidBuiltinCallReason::InvalidByteScalar => "invalid_builtin_call.invalid_byte_scalar",
    &InvalidBuiltinCallReason::ByteReceiverRequired => "invalid_builtin_call.byte_receiver_required",
    &InvalidBuiltinCallReason::ByteReadNotWritable => "invalid_builtin_call.byte_read_not_writable",
    },

    InvalidCastReason => {
    &InvalidCastReason::MissingExplicitTarget => "invalid_cast.missing_explicit_target",
    &InvalidCastReason::TargetNotBuiltin => "invalid_cast.target_not_builtin",
    &InvalidCastReason::TargetIsGenericParameter => "invalid_cast.target_is_generic_parameter",
    &InvalidCastReason::SameSourceAndTarget => "invalid_cast.same_source_and_target",
    &InvalidCastReason::SourceIsOptional => "invalid_cast.source_is_optional",
    &InvalidCastReason::OperandArityMismatch => "invalid_cast.operand_arity_mismatch",
    &InvalidCastReason::TargetArityMismatch => "invalid_cast.target_arity_mismatch",
    &InvalidCastReason::CastPropagationRemoved => "invalid_cast.cast_propagation_removed",
    &InvalidCastReason::NoEvidence => "invalid_cast.no_evidence",
    &InvalidCastReason::BuiltinOnlyTarget => "invalid_cast.builtin_only_target",
    &InvalidCastReason::BuiltinEvidenceNotConstFoldable => "invalid_cast.builtin_evidence_not_const_foldable",
    &InvalidCastReason::UserDefinedEvidenceNotConstFoldable => "invalid_cast.user_defined_evidence_not_const_foldable",
    &InvalidCastReason::GenericBoundEvidenceNotConstFoldable => "invalid_cast.generic_bound_evidence_not_const_foldable",
    &InvalidCastReason::BuiltinCastFailedInConst => "invalid_cast.builtin_cast_failed_in_const",
    },

    ConversionConflictCode => {
    &ConversionConflictCode::Declaration => "conversion_conflict.declaration",
    &ConversionConflictCode::Application => "conversion_conflict.application",
    },

    UnavailableConversionCode => {
    &UnavailableConversionCode::Missing => "unavailable_conversion.missing",
    &UnavailableConversionCode::Access => "unavailable_conversion.access",
    &UnavailableConversionCode::Constant => "unavailable_conversion.constant",
    &UnavailableConversionCode::Parameters => "unavailable_conversion.parameters",
    &UnavailableConversionCode::Returns => "unavailable_conversion.returns",
    &UnavailableConversionCode::ErrorType => "unavailable_conversion.error_type",
    &UnavailableConversionCode::Opposite => "unavailable_conversion.opposite",
    },

    InvalidReceiverCallReason => {
    &InvalidReceiverCallReason::CalledAsFreeFunction => "invalid_receiver_call.called_as_free_function",
    &InvalidReceiverCallReason::MustUseParentheses => "invalid_receiver_call.must_use_parentheses",
    &InvalidReceiverCallReason::MutableReceiverMissingMarker => "invalid_receiver_call.mutable_receiver_missing_marker",
    &InvalidReceiverCallReason::ImmutableReceiverMutableMethod => "invalid_receiver_call.immutable_receiver_mutable_method",
    &InvalidReceiverCallReason::NonPlaceReceiverMutableMethod => "invalid_receiver_call.non_place_receiver_mutable_method",
    &InvalidReceiverCallReason::MutableMarkerOnImmutableReceiver => "invalid_receiver_call.mutable_marker_on_immutable_receiver",
    &InvalidReceiverCallReason::MutableMarkerOnNonPlaceReceiver => "invalid_receiver_call.mutable_marker_on_non_place_receiver",
    &InvalidReceiverCallReason::UnneededMutableAccessMarker => "invalid_receiver_call.unneeded_mutable_access_marker",
    &InvalidReceiverCallReason::MutableMarkerOnNonReceiverCall => "invalid_receiver_call.mutable_marker_on_non_receiver_call",
    &InvalidReceiverCallReason::AmbiguousGenericBoundMethod => "invalid_receiver_call.ambiguous_generic_bound_method",
    &InvalidReceiverCallReason::CoreCastBoundIsNotCallable => "invalid_receiver_call.core_cast_bound_is_not_callable",
    },

    InvalidCopyTargetReason => {
    &InvalidCopyTargetReason::FunctionName => "invalid_copy_target.function_name",
    &InvalidCopyTargetReason::FunctionCall => "invalid_copy_target.function_call",
    &InvalidCopyTargetReason::NonPlace => "invalid_copy_target.non_place",
    &InvalidCopyTargetReason::MutableMarkerNotAllowed => "invalid_copy_target.mutable_marker_not_allowed",
    &InvalidCopyTargetReason::GenericCopyNotGuaranteed => "invalid_copy_target.generic_copy_not_guaranteed",
    &InvalidCopyTargetReason::NonCopyableType => "invalid_copy_target.non_copyable_type",
    },

    InvalidFieldAccessReason => {
    &InvalidFieldAccessReason::ExpectedNameAfterDot => "invalid_field_access.expected_name_after_dot",
    &InvalidFieldAccessReason::FieldNotMethod => "invalid_field_access.field_not_method",
    &InvalidFieldAccessReason::ChoicePayloadMutation => "invalid_field_access.choice_payload_mutation",
    &InvalidFieldAccessReason::ChoicePayloadProjection => "invalid_field_access.choice_payload_projection",
    &InvalidFieldAccessReason::UnknownExternalMember => "invalid_field_access.unknown_external_member",
    &InvalidFieldAccessReason::UnknownMember => "invalid_field_access.unknown_member",
    &InvalidFieldAccessReason::AmbiguousGenericBoundField => "invalid_field_access.ambiguous_generic_bound_field",
    &InvalidFieldAccessReason::PrivateField => "invalid_field_access.private_field",
    &InvalidFieldAccessReason::PrivateConstructor => "invalid_field_access.private_constructor",
    &InvalidFieldAccessReason::PrivateCaptureNeedsAlias => "invalid_field_access.private_capture_needs_alias",
    &InvalidFieldAccessReason::UnselectedMethod => "invalid_field_access.unselected_method",
    },

    InvalidMatchPatternReason => {
    &InvalidMatchPatternReason::WildcardNotSupported => "invalid_match_pattern.wildcard_not_supported",
    &InvalidMatchPatternReason::AsNotValid => "invalid_match_pattern.as_not_valid",
    &InvalidMatchPatternReason::NegativeLiteralNotNumeric => "invalid_match_pattern.negative_literal_not_numeric",
    &InvalidMatchPatternReason::LiteralTypeUnsupported => "invalid_match_pattern.literal_type_unsupported",
    &InvalidMatchPatternReason::ScrutineeTypeUnsupportedForRelational => "invalid_match_pattern.scrutinee_type_unsupported_for_relational",
    &InvalidMatchPatternReason::CaptureBindingMustBeFieldName => "invalid_match_pattern.capture_binding_must_be_field_name",
    &InvalidMatchPatternReason::ExpectedLocalBindingAfterAs => "invalid_match_pattern.expected_local_binding_after_as",
    &InvalidMatchPatternReason::AliasMustBeLocalBinding => "invalid_match_pattern.alias_must_be_local_binding",
    &InvalidMatchPatternReason::DuplicateCaptureBinding => "invalid_match_pattern.duplicate_capture_binding",
    &InvalidMatchPatternReason::DuplicateSelectedField => "invalid_match_pattern.duplicate_selected_field",
    &InvalidMatchPatternReason::CaptureAssignment => "invalid_match_pattern.capture_assignment",
    &InvalidMatchPatternReason::CustomCaptureContinuation => "invalid_match_pattern.custom_capture_continuation",
    &InvalidMatchPatternReason::UnknownSelectedField => "invalid_match_pattern.unknown_selected_field",
    &InvalidMatchPatternReason::MutableCaptureRequiresPlace => "invalid_match_pattern.mutable_capture_requires_place",
    &InvalidMatchPatternReason::ParenthesisedCapture => "invalid_match_pattern.parenthesised_capture",
    &InvalidMatchPatternReason::QualifierDoesNotMatchScrutinee => "invalid_match_pattern.qualifier_does_not_match_scrutinee",
    &InvalidMatchPatternReason::ExpectedVariantNameAfterQualifier => "invalid_match_pattern.expected_variant_name_after_qualifier",
    &InvalidMatchPatternReason::MustUseVariantNamesNotLiterals => "invalid_match_pattern.must_use_variant_names_not_literals",
    &InvalidMatchPatternReason::MustStartWithVariantName => "invalid_match_pattern.must_start_with_variant_name",
    &InvalidMatchPatternReason::UnknownVariant => "invalid_match_pattern.unknown_variant",
    &InvalidMatchPatternReason::NonePatternRequiresOptionalScrutinee => "invalid_match_pattern.none_pattern_requires_optional_scrutinee",
    &InvalidMatchPatternReason::BareCaptureOnOptionalScrutinee => "invalid_match_pattern.bare_capture_on_optional_scrutinee",
    &InvalidMatchPatternReason::OptionalPresentCaptureOnNonOptional => "invalid_match_pattern.optional_present_capture_on_non_optional",
    &InvalidMatchPatternReason::EmptyOptionalPresentCapture => "invalid_match_pattern.empty_optional_present_capture",
    &InvalidMatchPatternReason::OptionalPresentCaptureTypeAnnotation => "invalid_match_pattern.optional_present_capture_type_annotation",
    &InvalidMatchPatternReason::MissingClosingPipe => "invalid_match_pattern.missing_closing_pipe",
    &InvalidMatchPatternReason::ExpectedBindingInOptionalPresentCapture => "invalid_match_pattern.expected_binding_in_optional_present_capture",
    },

    NonExhaustiveMatchReason => {
    &NonExhaustiveMatchReason::ElseArm => "non_exhaustive_match.missing_else_arm",
    &NonExhaustiveMatchReason::Variants => "non_exhaustive_match.missing_variants",
    &NonExhaustiveMatchReason::OptionalPatterns => "non_exhaustive_match.missing_optional_patterns",
    },

    InvalidFallibleHandlingReason => {
        @delegate(reason => InvalidFallibleHandlingCode::of(reason).stable_reason_key());
    },
    InvalidFallibleHandlingCode => {
    &InvalidFallibleHandlingCode::CatchOutsideBoundary => "invalid_fallible_handling.catch_outside_boundary",
    &InvalidFallibleHandlingCode::ExpectedCatchBlockOrHandler => "invalid_fallible_handling.expected_catch_block_or_handler",
    &InvalidFallibleHandlingCode::ExpectedCatchHandlerIdentifier => "invalid_fallible_handling.expected_catch_handler_identifier",
    &InvalidFallibleHandlingCode::ExpectedCatchHandlerClosingPipe => "invalid_fallible_handling.expected_catch_handler_closing_pipe",
    &InvalidFallibleHandlingCode::ExpectedCatchHandlerOpeningBrace => "invalid_fallible_handling.expected_catch_handler_opening_brace",
    &InvalidFallibleHandlingCode::EmptyCatchHandlerBinding => "invalid_fallible_handling.empty_catch_handler_binding",
    &InvalidFallibleHandlingCode::MultipleCatchHandlerBindings => "invalid_fallible_handling.multiple_catch_handler_bindings",
    &InvalidFallibleHandlingCode::FallbackValuesForErrorOnlyResult => "invalid_fallible_handling.fallback_values_for_error_only_result",
    &InvalidFallibleHandlingCode::CatchOnNonFallible => "invalid_fallible_handling.catch_on_non_fallible",
    &InvalidFallibleHandlingCode::CatchOnOptional => "invalid_fallible_handling.catch_on_optional",
    &InvalidFallibleHandlingCode::BangOnNonFallible => "invalid_fallible_handling.bang_on_non_fallible",
    &InvalidFallibleHandlingCode::BangOnOptional => "invalid_fallible_handling.bang_on_optional",
    &InvalidFallibleHandlingCode::FallibleSuffixOnAssertion => "invalid_fallible_handling.fallible_suffix_on_assertion",
    &InvalidFallibleHandlingCode::FunctionHasNoErrorSlot => "invalid_fallible_handling.function_has_no_error_slot",
    &InvalidFallibleHandlingCode::EntryHasIncompatibleError => "invalid_fallible_handling.entry_has_incompatible_error",
    &InvalidFallibleHandlingCode::NotOptionExpression => "invalid_fallible_handling.not_option_expression",
    &InvalidFallibleHandlingCode::FunctionHasNoOptionalReturn => "invalid_fallible_handling.function_has_no_optional_return",
    &InvalidFallibleHandlingCode::FunctionHasMultipleSuccessReturns => "invalid_fallible_handling.function_has_multiple_success_returns",
    &InvalidFallibleHandlingCode::OptionPropagationReturnTypeMismatch => "invalid_fallible_handling.option_propagation_return_type_mismatch",
    &InvalidFallibleHandlingCode::OptionPropagationCatchConflict => "invalid_fallible_handling.option_propagation_catch_conflict",
    &InvalidFallibleHandlingCode::ExplicitPropagationCatchConflict => "invalid_fallible_handling.explicit_propagation_catch_conflict",
    &InvalidFallibleHandlingCode::CatchHandlerCanFallThrough => "invalid_fallible_handling.catch_handler_can_fall_through",
    &InvalidFallibleHandlingCode::InlineCatchMultiline => "invalid_fallible_handling.inline_catch_multiline",
    &InvalidFallibleHandlingCode::AssertionMessageCannotEscape => "invalid_fallible_handling.assertion_message_cannot_escape",
    &InvalidFallibleHandlingCode::ThenWithNoActiveValueTarget => "invalid_fallible_handling.then_with_no_active_value_target",
    &InvalidFallibleHandlingCode::ThenCrossesBlockedConstruct => "invalid_fallible_handling.then_crosses_blocked_construct",
    &InvalidFallibleHandlingCode::ThenInsideLoopBody => "invalid_fallible_handling.then_inside_loop_body",
    &InvalidFallibleHandlingCode::ThenRequiresValues => "invalid_fallible_handling.then_requires_values",
    &InvalidFallibleHandlingCode::DirectOptionFallbackSyntax => "invalid_fallible_handling.direct_option_fallback_syntax",
    &InvalidFallibleHandlingCode::UnhandledErrorReturn => "invalid_fallible_handling.unhandled_error_return",
    &InvalidFallibleHandlingCode::SuccessValueDiscarded => "invalid_fallible_handling.success_value_discarded",
    &InvalidFallibleHandlingCode::IncompatibleCatchErrorTypes => "invalid_fallible_handling.incompatible_catch_error_types",
    &InvalidFallibleHandlingCode::CustomErrorMixedWithImplicitFailure => "invalid_fallible_handling.custom_error_mixed_with_implicit_failure",
    &InvalidFallibleHandlingCode::UnhandledBuiltinFailureInCustomErrorFunction => "invalid_fallible_handling.unhandled_builtin_failure_in_custom_error_function",
    &InvalidFallibleHandlingCode::UnhandledBuiltinFailureInExportedFunction => "invalid_fallible_handling.unhandled_builtin_failure_in_exported_function",
    &InvalidFallibleHandlingCode::UnhandledBuiltinFailureInNeverFunction => "invalid_fallible_handling.unhandled_builtin_failure_in_never_function",
    },

    InvalidTemplateSlotReason => {
    &InvalidTemplateSlotReason::InsertOutsideParentSlot => "invalid_template_slot.insert_outside_parent_slot",
    &InvalidTemplateSlotReason::NamedInsertOutsideParentSlot => "invalid_template_slot.named_insert_outside_parent_slot",
    &InvalidTemplateSlotReason::ExtraLooseContentWithoutDefaultSlot => "invalid_template_slot.extra_loose_content_without_default_slot",
    &InvalidTemplateSlotReason::LooseContentWithoutDefaultSlot => "invalid_template_slot.loose_content_without_default_slot",
    &InvalidTemplateSlotReason::InsertCannotTargetDefaultSlot => "invalid_template_slot.insert_cannot_target_default_slot",
    &InvalidTemplateSlotReason::InsertTargetsUnknownNamedSlot => "invalid_template_slot.insert_targets_unknown_named_slot",
    &InvalidTemplateSlotReason::InsertTargetsUnknownPositionalSlot => "invalid_template_slot.insert_targets_unknown_positional_slot",
    &InvalidTemplateSlotReason::SlotDefinitionOutsideTemplateBody => "invalid_template_slot.slot_definition_outside_template_body",
    &InvalidTemplateSlotReason::ArgumentTypeMismatch => "invalid_template_slot.argument_type_mismatch",
    &InvalidTemplateSlotReason::TextCollectionArgumentMismatch => "invalid_template_slot.text_collection_argument_mismatch",
    &InvalidTemplateSlotReason::ConflictingReceivingTypes => "invalid_template_slot.conflicting_receiving_types",
    &InvalidTemplateSlotReason::ConflictingSlotModes => "invalid_template_slot.conflicting_slot_modes",
    &InvalidTemplateSlotReason::DuplicateValueDefault => "invalid_template_slot.duplicate_value_default",
    &InvalidTemplateSlotReason::MissingValue => "invalid_template_slot.missing_value",
    &InvalidTemplateSlotReason::DuplicateValue => "invalid_template_slot.duplicate_value",
    &InvalidTemplateSlotReason::ValueBodyNotOneExpression => "invalid_template_slot.value_body_not_one_expression",
    &InvalidTemplateSlotReason::ControlledValue => "invalid_template_slot.controlled_value",
    &InvalidTemplateSlotReason::OptionalBodyReadsSlot => "invalid_template_slot.optional_body_reads_slot",
    &InvalidTemplateSlotReason::ValueNeedsWholeArgument => "invalid_template_slot.value_needs_whole_argument",
    &InvalidTemplateSlotReason::ImportedInsertNonTextOperand => "invalid_template_slot.imported_insert_non_text_operand",
    &InvalidTemplateSlotReason::ReceiverOutputMismatch => "invalid_template_slot.receiver_output_mismatch",
    },

    CompileTimeEvaluationErrorReason => {
    &CompileTimeEvaluationErrorReason::IntegerOverflow => "compile_time_evaluation_error.integer_overflow",
    &CompileTimeEvaluationErrorReason::FloatOverflow => "compile_time_evaluation_error.float_overflow",
    &CompileTimeEvaluationErrorReason::DivideByZero => "compile_time_evaluation_error.divide_by_zero",
    &CompileTimeEvaluationErrorReason::InvalidExponent => "compile_time_evaluation_error.invalid_exponent",
    &CompileTimeEvaluationErrorReason::InvalidOperatorForType => "compile_time_evaluation_error.invalid_operator_for_type",
    &CompileTimeEvaluationErrorReason::ConstantSelfReference => "compile_time_evaluation_error.constant_self_reference",
    &CompileTimeEvaluationErrorReason::ConstantNotVisible => "compile_time_evaluation_error.constant_not_visible",
    &CompileTimeEvaluationErrorReason::NonConstantReferenceInConstant => "compile_time_evaluation_error.non_constant_reference_in_constant",
    &CompileTimeEvaluationErrorReason::ConstCallRequiresConstantArguments => "compile_time_evaluation_error.const_call_requires_constant_arguments",
    &CompileTimeEvaluationErrorReason::ConstFunctionRuntimeOperation => "compile_time_evaluation_error.const_function_runtime_operation",
    &CompileTimeEvaluationErrorReason::ConstFunctionExecutionUnsupported => "compile_time_evaluation_error.const_function_execution_unsupported",
    &CompileTimeEvaluationErrorReason::ConstWorkLimitExceeded => "compile_time_evaluation_error.const_work_limit_exceeded",
    &CompileTimeEvaluationErrorReason::ConstMemoryLimitExceeded => "compile_time_evaluation_error.const_memory_limit_exceeded",
    &CompileTimeEvaluationErrorReason::ConstHardSafetyLimitExceeded => "compile_time_evaluation_error.const_hard_safety_limit_exceeded",
    &CompileTimeEvaluationErrorReason::ConstAssertionFailed => "compile_time_evaluation_error.const_assertion_failed",
    &CompileTimeEvaluationErrorReason::SameFileForwardConstantReference => "compile_time_evaluation_error.same_file_forward_constant_reference",
    &CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable => "compile_time_evaluation_error.constant_initializer_not_foldable",
    &CompileTimeEvaluationErrorReason::ExternalNonScalarConstantInConstantContext => "compile_time_evaluation_error.external_non_scalar_constant_in_constant_context",
    &CompileTimeEvaluationErrorReason::NonCompileTimeFieldInConstantContext => "compile_time_evaluation_error.non_compile_time_field_in_constant_context",
    &CompileTimeEvaluationErrorReason::NoneLiteralRequiresOptionalTypeContext => "compile_time_evaluation_error.none_literal_requires_optional_type_context",
    &CompileTimeEvaluationErrorReason::ExternalTypeConstructionNotSupported => "compile_time_evaluation_error.external_type_construction_not_supported",
    &CompileTimeEvaluationErrorReason::StructFieldDefaultNotFoldable => "compile_time_evaluation_error.struct_field_default_not_foldable",
    &CompileTimeEvaluationErrorReason::StructuralStringRequiresFinalText => "compile_time_evaluation_error.structural_string_requires_final_text",
    &CompileTimeEvaluationErrorReason::EvaluationOutputBoundExceeded => "compile_time_evaluation_error.evaluation_output_bound_exceeded",
    &CompileTimeEvaluationErrorReason::DecExponentIntegerOverflow => "compile_time_evaluation_error.dec_exponent_integer_overflow",
    },


    IncompatibleChoiceComparisonReason => {
        @delegate(reason => IncompatibleChoiceComparisonCode::split(reason).0.stable_reason_key());
    },

    IncompatibleChoiceComparisonCode => {
    &IncompatibleChoiceComparisonCode::DifferentChoiceTypes => "incompatible_choice_comparison.different_choice_types",
    &IncompatibleChoiceComparisonCode::ChoiceWithNonChoice => "incompatible_choice_comparison.choice_with_non_choice",
    &IncompatibleChoiceComparisonCode::PayloadEqualityNotSupported => "incompatible_choice_comparison.payload_equality_not_supported",
    &IncompatibleChoiceComparisonCode::PrivateStorageEqualityNotSupported => "incompatible_choice_comparison.private_storage_equality_not_supported",
    },


    InvalidCallShapeReason => {
        @delegate(reason => InvalidCallShapeCode::of(reason).stable_reason_key());
    },
    InvalidCallShapeCode => {
        &InvalidCallShapeCode::MissingArgument => "invalid_call_shape.missing_argument",
        &InvalidCallShapeCode::ExtraPositionalArgument => "invalid_call_shape.extra_positional_argument",
        &InvalidCallShapeCode::DuplicateArgument => "invalid_call_shape.duplicate_argument",
        &InvalidCallShapeCode::NamedArgumentNotFound => "invalid_call_shape.named_argument_not_found",
        &InvalidCallShapeCode::PositionalAfterNamed => "invalid_call_shape.positional_after_named",
        &InvalidCallShapeCode::NamedArgumentsNotSupported => "invalid_call_shape.named_arguments_not_supported",
        &InvalidCallShapeCode::MutableAccessRequired => "invalid_call_shape.mutable_access_required",
        &InvalidCallShapeCode::MutableAccessNotAllowed => "invalid_call_shape.mutable_access_not_allowed",
        &InvalidCallShapeCode::MutableAccessOnNonPlace => "invalid_call_shape.mutable_access_on_non_place",
        &InvalidCallShapeCode::MutableAccessOnImmutablePlace => "invalid_call_shape.mutable_access_on_immutable_place",
        &InvalidCallShapeCode::ImmutablePlaceMutableAccessRequired => "invalid_call_shape.immutable_place_mutable_access_required",
        &InvalidCallShapeCode::NeverCallUsedAsValue => "invalid_call_shape.never_call_used_as_value",
        &InvalidCallShapeCode::NeverCallHandled => "invalid_call_shape.never_call_handled",
    },

    InvalidReturnShapeReason => {
        @delegate(reason => InvalidReturnShapeCode::of(reason).stable_reason_key());
    },
    InvalidReturnShapeCode => {
        &InvalidReturnShapeCode::BareReturnWithExpectedValues => "invalid_return_shape.bare_return_with_expected_values",
        &InvalidReturnShapeCode::ReturnValuesWithBareSignature => "invalid_return_shape.return_values_with_bare_signature",
        &InvalidReturnShapeCode::TooManyReturnValues => "invalid_return_shape.too_many_return_values",
        &InvalidReturnShapeCode::TooFewReturnValues => "invalid_return_shape.too_few_return_values",
        &InvalidReturnShapeCode::MissingReturnBangValue => "invalid_return_shape.missing_return_bang_value",
        &InvalidReturnShapeCode::FunctionMayFallThrough => "invalid_return_shape.function_may_fall_through",
        &InvalidReturnShapeCode::NeverBodyMayCompleteNormally => "invalid_return_shape.never_body_may_complete_normally",
        &InvalidReturnShapeCode::NeverBodyReturnsToCaller => "invalid_return_shape.never_body_returns_to_caller",
        &InvalidReturnShapeCode::UnannotatedFunctionAlwaysDiverges => "invalid_return_shape.unannotated_function_always_diverges",
        &InvalidReturnShapeCode::NeverProofDependsOnCycle => "invalid_return_shape.never_proof_depends_on_cycle",
    },

    DeferredFeatureReason => {
        @delegate(reason => DeferredFeatureCode::of(reason).stable_reason_key());
    },
    DeferredFeatureCode => {
        &DeferredFeatureCode::NamedFeature => "deferred_feature.named_feature",
        &DeferredFeatureCode::CaptureTaggedPattern => "deferred_feature.capture_tagged_pattern",
        &DeferredFeatureCode::NegatedMatchPattern => "deferred_feature.negated_match_pattern",
        &DeferredFeatureCode::NestedPayloadPattern => "deferred_feature.nested_payload_pattern",
        &DeferredFeatureCode::GenericReceiverMethod => "deferred_feature.generic_receiver_method",
        &DeferredFeatureCode::DeclaredRegion => "deferred_feature.declared_region",
        &DeferredFeatureCode::CallbackSlot => "deferred_feature.callback_slot",
        &DeferredFeatureCode::Channels => "deferred_feature.channels",
    },

    InvalidHtmlSlotContributionReason => {
    &InvalidHtmlSlotContributionReason::MissingResource => "invalid_html_slot_contribution.missing_resource",
    &InvalidHtmlSlotContributionReason::NotAStaticResource => "invalid_html_slot_contribution.not_a_static_resource",
    &InvalidHtmlSlotContributionReason::MultipleResources => "invalid_html_slot_contribution.multiple_resources",
    &InvalidHtmlSlotContributionReason::SiteRoot => "invalid_html_slot_contribution.site_root",
    &InvalidHtmlSlotContributionReason::NonCssResource => "invalid_html_slot_contribution.non_css_resource",
    &InvalidHtmlSlotContributionReason::NeedsDirectoryBuild => "invalid_html_slot_contribution.needs_directory_build",
    &InvalidHtmlSlotContributionReason::UnresolvedRoutePath => "invalid_html_slot_contribution.unresolved_route_path",
    &InvalidHtmlSlotContributionReason::InvalidRoutePath => "invalid_html_slot_contribution.invalid_route_path",
    &InvalidHtmlSlotContributionReason::RouteFileWithoutExtension => "invalid_html_slot_contribution.route_file_without_extension",
    },

    GeneratedLinkReason => {
    &GeneratedLinkReason::InvalidKey => "generated_link.invalid_key",
    &GeneratedLinkReason::InvalidFamily => "generated_link.invalid_family",
    &GeneratedLinkReason::NeedsProjectModule => "generated_link.needs_project_module",
    &GeneratedLinkReason::RuntimeKey => "generated_link.runtime_key",
    &GeneratedLinkReason::NoSite => "generated_link.no_site",
    &GeneratedLinkReason::MissingFamily => "generated_link.missing_family",
    &GeneratedLinkReason::MissingKey => "generated_link.missing_key",
    &GeneratedLinkReason::AuthoredPage => "generated_link.authored_page",
    &GeneratedLinkReason::CaseMismatch => "generated_link.case_mismatch",
    },

    InvalidLoopOperandReason => {
    &InvalidLoopOperandReason::BoundNotNumeric => "invalid_loop_operand.bound_not_numeric",
    &InvalidLoopOperandReason::BoundIncompatibleDomain => "invalid_loop_operand.bound_incompatible_domain",
    &InvalidLoopOperandReason::StepNotSignedInteger => "invalid_loop_operand.step_not_signed_integer",
    &InvalidLoopOperandReason::StepNotConvertibleToFloatCounter => "invalid_loop_operand.step_not_convertible_to_float_counter",
    },

    InvalidExpressionReason => {
    &InvalidExpressionReason::ExpectedOperatorBeforeExpression => "invalid_expression.expected_operator_before_expression",
    &InvalidExpressionReason::UnresolvedStackShape => "invalid_expression.unresolved_stack_shape",
    &InvalidExpressionReason::MothFileHasNoValue => "invalid_expression.moth_file_has_no_value",
    &InvalidExpressionReason::ExtensionlessFileValue => "invalid_expression.extensionless_file_value",
    &InvalidExpressionReason::AnonymousRecordFieldNotNamed => "invalid_expression.anonymous_record_field_not_named",
    &InvalidExpressionReason::NotAfterOperand => "invalid_expression.not_after_operand",
    &InvalidExpressionReason::MisplacedSpread => "invalid_expression.misplaced_spread",
    &InvalidExpressionReason::SpreadTypo => "invalid_expression.spread_typo",
    &InvalidExpressionReason::MissingSpreadOperand => "invalid_expression.missing_spread_operand",
    &InvalidExpressionReason::FromOutsideTemplateHead => "invalid_expression.from_outside_template_head",
    &InvalidExpressionReason::InOutsideTemplateHead => "invalid_expression.in_outside_template_head",
    },

    InvalidStandaloneStatementReason => {
    &InvalidStandaloneStatementReason::FieldRead => "invalid_standalone_statement.field_read",
    &InvalidStandaloneStatementReason::Expression => "invalid_standalone_statement.expression",
    &InvalidStandaloneStatementReason::Comparison => "invalid_standalone_statement.comparison",
    &InvalidStandaloneStatementReason::StandaloneTemplate => "invalid_standalone_statement.standalone_template",
    },

    InvalidMatchArmReason => {
    &InvalidMatchArmReason::ExpectedArmColon => "invalid_match_arm.expected_arm_colon",
    &InvalidMatchArmReason::MixedCaseAndWhen => "invalid_match_arm.mixed_case_and_when",
    &InvalidMatchArmReason::CaseInBinaryIf => "invalid_match_arm.case_in_binary_if",
    &InvalidMatchArmReason::ArmAfterElse => "invalid_match_arm.arm_after_else",
    &InvalidMatchArmReason::ArmMustStartNewLine => "invalid_match_arm.arm_must_start_new_line",
    &InvalidMatchArmReason::ExpectedArmHeader => "invalid_match_arm.expected_arm_header",
    &InvalidMatchArmReason::MissingBody => "invalid_match_arm.missing_body",
    &InvalidMatchArmReason::ExpressionBodyInStatementMatch => "invalid_match_arm.expression_body_in_statement_match",
    },
    InvalidLoopHeaderReason => {
        @delegate(reason => InvalidLoopHeaderCode::of(reason).stable_reason_key());
    },
    InvalidLoopHeaderCode => {
    &InvalidLoopHeaderCode::MissingOpeningBrace => "invalid_loop_header.missing_opening_brace",
    &InvalidLoopHeaderCode::RemovedInclusiveRangeMarker => "invalid_loop_header.removed_inclusive_range_marker",
    &InvalidLoopHeaderCode::MissingClosingPipe => "invalid_loop_header.missing_closing_pipe",
    &InvalidLoopHeaderCode::MalformedBindingPipes => "invalid_loop_header.malformed_binding_pipes",
    &InvalidLoopHeaderCode::UnexpectedAfterBindings => "invalid_loop_header.unexpected_after_bindings",
    &InvalidLoopHeaderCode::MissingSourceBeforeBindings => "invalid_loop_header.missing_source_before_bindings",
    &InvalidLoopHeaderCode::EmptyBindingList => "invalid_loop_header.empty_binding_list",
    &InvalidLoopHeaderCode::ThisBinding => "invalid_loop_header.this_binding",
    &InvalidLoopHeaderCode::BindingMustBeSymbol => "invalid_loop_header.binding_must_be_symbol",
    &InvalidLoopHeaderCode::MissingBindingComma => "invalid_loop_header.missing_binding_comma",
    &InvalidLoopHeaderCode::TrailingBindingComma => "invalid_loop_header.trailing_binding_comma",
    &InvalidLoopHeaderCode::BareSingleBinding => "invalid_loop_header.bare_single_binding",
    &InvalidLoopHeaderCode::BareDualBinding => "invalid_loop_header.bare_dual_binding",
    &InvalidLoopHeaderCode::TooManyBindings => "invalid_loop_header.too_many_bindings",
    &InvalidLoopHeaderCode::DuplicateBindingName => "invalid_loop_header.duplicate_binding_name",
    &InvalidLoopHeaderCode::CollectionSourceNotCollection => "invalid_loop_header.collection_source_not_collection",
    &InvalidLoopHeaderCode::MissingRangeSeparator => "invalid_loop_header.missing_range_separator",
    &InvalidLoopHeaderCode::MissingRangeEndBound => "invalid_loop_header.missing_range_end_bound",
    &InvalidLoopHeaderCode::MissingRangeStep => "invalid_loop_header.missing_range_step",
    &InvalidLoopHeaderCode::FloatRangeMissingStep => "invalid_loop_header.float_range_missing_step",
    &InvalidLoopHeaderCode::ZeroLoopStep => "invalid_loop_header.zero_loop_step",
    &InvalidLoopHeaderCode::MissingCollectionStep => "invalid_loop_header.missing_collection_step",
    &InvalidLoopHeaderCode::RepeatedLoopStep => "invalid_loop_header.repeated_loop_step",
    &InvalidLoopHeaderCode::StepOnConditionalLoop => "invalid_loop_header.step_on_conditional_loop",
    &InvalidLoopHeaderCode::MisplacedLoopStep => "invalid_loop_header.misplaced_loop_step",
    &InvalidLoopHeaderCode::BindingsOnConditionalLoop => "invalid_loop_header.bindings_on_conditional_loop",
    &InvalidLoopHeaderCode::ExpectedHeaderExpression => "invalid_loop_header.expected_header_expression",
    },

    InvalidStatementPositionReason => {
    &InvalidStatementPositionReason::UnexpectedComma => "invalid_statement_position.unexpected_comma",
    &InvalidStatementPositionReason::UnexpectedCloseParenthesis => "invalid_statement_position.unexpected_close_parenthesis",
    &InvalidStatementPositionReason::UnexpectedCloseCurly => "invalid_statement_position.unexpected_close_curly",
    &InvalidStatementPositionReason::UnexpectedPipe => "invalid_statement_position.unexpected_pipe",
    &InvalidStatementPositionReason::UnexpectedArrow => "invalid_statement_position.unexpected_arrow",
    &InvalidStatementPositionReason::UnexpectedWildcard => "invalid_statement_position.unexpected_wildcard",
    &InvalidStatementPositionReason::UnexpectedOf => "invalid_statement_position.unexpected_of",
    &InvalidStatementPositionReason::UnexpectedScopeCloseInExpression => "invalid_statement_position.unexpected_scope_close_in_expression",
    &InvalidStatementPositionReason::UnexpectedScopeCloseInTemplate => "invalid_statement_position.unexpected_scope_close_in_template",
    &InvalidStatementPositionReason::UnexpectedScopeCloseInBody => "invalid_statement_position.unexpected_scope_close_in_body",
    &InvalidStatementPositionReason::UnexpectedScopeCloseAtTopLevel => "invalid_statement_position.unexpected_scope_close_at_top_level",
    &InvalidStatementPositionReason::ContentAfterRootFragment => "invalid_statement_position.content_after_root_fragment",
    &InvalidStatementPositionReason::FromOutsideTemplateHead => "invalid_statement_position.from_outside_template_head",
    &InvalidStatementPositionReason::InOutsideTemplateHead => "invalid_statement_position.in_outside_template_head",
    },

    CommonSyntaxMistakeReason => {
        @delegate(reason => CommonSyntaxMistakeCode::of(reason).stable_reason_key());
    },
    CommonSyntaxMistakeCode => {
    &CommonSyntaxMistakeCode::EqualityOperator => "common_syntax_mistake.equality_operator",
    &CommonSyntaxMistakeCode::InequalityOperator => "common_syntax_mistake.inequality_operator",
    &CommonSyntaxMistakeCode::LogicalAndOperator => "common_syntax_mistake.logical_and_operator",
    &CommonSyntaxMistakeCode::LogicalOrOperator => "common_syntax_mistake.logical_or_operator",
    &CommonSyntaxMistakeCode::BooleanBangNegation => "common_syntax_mistake.boolean_bang_negation",
    &CommonSyntaxMistakeCode::ExpressionAssignment => "common_syntax_mistake.expression_assignment",
    &CommonSyntaxMistakeCode::RustBorrowPrefix => "common_syntax_mistake.rust_borrow_prefix",
    &CommonSyntaxMistakeCode::InvalidAsOperator => "common_syntax_mistake.invalid_as_operator",
    &CommonSyntaxMistakeCode::StatementLineComment => "common_syntax_mistake.statement_line_comment",
    &CommonSyntaxMistakeCode::FunctionKeyword => "common_syntax_mistake.function_keyword",
    &CommonSyntaxMistakeCode::LetOrVarKeyword => "common_syntax_mistake.let_or_var_keyword",
    &CommonSyntaxMistakeCode::ConstKeyword => "common_syntax_mistake.const_keyword",
    &CommonSyntaxMistakeCode::MatchKeyword => "common_syntax_mistake.match_keyword",
    &CommonSyntaxMistakeCode::StructKeyword => "common_syntax_mistake.struct_keyword",
    &CommonSyntaxMistakeCode::SignatureAsKeyword => "common_syntax_mistake.signature_as_keyword",
    &CommonSyntaxMistakeCode::InvalidCompileTimeBindingSpacing => "common_syntax_mistake.invalid_compile_time_binding_spacing",
    &CommonSyntaxMistakeCode::InvalidMutableBindingSpacing => "common_syntax_mistake.invalid_mutable_binding_spacing",
    &CommonSyntaxMistakeCode::InvalidSymbolicSpacing => "common_syntax_mistake.invalid_symbolic_spacing",
    &CommonSyntaxMistakeCode::InvalidChoiceVariantSpacing => "common_syntax_mistake.invalid_choice_variant_spacing",
    &CommonSyntaxMistakeCode::InvalidUnaryNegationSpacing => "common_syntax_mistake.invalid_unary_negation_spacing",
    &CommonSyntaxMistakeCode::UnsupportedUnaryPlus => "common_syntax_mistake.unsupported_unary_plus",
    &CommonSyntaxMistakeCode::MapEqualsSeparator => "common_syntax_mistake.map_equals_separator",
    },

    InvalidGenericInstantiationReason => {
        @delegate(reason => InvalidGenericInstantiationCode::of(reason).stable_reason_key());
    },
    InvalidGenericInstantiationCode => {
        &InvalidGenericInstantiationCode::WrongArgumentCount => "invalid_generic_instantiation.wrong_argument_count",
        &InvalidGenericInstantiationCode::TypeDoesNotAcceptArguments => "invalid_generic_instantiation.type_does_not_accept_arguments",
        &InvalidGenericInstantiationCode::OptionTypeSyntaxNotSupported => "invalid_generic_instantiation.option_type_syntax_not_supported",
        &InvalidGenericInstantiationCode::ResultTypeSyntaxNotSupported => "invalid_generic_instantiation.result_type_syntax_not_supported",
        &InvalidGenericInstantiationCode::ExternalTypeArgumentsUnsupported => "invalid_generic_instantiation.external_type_arguments_unsupported",
        &InvalidGenericInstantiationCode::MissingTypeArguments => "invalid_generic_instantiation.missing_type_arguments",
        &InvalidGenericInstantiationCode::CannotInferArguments => "invalid_generic_instantiation.cannot_infer_arguments",
        &InvalidGenericInstantiationCode::CannotInferFunctionArguments => "invalid_generic_instantiation.cannot_infer_function_arguments",
        &InvalidGenericInstantiationCode::ConflictingInference => "invalid_generic_instantiation.conflicting_inference",
        &InvalidGenericInstantiationCode::MissingTraitEvidence => "invalid_generic_instantiation.missing_trait_evidence",
        &InvalidGenericInstantiationCode::MissingNominalTraitEvidence => "invalid_generic_instantiation.missing_nominal_trait_evidence",
        &InvalidGenericInstantiationCode::RecursiveFunctionInstantiation => "invalid_generic_instantiation.recursive_function_instantiation",
        &InvalidGenericInstantiationCode::ExplicitCallTypeArgumentsUnsupported => "invalid_generic_instantiation.explicit_call_type_arguments_unsupported",
        &InvalidGenericInstantiationCode::GenericFunctionValueDeferred => "invalid_generic_instantiation.generic_function_value_deferred",
    },

    TypeUsedAsValueReason => {
        &TypeUsedAsValueReason::BareTypeName => "type_used_as_value.bare_type_name",
        &TypeUsedAsValueReason::GenericStructApplication => "type_used_as_value.generic_struct_application",
        &TypeUsedAsValueReason::GenericChoiceApplication => "type_used_as_value.generic_choice_application",
    },

    ProjectContextEscapeReason => {
        &ProjectContextEscapeReason::ExportedDeclaration => "project_context_escape.exported_declaration",
        &ProjectContextEscapeReason::ReachableExecutable => "project_context_escape.reachable_executable",
    },

    InvalidConstraintUseReason => {
        &InvalidConstraintUseReason::NameExpected => "invalid_constraint_use.name_expected",
        &InvalidConstraintUseReason::UnknownConstraint => "invalid_constraint_use.unknown_constraint",
        &InvalidConstraintUseReason::Duplicate => "invalid_constraint_use.duplicate",
        &InvalidConstraintUseReason::AfterParameters => "invalid_constraint_use.after_parameters",
        &InvalidConstraintUseReason::NotOnOwnLine => "invalid_constraint_use.not_on_own_line",
        &InvalidConstraintUseReason::Dangling => "invalid_constraint_use.dangling",
        &InvalidConstraintUseReason::WrongTarget => "invalid_constraint_use.wrong_target",
        &InvalidConstraintUseReason::BelongsInHead => "invalid_constraint_use.belongs_in_head",
        &InvalidConstraintUseReason::CompileTimeTarget => "invalid_constraint_use.compile_time_target",
        &InvalidConstraintUseReason::SuspensionOnStatement => "invalid_constraint_use.suspension_on_statement",
        &InvalidConstraintUseReason::NameUsedAsType => "invalid_constraint_use.name_used_as_type",
        &InvalidConstraintUseReason::NameUsedAsValue => "invalid_constraint_use.name_used_as_value",
        &InvalidConstraintUseReason::NameUsedAsTrait => "invalid_constraint_use.name_used_as_trait",
        &InvalidConstraintUseReason::AfterRequirement => "invalid_constraint_use.after_requirement",
        &InvalidConstraintUseReason::TraitWithoutRequirement => "invalid_constraint_use.trait_without_requirement",
        &InvalidConstraintUseReason::TraitField => "invalid_constraint_use.trait_field",
    },

    InvalidDocumentationReason => {
        &InvalidDocumentationReason::NoTarget => "invalid_documentation.no_target",
        &InvalidDocumentationReason::UnsuitableTarget => "invalid_documentation.unsuitable_target",
        &InvalidDocumentationReason::Repeated => "invalid_documentation.repeated",
        &InvalidDocumentationReason::RepeatedForFile => "invalid_documentation.repeated_for_file",
        &InvalidDocumentationReason::CodeAfterCloser => "invalid_documentation.code_after_closer",
        &InvalidDocumentationReason::NotFinalText => "invalid_documentation.not_final_text",
    },

    InvalidSourceConstraintReason => {
        &InvalidSourceConstraintReason::FastOperation => "invalid_source_constraint.fast_operation",
        &InvalidSourceConstraintReason::FastRangeGuard => "invalid_source_constraint.fast_range_guard",
        &InvalidSourceConstraintReason::FastWriteBack => "invalid_source_constraint.fast_write_back",
        &InvalidSourceConstraintReason::UnknownFastEvidence => "invalid_source_constraint.unknown_fast_evidence",
        &InvalidSourceConstraintReason::UnavailableCalleeFastEvidence => "invalid_source_constraint.unavailable_callee_fast_evidence",
        &InvalidSourceConstraintReason::FastEvidenceBeyondWitnessBound => "invalid_source_constraint.fast_evidence_beyond_witness_bound",
        &InvalidSourceConstraintReason::FastEvidenceRecursiveCycle => "invalid_source_constraint.fast_evidence_recursive_cycle",
        &InvalidSourceConstraintReason::TrapOverflow => "invalid_source_constraint.trap_overflow",
        &InvalidSourceConstraintReason::TrapDivision => "invalid_source_constraint.trap_division",
        &InvalidSourceConstraintReason::TrapDivideByZero => "invalid_source_constraint.trap_divide_by_zero",
        &InvalidSourceConstraintReason::TrapExponent => "invalid_source_constraint.trap_exponent",
        &InvalidSourceConstraintReason::TrapFloatNonFinite => "invalid_source_constraint.trap_float_non_finite",
        &InvalidSourceConstraintReason::TrapFloatDivision => "invalid_source_constraint.trap_float_division",
        &InvalidSourceConstraintReason::TrapRangeGuard => "invalid_source_constraint.trap_range_guard",
        &InvalidSourceConstraintReason::TrapWriteBack => "invalid_source_constraint.trap_write_back",
        &InvalidSourceConstraintReason::TrapAssertion => "invalid_source_constraint.trap_assertion",
        &InvalidSourceConstraintReason::TrapFloatValidation => "invalid_source_constraint.trap_float_validation",
        &InvalidSourceConstraintReason::TrapConversion => "invalid_source_constraint.trap_conversion",
        &InvalidSourceConstraintReason::UnknownTrapEvidence => "invalid_source_constraint.unknown_trap_evidence",
        &InvalidSourceConstraintReason::UnavailableCalleeTrapEvidence => "invalid_source_constraint.unavailable_callee_trap_evidence",
        &InvalidSourceConstraintReason::TrapEvidenceBeyondWitnessBound => "invalid_source_constraint.trap_evidence_beyond_witness_bound",
        &InvalidSourceConstraintReason::TrapEvidenceRecursiveCycle => "invalid_source_constraint.trap_evidence_recursive_cycle",
        &InvalidSourceConstraintReason::EscapingError => "invalid_source_constraint.escaping_error",
        &InvalidSourceConstraintReason::UnknownSuspension => "invalid_source_constraint.unknown_suspension",
        &InvalidSourceConstraintReason::SuspendingCallee => "invalid_source_constraint.suspending_callee",
        &InvalidSourceConstraintReason::SuspensionBeyondWitnessBound => "invalid_source_constraint.suspension_beyond_witness_bound",
        &InvalidSourceConstraintReason::SuspensionRecursiveCycle => "invalid_source_constraint.suspension_recursive_cycle",
        &InvalidSourceConstraintReason::CallbackMayFail => "invalid_source_constraint.callback_may_fail",
        &InvalidSourceConstraintReason::CallbackMayUseFastMath => "invalid_source_constraint.callback_may_use_fast_math",
    },

    NumericFamilyDiagnosticCode => {
        &NumericFamilyDiagnosticCode::Mismatch => "numeric_family.mismatch",
        &NumericFamilyDiagnosticCode::UnsupportedOperator => "numeric_family.unsupported_operator",
        &NumericFamilyDiagnosticCode::VaryingResult => "numeric_family.varying_result",
        &NumericFamilyDiagnosticCode::InvalidLiteral => "numeric_family.invalid_literal",
    },
}
