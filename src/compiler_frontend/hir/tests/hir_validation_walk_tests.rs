//! Same-instance retry tests for the iterative HIR expression walk.
//!
//! WHAT: validates one expression twice through a single `HirValidator`, so the second walk starts
//! from whatever state the first walk left behind.
//! WHY: a failed walk must clear every active row and drain its pending frames. A row left marked
//! would make the retry report a false cycle, so the retry has to reproduce the first diagnostic.

use super::HirValidator;
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::hir::expressions::{
    HirExpressionKind, HirVariantCarrier, HirVariantField, OPTION_SOME_VARIANT_INDEX, ValueKind,
};
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::hir::operators::{HirBinOp, HirUnaryOp};
use crate::compiler_frontend::hir::tests::{
    append_hir_expression, minimal_lowered_hir_module, start_entry_block_index,
};

#[test]
fn validator_clears_consecutive_not_rows_after_dangling_child_error() {
    let (_string_table, mut module, type_environment) = minimal_lowered_hir_module();
    let entry_block_index = start_entry_block_index(&module);
    let entry_region = module.blocks[entry_block_index].region;
    let mut expression_id = HirValueId(u32::MAX);
    for _ in 0..3 {
        expression_id = append_hir_expression(
            &mut module,
            HirExpressionKind::UnaryOp {
                op: HirUnaryOp::Not,
                operand: expression_id,
            },
            builtin_type_ids::BOOL,
            entry_region,
            ValueKind::RValue,
        );
    }

    let external_packages = ExternalPackageRegistry::new();
    let mut validator = HirValidator::new(&module, &type_environment, &external_packages);
    validator
        .collect_definition_ids()
        .expect("test module definition IDs should validate");
    let first_error = validator
        .validate_expression(expression_id, None)
        .expect_err("validator should reject the dangling child after entering three Not rows");
    let second_error = validator
        .validate_expression(expression_id, None)
        .expect_err("retry should reach the dangling child after clearing every entered Not row");

    assert_eq!(
        first_error.kind,
        InfrastructureFailureKind::HirTransformation
    );
    assert!(first_error.message.contains("Invalid expression id"));
    assert_eq!(
        second_error.kind,
        InfrastructureFailureKind::HirTransformation
    );
    assert!(second_error.message.contains("Invalid expression id"));
    assert_eq!(second_error.message, first_error.message);
}

#[test]
fn validator_rejects_self_cycle_through_range_row() {
    let (_string_table, mut module, type_environment) = minimal_lowered_hir_module();
    let entry_block_index = start_entry_block_index(&module);
    let entry_region = module.blocks[entry_block_index].region;
    let leaf = append_hir_expression(
        &mut module,
        HirExpressionKind::Bool(true),
        builtin_type_ids::BOOL,
        entry_region,
        ValueKind::Const,
    );
    // The Range's start points at the row it is about to occupy, so walking the start re-enters
    // the Range itself. The cycle is only detected if the first walk's active mark survives until
    // the retry starts.
    let range_expression_id = u32::try_from(module.expressions.measurements().rows.len)
        .expect("test expression store should fit its dense ID domain");
    let range_id = append_hir_expression(
        &mut module,
        HirExpressionKind::Range {
            start: HirValueId(range_expression_id),
            end: leaf,
        },
        builtin_type_ids::BOOL,
        entry_region,
        ValueKind::RValue,
    );

    let external_packages = ExternalPackageRegistry::new();
    let mut validator = HirValidator::new(&module, &type_environment, &external_packages);
    validator
        .collect_definition_ids()
        .expect("test module definition IDs should validate");
    let first_error = validator
        .validate_expression(range_id, None)
        .expect_err("a Range row that reaches itself should be rejected");
    let second_error = validator
        .validate_expression(range_id, None)
        .expect_err("retry should report the same cycle");

    assert_eq!(
        first_error.kind,
        InfrastructureFailureKind::HirTransformation
    );
    assert!(
        first_error
            .message
            .contains("HIR expression graph contains a cycle")
    );
    assert_eq!(
        second_error.kind,
        InfrastructureFailureKind::HirTransformation
    );
    assert!(
        second_error
            .message
            .contains("HIR expression graph contains a cycle")
    );
}

