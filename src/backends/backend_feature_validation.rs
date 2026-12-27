//! Pre-lowering validation for backend-specific HIR feature support.
//!
//! WHAT: rejects reachable HIR operations that are valid language semantics but unsupported by
//! a selected backend target.
//! WHY: backend lowerers should receive only features they can lower, and users should see a
//! structured source diagnostic instead of a backend-internal lowering error.

use crate::backends::external_package_validation::BackendTarget;
use crate::backends::wasm::support;
use crate::compiler_frontend::builtins::casts::evidence::numeric_conversion_fallibility;
use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastFallibility, BuiltinCastPolicyId,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::UnsupportedBackendFeatureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{BuiltinTypeKey, TypeId};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::blocks::HirLocal;
use crate::compiler_frontend::hir::expressions::{
    HirExpression, HirExpressionKind, HirVariantCarrier, ValueKind,
};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionOrigin};
use crate::compiler_frontend::hir::hir_datatypes::{HirTypeClass, classify_hir_type};
use crate::compiler_frontend::hir::hir_side_table::HirLocation;
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId, LocalId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::numeric::{HirNumericOperands, NumericFailureMode};
use crate::compiler_frontend::hir::operators::{HirBinOp, HirUnaryOp};
use crate::compiler_frontend::hir::patterns::HirPattern;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::reachability::{
    HirBackendSelection, HirReachability, ReachableAssertionMessageUse,
    ReachableFastStoreConversionUse, ReachableFloatStatementKind, ReachableFloatStatementUse,
    ReachableLoopStepFailureUse, ReachableMapUse, ReachableMapUseKind, ReachableNumericDelivery,
    ReachableNumericOpUse, ReachableRuntimeCastForm, ReachableRuntimeCastUse,
};
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::terminators::{
    HirAssertionMessageEvaluation, HirFallibleOperation, HirTerminator,
};
use crate::compiler_frontend::source::SourceSpan;
use moth_lexical::numeric::precision::BinaryFloatPrecision;

use rustc_hash::{FxHashMap, FxHashSet};

/// Explicit build-owned selection consumed by backend feature validation.
///
/// WHAT: backend-neutral validation receives the exact reachable union, active target, and
///       optional module type environment.
#[derive(Clone, Debug)]
pub struct BackendFeatureValidationInput<'a> {
    pub hir: &'a HirModule,
    pub reachability: &'a HirReachability,
    pub target: BackendTarget,
    pub type_environment: Option<&'a TypeEnvironment>,
}

/// Validates HIR runtime features that are target-specific after frontend semantics are complete.
///
/// WHAT: hashmap construction/use, runtime casts, checked numeric
///       operations, generic runtime values, Moth `Error` values and fallible control flow are
///       legal HIR, but this validator reports Wasm features that the target cannot lower. Its
///       bounded scalar step accepts direct integer/Byte and F16/F32/F64 values while retaining
///       gates for aggregates.
/// WHY: fail early with a structured Rule error carrying the source span instead of a vague
///      backend-internal lowering failure.
pub fn validate_hir_backend_feature_support(
    input: BackendFeatureValidationInput<'_>,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let reachability = input.reachability;

    match input.target {
        BackendTarget::Wasm => {
            // Only compact String has native length and push. Vector creation for empty String
            // collections does not support length or mutation, including vectors of fixed rows.
            if let Some(call) = reachability
                .reachable_external_calls
                .iter()
                .filter(|call| {
                    call.generated_collection_call
                        && support::classify_text_call(call.function_id, call.first_operand_type)
                            .is_none()
                })
                .min_by_key(|call| call.span.is_none())
            {
                return Err(types_borrows_targets::unsupported_backend_feature(
                    string_table.intern(input.target.as_str()),
                    UnsupportedBackendFeatureReason::NonEmptyCollections,
                    call.span,
                ));
            }

            // Keep the fixed-value type-shape check ahead of the remaining Wasm operation gates.
            validate_fixed_width_scalar_values(
                input.hir,
                input.type_environment,
                reachability.backend_selection(),
                input.target,
                string_table,
            )?;

            // Dec has no Wasm runtime value or ABI carrier. This reachable type-shape gate
            // runs before operation gates so Dec literals/casts report their unsupported
            // representation, including Dec nested inside a selected nominal or generic type.
            validate_wasm_number_values(
                input.hir,
                input.type_environment,
                reachability.backend_selection(),
                input.target,
                string_table,
            )?;

            // Wasm has no failure-edge message presentation. Default and fully folded
            // optional values remain target-neutral and are accepted.
            validate_runtime_assertion_messages(
                &reachability.reachable_assertion_messages,
                input.target,
                string_table,
            )?;
            validate_wasm_cross_module_calls(input.hir, reachability, input.target, string_table)?;
            // Wasm still gates hashmaps, recoverable numeric
            // failure, statement casts, unsupported formatting, generic values and later
            // Error-value/fallible-control-flow checks. Trap-mode binary-float formatting and
            // finite validation run natively. Supported trap-mode arithmetic is not a
            // stand-in for recoverable failure delivery.
            validate_wasm_maps(&reachability.reachable_map_uses, input.target, string_table)?;
            validate_wasm_runtime_casts(
                &reachability.reachable_runtime_casts,
                input.target,
                string_table,
            )?;
            validate_wasm_checked_numeric_ops(
                &reachability.reachable_numeric_ops,
                input.target,
                string_table,
            )?;
            validate_wasm_fast_store_conversions(
                &reachability.reachable_fast_store_conversions,
                input.target,
                string_table,
            )?;
            // A float counter's only arithmetic is its range candidate, so its precision limit
            // is reported beside the checked numeric-operation limit rather than by an operation
            // that no longer exists.
            validate_wasm_range_candidate_domains(
                input.hir,
                reachability.backend_selection().blocks(),
                input.target,
                string_table,
            )?;
            validate_wasm_float_statements(
                &reachability.reachable_float_statements,
                input.target,
                string_table,
            )?;
            validate_wasm_loop_step_failures(
                &reachability.reachable_loop_step_failures,
                input.target,
                string_table,
            )?;
            validate_wasm_generic_runtime_values(
                input.hir,
                input.type_environment,
                reachability.backend_selection().blocks(),
                input.target,
                string_table,
            )?;
            // Keep every pre-existing Wasm feature diagnostic ahead of the Error-value and
            // fallible-control-flow checks so narrower type and operation reasons retain priority.
            validate_wasm_error_values(
                input.hir,
                input.type_environment,
                reachability.backend_selection(),
                input.target,
                string_table,
            )?;
            validate_wasm_fallible_control_flow(
                input.hir,
                reachability.backend_selection(),
                input.target,
                string_table,
            )?;
            validate_wasm_mutable_function_parameters(
                input.hir,
                reachability.backend_selection(),
                input.target,
                string_table,
            )?;
            validate_wasm_mutable_local_aliases(
                input.hir,
                reachability.backend_selection(),
                input.target,
                string_table,
            )?;
            validate_wasm_unsupported_shapes(
                input.hir,
                input.type_environment,
                reachability.backend_selection(),
                input.target,
                string_table,
            )?;
        }
        BackendTarget::Js => {}
    }

    Ok(())
}

/// Reports a reachable fixed-width scalar form that is outside the bounded Wasm scalar step.
///
/// WHAT: direct fixed scalars are accepted, but user aggregates containing fixed scalars remain
///       unsupported. Canonical builtin Error
///       representation belongs to its own Error-value gate.
/// WHY: Wasm lowering has no aggregate field storage, so reject early with a structured target
///      diagnostic rather than an internal lowering error.
fn validate_fixed_width_scalar_values(
    hir: &HirModule,
    type_environment: Option<&TypeEnvironment>,
    selection: &HirBackendSelection,
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let type_environment = require_type_environment(
        type_environment,
        target,
        "fixed-width numeric and Byte values",
    );
    // Designate the canonical builtin Error so its internal field shapes (the `code` scalar)
    // stay out of this aggregate classification: the specific Error-value gate keeps priority
    // for the Error representation it already owns.
    let canonical_error_type_id = type_environment.type_id_for_canonical_identity(
        &CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error),
    );
    let mut backend_type_facts = BackendTypeFacts::new(type_environment, canonical_error_type_id);

    // Reachable block occurrences take source precedence over return signatures. Within each pass,
    // a source-mapped occurrence wins over earlier generated HIR that has no source provenance.
    let module_occurrences =
        first_unsupported_module_occurrence(hir, selection.blocks(), &mut |type_id| {
            backend_type_facts.is_unsupported_fixed_scalar_shape(type_id)
        });
    let occurrence = if let Some(authored) = module_occurrences.authored {
        Some(authored)
    } else {
        let signature_occurrences =
            first_unsupported_function_signature_occurrence(hir, selection, &mut |type_id| {
                backend_type_facts.is_unsupported_fixed_scalar_shape(type_id)
            });
        signature_occurrences
            .authored
            .or(module_occurrences.spanless_fallback)
            .or(signature_occurrences.spanless_fallback)
    };

    let Some(occurrence) = occurrence else {
        return Ok(());
    };

    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        UnsupportedBackendFeatureReason::FixedWidthScalarValues,
        occurrence.span,
    );

    Err(diagnostic)
}

