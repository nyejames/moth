//! Shared semantic call-summary vocabulary.
//!
//! WHAT: owns backend-neutral parameter, mutation, transfer, return-alias and escaping
//! builtin-failure facts shared by semantic convergence and the public-interface draft.
//! WHY: both stages consume the same semantic contract. Keeping the vocabulary at the frontend
//! boundary prevents either stage from becoming the source of a second interpretation.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::expressions::OPTION_SOME_VARIANT_INDEX;
use crate::compiler_frontend::hir::functions::HirFunctionReturnContract;
use crate::compiler_frontend::hir::hir_datatypes::classify_hir_type;
use crate::compiler_frontend::hir::module::HirChoice;
use crate::compiler_frontend::hir::structs::HirStruct;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use std::sync::Arc;

use self::typed::TypedCallAllocationFacts;
use self::typed::lane::OrderedDescriptor;
pub(crate) mod typed;

/// The source-level access contract for one function parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PublicCallParameterAccess {
    Shared,
    Mutable,
}

/// The mutation effect observed for one parameter's root during borrow validation.
/// A write can change contents without changing or retaining any reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PublicCallMutationEffect {
    NoWrite,
    Writes,
}

/// Owned semantic facts for one parameter, retained in source parameter order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PublicCallParameterSummary {
    pub access: PublicCallParameterAccess,
    pub mutation: PublicCallMutationEffect,
}

/// Allocation evidence at the call boundary. Pending is the fixed-point seed, not fresh
/// storage or an effect-free returning call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FunctionReturnAliasSummary {
    Pending,
    Known(Box<typed::TypedCallAllocationFacts>),
}

impl FunctionReturnAliasSummary {
    /// Pending and a solved contract with no continuations or executed effects
    /// are equivalent during the fixed point, but not at mandatory validation.
    #[cfg(test)]
    pub(crate) fn same_allocation_transfer_as(&self, next: &Self) -> bool {
        same_typed_allocation_transfer_as(self.facts(), next.facts())
    }

    pub(crate) fn facts(&self) -> Option<&typed::TypedCallAllocationFacts> {
        match self {
            Self::Known(facts) => Some(facts),
            Self::Pending => None,
        }
    }
}

