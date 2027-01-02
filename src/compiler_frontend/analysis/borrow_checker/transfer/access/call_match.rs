//! Guard presentation, permission checking and mandatory call alternatives.

#[cfg(test)]
pub(in crate::compiler_frontend::analysis::borrow_checker) mod tests;

use super::super::InlineVec;
use super::super::call_publication::{
    BindingEdit, CapturedBinding, CapturedDerivation, CapturedEdit, CapturedLane, CapturedPost,
    CapturedResult, CorrelatedResultViews, NamedCellFootprint, NamedCellWrite, NamedOrderedScalar,
    OrderedFresh, OrderedFreshStep, OrderedFreshStorage, OrderedScalar, OrderedScalarStep,
    RefinedCallTuple, union_optional_roots, weaken_product_collisions,
};
use super::super::observations::{ObservationCheckpoint, extend_map_key_candidates};
use super::super::{
    BorrowTransferContext, PermissionSink, ReplayEntry, ReplayReach, SparsePermissionPrerequisite,
    SparsePermissions,
};
use super::CallTransferContext;
use super::call_capture::{
    CallMatchSite, CallerMatch, EntryCapture, ReachLayout, ReachTypes, allocation_alt,
    capture_entry_edge, capture_graph_values, reachable_call_types, step_graph, with_call_match,
};
#[cfg(test)]
use super::call_opaque::CapturedUncertainty;
use super::call_opaque::{
    capture_uncertainty, captured_scalar, resolve_writable_cell, visit_bound_values,
    writable_projection,
};
use super::call_sparse::visit_ordered_tuples;
use super::layer::{Restriction, referent_restriction};
use super::operands::CallArgumentTransfer;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
#[cfg(feature = "detailed_timers")]
use crate::compiler_frontend::analysis::borrow_checker::BorrowTiming;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::{
    BindingTarget, Origin,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    AllocId, CellId, FieldKey, WrapperAge, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::{
    AddressSet, ResolvedPlace,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::{
    FamilyMember, Replacement,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::retirement::AllocationRetirement;
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, DependencySet, ReceiverDependency, SmallSet, StoredValue,
    ValueAlt, ValueKind as PayloadKind,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::DiagnosticPlace;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::{
    ReadOnlyAccess, read_only_mutable_access,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::hir_side_table::HirLocalOriginKind;
use crate::compiler_frontend::hir::statements::{CallOperandKey, CallOperandSiteId};
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence;
use crate::compiler_frontend::public_call_summary::typed::lane::{
    Lane, OrderedFactor, ReturningFactor,
};
use crate::compiler_frontend::public_call_summary::{CallField, allocation_error, typed};
#[cfg(feature = "detailed_timers")]
use crate::timing::TimingMetric;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn match_call_actuals(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    entries: &[EntryCapture],
    congruence: &ProjectionCongruence,
    parameters: &[TypeId],
    result_types: &[TypeId],
    lane: &typed::lane::Lane,
    error: bool,
) -> Result<CapturedLane, BorrowCheckError> {
    let site = CallMatchSite {
        context: input.context,
        state: input.state,
        operations: input.view,
        block: input.block_id,
        order: input.current_order,
    };
    with_call_match(
        site,
        entries,
        congruence,
        parameters,
        result_types,
        lane,
        error,
        input.call_components,
        false,
        |matched| {
            if lane.contains_ordered() {
                return match_ordered_lane(matched, lane, input.call_components, || {
                    site.ordered_fresh_storage(error)
                });
            }
            match_selected_lane(
                matched,
                lane,
                input.call_components,
                #[cfg(feature = "detailed_timers")]
                input.context.timing,
            )
            .map(CapturedLane::Matched)
        },
    )
}

/// Substitute through the original actuals, before a tuple narrows them.
/// A test can disappear only when an observation or caller premise settles it.
pub(super) fn project_matched_path(
    input: &impl MatchInput,
    replay: &ReplayEntry<'_>,
    path: impl IntoIterator<Item = typed::guard::Literal>,
) -> Result<ReplayReach, InfrastructureFailure> {
    use typed::guard::IdentityKind::{Allocation, Cell, Wrapper};
    use typed::guard::Predicate::{DerivedFrom, Equal, Role, Writable};
    use typed::lane::Lane;

    let wrapper = |port| {
        let actual = input.entry(port)?;
        match actual.wrappers.as_slice() {
            [id] if actual.wrapper_coverage == Some(Coverage::Complete) => {
                replay.wrappers.get(id).copied()
            }
            _ => None,
        }
    };
    let route = |port| {
        input
            .entry(port)?
            .route_wrapper
            .and_then(|id| replay.wrappers.get(&id).copied())
            .or_else(|| wrapper(port))
    };
    let cell = |port| project_entry_cell(input, replay, port);
    let allocation = |port| project_entry_value(input, replay, port);
    let project = |predicate| {
        Some(match predicate {
            Equal(kind, left, right) => {
                let (left, right) = match kind {
                    Allocation => (allocation(left)?, allocation(right)?),
                    Wrapper => (wrapper(left)?, wrapper(right)?),
                    Cell => (cell(left)?, cell(right)?),
                };
                if left == right {
                    // Multiple family occurrences can share one coordinate.
                    return None;
                }
                Equal(kind, left.min(right), left.max(right))
            }
            Role(port, role) => {
                let port = route(port)?;
                if !matches!(replay.ports[port.0 as usize], typed::EntryPort::Wrapper(_)) {
                    return None;
                }
                Role(port, role)
            }
            Writable(port) => Writable(
                route(port)
                    .or_else(|| cell(port))
                    .or_else(|| allocation(port))?,
            ),
            DerivedFrom(value, holder) => DerivedFrom(
                allocation(value)
                    .or_else(|| cell(value))
                    .or_else(|| route(value))?,
                wrapper(holder)?,
            ),
        })
    };
    let mut literals = InlineVec::Empty;
    let mut unknown = false;
    for (predicate, truth) in path {
        match observe_typed_guard(input, predicate)? {
            Some(actual) if actual == truth => continue,
            Some(_) => return Ok(ReplayReach::Condition(Lane::Bottom)),
            None => {}
        }
        let Some(projected) = project(predicate) else {
            unknown = true;
            continue;
        };
        match replay.facts.meaning(projected) {
            Some(actual) if actual == truth => {}
            Some(_) => return Ok(ReplayReach::Condition(Lane::Bottom)),
            None => literals.push((projected, truth)),
        }
    }
    let condition = ReplayReach::guard(literals);
    if !unknown {
        return Ok(condition);
    }
    let unresolved = match condition {
        ReplayReach::Condition(lane) => ReplayReach::unresolved(lane),
        _ => ReplayReach::Unknown,
    };
    Ok(replay.extend(&ReplayReach::Any, unresolved))
}

fn project_entry_cell(
    input: &impl MatchInput,
    replay: &ReplayEntry<'_>,
    port: typed::PortId,
) -> Option<typed::PortId> {
    let address = input.entry(port)?.address.as_ref()?;
    let cell = address.definite()?;
    if let CellId::Projected(_, key) = cell
        && let [view] = address.holder_views()
        && let Some(holder) = replay.views.get(view)
    {
        return replay.edges.get(&(*holder, key)).copied();
    }
    replay.cells.get(&cell).copied().flatten()
}

/// Project the formal-relative value, not the quotient's physical representative.
fn project_entry_value(
    input: &impl MatchInput,
    replay: &ReplayEntry<'_>,
    port: typed::PortId,
) -> Option<typed::PortId> {
    let actual = input.entry(port)?;
    if actual.allocation_coverage != Some(Coverage::Complete) || actual.value.values.is_empty() {
        return None;
    }
    let entry_value = |port| {
        replay
            .entry_values
            .binary_search_by_key(&port, |(id, _)| *id)
            .ok()
            .map(|index| &replay.entry_values[index].1)
    };
    let matches_members = |entry: &EntryCapture| {
        entry.allocation_coverage == Some(Coverage::Complete)
            && actual.value.values.iter().map(|value| value.id).eq(entry
                .value
                .values
                .iter()
                .map(|value| value.id))
    };
    let matches_occurrence =
        |entry: &EntryCapture| actual.value.views == entry.value.views && matches_members(entry);
    let matches_address = |entry: &EntryCapture| {
        let Some((actual, entry)) = actual.address.as_ref().zip(entry.address.as_ref()) else {
            return false;
        };
        !actual.cells().is_empty()
            && actual.may_coverage() == Coverage::Complete
            && entry.may_coverage() == Coverage::Complete
            && actual.cells() == entry.cells()
            && actual.holder_views() == entry.holder_views()
    };
    if let Some(scope) = actual.scoped_entry_value {
        let entry = entry_value(scope)?;
        return (matches_address(entry) && matches_occurrence(entry)).then_some(scope);
    }
    let direct = match (
        actual.value.views.as_slice(),
        actual.value.values.as_slice(),
    ) {
        ([view], _) => replay
            .views
            .get(view)
            .copied()
            .filter(|&port| entry_value(port).is_some_and(matches_occurrence)),
        ([], [value]) if input.state().alloc_singular(value.id) => replay
            .allocations
            .get(&value.id)
            .copied()
            .flatten()
            .filter(|&port| entry_value(port).is_some_and(matches_members)),
        _ => None,
    };
    direct.or_else(|| {
        let [cell] = actual.address.as_ref()?.cells() else {
            return None;
        };
        let (port, entry) = replay
            .entry_values
            .get(replay.value_cells.get(cell).copied().flatten()?)?;
        (matches_address(entry) && matches_occurrence(entry)).then_some(*port)
    })
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn permission_may_edit_map_key(
    target: &typed::PermissionTarget,
) -> bool {
    match target {
        typed::PermissionTarget::Cell(_) => false,
        typed::PermissionTarget::Referent(_) => true,
        typed::PermissionTarget::Reach(bound) => bound.types.iter().any(|ty| match bound.region {
            typed::ReachKind::Cell => false,
            typed::ReachKind::Referent => ty.is_string(),
            // This region names the cells written, so an edit to text shows as its characters.
            typed::ReachKind::EntryStructure => {
                *ty == CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Char)
            }
        }),
    }
}

pub(super) fn account_permissions(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    facts: &typed::TypedCallAllocationFacts,
    entries: &[EntryCapture],
    args: &[CallArgumentTransfer],
    site: Option<CallOperandSiteId>,
) -> Result<Vec<ObservationCheckpoint>, BorrowCheckError> {
    let context = input.context;
    let mutable = input.view.local_mutable;
    let congruence = ProjectionCongruence::new(&facts.ports);
    let matched = CallerMatch {
        state: input.state,
        context,
        actuals: entries,
        retained: BTreeMap::new(),
        result_types: &[],
        local_mutable: mutable,
        reach: None,
        congruence: &congruence,
    };
    let authored = site
        .and_then(|site| context.call_operands?.site(site))
        .and_then(|site| site.authored_slots());
    let mut first_error: Option<(usize, usize, Option<usize>, super::layer::Restriction)> = None;
    let mut layout = None;
    let mut key_writes = Vec::new();
    let check_keys = input.validation.is_some() && input.state.has_retained_map_keys();
    let projection = input.projected_call;
    if let Some(projection) = projection {
        for condition in &projection.observed {
            let caller = if let Some(entry) = input.event_entry {
                project_call_reach(&matched, entry, condition)?
            } else if returns_in_presentation(&matched, &[condition], true, None)? {
                ReplayReach::Any
            } else {
                continue;
            };
            input
                .stats
                .returning_conditions
                .insert(condition.clone(), caller);
        }
    }
    for (index, requirement) in facts.permissions.iter().enumerate() {
        let adjusted;
        let foreign;
        let requirement = if let Some(projection) = projection {
            let Some(projected) = projection.permissions.get(&index) else {
                continue;
            };
            adjusted = typed::PermissionRequirement {
                target: requirement.target.clone(),
                guard: requirement.guard.clone(),
                prefix: projected.local.clone(),
            };
            foreign = projected.foreign.as_ref();
            &adjusted
        } else {
            foreign = None;
            requirement
        };
        let checks_key = check_keys && permission_may_edit_map_key(&requirement.target);
        if input.permissions.is_none()
            && !checks_key
            && crate::compiler_frontend::analysis::borrow_checker::transfer::access::operands::root_permission_already_checked(
                &requirement.target,
                &facts.ports,
                args,
                context,
            )
        {
            continue;
        }
        let mut permissions = input
            .permissions
            .as_mut()
            .map(|(entries, targets)| (*entries, &mut **targets));
        let mut recording = PermissionRecording {
            replay: input.event_entry,
            foreign,
            conditioned: &mut input.stats.conditioned_permissions,
            key_writes: checks_key.then_some((
                &mut key_writes,
                input.current_order,
                input.location,
            )),
        };
        visit_permission_restrictions(
            &matched,
            &facts.ports,
            requirement,
            &mut layout,
            &mut permissions,
            Some(&mut recording),
            |port, actor, restriction| {
                if input.validation.is_some() {
                    let parameter = port.parameter(&facts.ports);
                    let order = authored
                        .and_then(|slots| slots.iter().position(|&slot| slot as usize == parameter))
                        .unwrap_or(parameter);
                    if first_error.is_none_or(|(first, ..)| order < first) {
                        first_error = Some((order, parameter, actor, restriction));
                    }
                }
            },
        )?;
    }
    if let Some((_, parameter, actor, restriction)) = first_error {
        let issue = site
            .and_then(|site| {
                context.call_operands?.stage_for_slot(CallOperandKey {
                    site,
                    abi_slot: parameter as u32,
                })
            })
            .and_then(|stage| input.state.held_call_operand(stage.key))
            .and_then(|held| held.issue)
            .or_else(|| {
                context
                    .diagnostics
                    .value_error_span(args[parameter].argument, input.location)
            });
        let actor = actor.filter(|&actor| {
            !matches!(
                context
                    .diagnostics
                    .local_origin_kind(input.view.local_ids[actor]),
                Some(
                    HirLocalOriginKind::CompilerTemp
                        | HirLocalOriginKind::CompilerFreshMutableArg
                        | HirLocalOriginKind::CompilerFixedConstruction { .. }
                )
            )
        });
        return Err(if let Some(actor) = actor {
            let location = input.location;
            let check = crate::compiler_frontend::analysis::borrow_checker::transfer::access::operands::call_check_context(input, issue, location, Some(actor));
            super::read_only_access_error(&check, actor, restriction.kind, restriction.source)
        } else {
            let source = restriction
                .source
                .map(|index| context.diagnostics.local_place(input.view.local_ids[index]));
            read_only_mutable_access(DiagnosticPlace::Unknown, restriction.kind, source, issue)
                .into()
        });
    }
    Ok(key_writes)
}

/// Admission of a physically seeded entry uses the same guarded write
/// obligations that the caller would enforce. It does not infer requirements
/// from a failure in the mandatory body walk.
pub(in crate::compiler_frontend::analysis::borrow_checker) fn entry_contract_admits(
    context: &BorrowTransferContext<'_>,
    state: &BorrowState,
    local_mutable: &[bool],
    facts: &typed::TypedCallAllocationFacts,
    entries: &[EntryCapture],
    congruence: &ProjectionCongruence,
) -> Result<bool, BorrowCheckError> {
    let matched = CallerMatch {
        state,
        context,
        actuals: entries,
        retained: BTreeMap::new(),
        result_types: &[],
        local_mutable,
        reach: None,
        congruence,
    };
    scan_entry_permissions::<true>(&matched, &facts.ports, &facts.permissions)
}

fn scan_entry_permissions<const SKIP_REJECTED: bool>(
    matched: &CallerMatch<'_, '_>,
    ports: &[typed::EntryPort],
    mut remaining: &[typed::PermissionRequirement],
) -> Result<bool, BorrowCheckError> {
    let mut layout = None;
    #[cfg(feature = "benchmark_counters")]
    let (mut scanned, mut skipped) = (0, 0);
    let result = loop {
        let Some((requirement, tail)) = remaining.split_first() else {
            break Ok(true);
        };
        remaining = tail;
        #[cfg(feature = "benchmark_counters")]
        {
            scanned += 1;
        }
        let mut restricted = false;
        let rejected = match visit_permission_restrictions(
            matched,
            ports,
            requirement,
            &mut layout,
            &mut None,
            None,
            |_, _, _| restricted = true,
        ) {
            Ok(rejected) => rejected,
            Err(error) => break Err(error),
        };
        if restricted {
            break Ok(false);
        }
        if SKIP_REJECTED && let Some(mismatch) = rejected {
            // Admitted requirements are ordered by (target, guard, prerequisite).
            // Rows sharing this exact literal prefix make the same read-only
            // observations and return before refinement or permission recording.
            let rejected = &requirement.guard.literals()[..=mismatch];
            let shares_prefix = |next: &typed::PermissionRequirement| {
                next.target == requirement.target && next.guard.literals().starts_with(rejected)
            };
            if remaining.first().is_some_and(shares_prefix) {
                let count = 1 + remaining[1..].partition_point(shares_prefix);
                remaining = &remaining[count..];
                #[cfg(feature = "benchmark_counters")]
                {
                    skipped += count;
                }
            }
        }
    };
    #[cfg(feature = "benchmark_counters")]
    if SKIP_REJECTED {
        add_frontend_counter(
            FrontendCounter::BorrowEntryPermissionClausesScanned,
            scanned,
        );
        add_frontend_counter(
            FrontendCounter::BorrowEntryPermissionClausesSkipped,
            skipped,
        );
    }
    result
}

struct PermissionRecording<'a, 'entry> {
    replay: Option<&'a ReplayEntry<'entry>>,
    foreign: Option<&'a typed::lane::Lane>,
    conditioned: &'a mut SparsePermissions,
    key_writes: Option<(
        &'a mut Vec<ObservationCheckpoint>,
        i32,
        Option<crate::compiler_frontend::source::SourceSpan>,
    )>,
}

fn visit_permission_restrictions(
    matched: &CallerMatch<'_, '_>,
    ports: &[typed::EntryPort],
    requirement: &typed::PermissionRequirement,
    layout: &mut Option<std::rc::Rc<ReachTypes>>,
    permissions: &mut PermissionSink<'_>,
    mut recording: Option<&mut PermissionRecording<'_, '_>>,
    mut restricted: impl FnMut(typed::PortId, Option<usize>, Restriction),
) -> Result<Option<usize>, BorrowCheckError> {
    use super::operands::{record_cells, record_projected_holder, record_referents};
    use typed::PermissionTarget;
    let replay = recording.as_ref().and_then(|record| record.replay);
    visit_permission_presentations(matched, requirement, replay, |presentation, reach| {
        if reach.impossible() {
            return Ok(());
        }
        let foreign = recording.as_ref().and_then(|record| record.foreign);
        let mut targets = BTreeSet::new();
        let mut sink = permissions.as_mut().map(|(entries, direct)| match reach {
            ReplayReach::Any if foreign.is_none() => (*entries, &mut **direct),
            _ => (*entries, &mut targets),
        });
        for &port in requirement.target.roots() {
            let projected = project_permission_entry(presentation, ports, port)?;
            let entry = required(projected.as_ref().or_else(|| presentation.entry(port)))?;
            let ty = required(entry.ty)?;
            if let Some((writes, order, span)) = recording
                .as_mut()
                .and_then(|record| record.key_writes.as_mut())
            {
                let deep = matches!(requirement.target, PermissionTarget::Reach(_));
                if deep || ty == crate::compiler_frontend::datatypes::builtin_type_ids::STRING {
                    let mut candidates = Default::default();
                    let ids: InlineVec<_> =
                        entry.value.values.iter().map(|value| value.id).collect();
                    extend_map_key_candidates(
                        matched.state,
                        &ids,
                        &entry.value.views,
                        deep,
                        true,
                        &mut candidates,
                    );
                    if !candidates.is_empty() {
                        writes.push(ObservationCheckpoint {
                            order: *order,
                            actor: entry.authority.actor,
                            span: *span,
                            candidates,
                            pending: Default::default(),
                        });
                    }
                }
            }
            let restriction = match &requirement.target {
                PermissionTarget::Cell(_) => {
                    let address = required(entry.address.as_ref())?;
                    record_cells(
                        matched.context,
                        matched.state,
                        &mut sink,
                        address.cells(),
                        address.holder_views(),
                        ty,
                    )?;
                    entry.authority.cell
                }
                PermissionTarget::Referent(_) => {
                    if let Some(address) = &entry.address {
                        record_projected_holder(
                            matched.context,
                            matched.state,
                            &mut sink,
                            address,
                            ty,
                        )?;
                    }
                    record_referents(
                        matched.context,
                        matched.state,
                        &mut sink,
                        &entry.value.values,
                        &entry.value.views,
                        ty,
                    )?;
                    entry.authority.referent
                }
                PermissionTarget::Reach(bound) => {
                    if layout.is_none() {
                        *layout = Some(reachable_call_types(
                            matched.context,
                            matched.actuals,
                            &[],
                            &[],
                        )?);
                    }
                    visit_permission_reach(
                        matched,
                        layout.as_deref().unwrap(),
                        bound,
                        entry,
                        &mut sink,
                    )?
                }
            };
            if let Some(restriction) = restriction {
                restricted(port, entry.authority.actor, restriction);
            }
        }
        if !targets.is_empty()
            && let Some(recording) = &mut recording
        {
            let key = SparsePermissionPrerequisite {
                local: reach,
                foreign: foreign.cloned(),
            };
            recording
                .conditioned
                .entry(key)
                .or_default()
                .append(&mut targets);
        }
        Ok(())
    })
}

fn visit_permission_presentations<I: MatchInput, E: From<InfrastructureFailure>>(
    input: &I,
    requirement: &typed::PermissionRequirement,
    replay: Option<&ReplayEntry<'_>>,
    mut visit: impl FnMut(&GuardPresentation<'_, I>, ReplayReach) -> Result<(), E>,
) -> Result<Option<usize>, E> {
    let guard = requirement.guard.literals();
    for (index, &(predicate, truth)) in guard.iter().enumerate() {
        if observe_typed_guard(input, predicate)?.is_some_and(|actual| actual != truth) {
            return Ok(Some(index));
        }
    }
    let Some(prefix) = &requirement.prefix else {
        if let Some(presentation) = guard_presentation(input, guard, &[], false)? {
            let reach = if let Some(replay) = replay {
                project_matched_path(input, replay, guard.iter().copied())?
            } else {
                ReplayReach::Any
            };
            visit(&presentation, reach)?;
        }
        return Ok(None);
    };

    let local =
        typed::lane::Lane::guarded(requirement.guard.clone(), typed::lane::Product::default());
    let mut factors = vec![&local];
    prefix.visit_factors(|factor| factors.push(factor));
    let groups = substituted_guard_groups(input, &factors, requirement.target.roots())?;
    let mut foreign = ReplayReach::Any;
    for group in &groups[1..] {
        if let Some(replay) = replay {
            let Some(reach) = project_matching_reach(input, replay, group, false, None)? else {
                return Ok(None);
            };
            foreign = replay.extend(&foreign, reach);
            if matches!(foreign, ReplayReach::Condition(typed::lane::Lane::Bottom)) {
                return Ok(None);
            }
        } else if !returns_in_presentation(input, group, false, None)? {
            return Ok(None);
        }
    }
    // A permission presentation refines the actual's authority. Drop absorbed
    // tests before visiting it so redundant literals cannot restrict that authority.
    let subject = joint_guard_group(&groups[0]);
    typed::lane::Lane::visit_compatible_guards(
        input.congruence(),
        [subject.as_ref()],
        |predicate| Ok::<_, E>(observe_typed_guard(input, predicate)?),
        |path| {
            if let Some(presentation) = guard_presentation(input, path, &[], false)? {
                let reach = if let Some(replay) = replay {
                    let local = project_matched_path(input, replay, path.iter().copied())?;
                    replay.extend(&foreign, local)
                } else {
                    ReplayReach::Any
                };
                visit(&presentation, reach)?;
            }
            Ok(())
        },
    )?;
    Ok(None)
}

pub(super) fn joint_guard_group<'a>(group: &[&'a Lane]) -> Cow<'a, Lane> {
    match group {
        [only] => Cow::Borrowed(only),
        _ => Cow::Owned(typed::lane::Lane::compose_joint(group)),
    }
}

pub(super) fn returns_in_presentation(
    input: &impl MatchInput,
    factors: &[&typed::lane::Lane],
    sparse: bool,
    basis: Option<&[typed::guard::Predicate]>,
) -> Result<bool, InfrastructureFailure> {
    let mut unguarded_reach = true;
    for factor in factors {
        match factor.structural_reach() {
            Some(false) => return Ok(false),
            Some(true) => {}
            None => unguarded_reach = false,
        }
    }
    if unguarded_reach {
        return Ok(true);
    }
    match typed::lane::Lane::visit_compatible_guards(
        input.congruence(),
        factors.iter().copied(),
        |predicate| {
            #[cfg(feature = "benchmark_counters")]
            add_frontend_counter(FrontendCounter::BorrowMatcherGuardTests, 1);
            let observed = observe_typed_guard(input, predicate).map_err(Some)?;
            if observed.is_none() && basis.is_some_and(|basis| !basis.contains(&predicate)) {
                return Err(Some(allocation_error(
                    "typed sparse decision is not in the presentation basis",
                )));
            }
            Ok(observed)
        },
        |path| {
            if guard_presentation(input, path, &[], sparse)
                .map_err(Some)?
                .is_some()
            {
                Err(None)
            } else {
                Ok(())
            }
        },
    ) {
        Ok(()) => Ok(false),
        Err(None) => Ok(true),
        Err(Some(error)) => Err(error),
    }
}

fn project_call_reach(
    input: &impl MatchInput,
    replay: &ReplayEntry<'_>,
    lane: &typed::lane::Lane,
) -> Result<ReplayReach, InfrastructureFailure> {
    use typed::lane::Lane;
    if let Some(returns) = lane.structural_reach() {
        return Ok(if returns {
            ReplayReach::Any
        } else {
            ReplayReach::Condition(Lane::Bottom)
        });
    }
    let mut factors = Vec::new();
    lane.visit_factors(|factor| factors.push(factor));
    let mut reach = ReplayReach::Any;
    for group in substituted_guard_groups(input, &factors, &[])? {
        let Some(next) = project_matching_reach(input, replay, &group, true, None)? else {
            return Ok(ReplayReach::Condition(Lane::Bottom));
        };
        reach = replay.extend(&reach, next);
        if matches!(reach, ReplayReach::Condition(Lane::Bottom)) {
            break;
        }
    }
    Ok(reach)
}

pub(super) fn project_matching_reach(
    input: &impl MatchInput,
    replay: &ReplayEntry<'_>,
    factors: &[&typed::lane::Lane],
    sparse: bool,
    basis: Option<&[typed::guard::Predicate]>,
) -> Result<Option<ReplayReach>, InfrastructureFailure> {
    use typed::lane::Lane;
    if factors
        .iter()
        .all(|factor| factor.structural_reach() == Some(true))
    {
        return Ok(Some(ReplayReach::Any));
    }
    let mut reach = ReplayReach::Condition(Lane::Bottom);
    let mut feasible = false;
    Lane::visit_compatible_guards(
        input.congruence(),
        factors.iter().copied(),
        |predicate| {
            #[cfg(feature = "benchmark_counters")]
            add_frontend_counter(FrontendCounter::BorrowMatcherGuardTests, 1);
            let observed = observe_typed_guard(input, predicate)?;
            if observed.is_none() && basis.is_some_and(|basis| !basis.contains(&predicate)) {
                return Err(allocation_error(
                    "typed sparse decision is not in the presentation basis",
                ));
            }
            Ok(observed)
        },
        |path| {
            if guard_presentation(input, path, &[], sparse)?.is_some() {
                feasible = true;
                let next = project_matched_path(input, replay, path.iter().copied())?;
                reach = reach.union(next);
            }
            Ok::<_, InfrastructureFailure>(())
        },
    )?;
    Ok(feasible.then_some(reach))
}

fn identity_group(parents: &mut [usize], mut index: usize) -> usize {
    while parents[index] != index {
        parents[index] = parents[parents[index]];
        index = parents[index];
    }
    index
}

fn couple_identity_groups(parents: &mut [usize], left: usize, right: usize) {
    let left = identity_group(parents, left);
    let right = identity_group(parents, right);
    parents[left.max(right)] = left.min(right);
}

/// Factor endpoints are callee names until their routes are substituted.
/// A partial capture cannot prove two same-typed observations disjoint.
fn substituted_guard_groups<'a>(
    input: &impl MatchInput,
    factors: &[&'a typed::lane::Lane],
    first_roots: &[typed::PortId],
) -> Result<Vec<Vec<&'a typed::lane::Lane>>, InfrastructureFailure> {
    let mut parents: Vec<_> = (0..factors.len()).collect();
    let mut by_type = FxHashMap::<_, Vec<_>>::default();
    let mut by_port = FxHashMap::default();
    let mut by_allocation = FxHashMap::default();
    let mut by_wrapper = FxHashMap::default();
    let mut ports = Vec::new();
    let mut unknown = None;
    for (index, factor) in factors.iter().enumerate() {
        factor.visit_entry_ports(|port| ports.push(port));
        if index == 0 {
            ports.extend_from_slice(first_roots);
        }
        let count = ports.len();
        for index in 0..count {
            input
                .congruence()
                .visit_ancestry(ports[index], |_, parent| ports.push(parent));
        }
        ports.sort_unstable();
        ports.dedup();
        for port in ports.drain(..) {
            if let Some(&previous) = by_port.get(&port) {
                couple_identity_groups(&mut parents, index, previous);
                continue;
            }
            by_port.insert(port, index);
            let entry = required(input.entry(port))?;
            if let Some(ty) = entry.ty {
                let peers = by_type.entry(ty).or_default();
                for &(other, owner) in peers.iter() {
                    if identity_group(&mut parents, index) != identity_group(&mut parents, owner)
                        && guard_observations_may_share(input, port, other)?
                    {
                        couple_identity_groups(&mut parents, index, owner);
                    }
                }
                peers.push((port, index));
            } else {
                unknown = Some(index);
            }
            for id in entry
                .value
                .values
                .iter()
                .map(|value| value.id)
                .chain(entry.value.views.iter().copied())
                .chain(entry.address.iter().flat_map(|address| {
                    address.cells().iter().filter_map(|cell| match *cell {
                        CellId::Projected(holder, _) => Some(holder),
                        CellId::Slot(_) => None,
                    })
                }))
            {
                if let Some(owner) = by_allocation.insert(id, index) {
                    couple_identity_groups(&mut parents, index, owner);
                }
            }
            for wrapper in entry
                .wrappers
                .as_slice()
                .iter()
                .copied()
                .chain(entry.origin.map(|origin| origin.wrapper))
                .chain(entry.derivation)
                .chain(entry.route_wrapper)
                .chain(entry.address.iter().flat_map(|address| {
                    address.cells().iter().filter_map(|cell| match *cell {
                        CellId::Slot(wrapper) => Some(wrapper),
                        CellId::Projected(..) => None,
                    })
                }))
            {
                if let Some(owner) = by_wrapper.insert(wrapper, index) {
                    couple_identity_groups(&mut parents, index, owner);
                }
            }
        }
    }
    if let Some(index) = unknown {
        for other in 0..factors.len() {
            couple_identity_groups(&mut parents, index, other);
        }
    }
    let mut groups = Vec::<Vec<_>>::new();
    let mut indices = vec![usize::MAX; factors.len()];
    for (index, &factor) in factors.iter().enumerate() {
        let group = &mut indices[identity_group(&mut parents, index)];
        if *group == usize::MAX {
            *group = groups.len();
            groups.push(Vec::new());
        }
        groups[*group].push(factor);
    }
    Ok(groups)
}

fn guard_observations_may_share(
    input: &impl MatchInput,
    left: typed::PortId,
    right: typed::PortId,
) -> Result<bool, InfrastructureFailure> {
    use typed::guard::IdentityKind;
    let a = required(input.entry(left))?;
    let b = required(input.entry(right))?;
    let domains = [
        (
            IdentityKind::Wrapper,
            a.wrapper_coverage.is_some() || b.wrapper_coverage.is_some(),
        ),
        (
            IdentityKind::Cell,
            a.address.is_some() || b.address.is_some(),
        ),
        (
            IdentityKind::Allocation,
            a.allocation_coverage.is_some() || b.allocation_coverage.is_some(),
        ),
    ];
    let mut observed = false;
    for (kind, present) in domains {
        if present {
            observed = true;
            if observe_typed_guard(input, typed::guard::Predicate::Equal(kind, left, right))?
                != Some(false)
            {
                return Ok(true);
            }
        }
    }
    Ok(!observed)
}

/// Keep observable rows in separate caller-space groups. A disjoint
/// reach-only group cannot refine the selected route or its post.
pub(super) fn relevant_caller_groups<'l, G>(
    input: &impl MatchInput,
    lane: &'l typed::lane::Lane,
    selection: Option<&[typed::SupportId]>,
    mut build: impl FnMut(&[&'l Lane]) -> G,
    mut omitted: impl FnMut(&[&typed::lane::Lane]) -> Result<bool, InfrastructureFailure>,
) -> Result<Option<InlineVec<G>>, InfrastructureFailure> {
    let factors = lane.factors();
    if factors.len() < 2 {
        return Ok(Some(InlineVec::One(build(&[lane]))));
    }
    let factors: Vec<_> = factors.iter().collect();
    let mut selected = InlineVec::Empty;
    for group in substituted_guard_groups(input, &factors, &[])? {
        let mut observed = false;
        for factor in &group {
            factor.visit_returning_factors(|_, front| {
                observed |= match front {
                    ReturningFactor::Snapshot(product) => {
                        selected_components(product, selection).next().is_some()
                    }
                    ReturningFactor::Ordered(stream) => selection
                        .is_none_or(|supports| supports.contains(&stream.stream().support())),
                };
                Ok::<_, InfrastructureFailure>(())
            })?;
        }
        if observed {
            selected.push(build(&group));
        } else if !omitted(&group)? {
            return Ok(None);
        }
    }
    Ok(Some(selected))
}

/// Take the product of observable classes, not their feasible guard paths.
/// The common case is one class per group: move those rows without copying.
fn join_group_rows<T: Clone>(
    mut prefixes: Vec<T>,
    mut rows: Vec<T>,
    mut join: impl FnMut(T, T) -> T,
) -> Vec<T> {
    match rows.pop() {
        None => Vec::new(),
        Some(last) if rows.is_empty() && prefixes.len() == 1 => {
            let prefix = prefixes.pop().unwrap();
            prefixes.push(join(prefix, last));
            prefixes
        }
        Some(last) => {
            let mut joined = Vec::with_capacity(prefixes.len() * (rows.len() + 1));
            let mut prefixes = prefixes.into_iter().peekable();
            while let Some(prefix) = prefixes.next() {
                for row in &rows {
                    joined.push(join(prefix.clone(), row.clone()));
                }
                if prefixes.peek().is_none() {
                    joined.push(join(prefix, last));
                    break;
                }
                joined.push(join(prefix, last.clone()));
            }
            joined
        }
    }
}

/// Identity guards narrow the holder before authority is read from its children.
/// The unguarded capture may include read-only paths that cannot reach this write.
fn project_permission_entry(
    presentation: &GuardPresentation<'_, CallerMatch<'_, '_>>,
    ports: &[typed::EntryPort],
    port: typed::PortId,
) -> Result<Option<EntryCapture>, BorrowCheckError> {
    use typed::EntryPort;
    if presentation.entries.is_empty() {
        return Ok(None);
    }
    let matched = presentation.input;
    let project = |entry: &EntryCapture, selector| {
        capture_entry_edge(
            matched.context,
            matched.state,
            matched.local_mutable,
            entry,
            selector,
        )
    };
    match &ports[port.0 as usize] {
        EntryPort::Edge(holder, selector) => {
            let projected = project_permission_entry(presentation, ports, *holder)?;
            projected
                .as_ref()
                .or_else(|| presentation.entries.get(holder))
                .map(|entry| project(entry, *selector))
                .transpose()
        }
        EntryPort::Value { parameter, path } => {
            let Some((prefix, entry)) = presentation
                .entries
                .iter()
                .filter_map(|(candidate, entry)| {
                    let EntryPort::Value {
                        parameter: root,
                        path: prefix,
                    } = &ports[candidate.0 as usize]
                    else {
                        return None;
                    };
                    (parameter == root && prefix.len() < path.len() && path.starts_with(prefix))
                        .then_some((prefix.len(), entry))
                })
                .max_by_key(|(length, _)| *length)
            else {
                return Ok(None);
            };
            let mut selectors = path[prefix..].iter().copied();
            let mut projected = project(entry, selectors.next().expect("strict prefix"))?;
            for selector in selectors {
                projected = project(&projected, selector)?;
            }
            Ok(Some(projected))
        }
        _ => Ok(None),
    }
}

/// Unlike overlap reach, authority reach follows read-only arms. For a cell
/// write the restriction is on the holder; the cell's old payload is irrelevant.
fn visit_permission_reach(
    matched: &CallerMatch<'_, '_>,
    types: &ReachTypes,
    bound: &typed::ReachBound,
    entry: &EntryCapture,
    permissions: &mut crate::compiler_frontend::analysis::borrow_checker::transfer::PermissionSink<
        '_,
    >,
) -> Result<Option<Restriction>, BorrowCheckError> {
    use typed::ReachKind;
    let ty = required(entry.ty)?;
    let includes = |ty| {
        types[&ty]
            .identity
            .as_ref()
            .is_some_and(|ty| bound.types.binary_search(ty).is_ok())
    };
    let mut restriction = None;
    if bound.region != ReachKind::Referent
        && includes(ty)
        && let Some(address) = &entry.address
    {
        crate::compiler_frontend::analysis::borrow_checker::transfer::access::operands::record_cells(
            matched.context,
            matched.state,
            permissions,
            address.cells(),
            address.holder_views(),
            ty,
        )?;
        restriction = entry.authority.cell;
    }
    if bound.region == ReachKind::Cell || !types[&ty].allocation {
        return Ok(restriction);
    }
    let mut pending = vec![(
        ty,
        entry.value.clone(),
        entry.authority.referent,
        Vec::new(),
    )];
    let mut visited = FxHashSet::default();
    while let Some((ty, values, readonly, mut ancestry)) = pending.pop() {
        let recursive = ancestry.contains(&ty);
        if !recursive {
            ancestry.push(ty);
        }
        let views: SmallSet<_> =
            permissions
                .as_ref()
                .map_or_else(SmallSet::default, |(entries, _)| {
                    values
                        .views
                        .iter()
                        .copied()
                        .filter(|view| entries.views.contains_key(view))
                        .collect()
                });
        for value in values.values {
            if !visited.insert((ty, value.id, value.writable, views.clone())) {
                continue;
            }
            // Writing a text's characters edits the text itself, which may be a stored map key.
            let edits_text = || {
                types[&ty]
                    .identity
                    .as_ref()
                    .is_some_and(|ty| ty.is_string())
                    && types[&ty]
                        .children
                        .iter()
                        .any(|&(_, child)| includes(child))
            };
            if match bound.region {
                ReachKind::Referent => includes(ty),
                ReachKind::EntryStructure => edits_text(),
                ReachKind::Cell => false,
            } {
                crate::compiler_frontend::analysis::borrow_checker::transfer::access::operands::record_referents(
                    matched.context,
                    matched.state,
                    permissions,
                    std::slice::from_ref(&value),
                    &values.views,
                    ty,
                )?;
                restriction = restriction.or(readonly);
            }
            for &(key, child) in &types[&ty].children {
                if bound.region == ReachKind::EntryStructure && includes(child) {
                    crate::compiler_frontend::analysis::borrow_checker::transfer::access::operands::record_cells(
                        matched.context,
                        matched.state,
                        permissions,
                        &[CellId::Projected(value.id, key)],
                        &values.views,
                        child,
                    )?;
                    restriction = restriction.or(readonly);
                }
                if types[&child].allocation
                    && (!recursive || matched.state.alloc_group_is_explicit(value.id, key))
                {
                    let mut graph = ResolvedPlace::from_values(
                        std::slice::from_ref(&value),
                        values.views.to_vec(),
                    );
                    if let Some(readonly) = readonly {
                        graph.readonly = true;
                        graph.readonly_retained =
                            readonly.kind == ReadOnlyAccess::RetainedReference;
                        graph.readonly_source = readonly.source;
                    }
                    step_graph(matched.state, matched.local_mutable, &mut graph, key);
                    let readonly =
                        referent_restriction(matched.state, matched.local_mutable, &graph);
                    pending.push((
                        child,
                        capture_graph_values(graph),
                        readonly,
                        ancestry.clone(),
                    ));
                }
            }
        }
    }
    Ok(restriction)
}

pub(in crate::compiler_frontend::analysis::borrow_checker) trait MatchInput {
    fn state(&self) -> &BorrowState;
    fn entry(&self, port: typed::PortId) -> Option<&EntryCapture>;
    fn congruence(&self) -> &ProjectionCongruence {
        ProjectionCongruence::empty()
    }
    fn retained(&self, object: &typed::ObjectRef) -> Option<&EntryCapture>;
    fn field(&self, holder: TypeId, selector: CallField) -> Option<FieldKey>;
    #[cfg(test)]
    fn uncertain_effects(&self, _clause: &typed::OpaqueClause) -> Option<&CapturedUncertainty> {
        None
    }
    fn reach_layout(&self) -> Option<&ReachLayout> {
        None
    }
    fn local_mutable(&self) -> &[bool] {
        &[]
    }

    fn field_value_type(&self, _holder: TypeId, _selector: CallField) -> Option<TypeId> {
        None
    }
    fn result_type(&self, _slot: usize) -> Option<TypeId> {
        None
    }
}

#[cfg(test)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct ExplicitMatchInput<'a> {
    pub state: &'a BorrowState,
    pub entries: &'a [EntryCapture],
    pub retained: &'a [(typed::ObjectRef, EntryCapture)],
    pub uncertainty: &'a [(typed::OpaqueClause, CapturedUncertainty)],
}

#[cfg(test)]
impl MatchInput for ExplicitMatchInput<'_> {
    fn state(&self) -> &BorrowState {
        self.state
    }

    fn entry(&self, port: typed::PortId) -> Option<&EntryCapture> {
        self.entries.get(port.0 as usize)
    }

    fn retained(&self, object: &typed::ObjectRef) -> Option<&EntryCapture> {
        self.retained
            .iter()
            .find_map(|(key, value)| (key == object).then_some(value))
    }

    fn field(&self, _: TypeId, selector: CallField) -> Option<FieldKey> {
        Some(match selector {
            CallField::Field(ordinal) => FieldKey::Field(ordinal),
            CallField::Payload { variant, field } => FieldKey::Payload { variant, field },
            CallField::Elem => FieldKey::Elem,
            CallField::MapKey => FieldKey::MapKey,
        })
    }

    fn uncertain_effects(&self, clause: &typed::OpaqueClause) -> Option<&CapturedUncertainty> {
        self.uncertainty
            .iter()
            .find_map(|(key, value)| (key == clause).then_some(value))
    }
}