/// Reports a reachable arbitrary-precision Dec value that Wasm cannot represent.
///
/// WHAT: the existing cycle-safe type-fact walk covers direct values, selected function
///       signatures, and Dec nested through nominal, constructed or generic types.
/// WHY: Wasm has no Dec runtime, ABI or LIR carrier, so reachable values must fail with a
///      source diagnostic instead of reaching an unsupported lowering arm. Unselected and
///      unreachable HIR is intentionally outside this scan.
fn validate_wasm_number_values(
    hir: &HirModule,
    type_environment: Option<&TypeEnvironment>,
    selection: &HirBackendSelection,
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let type_environment = require_type_environment(type_environment, target, "Dec values");
    let mut backend_type_facts = BackendTypeFacts::new(type_environment, None);

    let module_occurrences =
        first_unsupported_module_occurrence(hir, selection.blocks(), &mut |type_id| {
            backend_type_facts.contains_number(type_id)
        });
    let occurrence = if let Some(authored) = module_occurrences.authored {
        Some(authored)
    } else {
        let signature_occurrences =
            first_unsupported_function_signature_occurrence(hir, selection, &mut |type_id| {
                backend_type_facts.contains_number(type_id)
            });
        signature_occurrences
            .authored
            .or(module_occurrences.spanless_fallback)
            .or(signature_occurrences.spanless_fallback)
    };

    let Some(occurrence) = occurrence else {
        return Ok(());
    };

    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        UnsupportedBackendFeatureReason::NumberValues,
        occurrence.span,
    );

    Err(diagnostic)
}

/// Resolves the semantic type environment every type-shape gate classifies reachable types with.
///
/// WHY: a missing environment means the gate cannot classify anything, so it is a compiler bug
///      rather than a reason to silently accept unsupported values.
fn require_type_environment<'environment>(
    type_environment: Option<&'environment TypeEnvironment>,
    target: BackendTarget,
    feature: &str,
) -> &'environment TypeEnvironment {
    let Some(type_environment) = type_environment else {
        crate::compiler_bug!(
            CompilerStage::BackendLowering,
            "Backend feature validation for {} requires a TypeEnvironment to detect {feature}",
            target.as_str()
        );
    };
    type_environment
}

fn validate_runtime_assertion_messages(
    messages: &[ReachableAssertionMessageUse],
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let Some(message) = messages.iter().find(|message| {
        matches!(
            message.evaluation,
            crate::compiler_frontend::hir::terminators::HirAssertionMessageEvaluation::Runtime
        )
    }) else {
        return Ok(());
    };

    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        UnsupportedBackendFeatureReason::RuntimeAssertionMessages,
        message.span,
    );

    Err(diagnostic)
}

fn validate_wasm_cross_module_calls(
    hir: &HirModule,
    reachability: &HirReachability,
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    if reachability.reachable_cross_module_functions.is_empty() {
        return Ok(());
    }

    let selected_blocks = reachability.backend_selection().blocks();
    let span = hir.blocks.iter()
        .filter(|block| selected_blocks.contains(&block.id))
        .find_map(|block| {
            for statement in &block.statements {
                if matches!(statement.kind, HirStatementKind::Call {
                    target: crate::compiler_frontend::external_packages::CallTarget::CrossModule(_),
                    ..
                }) {
                    return Some(statement.span);
                }
            }
            match &block.terminator {
                HirTerminator::Invoke {
                    operation: HirFallibleOperation::Call {
                        target: crate::compiler_frontend::external_packages::CallTarget::CrossModule(_),
                        ..
                    },
                    span,
                    ..
                } => Some(*span),
                // A Never call is an ordinary call edge for target selection. The terminator's
                // authored span keeps the diagnostic at the call site.
                HirTerminator::NeverCall {
                    target: crate::compiler_frontend::external_packages::CallTarget::CrossModule(_),
                    ..
                } => Some(hir.side_table.terminator_span(block.id).copied()),
                _ => None,
            }
        })
        .unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "Wasm validation received cross-module reachability without a selected call"
            )
        });
    let backend_name = string_table.intern(match target {
        BackendTarget::Wasm => "Wasm",
        BackendTarget::Js => "JavaScript",
    });
    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        backend_name,
        UnsupportedBackendFeatureReason::CrossModuleCalls,
        span,
    );

    Err(diagnostic)
}

/// Reports the first reachable unsupported hashmap operation for the Wasm target.
///
/// WHAT: hashmap literals and operations are valid HIR, but Wasm lowering does not
/// support them.
/// WHY: reject early with a structured diagnostic carrying the source span instead of a
/// backend-internal lowering failure.
fn validate_wasm_maps(
    map_uses: &[ReachableMapUse],
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let Some(map_use) = map_uses.first() else {
        return Ok(());
    };

    let reason = match &map_use.kind {
        ReachableMapUseKind::Literal => UnsupportedBackendFeatureReason::HashmapConstruction,
        ReachableMapUseKind::Operation(_) => UnsupportedBackendFeatureReason::HashmapOperation,
    };

    // Only the first reachable unsupported operation is reported. Unreachable helpers remain
    // valid typed HIR and do not block the build.
    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        reason,
        map_use.span,
    );

    Err(diagnostic)
}

/// Reports the first reachable runtime cast outside Wasm's supported expression conversions.
///
/// WHAT: accepts evidence-approved infallible integer and F16/F32/F64 numeric conversions,
///       integer and fixed-binary-float-to-String casts, plus Byte/U8; fallible pairs and
///       statement casts remain gated.
/// WHY: target validation consumes retained cast evidence before lowering, preserving authored
///      spans and keeping fallible conversion semantics out of the trap-only Wasm path.
fn validate_wasm_runtime_casts(
    runtime_casts: &[ReachableRuntimeCastUse],
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let Some(runtime_cast) = runtime_casts
        .iter()
        .find(|runtime_cast| !wasm_supports_runtime_cast(runtime_cast))
    else {
        return Ok(());
    };

    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        UnsupportedBackendFeatureReason::RuntimeCasts,
        runtime_cast.span,
    );

    Err(diagnostic)
}

fn wasm_supports_runtime_cast(runtime_cast: &ReachableRuntimeCastUse) -> bool {
    if runtime_cast.form != ReachableRuntimeCastForm::Expression {
        return false;
    }

    match runtime_cast.policy {
        BuiltinCastPolicyId::NumericConversion { source, target } => {
            wasm_supports_numeric_conversion(source, target)
        }
        BuiltinCastPolicyId::NumericToString(source) => {
            source.is_integer()
                || matches!(
                    source.binary_float_precision(),
                    Some(
                        BinaryFloatPrecision::Binary16
                            | BinaryFloatPrecision::Binary32
                            | BinaryFloatPrecision::Binary64
                    )
                )
        }
        BuiltinCastPolicyId::ByteToU8
        | BuiltinCastPolicyId::U8ToByte
        | BuiltinCastPolicyId::FoldedCollectionCapacityErasure => true,
        _ => false,
    }
}

fn wasm_supports_numeric_conversion(source: NumericScalar, target: NumericScalar) -> bool {
    if source == target
        || numeric_conversion_fallibility(source, target) != BuiltinCastFallibility::Infallible
    {
        return false;
    }

    if source.is_integer() && target.is_integer() {
        return true;
    }

    if source.is_integer() && wasm_has_float_carrier(target) {
        return true;
    }

    match (
        source.binary_float_precision(),
        target.binary_float_precision(),
    ) {
        (Some(source_precision), Some(target_precision)) => {
            target_precision >= source_precision
                && matches!(
                    (source_precision, target_precision),
                    (
                        BinaryFloatPrecision::Binary16
                            | BinaryFloatPrecision::Binary32
                            | BinaryFloatPrecision::Binary64,
                        BinaryFloatPrecision::Binary16
                            | BinaryFloatPrecision::Binary32
                            | BinaryFloatPrecision::Binary64
                    )
                )
        }
        _ => false,
    }
}

