//! Backend feature validation tests.
//!
//! WHAT: exercises backend-owned unsupported-feature diagnostics over synthetic and lowered HIR.
//! WHY: backend rejection policy should stay separate from frontend reachability tests while still
//! proving that unreachable HIR helper bodies do not block a backend build.

use crate::backends::backend_feature_validation::{
    BackendFeatureValidationInput,
    validate_hir_backend_feature_support as validate_hir_backend_feature_support_with_builder,
    validate_hir_linked_function_targets,
};
use crate::backends::external_package_validation::{
    BackendTarget, validate_hir_external_package_support,
};
use crate::compiler_frontend::analysis::numeric_proofs::analyse_numeric_proofs;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::UnsupportedBackendFeatureView;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::{
    CompactDiagnosticBagForTest, compact_bag_for_test,
};
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticDraft, UnsupportedBackendFeatureReason,
};
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::definitions::{
    CustomTypeDefinition, CustomVariantDefinition, FieldDefinition,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{NominalTypeId, TypeId, builtin_type_ids};
use crate::compiler_frontend::datatypes::numeric_operators::{NumericOperator, NumericSemantics};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::external_packages::{
    CallTarget, ExternalFunctionDef, ExternalFunctionLowerings, ExternalNumericContract,
    ExternalPackageRegistry, ExternalSuspension, external_never,
};
use crate::compiler_frontend::hir::blocks::{HirBlock, HirLocal};
use crate::compiler_frontend::hir::expression_store::{HirExpressionStore, HirValueRange};
use crate::compiler_frontend::hir::expressions::{
    HirExpression, HirExpressionKind, HirVariantCarrier, HirVariantField, ValueKind,
};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{
    BlockId, FunctionId, HirNodeId, HirValueId, LocalId, RegionId,
};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::numeric::{
    HirNumericOp, HirNumericOperands, NumericFailureMode,
};
use crate::compiler_frontend::hir::operators::HirBinOp;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::reachability::{
    HirReachability, ReachableExternalCall, ReachableFloatStatementKind, ReachableNumericDelivery,
    collect_module_function_link_facts, collect_reachability_from_function_link_facts,
};
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatement, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::{
    HirAssertionMessageEvaluation, HirFallibleOperation, HirTerminator, RuntimeFailureKind,
};
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

fn validate_hir_backend_feature_support(
    input: BackendFeatureValidationInput<'_>,
    string_table: &mut StringTable,
) -> Result<(), DiagnosticDraft> {
    let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
    validate_hir_backend_feature_support_with_builder(input, &mut diagnostic_strings)
}
#[test]
fn wasm_rejects_selected_custom_equality_and_copy_but_not_dormant_operations() {
    let mut strings = StringTable::new();
    let mut types = TypeEnvironment::new();
    let (_, aggregate) = types.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: PathId::ROOT,
        fields: Box::new([FieldDefinition {
            name: PathId::ROOT,
            type_id: builtin_type_ids::BOOL,
            span: None,
        }]),
        generic_parameters: None,
        variants: Box::new([]),
    });

    let optional_aggregate = types.intern_option(aggregate);
    for (aggregate, operation) in [
        (aggregate, Some(HirBinOp::Eq)),
        (aggregate, Some(HirBinOp::Ne)),
        (aggregate, None),
        (optional_aggregate, Some(HirBinOp::Eq)),
        (optional_aggregate, Some(HirBinOp::Ne)),
        (optional_aggregate, None),
    ] {
        let mut expressions = test_expression_store();
        let place = HirPlace::local(LocalId(1));
        let operand = append_test_expression(
            &mut expressions,
            HirExpressionKind::Load(place),
            aggregate,
            ValueKind::Place,
            None,
        );
        let (kind, result_type) = match operation {
            Some(op) => (
                HirExpressionKind::BinOp {
                    left: operand,
                    op,
                    right: operand,
                },
                builtin_type_ids::BOOL,
            ),
            None => (HirExpressionKind::Copy(place), aggregate),
        };
        let value = append_test_expression(
            &mut expressions,
            kind,
            result_type,
            ValueKind::RValue,
            Some(test_source_span(50)),
        );
        let values = append_values(&mut expressions, &[value]);
        let mut module = hir_module_with_expressions(
            FunctionId(0),
            vec![
                function(FunctionId(0), BlockId(0)),
                function_with_signature(FunctionId(1), BlockId(1), vec![LocalId(1)], result_type),
            ],
            vec![
                block(
                    BlockId(0),
                    vec![],
                    HirTerminator::Return(HirValueRange::empty()),
                ),
                block_with_locals(
                    BlockId(1),
                    vec![HirLocal {
                        id: LocalId(1),
                        ty: aggregate,
                        mutable: false,
                        region: RegionId(0),
                        span: None,
                    }],
                    vec![],
                    HirTerminator::Return(values),
                ),
            ],
            expressions,
        );
        let reachability = test_reachability(&module);
        for target in [BackendTarget::Wasm, BackendTarget::Js] {
            assert!(
                validate_hir_backend_feature_support(
                    BackendFeatureValidationInput {
                        hir: &module,
                        reachability: &reachability,
                        target,
                        type_environment: Some(&types),
                    },
                    &mut strings,
                )
                .is_ok(),
                "unselected operation must not be rejected"
            );
        }

        module.start_function = Some(FunctionId(1));
        let diagnostic = wasm_feature_validation_diagnostic(
            &module,
            &types,
            &mut strings,
            "selected aggregate operation must be rejected",
        );
        let reason = if operation.is_some() {
            UnsupportedBackendFeatureReason::CustomTypeEquality
        } else {
            UnsupportedBackendFeatureReason::CustomTypeCopy
        };
        assert_unsupported_feature(&diagnostic, &mut strings, reason);
        assert_eq!(diagnostic.primary_span, Some(test_source_span(50)));
        let view = diagnostic
            .compact
            .first()
            .expect("selected operation diagnostic");
        let render = view.family().render.expect("backend feature renderer");
        let message = render(&view, DiagnosticRenderContext::new(&strings)).message;
        let action = if operation.is_some() {
            "equality"
        } else {
            "copying"
        };
        assert!(message.contains(action), "{message}");
        let reachability = test_reachability(&module);
        assert!(
            validate_hir_backend_feature_support(
                BackendFeatureValidationInput {
                    hir: &module,
                    reachability: &reachability,
                    target: BackendTarget::Js,
                    type_environment: Some(&types),
                },
                &mut strings,
            )
            .is_ok(),
            "JS supports aggregate operations"
        );
    }
}

#[test]
fn wasm_feature_validation_matches_explicit_numeric_cast_cases() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    // WHAT: exact source/target pairs for the Wasm cast gate.
    // WHY: cast classification consumes exact scalar domains only. Pairs that differed only by a
    //      retired width selector are not repeated as same-type casts.
    let i16_scalar = NumericScalar::Fixed(FixedScalar::I16);
    let i32_scalar = NumericScalar::Fixed(FixedScalar::I32);
    let i64_scalar = NumericScalar::Fixed(FixedScalar::I64);
    let u32_scalar = NumericScalar::Fixed(FixedScalar::U32);
    let u64_scalar = NumericScalar::Fixed(FixedScalar::U64);
    let f16_scalar = NumericScalar::Fixed(FixedScalar::F16);
    let f32_scalar = NumericScalar::Fixed(FixedScalar::F32);
    let f64_scalar = NumericScalar::Fixed(FixedScalar::F64);
    let runtime_cast_rejection = Some(UnsupportedBackendFeatureReason::RuntimeCasts);

    // (source, target, expected rejection)
    let cases = [
        // Signed and unsigned integer carriers convert directly to F32 and F64.
        (i32_scalar, f32_scalar, None),
        (u32_scalar, f32_scalar, None),
        (i64_scalar, f32_scalar, None),
        (u64_scalar, f32_scalar, None),
        (i32_scalar, f64_scalar, None),
        (u32_scalar, f64_scalar, None),
        (i64_scalar, f64_scalar, None),
        (u64_scalar, f64_scalar, None),
        // Complete-range integer widening: U32 fits I64/U64, while a U64 source has no
        // wider signed holder.
        (u32_scalar, i64_scalar, None),
        (u32_scalar, u64_scalar, None),
        // Mixed signedness exchange stays fallible: the unsigned maximum of the same width
        // remains outside the signed range.
        (u32_scalar, i32_scalar, runtime_cast_rejection),
        (i32_scalar, u32_scalar, runtime_cast_rejection),
        (u64_scalar, i64_scalar, runtime_cast_rejection),
        (u64_scalar, i32_scalar, runtime_cast_rejection),
        (u64_scalar, u32_scalar, runtime_cast_rejection),
        // F32 sources truncate before the unsigned range check and same-type casts
        // stay invalid.
        (f32_scalar, u32_scalar, runtime_cast_rejection),
        (u32_scalar, u32_scalar, runtime_cast_rejection),
        (f32_scalar, f64_scalar, None),
        // Narrowing, float-to-int and same-type casts remain rejected.
        (i64_scalar, i32_scalar, runtime_cast_rejection),
        (f64_scalar, f32_scalar, runtime_cast_rejection),
        (f32_scalar, i32_scalar, runtime_cast_rejection),
        (i32_scalar, i32_scalar, runtime_cast_rejection),
        (f32_scalar, f16_scalar, runtime_cast_rejection),
        (f64_scalar, f16_scalar, runtime_cast_rejection),
        (i32_scalar, f16_scalar, runtime_cast_rejection),
        (f16_scalar, i32_scalar, runtime_cast_rejection),
        // F16 carriers widen directly, while a narrow integer rounds into F16.
        (f16_scalar, f32_scalar, None),
        (f16_scalar, f64_scalar, None),
        (i16_scalar, f16_scalar, None),
    ];

    for (source, target, expected_rejection) in cases {
        let mut expressions = test_expression_store();
        let value = numeric_cast_expression(&mut expressions, source, target);
        let module = module_returning_cast_expression(
            expressions,
            value,
            bounded_numeric_scalar_type_id(target),
        );
        let reachability = test_reachability(&module);
        let result = validate_hir_backend_feature_support(
            BackendFeatureValidationInput {
                hir: &module,
                reachability: &reachability,
                target: BackendTarget::Wasm,
                type_environment: Some(&type_environment),
            },
            &mut string_table,
        );

        match (expected_rejection, result) {
            (None, Ok(())) => {}
            (None, Err(_)) => {
                panic!("Wasm unexpectedly rejected {source:?} -> {target:?}")
            }
            (Some(reason), Err(diagnostic)) => {
                let diagnostic = compact_backend_diagnostic(diagnostic);
                assert_unsupported_feature(&diagnostic, &mut string_table, reason);
            }
            (Some(reason), Ok(())) => {
                panic!("Wasm unexpectedly allowed {source:?} -> {target:?}; expected {reason:?}")
            }
        }
    }
}

#[test]
fn wasm_feature_validation_rejects_reachable_mutable_parameters() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let span = test_source_span(43);
    let module = mutable_parameter_module(
        fixed_scalar_type(FixedScalar::I32),
        true,
        Some(span),
        true,
        false,
    );
    let reachability = test_reachability(&module);

    let error = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    )
    .expect_err("Wasm must reject selected mutable function parameters");

    let diagnostic = error;
    let diagnostic = compact_backend_diagnostic(diagnostic);
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::MutableFunctionParameters,
    );
    assert_eq!(diagnostic.primary_span, Some(span));
}

#[test]
fn wasm_mutable_parameter_gate_ignores_unselected_helpers_and_mutable_locals() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let span = test_source_span(51);
    let cases = [
        (
            "unselected mutable helper",
            mutable_parameter_module(
                fixed_scalar_type(FixedScalar::I32),
                true,
                Some(span),
                false,
                false,
            ),
            BackendTarget::Wasm,
        ),
        (
            "immutable parameter and mutable local",
            mutable_parameter_module(
                fixed_scalar_type(FixedScalar::I32),
                false,
                Some(span),
                true,
                true,
            ),
            BackendTarget::Wasm,
        ),
        (
            "JavaScript mutable parameter",
            mutable_parameter_module(
                fixed_scalar_type(FixedScalar::I32),
                true,
                Some(span),
                true,
                false,
            ),
            BackendTarget::Js,
        ),
    ];

    for (description, module, target) in cases {
        let reachability = test_reachability(&module);
        let result = validate_hir_backend_feature_support(
            BackendFeatureValidationInput {
                hir: &module,
                reachability: &reachability,
                target,
                type_environment: Some(&type_environment),
            },
            &mut string_table,
        );
        assert!(result.is_ok(), "{description} should remain supported");
    }
}