/// Keep independent supports separate; callers need not enumerate their product.
pub(in crate::compiler_frontend::analysis::borrow_checker) type MatchedLane = Vec<MatchedStratum>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct MatchedStratum {
    #[cfg(test)]
    pub guard: Vec<typed::guard::Literal>,
    pub components: InlineVec<MatchedComponent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct MatchedComponent {
    pub support: typed::SupportId,
    pub alternatives: InlineVec<CapturedPost>,
}

#[cfg(test)]
pub(in crate::compiler_frontend::analysis::borrow_checker) fn match_typed_lane(
    input: &impl MatchInput,
    lane: &typed::lane::Lane,
) -> Result<MatchedLane, InfrastructureFailure> {
    match_selected_lane(
        input,
        lane,
        None,
        #[cfg(feature = "detailed_timers")]
        None,
    )
}

pub(super) fn selected_components<'a>(
    product: &'a typed::lane::Product,
    selection: Option<&'a [typed::SupportId]>,
) -> impl Iterator<Item = &'a typed::lane::Component> {
    product.components().iter().filter(move |component| {
        selection.is_none_or(|supports| supports.contains(&component.support))
    })
}

pub(super) fn capture_row(
    input: &GuardPresentation<'_, impl MatchInput>,
    support: typed::SupportId,
    post: &typed::Post,
    isolate_results: bool,
    fresh_certificate: Option<(
        &typed::lane::OrderedDescriptor,
        Option<&PartialOrderedHolders>,
    )>,
) -> Result<CapturedPost, InfrastructureFailure> {
    #[cfg(feature = "benchmark_counters")]
    add_frontend_counter(FrontendCounter::BorrowCapturePostVisits, 1);
    let mut captured = match fresh_certificate {
        Some((descriptor, partial)) => capture_post(
            input,
            post,
            Some((descriptor, support, partial)),
            input.input,
        )?,
        None => capture_typed_post(input, post)?,
    };
    if isolate_results
        && post.coverage == typed::Coverage::Complete
        && let Some(layout) = input.reach_layout()
    {
        let results: Vec<_> = post
            .results
            .iter()
            .filter_map(|(slot, value)| {
                if !matches!(
                    &value.source,
                    typed::ValueSource::Allocation(typed::ObjectRef::Exact(_))
                ) {
                    return None;
                }
                input.result_type(*slot).map(|ty| (*slot, ty))
            })
            .collect();
        if !results.is_empty() {
            captured.result_views = Some(CorrelatedResultViews {
                results,
                row: input.state().call_view_row(post),
                support,
                layout: layout.clone(),
            });
        }
    }
    Ok(captured)
}
pub(super) fn match_ordered_lane(
    input: &impl MatchInput,
    lane: &Lane,
    selection: Option<&[typed::SupportId]>,
    storage: impl Fn() -> OrderedFreshStorage,
) -> Result<CapturedLane, InfrastructureFailure> {
    let mut tuples = Vec::new();
    visit_ordered_tuples::<()>(
        input,
        lane,
        None,
        selection,
        (),
        storage,
        |conditions, posts, ()| {
            tuples.push(RefinedCallTuple { conditions, posts });
            Ok(())
        },
    )?;
    Ok(CapturedLane::Refined(tuples))
}

