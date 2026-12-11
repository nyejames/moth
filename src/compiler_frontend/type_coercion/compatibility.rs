//! Type compatibility checks for the Moth compiler frontend.
//!
//! WHAT: determines whether a value of a given type is accepted in a position
//! expecting a target type.
//! WHY: this is the sole owner of compatibility policy. All call sites that
//! need to check type compatibility must go through `is_type_compatible` so
//! that structural compatibility rules are applied consistently.
//! `datatypes` owns type structure only and carries no compatibility logic.

use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use rustc_hash::FxHashMap;

/// Semantic compatibility mode for cache entries.
///
/// WHAT: call validation has one narrow extension over ordinary compatibility:
/// fresh collection rvalues may satisfy mutable collection slots after HIR
/// materializes them into hidden locals.
/// WHY: the cache key must include that boundary-specific policy so a standard
/// mismatch is not accidentally reused as a mutable-rvalue success or vice versa.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TypeCompatibilityMode {
    Standard,
    FreshMutableRvalue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TypeCompatibilityKey {
    expected_id: TypeId,
    actual_id: TypeId,
    mode: TypeCompatibilityMode,
}

/// Module-local memoization for pure type-compatibility results.
///
/// The cache stores only semantic booleans. Source locations and diagnostic
/// context stay with the caller so errors remain precise and cannot leak across
/// different call sites.
#[derive(Default)]
pub(crate) struct TypeCompatibilityCache {
    entries: FxHashMap<TypeCompatibilityKey, bool>,
}

impl TypeCompatibilityCache {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn is_compatible(
        &mut self,
        expected_id: TypeId,
        actual_id: TypeId,
        mode: TypeCompatibilityMode,
        type_environment: &TypeEnvironment,
    ) -> bool {
        // Exact canonical identity is the common compatibility case. Return before
        // hashing so the cache stays focused on structural and boundary-specific checks.
        if expected_id == actual_id {
            return true;
        }

        increment_frontend_counter(FrontendCounter::TypeCompatibilityCacheLookups);

        let key = TypeCompatibilityKey {
            expected_id,
            actual_id,
            mode,
        };

        if let Some(result) = self.entries.get(&key) {
            increment_frontend_counter(FrontendCounter::TypeCompatibilityCacheHits);
            return *result;
        }

        let result = match mode {
            TypeCompatibilityMode::Standard => {
                is_type_compatible(expected_id, actual_id, type_environment)
            }
            TypeCompatibilityMode::FreshMutableRvalue => {
                fresh_mutable_rvalue_type_compatible(expected_id, actual_id, type_environment)
            }
        };

        increment_frontend_counter(FrontendCounter::TypeCompatibilityCacheMisses);
        self.entries.insert(key, result);

        result
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Returns true when `actual_id` is acceptable in a position that expects `expected_id`.
///
/// WHAT: the central compatibility predicate for all type positions.
/// WHY: centralising here keeps structural compatibility rules out of parser
/// and lowering sites.
///
/// Rules:
/// - `Option<T>` accepts `None`, `T`, and `Option<T>`.
/// - Field-only base Custom Types can also match by nominal path.
/// - All other cases require `TypeId` equality.
pub(crate) fn is_type_compatible(
    expected_id: TypeId,
    actual_id: TypeId,
    type_environment: &TypeEnvironment,
) -> bool {
    if expected_id == actual_id {
        return true;
    }

    if let (Some(TypeDefinition::Custom(expected)), Some(TypeDefinition::Custom(actual))) = (
        type_environment.get(expected_id),
        type_environment.get(actual_id),
    ) && expected.is_field_only()
        && actual.is_field_only()
    {
        return expected.path == actual.path;
    }

    // Option compatibility: Option<T> accepts T, None, and Option<T>.
    if type_environment.is_option(expected_id) {
        if actual_id == type_environment.builtins().none {
            return true;
        }

        let Some(expected_inner) = type_environment.option_inner_type(expected_id) else {
            return false;
        };

        if expected_inner == actual_id {
            return true;
        }

        if type_environment.is_option(actual_id) {
            let Some(actual_inner) = type_environment.option_inner_type(actual_id) else {
                return false;
            };

            if actual_inner == type_environment.builtins().none
                || expected_inner == type_environment.builtins().none
            {
                return true;
            }

            return actual_inner == expected_inner;
        }
    }

    expected_id == actual_id
}

/// Returns true when postfix propagation can bubble `actual_error_id` into a function whose
/// fallible error slot is `expected_error_id`.
///
/// WHAT: postfix `!` has a narrower policy than ordinary type compatibility: exact equality or
/// one-level contextual option wrapping from `E` into `E?`.
/// WHY: fallible propagation must not normalize raw result values through the general
/// compatibility lattice, but it still needs the approved optional-error boundary.
pub(crate) fn is_postfix_error_compatible(
    expected_error_id: TypeId,
    actual_error_id: TypeId,
    type_environment: &TypeEnvironment,
) -> bool {
    expected_error_id == actual_error_id
        || type_environment.option_inner_type(expected_error_id) == Some(actual_error_id)
}

// --------------------------------------------------------
// Internal helpers
// --------------------------------------------------------

fn fresh_mutable_rvalue_type_compatible(
    expected_id: TypeId,
    actual_id: TypeId,
    type_environment: &TypeEnvironment,
) -> bool {
    if is_type_compatible(expected_id, actual_id, type_environment) {
        return true;
    }

    // Fresh collection literals are produced as immutable-owned values by default, but
    // mutable call slots own and materialize their own hidden local before the call.
    // Inner element type compatibility still has to hold.
    if let (Some(expected_shape), Some(actual_shape)) = (
        type_environment.collection_shape(expected_id),
        type_environment.collection_shape(actual_id),
    ) {
        return expected_shape.fixed_capacity
            == type_environment.collection_fixed_capacity(actual_id)
            && is_type_compatible(
                expected_shape.element_type,
                actual_shape.element_type,
                type_environment,
            );
    }

    false
}

#[cfg(test)]
#[path = "tests/compatibility_tests.rs"]
mod compatibility_tests;