#[test]
fn wasm_mutable_parameter_gate_preserves_existing_type_reason_precedence() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let error_type = register_test_builtin_error_type(&mut type_environment);
    let aggregate_type =
        type_environment.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::U32), None);
    let number_type = type_environment.intern_number(
        NumberScale::new(2).expect("the test Number scale is within the canonical capacity"),
    );

    // The canonical Error is classified on its own, but a struct that merely *contains* an
    // Error field is not exempt: field classification still runs for the outer struct, so its
    // independent fixed-width and Dec members keep priority over the later Error-value and
    // mutable-parameter gates.
    let (_, error_with_u32_type) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: PathId::ROOT,
        fields: Box::new([
            FieldDefinition {
                name: PathId::ROOT,
                type_id: error_type,
                span: None,
            },
            FieldDefinition {
                name: PathId::ROOT,
                type_id: builtin_type_ids::fixed_scalar(FixedScalar::U32),
                span: None,
            },
        ]),
        generic_parameters: None,
        variants: Box::new([]),
    });
    let (_, error_with_number_type) =
        type_environment.register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path: PathId::ROOT,
            fields: Box::new([
                FieldDefinition {
                    name: PathId::ROOT,
                    type_id: error_type,
                    span: None,
                },
                FieldDefinition {
                    name: PathId::ROOT,
                    type_id: number_type,
                    span: None,
                },
            ]),
            generic_parameters: None,
            variants: Box::new([]),
        });
    let span = test_source_span(59);

    for (parameter_type, expected_reason) in [
        (
            aggregate_type,
            UnsupportedBackendFeatureReason::FixedWidthScalarValues,
        ),
        (error_type, UnsupportedBackendFeatureReason::ErrorValues),
        (
            error_with_u32_type,
            UnsupportedBackendFeatureReason::FixedWidthScalarValues,
        ),
        (
            error_with_number_type,
            UnsupportedBackendFeatureReason::NumberValues,
        ),
    ] {
        let module = mutable_parameter_module(parameter_type, true, Some(span), true, false);
        let diagnostic = wasm_feature_validation_diagnostic(
            &module,
            &type_environment,
            &mut string_table,
            "pre-existing unsupported type reasons should precede mutable-parameter rejection",
        );
        assert_unsupported_feature(&diagnostic, &mut string_table, expected_reason);
        assert_eq!(diagnostic.primary_span, Some(span));
    }
}

#[test]
fn wasm_mutable_local_alias_gate_rejects_selected_place_definitions() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let alias_span = test_source_span(71);
    let later_update_span = test_source_span(75);
    let module = mutable_local_write_module(
        true,
        true,
        None,
        vec![
            (
                HirWriteTarget::DefineLocal(LocalId(2)),
                ValueKind::Place,
                Some(alias_span),
            ),
            (
                HirWriteTarget::AssignPlace(HirPlace::local(LocalId(2))),
                ValueKind::RValue,
                Some(later_update_span),
            ),
        ],
    );

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "Wasm must reject a selected mutable local defined from a place",
    );

    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::MutableLocalBindingAliases,
    );
    assert_eq!(diagnostic.primary_span, Some(alias_span));
}

#[test]
fn wasm_mutable_local_alias_gate_rejects_place_backed_slot_updates() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let initial_span = test_source_span(73);
    let update_span = test_source_span(77);
    let module = mutable_local_write_module(
        true,
        true,
        Some(initial_span),
        vec![
            (
                HirWriteTarget::DefineLocal(LocalId(2)),
                ValueKind::Const,
                Some(initial_span),
            ),
            (
                HirWriteTarget::AssignPlace(HirPlace::local(LocalId(2))),
                ValueKind::Place,
                Some(update_span),
            ),
        ],
    );

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "Wasm must reject a mutable local update from a place",
    );

    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::MutableLocalBindingAliases,
    );
    assert_eq!(diagnostic.primary_span, Some(update_span));
}

#[test]
fn wasm_mutable_local_alias_gate_allows_direct_unprojected_self_updates() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let initial_span = test_source_span(79);
    let update_span = test_source_span(80);
    let module = mutable_local_write_module(
        true,
        true,
        Some(initial_span),
        vec![
            (
                HirWriteTarget::DefineLocal(LocalId(1)),
                ValueKind::Const,
                Some(initial_span),
            ),
            (
                HirWriteTarget::AssignPlace(HirPlace::local(LocalId(1))),
                ValueKind::Place,
                Some(update_span),
            ),
        ],
    );
    let reachability = test_reachability(&module);

    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );

    assert!(
        result.is_ok(),
        "a direct self-update preserves the existing mutable scalar binding"
    );
}

#[test]
fn wasm_mutable_local_alias_gate_ignores_dormant_alias_definitions() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let span = test_source_span(81);
    let module = mutable_local_write_module(
        false,
        true,
        Some(span),
        vec![(
            HirWriteTarget::DefineLocal(LocalId(2)),
            ValueKind::Place,
            Some(span),
        )],
    );
    let reachability = test_reachability(&module);

    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );

    assert!(result.is_ok(), "an unselected helper must not reject Wasm");
}

#[test]
fn wasm_mutable_local_alias_gate_allows_value_writes_and_immutable_place_aliases() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let span = test_source_span(85);
    let mutable_value_writes = mutable_local_write_module(
        true,
        true,
        Some(span),
        vec![
            (
                HirWriteTarget::DefineLocal(LocalId(2)),
                ValueKind::RValue,
                Some(span),
            ),
            (
                HirWriteTarget::AssignPlace(HirPlace::local(LocalId(2))),
                ValueKind::Const,
                Some(span),
            ),
        ],
    );
    let immutable_place_definition = mutable_local_write_module(
        true,
        false,
        Some(span),
        vec![(
            HirWriteTarget::DefineLocal(LocalId(2)),
            ValueKind::Place,
            Some(span),
        )],
    );

    for module in [mutable_value_writes, immutable_place_definition] {
        let reachability = test_reachability(&module);
        let result = validate_hir_backend_feature_support(
            BackendFeatureValidationInput {
                hir: &module,
                reachability: &reachability,
                target: BackendTarget::Wasm,
                type_environment: Some(&type_environment),
            },
            &mut string_table,
        );
        assert!(
            result.is_ok(),
            "supported local writes must remain accepted"
        );
    }
}

#[test]
fn wasm_feature_validation_allows_numeric_text_casts_and_keeps_other_text_casts_gated() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    for domain in [
        NumericScalar::Fixed(FixedScalar::I8),
        NumericScalar::Fixed(FixedScalar::I32),
        NumericScalar::Fixed(FixedScalar::U32),
        NumericScalar::Fixed(FixedScalar::U64),
        NumericScalar::Fixed(FixedScalar::F16),
        NumericScalar::Fixed(FixedScalar::F32),
        NumericScalar::Fixed(FixedScalar::F64),
    ] {
        let mut expressions = test_expression_store();
        let source = bounded_numeric_scalar_expression(&mut expressions, domain);
        let value = append_test_expression(
            &mut expressions,
            HirExpressionKind::Cast {
                source,
                policy: BuiltinCastPolicyId::NumericToString(domain),
            },
            builtin_type_ids::STRING,
            ValueKind::RValue,
            None,
        );
        let module = module_returning_cast_expression(expressions, value, builtin_type_ids::STRING);
        let reachability = test_reachability(&module);
        let result = validate_hir_backend_feature_support(
            BackendFeatureValidationInput {
                hir: &module,
                reachability: &reachability,
                target: BackendTarget::Wasm,
                type_environment: Some(&type_environment),
            },
            &mut string_table,
        );
        assert!(
            result.is_ok(),
            "Wasm should allow NumericToString casts for {domain:?}"
        );
    }
    // StringToNumeric stays gated on Wasm. NumericToString is keyed by each exact numeric domain,
    // so every binary float formats through its own precision.
    let target = fixed_scalar_type(FixedScalar::I32);
    let mut expressions = test_expression_store();
    let source = typed_expression(&mut expressions, builtin_type_ids::STRING, None);
    let value = append_test_expression(
        &mut expressions,
        HirExpressionKind::Cast {
            source,
            policy: BuiltinCastPolicyId::StringToNumeric(NumericScalar::Fixed(FixedScalar::I32)),
        },
        target,
        ValueKind::RValue,
        None,
    );
    let module = module_returning_cast_expression(expressions, value, target);
    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "Wasm should keep StringToNumeric casts gated",
    );
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::RuntimeCasts,
    );
}

#[test]
fn wasm_feature_validation_allows_byte_u8_expression_casts() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    for (source_scalar, target_scalar, policy) in [
        (
            FixedScalar::Byte,
            FixedScalar::U8,
            BuiltinCastPolicyId::ByteToU8,
        ),
        (
            FixedScalar::U8,
            FixedScalar::Byte,
            BuiltinCastPolicyId::U8ToByte,
        ),
    ] {
        let mut expressions = test_expression_store();
        let source = fixed_scalar_expression(&mut expressions, source_scalar);
        let target = builtin_type_ids::fixed_scalar(target_scalar);
        let value = append_test_expression(
            &mut expressions,
            HirExpressionKind::Cast { source, policy },
            target,
            ValueKind::RValue,
            None,
        );
        let module = module_returning_cast_expression(expressions, value, target);
        let reachability = test_reachability(&module);
        let result = validate_hir_backend_feature_support(
            BackendFeatureValidationInput {
                hir: &module,
                reachability: &reachability,
                target: BackendTarget::Wasm,
                type_environment: Some(&type_environment),
            },
            &mut string_table,
        );

        assert!(
            result.is_ok(),
            "Wasm should allow {source_scalar:?} -> {target_scalar:?}"
        );
    }
}

#[test]
fn wasm_feature_validation_allows_reachable_trap_format_float() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    // The gate classifies the statement's kind and failure mode; the exact F64 fixture source is
    // accepted for trap-mode FormatFloat.
    let mut expressions = test_expression_store();
    let statement = float_statement(
        &mut expressions,
        10,
        ReachableFloatStatementKind::FormatFloat,
        NumericFailureMode::Trap,
        None,
    );
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![statement],
            HirTerminator::Return(HirValueRange::empty()),
        )],
        expressions,
    );
    let reachability = test_reachability(&module);
    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );

    assert!(result.is_ok(), "Wasm should allow trap-mode FormatFloat");
}

#[test]
fn wasm_feature_validation_rejects_reachable_return_error_format_float() {
    let span = test_source_span(13);
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let mut expressions = test_expression_store();
    let blocks = float_invoke_blocks(
        &mut expressions,
        10,
        ReachableFloatStatementKind::FormatFloat,
        Some(span),
    );
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        blocks,
        expressions,
    );

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "Wasm validation should reject Invoke FormatFloat",
    );

    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::FloatFormatting,
    );
    assert_eq!(diagnostic.primary_span, Some(span));
}

#[test]
fn wasm_feature_validation_allows_reachable_trap_validate_float() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let mut expressions = test_expression_store();
    let statement = float_statement(
        &mut expressions,
        10,
        ReachableFloatStatementKind::ValidateFloat,
        NumericFailureMode::Trap,
        None,
    );
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![statement],
            HirTerminator::Return(HirValueRange::empty()),
        )],
        expressions,
    );
    let reachability = test_reachability(&module);
    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );

    assert!(
        result.is_ok(),
        "Wasm should allow reachable trap-mode ValidateFloat statements"
    );
}

#[test]
fn wasm_feature_validation_rejects_reachable_return_error_validate_float() {
    let span = test_source_span(13);
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let mut expressions = test_expression_store();
    let blocks = float_invoke_blocks(
        &mut expressions,
        10,
        ReachableFloatStatementKind::ValidateFloat,
        Some(span),
    );
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        blocks,
        expressions,
    );

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "Wasm validation should reject reachable Invoke ValidateFloat",
    );

    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::FloatBoundaryValidation,
    );
    assert_eq!(diagnostic.primary_span, Some(span));
}

#[test]
fn wasm_feature_validation_allows_reachable_trap_integer_numeric_op() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    for domain in [
        NumericScalar::Fixed(FixedScalar::I32),
        NumericScalar::Fixed(FixedScalar::U32),
        NumericScalar::Fixed(FixedScalar::I64),
        NumericScalar::Fixed(FixedScalar::U64),
    ] {
        let mut expressions = test_expression_store();
        let statement = numeric_op_statement(
            &mut expressions,
            10,
            HirNumericOp::ordinary(NumericOperator::Add, domain),
            None,
        );
        let module = hir_module_with_expressions(
            FunctionId(0),
            vec![function(FunctionId(0), BlockId(0))],
            vec![block(
                BlockId(0),
                vec![statement],
                HirTerminator::Return(HirValueRange::empty()),
            )],
            expressions,
        );
        let reachability = test_reachability(&module);
        let result = validate_hir_backend_feature_support(
            BackendFeatureValidationInput {
                hir: &module,
                reachability: &reachability,
                target: BackendTarget::Wasm,
                type_environment: Some(&type_environment),
            },
            &mut string_table,
        );

        assert!(
            result.is_ok(),
            "Wasm should allow reachable trap-mode {domain:?} numeric operations"
        );
    }
}