fn match_selected_lane(
    input: &impl MatchInput,
    lane: &typed::lane::Lane,
    selection: Option<&[typed::SupportId]>,
    #[cfg(feature = "detailed_timers")] timing: Option<BorrowTiming>,
) -> Result<MatchedLane, InfrastructureFailure> {
    let Some(groups) =
        relevant_caller_groups(input, lane, selection, joint_guard_group, |group| {
            returns_in_presentation(input, group, false, None)
        })?
    else {
        return Ok(Vec::new());
    };
    let capture_group = |group: &typed::lane::Lane, dedup, strata: &mut MatchedLane| {
        match_guard_group(
            input,
            group,
            selection,
            dedup,
            strata,
            #[cfg(feature = "detailed_timers")]
            timing,
        )
    };
    match groups {
        InlineVec::Empty => Ok(vec![MatchedStratum {
            #[cfg(test)]
            guard: Vec::new(),
            components: InlineVec::Empty,
        }]),
        InlineVec::One(group) => {
            let mut strata = Vec::new();
            capture_group(&group, false, &mut strata)?;
            Ok(strata)
        }
        InlineVec::Many(groups) => {
            let mut strata = vec![MatchedStratum {
                #[cfg(test)]
                guard: Vec::new(),
                components: InlineVec::Empty,
            }];
            let mut result_owners = FxHashMap::default();
            for group in groups {
                let mut classes = Vec::new();
                capture_group(&group, true, &mut classes)?;
                if classes.is_empty() {
                    return Ok(Vec::new());
                }
                for component in classes.iter().flat_map(|row| row.components.iter()) {
                    for result in component.alternatives.iter().flat_map(|post| &post.results) {
                        if result_owners
                            .insert(result.slot, component.support)
                            .is_some_and(|owner| owner != component.support)
                        {
                            return Err(allocation_error(
                                "simultaneous typed posts produce the same result",
                            ));
                        }
                    }
                }
                strata = join_group_rows(strata, classes, |mut left, right| {
                    for component in right.components {
                        left.components.push(component);
                    }
                    #[cfg(test)]
                    left.guard.extend(right.guard);
                    left
                });
            }
            for row in &mut strata {
                row.components
                    .sort_unstable_by_key(|component| component.support);
                #[cfg(test)]
                row.guard.sort_unstable();
                weaken_product_collisions(input.state(), &mut row.components);
            }
            Ok(strata)
        }
    }
}

