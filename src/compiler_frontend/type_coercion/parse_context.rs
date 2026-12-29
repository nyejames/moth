//! Parse-time context helpers for the Moth compiler frontend.
//!
//! WHAT: determines what expected type should be threaded into expression
//!       parsing at assignment-like sites (declarations, mutations, struct fields,
//!       collection items).
//! WHY: most types should be resolved strictly by the expression parser with
//!      no expected-type hint (`Inferred`), so `eval_expression` operates in
//!      `Exact` context and callers own their own post-parse coercion. However, some
//!      literals are parse-context-sensitive: `none` needs an `Option(_)` target, empty
//!      collection literals need an explicit `Collection(T)` target, and numeric literals
//!      need an exact numeric scalar target. Without those hints the parser must reject the
//!      literal immediately, because there is no post-parse coercion that can recover a
//!      literal that already overflowed its default `I32`/`F64` materialisation.

use crate::compiler_frontend::ast::numeric_known_shape::KnownShapeId;
use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastTarget, cast_target_for_receiving_type,
};
use crate::compiler_frontend::compiler_messages::InvalidCastReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;

/// Parse-time expected type for context-sensitive literals such as `none`,
/// empty collection literals and unresolved numeric expressions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExpectedType {
    Known(TypeId),
    /// A numeric receiving destination. Every exact numeric identity can materialise a lone
    /// pending literal and supplies context through raw arithmetic and groups. This is a literal
    /// hint, never a strict expectation for typed operands or results.
    NumericLiteral(TypeId),
    Infer,
}

impl ExpectedType {
    pub(crate) fn known_type_id(self) -> Option<TypeId> {
        match self {
            Self::Known(type_id) => Some(type_id),
            Self::NumericLiteral(_) | Self::Infer => None,
        }
    }

    pub(crate) fn literal_destination_type_id(self) -> Option<TypeId> {
        match self {
            Self::Known(type_id) | Self::NumericLiteral(type_id) => Some(type_id),
            Self::Infer => None,
        }
    }
}

/// Explicit cast target supplied by a receiving boundary.
///
/// WHAT: carries the cast destination from a typed boundary into expression
///      parsing so that a leading `cast` keyword can resolve its
///      target without making ordinary expression parsing globally type-directed.
/// WHY: `ExpectedType` owns parse-time literal context only; cast target
///      ownership is intentionally separate so boundary callers can offer an
///      explicit cast channel while keeping `parse_expectation_for_type_id`
///      unchanged for normal expressions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CastTargetContext {
    /// No explicit cast target is available; `cast` is invalid at this boundary.
    None,

    /// The boundary is explicit, but the target is a generic parameter.
    TargetIsGenericParameter { target_type_id: TypeId },

    /// The boundary is explicit, but the target is not one of the builtin cast targets.
    TargetNotBuiltin { target_type_id: TypeId },

    /// The receiving boundary has an explicit cast destination.
    Target(CastDestination),
}

/// Where one authored `cast` lands, once its receiving boundary is known.
///
/// WHAT: either a concrete builtin target classified from the boundary type, or the ordered
///       entry whose still-pending type becomes that target at body completion.
/// WHY: an ordered entry target may be selected before its numeric leaf settles. Keeping the
///      entry's construction shape on the cast retains the selected receiver without inventing
///      a concrete target or letting the cast source, an argument or a later consumer choose it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CastDestination {
    /// The boundary already resolved a concrete builtin target.
    Concrete {
        target_type_id: TypeId,
        target: BuiltinCastTarget,
        requires_optional_wrap_after_cast: bool,
    },
    /// The cast fills an ordered entry whose element type is still pending.
    PendingOrderedEntry(KnownShapeId),
    /// The surrounding retained member call has not selected its parameter slot yet.
    PendingArgument,
}

/// Returns the expected type that should be passed into expression parsing
/// for a given target type.
///
/// WHAT: the single authoritative rule for what parse-time context is
/// preserved at assignment-like sites.
/// WHY: only parse-context-sensitive literals keep target context. All other
/// targets use `Inferred` to keep the expression parser strict and push
/// coercion ownership to the call site.
pub(crate) fn parse_expectation_for_type_id(
    target_id: TypeId,
    type_environment: &TypeEnvironment,
) -> ExpectedType {
    if type_environment.is_option(target_id)
        || type_environment.custom_type_for(target_id).is_some()
    {
        return ExpectedType::Known(target_id);
    }

    if is_numeric_literal_destination_type_id(target_id, type_environment) {
        return ExpectedType::NumericLiteral(target_id);
    }

    if type_environment.is_collection(target_id) {
        let collection_shape = type_environment.collection_shape(target_id);
        if collection_shape.map(|shape| shape.element_type)
            != Some(type_environment.builtins().none)
        {
            return ExpectedType::Known(target_id);
        }
    }

    if type_environment.is_map_type(target_id) {
        return ExpectedType::Known(target_id);
    }

    ExpectedType::Infer
}