#[test]
fn wasm_feature_validation_rejects_reachable_narrow_integer_numeric_ops() {
    // A narrow operand pair keeps its own type (`U8 + U8 -> U8`), so an operation can select a
    // checked-integer domain Wasm does not implement. That outcome must be a capability diagnostic
    // at the authored operation, never a trap substitution or a silently widened result. The same
    // fixture shape in a supported domain stays accepted, so the rejection is a genuine capability
    // boundary rather than a blanket gate.
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let narrow_domains = [
        NumericScalar::Fixed(FixedScalar::I8),
        NumericScalar::Fixed(FixedScalar::I16),
        NumericScalar::Fixed(FixedScalar::U8),
        NumericScalar::Fixed(FixedScalar::U16),
    ];

    for delivery in [
        ReachableNumericDelivery::Statement(NumericFailureMode::Trap),
        ReachableNumericDelivery::Invoke,
    ] {
        for domain in narrow_domains {
            let mut expressions = test_expression_store();
            let blocks = numeric_op_blocks(
                &mut expressions,
                10,
                HirNumericOp::ordinary(NumericOperator::Add, domain),
                None,
                delivery,
            );
            let module = hir_module_with_expressions(
                FunctionId(0),
                vec![function(FunctionId(0), BlockId(0))],
                blocks,
                expressions,
            );

            let diagnostic = wasm_feature_validation_diagnostic(
                &module,
                &type_environment,
                &mut string_table,
                "Wasm validation should report a narrow checked-integer domain as a capability limit",
            );
            assert_unsupported_feature(
                &diagnostic,
                &mut string_table,
                UnsupportedBackendFeatureReason::CheckedNumericOperations,
            );
        }
    }

    // Still-supported witness: the identical statement shape in an implemented domain is
    // accepted, so the narrow rows above record a capability boundary rather than a blanket gate.
    let mut expressions = test_expression_store();
    let blocks = numeric_op_blocks(
        &mut expressions,
        10,
        HirNumericOp::ordinary(NumericOperator::Add, NumericScalar::Fixed(FixedScalar::I32)),
        None,
        ReachableNumericDelivery::Statement(NumericFailureMode::Trap),
    );
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        blocks,
        expressions,
    );
    let reachability = test_reachability(&module);
    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );
    assert!(
        result.is_ok(),
        "the supported I32 trap-mode operation must remain accepted"
    );
}

#[test]
fn wasm_feature_validation_accepts_fast_traps_without_recoverable_capability() {
    // Fast arithmetic traps are fatal statement traps, so they must pass the Wasm gate without
    // demanding the recoverable-numeric delivery Wasm does not implement. The same check covers
    // an infallible fast wrap operation: fast mode never widens support, but it also never adds a
    // recoverable capability requirement.
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let cases = [
        (
            HirNumericOp {
                operator: NumericOperator::Add,
                domain: NumericScalar::Fixed(FixedScalar::I32),
                semantics: NumericSemantics::Fast,
            },
            NumericFailureMode::Infallible,
        ),
        (
            HirNumericOp {
                operator: NumericOperator::IntegerDivide,
                domain: NumericScalar::Fixed(FixedScalar::I32),
                semantics: NumericSemantics::Fast,
            },
            NumericFailureMode::Fatal,
        ),
        (
            HirNumericOp {
                operator: NumericOperator::IntegerDivide,
                domain: NumericScalar::Fixed(FixedScalar::U64),
                semantics: NumericSemantics::Fast,
            },
            NumericFailureMode::Fatal,
        ),
        (
            HirNumericOp {
                operator: NumericOperator::Power,
                domain: NumericScalar::Fixed(FixedScalar::I64),
                semantics: NumericSemantics::Fast,
            },
            NumericFailureMode::Fatal,
        ),
        (
            HirNumericOp {
                operator: NumericOperator::Power,
                domain: NumericScalar::Fixed(FixedScalar::U32),
                semantics: NumericSemantics::Fast,
            },
            NumericFailureMode::Infallible,
        ),
    ];

    for (op, failure_mode) in cases {
        let mut expressions = test_expression_store();
        let blocks = numeric_op_blocks(
            &mut expressions,
            10,
            op,
            None,
            ReachableNumericDelivery::Statement(failure_mode),
        );
        let module = hir_module_with_expressions(
            FunctionId(0),
            vec![function(FunctionId(0), BlockId(0))],
            blocks,
            expressions,
        );
        let reachability = test_reachability(&module);
        let result = validate_hir_backend_feature_support(
            BackendFeatureValidationInput {
                hir: &module,
                reachability: &reachability,
                target: BackendTarget::Wasm,
                type_environment: Some(&type_environment),
            },
            &mut string_table,
        );
        assert!(
            result.is_ok(),
            "Wasm should accept {op} with {failure_mode:?} delivery"
        );
    }
}

#[test]
fn wasm_feature_validation_keeps_fast_narrow_and_f16_operations_gated() {
    // Fast mode does not widen support. Every domain its ordinary counterpart rejects keeps
    // the same precise capability reason rather than failing later during lowering.
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let domains = [
        NumericScalar::Fixed(FixedScalar::I8),
        NumericScalar::Fixed(FixedScalar::I16),
        NumericScalar::Fixed(FixedScalar::U8),
        NumericScalar::Fixed(FixedScalar::U16),
        NumericScalar::Fixed(FixedScalar::F16),
    ];

    for domain in domains {
        let mut expressions = test_expression_store();
        let blocks = numeric_op_blocks(
            &mut expressions,
            10,
            HirNumericOp {
                operator: NumericOperator::Add,
                domain,
                semantics: NumericSemantics::Fast,
            },
            None,
            ReachableNumericDelivery::Statement(NumericFailureMode::Infallible),
        );
        let module = hir_module_with_expressions(
            FunctionId(0),
            vec![function(FunctionId(0), BlockId(0))],
            blocks,
            expressions,
        );

        let diagnostic = wasm_feature_validation_diagnostic(
            &module,
            &type_environment,
            &mut string_table,
            "Wasm should keep a fast operation in an unsupported domain behind the capability gate",
        );
        assert_unsupported_feature(
            &diagnostic,
            &mut string_table,
            UnsupportedBackendFeatureReason::CheckedNumericOperations,
        );
    }
}

#[test]
fn wasm_feature_validation_accepts_fast_range_guards_and_ordinal_delivery() {
    // A fast range loop's generated guards and ordinal update are fatal by construction. They
    // must be accepted beside fast body arithmetic because no recoverable numeric delivery
    // remains; the gate must not treat their `Fatal` mode as the ordinary `Trap` lane.
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let mut expressions = test_expression_store();
    let body_op = numeric_statement_with_mode(
        &mut expressions,
        10,
        HirNumericOp {
            operator: NumericOperator::Add,
            domain: NumericScalar::Fixed(FixedScalar::I32),
            semantics: NumericSemantics::Fast,
        },
        None,
        NumericFailureMode::Infallible,
    );
    let ordinal = HirStatement {
        id: HirNodeId(11),
        kind: HirStatementKind::LoopStepFailure {
            cause: crate::compiler_frontend::hir::numeric::LoopStepFailureCause::ZeroStep,
            semantics: NumericSemantics::Fast,
            result: HirLocalDestination::Define(LocalId(9001)),
        },
        span: None,
    };
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![body_op, ordinal],
            HirTerminator::Return(HirValueRange::empty()),
        )],
        expressions,
    );
    let reachability = test_reachability(&module);
    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );
    assert!(
        result.is_ok(),
        "Wasm should accept a fast range loop whose only numeric deliveries are fatal traps"
    );
}

#[test]
fn wasm_recoverable_gate_fires_for_proven_safe_unsigned_operation() {
    // `1 + 1` delivered by Invoke is provably safe (the companion analyser
    // test pins `integer_operation_is_safe`), yet the gate must still reject it with
    // `RecoverableNumericFailure`. A range proof discharges runtime checks; it never
    // authorises recoverable delivery, which Wasm does not implement.

    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let mut expressions = test_expression_store();
    let blocks = numeric_op_blocks(
        &mut expressions,
        10,
        HirNumericOp::ordinary(NumericOperator::Add, NumericScalar::Fixed(FixedScalar::U32)),
        None,
        ReachableNumericDelivery::Invoke,
    );
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        blocks,
        expressions,
    );
    let proofs = analyse_numeric_proofs(&module, &type_environment);
    assert!(
        proofs.integer_operation_is_safe(HirNodeId(10)),
        "the `1 + 2` fixture must be provably safe so this test pins gate-over-proof priority"
    );

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "Wasm validation must reject recoverable delivery even for proven-safe operations",
    );
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::RecoverableNumericFailure,
    );
}

#[test]
fn wasm_feature_validation_rejects_reachable_return_error_numeric_ops() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let domains = [
        NumericScalar::Fixed(FixedScalar::I32),
        NumericScalar::Fixed(FixedScalar::U32),
        NumericScalar::Fixed(FixedScalar::F32),
        NumericScalar::Fixed(FixedScalar::F64),
    ];

    for domain in domains {
        let mut expressions = test_expression_store();
        let blocks = numeric_op_blocks(
            &mut expressions,
            10,
            HirNumericOp::ordinary(NumericOperator::Add, domain),
            None,
            ReachableNumericDelivery::Invoke,
        );
        let module = hir_module_with_expressions(
            FunctionId(0),
            vec![function(FunctionId(0), BlockId(0))],
            blocks,
            expressions,
        );

        let diagnostic = wasm_feature_validation_diagnostic(
            &module,
            &type_environment,
            &mut string_table,
            "Wasm validation should reject recoverable checked numeric operations",
        );
        assert_unsupported_feature(
            &diagnostic,
            &mut string_table,
            UnsupportedBackendFeatureReason::RecoverableNumericFailure,
        );
    }
}

#[test]
fn wasm_feature_validation_allows_trap_float_operations_without_f16() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    // Trap-mode float operators are accepted for both exact float domains.
    let domains = [
        NumericScalar::Fixed(FixedScalar::F32),
        NumericScalar::Fixed(FixedScalar::F64),
    ];
    let operators = [
        NumericOperator::Add,
        NumericOperator::Subtract,
        NumericOperator::Multiply,
        NumericOperator::Divide,
        NumericOperator::Remainder,
        NumericOperator::Power,
        NumericOperator::Negate,
    ];

    for domain in domains {
        for operator in operators {
            let mut expressions = test_expression_store();
            let statement = numeric_op_statement(
                &mut expressions,
                10,
                HirNumericOp::ordinary(operator, domain),
                None,
            );
            let module = hir_module_with_expressions(
                FunctionId(0),
                vec![function(FunctionId(0), BlockId(0))],
                vec![block(
                    BlockId(0),
                    vec![statement],
                    HirTerminator::Return(HirValueRange::empty()),
                )],
                expressions,
            );
            let reachability = test_reachability(&module);
            let result = validate_hir_backend_feature_support(
                BackendFeatureValidationInput {
                    hir: &module,
                    reachability: &reachability,
                    target: BackendTarget::Wasm,
                    type_environment: Some(&type_environment),
                },
                &mut string_table,
            );

            assert!(
                result.is_ok(),
                "Wasm should allow trap-mode {operator:?} in {domain:?}"
            );
        }
    }
}

#[test]
fn wasm_feature_validation_keeps_f16_numeric_operations_gated() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let mut expressions = test_expression_store();
    let statement = numeric_op_statement(
        &mut expressions,
        10,
        HirNumericOp::ordinary(NumericOperator::Add, NumericScalar::Fixed(FixedScalar::F16)),
        None,
    );
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![statement],
            HirTerminator::Return(HirValueRange::empty()),
        )],
        expressions,
    );

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "Wasm should gate a synthetic F16 operation domain rather than a promoted F32 operation",
    );
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::CheckedNumericOperations,
    );

    let mut expressions = test_expression_store();
    let blocks = numeric_op_blocks(
        &mut expressions,
        10,
        HirNumericOp::ordinary(NumericOperator::Add, NumericScalar::Fixed(FixedScalar::F16)),
        None,
        ReachableNumericDelivery::Invoke,
    );
    let recoverable = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        blocks,
        expressions,
    );
    let recoverable_diagnostic = wasm_feature_validation_diagnostic(
        &recoverable,
        &type_environment,
        &mut string_table,
        "Wasm should keep an unimplemented F16 domain ahead of recoverable failure delivery",
    );
    assert_unsupported_feature(
        &recoverable_diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::CheckedNumericOperations,
    );
}

#[test]
fn wasm_feature_validation_rejects_f16_range_candidates() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let expressions = test_expression_store();
    let authored_step_span = test_source_span(29);
    let module = range_candidate_module(
        expressions,
        NumericScalar::Fixed(FixedScalar::F16),
        Some(authored_step_span),
    );

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "Wasm should gate a reachable F16 range candidate rather than fail during lowering",
    );
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::CheckedNumericOperations,
    );
    assert_eq!(
        diagnostic.primary_span,
        Some(authored_step_span),
        "the F16 rejection should report the candidate's authored step position"
    );
}

#[test]
fn wasm_feature_validation_allows_f32_range_candidates() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let expressions = test_expression_store();
    let module = range_candidate_module(expressions, NumericScalar::Fixed(FixedScalar::F32), None);

    let reachability = test_reachability(&module);
    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );

    assert!(
        result.is_ok(),
        "Wasm should accept a reachable F32 range candidate"
    );
}

#[test]
fn wasm_feature_validation_rejects_integer_division_on_float_domains() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let mut expressions = test_expression_store();
    let statement = numeric_op_statement(
        &mut expressions,
        10,
        HirNumericOp::ordinary(
            NumericOperator::IntegerDivide,
            NumericScalar::Fixed(FixedScalar::F32),
        ),
        None,
    );
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![statement],
            HirTerminator::Return(HirValueRange::empty()),
        )],
        expressions,
    );

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "Wasm should reject integer division in a float domain",
    );
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::CheckedNumericOperations,
    );
}