fn wasm_has_float_carrier(domain: NumericScalar) -> bool {
    matches!(
        domain.binary_float_precision(),
        Some(
            BinaryFloatPrecision::Binary16
                | BinaryFloatPrecision::Binary32
                | BinaryFloatPrecision::Binary64
        )
    )
}

/// Reports the first reachable checked numeric operation Wasm cannot deliver.
///
/// WHAT: trap-mode operations outside the exact supported integer and binary32/binary64
///       domains stay `CheckedNumericOperations`. Recoverable failure on an otherwise
///       supported operation is rejected as its own failure shape.
/// WHY: Wasm implements those trap-mode operations. Reporting recoverable delivery
///      as a numeric-operation limit disguises the unsupported failure shape as a trap.
fn validate_wasm_checked_numeric_ops(
    numeric_ops: &[ReachableNumericOpUse],
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let Some((numeric_op, reason)) = numeric_ops.iter().find_map(|numeric_op| {
        wasm_numeric_rejection(numeric_op).map(|reason| (numeric_op, reason))
    }) else {
        return Ok(());
    };

    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        reason,
        numeric_op.span,
    );

    Err(diagnostic)
}

/// Classifies one reachable numeric operation for the Wasm target.
///
/// WHAT: an unimplemented numeric domain or operator keeps the operation limit, and an Invoke on
///       a supported operation is a recoverable-failure rejection.
/// WHY: operation limits retain priority when both apply, such as F16 or a narrow integer domain
///      delivered by Invoke. Supported statement-delivered arithmetic, ordinary or fast, is not
///      reported as unsupported.
fn wasm_numeric_rejection(
    numeric_op: &ReachableNumericOpUse,
) -> Option<UnsupportedBackendFeatureReason> {
    // One support owner serves ordinary and fast operations alike: fast mode never widens the
    // target surface, and a fast trap never needs recoverable-numeric delivery.
    if !support::supports_numeric_operation(numeric_op.op) {
        return Some(UnsupportedBackendFeatureReason::CheckedNumericOperations);
    }
    if numeric_op.delivery == ReachableNumericDelivery::Invoke {
        return Some(UnsupportedBackendFeatureReason::RecoverableNumericFailure);
    }
    None
}

/// Reports a reachable fast compound-assignment write-back Wasm cannot deliver natively.
///
/// WHAT: defers to the shared capability mapping, which accepts integer wrap between supported
///       `I32`/`U32`/`I64`/`U64` targets, float truncation from `F32`/`F64` into those targets,
///       integer-to-`F32`/`F64`, and `F32`/`F64` rounding. Narrow integer targets and `F16`
///       domains keep the existing checked-numeric-operation limit.
/// WHY: fast mode does not widen the backend's numeric support. The write-back must fail in
///      feature validation with a precise target diagnostic instead of an internal lowering
///      error, and it may never be approximated by saturation or silent truncation.
fn validate_wasm_fast_store_conversions(
    conversions: &[ReachableFastStoreConversionUse],
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let Some(conversion) = conversions
        .iter()
        .find(|conversion| !support::supports_fast_store_conversion(conversion.conversion))
    else {
        return Ok(());
    };

    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        UnsupportedBackendFeatureReason::CheckedNumericOperations,
        conversion.span,
    );

    Err(diagnostic)
}

/// Reports a reachable range candidate whose counter precision Wasm cannot round.
///
/// WHAT: rejects a reachable `RangeCandidate` with an `F16` counter domain, anchored on the
///       candidate's authored step position.
/// WHY: the range candidate is now the only arithmetic a float counter feeds, so an `F16` loop
///      no longer reaches a checked numeric operation that reports the missing precision. `F16`
///      has no native Wasm carrier and the candidate would need explicit binary16 rounding at
///      every step, so it keeps the established checked-numeric-operation limit rather than
///      failing later during lowering.
fn validate_wasm_range_candidate_domains(
    hir: &HirModule,
    reachable_blocks: &FxHashSet<BlockId>,
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let Some(statement) = first_reachable_f16_range_candidate(hir, reachable_blocks) else {
        return Ok(());
    };

    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        UnsupportedBackendFeatureReason::CheckedNumericOperations,
        statement.span,
    );

    Err(diagnostic)
}

/// Finds the first reachable range candidate with an `F16` counter domain.
fn first_reachable_f16_range_candidate<'module>(
    hir: &'module HirModule,
    reachable_blocks: &FxHashSet<BlockId>,
) -> Option<&'module HirStatement> {
    for block in &hir.blocks {
        if !reachable_blocks.contains(&block.id) {
            continue;
        }

        for statement in &block.statements {
            let HirStatementKind::RangeCandidate { domain, .. } = &statement.kind else {
                continue;
            };
            if domain.binary_float_precision() == Some(BinaryFloatPrecision::Binary16) {
                return Some(statement);
            }
        }
    }

    None
}

/// Reports the first reachable binary-float formatting or unsupported validation statement for Wasm.
///
/// WHAT: trap-mode binary-float formatting and boundary validation are supported, while recoverable
///       validation and formatting remain target-gated.
/// WHY: target validation consumes the delivery retained by HIR reachability so Wasm
///      never substitutes a trap for a recoverable Invoke contract.
fn validate_wasm_float_statements(
    float_statements: &[ReachableFloatStatementUse],
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let Some(float_statement) = float_statements.iter().find(|statement| {
        statement.delivery != ReachableNumericDelivery::Statement(NumericFailureMode::Trap)
    }) else {
        return Ok(());
    };

    let reason = match float_statement.kind {
        ReachableFloatStatementKind::FormatFloat => {
            UnsupportedBackendFeatureReason::FloatFormatting
        }
        ReachableFloatStatementKind::ValidateFloat => {
            UnsupportedBackendFeatureReason::FloatBoundaryValidation
        }
    };

    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        reason,
        float_statement.span,
    );

    Err(diagnostic)
}

/// Rejects recoverable loop-step failures before generic Error construction is considered.
fn validate_wasm_loop_step_failures(
    loop_step_failures: &[ReachableLoopStepFailureUse],
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let Some(failure) = loop_step_failures
        .iter()
        .find(|failure| failure.delivery == ReachableNumericDelivery::Invoke)
    else {
        return Ok(());
    };

    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        UnsupportedBackendFeatureReason::RecoverableNumericFailure,
        failure.span,
    );

    Err(diagnostic)
}

/// Reports the first reachable generic runtime value for the Wasm target.
///
/// WHAT: generic nominal instances such as `Box of String` are valid HIR, but HTML-Wasm does not
///       have a generic runtime representation.
/// WHY: reject early with a structured diagnostic carrying the source span instead of a
///      backend-internal lowering failure.
fn validate_wasm_generic_runtime_values(
    hir: &HirModule,
    type_environment: Option<&TypeEnvironment>,
    reachable_blocks: &FxHashSet<BlockId>,
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let type_environment =
        require_type_environment(type_environment, target, "generic runtime values");

    let Some(occurrence) =
        first_unsupported_module_occurrence(hir, reachable_blocks, &mut |type_id| {
            matches!(
                type_environment.get(type_id),
                Some(TypeDefinition::GenericInstance(_))
            )
        })
        .preferred()
    else {
        return Ok(());
    };

    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        UnsupportedBackendFeatureReason::GenericRuntimeValues,
        occurrence.span,
    );

    Err(diagnostic)
}

/// Reports a reachable value whose type directly or structurally contains the builtin `Error`.
///
/// WHAT: Wasm does not have a runtime representation for compiler-owned Error values.
/// WHY: canonical identity distinguishes the builtin type from user nominals with similar
///      spelling or shape, while the shared occurrence traversal retains reachable source sites.
fn validate_wasm_error_values(
    hir: &HirModule,
    type_environment: Option<&TypeEnvironment>,
    selection: &HirBackendSelection,
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let type_environment = require_type_environment(type_environment, target, "Error values");
    let error_type_id = type_environment.type_id_for_canonical_identity(
        &CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error),
    );
    let Some(error_type_id) = error_type_id else {
        return Ok(());
    };
    let mut backend_type_facts = BackendTypeFacts::new(type_environment, Some(error_type_id));

    let module_occurrences =
        first_unsupported_module_occurrence(hir, selection.blocks(), &mut |type_id| {
            backend_type_facts.contains_error(type_id)
        });
    let occurrence = if let Some(authored) = module_occurrences.authored {
        Some(authored)
    } else {
        let signature_occurrences =
            first_unsupported_function_signature_occurrence(hir, selection, &mut |type_id| {
                backend_type_facts.contains_error(type_id)
            });
        signature_occurrences
            .authored
            .or(module_occurrences.spanless_fallback)
            .or(signature_occurrences.spanless_fallback)
    };

    let Some(occurrence) = occurrence else {
        return Ok(());
    };

    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        UnsupportedBackendFeatureReason::ErrorValues,
        occurrence.span,
    );

    Err(diagnostic)
}