/// Returns whether a receiving type can directly materialise a numeric literal.
///
/// WHAT: accepts fixed scalars, `Dec`, numeric parameters and their optional forms.
/// WHY: assignments and call arguments share one semantic eligibility rule, while each
///      boundary retains its own handling for `none`.
pub(crate) fn is_numeric_literal_destination_type_id(
    type_id: TypeId,
    type_environment: &TypeEnvironment,
) -> bool {
    let inner_type_id = type_environment
        .option_inner_type(type_id)
        .unwrap_or(type_id);

    type_environment.fixed_scalar(inner_type_id).is_some()
        || type_environment.number_scale(inner_type_id).is_some()
        || type_environment
            .numeric_parameter_family(inner_type_id)
            .is_some()
}

/// Builds a `CastTargetContext` from a receiving type.
///
/// WHAT: classifies the receiving type as a builtin cast target and records
///      whether the cast should land in the inner type before optional wrapping.
/// WHY: boundary callers should not re-derive the optional-unwrapping rule
pub(crate) fn cast_target_context_for_type_id(
    target_id: TypeId,
    type_environment: &TypeEnvironment,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> CastTargetContext {
    let resolution = match cast_target_for_receiving_type(
        target_id,
        type_environment,
        string_table,
        path_fork,
    ) {
        Some(resolution) => resolution,
        None => {
            let diagnostic_target_id = type_environment
                .option_inner_type(target_id)
                .unwrap_or(target_id);

            if matches!(
                type_environment.get(diagnostic_target_id),
                Some(TypeDefinition::GenericParameter(_))
            ) {
                return CastTargetContext::TargetIsGenericParameter {
                    target_type_id: diagnostic_target_id,
                };
            }

            return CastTargetContext::TargetNotBuiltin {
                target_type_id: diagnostic_target_id,
            };
        }
    };

    let target_type_id = if resolution.requires_optional_wrap_after_cast {
        type_environment
            .option_inner_type(target_id)
            .unwrap_or(target_id)
    } else {
        target_id
    };

    CastTargetContext::Target(CastDestination::Concrete {
        target_type_id,
        target: resolution.target,
        requires_optional_wrap_after_cast: resolution.requires_optional_wrap_after_cast,
    })
}

/// Extracts the cast destination a boundary context supplies, or its shared diagnostic.
///
/// WHAT: returns the concrete or pending destination of an authored cast, and maps a missing,
///       generic or non-builtin boundary target to the one cast-specific diagnostic reason.
/// WHY: parse-time validation and body completion must report the same invalid-target policy;
///      keeping the mapping here prevents the two paths from drifting or duplicating reasons.
pub(crate) fn cast_destination_for_context(
    context: CastTargetContext,
    span: Option<SourceSpan>,
) -> Result<CastDestination, DiagnosticDraft> {
    let (reason, target_type_id) = match context {
        CastTargetContext::Target(destination) => return Ok(destination),
        CastTargetContext::None => (InvalidCastReason::MissingExplicitTarget, None),
        CastTargetContext::TargetIsGenericParameter { target_type_id } => (
            InvalidCastReason::TargetIsGenericParameter,
            Some(target_type_id),
        ),
        CastTargetContext::TargetNotBuiltin { target_type_id } => {
            (InvalidCastReason::TargetNotBuiltin, Some(target_type_id))
        }
    };
    Err(calls_data::invalid_cast(reason, None, target_type_id, span))
}

/// Known collection shape at the literal boundary, including its exact type and capacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExpectedCollectionContext {
    pub(crate) collection_type_id: TypeId,
    pub(crate) element_type_id: TypeId,
    pub(crate) fixed_capacity: Option<usize>,
}

/// Map-specific parse-time context passed into map literal parsing.
///
/// WHAT: carries the full map shape so the parser can validate keys, coerce
///       values, and produce the correct canonical `TypeId`.
/// WHY: map literal behavior differs from collections; the parser needs both
///      key and value types to validate entries and detect empty-literal errors.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExpectedMapContext {
    pub(crate) key_type_id: TypeId,
    pub(crate) value_type_id: TypeId,
    pub(crate) map_type_id: Option<TypeId>,
}