#[test]
fn wasm_feature_validation_ignores_unreachable_checked_numeric_ops() {
    let span = None;
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let mut expressions = test_expression_store();
    let statement = numeric_op_statement(&mut expressions, 10, int_mul_op(), span);
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
        ],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![statement],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
        expressions,
    );

    let reachability = test_reachability(&module);
    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );

    assert!(
        result.is_ok(),
        "Wasm validation should ignore unreachable checked numeric operations"
    );
}

#[test]
fn wasm_feature_validation_ignores_unreachable_float_statements() {
    let span = None;
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let mut expressions = test_expression_store();
    let statement = float_statement(
        &mut expressions,
        10,
        ReachableFloatStatementKind::FormatFloat,
        NumericFailureMode::Trap,
        span,
    );
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
        ],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![statement],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
        expressions,
    );

    let reachability = test_reachability(&module);
    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );

    assert!(
        result.is_ok(),
        "Wasm validation should ignore unreachable float statements"
    );
}

#[test]
fn wasm_feature_validation_rejects_reachable_generic_values_with_or_without_span() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let generic_type = type_environment.intern_generic_instance(
        NominalTypeId(0),
        vec![builtin_type_ids::STRING].into_boxed_slice(),
    );
    let spanful = Some(SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::source_start(),
    ));

    for span in [spanful, None] {
        let mut expressions = test_expression_store();
        let value = typed_expression(&mut expressions, generic_type, span);
        let module = hir_module_with_expressions(
            FunctionId(0),
            vec![function(FunctionId(0), BlockId(0))],
            vec![block(
                BlockId(0),
                vec![],
                HirTerminator::Return(append_values(&mut expressions, &[value])),
            )],
            expressions,
        );
        let diagnostic = wasm_feature_validation_diagnostic(
            &module,
            &type_environment,
            &mut string_table,
            "Wasm validation should reject reachable generic runtime values",
        );

        assert_unsupported_feature(
            &diagnostic,
            &mut string_table,
            UnsupportedBackendFeatureReason::GenericRuntimeValues,
        );
        assert_eq!(
            diagnostic.primary_span, span,
            "generic runtime rejection should preserve optional source provenance"
        );
    }
}

#[test]
fn wasm_feature_validation_ignores_unreachable_generic_runtime_values() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let generic_type = type_environment.intern_generic_instance(
        NominalTypeId(0),
        vec![builtin_type_ids::STRING].into_boxed_slice(),
    );
    let mut expressions = test_expression_store();
    let unreachable_value = typed_expression(&mut expressions, generic_type, None);
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
        ],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Return(append_values(&mut expressions, &[unreachable_value])),
            ),
        ],
        expressions,
    );

    let reachability = test_reachability(&module);
    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );

    assert!(
        result.is_ok(),
        "Wasm validation should ignore generic runtime values in unreachable helpers"
    );
}

#[test]
fn wasm_feature_validation_rejects_reachable_canonical_error_values() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let error_type = register_test_builtin_error_type(&mut type_environment);
    let nested_error_type = type_environment.intern_option(error_type);
    let (_, error_member_type) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: PathId::ROOT,
        fields: Box::new([FieldDefinition {
            name: PathId::ROOT,
            type_id: error_type,
            span: None,
        }]),
        generic_parameters: None,
        variants: Box::new([]),
    });
    let authored_span = test_source_span(7);

    let cases = [
        (
            module_returning_expression(error_type, Some(authored_span)),
            Some(authored_span),
        ),
        (module_returning_expression(error_type, None), None),
        (
            module_returning_expression(nested_error_type, Some(authored_span)),
            Some(authored_span),
        ),
        (
            module_returning_expression(error_member_type, Some(authored_span)),
            Some(authored_span),
        ),
    ];

    for (module, expected_span) in cases {
        let diagnostic = wasm_feature_validation_diagnostic(
            &module,
            &type_environment,
            &mut string_table,
            "Wasm should reject reachable values containing the canonical builtin Error type",
        );
        assert_unsupported_feature(
            &diagnostic,
            &mut string_table,
            UnsupportedBackendFeatureReason::ErrorValues,
        );
        assert_eq!(
            diagnostic.primary_span, expected_span,
            "Error-value diagnostics should use the authored reachable occurrence"
        );
    }
}

#[test]
fn wasm_feature_validation_rejects_fallible_control_flow_with_authored_span_and_allows_js() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let _builtin_error_type = register_test_builtin_error_type(&mut type_environment);
    let (_, custom_error_type) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: PathId::ROOT,
        fields: Box::new([]),
        generic_parameters: None,
        variants: Box::new([]),
    });
    let authored_span = test_source_span(13);
    let mut expressions = test_expression_store();
    let success_value = typed_expression(&mut expressions, builtin_type_ids::STRING, None);
    let error_value = typed_expression(&mut expressions, custom_error_type, None);
    let mut branch_module = hir_module_with_expressions(
        FunctionId(0),
        vec![HirFunction {
            return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
                vec![builtin_type_ids::STRING],
                Some(custom_error_type),
            )),
            ..function(FunctionId(0), BlockId(0))
        }],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Invoke {
                    id: HirNodeId(10),
                    span: Some(authored_span),
                    operation: HirFallibleOperation::Call {
                        target: CallTarget::Local(FunctionId(0)),
                        args: HirValueRange::empty(),
                    },
                    success: BlockId(1),
                    success_results: vec![LocalId(1)],
                    failure: BlockId(2),
                    error_result: LocalId(2),
                },
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Return(append_values(&mut expressions, &[success_value])),
            ),
            block(BlockId(2), vec![], HirTerminator::ReturnError(error_value)),
        ],
        expressions,
    );
    branch_module
        .side_table
        .map_terminator_span(BlockId(0), authored_span);

    let diagnostic = wasm_feature_validation_diagnostic(
        &branch_module,
        &type_environment,
        &mut string_table,
        "Wasm should reject reachable fallible flow over a custom error channel",
    );
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::FallibleControlFlow,
    );
    assert_eq!(diagnostic.primary_span, Some(authored_span));

    let reachability = test_reachability(&branch_module);
    let js_result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &branch_module,
            reachability: &reachability,
            target: BackendTarget::Js,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );
    assert!(
        js_result.is_ok(),
        "JS validation should continue to allow reachable fallible control flow"
    );

    for is_error in [false, true] {
        let mut expressions = test_expression_store();
        let terminator = if is_error {
            HirTerminator::ReturnError(typed_expression(&mut expressions, custom_error_type, None))
        } else {
            HirTerminator::Return(HirValueRange::empty())
        };
        let mut module = hir_module_with_expressions(
            FunctionId(0),
            vec![HirFunction {
                return_contract: HirFunctionReturnContract::Returns(
                    CallableReturnShape::from_slots([], Some(custom_error_type)),
                ),
                ..function(FunctionId(0), BlockId(0))
            }],
            vec![block(BlockId(0), vec![], terminator)],
            expressions,
        );
        module
            .side_table
            .map_terminator_span(BlockId(0), authored_span);
        module
            .side_table
            .map_function(Some(authored_span), &module.functions[0]);
        let diagnostic = wasm_feature_validation_diagnostic(
            &module,
            &type_environment,
            &mut string_table,
            "Wasm should reject reachable fallible return terminators",
        );
        assert_unsupported_feature(
            &diagnostic,
            &mut string_table,
            UnsupportedBackendFeatureReason::FallibleControlFlow,
        );
        assert_eq!(diagnostic.primary_span, Some(authored_span));
    }
}

#[test]
fn wasm_feature_validation_keeps_spanless_fallible_sites_and_ignores_unreachable_helpers() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let error_type = register_test_builtin_error_type(&mut type_environment);
    let (_, custom_error_type) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: PathId::ROOT,
        fields: Box::new([]),
        generic_parameters: None,
        variants: Box::new([]),
    });
    let unreachable_span = test_source_span(21);
    let mut expressions = test_expression_store();
    let unreachable_success = typed_expression(&mut expressions, builtin_type_ids::STRING, None);
    let unreachable_error = typed_expression(&mut expressions, error_type, None);
    let mut module = hir_module_with_expressions(
        FunctionId(0),
        vec![
            HirFunction {
                return_contract: HirFunctionReturnContract::Returns(
                    CallableReturnShape::from_slots([], Some(custom_error_type)),
                ),
                ..function(FunctionId(0), BlockId(0))
            },
            HirFunction {
                return_contract: HirFunctionReturnContract::Returns(
                    CallableReturnShape::from_slots(
                        vec![builtin_type_ids::STRING],
                        Some(error_type),
                    ),
                ),
                ..function(FunctionId(1), BlockId(1))
            },
        ],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Invoke {
                    id: HirNodeId(10),
                    span: Some(unreachable_span),
                    operation: HirFallibleOperation::Call {
                        target: CallTarget::Local(FunctionId(1)),
                        args: HirValueRange::empty(),
                    },
                    success: BlockId(2),
                    success_results: vec![LocalId(1)],
                    failure: BlockId(3),
                    error_result: LocalId(2),
                },
            ),
            block(
                BlockId(2),
                vec![],
                HirTerminator::Return(append_values(&mut expressions, &[unreachable_success])),
            ),
            block(
                BlockId(3),
                vec![],
                HirTerminator::ReturnError(unreachable_error),
            ),
        ],
        expressions,
    );
    module
        .side_table
        .map_terminator_span(BlockId(1), unreachable_span);

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "synthetic reachable fallible control flow should still be rejected",
    );
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::FallibleControlFlow,
    );
    assert_eq!(
        diagnostic.primary_span, None,
        "an unreachable authored terminator must not supply provenance for synthetic HIR"
    );

    let mut expressions = test_expression_store();
    let unreachable_error_value =
        typed_expression(&mut expressions, error_type, Some(unreachable_span));
    let mut unreachable_only_module = hir_module_with_expressions(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            HirFunction {
                return_contract: HirFunctionReturnContract::Returns(
                    CallableReturnShape::from_slots([], Some(error_type)),
                ),
                ..function(FunctionId(1), BlockId(1))
            },
        ],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::ReturnError(unreachable_error_value),
            ),
        ],
        expressions,
    );
    unreachable_only_module
        .side_table
        .map_terminator_span(BlockId(1), unreachable_span);
    let reachability = test_reachability(&unreachable_only_module);
    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &unreachable_only_module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );
    assert!(
        result.is_ok(),
        "unreachable Error values and fallible helpers must not block Wasm validation"
    );
}

#[test]
fn wasm_feature_validation_preserves_numeric_and_cast_precedence_over_fallible_flow() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let error_type = register_test_builtin_error_type(&mut type_environment);
    let numeric_result_type = fixed_scalar_type(FixedScalar::I32);
    let mut expressions = test_expression_store();
    let blocks = numeric_op_blocks(
        &mut expressions,
        10,
        int_add_op(),
        None,
        ReachableNumericDelivery::Invoke,
    );
    let numeric_module = hir_module_with_expressions(
        FunctionId(0),
        vec![HirFunction {
            return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
                vec![numeric_result_type],
                Some(error_type),
            )),
            ..function(FunctionId(0), BlockId(0))
        }],
        blocks,
        expressions,
    );
    let numeric_diagnostic = wasm_feature_validation_diagnostic(
        &numeric_module,
        &type_environment,
        &mut string_table,
        "recoverable numeric failure should retain precedence over Error values and fallible terminators",
    );
    assert_unsupported_feature(
        &numeric_diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::RecoverableNumericFailure,
    );

    let cast_result_type = fixed_scalar_type(FixedScalar::I32);
    let mut expressions = test_expression_store();
    let source = fixed_scalar_expression(&mut expressions, FixedScalar::F64);
    let blocks = invoke_blocks(
        HirNodeId(11),
        None,
        HirFallibleOperation::CastOp {
            policy: BuiltinCastPolicyId::NumericConversion {
                source: NumericScalar::Fixed(FixedScalar::F64),
                target: NumericScalar::Fixed(FixedScalar::I32),
            },
            source,
        },
    );
    let fallible_cast_module = hir_module_with_expressions(
        FunctionId(0),
        vec![HirFunction {
            return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
                vec![cast_result_type],
                Some(error_type),
            )),
            ..function(FunctionId(0), BlockId(0))
        }],
        blocks,
        expressions,
    );
    let cast_diagnostic = wasm_feature_validation_diagnostic(
        &fallible_cast_module,
        &type_environment,
        &mut string_table,
        "fallible casts should retain precedence over Error values and fallible terminators",
    );
    assert_unsupported_feature(
        &cast_diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::RuntimeCasts,
    );
}

#[test]
fn backend_feature_validation_allows_direct_fixed_scalar_values() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();

    for scalar in FixedScalar::ALL {
        let module = module_returning_expression(builtin_type_ids::fixed_scalar(scalar), None);
        let reachability = test_reachability(&module);
        let result = validate_hir_backend_feature_support(
            BackendFeatureValidationInput {
                hir: &module,
                reachability: &reachability,
                target: BackendTarget::Wasm,
                type_environment: Some(&type_environment),
            },
            &mut string_table,
        );

        assert!(
            result.is_ok(),
            "direct {scalar:?} values should pass the Wasm shape gate"
        );
    }
}