/// Reports reachable fallible terminators, which Wasm lowering cannot represent.
///
/// WHAT: rejects selected Invoke, ReturnError and signatures with an error channel.
/// WHY: exact terminator spans are the authored control-flow site; synthetic HIR remains spanless
///      instead of inheriting provenance from a neighboring construct.
fn validate_wasm_fallible_control_flow(
    hir: &HirModule,
    selection: &HirBackendSelection,
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let mut spanless_fallback = None;
    let mut authored_occurrence = None;

    for block in &hir.blocks {
        if !selection.blocks().contains(&block.id)
            || !matches!(
                &block.terminator,
                HirTerminator::Invoke { .. } | HirTerminator::ReturnError(_)
            )
        {
            continue;
        }

        let occurrence = ReachableTypeOccurrence {
            span: match &block.terminator {
                HirTerminator::Invoke { span, .. } => *span,
                _ => hir.side_table.terminator_span(block.id).copied(),
            },
        };
        if occurrence.span.is_some() {
            authored_occurrence = Some(occurrence);
            break;
        }
        spanless_fallback.get_or_insert(occurrence);
    }
    if authored_occurrence.is_none() {
        for function in &hir.functions {
            if !selection.contains_function(function.id)
                || declared_failure_channel(hir, function).is_none()
            {
                continue;
            }
            let occurrence = ReachableTypeOccurrence {
                span: hir
                    .side_table
                    .hir_source_span_for_hir(HirLocation::Function(function.id)),
            };
            if occurrence.span.is_some() {
                authored_occurrence = Some(occurrence);
                break;
            }
            spanless_fallback.get_or_insert(occurrence);
        }
    }

    let Some(occurrence) = authored_occurrence.or(spanless_fallback) else {
        return Ok(());
    };

    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        UnsupportedBackendFeatureReason::FallibleControlFlow,
        occurrence.span,
    );

    Err(diagnostic)
}

/// Reports a selected mutable parameter that Wasm cannot lower with write-through semantics.
///
/// WHAT: examines only declared parameters of selected functions.
/// WHY: Wasm call lowering currently passes parameter values instead of writable locations, so
///      accepting `~` parameters would silently lose mutations when a callee returns.
fn validate_wasm_mutable_function_parameters(
    hir: &HirModule,
    selection: &HirBackendSelection,
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let mut has_spanless_mutable_parameter = false;

    for function in &hir.functions {
        if !selection.contains_function(function.id) {
            continue;
        }
        if function.params.is_empty() {
            continue;
        }

        let Some(entry_block) = hir.block(function.entry) else {
            crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "Backend feature validation could not resolve entry block {:?} for selected function {:?}",
                function.entry,
                function.id,
            )
        };

        for parameter_id in &function.params {
            let Some(parameter) = entry_block
                .locals
                .iter()
                .find(|local| local.id == *parameter_id)
            else {
                crate::compiler_bug!(
                    CompilerStage::BackendLowering,
                    "Backend feature validation could not resolve parameter {parameter_id:?} in selected function {:?}",
                    function.id,
                )
            };

            if !parameter.mutable {
                continue;
            }

            // A closure's capture has no declaration in the closure, so point at the closure itself.
            let span = parameter.span.or_else(|| {
                hir.side_table
                    .hir_source_span_for_hir(HirLocation::Function(function.id))
            });
            if let Some(span) = span {
                let diagnostic = types_borrows_targets::unsupported_backend_feature(
                    string_table.intern(target.as_str()),
                    UnsupportedBackendFeatureReason::MutableFunctionParameters,
                    Some(span),
                );
                return Err(diagnostic);
            }

            has_spanless_mutable_parameter = true;
        }
    }

    if has_spanless_mutable_parameter {
        let diagnostic = types_borrows_targets::unsupported_backend_feature(
            string_table.intern(target.as_str()),
            UnsupportedBackendFeatureReason::MutableFunctionParameters,
            None,
        );
        return Err(diagnostic);
    }

    Ok(())
}

/// Reports mutable local writes whose place-backed value must remain a write-through alias.
///
/// WHAT: checks selected local definitions and whole-local updates using HIR's explicit write
///       target and incoming `ValueKind`.
/// WHY: Wasm assigns scalar locals by value, so it cannot preserve these source binding aliases.
fn validate_wasm_mutable_local_aliases(
    hir: &HirModule,
    selection: &HirBackendSelection,
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let mut spanless_alias = false;

    for function in &hir.functions {
        if !selection.contains_function(function.id) {
            continue;
        }

        let Some(selected_block_ids) = selection.blocks_for_function(function.id) else {
            crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "Backend feature validation has no selected blocks for function {:?}",
                function.id,
            )
        };
        let mut selected_blocks = Vec::with_capacity(selected_block_ids.len());
        for block_id in selected_block_ids {
            let Some(block) = hir.block(*block_id) else {
                crate::compiler_bug!(
                    CompilerStage::BackendLowering,
                    "Backend feature validation selected unknown block {block_id:?} for function {:?}",
                    function.id,
                )
            };
            selected_blocks.push(block);
        }
        // Dense block ids encode the module's block order, so ascending id keeps the first
        // source diagnostic stable.
        selected_blocks.sort_unstable_by_key(|block| block.id.0);

        let mutable_locals = selected_blocks
            .iter()
            .flat_map(|block| block.locals.iter())
            .filter(|local| local.mutable)
            .map(|local| local.id)
            .collect::<FxHashSet<_>>();

        for block in &selected_blocks {
            for statement in &block.statements {
                let HirStatementKind::Write {
                    target: write_target,
                    value,
                } = &statement.kind
                else {
                    continue;
                };
                let local = match write_target {
                    HirWriteTarget::DefineLocal(local) => Some(*local),
                    HirWriteTarget::AssignPlace(place) if place.projections.is_empty() => {
                        Some(place.root)
                    }
                    HirWriteTarget::AssignPlace(_) => None,
                };
                let Some(local) = local else {
                    continue;
                };

                let expression = hir.expressions.expression(*value);
                if !mutable_locals.contains(&local)
                    || expression.value_kind != ValueKind::Place
                    || (*write_target).is_direct_self_update_of(expression)
                {
                    continue;
                }

                if let Some(span) = statement.span.or(expression.span) {
                    let diagnostic = types_borrows_targets::unsupported_backend_feature(
                        string_table.intern(target.as_str()),
                        UnsupportedBackendFeatureReason::MutableLocalBindingAliases,
                        Some(span),
                    );
                    return Err(diagnostic);
                }

                spanless_alias = true;
            }
        }
    }

    if spanless_alias {
        let diagnostic = types_borrows_targets::unsupported_backend_feature(
            string_table.intern(target.as_str()),
            UnsupportedBackendFeatureReason::MutableLocalBindingAliases,
            None,
        );
        return Err(diagnostic);
    }

    Ok(())
}

/// Rejects reachable selected-block shapes that Wasm lowering cannot emit.
///
/// WHAT: walks selected statements and terminators, then every expression tree they reach, and
///       reports one shape: the first authored occurrence, else the first spanless one.
/// WHY: each rule mirrors a lowering site that either rejects the shape as a `compiler_bug!` or
///      emits a carrier that disagrees with the type ABI. A shape rejected here never reaches
///      lowering, and a shape accepted here must lower.
fn validate_wasm_unsupported_shapes(
    hir: &HirModule,
    type_environment: Option<&TypeEnvironment>,
    selection: &HirBackendSelection,
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    let type_environment =
        require_type_environment(type_environment, target, "unsupported Wasm shapes");
    let mut search = UnsupportedShapeSearch::default();

    for block in &hir.blocks {
        if !selection.blocks().contains(&block.id) {
            continue;
        }
        for statement in &block.statements {
            search_statement(hir, type_environment, statement, &mut search);
        }
        search_terminator(
            hir,
            type_environment,
            block.id,
            &block.terminator,
            &mut search,
        );
    }

    let Some(occurrence) = search.preferred() else {
        return Ok(());
    };
    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(target.as_str()),
        occurrence.reason,
        occurrence.span,
    );
    Err(diagnostic)
}

