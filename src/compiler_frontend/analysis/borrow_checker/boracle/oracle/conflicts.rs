//! Runtime overlap and completed-trace conflict decisions.
//!
//! WHAT: compares dynamic graph targets, maps accesses to holder coverage and applies the exact
//!       capability interval rule after a forward execution completes.
//! WHY: static place and origin overlap is intentionally not the owner of operational legality.

use super::OracleLimitReason;
use super::state::{
    CapabilityEndReason, CapabilitySource, OracleState, PlaceIndex, RuntimeAccessTarget,
    RuntimeCapability, RuntimeCapabilityId,
};
use super::traces::{RuntimeConflictWitness, TraceEntry};
use crate::compiler_frontend::analysis::borrow_checker::problem::{
    AccessKind, BorrowProblem, CallResultProvenance, Event, EventKind, OriginKind, Place, PlaceId,
    ProjectionElem, RebindValue, TerminatorEventKind, UseKind,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound::{Excluded, Unbounded};

// The independent static-origin and shared structural overlap lanes stay distinct at boracle/relations.rs:237 and problem/places.rs:64.
// Independence contract: boracle/oracle/mod.rs:5-6 and docs/developer-docs/memory-management/boracle/boracle-operational-oracle.mtf:22; differential evidence: boracle/tests/differential.rs:21-32.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DynamicOverlap {
    Disjoint,
    Overlap,
    Undecidable,
}

// The independent static loan-liveness logic is at boracle/loans.rs:989.
// Independence contract: boracle/oracle/mod.rs:5-6 and docs/developer-docs/memory-management/boracle/boracle-operational-oracle.mtf:22; differential evidence: boracle/tests/differential.rs:21-32.
pub(crate) fn exercise_capabilities(
    problem: &BorrowProblem,
    state: &mut OracleState,
    place_id: PlaceId,
    target: &RuntimeAccessTarget,
    event_index: usize,
) -> Result<Box<[RuntimeCapabilityId]>, InfrastructureFailure> {
    let place = problem.places().get(place_id.index()).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::BorrowChecking,
            format!("Boracle oracle cannot locate access place {:?}", place_id),
        )
    })?;
    if place.id != place_id {
        return Err(InfrastructureFailure::internal(
            CompilerStage::BorrowChecking,
            format!(
                "Boracle oracle access place index {:?} names {:?}",
                place_id, place.id
            ),
        ));
    }

    let mut exercised = Vec::new();
    for (&capability_id, capability) in &state.capabilities {
        // An invocation reservation protects the target, but grants no caller authority.
        if capability.source.invocation().is_some() {
            continue;
        }
        let mut covered = false;
        let mut covered_through_surviving_holder = false;
        for holder_id in &capability.holders {
            if holder_covers_place(problem, *holder_id, place) {
                covered = true;
                covered_through_surviving_holder |= !capability.retired_holders.contains(holder_id);
            }
        }
        if !covered {
            continue;
        }
        if capability.explicit_end.is_some_and(|end| event_index > end) {
            match capability.end_reason {
                Some(CapabilityEndReason::HolderRetired) if !covered_through_surviving_holder => {
                    continue;
                }
                Some(CapabilityEndReason::HolderRetired) => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::BorrowChecking,
                        format!(
                            "Boracle oracle access at event {} exercises capability {:?} after its end",
                            event_index, capability_id
                        ),
                    ));
                }
                Some(CapabilityEndReason::LoanKill) if !covered_through_surviving_holder => {
                    continue;
                }
                Some(CapabilityEndReason::LoanKill)
                    if has_later_covering_capability(
                        state,
                        problem,
                        capability_id,
                        capability.source,
                        place,
                        target,
                    ) =>
                {
                    continue;
                }
                Some(CapabilityEndReason::LoanKill) => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::BorrowChecking,
                        format!(
                            "Boracle oracle access at event {} exercises capability {:?} after its end",
                            event_index, capability_id
                        ),
                    ));
                }
                None => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::BorrowChecking,
                        format!(
                            "Boracle oracle capability {:?} has an end without a reason",
                            capability_id
                        ),
                    ));
                }
            }
        }
        exercised.push(capability_id);
    }
    for &capability_id in &exercised {
        let capability = state.capabilities.get_mut(&capability_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::BorrowChecking,
                "Boracle oracle lost a capability row",
            )
        })?;
        capability.last_exercised = event_index;
    }
    Ok(exercised.into_boxed_slice())
}