#[test]
fn backend_feature_validation_allows_ordered_native_call_results() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let slot_types = [
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
        builtin_type_ids::STRING,
    ];
    for count in 0..=slot_types.len() {
        let mut expressions = test_expression_store();
        let values: Vec<_> = slot_types[..count]
            .iter()
            .map(|ty| {
                if *ty == builtin_type_ids::STRING {
                    append_test_expression(
                        &mut expressions,
                        HirExpressionKind::StringLiteral("native result".to_owned()),
                        *ty,
                        ValueKind::Const,
                        None,
                    )
                } else {
                    fixed_scalar_expression(&mut expressions, FixedScalar::I32)
                }
            })
            .collect();
        let locals = slot_types[..count]
            .iter()
            .enumerate()
            .map(|(index, ty)| HirLocal {
                id: LocalId(index as u32),
                ty: *ty,
                mutable: false,
                region: RegionId(0),
                span: None,
            })
            .collect();
        let results = (0..count)
            .map(|index| HirLocalDestination::Define(LocalId(index as u32)))
            .collect();
        let module = hir_module_with_expressions(
            FunctionId(0),
            vec![
                function(FunctionId(0), BlockId(0)),
                HirFunction {
                    return_contract: HirFunctionReturnContract::Returns(
                        CallableReturnShape::from_slots(slot_types[..count].to_vec(), None),
                    ),
                    ..function(FunctionId(1), BlockId(1))
                },
            ],
            vec![
                block_with_locals(
                    BlockId(0),
                    locals,
                    vec![HirStatement {
                        id: HirNodeId(10),
                        span: None,
                        kind: HirStatementKind::Call {
                            target: CallTarget::Local(FunctionId(1)),
                            args: HirValueRange::empty(),
                            results,
                        },
                    }],
                    HirTerminator::Return(HirValueRange::empty()),
                ),
                block(
                    BlockId(1),
                    vec![],
                    HirTerminator::Return(append_values(&mut expressions, &values)),
                ),
            ],
            expressions,
        );
        let reachability = test_reachability(&module);
        let result = validate_hir_backend_feature_support(
            BackendFeatureValidationInput {
                hir: &module,
                reachability: &reachability,
                target: BackendTarget::Wasm,
                type_environment: Some(&type_environment),
            },
            &mut string_table,
        );
        assert!(
            result.is_ok(),
            "Wasm must accept {count} native ordered result slots"
        );
    }
}

#[test]
fn backend_feature_validation_keeps_fixed_scalar_result_channels_out_of_aggregate_gate() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let error_type = register_test_builtin_error_type(&mut type_environment);
    let span = Some(test_source_span(17));

    for scalar in FixedScalar::ALL {
        let success_type = builtin_type_ids::fixed_scalar(scalar);
        let module = module_with_result_channels(
            &[
                success_type,
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ],
            error_type,
            span,
        );
        let diagnostic = wasm_feature_validation_diagnostic(
            &module,
            &type_environment,
            &mut string_table,
            "scalar success slots with an error channel must reach the Error representation gate",
        );
        assert_unsupported_feature(
            &diagnostic,
            &mut string_table,
            UnsupportedBackendFeatureReason::ErrorValues,
        );
        assert_eq!(diagnostic.primary_span, span);
    }

    let aggregate =
        type_environment.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::U32), None);
    let module = module_with_result_channels(
        &[builtin_type_ids::fixed_scalar(FixedScalar::I32), aggregate],
        error_type,
        span,
    );
    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "ordered result slots must not hide unsupported user-aggregate success values",
    );
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::FixedWidthScalarValues,
    );
    assert_eq!(diagnostic.primary_span, span);
}

#[test]
fn backend_feature_validation_rejects_reachable_nested_number_values() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let number_type = type_environment.intern_number(
        NumberScale::new(2).expect("the test Number scale is within the canonical capacity"),
    );
    let number_collection = type_environment.intern_collection(number_type, None);
    let _ = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: PathId::ROOT,
        fields: Box::new([FieldDefinition {
            name: PathId::ROOT,
            type_id: number_collection,
            span: None,
        }]),
        generic_parameters: None,
        variants: Box::new([]),
    });
    let nested_generic_type = type_environment
        .intern_generic_instance(NominalTypeId(0), vec![number_collection].into_boxed_slice());
    let span = SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start());
    let module = module_returning_expression(nested_generic_type, Some(span));

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "Wasm must reject a selected generic nominal whose nested collection carries Dec",
    );
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::NumberValues,
    );
    assert_eq!(diagnostic.primary_span, Some(span));
}

#[test]
fn backend_feature_validation_prefers_authored_number_declaration_over_spanless_local() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let number_type = type_environment.intern_number(
        NumberScale::new(4).expect("the test Number scale is within the canonical capacity"),
    );
    let function = function_with_signature(FunctionId(0), BlockId(0), vec![], number_type);
    let declaration_span = SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start());
    let mut module = hir_module(
        FunctionId(0),
        vec![function.clone()],
        vec![block_with_locals(
            BlockId(0),
            vec![HirLocal {
                id: LocalId(0),
                ty: number_type,
                mutable: false,
                region: RegionId(0),
                span: None,
            }],
            vec![],
            HirTerminator::Return(HirValueRange::empty()),
        )],
    );
    module
        .side_table
        .map_function(Some(declaration_span), &function);

    let diagnostic = feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        BackendTarget::Wasm,
        "Wasm must reject the selected Dec declaration",
    );
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::NumberValues,
    );
    assert_eq!(
        diagnostic.primary_span,
        Some(declaration_span),
        "an authored declaration span must win over an earlier synthetic Dec local"
    );
}

#[test]
fn backend_feature_validation_ignores_number_values_in_unselected_helpers() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let number_type = type_environment
        .intern_number(NumberScale::new(256).expect("the maximum test Number scale is valid"));
    let mut expressions = test_expression_store();
    let unreachable_value = typed_expression(&mut expressions, number_type, None);
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function_with_signature(FunctionId(1), BlockId(1), vec![LocalId(0)], number_type),
        ],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block_with_locals(
                BlockId(1),
                vec![HirLocal {
                    id: LocalId(0),
                    ty: number_type,
                    mutable: false,
                    region: RegionId(0),
                    span: None,
                }],
                vec![],
                HirTerminator::Return(append_values(&mut expressions, &[unreachable_value])),
            ),
        ],
        expressions,
    );
    let reachability = test_reachability(&module);

    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );

    assert!(
        result.is_ok(),
        "Dec in an unselected helper must not block Wasm validation"
    );
}

#[test]
fn backend_feature_validation_rejects_fixed_width_scalars_only_for_wasm() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    // `{F16}?` reaches a fixed-width scalar through option and collection structure.
    let entries =
        type_environment.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::F16), None);
    let optional_entries = type_environment.intern_option(entries);
    let spanful = Some(SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::source_start(),
    ));

    for span in [spanful, None] {
        let module = module_returning_expression(optional_entries, span);
        let reachability = test_reachability(&module);

        for target in [BackendTarget::Wasm, BackendTarget::Js] {
            let result = validate_hir_backend_feature_support(
                BackendFeatureValidationInput {
                    hir: &module,
                    reachability: &reachability,
                    target,
                    type_environment: Some(&type_environment),
                },
                &mut string_table,
            );

            match target {
                BackendTarget::Wasm => {
                    let error = result.expect_err(
                        "Wasm should reject a reachable optional collection of fixed-width values",
                    );
                    let diagnostic = compact_backend_diagnostic(error);
                    assert_unsupported_feature_for_target(
                        &diagnostic,
                        &mut string_table,
                        target,
                        UnsupportedBackendFeatureReason::FixedWidthScalarValues,
                    );
                    assert_eq!(
                        diagnostic.primary_span, span,
                        "fixed-width rejection should preserve optional source provenance"
                    );
                }
                BackendTarget::Js => assert!(
                    result.is_ok(),
                    "JS validation should accept fixed-width values after lowering support"
                ),
            }
        }
    }
}

#[test]
fn backend_feature_validation_rejects_fixed_width_scalars_in_nominal_members() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();

    // A struct field and a choice payload each reach a fixed-width scalar through their member type.
    let ledger_entries =
        type_environment.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::I64), None);
    let (_, ledger_type) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: PathId::ROOT,
        fields: Box::new([FieldDefinition {
            name: PathId::ROOT,
            type_id: ledger_entries,
            span: None,
        }]),
        generic_parameters: None,
        variants: Box::new([]),
    });

    let sample_value =
        type_environment.intern_option(builtin_type_ids::fixed_scalar(FixedScalar::F32));
    let (_, reading_type) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: PathId::ROOT,
        fields: Box::new([]),
        variants: Box::new([CustomVariantDefinition {
            name: string_table.intern("Sample"),
            tag: 0,
            payload: Box::new([FieldDefinition {
                name: PathId::ROOT,
                type_id: sample_value,
                span: None,
            }]),
            span: None,
        }]),
        generic_parameters: None,
    });

    for member_type in [ledger_type, reading_type] {
        let module = module_returning_expression(member_type, None);
        let diagnostic = wasm_feature_validation_diagnostic(
            &module,
            &type_environment,
            &mut string_table,
            "a reachable nominal value whose member type carries a fixed-width scalar must be rejected",
        );

        assert_unsupported_feature(
            &diagnostic,
            &mut string_table,
            UnsupportedBackendFeatureReason::FixedWidthScalarValues,
        );
    }
}

#[test]
fn backend_feature_validation_rejects_fixed_width_return_type_without_an_expression() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let values =
        type_environment.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::U32), None);

    // Generated or synthetic HIR can declare a fixed-width return type with no reachable
    // expression of that type and no recorded source provenance.
    let module = hir_module(
        FunctionId(0),
        vec![function_with_signature(
            FunctionId(0),
            BlockId(0),
            vec![],
            values,
        )],
        vec![block(
            BlockId(0),
            vec![],
            HirTerminator::Return(HirValueRange::empty()),
        )],
    );

    let diagnostic = feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        BackendTarget::Wasm,
        "a reachable return type carrying a fixed-width scalar must be rejected",
    );

    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::FixedWidthScalarValues,
    );
    assert_eq!(
        diagnostic.primary_span, None,
        "synthetic signatures without recorded source provenance stay spanless"
    );
}

#[test]
fn backend_feature_validation_prefers_authored_occurrence_over_synthetic_local_fallback() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let unsupported_type =
        type_environment.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::U32), None);
    let authored_span = SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start());

    for expected_span in [Some(authored_span), None] {
        let mut expressions = test_expression_store();
        let success_values = match expected_span {
            Some(span) => {
                let value = typed_expression(&mut expressions, unsupported_type, Some(span));
                append_values(&mut expressions, &[value])
            }
            None => HirValueRange::empty(),
        };
        let module = hir_module_with_expressions(
            FunctionId(0),
            vec![function(FunctionId(0), BlockId(0))],
            vec![
                block_with_locals(
                    BlockId(0),
                    vec![HirLocal {
                        id: LocalId(0),
                        ty: unsupported_type,
                        mutable: true,
                        region: RegionId(0),
                        span: None,
                    }],
                    vec![],
                    HirTerminator::Invoke {
                        id: HirNodeId(10),
                        span: None,
                        operation: HirFallibleOperation::Call {
                            target: CallTarget::Local(FunctionId(0)),
                            args: HirValueRange::empty(),
                        },
                        success: BlockId(1),
                        success_results: vec![LocalId(0)],
                        failure: BlockId(2),
                        error_result: LocalId(1),
                    },
                ),
                block(BlockId(1), vec![], HirTerminator::Return(success_values)),
                block(
                    BlockId(2),
                    vec![],
                    HirTerminator::Return(HirValueRange::empty()),
                ),
            ],
            expressions,
        );

        let diagnostic = feature_validation_diagnostic(
            &module,
            &type_environment,
            &mut string_table,
            BackendTarget::Wasm,
            "generated unsupported values remain rejected",
        );

        assert_unsupported_feature(
            &diagnostic,
            &mut string_table,
            UnsupportedBackendFeatureReason::FixedWidthScalarValues,
        );
        assert_eq!(
            diagnostic.primary_span, expected_span,
            "prefer an authored nested span, but keep synthetic-only rejection spanless"
        );
    }
}

#[test]
fn backend_feature_validation_prefers_authored_function_span_over_synthetic_local_fallback() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let values =
        type_environment.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::U32), None);
    let function = function_with_signature(FunctionId(0), BlockId(0), vec![], values);
    let span = SourceSpan::new(SourceId::COMPILATION_ROOT, LocalSpan::source_start());
    let mut module = hir_module(
        FunctionId(0),
        vec![function.clone()],
        vec![block_with_locals(
            BlockId(0),
            vec![HirLocal {
                id: LocalId(0),
                ty: values,
                mutable: false,
                region: RegionId(0),
                span: None,
            }],
            vec![],
            HirTerminator::Return(HirValueRange::empty()),
        )],
    );
    module.side_table.map_function(Some(span), &function);

    let diagnostic = feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        BackendTarget::Wasm,
        "a reachable authored return type carrying a fixed-width scalar must be rejected",
    );

    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::FixedWidthScalarValues,
    );
    assert_eq!(
        diagnostic.primary_span,
        Some(span),
        "an authored signature span should beat an earlier spanless unsupported local fallback"
    );
}