#[cfg(test)]
pub(crate) fn same_typed_allocation_transfer_as(
    previous: Option<&typed::TypedCallAllocationFacts>,
    next: Option<&typed::TypedCallAllocationFacts>,
) -> bool {
    match (previous, next) {
        (None, Some(facts)) | (Some(facts), None) => facts.is_transfer_bottom(),
        _ => previous == next,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct CallResultPath {
    pub slot: usize,
    pub path: Vec<CallField>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct CallParameterPath {
    pub index: usize,
    pub path: Vec<CallField>,
}

/// Ordinals in the resolved declaration layout, never donor-local HIR identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum CallField {
    Field(u32),
    Payload { variant: u32, field: u32 },
    Elem,
    MapKey,
}

/// The equivalent selector in the current HIR layout.
pub(crate) enum CallFieldHir {
    Field(u32),
    /// Valid ordinal whose enclosing type was not materialised into a local HIR struct.
    UnmaterializedField(u32),
    Payload {
        variant: u32,
        field: u32,
    },
    Elem,
    MapKey,
}

impl CallField {
    /// An element or map-key selector stands for every element or key, not one child.
    pub(crate) fn is_collapsed(self) -> bool {
        matches!(self, Self::Elem | Self::MapKey)
    }

    /// Visit the selector and declared type of every immediate child of `ty`, in declaration
    /// order. This is the one enumeration of call selectors; summary extraction and live opaque
    /// transfer both use it.
    pub(crate) fn for_each_child<E>(
        ty: TypeId,
        types: &TypeEnvironment,
        mut visit: impl FnMut(Self, TypeId) -> Result<(), E>,
    ) -> Result<(), E> {
        if let Some(element) = types.collection_element_type(ty) {
            visit(Self::Elem, element)?;
        } else if let Some(map) = types.map_shape(ty) {
            visit(Self::MapKey, map.key_type)?;
            visit(Self::Elem, map.value_type)?;
        } else if let Some(inner) = types.option_inner_type(ty) {
            visit(
                Self::Payload {
                    variant: OPTION_SOME_VARIANT_INDEX as u32,
                    field: 0,
                },
                inner,
            )?;
        } else {
            if let Some(fields) = types.fields_for(ty) {
                for (ordinal, field) in fields.iter().enumerate() {
                    visit(Self::Field(ordinal as u32), field.type_id)?;
                }
            }
            if let Some(variants) = types.variants_for(ty) {
                for (variant, definition) in variants.iter().enumerate() {
                    for (field, definition) in definition.payload.iter().enumerate() {
                        visit(
                            Self::Payload {
                                variant: variant as u32,
                                field: field as u32,
                            },
                            definition.type_id,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Resolve a canonical selector even when a concrete nominal has not acquired local HIR IDs.
    pub(crate) fn type_child(self, ty: TypeId, types: &TypeEnvironment) -> Option<TypeId> {
        match self {
            Self::Field(ordinal) => Some(types.fields_for(ty)?.get(ordinal as usize)?.type_id),
            Self::Payload { variant, field } => {
                if let Some(inner) = types.option_inner_type(ty) {
                    return (variant as usize == OPTION_SOME_VARIANT_INDEX && field == 0)
                        .then_some(inner);
                }
                let payload = &types.variants_for(ty)?.get(variant as usize)?.payload;
                Some(payload.get(field as usize)?.type_id)
            }
            Self::Elem => types
                .collection_element_type(ty)
                .or_else(|| types.map_shape(ty).map(|map| map.value_type)),
            Self::MapKey => Some(types.map_shape(ty)?.key_type),
        }
    }

    pub(crate) fn hir_child(
        self,
        ty: TypeId,
        types: &TypeEnvironment,
        structs: &[HirStruct],
        choices: &[HirChoice],
    ) -> Option<(CallFieldHir, TypeId)> {
        let structure = match self {
            Self::Field(_) => structs.iter().find(|layout| layout.frontend_type_id == ty),
            _ => None,
        };
        let choice = match self {
            Self::Field(_) | Self::Payload { .. } => {
                choices.iter().find(|layout| layout.frontend_type_id == ty)
            }
            _ => None,
        };
        self.hir_child_with_layout(ty, types, structure, choice)
    }

    pub(crate) fn hir_child_with_layout(
        self,
        ty: TypeId,
        types: &TypeEnvironment,
        structure: Option<&HirStruct>,
        choice: Option<&HirChoice>,
    ) -> Option<(CallFieldHir, TypeId)> {
        match self {
            Self::Field(ordinal) => {
                if let Some(layout) = structure {
                    let field = layout.fields.get(ordinal as usize)?;
                    Some((CallFieldHir::Field(field.id.0), field.ty))
                } else if let Some(layout) = choice {
                    let field = layout.common_fields.get(ordinal as usize)?;
                    Some((CallFieldHir::Field(field.id.0), field.ty))
                } else {
                    Some((
                        CallFieldHir::UnmaterializedField(ordinal),
                        self.type_child(ty, types)?,
                    ))
                }
            }
            Self::Payload { variant, field } => {
                let child = if let Some(layout) = choice {
                    layout
                        .variants
                        .get(variant as usize)?
                        .fields
                        .get(field as usize)?
                        .ty
                } else {
                    self.type_child(ty, types)?
                };
                Some((CallFieldHir::Payload { variant, field }, child))
            }
            Self::Elem => Some((CallFieldHir::Elem, self.type_child(ty, types)?)),
            Self::MapKey => Some((CallFieldHir::MapKey, self.type_child(ty, types)?)),
        }
    }
}

/// Complete semantic call contract for one function, callback parameter or closure effect.
///
/// Parameter positions use vector order and the indices in [`FunctionReturnAliasSummary`]. No
/// donor-local HIR identity crosses this frontend semantic boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PublicCallSummary {
    pub parameters: Vec<PublicCallParameterSummary>,
    /// Executed retention and permissions, plus guarded postconditions for each continuation.
    pub return_alias: FunctionReturnAliasSummary,
    /// Whether unhandled implicit builtin failure escapes the function boundary.
    /// Signature-only `false` is the initial convergence value, not proof of infallibility.
    pub escapes_builtin_failure: bool,
    /// Whether any statically selected fast numeric operation or fast contract is reachable.
    ///
    /// WHAT: the `must NOT_USE_FAST_MATH` guarantee bit. `false` after constraint convergence is
    ///       proof for a Moth-source callee. The initial `false` is a seed, not evidence.
    /// WHY: guarantees ride the existing call summary and interface equality instead of a
    ///      separate fingerprint type. Constraint convergence widens it monotonically.
    pub uses_fast_semantics: bool,
    /// Whether a reachable Moth semantic trap can execute in the function.
    pub may_trap: bool,
    /// Whether a recoverable builtin error can escape the function through any channel.
    ///
    /// Deliberately independent of [`Self::escapes_builtin_failure`]: that field routes private
    /// failure lanes, while this field records the post-lane proof-based escape fact.
    pub may_fail: bool,
    /// Whether a reachable call can suspend the current task, or lacks evidence that it cannot.
    ///
    /// The initial `false` is a seed. It proves absence only after constraint convergence.
    pub may_suspend: bool,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<FunctionReturnAliasSummary>() == 8);
    assert!(size_of::<PublicCallSummary>() == 40);
};

impl PublicCallSummary {
    /// Invalidate body-derived borrow facts without discarding declaration or failure facts.
    pub(crate) fn reset_graph_payload(&mut self) {
        // A different graph needs a new solve. A solved summary with bottom lanes would
        // instead claim that neither continuation is reachable.
        self.return_alias = FunctionReturnAliasSummary::Pending;
        for parameter in &mut self.parameters {
            parameter.mutation = PublicCallMutationEffect::NoWrite;
        }
    }
}

/// The result of validating one retained call-summary transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PublicCallSummaryTransition {
    Unchanged,
    Widened,
}

/// Validates one concrete call summary against its declaration-owned parameter access contract.
///
/// Checks the AST signature and borrow-summary access, mutation and transfer contract.
/// WHY: declared access remains stable for generic and concrete callables, while borrow validation
/// owns executable effects. This boundary rejects impossible access/transfer combinations
/// without making either producer inspect the other's source representation.
pub(crate) fn validate_public_call_parameter_contract(
    declared_parameter_access: impl ExactSizeIterator<Item = PublicCallParameterAccess>,
    summary: &PublicCallSummary,
) -> Result<(), InfrastructureFailure> {
    if summary.parameters.len() != declared_parameter_access.len() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public call summary has {} parameter(s), but its declaration has {} parameter(s)",
                summary.parameters.len(),
                declared_parameter_access.len()
            ),
        ));
    }

    for (parameter_index, (declared_access, parameter)) in declared_parameter_access
        .zip(&summary.parameters)
        .enumerate()
    {
        validate_parameter_summary(parameter_index, declared_access, parameter)?;
    }

    Ok(())
}

/// Validate that a newly computed call summary preserves the finite widening order.
///
/// WHAT: checks invariant fields and the mutation, return-alias and escaping
///       builtin-failure partial orders before a summary replaces an already retained summary.
/// WHY: convergence must make progress through one explicit finite order. Silently accepting a
///      narrowing or incomparable transition would make scheduling order observable and hide an
///      error in the summary producer.
#[cfg(test)]
pub(in crate::compiler_frontend) fn validate_public_call_summary_transition(
    previous: &PublicCallSummary,
    next: &PublicCallSummary,
) -> Result<PublicCallSummaryTransition, InfrastructureFailure> {
    validate_public_call_summary_transition_with_ordered(previous, next, None)
}

pub(crate) fn validate_public_call_summary_transition_with_ordered(
    previous: &PublicCallSummary,
    next: &PublicCallSummary,
    expected: Option<&Arc<OrderedDescriptor>>,
) -> Result<PublicCallSummaryTransition, InfrastructureFailure> {
    let effects_widened = validate_call_effect_transition(previous, next)?;
    let transfer =
        validate_call_allocation_transition_with_ordered(Some(previous), next, None, expected)?;
    Ok(if effects_widened {
        PublicCallSummaryTransition::Widened
    } else {
        transfer
    })
}

/// Non-allocation effects are checked alongside an admitted allocation delivery.
pub(crate) fn validate_call_effect_transition(
    previous: &PublicCallSummary,
    next: &PublicCallSummary,
) -> Result<bool, InfrastructureFailure> {
    if previous.parameters.len() != next.parameters.len() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "public call summary transition changed parameter count",
        ));
    }

    let mut widened = false;
    if previous.escapes_builtin_failure && !next.escapes_builtin_failure {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "public call summary transition narrowed escaping builtin failure",
        ));
    }
    widened |= previous.escapes_builtin_failure != next.escapes_builtin_failure;

    // Constraint evidence is one more finite false->true order. A narrowing transition would mean
    // a later pass replaced proved-absent evidence with blank, so reject it like any other
    // narrowing instead of letting pass order change the guarantee.
    for (name, previous, next) in [
        (
            "fast semantics",
            previous.uses_fast_semantics,
            next.uses_fast_semantics,
        ),
        ("trap", previous.may_trap, next.may_trap),
        ("recoverable failure", previous.may_fail, next.may_fail),
        ("suspension", previous.may_suspend, next.may_suspend),
    ] {
        if previous && !next {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("public call summary transition narrowed {name}"),
            ));
        }
        widened |= previous != next;
    }

    for (parameter_index, (previous, next)) in
        previous.parameters.iter().zip(&next.parameters).enumerate()
    {
        validate_parameter_summary(parameter_index, previous.access, previous)?;
        validate_parameter_summary(parameter_index, previous.access, next)?;

        match (previous.mutation, next.mutation) {
            (PublicCallMutationEffect::NoWrite, PublicCallMutationEffect::NoWrite)
            | (PublicCallMutationEffect::Writes, PublicCallMutationEffect::Writes) => {}
            (PublicCallMutationEffect::NoWrite, PublicCallMutationEffect::Writes) => {
                widened = true;
            }
            (PublicCallMutationEffect::Writes, PublicCallMutationEffect::NoWrite) => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "public call summary transition narrowed parameter {parameter_index} mutation"
                    ),
                ));
            }
        }
    }

    Ok(widened)
}

