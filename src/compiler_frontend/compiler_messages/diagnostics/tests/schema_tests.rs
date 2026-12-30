//! Schema rows: declared layouts, reserved flags, registry lookup and stable reason keys.
//!
//! WHAT: checks family layouts, registry lookup and stable keys shared by multi-bind codes and facts.
//! WHY: a layout or key drift would otherwise surface only at render time, far from the producer
//! that caused it.

use crate::compiler_frontend::compiler_messages::diagnostics::extras::ExtraDataKind;
use crate::compiler_frontend::compiler_messages::diagnostics::facts::{FactCodec, UnitCode};
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::{
    self, INVALID_MULTI_BIND, InvalidMultiBindCode,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::{
    COMPILE_TIME_EVALUATION_ERROR, NON_EXHAUSTIVE_MATCH, UNREACHABLE_MATCH_ARM,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    self, GenericNumericFact, GenericNumericShape, NUMERIC_FAMILY, NumericFamilyDiagnosticCode,
    NumericFamilyView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports::{
    self, ExternalJsBindingShape, INVALID_EXTERNAL_MODULE, INVALID_WAT_MODULE,
    InvalidExternalModuleCode, InvalidExternalModuleView, InvalidWatModuleCode,
    InvalidWatModuleView, MISSING_IMPORT_TARGET, MISSING_PACKAGE_SYMBOL, UNUSED_IMPORT,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::{
    self, InvalidDeclarationView, UNKNOWN_NAMESPACE_MEMBER, UNKNOWN_TYPE_NAME, UnknownValueNameView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    self, InvalidConfigView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    self, COMPILER_CAPACITY_EXCEEDED, EXPECTED_TOKEN, INVALID_SCOPE_LAYOUT, InvalidScopeLayoutView,
    UNCLOSED_SOURCE_SCOPE, UnclosedSourceScopeView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::{
    self, INVALID_CONST_ACCESS, InvalidConstAccessView, TYPE_MISMATCH, USE_OF_UNINITIALIZED_LOCAL,
    UnsupportedBackendFeatureView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::reason_keys::StableReasonKey;
use crate::compiler_frontend::compiler_messages::diagnostics::reason_keys::stable_reason_keys_for_tests;
use crate::compiler_frontend::compiler_messages::diagnostics::record::DiagnosticCode;
use crate::compiler_frontend::compiler_messages::diagnostics::registry::family_for_code;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::{
    compact_bag_for_test, exact_span_in_source,
};
use crate::compiler_frontend::compiler_messages::is_well_formed_reason_key;
use crate::compiler_frontend::compiler_messages::render::{
    DiagnosticRenderContext, terminal, terse,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticOperator, DiagnosticSeverity, ExternalJsAnnotationDirective,
    ExternalJsDeclarationKind, InvalidCollectionTypeReason, InvalidConfigReason,
    InvalidConstAccessReason, InvalidDeclarationReason, InvalidExternalModuleReason,
    InvalidMapTypeReason, InvalidMultiBindReason, InvalidOutputFolderReason,
    InvalidScopeLayoutReason, InvalidTypeAnnotationReason, NonExhaustiveMatchReason,
    SourceScopeConstruct, TypeAnnotationContext, UnsupportedBackendFeatureReason,
};
use crate::compiler_frontend::datatypes::display::{TypeDisplayShape, TypeDisplayView};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::numeric_operators::GenericNumericError;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceId};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use std::collections::HashSet;

#[test]
fn numeric_family_family_codes_and_packed_scalar_bounds_hold() {
    assert_eq!(NUMERIC_FAMILY.word_count(), 4);
    assert_eq!(NUMERIC_FAMILY.pending_mask(), 0b1100);
    assert_eq!(NUMERIC_FAMILY.descriptor().code, "MOTH-RULE-0099");
    assert!(family_for_code(DiagnosticCode::new(3099)).is_some());

    let families = [
        NumericFamily::Numeric,
        NumericFamily::Integer,
        NumericFamily::SignedInteger,
        NumericFamily::Float,
        NumericFamily::Dec,
        NumericFamily::Int16Plus,
        NumericFamily::Int32Plus,
        NumericFamily::Float32Plus,
    ];
    for family in families {
        let code = family.code();
        assert!((1..0x100).contains(&code));
        assert_eq!(NumericFamily::from_code(code), Some(family));
    }
    assert_eq!(NumericFamily::from_code(0), None);
    assert_eq!(NumericFamily::from_code(99), None);

    // Two packed 16-bit scalar slots must cover every NumericScalar code with zero left for absence.
    let scalars = [
        NumericScalar::Fixed(FixedScalar::I8),
        NumericScalar::Fixed(FixedScalar::F64),
        NumericScalar::Number(NumberScale::ZERO),
        NumericScalar::Number(NumberScale::new(NumberScale::MAX).expect("Dec256 scale is valid")),
    ];
    for scalar in scalars {
        let code = scalar.code();
        assert!(code > 0 && code < 0x10000);
        assert_eq!(NumericScalar::from_code(code), Some(scalar));
    }
    assert_eq!(NumericScalar::from_code(0), None);
}

#[test]
fn numeric_family_codec_rejects_incomplete_or_unknown_words() {
    let add_code = DiagnosticOperator::Add.code();
    let integer_code = NumericFamily::Integer.code();
    let i8_code = NumericScalar::Fixed(FixedScalar::I8).code();

    // VaryingResult requires a second non-zero result scalar in word 1.
    let missing_second_result = [
        NumericFamilyDiagnosticCode::VaryingResult.code() | (add_code << 8) | (integer_code << 16),
        i8_code,
        1,
        0,
    ];
    assert_eq!(GenericNumericFact::decode(&missing_second_result), None);

    // InvalidLiteral requires a present witness scalar; code zero is reserved for mismatch absence.
    let literal_without_witness = [
        NumericFamilyDiagnosticCode::InvalidLiteral.code() | (integer_code << 8),
        0,
        0,
        0,
    ];
    assert_eq!(GenericNumericFact::decode(&literal_without_witness), None);

    let unknown_tag = [99, 0, 1, 0];
    assert_eq!(GenericNumericFact::decode(&unknown_tag), None);

    let unknown_family = [
        NumericFamilyDiagnosticCode::Mismatch.code() | (99 << 8),
        0,
        1,
        0,
    ];
    assert_eq!(GenericNumericFact::decode(&unknown_family), None);
}

#[test]
fn numeric_family_drafts_keep_typed_facts_and_four_reason_keys() {
    let keys = [
        NumericFamilyDiagnosticCode::Mismatch,
        NumericFamilyDiagnosticCode::UnsupportedOperator,
        NumericFamilyDiagnosticCode::VaryingResult,
        NumericFamilyDiagnosticCode::InvalidLiteral,
    ]
    .map(|code| code.stable_reason_key());
    assert_eq!(
        keys,
        [
            "numeric_family.mismatch",
            "numeric_family.unsupported_operator",
            "numeric_family.varying_result",
            "numeric_family.invalid_literal",
        ]
    );

    let mut string_table = StringTable::new();
    let parameter_a_name = string_table.intern("A");
    let parameter_b_name = string_table.intern("B");
    let literal_text = string_table.intern("128");
    let mut type_environment = TypeEnvironment::new();
    let parameter_a = type_environment.register_synthetic_generic_parameter(parameter_a_name);
    let parameter_b = type_environment.register_synthetic_generic_parameter(parameter_b_name);
    let i32_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let i32_scalar = NumericScalar::Fixed(FixedScalar::I32);
    let u8_scalar = NumericScalar::Fixed(FixedScalar::U8);
    let i8_scalar = NumericScalar::Fixed(FixedScalar::I8);
    let i16_scalar = NumericScalar::Fixed(FixedScalar::I16);

    let drafts = [
        generics_traits_api::numeric_family_mismatch(
            NumericFamily::Float,
            parameter_a,
            Some(i32_scalar),
            None,
        ),
        generics_traits_api::numeric_family_mismatch(NumericFamily::Float, i32_type, None, None),
        generics_traits_api::generic_numeric_operator(
            DiagnosticOperator::Subtract,
            parameter_a,
            None,
            NumericFamily::Numeric,
            GenericNumericError::Unsupported {
                left: u8_scalar,
                right: None,
            },
            None,
        ),
        generics_traits_api::generic_numeric_operator(
            DiagnosticOperator::Add,
            parameter_a,
            Some(parameter_b),
            NumericFamily::SignedInteger,
            GenericNumericError::VaryingResult {
                left: [i8_scalar, i16_scalar, i16_scalar],
                right: [i32_scalar, i8_scalar, i32_scalar],
                alternate: None,
            },
            None,
        ),
        generics_traits_api::generic_numeric_literal(
            literal_text,
            NumericFamily::Integer,
            i8_scalar,
            None,
        ),
    ];
    let compact = compact_bag_for_test(
        DiagnosticBag::from_diagnostics(drafts.into()),
        Some(&type_environment),
    );
    assert_eq!(compact.len(), 5);

    let mut views = compact.views();
    let first = views.next().expect("first draft compacts");
    assert_eq!(first.descriptor().code, "MOTH-RULE-0099");
    assert_eq!(first.reason_key(), Some(keys[0]));
    let GenericNumericShape::FamilyMismatch {
        required,
        actual,
        witness,
    } = first
        .family_view::<NumericFamilyView>()
        .expect("row decodes")
        .shape
    else {
        panic!("first draft must decode as FamilyMismatch");
    };
    assert_eq!(required, NumericFamily::Float);
    assert_eq!(witness, Some(i32_scalar));
    assert!(first.types().is_generic_parameter(actual));

    let second = views.next().expect("second draft compacts");
    assert_eq!(second.reason_key(), Some(keys[0]));
    let GenericNumericShape::FamilyMismatch {
        actual: concrete_actual,
        witness: concrete_witness,
        ..
    } = second
        .family_view::<NumericFamilyView>()
        .expect("row decodes")
        .shape
    else {
        panic!("second draft must decode as FamilyMismatch");
    };
    assert_eq!(concrete_witness, None);
    assert_eq!(
        second.types().shape(concrete_actual),
        TypeDisplayShape::FixedScalar(FixedScalar::I32)
    );

    let third = views.next().expect("third draft compacts");
    assert_eq!(third.reason_key(), Some(keys[1]));
    let GenericNumericShape::UnsupportedOperator {
        operator,
        left: unary_left,
        right: unary_right,
        family,
        left_witness,
        right_witness,
    } = third
        .family_view::<NumericFamilyView>()
        .expect("row decodes")
        .shape
    else {
        panic!("third draft must decode as UnsupportedOperator");
    };
    assert_eq!(operator, DiagnosticOperator::Subtract);
    assert_eq!(family, NumericFamily::Numeric);
    assert_eq!(unary_right, None);
    assert_eq!(left_witness, u8_scalar);
    assert_eq!(right_witness, None);
    assert!(third.types().is_generic_parameter(unary_left));

    let fourth = views.next().expect("fourth draft compacts");
    assert_eq!(fourth.reason_key(), Some(keys[2]));
    let GenericNumericShape::VaryingResult {
        operator,
        right: binary_right,
        family,
        first_result,
        second_result,
        ..
    } = fourth
        .family_view::<NumericFamilyView>()
        .expect("row decodes")
        .shape
    else {
        panic!("fourth draft must decode as VaryingResult");
    };
    assert_eq!(operator, DiagnosticOperator::Add);
    assert_eq!(family, NumericFamily::SignedInteger);
    assert_eq!(first_result, [i8_scalar, i16_scalar, i16_scalar]);
    assert_eq!(second_result, [i32_scalar, i8_scalar, i32_scalar]);
    assert!(binary_right.is_some());
    assert!(
        fourth
            .types()
            .is_generic_parameter(binary_right.expect("right type present"))
    );

    let fifth = views.next().expect("fifth draft compacts");
    assert_eq!(fifth.reason_key(), Some(keys[3]));
    let GenericNumericShape::InvalidLiteral {
        text,
        family,
        witness,
    } = fifth
        .family_view::<NumericFamilyView>()
        .expect("row decodes")
        .shape
    else {
        panic!("fifth draft must decode as InvalidLiteral");
    };
    assert_eq!(
        (text, family, witness),
        (literal_text, NumericFamily::Integer, i8_scalar)
    );
    assert!(views.next().is_none());
}

#[test]
fn family_layouts_declare_their_word_counts() {
    assert_eq!(EXPECTED_TOKEN.word_count(), 4);
    assert_eq!(EXPECTED_TOKEN.pending_mask(), 0);
    assert_eq!(TYPE_MISMATCH.word_count(), 3);
    assert_eq!(TYPE_MISMATCH.pending_mask(), 0b11);
    assert_eq!(INVALID_MULTI_BIND.word_count(), 4);
    assert_eq!(INVALID_WAT_MODULE.word_count(), 3);
    assert_eq!(USE_OF_UNINITIALIZED_LOCAL.word_count(), 1);
    assert_eq!(INVALID_CONST_ACCESS.word_count(), 1);
    assert_eq!(COMPILER_CAPACITY_EXCEEDED.word_count(), 1);
    assert_eq!(UNREACHABLE_MATCH_ARM.word_count(), 0);
    assert_eq!(COMPILE_TIME_EVALUATION_ERROR.word_count(), 4);
}

#[test]
fn label_carrying_families_declare_their_extra_data_kind() {
    assert!(matches!(
        NON_EXHAUSTIVE_MATCH.extra,
        ExtraDataKind::StringIds
    ));
    assert!(matches!(UNKNOWN_TYPE_NAME.extra, ExtraDataKind::StringIds));
    assert!(matches!(
        UNKNOWN_NAMESPACE_MEMBER.extra,
        ExtraDataKind::StringIds
    ));
    assert!(matches!(
        MISSING_PACKAGE_SYMBOL.extra,
        ExtraDataKind::StringIds
    ));
    assert!(matches!(UNREACHABLE_MATCH_ARM.extra, ExtraDataKind::None));
}

#[test]
fn reserved_and_active_rows_are_flagged() {
    assert!(UNUSED_IMPORT.is_reserved());
    assert!(!MISSING_IMPORT_TARGET.is_reserved());
}

#[test]
fn registry_finds_sampled_family_codes_and_no_other() {
    for code in [
        1001, 1037, 2001, 3002, 3022, 3034, 3035, 3045, 3050, 4002, 4005, 5009, 5010,
    ] {
        assert!(
            family_for_code(DiagnosticCode::new(code)).is_some(),
            "family code {code} is registered"
        );
    }
    assert!(family_for_code(DiagnosticCode::new(9999)).is_none());
}

#[test]
fn multi_bind_codes_are_dense_unique_and_well_formed() {
    let mut keys = HashSet::new();
    for code in 1..=17 {
        let key = InvalidMultiBindCode::from_code(code)
            .expect("codes 1 to 17 are assigned")
            .stable_reason_key();
        assert!(is_well_formed_reason_key(key), "{key} is well formed");
        assert!(
            stable_reason_keys_for_tests().contains(&key),
            "{key} is in the shared key table"
        );
        keys.insert(key);
    }
    assert_eq!(keys.len(), 17);
    assert!(InvalidMultiBindCode::from_code(0).is_none());
    assert!(InvalidMultiBindCode::from_code(18).is_none());
}

#[test]
fn multi_bind_reason_keys_remain_stable() {
    let cases = [
        (
            InvalidMultiBindReason::ThisTargetReserved,
            "invalid_multi_bind.this_target_reserved",
        ),
        (
            InvalidMultiBindReason::ExpectedTargetName,
            "invalid_multi_bind.expected_target_name",
        ),
        (
            InvalidMultiBindReason::MissingTargetAfterComma,
            "invalid_multi_bind.missing_target_after_comma",
        ),
        (
            InvalidMultiBindReason::MissingAssignmentOperator,
            "invalid_multi_bind.missing_assignment_operator",
        ),
        (
            InvalidMultiBindReason::InvalidTokenAfterTarget,
            "invalid_multi_bind.invalid_token_after_target",
        ),
        (
            InvalidMultiBindReason::MissingRightHandExpression,
            "invalid_multi_bind.missing_right_hand_expression",
        ),
        (
            InvalidMultiBindReason::MultipleRightHandExpressions,
            "invalid_multi_bind.multiple_right_hand_expressions",
        ),
        (
            InvalidMultiBindReason::MutableTargetNeedsExplicitType,
            "invalid_multi_bind.mutable_target_needs_explicit_type",
        ),
        (
            InvalidMultiBindReason::CompileTimeMarkerOnTarget,
            "invalid_multi_bind.compile_time_marker_on_target",
        ),
        (
            InvalidMultiBindReason::DuplicateTarget,
            "invalid_multi_bind.duplicate_target",
        ),
        (
            InvalidMultiBindReason::UnsupportedRhs,
            "invalid_multi_bind.unsupported_rhs",
        ),
        (
            InvalidMultiBindReason::ExistingTargetMutableMarker,
            "invalid_multi_bind.existing_target_mutable_marker",
        ),
        (
            InvalidMultiBindReason::ExistingTargetImmutable,
            "invalid_multi_bind.existing_target_immutable",
        ),
        (
            InvalidMultiBindReason::ExistingTargetNeedsPrefix,
            "invalid_multi_bind.existing_target_needs_prefix",
        ),
        (
            InvalidMultiBindReason::UnknownPrefixedTarget,
            "invalid_multi_bind.unknown_prefixed_target",
        ),
        (
            InvalidMultiBindReason::ArityMismatch {
                expected: 2,
                found: 1,
            },
            "invalid_multi_bind.arity_mismatch",
        ),
        (
            InvalidMultiBindReason::RhsNotMultiValue,
            "invalid_multi_bind.rhs_not_multi_value",
        ),
    ];

    assert_eq!(cases.len(), 17, "one case per multi-bind reason");
    for (reason, expected_key) in &cases {
        assert_eq!(reason.stable_reason_key(), *expected_key);
        assert_eq!(
            InvalidMultiBindCode::of(reason).stable_reason_key(),
            *expected_key
        );
        let (expected, found) = match reason {
            InvalidMultiBindReason::ArityMismatch { expected, found } => (*expected, *found),
            _ => (0, 0),
        };
        assert_eq!(
            InvalidMultiBindCode::of(reason).to_reason(expected, found),
            *reason
        );
    }
}

#[test]
fn invalid_external_module_reason_codec_and_key_are_stable() {
    let detail = StringId::from_index(7);
    let js_name = StringId::from_index(8);
    let cases = [
        (
            InvalidExternalModuleReason::ReceiverMethod { moth_name: detail },
            vec![detail],
            None,
        ),
        (
            InvalidExternalModuleReason::ParserDiagnostic {
                parser_detail: detail,
            },
            vec![detail],
            None,
        ),
        (
            InvalidExternalModuleReason::NonUtf8Source {
                utf8_detail: detail,
            },
            vec![detail],
            None,
        ),
        (
            InvalidExternalModuleReason::PathContainsPackageSeparator,
            Vec::new(),
            None,
        ),
        (
            InvalidExternalModuleReason::MissingExportKeyword {
                directive: ExternalJsAnnotationDirective::Sig,
                declaration: ExternalJsDeclarationKind::Function,
                moth_name: detail,
                js_name,
            },
            vec![detail, js_name],
            Some(ExternalJsBindingShape::SigFunction),
        ),
        (
            InvalidExternalModuleReason::MissingExportKeyword {
                directive: ExternalJsAnnotationDirective::Sig,
                declaration: ExternalJsDeclarationKind::BlockArrow,
                moth_name: detail,
                js_name,
            },
            vec![detail, js_name],
            Some(ExternalJsBindingShape::SigConstant),
        ),
        (
            InvalidExternalModuleReason::OrphanedAnnotation {
                directive: ExternalJsAnnotationDirective::Const,
                moth_name: detail,
            },
            vec![detail],
            Some(ExternalJsBindingShape::ConstOrphaned),
        ),
    ];

    assert_eq!(INVALID_EXTERNAL_MODULE.word_count(), 3);
    for (reason, expected_strings, expected_binding) in cases {
        let columns = InvalidExternalModuleCode::split(&reason);
        assert_eq!(columns.code, InvalidExternalModuleCode::of(&reason));
        assert_eq!(columns.strings, expected_strings);
        assert_eq!(columns.binding, expected_binding);
        assert_eq!(
            columns.code.to_reason(columns.binding, &columns.strings),
            Some(reason)
        );
    }

    let expected_key = "invalid_external_module.path_contains_package_separator";
    let path_reason = InvalidExternalModuleReason::PathContainsPackageSeparator;
    let path_code = InvalidExternalModuleCode::of(&path_reason);
    assert_eq!(path_reason.stable_reason_key(), expected_key);
    assert_eq!(path_code.stable_reason_key(), expected_key);
    assert_eq!(
        InvalidExternalModuleCode::ReceiverMethod.to_reason(None, &[]),
        None
    );
    assert_eq!(
        InvalidExternalModuleCode::PathContainsPackageSeparator.to_reason(None, &[detail]),
        None
    );
    assert_eq!(
        InvalidExternalModuleCode::MissingExportKeyword.to_reason(
            Some(ExternalJsBindingShape::SigOrphaned),
            &[detail, js_name],
        ),
        None
    );
    let compact = compact_bag_for_test(
        DiagnosticBag::from(imports::invalid_external_module(
            PathId::ROOT,
            path_reason,
            imports::InvalidExternalModuleSites::default(),
        )),
        None,
    );
    let view = compact
        .first()
        .expect("path-separator external-module draft compacts");
    assert_eq!(view.descriptor().code, "MOTH-IMPORT-0022");
    assert_eq!(view.reason_key(), Some(expected_key));
    let facts = view
        .family_view::<InvalidExternalModuleView>()
        .expect("external-module reason facts remain typed");
    assert_eq!(facts.reason_code, path_code);
    assert_eq!(facts.binding, None);
}

#[test]
fn wat_module_reason_survives_compaction_independently_of_detail() {
    let detail = StringId::from_index(7);
    let cases = [
        (
            InvalidWatModuleCode::InvalidAssembly,
            "invalid_wat_module.invalid_assembly",
        ),
        (
            InvalidWatModuleCode::BinaryValidation,
            "invalid_wat_module.binary_validation",
        ),
        (
            InvalidWatModuleCode::MissingScalarAdapter,
            "invalid_wat_module.missing_scalar_adapter",
        ),
        (
            InvalidWatModuleCode::UnsupportedProfile,
            "invalid_wat_module.unsupported_profile",
        ),
    ];
    for (reason, key) in cases {
        let draft = imports::invalid_wat_module(PathId::ROOT, reason, detail, None);
        let compact = compact_bag_for_test(DiagnosticBag::from(draft), None);
        let view = compact.first().expect("WAT module rejection compacts");
        assert_eq!(view.descriptor().code, "MOTH-IMPORT-0031");
        assert_eq!(view.reason_key(), Some(key));
        let facts = view
            .family_view::<InvalidWatModuleView>()
            .expect("WAT module rejection keeps typed facts");
        assert_eq!(facts.reason, reason);
        assert_eq!(facts.detail, detail);
    }
}

#[test]
fn missing_optional_patterns_reason_key_remains_stable() {
    assert_eq!(
        NonExhaustiveMatchReason::OptionalPatterns.stable_reason_key(),
        "non_exhaustive_match.missing_optional_patterns"
    );
}

#[test]
fn every_authored_stable_reason_key_is_unique_and_well_formed() {
    let keys = stable_reason_keys_for_tests();
    let unique_keys = keys.iter().copied().collect::<HashSet<_>>();
    assert!(
        !keys.is_empty(),
        "the stable reason-key inventory must not be empty"
    );
    assert_eq!(
        keys.len(),
        unique_keys.len(),
        "stable reason keys must be globally unique"
    );
    for key in keys {
        assert!(
            is_well_formed_reason_key(key),
            "stable reason key '{key}' must use the qualified lower-snake-case format"
        );
    }
}

#[test]
fn diagnostic_identity_uses_descriptor_code_actual_severity_and_typed_reason() {
    let draft =
        calls_data::invalid_collection_type(InvalidCollectionTypeReason::ZeroCapacity, None)
            .with_severity(DiagnosticSeverity::Warning);
    let compact = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let view = compact.first().expect("collection draft compacts");

    assert_eq!(view.descriptor().code, "MOTH-SYNTAX-0016");
    assert_eq!(view.severity(), DiagnosticSeverity::Warning);
    assert_eq!(
        view.reason_key(),
        Some("invalid_collection_type.zero_capacity")
    );
}

#[test]
fn unsupported_backend_feature_exposes_stable_reason_key() {
    let mut string_table = StringTable::new();
    let backend = string_table.intern("Wasm");
    let compact = compact_bag_for_test(
        DiagnosticBag::from(types_borrows_targets::unsupported_backend_feature(
            backend,
            UnsupportedBackendFeatureReason::HashmapOperation,
            None,
        )),
        None,
    );
    let view = compact.first().expect("unsupported-feature draft compacts");
    let facts = view
        .family_view::<UnsupportedBackendFeatureView>()
        .expect("backend feature facts remain typed");

    assert_eq!(view.descriptor().code, "MOTH-RULE-0064");
    assert_eq!(
        view.reason_key(),
        Some("unsupported_backend_feature.hashmap_operation")
    );
    assert_eq!(string_table.resolve(facts.backend_name), "Wasm");
}

#[test]
fn invalid_const_access_preserves_typed_reason_and_stable_key() {
    for (reason, key) in [
        (
            InvalidConstAccessReason::InvalidatedReference,
            "invalid_const_access.invalidated_reference",
        ),
        (
            InvalidConstAccessReason::ExpiredProjection,
            "invalid_const_access.expired_projection",
        ),
    ] {
        let compact = compact_bag_for_test(
            DiagnosticBag::from(types_borrows_targets::invalid_const_access(reason, None)),
            None,
        );
        let view = compact
            .first()
            .expect("invalid const access draft compacts");
        let facts = view
            .family_view::<InvalidConstAccessView>()
            .expect("const access reason remains typed");
        assert_eq!(view.descriptor().code, "MOTH-BORROW-0010");
        assert_eq!(view.reason_key(), Some(key));
        assert_eq!(facts.reason, reason);
    }
}

#[test]
fn body_declaration_placement_preserves_source_name_and_stable_reason() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("nested");
    let mut span_builder = ExtendedSpanBuilder::new();
    let name_span = exact_span_in_source(SourceId::from_index(1), 12, 6, &mut span_builder);
    let compact = compact_bag_for_test(
        DiagnosticBag::from(names_declarations::invalid_declaration(
            InvalidDeclarationReason::DeclarationRequiresModuleTopLevel,
            Some(name),
            Some(name_span),
        )),
        None,
    );
    let view = compact.first().expect("invalid-declaration draft compacts");
    let facts = view
        .family_view::<InvalidDeclarationView>()
        .expect("declaration facts remain typed");

    assert!(matches!(view.primary_site(), SiteRef::Local(span) if span == name_span));
    assert_eq!(view.descriptor().code, "MOTH-RULE-0043");
    assert_eq!(
        view.reason_key(),
        Some("invalid_declaration.declaration_requires_module_top_level")
    );
    assert_eq!(
        string_table.resolve(facts.name.expect("source declaration name")),
        "nested"
    );
    let guidance =
        terminal::format_guidance_view(view, DiagnosticRenderContext::new(&string_table))
            .join("\n");
    assert!(guidance.contains("Declaration 'nested' cannot appear inside an executable body"));
    assert!(guidance.contains("Declare it at module top level"));
}

#[test]
fn mutable_function_parameter_feature_exposes_stable_reason_key() {
    let mut string_table = StringTable::new();
    let backend = string_table.intern("Wasm");
    let compact = compact_bag_for_test(
        DiagnosticBag::from(types_borrows_targets::unsupported_backend_feature(
            backend,
            UnsupportedBackendFeatureReason::MutableFunctionParameters,
            None,
        )),
        None,
    );
    let view = compact.first().expect("unsupported-feature draft compacts");
    assert!(
        view.family_view::<UnsupportedBackendFeatureView>()
            .is_some()
    );
    assert_eq!(view.descriptor().code, "MOTH-RULE-0064");
    assert_eq!(
        view.reason_key(),
        Some("unsupported_backend_feature.mutable_function_parameters")
    );
}

#[test]
fn non_utf8_output_folder_reason_has_stable_identity_and_rendering() {
    let string_table = StringTable::new();
    let reason = InvalidConfigReason::InvalidOutputFolder {
        folder: None,
        reason: InvalidOutputFolderReason::NonUtf8,
    };
    let compact = compact_bag_for_test(
        DiagnosticBag::from(project_config::invalid_config_reason(None, reason, None)),
        None,
    );
    let view = compact.first().expect("invalid-config draft compacts");
    assert!(view.family_view::<InvalidConfigView>().is_some());
    assert_eq!(
        view.reason_key(),
        Some("invalid_config.invalid_output_folder.non_utf8")
    );
    let rendered =
        terse::format_terse_diagnostic_view(view, DiagnosticRenderContext::new(&string_table));
    assert!(rendered.contains("'config' must use valid UTF-8 portable path components."));
}

#[test]
fn output_folder_collision_rendering_preserves_both_authored_spellings() {
    let mut string_table = StringTable::new();
    let reason = InvalidConfigReason::OutputFoldersNotDistinct {
        dev_folder: string_table.intern("Build"),
        release_folder: string_table.intern("build"),
    };
    let key = string_table.intern("dev_folder");
    let compact = compact_bag_for_test(
        DiagnosticBag::from(project_config::invalid_config_reason(
            Some(key),
            reason,
            None,
        )),
        None,
    );
    let view = compact.first().expect("invalid-config draft compacts");
    let rendered =
        terse::format_terse_diagnostic_view(view, DiagnosticRenderContext::new(&string_table));
    assert!(rendered.contains("Development and release output folders 'Build' and 'build' resolve to the same output root and must be distinct."));
}

#[test]
fn invalid_scope_layout_pins_codes_reason_keys_and_messages() {
    let cases = [(
        InvalidScopeLayoutReason::ContentAfterCloser,
        3,
        "invalid_scope_layout.content_after_closer",
        "No code may follow a scope closer on the same line. If this code belongs inside the scope, put it before the closer. Otherwise start a new line.",
    )];

    assert_eq!(INVALID_SCOPE_LAYOUT.descriptor.code, "MOTH-SYNTAX-0041");
    assert_eq!(INVALID_SCOPE_LAYOUT.word_count(), 1);
    assert_eq!(INVALID_SCOPE_LAYOUT.pending_mask(), 0);
    assert_eq!(
        INVALID_SCOPE_LAYOUT.descriptor.default_severity,
        DiagnosticSeverity::Error
    );

    let mut span_builder = ExtendedSpanBuilder::new();
    let span = exact_span_in_source(SourceId::from_index(1), 6, 1, &mut span_builder);
    let string_table = StringTable::new();
    let context = DiagnosticRenderContext::new(&string_table);

    for (reason, expected_code, expected_key, expected_message) in cases {
        assert_eq!(reason.code(), expected_code);
        assert_eq!(reason.stable_reason_key(), expected_key);

        let compact = compact_bag_for_test(
            DiagnosticBag::from(token_lexical::invalid_scope_layout(reason, Some(span))),
            None,
        );
        let view = compact.first().expect("scope-layout draft compacts");
        assert_eq!(view.descriptor().code, "MOTH-SYNTAX-0041");
        assert_eq!(view.severity(), DiagnosticSeverity::Error);
        assert_eq!(view.reason_key(), Some(expected_key));
        assert!(matches!(view.primary_site(), SiteRef::Local(primary) if primary == span));
        let facts = view
            .family_view::<InvalidScopeLayoutView>()
            .expect("scope-layout reason facts remain typed");
        assert_eq!(facts.reason, reason);
        let guidance = terminal::format_guidance_view(view, context).join("\n");
        assert_eq!(guidance, expected_message);
    }
}

#[test]
fn unclosed_source_scope_pins_constructs_reason_keys_and_messages() {
    let cases = [
        (
            SourceScopeConstruct::FunctionBody,
            "unclosed_source_scope.function_body",
            "This function body is never closed. Add `}` after its body.",
        ),
        (
            SourceScopeConstruct::IfBlock,
            "unclosed_source_scope.if_block",
            "This `if` block is never closed. Add `}` after its body.",
        ),
        (
            SourceScopeConstruct::LoopBlock,
            "unclosed_source_scope.loop_block",
            "This `loop` block is never closed. Add `}` after its body.",
        ),
        (
            SourceScopeConstruct::CatchHandler,
            "unclosed_source_scope.catch_handler",
            "This `catch` block is never closed. Add `}` after its body.",
        ),
        (
            SourceScopeConstruct::MatchBlock,
            "unclosed_source_scope.match_block",
            "This match block is never closed. Add `}` after its body.",
        ),
        (
            SourceScopeConstruct::TraitDeclaration,
            "unclosed_source_scope.trait_declaration",
            "This trait declaration is never closed. Add `}` after its requirements.",
        ),
    ];

    assert_eq!(UNCLOSED_SOURCE_SCOPE.descriptor.code, "MOTH-SYNTAX-0042");
    assert_eq!(UNCLOSED_SOURCE_SCOPE.word_count(), 1);
    assert_eq!(UNCLOSED_SOURCE_SCOPE.pending_mask(), 0);
    assert_eq!(
        UNCLOSED_SOURCE_SCOPE.descriptor.default_severity,
        DiagnosticSeverity::Error
    );

    let mut span_builder = ExtendedSpanBuilder::new();
    let span = exact_span_in_source(SourceId::from_index(1), 6, 1, &mut span_builder);
    let string_table = StringTable::new();
    let context = DiagnosticRenderContext::new(&string_table);

    for (construct, expected_key, expected_message) in cases {
        assert_eq!(construct.stable_reason_key(), expected_key);

        let compact = compact_bag_for_test(
            DiagnosticBag::from(token_lexical::unclosed_source_scope(
                construct,
                Some(span),
                span,
                None,
            )),
            None,
        );
        let view = compact.first().expect("unclosed-scope draft compacts");
        assert_eq!(view.descriptor().code, "MOTH-SYNTAX-0042");
        assert_eq!(view.severity(), DiagnosticSeverity::Error);
        assert_eq!(view.reason_key(), Some(expected_key));
        assert!(matches!(view.primary_site(), SiteRef::Local(primary) if primary == span));
        let facts = view
            .family_view::<UnclosedSourceScopeView>()
            .expect("unclosed-scope construct facts remain typed");
        assert_eq!(facts.reason, construct);
        let guidance = terminal::format_guidance_view(view, context).join("\n");
        assert_eq!(guidance, expected_message);
    }
}

#[test]
fn stable_reason_key_format_rejects_unqualified_or_noncanonical_keys() {
    for key in [
        "invalid_expression.expected_operator",
        "invalid_expression.operand_2_missing",
    ] {
        assert!(is_well_formed_reason_key(key), "key should be valid: {key}");
    }
    for key in [
        "unqualified",
        "Invalid_expression.expected_operator",
        "invalid_expression.Expected_operator",
        "invalid_expression._expected_operator",
        "invalid_expression.expected__operator",
        "invalid_expression.expected_operator_",
        "invalid-expression.expected_operator",
        "invalid_expression.expected operator",
        "invalid_expression.",
    ] {
        assert!(
            !is_well_formed_reason_key(key),
            "key should be rejected: {key}"
        );
    }
}

#[test]
fn reasonless_families_have_no_reason_key() {
    let mut string_table = StringTable::new();
    let missing = string_table.intern("missing");
    let compact = compact_bag_for_test(
        DiagnosticBag::from(names_declarations::unknown_value_name(missing, None)),
        None,
    );
    let view = compact.first().expect("unknown-name draft compacts");
    assert!(view.family_view::<UnknownValueNameView>().is_some());
    assert_eq!(view.reason_key(), None);
}

#[test]
fn reason_key_dispatch_covers_distinct_typed_reason_families() {
    let drafts = [
        names_declarations::invalid_type_annotation(
            TypeAnnotationContext::DeclarationTarget,
            InvalidTypeAnnotationReason::NoneNotAllowed,
            None,
        ),
        calls_data::invalid_map_type(InvalidMapTypeReason::FixedCapacityNotAllowed, None),
        calls_data::invalid_collection_type(InvalidCollectionTypeReason::CapacityOverflow, None),
    ];
    let compact = compact_bag_for_test(DiagnosticBag::from_diagnostics(drafts.into()), None);
    let mut views = compact.views();
    assert_eq!(
        views.next().expect("type annotation").reason_key(),
        Some("invalid_type_annotation.none_not_allowed")
    );
    assert_eq!(
        views.next().expect("map type").reason_key(),
        Some("invalid_map_type.fixed_capacity_not_allowed")
    );
    assert_eq!(
        views.next().expect("collection type").reason_key(),
        Some("invalid_collection_type.capacity_overflow")
    );
    assert!(views.next().is_none());
}