/// Rejects selected Wasm calls whose target body lives outside the lowered module.
///
/// WHAT: walks selected statements for module-private and generated call targets.
/// WHY: Wasm lowers only the entry module's HIR, so these targets have no lowerable body. The
///      builder runs this after every linked module has been validated, so a callee's own
///      unsupported shape keeps precedence over this call-site rejection.
pub fn validate_hir_linked_function_targets(
    input: BackendFeatureValidationInput<'_>,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    if !matches!(input.target, BackendTarget::Wasm) {
        return Ok(());
    }
    let selection = input.reachability.backend_selection();
    let mut search = UnsupportedShapeSearch::default();

    for block in &input.hir.blocks {
        if !selection.blocks().contains(&block.id) {
            continue;
        }
        for statement in &block.statements {
            if let HirStatementKind::Call {
                target: CallTarget::ModulePrivate(_) | CallTarget::Generated(_),
                ..
            } = &statement.kind
            {
                search.record(
                    UnsupportedBackendFeatureReason::LinkedFunctionTargets,
                    statement.span,
                );
            }
        }
        // A Never call selects its target exactly like an ordinary call, so a linked target has
        // no lowerable body here either. The terminator span keeps the diagnostic authored.
        if let HirTerminator::NeverCall {
            target: CallTarget::ModulePrivate(_) | CallTarget::Generated(_),
            ..
        } = &block.terminator
        {
            search.record(
                UnsupportedBackendFeatureReason::LinkedFunctionTargets,
                input.hir.side_table.terminator_span(block.id).copied(),
            );
        }
    }

    let Some(occurrence) = search.preferred() else {
        return Ok(());
    };
    let diagnostic = types_borrows_targets::unsupported_backend_feature(
        string_table.intern(input.target.as_str()),
        occurrence.reason,
        occurrence.span,
    );
    Err(diagnostic)
}

/// One reachable unsupported shape and its source provenance.
#[derive(Clone, Copy, Debug)]
struct UnsupportedShapeOccurrence {
    reason: UnsupportedBackendFeatureReason,
    span: Option<SourceSpan>,
}

/// Keeps the first authored and the first spanless unsupported shape from one walk.
///
/// WHAT: an authored occurrence always wins, so the diagnostic points at source whenever the
///       reachable code has a span.
/// WHY: spanless HIR is legitimate (generated or synthetic), so it must still be rejected.
#[derive(Default)]
struct UnsupportedShapeSearch {
    projected_text_edit: Option<UnsupportedShapeOccurrence>,
    authored: Option<UnsupportedShapeOccurrence>,
    spanless: Option<UnsupportedShapeOccurrence>,
}

impl UnsupportedShapeSearch {
    fn record(&mut self, reason: UnsupportedBackendFeatureReason, span: Option<SourceSpan>) {
        let occurrence = UnsupportedShapeOccurrence { reason, span };
        if span.is_some() {
            self.authored.get_or_insert(occurrence);
        } else {
            self.spanless.get_or_insert(occurrence);
        }
    }

    fn preferred(self) -> Option<UnsupportedShapeOccurrence> {
        self.projected_text_edit.or(self.authored).or(self.spanless)
    }
}

/// Walks one selected statement and records its unsupported shapes.
fn search_statement(
    hir: &HirModule,
    type_environment: &TypeEnvironment,
    statement: &HirStatement,
    search: &mut UnsupportedShapeSearch,
) {
    let expressions = &hir.expressions;
    match &statement.kind {
        HirStatementKind::Write { target, value } => {
            // The Wasm text cursor only moves forward through its captured source.
            if let HirWriteTarget::DefineLocal(local) = target
                && let Some(span) = hir.side_table.reverse_text_iteration(*local)
            {
                search.record(UnsupportedBackendFeatureReason::ReverseTextIteration, span);
            }
            if let HirWriteTarget::AssignPlace(place) = target
                && !expressions.projections(place.projections).is_empty()
            {
                search.record(
                    UnsupportedBackendFeatureReason::ProjectedAssignmentTargets,
                    statement.span,
                );
            }
            search_expression(hir, type_environment, *value, search);
        }
        HirStatementKind::Call { target, args, .. } => {
            if let CallTarget::External(crate::compiler_frontend::external_packages::ExternalFunctionId::CollectionPushGrowable) = target
                && let Some(receiver) = expressions.values(*args).first()
                && let receiver = expressions.expression(*receiver)
                && receiver.ty == type_environment.builtins().string
                && matches!(receiver.kind, HirExpressionKind::Load(place) if !place.projections.is_empty())
            {
                // A text handle is rewritten through its receiver, so report the unsupported
                // write-through site instead of an earlier construction of the enclosing value.
                search.projected_text_edit.get_or_insert(UnsupportedShapeOccurrence {
                    reason: UnsupportedBackendFeatureReason::ProjectedPlaces,
                    span: statement.span.or(receiver.span),
                });
            }
            for value in expressions.values(*args) {
                search_expression(hir, type_environment, *value, search);
            }
        }
        HirStatementKind::Expr(value)
        | HirStatementKind::PushRuntimeFragment { value, .. }
        | HirStatementKind::FormatFloat { source: value, .. }
        | HirStatementKind::ValidateFloat { source: value, .. }
        | HirStatementKind::FastStoreConversion { source: value, .. } => {
            search_expression(hir, type_environment, *value, search);
        }
        HirStatementKind::MapOp { receiver, args, .. } => {
            search_expression(hir, type_environment, *receiver, search);
            for value in expressions.values(*args) {
                search_expression(hir, type_environment, *value, search);
            }
        }
        HirStatementKind::NumericOp { operands, .. } => match operands {
            HirNumericOperands::Unary { operand } => {
                search_expression(hir, type_environment, *operand, search);
            }
            HirNumericOperands::Binary { left, right } => {
                search_expression(hir, type_environment, *left, search);
                search_expression(hir, type_environment, *right, search);
            }
        },
        HirStatementKind::LoopStepFailure { .. } | HirStatementKind::ReserveCallOperand { .. } => {}
        HirStatementKind::RangeCandidate {
            current, step, end, ..
        } => {
            for value in [*current, *step, *end] {
                search_expression(hir, type_environment, value, search);
            }
        }
    }
}

/// Walks one selected block terminator and records its unsupported shapes.
fn search_terminator(
    hir: &HirModule,
    type_environment: &TypeEnvironment,
    block_id: BlockId,
    terminator: &HirTerminator,
    search: &mut UnsupportedShapeSearch,
) {
    let expressions = &hir.expressions;
    match terminator {
        HirTerminator::Jump { .. }
        | HirTerminator::Break { .. }
        | HirTerminator::Continue { .. }
        | HirTerminator::Uninitialized
        | HirTerminator::RuntimeFailure { .. } => {}
        HirTerminator::NeverCall { args, .. } => {
            for value in expressions.values(*args) {
                search_expression(hir, type_environment, *value, search);
            }
        }
        HirTerminator::If { condition, .. } => {
            search_expression(hir, type_environment, *condition, search);
        }
        HirTerminator::Invoke { operation, .. } => {
            for value in operation.operands(expressions) {
                search_expression(hir, type_environment, value, search);
            }
        }
        HirTerminator::Match { .. } => {
            search.record(
                UnsupportedBackendFeatureReason::MatchTerminators,
                hir.side_table.terminator_span(block_id).copied(),
            );
        }
        HirTerminator::Return(values) => {
            for value in expressions.values(*values) {
                search_expression(hir, type_environment, *value, search);
            }
        }
        HirTerminator::ReturnError(value) => {
            search_expression(hir, type_environment, *value, search);
        }
        HirTerminator::AssertFailure {
            message,
            message_evaluation,
        } => match (message_evaluation, &expressions.expression(*message).kind) {
            // WHAT: the default message lowers to a static string without reading the carrier
            //       (`terminator.rs`).
            // WHY: `none` is never lowered here, so its payload-free construction must not be
            //      rejected as an unsupported variant value.
            (HirAssertionMessageEvaluation::Default, _) => {}

            // WHAT: a folded message lowers only its `Some` payload (`terminator.rs`).
            // WHY: the carrier itself is never lowered, so it must not be rejected as a payload.
            (
                HirAssertionMessageEvaluation::Folded,
                HirExpressionKind::VariantConstruct {
                    carrier: HirVariantCarrier::Option,
                    variant_index: 1,
                    fields,
                },
            ) => {
                for field in expressions.variant_fields(*fields) {
                    search_expression(hir, type_environment, field.value, search);
                }
            }

            _ => search_expression(hir, type_environment, *message, search),
        },
    }
}