fn sorted_subset<T: Ord>(previous: &[T], next: &[T]) -> bool {
    let mut next = next.iter();
    previous
        .iter()
        .all(|atom| next.by_ref().find(|candidate| *candidate >= atom) == Some(atom))
}

fn validate_parameter_summary(
    parameter_index: usize,
    declared_access: PublicCallParameterAccess,
    parameter: &PublicCallParameterSummary,
) -> Result<(), InfrastructureFailure> {
    if parameter.access != declared_access {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public call summary parameter {parameter_index} has {:?} access, but its declaration has {:?} access",
                parameter.access, declared_access
            ),
        ));
    }

    if declared_access == PublicCallParameterAccess::Shared
        && parameter.mutation == PublicCallMutationEffect::Writes
    {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "public call summary parameter {parameter_index} has an invalid effect combination for {:?} access: {parameter:?}",
                declared_access,
            ),
        ));
    }

    Ok(())
}

/// Compare allocation rows bound to the same declaration and structural epoch.
///
/// The retained declaration supplies parameter access. Where the caller has the
/// declaration's outcome arities, use them rather than inferring them from the rows.
#[cfg(test)]
pub(crate) fn validate_call_allocation_transition(
    previous: Option<&PublicCallSummary>,
    next: &PublicCallSummary,
    declared_outcomes: Option<(Option<usize>, bool)>,
) -> Result<PublicCallSummaryTransition, InfrastructureFailure> {
    validate_call_allocation_transition_with_ordered(previous, next, declared_outcomes, None)
}