#[test]
fn backend_feature_validation_reports_fixed_width_before_generic_runtime_values() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    // `Box of U8` is both a generic runtime value and a value carrying a fixed-width scalar.
    let box_of_u8 = type_environment.intern_generic_instance(
        NominalTypeId(0),
        vec![builtin_type_ids::fixed_scalar(FixedScalar::U8)].into_boxed_slice(),
    );
    let module = module_returning_expression(box_of_u8, None);

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "a Box of U8 must report the fixed-width scalar reason before the generic runtime reason",
    );

    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::FixedWidthScalarValues,
    );
}

#[test]
fn backend_feature_validation_ignores_unreachable_fixed_width_scalars() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let values =
        type_environment.intern_collection(builtin_type_ids::fixed_scalar(FixedScalar::U8), None);

    // The private helper mentions fixed-width values in its parameter, its local and its return
    // type, but nothing reaches it from the start function.
    let module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function_with_signature(FunctionId(1), BlockId(1), vec![LocalId(0)], values),
        ],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block_with_locals(
                BlockId(1),
                vec![HirLocal {
                    id: LocalId(0),
                    ty: builtin_type_ids::fixed_scalar(FixedScalar::Byte),
                    mutable: false,
                    region: RegionId(0),
                    span: None,
                }],
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let reachability = test_reachability(&module);
    assert_eq!(
        reachability.backend_selection().functions().len(),
        1,
        "the helper must stay outside the reachable selection"
    );

    for target in [BackendTarget::Wasm, BackendTarget::Js] {
        let result = validate_hir_backend_feature_support(
            BackendFeatureValidationInput {
                hir: &module,
                reachability: &reachability,
                target,
                type_environment: Some(&type_environment),
            },
            &mut string_table,
        );

        assert!(
            result.is_ok(),
            "{target:?} should ignore fixed-width values in unreachable helpers"
        );
    }
}

#[test]
fn backend_gate_accepts_default_and_folded_assertion_messages() {
    for target in [BackendTarget::Js, BackendTarget::Wasm] {
        let mut string_table = StringTable::new();
        let mut type_environment = TypeEnvironment::new();
        let option_string = type_environment.intern_option(builtin_type_ids::STRING);

        for evaluation in [
            HirAssertionMessageEvaluation::Default,
            HirAssertionMessageEvaluation::Folded,
        ] {
            let module = assertion_message_module(option_string, evaluation);
            let reachability = test_reachability(&module);
            let result = validate_hir_backend_feature_support(
                BackendFeatureValidationInput {
                    hir: &module,
                    reachability: &reachability,
                    target,
                    type_environment: Some(&type_environment),
                },
                &mut string_table,
            );

            assert!(
                result.is_ok(),
                "{target:?} should accept {evaluation:?} assertion messages"
            );
        }
    }
}

#[test]
fn wasm_gate_rejects_reachable_runtime_assertion_messages() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let option_string = type_environment.intern_option(builtin_type_ids::STRING);
    let module = assertion_message_module(option_string, HirAssertionMessageEvaluation::Runtime);
    let diagnostic = match validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &test_reachability(&module),
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    ) {
        Err(diagnostic) => compact_backend_diagnostic(diagnostic),
        Ok(()) => panic!("Wasm should reject a reachable runtime message"),
    };

    assert_unsupported_feature_for_target(
        &diagnostic,
        &mut string_table,
        BackendTarget::Wasm,
        UnsupportedBackendFeatureReason::RuntimeAssertionMessages,
    );
}

#[test]
fn js_gate_accepts_reachable_runtime_assertion_messages() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let option_string = type_environment.intern_option(builtin_type_ids::STRING);
    let module = assertion_message_module(option_string, HirAssertionMessageEvaluation::Runtime);

    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &test_reachability(&module),
            target: BackendTarget::Js,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );

    assert!(
        result.is_ok(),
        "JavaScript should accept a reachable runtime message"
    );
}

#[test]
fn wasm_feature_validation_ignores_unreachable_runtime_assertion_messages() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let option_string = type_environment.intern_option(builtin_type_ids::STRING);
    let mut expressions = test_expression_store();
    let unreachable_message = assertion_message_expression(
        &mut expressions,
        option_string,
        HirAssertionMessageEvaluation::Runtime,
    );
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
        ],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::AssertFailure {
                    message: unreachable_message,
                    message_evaluation: HirAssertionMessageEvaluation::Runtime,
                },
            ),
        ],
        expressions,
    );

    let reachability = test_reachability(&module);
    assert!(
        reachability.reachable_assertion_messages.is_empty(),
        "the helper assertion must not enter the start-function reachability facts"
    );
    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );

    assert!(
        result.is_ok(),
        "Wasm validation should ignore runtime assertion messages in unreachable helpers"
    );
}

#[test]
fn wasm_feature_validation_accepts_never_call_without_a_result_type() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let expressions = test_expression_store();
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            HirFunction {
                return_contract: HirFunctionReturnContract::Never,
                ..function(FunctionId(1), BlockId(1))
            },
        ],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::NeverCall {
                    target: CallTarget::Local(FunctionId(1)),
                    args: HirValueRange::empty(),
                },
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::RuntimeFailure {
                    message: "halted".to_owned(),
                    cause: None,
                    kind: RuntimeFailureKind::NoMatchFallback,
                },
            ),
        ],
        expressions,
    );

    let reachability = test_reachability(&module);
    let result = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: Some(&type_environment),
        },
        &mut string_table,
    );
    assert!(
        result.is_ok(),
        "Wasm must not reject Never merely because the call has no result type: {result:?}"
    );
}

#[test]
fn wasm_feature_validation_keeps_never_call_argument_diagnostics_at_the_authored_value() {
    let mut string_table = StringTable::new();
    let mut type_environment = TypeEnvironment::new();
    let generic_type = type_environment.intern_generic_instance(
        NominalTypeId(0),
        vec![builtin_type_ids::STRING].into_boxed_slice(),
    );
    let authored_span = test_source_span(11);
    let mut expressions = test_expression_store();
    let value = typed_expression(&mut expressions, generic_type, Some(authored_span));
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            HirFunction {
                return_contract: HirFunctionReturnContract::Never,
                ..function(FunctionId(1), BlockId(1))
            },
        ],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::NeverCall {
                    target: CallTarget::Local(FunctionId(1)),
                    args: append_values(&mut expressions, &[value]),
                },
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::RuntimeFailure {
                    message: "halted".to_owned(),
                    cause: None,
                    kind: RuntimeFailureKind::NoMatchFallback,
                },
            ),
        ],
        expressions,
    );

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "Wasm should inspect NeverCall arguments like ordinary calls",
    );
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::GenericRuntimeValues,
    );
    assert_eq!(
        diagnostic.primary_span,
        Some(authored_span),
        "unsupported NeverCall argument diagnostics must stay at the authored value"
    );
}

#[test]
fn wasm_feature_validation_keeps_never_call_cross_module_diagnostics_at_the_authored_call() {
    let mut string_table = StringTable::new();
    let type_environment = TypeEnvironment::new();
    let expressions = test_expression_store();
    let authored_span = test_source_span(13);
    let origin = crate::compiler_frontend::semantic_identity::OriginFunctionId::new_free(
        crate::compiler_frontend::semantic_identity::StableModuleOriginIdentity::from_portable_path(
            crate::compiler_frontend::semantic_identity::StablePackageIdentity::project_local(
                "never-cross",
            ),
            "".to_owned(),
            crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
        ),
        "remote".to_owned(),
    );
    let mut module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![],
            HirTerminator::NeverCall {
                target: CallTarget::CrossModule(origin),
                args: HirValueRange::empty(),
            },
        )],
        expressions,
    );
    module
        .side_table
        .map_terminator_span(BlockId(0), authored_span);

    let diagnostic = wasm_feature_validation_diagnostic(
        &module,
        &type_environment,
        &mut string_table,
        "Wasm should inspect NeverCall targets like ordinary calls",
    );
    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::CrossModuleCalls,
    );
    assert_eq!(
        diagnostic.primary_span,
        Some(authored_span),
        "unsupported NeverCall target diagnostics must stay at the authored call"
    );
}

#[test]
fn wasm_feature_validation_rejects_never_call_to_a_linked_target_at_the_authored_call() {
    let mut string_table = StringTable::new();
    let expressions = test_expression_store();
    let authored_span = test_source_span(19);
    let origin =
        crate::compiler_frontend::semantic_identity::StableModuleOriginIdentity::from_portable_path(
            crate::compiler_frontend::semantic_identity::StablePackageIdentity::project_local(
                "never-linked",
            ),
            "".to_owned(),
            crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal,
        );
    let private = crate::compiler_frontend::semantic_identity::ModulePrivateExecutableIdentity::new(
        origin,
        "provider.moth".to_owned(),
        crate::compiler_frontend::semantic_identity::ModulePrivateExecutableCategory::FreeFunction,
        "halt".to_owned(),
        None,
    );
    let mut module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![],
            HirTerminator::NeverCall {
                target: CallTarget::ModulePrivate(private),
                args: HirValueRange::empty(),
            },
        )],
        expressions,
    );
    module
        .side_table
        .map_terminator_span(BlockId(0), authored_span);
    let reachability = test_reachability(&module);

    let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
    let error = validate_hir_linked_function_targets(
        BackendFeatureValidationInput {
            hir: &module,
            reachability: &reachability,
            target: BackendTarget::Wasm,
            type_environment: None,
        },
        &mut diagnostic_strings,
    )
    .expect_err("Wasm cannot lower a linked Never-call target");
    let diagnostic = compact_backend_diagnostic(error);

    assert_unsupported_feature(
        &diagnostic,
        &mut string_table,
        UnsupportedBackendFeatureReason::LinkedFunctionTargets,
    );
    assert_eq!(
        diagnostic.primary_span,
        Some(authored_span),
        "linked Never-call target diagnostics must stay at the authored call"
    );
}

#[test]
fn js_only_scalar_mapping_reports_unsupported_wasm_at_the_selected_call() {
    let mut strings = StringTable::new();
    let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut strings);
    let registry = ExternalPackageRegistry::new().with_test_packages_for_integration();
    let (declaration, _) = registry
        .resolve_package_function("@core/scalars", "second")
        .expect("test scalar declaration");
    let scalar = NumericScalar::Fixed(FixedScalar::I64);
    let instance = registry.scalar_instance_id(declaration, &[scalar]).unwrap();
    let span = test_source_span(23);
    let mut selected = HirReachability::default();
    selected
        .reachable_external_calls
        .push(ReachableExternalCall {
            function_id: instance,
            first_operand_type: Some(builtin_type_ids::fixed_scalar(FixedScalar::I64)),
            generated_collection_call: false,
            span: Some(span),
        });

    validate_hir_external_package_support(
        &selected,
        &registry,
        &[],
        BackendTarget::Js,
        &mut diagnostic_strings,
    )
    .expect("I64 projection has a JavaScript mapping");
    let error = validate_hir_external_package_support(
        &selected,
        &registry,
        &[],
        BackendTarget::Wasm,
        &mut diagnostic_strings,
    )
    .expect_err("the I32 Wasm projection must not admit the I64 instance");
    let diagnostic = compact_backend_diagnostic(error);
    assert_eq!(
        diagnostic.compact.first().unwrap().descriptor().code,
        "MOTH-RULE-0058"
    );
    assert_eq!(diagnostic.primary_span, Some(span));
}

#[test]
fn byte_encoding_target_checks_accept_js_and_reject_only_reachable_wasm_calls() {
    use crate::compiler_frontend::hir::validate_hir_module;
    use crate::compiler_frontend::tests::hir_fixture_support::lower_hir;
    use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;

    let registry = ExternalPackageRegistry::new();
    for (body, member) in [
        ("data ~[Byte] = [0, 0]\n    ~data.push_le(word)", "push_le"),
        (
            "data ~[2 Byte] = []\n    ~data.push_be(word) catch {}",
            "push_be",
        ),
        (
            "data ~[Byte] = [0, 0]\n    ~data.set_le(0, word) catch {}",
            "set_le",
        ),
        (
            "data [2 Byte] = [0, 0]\n    value U16 = data.get_be(0) catch then word",
            "get_be",
        ),
    ] {
        let nested_body = body.replace('\n', "\n    ");
        for (selected, source) in [
            (
                true,
                format!("probe {{word U16:\n    {body}\n}}\nprobe(42)\n"),
            ),
            (
                false,
                format!(
                    "probe {{word U16:\n    if false {{\n        {nested_body}\n    }}\n}}\nprobe(42)\n"
                ),
            ),
            (false, format!("probe {{word U16:\n    {body}\n}}\n")),
        ] {
            let (ast, mut paths, mut strings) = parse_single_file_ast(&source);
            let lowered = lower_hir(ast, &mut strings, &mut paths, &registry);
            validate_hir_module(&lowered, &lowered.type_environment, &registry)
                .expect("byte calls must form valid semantic HIR independently of target");
            let reachable = test_reachability(&lowered);
            for target in [BackendTarget::Js, BackendTarget::Wasm] {
                let result = validate_hir_external_package_support(
                    &reachable,
                    &registry,
                    &[],
                    target,
                    &mut DiagnosticStringBuilder::new(&mut strings),
                );
                if target == BackendTarget::Js || !selected {
                    result.expect("JS supports byte calls and removed calls need no adapter");
                    continue;
                }
                let error = compact_backend_diagnostic(
                    result.expect_err("Wasm byte execution is not available"),
                );
                assert_unsupported_feature_for_target(
                    &error,
                    &mut strings,
                    target,
                    UnsupportedBackendFeatureReason::ByteEncoding,
                );
                let span = error
                    .primary_span
                    .and_then(|span| span.local().inline_range())
                    .expect("the gate must identify the authored byte call");
                assert_eq!(span.start() as usize, source.find(member).unwrap());
            }
        }
    }
}

