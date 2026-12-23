//! Fixed collection capacity folding for type resolution.
//!
//! WHAT: resolves the narrow `ParsedCollectionCapacity` forms (integer literal or bare
//!       constant name) into a canonical `usize` capacity used by `TypeEnvironment`.
//!       A bare constant already bound to its module-local declaration in the defining header
//!       reads that declaration directly; every other occurrence looks the name up in scope.
//!       Both routes still require explicit compile-time-constant provenance and a folded
//!       positive `I32` capacity.
//! WHY: keeping capacity folding separate from the rest of type resolution lets
//!      `resolve_type.rs` focus on parsed-ref orchestration and diagnostic-type conversion,
//!      while this module owns the constant-evaluation boundary for collection sizes.
//!      Type syntax materialises literals at `Bits64` as the widest lossless carrier;
//!      this boundary owns the final range check against the exact `I32` capacity domain.

use crate::compiler_frontend::ast::const_values::store::{ConstValuePayload, ConstValueStore};
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::type_resolution::context::TypeResolutionFailureKind;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::{
    InvalidCollectionTypeReason, InvalidConstraintUseReason,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::parsed::ParsedCollectionCapacity;
use crate::compiler_frontend::execution_constraints::misplaced_constraint_name;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

pub(crate) type CollectionCapacityResult<T> = Result<T, DiagnosticDraft>;

/// Fold a parsed collection capacity into a canonical `usize`.
///
/// WHAT: resolves the narrow `ParsedCollectionCapacity` forms (integer literal or bare
///       constant name) directly without invoking the full expression parser.
/// WHY: the parser already rejected general capacity forms, so type resolution only
///      needs to validate literals and resolve bare constants, through a header binding when
///      the defining header proved one and by name in the visible scope otherwise.
///      Capacity is a positive `I32` value: header parsing has no resolved environment, so it
///      materialises the literal at `Bits64` and this boundary re-checks the value against the
///      exact `I32` capacity domain. The literal's source text is not retained in
///      `ParsedCollectionCapacity::Literal`, so an out-of-domain literal reports the closest
///      existing diagnostic, `CapacityOverflow`, rather than rebuilding an
///      `invalid_number_literal` diagnostic from unavailable text.
pub(super) fn fold_collection_capacity(
    capacity: &ParsedCollectionCapacity,
    scope_context: Option<&ScopeContext>,
    type_environment: &mut TypeEnvironment,
    const_values: &ConstValueStore,
    failure_kind: &mut TypeResolutionFailureKind,
    string_table: &StringTable,
) -> CollectionCapacityResult<usize> {
    let span = match capacity {
        ParsedCollectionCapacity::Literal { span, .. }
        | ParsedCollectionCapacity::BareConstant { span, .. } => *span,
    };

    match capacity {
        ParsedCollectionCapacity::Literal { value, .. } => validate_capacity_value(*value, span),

        ParsedCollectionCapacity::BareConstant {
            name,
            local_binding,
            ..
        } => {
            // No declaration can own a constraint name, so waiting for one cannot help.
            if let Some(diagnostic) = misplaced_constraint_name(
                InvalidConstraintUseReason::NameUsedAsValue,
                *name,
                span,
                string_table,
            ) {
                return Err(diagnostic);
            }

            let Some(scope_context) = scope_context else {
                return Err(capacity_not_constant(failure_kind, span));
            };

            let declaration_ref;
            let declaration = match local_binding {
                Some(path) => scope_context.bound_module_declaration(path),
                None => {
                    declaration_ref = scope_context.get_reference(name);
                    declaration_ref
                        .as_ref()
                        .and_then(|reference| reference.ready_declaration())
                }
            };
            let Some(declaration) = declaration else {
                return Err(capacity_not_constant(failure_kind, span));
            };

            if !scope_context.is_explicit_compile_time_constant(declaration) {
                return Err(capacity_not_constant(failure_kind, span));
            }
            // Capacity syntax needs authored `#` provenance plus an already folded exact `I32`
            // payload. Template const classification cannot strengthen either part of that proof.
            if type_environment.fixed_scalar(declaration.type_id) != Some(FixedScalar::I32) {
                return Err(calls_data::invalid_collection_type(
                    InvalidCollectionTypeReason::CapacityNotInt,
                    span,
                ));
            }

            let Some(ConstValuePayload::FixedScalar(value)) = const_values
                .value_for_path(&declaration.id)
                .and_then(|id| const_values.payload(id))
            else {
                return Err(calls_data::invalid_collection_type(
                    InvalidCollectionTypeReason::CapacityNotInt,
                    span,
                ));
            };

            let Some(value) = value.as_i64() else {
                return Err(calls_data::invalid_collection_type(
                    InvalidCollectionTypeReason::CapacityNotInt,
                    span,
                ));
            };

            validate_capacity_value(value, span)
        }
    }
}

fn capacity_not_constant(
    failure_kind: &mut TypeResolutionFailureKind,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    *failure_kind = TypeResolutionFailureKind::CapacityNotConstant;
    calls_data::invalid_collection_type(InvalidCollectionTypeReason::CapacityNotConstant, span)
}

fn validate_capacity_value(
    value: i64,
    span: Option<SourceSpan>,
) -> CollectionCapacityResult<usize> {
    if value < 0 {
        return Err(calls_data::invalid_collection_type(
            InvalidCollectionTypeReason::NegativeCapacity,
            span,
        ));
    }

    if value == 0 {
        return Err(calls_data::invalid_collection_type(
            InvalidCollectionTypeReason::ZeroCapacity,
            span,
        ));
    }

    // Header parsing materialises capacity literals at `Bits64` as the widest lossless
    // carrier, so a literal above the exact `I32` capacity domain is rejected here with the
    // closest existing overflow diagnostic.
    if FixedScalarValue::signed(FixedScalar::I32, value).is_none() {
        return Err(calls_data::invalid_collection_type(
            InvalidCollectionTypeReason::CapacityOverflow,
            span,
        ));
    }

    usize::try_from(value).map_err(|_| {
        calls_data::invalid_collection_type(InvalidCollectionTypeReason::CapacityOverflow, span)
    })
}