fn match_guard_group(
    input: &impl MatchInput,
    lane: &typed::lane::Lane,
    selection: Option<&[typed::SupportId]>,
    dedup: bool,
    strata: &mut MatchedLane,
    #[cfg(feature = "detailed_timers")] timing: Option<BorrowTiming>,
) -> Result<(), InfrastructureFailure> {
    lane.visit_compatible(
        input.congruence(),
        |predicate| {
            #[cfg(feature = "benchmark_counters")]
            add_frontend_counter(FrontendCounter::BorrowMatcherGuardTests, 1);
            observe_typed_guard(input, predicate)
        },
        |path, product| {
            #[cfg(feature = "benchmark_counters")]
            add_frontend_counter(FrontendCounter::BorrowMatcherProductVisits, 1);
            if let Some(presentation) = guard_presentation(input, path, &[], false)? {
                let mut components = {
                    #[cfg(feature = "detailed_timers")]
                    let _capture_timing = timing.map(|timing| {
                        timing.start(
                            TimingMetric::FrontendBorrowConvergeCapture,
                            TimingMetric::FrontendGeneratedBorrowCapture,
                        )
                    });
                    capture_product(
                        &presentation,
                        path,
                        product,
                        selection,
                        dedup || !path.is_empty(),
                    )?
                };
                if !dedup {
                    weaken_product_collisions(input.state(), &mut components);
                }
                if !dedup || !strata.iter().any(|row| row.components == components) {
                    strata.push(MatchedStratum {
                        #[cfg(test)]
                        guard: path.to_vec(),
                        components,
                    });
                }
            }
            Ok(())
        },
    )
}

fn capture_product(
    input: &GuardPresentation<'_, impl MatchInput>,
    guard: &[typed::guard::Literal],
    product: &typed::lane::Product,
    selection: Option<&[typed::SupportId]>,
    isolate_results: bool,
) -> Result<InlineVec<MatchedComponent>, InfrastructureFailure> {
    let mut components = InlineVec::Empty;
    let mut first_result = None;
    let mut result_owners = FxHashMap::default();
    for component in selected_components(product, selection) {
        let mut alternatives = InlineVec::Empty;
        for (alternative, post) in component.alternatives.iter().enumerate() {
            // Result ordinals cannot alias through actual substitution. Concrete
            // storage collisions are checked after capture, where they can weaken.
            for (slot, _) in &post.results {
                let owner = (component.support, alternative);
                let previous = match &mut first_result {
                    None => {
                        first_result = Some((*slot, owner));
                        None
                    }
                    Some((first, previous)) if *first == *slot => {
                        Some(std::mem::replace(previous, owner))
                    }
                    _ => result_owners.insert(*slot, owner),
                };
                if previous
                    .is_some_and(|(owner, seen)| owner != component.support || seen == alternative)
                {
                    return Err(allocation_error(
                        "simultaneous typed posts produce the same result",
                    ));
                }
            }
            let mut capture = |presentation: &GuardPresentation<'_, _>| {
                let captured = capture_row(
                    presentation,
                    component.support,
                    post,
                    component.alternatives.len() > 1 || isolate_results,
                    None,
                )?;
                alternatives.push(captured);
                Ok(())
            };
            if guard.is_empty() {
                capture(input)?;
                continue;
            }
            let mut keys = Vec::new();
            post.visit_entry_ports(true, &mut |port| {
                for &(test, _) in guard {
                    if let typed::guard::Predicate::Equal(kind, left, right) = test
                        && (left == port || right == port)
                    {
                        keys.push((kind, port));
                    }
                }
            });
            keys.sort_unstable();
            keys.dedup();
            if keys.len() < 2 {
                capture(input)?;
                continue;
            }
            let choices: Vec<_> = keys
                .into_iter()
                .filter_map(|key @ (kind, port)| {
                    let (candidates, complete) = observed_candidates(input.entry(port)?, kind);
                    (complete && candidates.len() > 1).then_some((key, candidates))
                })
                .collect();
            capture_joint_post(
                input,
                guard,
                &choices,
                &mut Vec::new(),
                false,
                None,
                &mut |presentation, _| capture(presentation),
            )?;
        }
        components.push(MatchedComponent {
            support: component.support,
            alternatives,
        });
    }
    Ok(components)
}

pub(super) type PartialOrderedHolders = FxHashMap<typed::PortId, SmallSet<AllocId>>;

#[derive(Clone, Copy)]
pub(super) struct NamedWritePredecessors<'a> {
    pub(super) splitters: &'a [typed::PortId],
    pub(super) partial_writes: &'a [typed::PortId],
    pub(super) ports: &'a [typed::EntryPort],
}

/// The most arrangements of caller identities that unordered posts and guards spell out exactly.
/// Beyond it, a post reaches every candidate at once, as it does when some of them are unknown.
pub(super) const MAX_JOINT_PRESENTATIONS: usize = 16;