pub(crate) fn validate_call_allocation_transition_with_ordered(
    previous: Option<&PublicCallSummary>,
    next: &PublicCallSummary,
    declared_outcomes: Option<(Option<usize>, bool)>,
    expected: Option<&Arc<OrderedDescriptor>>,
) -> Result<PublicCallSummaryTransition, InfrastructureFailure> {
    increment_frontend_counter(FrontendCounter::BorrowAllocationPreflights);
    let facts = next.return_alias.facts();
    let declared_outcomes = if declared_outcomes.is_none()
        && let (Some(before), Some(after)) =
            (previous.and_then(|row| row.return_alias.facts()), facts)
    {
        let old_slots = before.success.result_extent();
        let new_slots = after.success.result_extent();
        if old_slots < new_slots && before.success_can_return() {
            return Err(allocation_error(
                "typed outcome is missing result descriptors",
            ));
        }
        Some((
            Some(old_slots.max(new_slots)),
            before.error.can_return() || after.error.can_return(),
        ))
    } else {
        declared_outcomes
    };
    CallAllocationAdmission::new_with_ordered(&next.parameters, facts, declared_outcomes, expected)?
        .transition(previous)
}

#[inline]
fn with_parameter_access<R>(
    parameters: &[PublicCallParameterSummary],
    use_access: impl FnOnce(&[PublicCallParameterAccess]) -> R,
) -> R {
    let mut inline = [PublicCallParameterAccess::Shared; 8];
    if let Some(access) = inline.get_mut(..parameters.len()) {
        for (slot, parameter) in access.iter_mut().zip(parameters) {
            *slot = parameter.access;
        }
        use_access(access)
    } else {
        let access: Vec<_> = parameters
            .iter()
            .map(|parameter| parameter.access)
            .collect();
        use_access(&access)
    }
}

pub(in crate::compiler_frontend) fn allocation_outcomes(
    contract: &HirFunctionReturnContract,
) -> (Option<usize>, bool) {
    let ordinary = contract.ordinary();
    (
        ordinary.map(|shape| shape.success().len()),
        ordinary.is_some_and(|shape| shape.is_fallible()),
    )
}