fn holder_covers_place(problem: &BorrowProblem, holder_id: PlaceId, place: &Place) -> bool {
    problem
        .places()
        .get(holder_id.index())
        .is_some_and(|holder| {
            holder.id == holder_id
                && holder.root == place.root
                && holder.projections.len() <= place.projections.len()
                && holder.projections.as_ref() == &place.projections[..holder.projections.len()]
        })
}

/// A shared actual can carry a borrow of a different target from the wrapper it presents.
pub(crate) fn carried_shared_targets(
    problem: &BorrowProblem,
    state: &OracleState,
    argument: PlaceId,
    primary: RuntimeCapabilityId,
    issue_index: usize,
) -> Vec<RuntimeAccessTarget> {
    let place = &problem.places()[argument.index()];
    let primary = &state.capabilities[&primary];
    let mut targets = Vec::new();
    for capability in state.capabilities.values() {
        if capability.kind != AccessKind::Shared
            || capability.source.invocation().is_some()
            || capability
                .explicit_end
                .is_some_and(|end| end <= issue_index)
            || capability.target == primary.target && capability.path == primary.path
            || !capability.holders.iter().any(|&holder| {
                !capability.retired_holders.contains(&holder)
                    && (holder_covers_place(problem, holder, place)
                        || holder_covers_place(
                            problem,
                            argument,
                            &problem.places()[holder.index()],
                        ))
            })
        {
            continue;
        }
        let target = capability.target();
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    targets
}
fn capability_covers_place(
    problem: &BorrowProblem,
    capability: &RuntimeCapability,
    place: &Place,
) -> bool {
    capability
        .holders
        .iter()
        .any(|holder_id| holder_covers_place(problem, *holder_id, place))
}

fn has_later_covering_capability(
    state: &OracleState,
    problem: &BorrowProblem,
    capability_id: RuntimeCapabilityId,
    source: CapabilitySource,
    place: &Place,
    target: &RuntimeAccessTarget,
) -> bool {
    state
        .capabilities
        .range((Excluded(capability_id), Unbounded))
        .any(|(_, capability)| {
            capability.source == source
                && matches!(
                    dynamic_targets_overlap(&capability.target(), target),
                    DynamicOverlap::Overlap
                )
                && capability_covers_place(problem, capability, place)
        })
}

pub(crate) fn dynamic_targets_overlap(
    left: &RuntimeAccessTarget,
    right: &RuntimeAccessTarget,
) -> DynamicOverlap {
    if left.node != right.node {
        return DynamicOverlap::Disjoint;
    }

    let common_length = left.path.len().min(right.path.len());
    for index in 0..common_length {
        let left_element = left.path[index];
        let right_element = right.path[index];
        if left_element == right_element {
            continue;
        }
        return match (left_element, right_element) {
            (
                ProjectionElem::Discriminant | ProjectionElem::Selection,
                ProjectionElem::Field(_) | ProjectionElem::Payload { .. },
            )
            | (
                ProjectionElem::Field(_) | ProjectionElem::Payload { .. },
                ProjectionElem::Discriminant | ProjectionElem::Selection,
            )
            | (ProjectionElem::Discriminant, ProjectionElem::Selection)
            | (ProjectionElem::Selection, ProjectionElem::Discriminant) => DynamicOverlap::Disjoint,
            (ProjectionElem::Field(left), ProjectionElem::Field(right)) if left != right => {
                DynamicOverlap::Disjoint
            }
            (ProjectionElem::Field(_), ProjectionElem::Payload { .. })
            | (ProjectionElem::Payload { .. }, ProjectionElem::Field(_)) => {
                DynamicOverlap::Disjoint
            }
            (
                ProjectionElem::Payload {
                    variant: left_variant,
                    field: left_field,
                },
                ProjectionElem::Payload {
                    variant: right_variant,
                    field: right_field,
                },
            ) if left_variant == right_variant && left_field != right_field => {
                DynamicOverlap::Disjoint
            }
            (ProjectionElem::FixedIndex(left), ProjectionElem::FixedIndex(right))
                if left != right =>
            {
                DynamicOverlap::Disjoint
            }
            _ => DynamicOverlap::Undecidable,
        };
    }
    DynamicOverlap::Overlap
}

pub(crate) fn find_interval_conflict(
    problem: &BorrowProblem,
    entries: &[TraceEntry],
    capabilities: &BTreeMap<RuntimeCapabilityId, RuntimeCapability>,
) -> Result<Option<RuntimeConflictWitness>, OracleLimitReason> {
    // A proven conflict outranks an undecidable pair, so the first undecidable reason is retained
    // and the scan continues. Returning the unknown immediately would hide a definite witness that
    // a later capability or a later access proves, and would report a real conflict as
    // inconclusive. The retained reason is the first in this deterministic iteration order.
    let mut undecidable: Option<OracleLimitReason> = None;
    for entry in entries {
        if let Some(access) = &entry.access {
            for (&id, capability) in capabilities {
                let reservation = matches!(capability.source, CapabilitySource::CallReservation(_));
                if access.exercised.contains(&id)
                    || entry.index < capability.issue_index
                    || entry.index > capability.conflict_end()
                    || access.kind == AccessKind::Shared
                        && (capability.kind == AccessKind::Shared || reservation)
                    || access.reservation && capability.kind == AccessKind::Shared
                {
                    continue;
                }
                let selection = selection_place(problem, capability);
                if let Some(witness) = check_overlap(
                    entry,
                    access.kind,
                    &access.target,
                    id,
                    capability,
                    &mut undecidable,
                    ((reservation || access.reservation)
                        && capability
                            .holders
                            .iter()
                            .any(|&holder| whole_prefix(problem, access.place, holder)))
                        || selection
                            .is_some_and(|place| selection_prefix(problem, access.place, place))
                        || selection.is_some()
                            && access.target.path.is_empty()
                            && capability.path.is_empty()
                            && access.ancestor_nodes.contains(&capability.target)
                        || capture_subject_replaced(
                            problem,
                            capability,
                            access.place,
                            &access.target,
                        ),
                ) {
                    return Ok(Some(witness));
                }
            }
        }
        for &id in &entry.issued_capabilities {
            let issued = &capabilities[&id];
            let acquisition =
                issued.kind == AccessKind::Exclusive && issued.source.invocation().is_none();
            let carried = issued.kind == AccessKind::Shared
                && issued.source.invocation().is_some()
                && entry
                    .access
                    .as_ref()
                    .is_some_and(|access| !access.exercised.contains(&id));
            if !acquisition && !carried {
                continue;
            }
            let target = issued.target();
            let acquired = if acquisition {
                match problem
                    .events()
                    .get(entry.event.index())
                    .map(|event| &event.kind)
                {
                    Some(
                        EventKind::ExclusiveAlias { source, .. }
                        | EventKind::ExclusiveAliasFromPlace { source, .. },
                    ) => Some(*source),
                    Some(EventKind::LoanIssue { loan }) => {
                        Some(problem.loans()[loan.index()].place)
                    }
                    _ => None,
                }
            } else {
                None
            };
            for (&id, earlier) in capabilities {
                if earlier.issue_index >= entry.index
                    || earlier.conflict_end() < entry.index
                    || if acquisition {
                        !matches!(earlier.source, CapabilitySource::CallReservation(_))
                    } else {
                        !matches!(earlier.source, CapabilitySource::CallArgument(_))
                            || earlier.kind != AccessKind::Exclusive
                    }
                {
                    continue;
                }
                if let Some(witness) = check_overlap(
                    entry,
                    issued.kind,
                    &target,
                    id,
                    earlier,
                    &mut undecidable,
                    acquired.is_some_and(|place| {
                        earlier
                            .holders
                            .iter()
                            .any(|&holder| whole_prefix(problem, place, holder))
                    }),
                ) {
                    return Ok(Some(witness));
                }
            }
        }
        for &activated_id in &entry.activations {
            let activated = &capabilities[&activated_id];
            let target = activated.target();
            for (&id, capability) in capabilities {
                if capability.kind != AccessKind::Shared
                    || capability.issue_index >= entry.index
                    || capability.conflict_end() < entry.index
                {
                    continue;
                }
                if let Some(witness) = check_overlap(
                    entry,
                    AccessKind::Exclusive,
                    &target,
                    id,
                    capability,
                    &mut undecidable,
                    (selection_place(problem, capability).is_some()
                        && target.path.is_empty()
                        && capability.path.is_empty()
                        && entry
                            .activation_ancestors
                            .get(&activated_id)
                            .is_some_and(|ancestors| ancestors.contains(&capability.target)))
                        || activated.holders.iter().any(|&whole| {
                            capture_subject_replaced(problem, capability, whole, &target)
                                || capability
                                    .holders
                                    .iter()
                                    .any(|&holder| whole_prefix(problem, whole, holder))
                        }),
                ) {
                    return Ok(Some(witness));
                }
            }
        }
    }
    match undecidable {
        Some(reason) => Err(reason),
        None => Ok(None),
    }
}

/// Carry capture validity with each concrete capability, not with a static local name.
/// The completed trace can then retain it after an ancestor holder has left scope.
pub(super) fn propagate_capture_subjects(
    problem: &BorrowProblem,
    place_index: &PlaceIndex,
    state: &mut OracleState,
    event: &Event,
    event_index: usize,
    max_dynamic_generations: usize,
) -> Result<Result<(), OracleLimitReason>, InfrastructureFailure> {
    let mut updates = Vec::new();
    for (&id, capability) in &state.capabilities {
        if capability.issue_index != event_index {
            continue;
        }
        let mut subjects = BTreeSet::new();
        for holder in &capability.holders {
            let binding = problem.places()[holder.index()].root;
            subjects.extend(problem.bindings()[binding.index()].pattern_capture_subject);
        }
        let direct_subjects = subjects.clone();
        let mut targets = Vec::new();
        let sources: Vec<PlaceId> = match &event.kind {
            EventKind::Alias { source, .. }
            | EventKind::AliasFromPlace { source, .. }
            | EventKind::ExclusiveAlias { source, .. }
            | EventKind::ExclusiveAliasFromPlace { source, .. }
            | EventKind::Projection { source, .. }
            | EventKind::Rebind {
                value: RebindValue::AliasFromPlace(source),
                ..
            } => vec![*source],
            EventKind::Aggregate {
                destination,
                fields,
                ..
            } => fields
                .iter()
                .filter(|field| {
                    let holder = place_index
                        .projected_place(problem, destination.place(), field.projection)
                        .unwrap_or(destination.place());
                    capability.holders.contains(&holder)
                })
                .map(|field| field.source)
                .collect(),
            EventKind::Terminator {
                kind: TerminatorEventKind::Jump { arguments, .. },
            } => arguments
                .iter()
                .filter(|argument| capability.holders.contains(&argument.destination.place()))
                .map(|argument| argument.source)
                .collect(),
            EventKind::CallEffect(effect) => effect
                .results
                .iter()
                .filter(|result| capability.holders.contains(&result.destination.place()))
                .flat_map(
                    |result| match &problem.origins()[result.origin.index()].kind {
                        OriginKind::CallResult {
                            provenance: CallResultProvenance::AliasParams(indices),
                            ..
                        } => indices
                            .iter()
                            .filter_map(|index| effect.arguments.get(*index))
                            .map(|argument| argument.place)
                            .collect::<Vec<_>>(),
                        _ => Vec::new(),
                    },
                )
                .collect(),
            EventKind::CallArgument { argument, .. } => vec![argument.place],
            _ => Vec::new(),
        };
        for parent in state.capabilities.values() {
            if parent.issue_index >= event_index
                || parent.explicit_end.is_some_and(|end| end < event_index)
            {
                continue;
            }
            if parent.holders.iter().any(|holder| {
                if parent.retired_holders.contains(holder)
                    && parent.explicit_end != Some(event_index)
                {
                    return false;
                }
                sources.iter().any(|source| {
                    let holder = &problem.places()[holder.index()];
                    let source = &problem.places()[source.index()];
                    holder.root == source.root
                        && source.projections.starts_with(&holder.projections)
                })
            }) {
                subjects.extend(parent.capture_subjects.iter().copied());
                for target in &parent.capture_targets {
                    if !targets.contains(target) {
                        targets.push(target.clone());
                    }
                }
            }
        }
        updates.push((id, subjects, direct_subjects, targets));
    }
    for (id, subjects, direct_subjects, mut targets) in updates {
        for subject in direct_subjects {
            let resolved = match state.resolve_place(
                problem,
                place_index,
                subject,
                max_dynamic_generations,
            )? {
                Ok(Some(resolved)) => resolved,
                Ok(None) => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::BorrowChecking,
                        "capture subject is unavailable when its capability is issued",
                    ));
                }
                Err(reason) => return Ok(Err(reason)),
            };
            if !targets.contains(&resolved.target) {
                targets.push(resolved.target);
            }
        }
        if let Some(capability) = state.capabilities.get_mut(&id) {
            capability.capture_subjects = subjects;
            capability.capture_targets = targets;
        }
    }
    Ok(Ok(()))
}