pub(super) fn capture_joint_post<I: MatchInput>(
    marginal: &GuardPresentation<'_, I>,
    guard: &[typed::guard::Literal],
    choices: &[(IdentityPort, Vec<Candidate>)],
    fixed: &mut Vec<(IdentityPort, Candidate)>,
    sparse: bool,
    ordered_holders: Option<NamedWritePredecessors<'_>>,
    capture: &mut impl FnMut(
        &GuardPresentation<'_, I>,
        Option<&PartialOrderedHolders>,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    let Some(((key, candidates), remaining)) = choices.split_first() else {
        if fixed.is_empty() {
            return capture(marginal, None);
        }
        let Some(ordered_holders) = ordered_holders else {
            return if let Some(joint) = guard_presentation(marginal.input, guard, fixed, sparse)? {
                capture(&joint, None)
            } else {
                Ok(())
            };
        };
        let mut partial = PartialOrderedHolders::default();
        return if let Some(joint) = guard_presentation_with_predecessors(
            marginal.input,
            guard,
            fixed,
            sparse,
            Some((ordered_holders, &mut partial)),
        )? {
            capture(&joint, (!partial.is_empty()).then_some(&partial))
        } else {
            Ok(())
        };
    };
    if fixed.is_empty() && ordered_holders.is_none() {
        let width = choices.iter().fold(1usize, |width, (_, candidates)| {
            width.saturating_mul(candidates.len())
        });
        if width > MAX_JOINT_PRESENTATIONS {
            return capture(marginal, None);
        }
    }
    // Enumerate only identities read by this post, never the choices of an
    // independent support. The guard still checks the unobserved identities.
    for &candidate in candidates {
        fixed.push((*key, candidate));
        capture_joint_post(
            marginal,
            guard,
            remaining,
            fixed,
            sparse,
            ordered_holders,
            capture,
        )?;
        fixed.pop();
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Candidate {
    Wrapper(WrapperId),
    Cell(CellId),
    Allocation(AllocId),
}

pub(in crate::compiler_frontend::analysis::borrow_checker) struct GuardPresentation<'a, I> {
    pub(super) input: &'a I,
    pub(super) entries: FxHashMap<typed::PortId, EntryCapture>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum GuardCondition {
    Allocation(CellId, SmallSet<AllocId>),
    Scalar(CellId, SmallSet<usize>),
    Binding(WrapperId, SmallSet<BindingTarget>),
}

impl GuardCondition {
    pub(super) fn key(&self) -> (CellId, u8) {
        match self {
            Self::Allocation(cell, _) => (*cell, 0),
            Self::Scalar(cell, _) => (*cell, 1),
            Self::Binding(wrapper, _) => (CellId::Slot(*wrapper), 2),
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn apply(
        &self,
        state: &mut BorrowState,
    ) {
        match self {
            Self::Allocation(cell, allowed) => {
                state.condition_exact_allocation(*cell, allowed.as_slice())
            }
            Self::Scalar(cell, allowed) => state.condition_exact_scalar(*cell, allowed.as_slice()),
            Self::Binding(wrapper, allowed) => {
                state.condition_exact_binding(*wrapper, allowed.as_slice())
            }
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn remap(
        &mut self,
        state: &BorrowState,
        retirement: AllocationRetirement,
    ) {
        let wrapper = |id| retirement.remap_wrapper(id);
        let allocation = |mut id| {
            retirement.remap_id(state, &mut id);
            id
        };
        match self {
            Self::Allocation(cell, allowed) => {
                *cell = cell.remap(wrapper, allocation);
                *allowed = allowed.as_slice().iter().copied().map(allocation).collect();
            }
            Self::Scalar(cell, _) => *cell = cell.remap(wrapper, allocation),
            Self::Binding(owner, allowed) => {
                *owner = wrapper(*owner);
                *allowed = allowed
                    .as_slice()
                    .iter()
                    .copied()
                    .map(|target| match target {
                        BindingTarget::OwnSlot => target,
                        BindingTarget::Link(id) => BindingTarget::Link(wrapper(id)),
                        BindingTarget::Projected(id, key) => {
                            BindingTarget::Projected(allocation(id), key)
                        }
                    })
                    .collect();
            }
        }
    }
}

impl<I: MatchInput> GuardPresentation<'_, I> {
    /// A presentation can restrict existing storage, but cannot invent a
    /// binding or grant authority from an incomplete or family observation.
    pub(super) fn exact_conditions(&self) -> Option<InlineVec<GuardCondition>> {
        let mut conditions = InlineVec::<GuardCondition>::Empty;
        for (&port, selected) in &self.entries {
            let original = self.input.entry(port)?;
            if let Some(wrapper) = original.route_wrapper {
                let state = self.input.state();
                let binding = state.boundary_binding(wrapper);
                let wrappers = (original.wrapper_coverage == Some(Coverage::Complete)
                    && selected.wrapper_coverage == Some(Coverage::Complete)
                    && selected.wrappers.as_slice().len() < original.wrappers.as_slice().len())
                .then_some(selected.wrappers.as_slice());
                let cells = original
                    .address
                    .as_ref()
                    .zip(selected.address.as_ref())
                    .and_then(|(before, after)| {
                        (before.coverage == Coverage::Complete
                            && after.coverage == Coverage::Complete
                            && after.cells().len() < before.cells().len())
                        .then_some(after.cells())
                    });
                if binding.coverage == Coverage::Complete && (wrappers.is_some() || cells.is_some())
                {
                    let allows = |target| {
                        wrappers.is_none_or(|ids| match target {
                            BindingTarget::OwnSlot => ids.contains(&wrapper),
                            BindingTarget::Link(link) => ids.contains(&link),
                            BindingTarget::Projected(..) => true,
                        }) && cells.is_none_or(|cells| {
                            state.binding_target_may_reach(wrapper, target, cells)
                        })
                    };
                    let mut targets = binding
                        .alternatives
                        .iter()
                        .filter(|alt| allows(alt.target))
                        .map(|alt| alt.target)
                        .peekable();
                    targets.peek()?;
                    if let Some(GuardCondition::Binding(_, old)) = conditions.iter_mut().find(|condition|
                        matches!(condition, GuardCondition::Binding(owner, _) if *owner == wrapper))
                    {
                        *old = targets.filter(|id| old.as_slice().contains(id)).collect();
                        if old.as_slice().is_empty() {
                            return None;
                        }
                    } else if binding.alternatives.iter().any(|alt| !allows(alt.target)) {
                        conditions.push(GuardCondition::Binding(wrapper, targets.collect()));
                    }
                }
            }
            if let [observed] = selected.value.alternatives.as_slice()
                && observed.kind.is_scalar()
                && original.value.alternatives.len() > 1
                && let Some(address) = &original.address
                && let Some(cell) = address.definite()
            {
                let state = self.input.state();
                let mut allowed: SmallSet<_> = state
                    .scalar_cell_preimages(cell, address, observed)
                    .collect();
                if !allowed.as_slice().is_empty() {
                    if let Some(GuardCondition::Scalar(_, old)) = conditions.iter_mut().find(|condition|
                        matches!(condition, GuardCondition::Scalar(other, _) if *other == cell))
                    {
                        allowed = allowed.as_slice().iter().copied().filter(|index| old.as_slice().contains(index)).collect();
                        if allowed.as_slice().is_empty() {
                            return None;
                        }
                        *old = allowed;
                    } else if allowed.as_slice().len() < state.value_cell(cell).len() {
                        conditions.push(GuardCondition::Scalar(cell, allowed));
                    }
                }
            }
            if original.allocation_coverage != Some(Coverage::Complete)
                || selected.allocation_coverage != Some(Coverage::Complete)
                || original.value.values.len() <= selected.value.values.len()
                || selected.value.values.is_empty()
            {
                continue;
            }
            let Some(cell) = original.address.as_ref().and_then(AddressSet::definite) else {
                continue;
            };
            let ids = || selected.value.values.iter().map(|value| value.id);
            if let Some(GuardCondition::Allocation(_, old)) = conditions.iter_mut().find(|condition|
                matches!(condition, GuardCondition::Allocation(other, _) if *other == cell))
            {
                *old = ids().filter(|id| old.as_slice().contains(id)).collect();
                if old.as_slice().is_empty() {
                    return None;
                }
            } else {
                conditions.push(GuardCondition::Allocation(cell, ids().collect()));
            }
        }
        conditions.sort_unstable_by_key(GuardCondition::key);
        Some(conditions)
    }
}

impl<I: MatchInput> MatchInput for GuardPresentation<'_, I> {
    fn state(&self) -> &BorrowState {
        self.input.state()
    }
    fn entry(&self, port: typed::PortId) -> Option<&EntryCapture> {
        self.entries.get(&port).or_else(|| self.input.entry(port))
    }
    fn congruence(&self) -> &ProjectionCongruence {
        self.input.congruence()
    }
    fn retained(&self, object: &typed::ObjectRef) -> Option<&EntryCapture> {
        self.input.retained(object)
    }
    fn field(&self, holder: TypeId, selector: CallField) -> Option<FieldKey> {
        self.input.field(holder, selector)
    }
    #[cfg(test)]
    fn uncertain_effects(&self, clause: &typed::OpaqueClause) -> Option<&CapturedUncertainty> {
        self.input.uncertain_effects(clause)
    }
    fn reach_layout(&self) -> Option<&ReachLayout> {
        self.input.reach_layout()
    }
    fn local_mutable(&self) -> &[bool] {
        self.input.local_mutable()
    }
    fn field_value_type(&self, holder: TypeId, selector: CallField) -> Option<TypeId> {
        self.input.field_value_type(holder, selector)
    }
    fn result_type(&self, slot: usize) -> Option<TypeId> {
        self.input.result_type(slot)
    }
}

pub(super) fn observed_candidates(
    entry: &EntryCapture,
    kind: typed::guard::IdentityKind,
) -> (Vec<Candidate>, bool) {
    use typed::guard::IdentityKind;
    match kind {
        IdentityKind::Wrapper => (
            entry
                .wrappers
                .as_slice()
                .iter()
                .copied()
                .map(Candidate::Wrapper)
                .collect(),
            entry.wrapper_coverage == Some(Coverage::Complete),
        ),
        IdentityKind::Cell => entry
            .address
            .as_ref()
            .map_or((Vec::new(), false), |address| {
                (
                    address
                        .cells()
                        .iter()
                        .copied()
                        .map(Candidate::Cell)
                        .collect(),
                    address.coverage == Coverage::Complete,
                )
            }),
        IdentityKind::Allocation => (
            entry
                .value
                .values
                .iter()
                .map(|value| Candidate::Allocation(value.id))
                .collect(),
            !entry.value.values.is_empty() && entry.allocation_coverage == Some(Coverage::Complete),
        ),
    }
}

/// For a qualified write, known graph IDs do not cover an explicit unknown
/// alternative. Other callers still use the ordinary capture coverage.
pub(super) fn qualified_allocation_coverage(entry: &EntryCapture) -> Option<Coverage> {
    entry
        .allocation_coverage
        .map(|coverage| known_qualified_coverage(coverage, &entry.value.alternatives))
}

pub(super) fn known_qualified_coverage(coverage: Coverage, alternatives: &[ValueAlt]) -> Coverage {
    if coverage == Coverage::Complete
        && alternatives
            .iter()
            .any(|row| row.kind == PayloadKind::Unknown)
    {
        Coverage::Partial
    } else {
        coverage
    }
}

pub(super) fn has_identity_choices(entry: &EntryCapture, kind: typed::guard::IdentityKind) -> bool {
    match kind {
        typed::guard::IdentityKind::Wrapper => {
            entry.wrapper_coverage == Some(Coverage::Complete)
                && entry.wrappers.as_slice().len() > 1
        }
        typed::guard::IdentityKind::Cell => entry.address.as_ref().is_some_and(|address| {
            address.coverage == Coverage::Complete && address.cells().len() > 1
        }),
        typed::guard::IdentityKind::Allocation => {
            entry.allocation_coverage == Some(Coverage::Complete) && entry.value.values.len() > 1
        }
    }
}

pub(super) fn has_sparse_identity_choices(entry: &EntryCapture) -> bool {
    has_identity_choices(entry, typed::guard::IdentityKind::Allocation)
        || has_identity_choices(entry, typed::guard::IdentityKind::Cell)
        || has_identity_choices(entry, typed::guard::IdentityKind::Wrapper)
}

fn has_no_caller_cell(entry: &EntryCapture) -> bool {
    entry
        .address
        .as_ref()
        .is_some_and(|address| address.coverage == Coverage::Complete && address.cells().is_empty())
}

fn same_candidate(state: &BorrowState, left: Candidate, right: Candidate) -> Option<bool> {
    match (left, right) {
        (Candidate::Wrapper(a), Candidate::Wrapper(b))
        | (Candidate::Cell(CellId::Slot(a)), Candidate::Cell(CellId::Slot(b))) => {
            if a != b {
                Some(false)
            } else {
                a.is_singleton().then_some(true)
            }
        }
        (Candidate::Cell(CellId::Projected(a, x)), Candidate::Cell(CellId::Projected(b, y))) => {
            if x != y {
                Some(false)
            } else {
                let identity =
                    same_candidate(state, Candidate::Allocation(a), Candidate::Allocation(b));
                if matches!(x, FieldKey::Elem | FieldKey::MapKey) && identity == Some(true) {
                    None
                } else {
                    identity
                }
            }
        }
        (Candidate::Allocation(a), Candidate::Allocation(b)) => {
            if a == b && state.alloc_singular(a) {
                Some(true)
            } else if !state.alloc_paths_may_share(&[a], &[], &[b], &[]) {
                Some(false)
            } else {
                None
            }
        }
        _ => Some(false),
    }
}

fn allocation_observation(state: &BorrowState, capture: &EntryCapture) -> Option<CellId> {
    let cell = capture.address.as_ref().and_then(AddressSet::definite)?;
    let candidate = Candidate::Cell(cell);
    (same_candidate(state, candidate, candidate) == Some(true)).then_some(cell)
}

type IdentityPort = (typed::guard::IdentityKind, typed::PortId);

pub(super) fn guard_presentation<'a, I: MatchInput>(
    input: &'a I,
    path: &[typed::guard::Literal],
    fixed: &[(IdentityPort, Candidate)],
    sparse: bool,
) -> Result<Option<GuardPresentation<'a, I>>, InfrastructureFailure> {
    guard_presentation_with_predecessors(input, path, fixed, sparse, None)
}

fn guard_presentation_with_predecessors<'a, I: MatchInput>(
    input: &'a I,
    path: &[typed::guard::Literal],
    fixed: &[(IdentityPort, Candidate)],
    sparse: bool,
    mut predecessors: Option<(NamedWritePredecessors<'_>, &mut PartialOrderedHolders)>,
) -> Result<Option<GuardPresentation<'a, I>>, InfrastructureFailure> {
    if path.is_empty() && fixed.is_empty() {
        return Ok(Some(GuardPresentation {
            input,
            entries: FxHashMap::default(),
        }));
    }
    use typed::guard::{IdentityKind, Predicate};
    let Some(facts) = input.congruence().close(path) else {
        return Ok(None);
    };
    // Projected equality constrains the caller's captured child, not just the
    // spelling of the callee guard. No candidate is derived for an unobserved
    // capture or for a non-allocation payload.
    let derived = facts.links().filter_map(|(kind, left, right)| {
        let compatible = |port| {
            input.entry(port).is_some_and(|entry| match kind {
                IdentityKind::Allocation => entry.allocation_coverage.is_some(),
                IdentityKind::Cell => entry.address.is_some(),
                IdentityKind::Wrapper => false,
            })
        };
        (compatible(left) && compatible(right))
            .then_some((Predicate::Equal(kind, left, right), true))
    });
    let mut indices = FxHashMap::default();
    let mut domains = Vec::new();
    let mut equalities = Vec::new();
    let mut unequal = FxHashSet::default();
    let mut add_domain = |key: IdentityPort| -> Result<bool, InfrastructureFailure> {
        if let std::collections::hash_map::Entry::Vacant(index) = indices.entry(key) {
            let (values, complete) = observed_candidates(required(input.entry(key.1))?, key.0);
            let mut options: Vec<_> = values.into_iter().map(Some).collect();
            if !complete {
                options.push(None);
            }
            index.insert(domains.len());
            domains.push((key, options));
            return Ok(true);
        }
        Ok(false)
    };
    for (predicate, truth) in path.iter().copied().chain(derived) {
        let Predicate::Equal(kind, left, right) = predicate else {
            continue;
        };
        if kind == typed::guard::IdentityKind::Cell
            && (has_no_caller_cell(required(input.entry(left))?)
                || has_no_caller_cell(required(input.entry(right))?))
        {
            if truth {
                return Ok(None);
            }
            continue;
        }
        let a = (kind, left);
        let b = (kind, right);
        for key in [a, b] {
            add_domain(key)?;
        }
        if truth {
            equalities.push((a, b));
        } else {
            unequal.insert((a.min(b), a.max(b)));
        }
    }
    // Reuse projection and observation feasibility for an observed holder
    // directly; a pairwise equality basis is unnecessary.
    let mut named_ancestry = SmallSet::Empty;
    fn add_named_ancestors(
        congruence: &ProjectionCongruence,
        port: typed::PortId,
        named_ancestry: &mut SmallSet<typed::PortId>,
        add_domain: &mut impl FnMut(IdentityPort) -> Result<bool, InfrastructureFailure>,
    ) -> Result<(), InfrastructureFailure> {
        let mut result = Ok(());
        congruence.visit_ancestry(port, |kind, ancestor| {
            if kind == IdentityKind::Allocation && result.is_ok() {
                named_ancestry.insert(ancestor);
                result = add_domain((kind, ancestor)).map(drop);
            }
        });
        result
    }
    for &(key, _) in fixed {
        add_domain(key)?;
        if key.0 == IdentityKind::Allocation
            && predecessors
                .as_ref()
                .is_some_and(|(named, _)| named.splitters.contains(&key.1))
        {
            // Ancestors witness feasibility; they are not additional tuple
            // choices. If narrowed, their ordinary allocation conditions
            // also restrict the physical predecessor before publication.
            named_ancestry.insert(key.1);
            add_named_ancestors(
                input.congruence(),
                key.1,
                &mut named_ancestry,
                &mut add_domain,
            )?;
        }
    }
    let mut partial_holders = SmallSet::Empty;
    if let Some((named, _)) = &predecessors {
        for &port in named.partial_writes {
            named_ancestry.insert(port);
            add_named_ancestors(
                input.congruence(),
                port,
                &mut named_ancestry,
                &mut add_domain,
            )?;
            let added = add_domain((IdentityKind::Allocation, port))?;
            partial_holders.insert((port, added));
        }
    }
    fn leader(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            parent[index] = parent[parent[index]];
            index = parent[index];
        }
        index
    }
    let mut parents: Vec<_> = (0..domains.len()).collect();
    let mut adjacent = vec![Vec::new(); domains.len()];
    for (a, b) in equalities {
        let (a, b) = (indices[&a], indices[&b]);
        let x = leader(&mut parents, a);
        let y = leader(&mut parents, b);
        parents[y] = x;
        adjacent[a].push(b);
        adjacent[b].push(a);
    }
    // Substitution can name one caller cell through several callee ports.
    // Even when its payload is only partially covered, two reads of that
    // singular cell are not independent unknown allocations.
    let mut observations = FxHashMap::default();
    for (index, &((kind, port), _)) in domains.iter().enumerate() {
        if kind != typed::guard::IdentityKind::Allocation {
            continue;
        }
        let capture = required(input.entry(port))?;
        let Some(cell) = allocation_observation(input.state(), capture) else {
            continue;
        };
        if let Some(peer) = observations.insert(cell, index) {
            let this = leader(&mut parents, index);
            let other = leader(&mut parents, peer);
            parents[this] = other;
            adjacent[index].push(peer);
            adjacent[peer].push(index);
        }
    }
    for &(a, b) in &unequal {
        let (a, b) = (indices[&a], indices[&b]);
        adjacent[a].push(b);
        adjacent[b].push(a);
    }
    let classes: Vec<_> = (0..domains.len())
        .map(|i| leader(&mut parents, i))
        .collect();
    if unequal
        .iter()
        .any(|&(a, b)| classes[indices[&a]] == classes[indices[&b]])
    {
        return Ok(None);
    }
    let mut groups = FxHashMap::<usize, Vec<IdentityPort>>::default();
    for (at, (key, _)) in domains.iter().enumerate() {
        groups.entry(classes[at]).or_default().push(*key);
    }
    // Ask whether a candidate extends to a feasible presentation, rather than
    // materialising the product of choices from independent identity classes.
    for group in groups.values().filter(|group| group.len() > 1) {
        let witnesses: Vec<_> = group
            .iter()
            .flat_map(|key| domains[indices[key]].1.iter().copied().flatten())
            .collect();
        for key in group {
            let values = &mut domains[indices[key]].1;
            if values.contains(&None) {
                for &witness in &witnesses {
                    if !values.contains(&Some(witness)) {
                        values.push(Some(witness));
                    }
                }
            }
        }
    }
    for &(key, candidate) in fixed {
        domains[indices[&key]]
            .1
            .retain(|value| *value == Some(candidate));
    }
    // A coherent selection of a named parent also selects the possible
    // payloads of that field. Only constrain domains already being observed.
    #[derive(Clone, Copy)]
    enum ProjectionWitness {
        Ordinary,
        Named,
        PartialNamed,
    }

    let mut projections = FxHashMap::default();
    let mut add_projection = |parent_index: usize,
                              child_index: usize,
                              entry: &EntryCapture,
                              fields: &[FieldKey],
                              witness: ProjectionWitness| {
        let mut by_parent = FxHashMap::default();
        for candidate in domains[parent_index].1.iter().flatten() {
            let Candidate::Allocation(id) = *candidate else {
                unreachable!()
            };
            let views = entry
                .value
                .views
                .iter()
                .copied()
                .filter(|&view| {
                    input
                        .state()
                        .alloc_paths_may_share(&[id], &[], &[view], &[])
                })
                .collect();
            let mut graph =
                ResolvedPlace::from_values(&[StoredValue { id, writable: true }], views);
            for &field in fields.iter().rev() {
                step_graph(input.state(), input.local_mutable(), &mut graph, field);
            }
            let coverage = if matches!(witness, ProjectionWitness::PartialNamed) {
                graph.coverage
            } else {
                graph.holder_coverage()
            };
            let coverage = if matches!(witness, ProjectionWitness::Ordinary) {
                coverage
            } else {
                known_qualified_coverage(coverage, &graph.alternatives)
            };
            if coverage == Coverage::Complete {
                by_parent.insert(id, graph.ids);
            }
        }
        if !by_parent.is_empty() {
            projections.insert((domains[parent_index].0, domains[child_index].0), by_parent);
            adjacent[parent_index].push(child_index);
            adjacent[child_index].push(parent_index);
        }
    };
    for (parent, selector, child) in input.congruence().value_projections() {
        let parent = (IdentityKind::Allocation, parent);
        let child = (IdentityKind::Allocation, child);
        let (Some(&parent_index), Some(&child_index)) = (indices.get(&parent), indices.get(&child))
        else {
            continue;
        };
        let entry = required(input.entry(parent.1))?;
        let Some(field) = entry.ty.and_then(|ty| input.field(ty, selector)) else {
            continue;
        };
        let witness = if partial_holders
            .as_slice()
            .iter()
            .any(|&(port, _)| port == child.1)
        {
            ProjectionWitness::PartialNamed
        } else if named_ancestry.contains(child.1) {
            ProjectionWitness::Named
        } else {
            ProjectionWitness::Ordinary
        };
        add_projection(parent_index, child_index, entry, &[field], witness);
    }
    if let Some((named, _)) = &predecessors {
        let mut fields = Vec::new();
        for &(holder, _) in partial_holders.as_slice() {
            let typed::EntryPort::Value { path, .. } = &named.ports[holder.0 as usize] else {
                continue;
            };
            let child = indices[&(IdentityKind::Allocation, holder)];
            let mut selectors = path.iter().rev();
            fields.clear();
            let mut crosses_partial = false;
            let mut resolved = true;
            input.congruence().visit_ancestry(holder, |kind, ancestor| {
                if kind != IdentityKind::Allocation || !resolved {
                    return;
                }
                let parent = (kind, ancestor);
                let Some(&domain) = indices.get(&parent) else {
                    resolved = false;
                    return;
                };
                let Some((entry, field)) = input.entry(ancestor).and_then(|entry| {
                    let selector = *selectors.next()?;
                    Some((entry, input.field(entry.ty?, selector)?))
                }) else {
                    resolved = false;
                    return;
                };
                fields.push(field);
                // A partial intervening witness is not free to name an
                // unrelated descendant. Follow this path from the ancestor;
                // a real Unknown still leaves its row open.
                if crosses_partial {
                    add_projection(
                        domain,
                        child,
                        entry,
                        &fields,
                        ProjectionWitness::PartialNamed,
                    );
                }
                crosses_partial |= domains[domain].1.contains(&None);
            });
        }
    }
    let projection_allows = |parent, candidate, child, payload| {
        let (Some(Candidate::Allocation(candidate)), Some(Candidate::Allocation(payload))) =
            (candidate, payload)
        else {
            return true;
        };
        projections
            .get(&(parent, child))
            .and_then(|rows| rows.get(&candidate))
            .is_none_or(|values| {
                values.iter().any(|&value| {
                    same_candidate(
                        input.state(),
                        Candidate::Allocation(value),
                        Candidate::Allocation(payload),
                    ) != Some(false)
                })
            })
    };
    let compatible = |a: IdentityPort, left, b: IdentityPort, right| {
        if !projection_allows(a, left, b, right) || !projection_allows(b, right, a, left) {
            return false;
        }
        let equal = classes[indices[&a]] == classes[indices[&b]];
        let distinct = unequal.contains(&(a.min(b), a.max(b)));
        match (left, right) {
            (Some(left), Some(right)) => {
                let same = same_candidate(input.state(), left, right);
                !(equal && same == Some(false) || distinct && same == Some(true))
            }
            (Some(candidate), None) | (None, Some(candidate)) => {
                !equal || same_candidate(input.state(), candidate, candidate) != Some(true)
            }
            (None, None) => true,
        }
    };
    fn feasible(
        domains: &[(IdentityPort, Vec<Option<Candidate>>)],
        remaining: &[usize],
        chosen: &mut Vec<(IdentityPort, Option<Candidate>)>,
        compatible: &impl Fn(IdentityPort, Option<Candidate>, IdentityPort, Option<Candidate>) -> bool,
    ) -> bool {
        let Some((&index, rest)) = remaining.split_first() else {
            return true;
        };
        let (port, values) = &domains[index];
        values.iter().copied().any(|candidate| {
            if !chosen
                .iter()
                .all(|&(peer, value)| compatible(*port, candidate, peer, value))
            {
                return false;
            }
            chosen.push((*port, candidate));
            let found = feasible(domains, rest, chosen, compatible);
            chosen.pop();
            found
        })
    }
    let mut entries = FxHashMap::default();
    let mut included = vec![false; domains.len()];
    let mut chosen = Vec::new();
    let mut peers = Vec::new();
    for start in 0..domains.len() {
        if std::mem::replace(&mut included[start], true) {
            continue;
        }
        let mut component = vec![start];
        let mut next = 0;
        while let Some(&index) = component.get(next) {
            for &peer in &adjacent[index] {
                if !std::mem::replace(&mut included[peer], true) {
                    component.push(peer);
                }
            }
            next += 1;
        }
        if !feasible(&domains, &component, &mut chosen, &compatible) {
            return Ok(None);
        }
        for &index in &component {
            let ((kind, port), candidates) = &domains[index];
            let partial_ordered = if *kind == IdentityKind::Allocation {
                partial_holders
                    .as_slice()
                    .iter()
                    .find_map(|&(holder, added)| (holder == *port).then_some(added))
            } else {
                None
            };
            // A covered peer is a feasibility witness, not a proof of the
            // missing route. Do not mint its storage or permissions.
            if sparse && candidates.contains(&None) && partial_ordered.is_none() {
                continue;
            }
            peers.clear();
            peers.extend(component.iter().copied().filter(|&peer| peer != index));
            let allowed: Vec<_> = candidates
                .iter()
                .copied()
                .filter(|&candidate| {
                    chosen.push(((*kind, *port), candidate));
                    let found = feasible(&domains, &peers, &mut chosen, &compatible);
                    chosen.pop();
                    found
                })
                .collect();
            if let Some(only_observation) = partial_ordered {
                // Use only feasible, originally observed allocations. The
                // residual unknown and its lack of authority are unchanged.
                let original = required(input.entry(*port))?;
                let known: SmallSet<_> = original
                    .value
                    .values
                    .iter()
                    .filter(|value| original.writable != Some(false) && value.writable)
                    .map(|value| value.id)
                    .filter(|&id| allowed.contains(&Some(Candidate::Allocation(id))))
                    .collect();
                predecessors
                    .as_mut()
                    .expect("partial ordered holder")
                    .1
                    .insert(*port, known);
                // Preserve the ordinary guard presentation for sibling effects.
                if sparse || only_observation {
                    continue;
                }
            }
            let complete = !allowed.contains(&None);
            let entry = entries
                .entry(*port)
                .or_insert_with(|| input.entry(*port).unwrap().clone());
            match kind {
                typed::guard::IdentityKind::Wrapper => {
                    entry.wrappers =
                        SmallSet::from_iter(allowed.iter().filter_map(|value| match value {
                            Some(Candidate::Wrapper(wrapper)) => Some(*wrapper),
                            _ => None,
                        }));
                    entry.wrapper_coverage = Some(if complete {
                        Coverage::Complete
                    } else {
                        Coverage::Partial
                    });
                }
                typed::guard::IdentityKind::Cell => {
                    let address = entry
                        .address
                        .get_or_insert_with(|| AddressSet::from_cells([], Coverage::Partial));
                    address.restrict_cells(
                        allowed.iter().filter_map(|value| match value {
                            Some(Candidate::Cell(cell)) => Some(*cell),
                            _ => None,
                        }),
                        complete,
                        input.state(),
                    );
                }
                typed::guard::IdentityKind::Allocation => {
                    let ids: FxHashSet<_> = allowed
                        .iter()
                        .filter_map(|value| match value {
                            Some(Candidate::Allocation(id)) => Some(*id),
                            _ => None,
                        })
                        .collect();
                    let permitted = entry.writable == Some(true);
                    entry.value.values.retain(|value| ids.contains(&value.id));
                    entry.value.views.retain(|&view| {
                        ids.iter().any(|&id| {
                            input
                                .state()
                                .alloc_paths_may_share(&[id], &[], &[view], &[])
                        })
                    });
                    entry
                        .value
                        .alternatives
                        .retain(|alternative| match alternative.kind {
                            PayloadKind::Allocation(value) => ids.contains(&value.id),
                            PayloadKind::Unknown => !complete,
                            _ => false,
                        });
                    for id in ids {
                        if !entry.value.values.iter().any(|value| value.id == id) {
                            entry.value.values.push(StoredValue {
                                id,
                                writable: permitted,
                            });
                        }
                    }
                    entry.allocation_coverage = Some(if complete {
                        Coverage::Complete
                    } else {
                        Coverage::Partial
                    });
                    if !complete
                        && !entry
                            .value
                            .alternatives
                            .iter()
                            .any(|alt| alt.kind == PayloadKind::Unknown)
                    {
                        entry
                            .value
                            .alternatives
                            .extend(entry.value.values.iter().copied().map(allocation_alt));
                        entry
                            .value
                            .alternatives
                            .push(ValueAlt::plain(PayloadKind::Unknown));
                        canonicalise_capture(&mut entry.value);
                    }
                }
            }
        }
    }
    if sparse {
        return Ok(Some(GuardPresentation { input, entries }));
    }
    // Equal case-split operands can have different representatives in the
    // caller's allocation quotient. Retain both representatives, without
    // manufacturing a singleton or deriving permission from the other route.
    for group in groups.values().filter(|group| group.len() > 1) {
        if group[0].0 != typed::guard::IdentityKind::Allocation {
            continue;
        }
        let ids: FxHashSet<_> = group
            .iter()
            .flat_map(|&(_, port)| entries[&port].value.values.iter().map(|value| value.id))
            .collect();
        if ids.len() < 2 {
            continue;
        }
        for &(_, port) in group {
            let entry = entries.get_mut(&port).unwrap();
            let carried = entry.value.values.len();
            for &id in &ids {
                if !entry.value.values.iter().any(|value| value.id == id) {
                    entry.value.values.push(StoredValue {
                        id,
                        writable: entry.writable == Some(true),
                    });
                }
            }
            if entry.value.values.len() != carried {
                entry.allocation_coverage = Some(Coverage::Partial);
                entry
                    .value
                    .alternatives
                    .extend(entry.value.values.iter().copied().map(allocation_alt));
                canonicalise_capture(&mut entry.value);
            }
        }
    }
    for &(predicate, truth) in path {
        let port = match predicate {
            Predicate::Role(port, _)
            | Predicate::Writable(port)
            | Predicate::DerivedFrom(port, _) => port,
            _ => continue,
        };
        let holder = match predicate {
            Predicate::DerivedFrom(_, holder) => entries
                .get(&holder)
                .or_else(|| input.entry(holder))
                .and_then(|entry| match entry.wrappers.as_slice() {
                    [wrapper]
                        if entry.wrapper_coverage == Some(Coverage::Complete)
                            && wrapper.is_singleton() =>
                    {
                        Some(*wrapper)
                    }
                    _ => None,
                }),
            _ => None,
        };
        let entry = entries
            .entry(port)
            .or_insert_with(|| input.entry(port).unwrap().clone());
        match predicate {
            Predicate::Role(_, role) if truth => entry.role = Some(role),
            Predicate::Role(..) => {
                let mut possible = [
                    typed::guard::Role::Slot,
                    typed::guard::Role::WholeAlias,
                    typed::guard::Role::ProjectedAlias,
                ]
                .into_iter()
                .filter(|&role| !path.contains(&(Predicate::Role(port, role), false)));
                if let Some(role) = possible.next()
                    && possible.next().is_none()
                {
                    entry.role = Some(role);
                }
            }
            Predicate::Writable(_) => {
                entry.writable = Some(truth);
                if !truth {
                    entry.value.restrict_permission(true);
                } else if entry.value.values.iter().any(|value| value.writable) {
                    entry.value.values.retain(|value| value.writable);
                    entry.value.alternatives.retain(|alt| {
                        !matches!(alt.kind, PayloadKind::Allocation(value) if !value.writable)
                    });
                }
            }
            Predicate::DerivedFrom(..) => {
                if let Some(wrapper) = holder {
                    if truth {
                        entry.derivation = Some(wrapper);
                    } else if entry.derivation == Some(wrapper) {
                        entry.derivation = None;
                    }
                    if wrapper.age == WrapperAge::Current
                        && let Some(roots) = &mut entry.derivation_roots
                    {
                        if truth {
                            roots.insert(wrapper.local);
                        } else {
                            roots.remove(wrapper.local);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(Some(GuardPresentation { input, entries }))
}

pub(super) fn required<T>(capture: Option<T>) -> Result<T, InfrastructureFailure> {
    capture.ok_or_else(|| allocation_error("typed call capture is missing a required observation"))
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn observe_typed_guard(
    input: &impl MatchInput,
    predicate: typed::guard::Predicate,
) -> Result<Option<bool>, InfrastructureFailure> {
    use typed::guard::{IdentityKind, Predicate};
    let entry = |port| required(input.entry(port));
    let meaning = match predicate {
        Predicate::Role(port, role) => entry(port)?.role.map(|actual| actual == role),
        Predicate::Writable(port) => entry(port)?.writable,
        Predicate::DerivedFrom(value, holder) => {
            let value = entry(value)?;
            let holder = entry(holder)?;
            match holder.wrappers.as_slice() {
                [wrapper]
                    if holder.wrapper_coverage == Some(Coverage::Complete)
                        && wrapper.is_singleton() =>
                {
                    if wrapper.age == WrapperAge::Current
                        && value
                            .derivation_roots
                            .as_ref()
                            .is_some_and(|roots| roots.contains(wrapper.local))
                    {
                        Some(true)
                    } else {
                        value.derivation.map(|source| source == *wrapper)
                    }
                }
                _ => None,
            }
        }
        Predicate::Equal(kind, left, right) => {
            let (left, right) = (entry(left)?, entry(right)?);
            if left
                .ty
                .zip(right.ty)
                .is_some_and(|(left, right)| left != right)
            {
                return Ok(Some(false));
            }
            match kind {
                IdentityKind::Wrapper => {
                    if left.wrapper_coverage != Some(Coverage::Complete)
                        || right.wrapper_coverage != Some(Coverage::Complete)
                    {
                        return Ok(None);
                    }
                    match (left.wrappers.as_slice(), right.wrappers.as_slice()) {
                        ([a], [b]) if a.is_singleton() && b.is_singleton() => Some(a == b),
                        (a, b) if !a.iter().any(|id| b.contains(id)) => Some(false),
                        _ => None,
                    }
                }
                IdentityKind::Cell if has_no_caller_cell(left) || has_no_caller_cell(right) => {
                    Some(false)
                }
                IdentityKind::Cell => match (
                    left.address.as_ref().and_then(AddressSet::definite),
                    right.address.as_ref().and_then(AddressSet::definite),
                ) {
                    (Some(a), Some(b)) if a == b => Some(true),
                    (Some(CellId::Slot(_)), Some(_)) | (Some(_), Some(CellId::Slot(_))) => {
                        Some(false)
                    }
                    (Some(CellId::Projected(a, ka)), Some(CellId::Projected(b, kb))) => (ka != kb
                        || !input.state().alloc_paths_may_share(&[a], &[], &[b], &[]))
                    .then_some(false),
                    _ => None,
                },
                IdentityKind::Allocation => {
                    if left.allocation_coverage != Some(Coverage::Complete)
                        || right.allocation_coverage != Some(Coverage::Complete)
                    {
                        None
                    } else {
                        let a: Vec<_> = left.value.values.iter().map(|value| value.id).collect();
                        let b: Vec<_> = right.value.values.iter().map(|value| value.id).collect();
                        if matches!((&a[..], &b[..]), ([a], [b]) if a == b && input.state().alloc_singular(*a))
                        {
                            Some(true)
                        } else if !a.is_empty()
                            && !b.is_empty()
                            && !input.state().alloc_paths_may_share(
                                &a,
                                &left.value.views,
                                &b,
                                &right.value.views,
                            )
                        {
                            Some(false)
                        } else {
                            None
                        }
                    }
                }
            }
        }
    };
    Ok(meaning)
}

/// Refining one formal also narrows another formal captured from the very same
/// definite caller cell. Provider incidence cannot describe this substitution.
pub(super) fn with_coherent_actuals<I: MatchInput>(
    input: &GuardPresentation<'_, I>,
    visit_ports: impl FnOnce(&mut dyn FnMut(typed::PortId)),
    run: impl FnOnce(
        &GuardPresentation<'_, I>,
        InlineVec<GuardCondition>,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    if input.entries.is_empty() {
        return run(input, InlineVec::Empty);
    }
    let Some(conditions) = input.exact_conditions() else {
        return Ok(());
    };
    if !conditions
        .iter()
        .any(|condition| matches!(condition, GuardCondition::Allocation(..)))
    {
        return run(input, conditions);
    }
    let mut refined = None;
    let mut impossible = false;
    visit_ports(&mut |port| {
        let Some(capture) = input.entry(port) else {
            return;
        };
        if capture.allocation_coverage != Some(Coverage::Complete) {
            return;
        }
        let Some(cell) = capture.address.as_ref().and_then(AddressSet::definite) else {
            return;
        };
        let Ok(index) = conditions.binary_search_by_key(&(cell, 0), GuardCondition::key) else {
            return;
        };
        let GuardCondition::Allocation(_, allowed) = &conditions[index] else {
            unreachable!()
        };
        if capture
            .value
            .values
            .iter()
            .all(|value| allowed.contains(value.id))
        {
            return;
        }
        let entries = refined.get_or_insert_with(|| input.entries.clone());
        let capture = entries.entry(port).or_insert_with(|| capture.clone());
        capture
            .value
            .values
            .retain(|value| allowed.contains(value.id));
        impossible |= capture.value.values.is_empty();
        capture.value.alternatives.retain(|alternative| {
            matches!(alternative.kind, PayloadKind::Allocation(value) if allowed.contains(value.id))
        });
        let values = &capture.value.values;
        capture.value.views.retain(|view| {
            values.iter().any(|value| {
                input
                    .state()
                    .alloc_paths_may_share(&[value.id], &[], &[*view], &[])
            })
        });
    });
    if impossible {
        return Ok(());
    }
    match refined {
        None => run(input, conditions),
        Some(entries) => run(
            &GuardPresentation {
                input: input.input,
                entries,
            },
            conditions,
        ),
    }
}

/// Independently resolve each prefix and terminal selector in the receiver.
/// An unmaterialized field key is not a caller-local named footprint.
fn named_cell_footprint(
    input: &impl MatchInput,
    ports: &[typed::EntryPort],
    holder: typed::PortId,
    selector: CallField,
) -> Option<NamedCellFootprint> {
    let field = |port, selector| {
        if !matches!(selector, CallField::Field(_)) {
            return None;
        }
        let key @ FieldKey::Field(_) = input.field(input.entry(port)?.ty?, selector)? else {
            return None;
        };
        Some(key)
    };
    let typed::EntryPort::Value { path, .. } = ports.get(holder.0 as usize)? else {
        return None;
    };
    let selector = field(holder, selector)?;
    let mut names = path.iter().rev().copied();
    let mut prefixes = Some(SmallSet::Empty);
    input.congruence().visit_ancestry(holder, |kind, parent| {
        if kind != typed::guard::IdentityKind::Allocation || prefixes.is_none() {
            return;
        }
        if let Some(key) = names.next().and_then(|part| field(parent, part)) {
            if let Some(prefixes) = &mut prefixes {
                prefixes.insert(key);
            }
        } else {
            prefixes = None;
        }
    });
    if names.next().is_some() {
        return None;
    }
    Some(NamedCellFootprint {
        selector,
        prefixes: prefixes?,
    })
}

fn certified_snapshot_cell(
    descriptor: &typed::lane::OrderedDescriptor,
    certified: &[(typed::SupportId, typed::PortId)],
    cell: &typed::CellPort,
) -> Option<(typed::PortId, CallField)> {
    let &typed::CellPort::Edge(typed::ObjectRef::Entry(holder), selector) = cell else {
        return None;
    };
    let ports = &descriptor.ports;
    if !certified
        .iter()
        .any(|&(_, port)| ports[port.0 as usize] == typed::EntryPort::Edge(holder, selector))
    {
        return None;
    }
    Some((holder, selector))
}

fn partial_write_address(
    input: &impl MatchInput,
    holder: typed::PortId,
    selector: CallField,
    known: &SmallSet<AllocId>,
) -> Result<AddressSet, InfrastructureFailure> {
    let ty = required(required(input.entry(holder))?.ty)?;
    let key = required(input.field(ty, selector))?;
    Ok(AddressSet::from_cells(
        known
            .as_slice()
            .iter()
            .map(|&id| CellId::Projected(id, key)),
        Coverage::Partial,
    ))
}

fn ordered_address(
    input: &GuardPresentation<'_, impl MatchInput>,
    ordered: &OrderedFactor,
    port: typed::PortId,
    partial: Option<&PartialOrderedHolders>,
) -> Result<AddressSet, InfrastructureFailure> {
    let typed::EntryPort::Edge(holder, selector) = ordered.descriptor.ports[port.0 as usize] else {
        return Err(allocation_error(
            "ordered destination is not a named entry edge",
        ));
    };
    let cell = typed::CellPort::Edge(typed::ObjectRef::Entry(holder), selector);
    // A covered peer may witness feasibility, but cannot make a partial
    // holder exact or supply the writable route it did not capture.
    if required(input.input.entry(holder))?.allocation_coverage != Some(Coverage::Complete) {
        return if let Some(known) = partial.and_then(|partial| partial.get(&holder)) {
            partial_write_address(input.input, holder, selector, known)
        } else {
            resolve_writable_cell(input.input, &cell)
        };
    }
    let mut address = resolve_writable_cell(input, &cell)?;
    if let Some(refined) = input
        .entries
        .get(&port)
        .and_then(|capture| capture.address.as_ref())
    {
        let cells: SmallSet<_> = address
            .cells()
            .iter()
            .copied()
            .filter(|cell| refined.cells().contains(cell))
            .collect();
        let complete = address.may_coverage() == Coverage::Complete
            && refined.may_coverage() == Coverage::Complete
            && required(input.entry(holder))?
                .value
                .values
                .iter()
                .all(|value| value.writable);
        address.restrict_cells(cells.as_slice().iter().copied(), complete, input.state());
    }
    Ok(address)
}

pub(super) fn capture_ordered_stream(
    input: &GuardPresentation<'_, impl MatchInput>,
    ordered: &OrderedFactor,
    has_fresh_peer: bool,
    partial: Option<&PartialOrderedHolders>,
    storage: impl FnOnce() -> OrderedFreshStorage,
) -> Result<CapturedPost, InfrastructureFailure> {
    let stream = ordered.stream();
    #[cfg(feature = "benchmark_counters")]
    add_frontend_counter(FrontendCounter::BorrowOrderedMatcherSteps, stream.len());
    if stream.is_qualified() {
        let steps = stream
            .operations()
            .map(|(port, recipe)| {
                let address = ordered_address(input, ordered, port, partial)?;
                let typed::EntryPort::Edge(holder, selector) =
                    ordered.descriptor.ports[port.0 as usize]
                else {
                    unreachable!("ordered_address checked this port");
                };
                let named = (!ordered.descriptor.snapshot_cells.is_empty()
                    || ordered.descriptor.streams.len() > 1)
                    .then(|| {
                        named_cell_footprint(input, &ordered.descriptor.ports, holder, selector)
                    })
                    .flatten();
                let observation = if address.definite().is_none() {
                    let capture = required(input.input.entry(holder))?;
                    allocation_observation(input.state(), capture).and_then(|cell| {
                        let key @ FieldKey::Field(_) = input.field(capture.ty?, selector)? else {
                            return None;
                        };
                        Some((cell, key))
                    })
                } else {
                    None
                };
                let fields = if let Some(recipe) = recipe {
                    let Some(ty) = required(input.entry(port))?.ty else {
                        return Err(allocation_error(
                            "ordered fresh destination type is unresolved",
                        ));
                    };
                    if !matches!(
                        &ordered.descriptor.ports[holder.0 as usize],
                        typed::EntryPort::Value { .. }
                    ) || !matches!(selector, CallField::Field(_))
                    {
                        return Err(allocation_error(
                            "ordered fresh destination is not a named parameter field",
                        ));
                    }
                    let fields = (0..recipe.fields.len())
                        .map(|ordinal| {
                            input
                                .field(ty, CallField::Field(ordinal as u32))
                                .ok_or_else(|| {
                                    allocation_error("ordered fresh field layout is unresolved")
                                })
                        })
                        .collect::<Result<_, InfrastructureFailure>>()?;
                    Some(fields)
                } else {
                    None
                };
                Ok(OrderedFreshStep {
                    port,
                    address,
                    fields,
                    named,
                    observation,
                })
            })
            .collect::<Result<_, InfrastructureFailure>>()?;
        return Ok(CapturedPost {
            edits: vec![CapturedEdit::OrderedFresh(Box::new(OrderedFresh {
                steps,
                descriptor: ordered.descriptor.clone(),
                stream: ordered.stream,
                storage: storage(),
                replace: Replacement::Must,
            }))],
            ..Default::default()
        });
    }
    let ports = stream.scalar_ports().expect("scalar stream");
    let steps = ports
        .iter()
        .map(|&port| {
            Ok(OrderedScalarStep {
                address: ordered_address(
                    input,
                    ordered,
                    port,
                    if has_fresh_peer { partial } else { None },
                )?,
                #[cfg(test)]
                port,
            })
        })
        .collect::<Result<_, InfrastructureFailure>>()?;
    let scalar = OrderedScalar {
        steps,
        replace: Replacement::Must,
    };
    let edit = if has_fresh_peer {
        let entries = &ordered.descriptor.ports;
        let named = ports
            .iter()
            .map(|port| {
                let typed::EntryPort::Edge(holder, selector) = entries[port.0 as usize] else {
                    unreachable!("ordered_address checked this port");
                };
                named_cell_footprint(input, entries, holder, selector)
            })
            .collect();
        CapturedEdit::NamedOrderedScalar(Box::new(NamedOrderedScalar { scalar, named }))
    } else {
        CapturedEdit::OrderedScalar(Box::new(scalar))
    };
    Ok(CapturedPost {
        edits: vec![edit],
        ..Default::default()
    })
}

pub(super) fn capture_typed_post(
    input: &impl MatchInput,
    post: &typed::Post,
) -> Result<CapturedPost, InfrastructureFailure> {
    capture_post(input, post, None, input)
}

fn capture_post(
    input: &impl MatchInput,
    post: &typed::Post,
    certificate: Option<(
        &typed::lane::OrderedDescriptor,
        typed::SupportId,
        Option<&PartialOrderedHolders>,
    )>,
    original: &impl MatchInput,
) -> Result<CapturedPost, InfrastructureFailure> {
    let certificate = certificate.and_then(|(descriptor, support, partial)| {
        let cells = &descriptor.snapshot_cells;
        let first = cells.partition_point(|&(owner, _)| owner < support);
        let len = cells[first..].partition_point(|&(owner, _)| owner == support);
        (len > 0).then_some((descriptor, &cells[first..first + len], partial))
    });
    use typed::{BindingPost, CellPost, FamilyPost};
    let mut capture = CapturedPost::default();
    for (target, edit) in &post.bindings {
        let target = resolve_object(input, target)?;
        let Some((&last, earlier)) = target.wrappers.as_slice().split_last() else {
            // A direct projection or rvalue has no caller binding to rebind.
            continue;
        };
        let mut roots = None;
        let update = match edit {
            BindingPost::OwnSlot => BindingEdit::Slot,
            BindingPost::Link(source, route) => {
                let source = resolve_object(input, source)?;
                roots.clone_from(&source.roots);
                let dependencies = capture_dependencies(input, &route.dependencies)?;
                let mut routes = source.address.clone();
                if let Some(addresses) = &mut routes {
                    addresses.add_retained_dependencies(&dependencies);
                } else if !dependencies.is_empty() {
                    return Err(allocation_error(
                        "retained link dependency has no captured route",
                    ));
                }
                let origin = capture_origin(input, route.access.derived_from.as_ref())?;
                let writable = source.writable == Some(true)
                    && route.access.restriction != Some(typed::Permission::ReadOnly);
                if source.wrappers.as_slice().is_empty()
                    && source.role == Some(typed::guard::Role::ProjectedAlias)
                {
                    BindingEdit::Projected {
                        addresses: required(routes)?,
                        writable,
                        origin,
                    }
                } else {
                    BindingEdit::Link {
                        targets: source.wrappers.clone(),
                        coverage: source.wrapper_coverage.unwrap_or(Coverage::Partial),
                        origin,
                        writable,
                        routes,
                    }
                }
            }
            BindingPost::Projected(cell, route) => {
                let (mut addresses, writable) = resolve_cell(input, cell)?;
                let projected: Vec<_> = addresses
                    .cells()
                    .iter()
                    .copied()
                    .filter(|cell| matches!(cell, CellId::Projected(..)))
                    .collect();
                if projected.len() != addresses.cells().len() {
                    if projected.is_empty() && addresses.coverage == Coverage::Complete {
                        return Err(allocation_error("a projected binding has only owned slots"));
                    }
                    addresses.restrict_cells(projected, false, input.state());
                }
                let dependencies = capture_dependencies(input, &route.dependencies)?;
                addresses.add_retained_dependencies(&dependencies);
                BindingEdit::Projected {
                    addresses,
                    writable: writable
                        && route.access.restriction != Some(typed::Permission::ReadOnly),
                    origin: capture_origin(input, route.access.derived_from.as_ref())?,
                }
            }
        };
        let unique = target.wrapper_coverage == Some(Coverage::Complete) && earlier.is_empty();
        let mut capture_binding = |wrapper: WrapperId, update, roots| {
            let exact = unique && wrapper.is_singleton();
            capture.bindings.push(CapturedBinding {
                target: wrapper,
                update,
                replace: if exact {
                    Replacement::Must
                } else {
                    Replacement::May
                },
                roots,
            });
        };
        for &wrapper in earlier {
            capture_binding(wrapper, update.clone(), roots.clone());
        }
        capture_binding(last, update, roots);
    }
    enum CellDestination {
        Write(AddressSet),
        Route(Vec<AllocId>, FieldKey),
    }
    for (cell, edit) in &post.cells {
        let certified = certificate.and_then(|(descriptor, expected, partial)| {
            let (holder, selector) = certified_snapshot_cell(descriptor, expected, cell)?;
            Some((
                descriptor,
                holder,
                selector,
                partial.and_then(|known| known.get(&holder)),
            ))
        });
        let destination = match cell {
            typed::CellPort::Edge(holder, selector) if holder.is_family() => {
                let (holders, key, ..) = writable_projection(input, holder, *selector)?;
                CellDestination::Route(holders, key)
            }
            _ => CellDestination::Write(
                if let Some((_, holder, selector, Some(known))) = certified {
                    partial_write_address(input, holder, selector, known)?
                } else if let Some((_, holder, _, _)) = certified
                    && required(original.entry(holder))?.allocation_coverage
                        == Some(Coverage::Partial)
                {
                    // A guard witness cannot make the original partial
                    // writable route exact or supply missing permission.
                    resolve_writable_cell(original, cell)?
                } else {
                    resolve_writable_cell(input, cell)?
                },
            ),
        };
        let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
        let mut value = CapturedValue::default();
        let mut roots = None;
        for alternative in values {
            if let Some(alternative) = alternative {
                let source = capture_typed_value(input, alternative)?;
                if matches!(destination, CellDestination::Write(_)) {
                    union_optional_roots(&mut roots, source.roots);
                }
                merge_capture(&mut value, source.value);
            } else {
                value
                    .alternatives
                    .push(ValueAlt::plain(PayloadKind::Absent));
            }
        }
        let state = input.state();
        if matches!(cell, typed::CellPort::Terminal(_))
            && state.has_dependency_carriers()
            && let CellDestination::Write(address) = &destination
        {
            // Whole-place scalar writes keep lookup loans; projected writes replace
            // the old payload. A scalar entry witness is not a caller's lookup loan.
            for alternative in value
                .alternatives
                .iter_mut()
                .filter(|alternative| alternative.kind.is_scalar())
            {
                alternative.deps.extend(
                    address
                        .cells()
                        .iter()
                        .copied()
                        .filter(|cell| matches!(cell, CellId::Slot(_)))
                        .flat_map(|cell| state.value_cell(cell))
                        .flat_map(|old| &old.deps)
                        .filter(|dependency| {
                            matches!(dependency, ReceiverDependency::Lookup { entries, .. }
                                | ReceiverDependency::Graph { entries, .. }
                                if entries.as_slice().iter().any(|&id| state.entry_scalar_source(id).is_none()))
                        })
                        .cloned(),
                );
                alternative.deps.sort_unstable();
                alternative.deps.dedup();
            }
        }
        canonicalise_capture(&mut value);
        capture.edits.push(match destination {
            CellDestination::Write(address) => {
                let store = if edit.replaces_predecessor() {
                    TypedStore::replace_cells(address, value)
                } else {
                    TypedStore::write_cells(address, value)
                }
                .with_explicit_slot_payload();
                let store = if let Some(roots) = roots {
                    store.with_slot_roots(roots)
                } else {
                    store
                };
                if let Some(named) = certified.and_then(|(descriptor, holder, selector, _)| {
                    named_cell_footprint(input, &descriptor.ports, holder, selector)
                }) {
                    CapturedEdit::NamedCell(Box::new(NamedCellWrite { store, named }))
                } else {
                    CapturedEdit::Cell(store)
                }
            }
            CellDestination::Route(holders, key) => CapturedEdit::RouteCell {
                holders,
                key,
                value,
                distinct_occurrence: edit.replaces_predecessor(),
            },
        });
    }
    for (family, edit) in &post.families {
        let (receivers, key, coverage, _) =
            writable_projection(input, &family.receiver, family.selector)?;
        let (FamilyPost::Extend(members) | FamilyPost::ReplaceAll(members)) = edit;
        let replace = if edit.replaces_predecessor() {
            Replacement::Must
        } else {
            Replacement::May
        };
        let mut captured = Vec::with_capacity(members.len());
        for (member, occurrence) in members {
            captured.push(FamilyMember {
                value: capture_typed_value(input, member)?.value,
                at_most_once: *occurrence == typed::Occurrence::AtMostOnce,
            });
        }
        let edit = if family.receiver.is_family() {
            CapturedEdit::RouteFamily {
                receivers,
                key,
                members: captured,
            }
        } else {
            CapturedEdit::Family {
                receivers,
                coverage,
                key,
                replace,
                members: captured,
            }
        };
        capture.edits.push(edit);
    }
    for (slot, descriptor) in &post.results {
        let mut result = capture_typed_value(input, descriptor)?;
        result.slot = *slot;
        capture.results.push(result);
    }
    if let typed::Coverage::Unresolved(clauses) = &post.coverage {
        capture.uncertainty = Some(Box::new(capture_uncertainty(input, clauses)?));
    }
    Ok(capture)
}

pub(super) fn resolve_object<'a>(
    input: &'a impl MatchInput,
    object: &typed::ObjectRef,
) -> Result<&'a EntryCapture, InfrastructureFailure> {
    required(match object {
        typed::ObjectRef::Entry(port) => input.entry(*port),
        _ => input.retained(object),
    })
}

pub(super) fn resolve_cell(
    input: &impl MatchInput,
    cell: &typed::CellPort,
) -> Result<(AddressSet, bool), InfrastructureFailure> {
    use typed::CellPort;
    match cell {
        CellPort::Terminal(port) => {
            let entry = required(input.entry(*port))?;
            Ok((
                required(entry.address.as_ref())?.clone(),
                entry.writable == Some(true),
            ))
        }
        CellPort::Slot(wrapper) => {
            let entry = resolve_object(input, wrapper)?;
            Ok((
                AddressSet::from_cells(
                    entry.wrappers.as_slice().iter().copied().map(CellId::Slot),
                    entry.wrapper_coverage.unwrap_or(Coverage::Partial),
                )
                .with_singleton_proof(),
                entry.writable == Some(true),
            ))
        }
        CellPort::Edge(holder, selector) => {
            let entry = resolve_object(input, holder)?;
            let field = required(input.field(required(entry.ty)?, *selector))?;
            let cells = entry
                .value
                .values
                .iter()
                .map(|value| value.id)
                .chain(
                    entry
                        .value
                        .views
                        .iter()
                        .copied()
                        .filter(|_| entry.value.values.is_empty()),
                )
                .map(|id| CellId::Projected(id, field));
            let mut addresses = AddressSet::from_cells(
                cells,
                entry.allocation_coverage.unwrap_or(Coverage::Partial),
            );
            if matches!(addresses.cells(), [CellId::Projected(holder, _)] if input.state().alloc_singular(*holder))
            {
                addresses = addresses.with_singleton_proof();
            }
            Ok((
                addresses,
                entry.writable == Some(true) && !entry.value.readonly(),
            ))
        }
    }
}

pub(super) fn capture_derivation(
    input: &impl MatchInput,
    derivation: Option<&typed::Derivation>,
) -> Result<Option<WrapperId>, InfrastructureFailure> {
    Ok(match derivation {
        None => None,
        Some(typed::Derivation::Entry(port)) => required(input.entry(*port))?.derivation,
        Some(typed::Derivation::Retained(object)) => {
            let holder = resolve_object(input, object)?;
            match holder.wrappers.as_slice() {
                [wrapper]
                    if holder.wrapper_coverage == Some(Coverage::Complete)
                        && wrapper.is_singleton() =>
                {
                    Some(*wrapper)
                }
                _ => None,
            }
        }
    })
}

fn capture_origin(
    input: &impl MatchInput,
    derivation: Option<&typed::Derivation>,
) -> Result<Option<Origin>, InfrastructureFailure> {
    Ok(match derivation {
        None => None,
        Some(typed::Derivation::Entry(port)) => required(input.entry(*port))?.origin,
        Some(typed::Derivation::Retained(object)) => {
            let holder = resolve_object(input, object)?;
            let wrapper = capture_derivation(input, derivation)?;
            holder
                .origin
                .filter(|origin| Some(origin.wrapper) == wrapper)
        }
    })
}

pub(super) fn capture_dependencies(
    input: &impl MatchInput,
    dependencies: &[typed::ReceiverDependency],
) -> Result<DependencySet, InfrastructureFailure> {
    let mut lowered = Vec::with_capacity(dependencies.len());
    for dependency in dependencies {
        if let typed::ReceiverDependency::Selection(port) = dependency {
            let entry = required(input.entry(*port))?;
            if let Some(address) = &entry.address {
                lowered.extend(
                    address
                        .cells()
                        .iter()
                        .chain(address.selection_prefix())
                        .copied()
                        .map(ReceiverDependency::Selection),
                );
                lowered.extend(
                    entry
                        .selection_traversal
                        .as_slice()
                        .iter()
                        .copied()
                        .map(ReceiverDependency::Selection),
                );
                if address.may_coverage() == Coverage::Partial
                    || address.selection_prefix_coverage() == Coverage::Partial
                {
                    lowered.push(ReceiverDependency::SelectionUnknown);
                }
            }
            if entry.selection_traversal_coverage == Some(Coverage::Partial) {
                lowered.push(ReceiverDependency::SelectionUnknown);
            }
            continue;
        }
        if let typed::ReceiverDependency::SelectionRetained(object, selector) = dependency {
            let (address, _) =
                resolve_cell(input, &typed::CellPort::Edge(object.clone(), *selector))?;
            lowered.extend(
                address
                    .cells()
                    .iter()
                    .copied()
                    .map(ReceiverDependency::Selection),
            );
            if address.may_coverage() == Coverage::Partial {
                lowered.push(ReceiverDependency::SelectionUnknown);
            }
            continue;
        }
        if matches!(dependency, typed::ReceiverDependency::SelectionUnknown) {
            lowered.push(ReceiverDependency::SelectionUnknown);
            continue;
        }
        if let typed::ReceiverDependency::Carried(port) = dependency {
            let entry = required(input.entry(*port))?;
            lowered.extend(
                entry
                    .value
                    .alternatives
                    .iter()
                    .flat_map(|alt| alt.deps.iter().cloned()),
            );
            continue;
        }
        let mut coverage = Coverage::Complete;
        let mut receivers = Vec::new();
        match dependency {
            typed::ReceiverDependency::Known(objects)
            | typed::ReceiverDependency::Graph(objects) => {
                for object in objects {
                    let entry = resolve_object(input, object)?;
                    if entry.allocation_coverage != Some(Coverage::Complete) {
                        coverage = Coverage::Partial;
                    }
                    receivers.extend(entry.value.values.iter().map(|value| value.id));
                }
            }
            typed::ReceiverDependency::Unresolved(bound) => {
                coverage = Coverage::Partial;
                visit_bound_values(input, bound, |_, capture| {
                    receivers.extend(capture.values.iter().map(|value| value.id));
                })?;
            }
            typed::ReceiverDependency::Carried(_)
            | typed::ReceiverDependency::Selection(_)
            | typed::ReceiverDependency::SelectionRetained(..)
            | typed::ReceiverDependency::SelectionUnknown => unreachable!(),
        }
        let entries = SmallSet::from_iter(receivers);
        lowered.push(match dependency {
            typed::ReceiverDependency::Graph(_) => ReceiverDependency::Graph {
                entries,
                coverage,
                returned: false,
            },
            _ => ReceiverDependency::Lookup { entries, coverage },
        });
    }
    lowered.sort_unstable();
    lowered.dedup();
    Ok(lowered)
}

fn capture_typed_value(
    input: &impl MatchInput,
    descriptor: &typed::ValueRef,
) -> Result<CapturedResult, InfrastructureFailure> {
    use typed::{ScalarSource, ScalarSourceBound, ValueSource};
    let mut transported = None;
    let mut value = match &descriptor.source {
        ValueSource::Allocation(object) => {
            let source = resolve_object(input, object)?;
            transported = Some(source);
            source.value.clone()
        }
        ValueSource::Scalar(ScalarSource::EntryValue(port)) => {
            let source = required(input.entry(*port))?;
            transported = Some(source);
            CapturedValue {
                alternatives: source.value.alternatives.clone(),
                ..Default::default()
            }
            .into_scalar()
        }
        ValueSource::Scalar(ScalarSource::Independent) => captured_scalar(Vec::new()),
        ValueSource::Scalar(ScalarSource::Unresolved(bound)) => {
            let mut dependencies = Vec::new();
            match bound {
                ScalarSourceBound::Values(ports) => {
                    for &port in ports {
                        input.state().extend_possible_dependencies(
                            &required(input.entry(port))?.value,
                            &mut dependencies,
                        );
                    }
                }
                ScalarSourceBound::Reach(bound) => {
                    visit_bound_values(input, bound, |_, value| {
                        input
                            .state()
                            .extend_possible_dependencies(value, &mut dependencies);
                    })?;
                }
            }
            dependencies.sort_unstable();
            dependencies.dedup();
            captured_scalar(dependencies)
        }
    };
    if matches!(descriptor.source, ValueSource::Scalar(_)) && value.alternatives.is_empty() {
        value
            .alternatives
            .push(ValueAlt::plain(PayloadKind::Scalar));
    }
    let dependencies = capture_dependencies(input, &descriptor.dependencies)?;
    if !dependencies.is_empty() {
        if value.alternatives.is_empty() {
            value
                .alternatives
                .extend(value.values.iter().copied().map(allocation_alt));
            if value.alternatives.is_empty() {
                value
                    .alternatives
                    .push(ValueAlt::plain(PayloadKind::Unknown));
            }
        }
        for alternative in &mut value.alternatives {
            if alternative.kind != PayloadKind::Absent {
                alternative.deps.extend_from_slice(&dependencies);
                alternative.deps.sort_unstable();
                alternative.deps.dedup();
            }
        }
    }
    value.restrict_permission(descriptor.access.restriction == Some(typed::Permission::ReadOnly));
    canonicalise_capture(&mut value);
    let derivation = match descriptor.access.derived_from.as_ref() {
        Some(derivation) => {
            capture_derivation(input, Some(derivation))?.map(CapturedDerivation::Wrapper)
        }
        None => transported.and_then(|source| {
            source
                .derivation_roots
                .clone()
                .map(CapturedDerivation::Roots)
                .or_else(|| source.derivation.map(CapturedDerivation::Wrapper))
        }),
    };
    Ok(CapturedResult {
        slot: 0,
        value,
        roots: transported.and_then(|source| source.roots.clone()),
        explicit_slot_payload: true,
        derivation,
    })
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn merge_capture(
    target: &mut CapturedValue,
    mut source: CapturedValue,
) {
    if target.views.is_empty() && !source.views.is_empty() {
        target
            .views
            .extend(target.values.iter().map(|value| value.id));
    } else if !target.views.is_empty() && source.views.is_empty() {
        source
            .views
            .extend(source.values.iter().map(|value| value.id));
    }
    if source.alternatives.is_empty() {
        target
            .alternatives
            .extend(source.values.iter().copied().map(allocation_alt));
    } else {
        target.alternatives.extend(source.alternatives);
    }
    target.values.extend(source.values);
    target.views.append(&mut source.views);
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn canonicalise_capture(
    value: &mut CapturedValue,
) {
    value.values.sort_unstable();
    value.values.dedup();
    value.views.sort_unstable();
    value.views.dedup();
    value.alternatives.sort_unstable();
    value.alternatives.dedup();
}