/// Walks one expression tree in source pre-order and records its unsupported shapes.
fn search_expression(
    hir: &HirModule,
    type_environment: &TypeEnvironment,
    root: HirValueId,
    search: &mut UnsupportedShapeSearch,
) {
    // WHAT: visits every child value, not only the ones a lowering branch happens to read.
    // WHY: a rejected shape must be caught wherever it appears, before lowering sees it.
    let expressions = &hir.expressions;
    let mut pending = Vec::new();
    let mut next = Some(root);
    while let Some(current) = next.take().or_else(|| pending.pop()) {
        let expression = expressions.expression(current);
        match &expression.kind {
            HirExpressionKind::VariantConstruct { fields, .. } => {
                // WHAT: payload-bearing constructions lack a payload representation and
                //       payload-free constructions lack a carrier representation.
                // WHY: `lower_type_to_abi` gives every choice/option type a `Handle` carrier,
                //      while lowering emits an `I64` tag, so neither shape can lower.
                let reason = if expressions.variant_fields(*fields).is_empty() {
                    UnsupportedBackendFeatureReason::PayloadFreeVariantValues
                } else {
                    UnsupportedBackendFeatureReason::VariantPayloadValues
                };
                search.record(reason, expression.span);
            }
            HirExpressionKind::UnaryOp { op, .. } => {
                let reason = match op {
                    HirUnaryOp::Not => UnsupportedBackendFeatureReason::UnaryOperators,
                    HirUnaryOp::EscapeHtml => UnsupportedBackendFeatureReason::RuntimeHtmlEscaping,
                };
                search.record(reason, expression.span);
            }
            HirExpressionKind::Collection(items) => {
                let element = type_environment.collection_element_type(expression.ty);
                let is_empty_string_collection = expressions.values(*items).is_empty()
                    && element == Some(type_environment.builtins().string);
                if !is_empty_string_collection {
                    search.record(
                        UnsupportedBackendFeatureReason::NonEmptyCollections,
                        expression.span,
                    );
                }
            }
            HirExpressionKind::StructConstruct { .. }
            | HirExpressionKind::Range { .. }
            | HirExpressionKind::OptionPayloadGet { .. } => {
                search.record(
                    UnsupportedBackendFeatureReason::StructRangeVariantPayloadExpressions,
                    expression.span,
                );
            }
            HirExpressionKind::Load(place) | HirExpressionKind::Copy(place) => {
                if matches!(expression.kind, HirExpressionKind::Copy(_))
                    && expressions.projections(place.projections).is_empty()
                    && is_custom_aggregate(expression.ty, type_environment)
                {
                    search.record(
                        UnsupportedBackendFeatureReason::CustomTypeCopy,
                        expression.span,
                    );
                }
                if !expressions.projections(place.projections).is_empty()
                    && super::wasm::support::text_scalar_projection(hir, *place).is_none()
                {
                    search.record(
                        UnsupportedBackendFeatureReason::ProjectedPlaces,
                        expression.span,
                    );
                }
            }
            HirExpressionKind::BinOp { left, op, right } => {
                if matches!(op, HirBinOp::Eq | HirBinOp::Ne)
                    && (is_custom_aggregate(expressions.expression(*left).ty, type_environment)
                        || is_custom_aggregate(expressions.expression(*right).ty, type_environment))
                {
                    search.record(
                        UnsupportedBackendFeatureReason::CustomTypeEquality,
                        expression.span,
                    );
                }
                if let HirBinOp::StringAppend = op {
                    for chunk_id in [*left, *right] {
                        let chunk = expressions.expression(chunk_id);
                        if is_unsupported_string_chunk(chunk, type_environment) {
                            search.record(
                                UnsupportedBackendFeatureReason::TemplateChunkTypes,
                                chunk.span,
                            );
                        }
                    }
                }
            }
            HirExpressionKind::FixedScalar(_)
            | HirExpressionKind::Number(_)
            | HirExpressionKind::Bool(_)
            | HirExpressionKind::Char(_)
            | HirExpressionKind::StringLiteral(_)
            | HirExpressionKind::StructuralString { .. }
            | HirExpressionKind::Cast { .. }
            | HirExpressionKind::Closure { .. }
            | HirExpressionKind::MapLiteral(_) => {}
        }
        next = expressions.push_child_values_in_source_order(current, &mut pending, |child| child);
    }
}

/// Wasm's handle operations cannot implement nominal value equality or graph copy.
fn is_custom_aggregate(mut type_id: TypeId, type_environment: &TypeEnvironment) -> bool {
    while let Some(inner) = type_environment.option_inner_type(type_id) {
        type_id = inner;
    }
    matches!(
        type_environment.get(type_id),
        Some(TypeDefinition::Custom(_) | TypeDefinition::GenericInstance(_))
    )
}

/// Whether a template chunk is a value that Wasm string lowering cannot render.
///
/// WHAT: text, characters and integer scalars render. Other scalar, unit and bool chunks do not.
/// WHY: mirrors the chunk classes that `lower_string_concat_expression` rejects.
fn is_unsupported_string_chunk(chunk: &HirExpression, type_environment: &TypeEnvironment) -> bool {
    if matches!(chunk.kind, HirExpressionKind::StringLiteral(_)) {
        return false;
    }
    if NumericScalar::from_type_id(chunk.ty, type_environment)
        .is_some_and(NumericScalar::is_integer)
    {
        return false;
    }
    let Ok(class) = classify_hir_type(chunk.ty, type_environment) else {
        return false;
    };
    matches!(
        class,
        HirTypeClass::Unit | HirTypeClass::Bool | HirTypeClass::FixedScalar(_)
    )
}

/// A reachable unsupported value, with optional source provenance.
///
/// WHAT: keeps semantic detection separate from diagnostic placement so a spanless value still
///       produces the unsupported-feature diagnostic.
/// WHY: generated or synthetic HIR may legitimately omit source spans.
#[derive(Clone, Copy, Debug)]
struct ReachableTypeOccurrence {
    span: Option<SourceSpan>,
}

/// The preferred and fallback reachable occurrences found by a type-shape traversal.
///
/// WHAT: retains the first spanless occurrence for synthetic-only rejection while preferring the
///       first source-mapped occurrence found later in the same traversal.
#[derive(Clone, Copy, Debug, Default)]
struct ReachableTypeOccurrences {
    authored: Option<ReachableTypeOccurrence>,
    spanless_fallback: Option<ReachableTypeOccurrence>,
}

impl ReachableTypeOccurrences {
    fn preferred(self) -> Option<ReachableTypeOccurrence> {
        self.authored.or(self.spanless_fallback)
    }
}

struct TypeOccurrenceSearch<'predicate, IsUnsupported> {
    is_unsupported: &'predicate mut IsUnsupported,
    spanless_fallback: Option<ReachableTypeOccurrence>,
    unsupported_count: usize,
}

impl<'predicate, IsUnsupported> TypeOccurrenceSearch<'predicate, IsUnsupported>
where
    IsUnsupported: FnMut(TypeId) -> bool,
{
    fn new(is_unsupported: &'predicate mut IsUnsupported) -> Self {
        TypeOccurrenceSearch {
            is_unsupported,
            spanless_fallback: None,
            unsupported_count: 0,
        }
    }

    fn check(
        &mut self,
        type_id: TypeId,
        span: Option<SourceSpan>,
    ) -> Option<ReachableTypeOccurrence> {
        if !(self.is_unsupported)(type_id) {
            return None;
        }

        self.record(span)
    }

    fn record(&mut self, span: Option<SourceSpan>) -> Option<ReachableTypeOccurrence> {
        self.unsupported_count += 1;
        let occurrence = ReachableTypeOccurrence { span };
        if span.is_some() {
            Some(occurrence)
        } else {
            if self.spanless_fallback.is_none() {
                self.spanless_fallback = Some(occurrence);
            }
            None
        }
    }

    fn finish(self, authored: Option<ReachableTypeOccurrence>) -> ReachableTypeOccurrences {
        ReachableTypeOccurrences {
            authored,
            spanless_fallback: self.spanless_fallback,
        }
    }
}

/// Finds reachable unsupported locals, expressions or terminator operands.
///
/// WHAT: one traversal is shared by every type-shape gate; a gate supplies only its type
///       predicate, so reachable-HIR coverage cannot drift between checks.
/// WHY: type-shape gates need the module `TypeEnvironment`, which is not available to
///      backend-neutral HIR reachability collection.
fn first_unsupported_module_occurrence<IsUnsupported>(
    module: &HirModule,
    reachable_blocks: &FxHashSet<BlockId>,
    is_unsupported: &mut IsUnsupported,
) -> ReachableTypeOccurrences
where
    IsUnsupported: FnMut(TypeId) -> bool,
{
    let mut search = TypeOccurrenceSearch::new(is_unsupported);
    let mut authored = None;

    'blocks: for block in &module.blocks {
        if !reachable_blocks.contains(&block.id) {
            continue;
        }

        // A declared local carries its own authored span, so an unsupported local type is reported
        // on the binding rather than on a later use.
        for local in &block.locals {
            if let Some(occurrence) = search.check(local.ty, local.span) {
                authored = Some(occurrence);
                break 'blocks;
            }
        }

        for statement in &block.statements {
            if let Some(occurrence) = first_unsupported_statement_occurrence(
                statement,
                &block.locals,
                module,
                &mut search,
            ) {
                authored = Some(occurrence);
                break 'blocks;
            }
        }

        if let Some(occurrence) =
            first_unsupported_terminator_occurrence(&block.terminator, module, &mut search)
        {
            authored = Some(occurrence);
            break 'blocks;
        }
    }

    search.finish(authored)
}