pub(super) fn capture_subject_replaced(
    problem: &BorrowProblem,
    capability: &RuntimeCapability,
    access: PlaceId,
    target: &RuntimeAccessTarget,
) -> bool {
    let access = &problem.places()[access.index()];
    capability.capture_targets.contains(target)
        || capability.capture_subjects.iter().any(|subject| {
            let subject = &problem.places()[subject.index()];
            access.root == subject.root && subject.projections.starts_with(&access.projections)
        })
}

pub(super) fn selection_place(
    problem: &BorrowProblem,
    capability: &RuntimeCapability,
) -> Option<PlaceId> {
    let CapabilitySource::Loan(id) = capability.source else {
        return None;
    };
    let loan = &problem.loans()[id.index()];
    loan.uses
        .iter()
        .any(|use_id| problem.uses()[use_id.index()].kind == UseKind::SelectionObservation)
        .then_some(loan.place)
}

fn selection_prefix(problem: &BorrowProblem, access: PlaceId, selection: PlaceId) -> bool {
    let access = &problem.places()[access.index()];
    let selection = &problem.places()[selection.index()];
    access.root == selection.root
        && access.projections.len() < selection.projections.len()
        && selection.projections.starts_with(&access.projections)
}

fn whole_prefix(problem: &BorrowProblem, left: PlaceId, right: PlaceId) -> bool {
    let left = &problem.places()[left.index()];
    let right = &problem.places()[right.index()];
    left.root == right.root && left.projections.is_empty() != right.projections.is_empty()
}

fn check_overlap(
    entry: &TraceEntry,
    kind: AccessKind,
    target: &RuntimeAccessTarget,
    id: RuntimeCapabilityId,
    capability: &RuntimeCapability,
    undecidable: &mut Option<OracleLimitReason>,
    whole_prefix: bool,
) -> Option<RuntimeConflictWitness> {
    let capability_target = capability.target();
    match if whole_prefix {
        DynamicOverlap::Overlap
    } else {
        dynamic_targets_overlap(target, &capability_target)
    } {
        DynamicOverlap::Disjoint => None,
        DynamicOverlap::Undecidable => {
            if undecidable.is_none() {
                *undecidable = Some(OracleLimitReason::UndecidableOverlap {
                    left: target.clone(),
                    right: capability_target,
                });
            }
            None
        }
        DynamicOverlap::Overlap => Some(RuntimeConflictWitness {
            access_event: entry.event,
            access_index: entry.index,
            capability_id: id,
            capability_issue: capability.issue_index,
            access_kind: kind,
            capability_kind: capability.kind,
            access_target: target.clone(),
            capability_target,
        }),
    }
}