#[test]
fn validator_clears_expression_marks_after_error_in_deep_walk() {
    let (_string_table, mut module, type_environment) = minimal_lowered_hir_module();
    let entry_block_index = start_entry_block_index(&module);
    let entry_region = module.blocks[entry_block_index].region;
    let leaf = append_hir_expression(
        &mut module,
        HirExpressionKind::Bool(true),
        builtin_type_ids::BOOL,
        entry_region,
        ValueKind::Const,
    );
    // The dangling start sits below a deep chain, so the first walk must unwind every active row
    // before the retry can reach the same error instead of a stale cycle.
    let mut value = append_hir_expression(
        &mut module,
        HirExpressionKind::Range {
            start: HirValueId(u32::MAX),
            end: leaf,
        },
        builtin_type_ids::BOOL,
        entry_region,
        ValueKind::RValue,
    );
    for _ in 0..1_000 {
        value = append_hir_expression(
            &mut module,
            HirExpressionKind::BinOp {
                op: HirBinOp::And,
                left: value,
                right: leaf,
            },
            builtin_type_ids::BOOL,
            entry_region,
            ValueKind::RValue,
        );
    }

    let external_packages = ExternalPackageRegistry::new();
    let mut validator = HirValidator::new(&module, &type_environment, &external_packages);
    validator
        .collect_definition_ids()
        .expect("test module definition IDs should validate");
    let first_error = validator
        .validate_expression(value, None)
        .expect_err("validator should reject the dangling Range start");
    let second_error = validator
        .validate_expression(value, None)
        .expect_err("retry should reach the same dangling Range start");

    assert_eq!(
        first_error.kind,
        InfrastructureFailureKind::HirTransformation
    );
    assert!(first_error.message.contains("Invalid expression id"));
    assert_eq!(second_error.message, first_error.message);
}

#[test]
fn validator_retry_reports_same_post_check_error_after_error_exit() {
    let (_string_table, mut module, type_environment) = minimal_lowered_hir_module();
    let entry_block_index = start_entry_block_index(&module);
    let entry_region = module.blocks[entry_block_index].region;
    let source = append_hir_expression(
        &mut module,
        HirExpressionKind::Bool(true),
        builtin_type_ids::BOOL,
        entry_region,
        ValueKind::Const,
    );
    // A Bool is not an option. The post-check runs on Exit after the source has been walked.
    let mut value = append_hir_expression(
        &mut module,
        HirExpressionKind::OptionPayloadGet { source },
        builtin_type_ids::BOOL,
        entry_region,
        ValueKind::RValue,
    );
    // The Not parents stay on the frame stack when the error returns. The retry only reproduces
    // the same diagnostic if those pending Exit frames are drained along with their marks.
    for _ in 0..3 {
        value = append_hir_expression(
            &mut module,
            HirExpressionKind::UnaryOp {
                op: HirUnaryOp::Not,
                operand: value,
            },
            builtin_type_ids::BOOL,
            entry_region,
            ValueKind::RValue,
        );
    }

    let external_packages = ExternalPackageRegistry::new();
    let mut validator = HirValidator::new(&module, &type_environment, &external_packages);
    validator
        .collect_definition_ids()
        .expect("test module definition IDs should validate");
    let first_error = validator
        .validate_expression(value, None)
        .expect_err("validator should reject a non-option source");
    let second_error = validator
        .validate_expression(value, None)
        .expect_err("retry should reject the same non-option source");

    assert_eq!(
        first_error.kind,
        InfrastructureFailureKind::HirTransformation
    );
    assert!(
        first_error
            .message
            .contains("OptionPayloadGet source must be an option of the result type")
    );
    assert_eq!(second_error.message, first_error.message);
}

#[test]
fn validator_rejects_wrong_option_payload_types() {
    for wrong_source in [true, false] {
        let (_string_table, mut module, mut type_environment) = minimal_lowered_hir_module();
        let entry_block_index = start_entry_block_index(&module);
        let entry_region = module.blocks[entry_block_index].region;
        let boolean = append_hir_expression(
            &mut module,
            HirExpressionKind::Bool(true),
            builtin_type_ids::BOOL,
            entry_region,
            ValueKind::Const,
        );
        let source = if wrong_source {
            boolean
        } else {
            let option_type = type_environment.intern_option(builtin_type_ids::BOOL);
            let fields = module
                .expressions
                .append_variant_fields(
                    &[HirVariantField {
                        name: None,
                        value: boolean,
                    }],
                    None,
                )
                .expect("option field fits");
            append_hir_expression(
                &mut module,
                HirExpressionKind::VariantConstruct {
                    carrier: HirVariantCarrier::Option,
                    variant_index: OPTION_SOME_VARIANT_INDEX,
                    fields,
                },
                option_type,
                entry_region,
                ValueKind::RValue,
            )
        };
        let result_type = if wrong_source {
            builtin_type_ids::BOOL
        } else {
            builtin_type_ids::STRING
        };
        let value = append_hir_expression(
            &mut module,
            HirExpressionKind::OptionPayloadGet { source },
            result_type,
            entry_region,
            ValueKind::RValue,
        );
        let external_packages = ExternalPackageRegistry::new();
        let mut validator = HirValidator::new(&module, &type_environment, &external_packages);
        validator
            .collect_definition_ids()
            .expect("test module definition IDs should validate");
        let error = validator
            .validate_expression(value, None)
            .expect_err("source must be an option of the result type");
        assert!(
            error
                .message
                .contains("OptionPayloadGet source must be an option of the result type")
        );
    }
}