/// The error channel that a function's own signature asks a target to support.
///
/// WHY: every closure body carries a channel, so that one calling convention suits every slot. It
///      asks nothing of a target until a body returns through it or an invocation reads it, and
///      those terminators are checked where they occur.
fn declared_failure_channel(module: &HirModule, function: &HirFunction) -> Option<TypeId> {
    if matches!(
        module.function_origins.get(&function.id),
        Some(HirFunctionOrigin::Closure { .. })
    ) {
        return None;
    }
    function.return_contract.ordinary()?.error()
}

/// Finds a reachable function whose return type a type-shape gate rejects.
///
/// WHAT: scans reachable functions in module order after block occurrences.
/// WHY: parameters are entry-block locals, so the block pass already reports them on their
///      bindings. A return type has no local or expression of its own, so use its recorded
///      declaration span when available; generated or synthetic HIR can still be spanless.
fn first_unsupported_function_signature_occurrence<IsUnsupported>(
    module: &HirModule,
    selection: &HirBackendSelection,
    is_unsupported: &mut IsUnsupported,
) -> ReachableTypeOccurrences
where
    IsUnsupported: FnMut(TypeId) -> bool,
{
    let mut search = TypeOccurrenceSearch::new(is_unsupported);
    let mut authored = None;

    for function in &module.functions {
        let has_unsupported_return_type =
            function.return_contract.ordinary().is_some_and(|returns| {
                returns
                    .success()
                    .iter()
                    .copied()
                    .chain(declared_failure_channel(module, function))
                    .any(&mut *search.is_unsupported)
            });
        if !selection.contains_function(function.id) || !has_unsupported_return_type {
            continue;
        }

        let span = module
            .side_table
            .hir_source_span_for_hir(HirLocation::Function(function.id));
        if let Some(occurrence) = search.record(span) {
            authored = Some(occurrence);
            break;
        }
    }

    search.finish(authored)
}

fn first_unsupported_statement_occurrence<IsUnsupported>(
    statement: &HirStatement,
    locals: &[HirLocal],
    module: &HirModule,
    search: &mut TypeOccurrenceSearch<'_, IsUnsupported>,
) -> Option<ReachableTypeOccurrence>
where
    IsUnsupported: FnMut(TypeId) -> bool,
{
    match &statement.kind {
        HirStatementKind::Write { target, value } => {
            let target_occurrence = match target {
                HirWriteTarget::DefineLocal(_) => None,
                HirWriteTarget::AssignPlace(place) => {
                    first_unsupported_place_occurrence(*place, module, search)
                }
            };
            target_occurrence
                .or_else(|| first_unsupported_expression_occurrence(*value, module, search))
        }
        HirStatementKind::Call { args, .. } => module
            .expressions
            .values(*args)
            .iter()
            .find_map(|arg| first_unsupported_expression_occurrence(*arg, module, search)),
        HirStatementKind::ReserveCallOperand { .. } => None,
        HirStatementKind::Expr(value) | HirStatementKind::PushRuntimeFragment { value, .. } => {
            first_unsupported_expression_occurrence(*value, module, search)
        }
        HirStatementKind::FormatFloat { source, .. }
        | HirStatementKind::ValidateFloat { source, .. } => {
            first_unsupported_expression_occurrence(*source, module, search)
        }
        HirStatementKind::FastStoreConversion { source, result, .. } => {
            first_unsupported_result_local_occurrence(
                locals,
                result.local(),
                statement.span,
                search,
            )
            .or_else(|| first_unsupported_expression_occurrence(*source, module, search))
        }
        HirStatementKind::MapOp { receiver, args, .. } => {
            first_unsupported_expression_occurrence(*receiver, module, search).or_else(|| {
                module
                    .expressions
                    .values(*args)
                    .iter()
                    .find_map(|arg| first_unsupported_expression_occurrence(*arg, module, search))
            })
        }
        HirStatementKind::NumericOp {
            operands, result, ..
        } => {
            if let Some(occurrence) = first_unsupported_result_local_occurrence(
                locals,
                result.local(),
                statement.span,
                search,
            ) {
                return Some(occurrence);
            }

            let unsupported_before = search.unsupported_count;
            let occurrence = match operands {
                HirNumericOperands::Unary { operand } => {
                    first_unsupported_expression_occurrence(*operand, module, search)
                }
                HirNumericOperands::Binary { left, right } => {
                    first_unsupported_expression_occurrence(*left, module, search)
                        .or_else(|| first_unsupported_expression_occurrence(*right, module, search))
                }
            };

            if let Some(occurrence) = occurrence {
                // NumericOp's source span is the lowering's source anchor for this authored
                // operation, and is more precise than either source operand.
                return Some(ReachableTypeOccurrence {
                    span: statement.span.or(occurrence.span),
                });
            }

            if search.unsupported_count > unsupported_before {
                // Even when an operand is synthetic and spanless, an authored NumericOp span
                // identifies the operation that consumes that unsupported value.
                return statement
                    .span
                    .map(|span| ReachableTypeOccurrence { span: Some(span) });
            }

            None
        }
        HirStatementKind::LoopStepFailure { result, .. } => {
            first_unsupported_result_local_occurrence(
                locals,
                result.local(),
                statement.span,
                search,
            )
        }
        HirStatementKind::RangeCandidate {
            current,
            step,
            end,
            candidate_result,
            in_range_result,
            ..
        } => {
            if let Some(occurrence) = first_unsupported_result_local_occurrence(
                locals,
                candidate_result.local(),
                statement.span,
                search,
            )
            .or_else(|| {
                first_unsupported_result_local_occurrence(
                    locals,
                    in_range_result.local(),
                    statement.span,
                    search,
                )
            }) {
                return Some(occurrence);
            }

            let unsupported_before = search.unsupported_count;
            let occurrence = first_unsupported_expression_occurrence(*current, module, search)
                .or_else(|| first_unsupported_expression_occurrence(*step, module, search))
                .or_else(|| first_unsupported_expression_occurrence(*end, module, search));
            if let Some(occurrence) = occurrence {
                return Some(ReachableTypeOccurrence {
                    span: statement.span.or(occurrence.span),
                });
            }

            if search.unsupported_count > unsupported_before {
                return statement
                    .span
                    .map(|span| ReachableTypeOccurrence { span: Some(span) });
            }

            None
        }
    }
}

fn first_unsupported_result_local_occurrence<IsUnsupported>(
    locals: &[HirLocal],
    result_local: LocalId,
    statement_span: Option<SourceSpan>,
    search: &mut TypeOccurrenceSearch<'_, IsUnsupported>,
) -> Option<ReachableTypeOccurrence>
where
    IsUnsupported: FnMut(TypeId) -> bool,
{
    // Result types were already checked with the block locals. Only a rejected, spanless
    // value needs this producer lookup; successful validation must not rescan locals per operation.
    search.spanless_fallback?;
    let local = locals.iter().find(|local| local.id == result_local)?;
    // The statement span is the source of this local's produced value; never borrow a span from
    // an unrelated local declaration or neighboring HIR node.
    search.check(local.ty, statement_span)
}