#[test]
fn wasm_feature_validation_rejects_host_never_call_at_the_authored_call() {
    let mut string_table = StringTable::new();
    let expressions = test_expression_store();
    let authored_span = test_source_span(23);
    let mut registry = ExternalPackageRegistry::new();
    let external = registry
        .register_function(ExternalFunctionDef {
            name: "exit_now".to_owned(),
            parameters: vec![],
            return_contract: external_never(),
            const_eval: None,
            numeric_contract: ExternalNumericContract::Unknown,
            suspension: ExternalSuspension::Unknown,
            lowerings: ExternalFunctionLowerings::default(),
        })
        .expect("host Never function should register");
    let mut module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![],
            HirTerminator::NeverCall {
                target: CallTarget::Local(FunctionId(0)),
                args: HirValueRange::empty(),
            },
        )],
        expressions,
    );
    module
        .side_table
        .map_terminator_span(BlockId(0), authored_span);
    let block = module
        .blocks
        .iter_mut()
        .find(|block| block.id == BlockId(0))
        .expect("the terminating block should resolve");
    let HirTerminator::NeverCall { target, .. } = &mut block.terminator else {
        unreachable!("the fixture terminator is a NeverCall")
    };
    *target = CallTarget::External(external);
    let reachability = test_reachability(&module);
    assert_eq!(
        reachability.reachable_external_calls.len(),
        1,
        "reachability should record the host Never call as an ordinary call site"
    );
    assert_eq!(
        reachability.reachable_external_calls[0].span,
        Some(authored_span),
        "the host Never call site should retain the terminator span"
    );

    let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
    let error = validate_hir_external_package_support(
        &reachability,
        &registry,
        &[],
        BackendTarget::Wasm,
        &mut diagnostic_strings,
    )
    .expect_err("Wasm has no lowerable host Never function");
    let diagnostic = compact_backend_diagnostic(error);
    let compact = diagnostic
        .compact
        .first()
        .expect("unsupported external diagnostic should be compacted");

    assert_eq!(compact.descriptor().code, "MOTH-RULE-0058");
    assert_eq!(
        diagnostic.primary_span,
        Some(authored_span),
        "unsupported host Never-call diagnostics must stay at the authored call"
    );
}

struct BackendFeatureDiagnostic {
    compact: CompactDiagnosticBagForTest,
    primary_span: Option<SourceSpan>,
}

fn compact_backend_diagnostic(diagnostic: DiagnosticDraft) -> BackendFeatureDiagnostic {
    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let primary_span = match compact
        .first()
        .expect("unsupported-feature diagnostic should be compacted")
        .primary_site()
    {
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Absent => None,
        crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Local(span)
        | crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Foreign {
            span,
            ..
        } => Some(span),
    };
    BackendFeatureDiagnostic {
        compact,
        primary_span,
    }
}

fn wasm_feature_validation_diagnostic(
    module: &HirModule,
    type_environment: &TypeEnvironment,
    string_table: &mut StringTable,
    expectation: &str,
) -> BackendFeatureDiagnostic {
    feature_validation_diagnostic(
        module,
        type_environment,
        string_table,
        BackendTarget::Wasm,
        expectation,
    )
}

fn feature_validation_diagnostic(
    module: &HirModule,
    type_environment: &TypeEnvironment,
    string_table: &mut StringTable,
    target: BackendTarget,
    expectation: &str,
) -> BackendFeatureDiagnostic {
    let reachability = test_reachability(module);
    let error = validate_hir_backend_feature_support(
        BackendFeatureValidationInput {
            hir: module,
            reachability: &reachability,
            target,
            type_environment: Some(type_environment),
        },
        string_table,
    )
    .expect_err(expectation);

    compact_backend_diagnostic(error)
}

fn test_reachability(
    module: &HirModule,
) -> crate::compiler_frontend::hir::reachability::HirReachability {
    let facts = collect_module_function_link_facts(module)
        .expect("test HIR should produce function link facts");
    collect_reachability_from_function_link_facts(
        &facts,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect("test HIR should produce entry reachability")
}

fn assert_unsupported_feature(
    diagnostic: &BackendFeatureDiagnostic,
    string_table: &mut StringTable,
    expected_reason: UnsupportedBackendFeatureReason,
) {
    assert_unsupported_feature_for_target(
        diagnostic,
        string_table,
        BackendTarget::Wasm,
        expected_reason,
    );
}

fn assert_unsupported_feature_for_target(
    diagnostic: &BackendFeatureDiagnostic,
    string_table: &mut StringTable,
    target: BackendTarget,
    expected_reason: UnsupportedBackendFeatureReason,
) {
    let diagnostic = diagnostic
        .compact
        .first()
        .expect("unsupported-feature diagnostic should be compacted");
    assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0064");
    let facts = diagnostic
        .family_view::<UnsupportedBackendFeatureView>()
        .expect("unsupported-feature diagnostic should retain typed facts");
    assert_eq!(facts.backend_name, string_table.intern(target.as_str()));
    assert_eq!(facts.reason, expected_reason);
}

fn assertion_message_module(
    option_string: crate::compiler_frontend::datatypes::ids::TypeId,
    evaluation: HirAssertionMessageEvaluation,
) -> HirModule {
    let mut expressions = test_expression_store();
    let message = assertion_message_expression(&mut expressions, option_string, evaluation);
    hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![],
            HirTerminator::AssertFailure {
                message,
                message_evaluation: evaluation,
            },
        )],
        expressions,
    )
}

fn assertion_message_expression(
    expressions: &mut HirExpressionStore,
    option_string: crate::compiler_frontend::datatypes::ids::TypeId,
    evaluation: HirAssertionMessageEvaluation,
) -> HirValueId {
    match evaluation {
        HirAssertionMessageEvaluation::Default => {
            let fields = expressions
                .append_variant_fields(&[], None)
                .expect("empty option fields should fit the backend fixture store");
            append_test_expression(
                expressions,
                HirExpressionKind::VariantConstruct {
                    carrier: HirVariantCarrier::Option,
                    variant_index: 0,
                    fields,
                },
                option_string,
                ValueKind::Const,
                None,
            )
        }
        HirAssertionMessageEvaluation::Folded | HirAssertionMessageEvaluation::Runtime => {
            let value_kind = if matches!(evaluation, HirAssertionMessageEvaluation::Folded) {
                ValueKind::Const
            } else {
                ValueKind::RValue
            };
            let value = append_test_expression(
                expressions,
                HirExpressionKind::StringLiteral("folded".to_owned()),
                builtin_type_ids::STRING,
                value_kind,
                None,
            );
            let fields = expressions
                .append_variant_fields(&[HirVariantField { name: None, value }], None)
                .expect("one option field should fit the backend fixture store");
            append_test_expression(
                expressions,
                HirExpressionKind::VariantConstruct {
                    carrier: HirVariantCarrier::Option,
                    variant_index: 1,
                    fields,
                },
                option_string,
                ValueKind::RValue,
                None,
            )
        }
    }
}

fn hir_module(
    start_function: FunctionId,
    functions: Vec<HirFunction>,
    blocks: Vec<HirBlock>,
) -> HirModule {
    hir_module_with_expressions(start_function, functions, blocks, test_expression_store())
}

fn hir_module_with_expressions(
    start_function: FunctionId,
    functions: Vec<HirFunction>,
    blocks: Vec<HirBlock>,
    mut expressions: HirExpressionStore,
) -> HirModule {
    expressions.freeze();
    let mut module = HirModule::new();
    module.expressions = expressions;
    module.start_function = Some(start_function);
    module.functions = functions;
    module.blocks = blocks;
    for function in &module.functions {
        module
            .function_provenance
            .insert(function.id, Default::default());
    }
    module
}

fn function(id: FunctionId, entry: BlockId) -> HirFunction {
    function_with_signature(id, entry, vec![], builtin_type_ids::NONE)
}

fn function_with_signature(
    id: FunctionId,
    entry: BlockId,
    params: Vec<LocalId>,
    return_type: TypeId,
) -> HirFunction {
    HirFunction {
        id,
        entry,
        params,
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            (return_type != builtin_type_ids::NONE).then_some(return_type),
            None,
        )),
    }
}