/// One incoming row checked against one outcome contract. A delivery can reuse
/// this check for mirrors of that contract, but must compare every retained row.
/// Each receiver counts its preflight before candidate admission or cache lookup.
pub(crate) struct CallAllocationAdmission<'a> {
    parameters: &'a [PublicCallParameterSummary],
    facts: Option<&'a TypedCallAllocationFacts>,
    expected: Option<&'a Arc<OrderedDescriptor>>,
}

impl<'a> CallAllocationAdmission<'a> {
    #[cfg(test)]
    pub(crate) fn new(
        parameters: &'a [PublicCallParameterSummary],
        facts: Option<&'a TypedCallAllocationFacts>,
        declared_outcomes: Option<(Option<usize>, bool)>,
    ) -> Result<Self, InfrastructureFailure> {
        Self::new_with_ordered(parameters, facts, declared_outcomes, None)
    }

    pub(crate) fn new_with_ordered(
        parameters: &'a [PublicCallParameterSummary],
        facts: Option<&'a TypedCallAllocationFacts>,
        declared_outcomes: Option<(Option<usize>, bool)>,
        expected: Option<&'a Arc<OrderedDescriptor>>,
    ) -> Result<Self, InfrastructureFailure> {
        if let Some(facts) = facts {
            let (success_slots, error_slot) = declared_outcomes.unwrap_or_else(|| {
                if let Some(expected) = expected {
                    return (Some(expected.result_supports.len()), false);
                }
                (
                    Some(facts.success.result_extent()),
                    facts.error.can_return(),
                )
            });
            increment_frontend_counter(FrontendCounter::BorrowAllocationAdmissions);
            with_parameter_access(parameters, |access| {
                facts.validate_with_ordered(
                    &facts.shape(access, success_slots, error_slot),
                    expected,
                )
            })?;
        } else if let Some(expected) = expected {
            with_parameter_access(parameters, |access| {
                expected.validate_pending(access, declared_outcomes)
            })?;
        }
        Ok(Self {
            parameters,
            facts,
            expected,
        })
    }

    pub(crate) fn has_transfer(&self) -> bool {
        self.facts.is_some_and(|facts| !facts.is_transfer_bottom())
    }

    pub(crate) fn transition(
        &self,
        previous: Option<&PublicCallSummary>,
    ) -> Result<PublicCallSummaryTransition, InfrastructureFailure> {
        let before = if let Some(previous) = previous {
            if previous.parameters.len() != self.parameters.len()
                || previous
                    .parameters
                    .iter()
                    .zip(self.parameters)
                    .any(|(before, next)| before.access != next.access)
            {
                return Err(allocation_error(
                    "typed call input changed its parameter declaration",
                ));
            }
            previous.return_alias.facts()
        } else {
            None
        };
        if let (Some(before), Some(expected)) = (before, self.expected) {
            before.validate_ordered_binding(expected)?;
        }
        if before == self.facts {
            return Ok(PublicCallSummaryTransition::Unchanged);
        }
        if let Some(before) = before {
            let Some(next) = self.facts else {
                return Err(allocation_error("solved typed call became pending"));
            };
            // Admission checks the incoming row; containment compares the whole transfer.
            if !next.contains_transfer(before) {
                return Err(allocation_error("typed call postconditions narrowed"));
            }
        }
        Ok(PublicCallSummaryTransition::Widened)
    }
}

fn strictly_sorted<T: Ord>(atoms: impl IntoIterator<Item = T>) -> bool {
    atoms.into_iter().is_sorted_by(|left, right| left < right)
}

/// A declaration-side walk can reach a nominal whose provider layout has not been closed in yet.
/// Actual HIR walks must resolve the entire selector path.
pub(crate) enum CallPathType<T> {
    Known(T),
    Unavailable,
}

/// A typed endpoint may be a scalar cell or an allocation. Unavailable provider
/// layouts are not evidence for either classification.
#[derive(Clone)]
pub(crate) struct CallEndpoint<T> {
    pub ty: T,
    pub allocation: bool,
}

impl CallEndpoint<TypeId> {
    pub(crate) fn hir(ty: TypeId, types: &TypeEnvironment) -> Option<Self> {
        Some(Self {
            ty,
            allocation: classify_hir_type(ty, types)
                .ok()?
                .has_in_place_mutation_surface(),
        })
    }
}

pub(crate) fn allocation_error(message: impl std::fmt::Display) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!("public call summary allocation facts: {message}"),
    )
}