fn first_unsupported_terminator_occurrence<IsUnsupported>(
    terminator: &HirTerminator,
    module: &HirModule,
    search: &mut TypeOccurrenceSearch<'_, IsUnsupported>,
) -> Option<ReachableTypeOccurrence>
where
    IsUnsupported: FnMut(TypeId) -> bool,
{
    match terminator {
        HirTerminator::If { condition, .. } => {
            first_unsupported_expression_occurrence(*condition, module, search)
        }
        HirTerminator::Return(results) => module
            .expressions
            .values(*results)
            .iter()
            .find_map(|result| first_unsupported_expression_occurrence(*result, module, search)),
        HirTerminator::Invoke {
            operation, span, ..
        } => {
            let unsupported_before = search.unsupported_count;
            let occurrence = operation.operands(&module.expressions).find_map(|operand| {
                first_unsupported_expression_occurrence(operand, module, search)
            });
            if let Some(occurrence) = occurrence {
                return Some(ReachableTypeOccurrence {
                    span: span.or(occurrence.span),
                });
            }
            if search.unsupported_count > unsupported_before {
                return span.map(|span| ReachableTypeOccurrence { span: Some(span) });
            }
            None
        }
        HirTerminator::ReturnError(result) => {
            first_unsupported_expression_occurrence(*result, module, search)
        }
        HirTerminator::Match { scrutinee, arms } => {
            first_unsupported_expression_occurrence(*scrutinee, module, search).or_else(|| {
                arms.iter().find_map(|arm| {
                    first_unsupported_pattern_occurrence(&arm.pattern, module, search)
                })
            })
        }
        HirTerminator::AssertFailure { message, .. } => {
            first_unsupported_expression_occurrence(*message, module, search)
        }
        HirTerminator::NeverCall { args, .. } => module
            .expressions
            .values(*args)
            .iter()
            .find_map(|value| first_unsupported_expression_occurrence(*value, module, search)),
        HirTerminator::Jump { .. }
        | HirTerminator::Break { .. }
        | HirTerminator::Continue { .. }
        | HirTerminator::Uninitialized
        | HirTerminator::RuntimeFailure { .. } => None,
    }
}

/// Finds the first unsupported pattern value in a match arm.
///
/// WHY: a pattern's literal, option payload or relational value is a lowered expression with its
///      own semantic type, so it is scanned like other expressions.
fn first_unsupported_pattern_occurrence<IsUnsupported>(
    pattern: &HirPattern,
    module: &HirModule,
    search: &mut TypeOccurrenceSearch<'_, IsUnsupported>,
) -> Option<ReachableTypeOccurrence>
where
    IsUnsupported: FnMut(TypeId) -> bool,
{
    pattern
        .value()
        .and_then(|value| first_unsupported_expression_occurrence(value, module, search))
}

/// Finds an unsupported index expression inside a place projection.
///
/// WHY: a projected place is not a value, but its index operand has a semantic type and is scanned
///      like every other reachable expression.
fn first_unsupported_place_occurrence<IsUnsupported>(
    place: HirPlace,
    module: &HirModule,
    search: &mut TypeOccurrenceSearch<'_, IsUnsupported>,
) -> Option<ReachableTypeOccurrence>
where
    IsUnsupported: FnMut(TypeId) -> bool,
{
    module
        .expressions
        .place_index_values(place)
        .find_map(|index| first_unsupported_expression_occurrence(index, module, search))
}

fn first_unsupported_expression_occurrence<IsUnsupported>(
    expression_id: HirValueId,
    module: &HirModule,
    search: &mut TypeOccurrenceSearch<'_, IsUnsupported>,
) -> Option<ReachableTypeOccurrence>
where
    IsUnsupported: FnMut(TypeId) -> bool,
{
    // WHAT: scans in source pre-order with an explicit work list of pending siblings.
    // WHY: a single-child chain (for example `not not ...`) must not add a native frame per level.
    let mut pending = Vec::new();
    let mut next = Some(expression_id);
    let expressions = &module.expressions;
    while let Some(current) = next.take().or_else(|| pending.pop()) {
        let expression = expressions.expression(current);
        if let Some(occurrence) = search.check(expression.ty, expression.span) {
            return Some(occurrence);
        }

        next = expressions.push_child_values_in_source_order(current, &mut pending, |child| child);
    }
    None
}

// -----------------------------------------------------------------------------
//  Backend type structure
// -----------------------------------------------------------------------------

/// Memoised semantic type facts used by backend feature gates.
///
/// WHAT: records Number values, Error values and fixed-width scalars through constructed and
///       nominal type structure. The designated canonical Error counts as an Error leaf, so its
///       own field shapes contribute no further facts.
/// WHY: backend gates classify overlapping reachable types, so one cycle-safe walk owns the
///      structural traversal and memoises facts per `TypeId`.
struct BackendTypeFacts<'environment> {
    type_environment: &'environment TypeEnvironment,
    error_type_id: Option<TypeId>,
    memo: FxHashMap<TypeId, BackendTypeVisit>,
    visiting: FxHashSet<TypeId>,
}

impl<'environment> BackendTypeFacts<'environment> {
    fn new(type_environment: &'environment TypeEnvironment, error_type_id: Option<TypeId>) -> Self {
        Self {
            type_environment,
            error_type_id,
            memo: FxHashMap::default(),
            visiting: FxHashSet::default(),
        }
    }

    fn is_unsupported_fixed_scalar_shape(&mut self, type_id: TypeId) -> bool {
        if self.type_environment.fixed_scalar(type_id).is_some() {
            return false;
        }

        self.contains_fixed_scalar(type_id)
    }

    fn contains_fixed_scalar(&mut self, type_id: TypeId) -> bool {
        self.visit(type_id).contains_fixed_scalar
    }

    fn contains_number(&mut self, type_id: TypeId) -> bool {
        self.visit(type_id).contains_number
    }

    fn contains_error(&mut self, type_id: TypeId) -> bool {
        self.visit(type_id).contains_error
    }

    /// A recursive nominal cycle is provisional until its outer walk completes.
    fn visit(&mut self, type_id: TypeId) -> BackendTypeVisit {
        if let Some(visit) = self.memo.get(&type_id) {
            return *visit;
        }

        if !self.visiting.insert(type_id) {
            return BackendTypeVisit {
                open_cycle: true,
                ..BackendTypeVisit::EMPTY
            };
        }

        let visit = self.walk(type_id);
        self.visiting.remove(&type_id);

        if !visit.open_cycle {
            self.memo.insert(type_id, visit);
        }

        visit
    }

    fn walk(&mut self, type_id: TypeId) -> BackendTypeVisit {
        let type_environment = self.type_environment;
        let Some(definition) = type_environment.get(type_id) else {
            return BackendTypeVisit::EMPTY;
        };

        let mut visit = BackendTypeVisit {
            contains_error: self.error_type_id == Some(type_id),
            contains_number: type_environment.number_scale(type_id).is_some(),
            ..BackendTypeVisit::EMPTY
        };
        match definition {
            TypeDefinition::Builtin(builtin) => {
                if let BuiltinTypeKey::FixedScalar(_) = builtin.key {
                    visit.contains_fixed_scalar = true
                }
            }
            TypeDefinition::Custom(definition) => {
                // The canonical Error is a leaf for backend feature validation. Its runtime
                // representation is checked by the separate Error-value gate.
                if self.error_type_id != Some(type_id) {
                    for field in definition.fields.iter().chain(
                        definition
                            .variants
                            .iter()
                            .flat_map(|variant| variant.payload.iter()),
                    ) {
                        visit.merge(self.visit(field.type_id));
                    }
                }
            }
            TypeDefinition::Constructed(constructed) => {
                for argument in constructed.arguments.iter() {
                    visit.merge(self.visit(*argument));
                }
            }
            TypeDefinition::Function(function) => {
                let inputs = function.parameters.iter().map(|input| input.type_id);
                let returns = function.return_contract.ordinary();
                let results = returns
                    .into_iter()
                    .flat_map(|returns| returns.success().iter().copied().chain(returns.error()));
                for member in inputs.chain(results) {
                    let mut facts = self.visit(member);
                    // A callback passes a scalar like any call does. Nothing stores it.
                    facts.contains_fixed_scalar &= type_environment.fixed_scalar(member).is_none();
                    visit.merge(facts);
                }
            }
            TypeDefinition::GenericInstance(instance) => {
                for argument in instance.arguments.iter() {
                    visit.merge(self.visit(*argument));
                }
                if let Some(base_type_id) = type_environment.type_id_for_nominal_id(instance.base) {
                    visit.merge(self.visit(base_type_id));
                }
            }
            TypeDefinition::External(_) | TypeDefinition::GenericParameter(_) => {}
        }

        visit
    }
}

#[derive(Clone, Copy)]
struct BackendTypeVisit {
    contains_error: bool,
    contains_fixed_scalar: bool,
    contains_number: bool,
    open_cycle: bool,
}

impl BackendTypeVisit {
    const EMPTY: Self = Self {
        contains_error: false,
        contains_fixed_scalar: false,
        contains_number: false,
        open_cycle: false,
    };

    fn merge(&mut self, other: Self) {
        self.contains_error |= other.contains_error;
        self.contains_fixed_scalar |= other.contains_fixed_scalar;
        self.contains_number |= other.contains_number;
        self.open_cycle |= other.open_cycle;
    }
}