fn mutable_parameter_module(
    parameter_type: TypeId,
    parameter_mutable: bool,
    parameter_span: Option<SourceSpan>,
    helper_reachable: bool,
    include_mutable_local: bool,
) -> HirModule {
    let mut expressions = test_expression_store();
    let mut start_statements = Vec::new();
    if helper_reachable {
        let argument = typed_expression(&mut expressions, parameter_type, None);
        let args = expressions
            .append_values(&[argument], None)
            .expect("one backend fixture argument should fit its HIR store");
        start_statements.push(HirStatement {
            id: HirNodeId(10),
            kind: HirStatementKind::Call {
                target: CallTarget::Local(FunctionId(1)),
                args,
                results: vec![],
            },
            span: None,
        });
    }

    let mut helper_locals = vec![HirLocal {
        id: LocalId(1),
        ty: parameter_type,
        mutable: parameter_mutable,
        region: RegionId(0),
        span: parameter_span,
    }];
    if include_mutable_local {
        helper_locals.push(HirLocal {
            id: LocalId(2),
            ty: fixed_scalar_type(FixedScalar::I32),
            mutable: true,
            region: RegionId(0),
            span: Some(test_source_span(67)),
        });
    }

    hir_module_with_expressions(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function_with_signature(
                FunctionId(1),
                BlockId(1),
                vec![LocalId(1)],
                builtin_type_ids::NONE,
            ),
        ],
        vec![
            block(
                BlockId(0),
                start_statements,
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block_with_locals(
                BlockId(1),
                helper_locals,
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
        expressions,
    )
}

fn mutable_local_write_module(
    helper_reachable: bool,
    destination_mutable: bool,
    destination_span: Option<SourceSpan>,
    writes: Vec<(HirWriteTarget, ValueKind, Option<SourceSpan>)>,
) -> HirModule {
    let mut expressions = test_expression_store();
    let mut start_statements = Vec::new();
    if helper_reachable {
        start_statements.push(HirStatement {
            id: HirNodeId(10),
            kind: HirStatementKind::Call {
                target: CallTarget::Local(FunctionId(1)),
                args: HirValueRange::empty(),
                results: vec![],
            },
            span: None,
        });
    }

    let helper_statements = writes
        .into_iter()
        .enumerate()
        .map(|(index, (target, value_kind, span))| {
            let expression_kind = match value_kind {
                ValueKind::Place | ValueKind::RValue => {
                    HirExpressionKind::Load(HirPlace::local(LocalId(1)))
                }
                ValueKind::Const => HirExpressionKind::FixedScalar(
                    FixedScalarValue::signed(FixedScalar::I32, 2).expect("2 fits I32"),
                ),
            };
            let value = append_test_expression(
                &mut expressions,
                expression_kind,
                fixed_scalar_type(FixedScalar::I32),
                value_kind,
                span,
            );

            HirStatement {
                id: HirNodeId(
                    20 + u32::try_from(index).expect("backend write fixture fits HIR node IDs"),
                ),
                kind: HirStatementKind::Write { target, value },
                span,
            }
        })
        .collect();

    hir_module_with_expressions(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function_with_signature(FunctionId(1), BlockId(1), vec![], builtin_type_ids::NONE),
        ],
        vec![
            block(
                BlockId(0),
                start_statements,
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block_with_locals(
                BlockId(1),
                vec![
                    HirLocal {
                        id: LocalId(1),
                        ty: fixed_scalar_type(FixedScalar::I32),
                        mutable: true,
                        region: RegionId(0),
                        span: None,
                    },
                    HirLocal {
                        id: LocalId(2),
                        ty: fixed_scalar_type(FixedScalar::I32),
                        mutable: destination_mutable,
                        region: RegionId(0),
                        span: destination_span,
                    },
                ],
                helper_statements,
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
        expressions,
    )
}

fn block(id: BlockId, statements: Vec<HirStatement>, terminator: HirTerminator) -> HirBlock {
    block_with_locals(id, vec![], statements, terminator)
}

fn block_with_locals(
    id: BlockId,
    locals: Vec<HirLocal>,
    statements: Vec<HirStatement>,
    terminator: HirTerminator,
) -> HirBlock {
    HirBlock {
        id,
        region: RegionId(0),
        locals,
        statements,
        terminator,
    }
}

/// Builds a module whose entry block contains one binary-float range candidate.
///
/// WHY: the Wasm range-candidate precision gate is a reachable-statement scan, so the test needs
///      a well-formed candidate statement, not only a scalar domain.
fn range_candidate_module(
    mut expressions: HirExpressionStore,
    scalar: NumericScalar,
    span: Option<SourceSpan>,
) -> HirModule {
    let NumericScalar::Fixed(fixed_scalar) = scalar else {
        unreachable!("range candidate test helper requires a fixed binary-float domain");
    };
    let scalar_type = builtin_type_ids::fixed_scalar(fixed_scalar);
    let current = fixed_scalar_expression(&mut expressions, fixed_scalar);
    let step = fixed_scalar_expression(&mut expressions, fixed_scalar);
    let end = fixed_scalar_expression(&mut expressions, fixed_scalar);
    let statement = HirStatement {
        id: HirNodeId(10),
        span,
        kind: HirStatementKind::RangeCandidate {
            current,
            step,
            end,
            inclusive: false,
            domain: scalar,
            candidate_result: HirLocalDestination::Define(LocalId(0)),
            in_range_result: HirLocalDestination::Define(LocalId(1)),
        },
    };

    hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block_with_locals(
            BlockId(0),
            vec![
                HirLocal {
                    id: LocalId(0),
                    ty: scalar_type,
                    mutable: false,
                    region: RegionId(0),
                    span: None,
                },
                HirLocal {
                    id: LocalId(1),
                    ty: builtin_type_ids::BOOL,
                    mutable: false,
                    region: RegionId(0),
                    span: None,
                },
            ],
            vec![statement],
            HirTerminator::Return(HirValueRange::empty()),
        )],
        expressions,
    )
}

fn numeric_op_statement(
    expressions: &mut HirExpressionStore,
    id: u32,
    op: HirNumericOp,
    span: Option<SourceSpan>,
) -> HirStatement {
    numeric_statement_with_mode(expressions, id, op, span, NumericFailureMode::Trap)
}

fn numeric_statement_with_mode(
    expressions: &mut HirExpressionStore,
    id: u32,
    op: HirNumericOp,
    span: Option<SourceSpan>,
    failure_mode: NumericFailureMode,
) -> HirStatement {
    let left = bounded_numeric_scalar_expression(expressions, op.domain);
    let operands = if op.operator.is_unary() {
        HirNumericOperands::Unary { operand: left }
    } else {
        HirNumericOperands::Binary {
            left,
            right: bounded_numeric_scalar_expression(expressions, op.domain),
        }
    };

    HirStatement {
        id: HirNodeId(id),
        kind: HirStatementKind::NumericOp {
            op,
            failure_mode,
            operands,
            result: HirLocalDestination::Define(LocalId(9000)),
        },
        span,
    }
}

fn numeric_op_blocks(
    expressions: &mut HirExpressionStore,
    id: u32,
    op: HirNumericOp,
    span: Option<SourceSpan>,
    delivery: ReachableNumericDelivery,
) -> Vec<HirBlock> {
    match delivery {
        ReachableNumericDelivery::Statement(mode) => vec![block(
            BlockId(0),
            vec![numeric_statement_with_mode(expressions, id, op, span, mode)],
            HirTerminator::Return(HirValueRange::empty()),
        )],
        ReachableNumericDelivery::Invoke => {
            let left = bounded_numeric_scalar_expression(expressions, op.domain);
            let operands = if op.operator.is_unary() {
                HirNumericOperands::Unary { operand: left }
            } else {
                HirNumericOperands::Binary {
                    left,
                    right: bounded_numeric_scalar_expression(expressions, op.domain),
                }
            };
            invoke_blocks(
                HirNodeId(id),
                span,
                HirFallibleOperation::NumericOp { op, operands },
            )
        }
    }
}

fn invoke_blocks(
    id: HirNodeId,
    span: Option<SourceSpan>,
    operation: HirFallibleOperation,
) -> Vec<HirBlock> {
    vec![
        block(
            BlockId(0),
            vec![],
            HirTerminator::Invoke {
                id,
                span,
                operation,
                success: BlockId(1),
                success_results: vec![LocalId(9000)],
                failure: BlockId(2),
                error_result: LocalId(9001),
            },
        ),
        block(
            BlockId(1),
            vec![],
            HirTerminator::Return(HirValueRange::empty()),
        ),
        block(
            BlockId(2),
            vec![],
            HirTerminator::RuntimeFailure {
                message: "unhandled fixture failure".to_owned(),
                cause: None,
                kind: RuntimeFailureKind::NoMatchFallback,
            },
        ),
    ]
}

fn bounded_numeric_scalar_expression(
    expressions: &mut HirExpressionStore,
    domain: NumericScalar,
) -> HirValueId {
    let NumericScalar::Fixed(scalar) = domain else {
        unreachable!(
            "bounded numeric test helper cannot construct a lazy Number literal without a TypeEnvironment",
        );
    };

    append_test_expression(
        expressions,
        HirExpressionKind::FixedScalar(fixed_scalar_value(scalar)),
        builtin_type_ids::fixed_scalar(scalar),
        ValueKind::Const,
        None,
    )
}

fn numeric_cast_expression(
    expressions: &mut HirExpressionStore,
    source_domain: NumericScalar,
    target_domain: NumericScalar,
) -> HirValueId {
    let source = bounded_numeric_scalar_expression(expressions, source_domain);
    append_test_expression(
        expressions,
        HirExpressionKind::Cast {
            source,
            policy: BuiltinCastPolicyId::NumericConversion {
                source: source_domain,
                target: target_domain,
            },
        },
        bounded_numeric_scalar_type_id(target_domain),
        ValueKind::RValue,
        None,
    )
}

fn bounded_numeric_scalar_type_id(domain: NumericScalar) -> TypeId {
    match domain {
        NumericScalar::Fixed(scalar) => builtin_type_ids::fixed_scalar(scalar),
        NumericScalar::Number(_) => unreachable!(
            "bounded numeric test helper cannot resolve a lazy Number TypeId without a TypeEnvironment",
        ),
    }
}

/// Deterministic `TypeId` for one exact fixed scalar in these fixtures.
fn fixed_scalar_type(scalar: FixedScalar) -> TypeId {
    builtin_type_ids::fixed_scalar(scalar)
}

fn fixed_scalar_expression(
    expressions: &mut HirExpressionStore,
    scalar: FixedScalar,
) -> HirValueId {
    append_test_expression(
        expressions,
        HirExpressionKind::FixedScalar(fixed_scalar_value(scalar)),
        builtin_type_ids::fixed_scalar(scalar),
        ValueKind::Const,
        None,
    )
}

fn fixed_scalar_value(scalar: FixedScalar) -> FixedScalarValue {
    match scalar {
        FixedScalar::I8 | FixedScalar::I16 | FixedScalar::I32 | FixedScalar::I64 => {
            FixedScalarValue::signed(scalar, 1).expect("one fits every signed fixed scalar")
        }
        FixedScalar::U8
        | FixedScalar::U16
        | FixedScalar::U32
        | FixedScalar::U64
        | FixedScalar::Byte => {
            FixedScalarValue::unsigned(scalar, 1).expect("one fits every unsigned fixed scalar")
        }
        FixedScalar::F16 | FixedScalar::F32 | FixedScalar::F64 => {
            FixedScalarValue::binary_float(scalar, 1.5)
                .expect("1.5 is a finite fixed binary-float value")
        }
    }
}

fn int_add_op() -> HirNumericOp {
    HirNumericOp::ordinary(NumericOperator::Add, NumericScalar::Fixed(FixedScalar::I32))
}

fn int_mul_op() -> HirNumericOp {
    HirNumericOp::ordinary(
        NumericOperator::Multiply,
        NumericScalar::Fixed(FixedScalar::I32),
    )
}

fn float_statement(
    expressions: &mut HirExpressionStore,
    id: u32,
    kind: ReachableFloatStatementKind,
    failure_mode: NumericFailureMode,
    span: Option<SourceSpan>,
) -> HirStatement {
    let source = append_test_expression(
        expressions,
        HirExpressionKind::FixedScalar(
            FixedScalarValue::binary_float(FixedScalar::F64, 1.5)
                .expect("1.5 is a finite F64 value"),
        ),
        fixed_scalar_type(FixedScalar::F64),
        ValueKind::Const,
        None,
    );
    let result = LocalId(9000);

    HirStatement {
        id: HirNodeId(id),
        kind: match kind {
            ReachableFloatStatementKind::FormatFloat => HirStatementKind::FormatFloat {
                source,
                failure_mode,
                result: HirLocalDestination::Define(result),
            },
            ReachableFloatStatementKind::ValidateFloat => HirStatementKind::ValidateFloat {
                source,
                failure_mode,
                result: HirLocalDestination::Define(result),
            },
        },
        span,
    }
}

fn float_invoke_blocks(
    expressions: &mut HirExpressionStore,
    id: u32,
    kind: ReachableFloatStatementKind,
    span: Option<SourceSpan>,
) -> Vec<HirBlock> {
    let source = fixed_scalar_expression(expressions, FixedScalar::F64);
    let operation = match kind {
        ReachableFloatStatementKind::FormatFloat => HirFallibleOperation::FormatFloat { source },
        ReachableFloatStatementKind::ValidateFloat => {
            HirFallibleOperation::ValidateFloat { source }
        }
    };
    invoke_blocks(HirNodeId(id), span, operation)
}

/// Builds a value expression carrying the semantic type a gate has to classify.
fn typed_expression(
    expressions: &mut HirExpressionStore,
    ty: TypeId,
    span: Option<SourceSpan>,
) -> HirValueId {
    append_test_expression(
        expressions,
        HirExpressionKind::Load(HirPlace::local(LocalId(9002))),
        ty,
        ValueKind::RValue,
        span,
    )
}

/// Builds a module whose reachable start function returns one expression of `ty`.
fn module_returning_expression(ty: TypeId, span: Option<SourceSpan>) -> HirModule {
    let mut expressions = test_expression_store();
    let value = typed_expression(&mut expressions, ty, span);
    hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![],
            HirTerminator::Return(append_values(&mut expressions, &[value])),
        )],
        expressions,
    )
}

fn module_with_result_channels(
    returns: &[TypeId],
    error_return: TypeId,
    span: Option<SourceSpan>,
) -> HirModule {
    let mut expressions = test_expression_store();
    let values: Vec<_> = returns
        .iter()
        .map(|ty| typed_expression(&mut expressions, *ty, span))
        .collect();
    let mut module = hir_module_with_expressions(
        FunctionId(0),
        vec![HirFunction {
            return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
                returns.to_vec(),
                Some(error_return),
            )),
            ..function(FunctionId(0), BlockId(0))
        }],
        vec![block(
            BlockId(0),
            vec![],
            HirTerminator::Return(append_values(&mut expressions, &values)),
        )],
        expressions,
    );
    module.side_table.map_function(span, &module.functions[0]);
    module
}

/// Registers the canonical builtin Error shape (String `message`, U32 `code`) so type-shape
/// gates exercise the real builtin representation, including its fixed-width `code` field.
fn register_test_builtin_error_type(type_environment: &mut TypeEnvironment) -> TypeId {
    let (_, error_type) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: PathId::ROOT,
        fields: Box::new([
            FieldDefinition {
                name: PathId::ROOT,
                type_id: builtin_type_ids::STRING,
                span: None,
            },
            FieldDefinition {
                name: PathId::ROOT,
                type_id: builtin_type_ids::fixed_scalar(FixedScalar::U32),
                span: None,
            },
        ]),
        generic_parameters: None,
        variants: Box::new([]),
    });
    type_environment
        .register_canonical_identity(
            CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error),
            error_type,
        )
        .expect("synthetic Error type should receive the builtin canonical identity");
    error_type
}

fn test_source_span(start: u32) -> SourceSpan {
    let mut extended_spans = ExtendedSpanBuilder::default();
    let local_span = LocalSpan::exact(start, 1, &mut extended_spans)
        .expect("small test source ranges should fit inline");
    SourceSpan::new(SourceId::COMPILATION_ROOT, local_span)
}

fn module_returning_cast_expression(
    mut expressions: HirExpressionStore,
    expression: HirValueId,
    return_type: TypeId,
) -> HirModule {
    hir_module_with_expressions(
        FunctionId(0),
        vec![function_with_signature(
            FunctionId(0),
            BlockId(0),
            vec![],
            return_type,
        )],
        vec![block(
            BlockId(0),
            vec![],
            HirTerminator::Return(append_values(&mut expressions, &[expression])),
        )],
        expressions,
    )
}

fn append_values(expressions: &mut HirExpressionStore, values: &[HirValueId]) -> HirValueRange {
    expressions
        .append_values(values, None)
        .expect("backend fixture return values should fit their HIR store")
}

fn append_test_expression(
    expressions: &mut HirExpressionStore,
    kind: HirExpressionKind,
    ty: TypeId,
    value_kind: ValueKind,
    span: Option<SourceSpan>,
) -> HirValueId {
    expressions
        .append_expression(HirExpression {
            kind,
            ty,
            value_kind,
            region: RegionId(0),
            span,
        })
        .expect("bounded backend fixture expressions should fit their HIR store")
}

fn test_expression_store() -> HirExpressionStore {
    HirExpressionStore::default()
}
