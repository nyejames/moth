//! Fixed caller presentations and streamed exact sparse call tuples.

#[cfg(test)]
mod tests;

use super::super::call_publication::{
    CapturedCallBatch, CapturedDestination, CapturedEdit, CapturedPost, OrderedFreshStorage,
    apply_captured_call_batch_from, weaken_product_collisions, weaken_qualified_product_collisions,
};
use super::super::facts::Demand;
use super::super::{BorrowTransferContext, InlineVec, OperationView, ReplayCondition, SmallSet};
use super::CallTransferContext;
use super::call_capture::{
    CallMatchSite, CallSite, EntryCapture, qualified_ordered_factor, with_call_match,
};
use super::call_match::{
    GuardCondition, GuardPresentation, MAX_JOINT_PRESENTATIONS, MatchInput, NamedWritePredecessors,
    capture_joint_post, capture_ordered_stream, capture_row, capture_typed_post,
    guard_presentation, has_identity_choices, has_sparse_identity_choices, joint_guard_group,
    observe_typed_guard, observed_candidates, project_matched_path, project_matching_reach,
    relevant_caller_groups, required, returns_in_presentation, selected_components,
    with_coherent_actuals,
};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::AllocId;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::AddressSet;
use crate::compiler_frontend::analysis::borrow_checker::state::layout::OrderKey;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, Coverage, ReceiverDependency, ValueKind as PayloadKind,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::ids::BlockId;
use crate::compiler_frontend::hir::statements::CallOperandSiteId;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::public_call_summary::{allocation_error, typed};
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::rc::Rc;
use typed::lane::{Lane, ReturningFactor};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct SparseCall {
    pub actuals: Rc<SparseActuals>,
    pub lane: typed::lane::Lane,
    pub error: bool,
    pub result_types: InlineVec<TypeId>,
    pub destinations: InlineVec<CapturedDestination>,
}

pub(super) type PresentationSite = (CallSite, InlineVec<typed::SupportId>);

#[derive(Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct SparseActuals {
    entries: InlineVec<EntryCapture>,
    parameters: InlineVec<TypeId>,
    basis: Option<Rc<[typed::guard::Predicate]>>,
    congruence: typed::guard::ProjectionCongruence,
    selection: Option<Box<[typed::SupportId]>>,
}

pub(super) fn prepare_sparse_actuals(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    entries: InlineVec<EntryCapture>,
    parameters: InlineVec<TypeId>,
    facts: &typed::TypedCallAllocationFacts,
) -> Rc<SparseActuals> {
    let projection = input.projected_call.zip(input.call_components);
    let success = projection.map_or(&facts.success, |(projected, _)| &projected.success);
    let (success_ordered, success_guarded) = sparse_lane_mode(success);
    let (error_ordered, error_guarded) = sparse_lane_mode(&facts.error);
    let ordered = success_ordered.max(error_ordered);
    let guarded = success_guarded || error_guarded;
    let fresh = ordered == OrderedFlavor::Fresh;
    let identity_choices = !fresh
        && (ordered != OrderedFlavor::None || !guarded)
        && entries.len() >= 2
        && entries.iter().any(has_sparse_identity_choices);
    let singular = ordered == OrderedFlavor::Scalar
        && !identity_choices
        && entries.iter().all(|entry| {
            entry.wrapper_coverage != Some(Coverage::Partial)
                && entry.allocation_coverage != Some(Coverage::Partial)
                && entry
                    .address
                    .as_ref()
                    .is_none_or(|address| address.may_coverage() == Coverage::Complete)
        });
    let basis = if (singular || fresh) && guarded {
        // Preserve the real decisions, without the Cartesian caller basis.
        let mut tests = Vec::new();
        for lane in [success, &facts.error] {
            lane.visit_guard_predicates(|predicate| tests.push(predicate));
        }
        tests.sort_unstable();
        tests.dedup();
        Some(tests.into())
    } else if guarded || identity_choices {
        // The context borrows one immutable set of installed summaries. Its site
        // key names a fixed port table, not a delivered lane.
        let selected = projection.map_or(InlineVec::Empty, |(_, supports)| {
            supports.iter().copied().collect()
        });
        let site = ((input.block_id, input.current_order), selected);
        let mut bases = input.context.typed_call_cache.bases.borrow_mut();
        Some(Rc::clone(bases.entry(site).or_insert_with(|| {
            presentation_basis(&facts.ports, &entries, |port| {
                projection.is_none_or(|(projected, supports)| {
                    projected
                        .ports
                        .get(port)
                        .is_some_and(|owner| supports.contains(owner))
                })
            })
            .into()
        })))
    } else {
        None
    };
    Rc::new(SparseActuals {
        entries,
        parameters,
        basis,
        congruence: typed::guard::ProjectionCongruence::new(&facts.ports),
        selection: if input.stats.schedule_only {
            Some(Box::new([]))
        } else {
            input.call_components.map(Into::into)
        },
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum OrderedFlavor {
    None,
    Scalar,
    Fresh,
}

/// Classify the ordered tag and guard-basis need together. Plain conjunctions
/// keep their ordinary presentation; mixed ordered lanes need real guards only.
fn sparse_lane_mode(lane: &Lane) -> (OrderedFlavor, bool) {
    use OrderedFlavor::{Fresh, None, Scalar};
    let flavor = |ordered: &typed::lane::OrderedFactor| {
        if ordered.stream().is_qualified() {
            Fresh
        } else {
            Scalar
        }
    };
    match lane {
        Lane::Bottom | Lane::Returning(_) => (None, false),
        Lane::Ordered(ordered) => (flavor(ordered), false),
        Lane::Decision(_) | Lane::ReachPrefix(_) => (None, true),
        Lane::Conjunction(_) => {
            let mut ordered = None;
            let mut guarded = false;
            for factor in lane.factors() {
                match factor {
                    Lane::Ordered(stream) => ordered = ordered.max(flavor(stream)),
                    Lane::Bottom | Lane::Returning(_) => {}
                    _ => guarded = true,
                }
                if ordered == Fresh && guarded {
                    break;
                }
            }
            (ordered, ordered == None || guarded)
        }
    }
}

/// Apply each exact caller-observed tuple to the same call predecessor.
#[allow(clippy::too_many_arguments)]
pub(in crate::compiler_frontend::analysis::borrow_checker) fn replay_sparse_call<
    R: ReplayCondition,
>(
    context: &BorrowTransferContext<'_>,
    block: BlockId,
    exits: &[CallOperandSiteId],
    view: OperationView<'_>,
    batch: SparseCall,
    outcomes: &[usize],
    order: OrderKey,
    state: Rc<BorrowState>,
    entry: R::Entry<'_>,
    forwarded_steps: Option<&std::cell::Cell<usize>>,
    mut deliver: impl FnMut(Rc<BorrowState>, R),
    #[cfg(feature = "detailed_timers")] timing: Option<
        crate::compiler_frontend::analysis::borrow_checker::transfer::BorrowTiming,
    >,
) -> Result<(), BorrowCheckError> {
    let apply =
        |mut branch: Rc<BorrowState>,
         tuple: SparseTuple<R>,
         destinations: InlineVec<CapturedDestination>|
         -> Result<_, crate::compiler_frontend::compiler_errors::InfrastructureFailure> {
            if !tuple.conditions.is_empty() {
                let incoming = Rc::make_mut(&mut branch);
                for condition in tuple.conditions {
                    condition.apply(incoming);
                }
            }
            if branch.has_call_operand_exits(exits) {
                Rc::make_mut(&mut branch).close_call_operand_sites(exits);
            }
            if !outcomes.is_empty() || !destinations.is_empty() || has_effects(&tuple.posts) {
                let steps = forwarded_steps.map(|_| {
                    tuple
                        .posts
                        .iter()
                        .flat_map(|post| &post.edits)
                        .map(|edit| match edit {
                            CapturedEdit::OrderedScalar(stream) => stream.steps.len(),
                            CapturedEdit::NamedOrderedScalar(stream) => stream.scalar.steps.len(),
                            CapturedEdit::OrderedFresh(stream) => stream.steps.len(),
                            _ => 0,
                        })
                        .sum::<usize>()
                });
                apply_captured_call_batch_from(
                    view,
                    Cow::Owned(CapturedCallBatch {
                        post: tuple.posts,
                        destinations,
                        member_reads: Demand::default(),
                        checkpoints: Vec::new(),
                        detachment: None,
                    }),
                    outcomes.iter().copied(),
                    order,
                    Rc::make_mut(&mut branch),
                    #[cfg(feature = "detailed_timers")]
                    timing,
                )?;
                if let Some((counter, steps)) = forwarded_steps.zip(steps) {
                    counter.set(counter.get() + steps);
                    #[cfg(feature = "benchmark_counters")]
                    add_frontend_counter(FrontendCounter::BorrowOrderedExtractionSteps, steps);
                }
            }
            Ok((branch, tuple.reach))
        };
    let mut pending = None;
    visit_sparse_call::<R>(
        CallMatchSite {
            context,
            state: &state,
            operations: view,
            block,
            order,
        },
        &batch,
        entry,
        |next| {
            if let Some(previous) = pending.replace(next) {
                let (state, reach) =
                    apply(Rc::clone(&state), previous, batch.destinations.clone())?;
                deliver(state, reach);
            }
            Ok(())
        },
    )?;
    if let Some(last) = pending {
        let (state, reach) = apply(state, last, batch.destinations)?;
        deliver(state, reach);
    }
    Ok(())
}

fn has_effects(tuple: &[CapturedPost]) -> bool {
    tuple.iter().any(|post| {
        !post.bindings.is_empty()
            || !post.edits.is_empty()
            || !post.results.is_empty()
            || post.uncertainty.is_some()
            || post.result_views.is_some()
    })
}

fn visit_sparse_call<R: ReplayCondition>(
    site: CallMatchSite<'_, '_>,
    call: &SparseCall,
    entry: R::Entry<'_>,
    mut visit: impl FnMut(SparseTuple<R>) -> Result<(), InfrastructureFailure>,
) -> Result<(), BorrowCheckError> {
    let actuals = &call.actuals;
    let selection = actuals.selection.as_deref();
    #[cfg(feature = "benchmark_counters")]
    if selection.is_some_and(<[_]>::is_empty) {
        add_frontend_counter(FrontendCounter::BorrowSnapshotScheduleMatched, 1);
    }
    with_call_match(
        site,
        &actuals.entries,
        &actuals.congruence,
        &actuals.parameters,
        &call.result_types,
        &call.lane,
        call.error,
        selection,
        true,
        |matched| {
            let basis = actuals.basis.as_deref().unwrap_or_default();
            let visit = |conditions, posts, reach| {
                visit(SparseTuple {
                    posts,
                    conditions,
                    reach,
                })
            };
            if call.lane.contains_ordered() {
                visit_ordered_tuples::<R>(
                    matched,
                    &call.lane,
                    Some(basis),
                    selection,
                    entry,
                    || site.ordered_fresh_storage(call.error),
                    visit,
                )
            } else {
                visit_sparse_tuples::<R>(matched, &call.lane, basis, selection, entry, visit)
            }
        },
    )
}

fn presentation_basis(
    ports: &[typed::EntryPort],
    entries: &[EntryCapture],
    present: impl Fn(usize) -> bool,
) -> Vec<typed::guard::Predicate> {
    use typed::{
        EntryPort, PortId,
        guard::{IdentityKind, Predicate, Role},
    };
    let mut basis = Vec::new();
    let active = (0..ports.len()).filter(|&port| present(port));
    for left in active.clone() {
        let port = &ports[left];
        let first = PortId(left as u32);
        if let EntryPort::Wrapper(_) = port {
            basis.extend(
                [Role::Slot, Role::WholeAlias, Role::ProjectedAlias]
                    .map(|role| Predicate::Role(first, role)),
            );
        }
        for right in active.clone().skip_while(|&port| port <= left) {
            let peer = &ports[right];
            if entries[left].ty != entries[right].ty {
                continue;
            }
            let second = PortId(right as u32);
            let wrapper =
                |key: &EntryPort| matches!(key, EntryPort::Wrapper(_) | EntryPort::Immediate(_));
            let cell = |key: &EntryPort| {
                matches!(
                    key,
                    EntryPort::Immediate(_) | EntryPort::Terminal(_) | EntryPort::Edge(..)
                )
            };
            let value = |key: &EntryPort| matches!(key, EntryPort::Value { .. });
            if wrapper(port) && wrapper(peer) {
                basis.push(Predicate::Equal(IdentityKind::Wrapper, first, second));
            }
            if cell(port) && cell(peer) {
                basis.push(Predicate::Equal(IdentityKind::Cell, first, second));
            }
            if value(port) && value(peer) {
                basis.push(Predicate::Equal(IdentityKind::Allocation, first, second));
            }
        }
        basis.extend(
            active
                .clone()
                .map(|right| Predicate::DerivedFrom(first, PortId(right as u32))),
        );
        basis.push(Predicate::Writable(first));
    }
    basis.sort_unstable();
    basis
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SparseTuple<R> {
    posts: InlineVec<CapturedPost>,
    conditions: InlineVec<GuardCondition>,
    reach: R,
}

/// How many ways the ports of these equalities can each select one caller identity.
fn joint_width(input: &impl MatchInput, predicates: &[typed::guard::Predicate]) -> usize {
    identity_ports(predicates.iter().copied())
        .into_iter()
        .filter_map(|(kind, port)| Some(observed_candidates(input.entry(port)?, kind).0.len()))
        .fold(1, |width, candidates| {
            width.saturating_mul(candidates.max(1))
        })
}

/// The ports that a set of predicates compares, once each.
fn identity_ports(
    predicates: impl Iterator<Item = typed::guard::Predicate>,
) -> Vec<(typed::guard::IdentityKind, typed::PortId)> {
    let mut ports = Vec::new();
    for predicate in predicates {
        if let typed::guard::Predicate::Equal(kind, left, right) = predicate {
            ports.extend([(kind, left), (kind, right)]);
        }
    }
    ports.sort_unstable();
    ports.dedup();
    ports
}

/// Visit one simultaneous tuple at a time. Decisions and captures use the
/// same presentation even when the current lane has compressed its guards.
pub(super) fn visit_sparse_tuples<R: ReplayCondition>(
    input: &impl MatchInput,
    lane: &typed::lane::Lane,
    basis: &[typed::guard::Predicate],
    selection: Option<&[typed::SupportId]>,
    entry: R::Entry<'_>,
    mut visit: impl FnMut(
        InlineVec<GuardCondition>,
        InlineVec<CapturedPost>,
        R,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    let mut active: Vec<_> = basis
        .iter()
        .copied()
        .filter(|&predicate| {
            let typed::guard::Predicate::Equal(kind, left, right) = predicate else {
                return false;
            };
            [left, right].into_iter().any(|port| {
                input
                    .entry(port)
                    .is_some_and(|entry| has_identity_choices(entry, kind))
            })
        })
        .collect();
    if joint_width(input, &active) > MAX_JOINT_PRESENTATIONS {
        // Too many ports may name one another to spell out every arrangement. Split on what the
        // callee decides, and let its writes reach every remaining candidate.
        let mut decided = Vec::new();
        lane.visit_guard_predicates(|predicate| decided.push(predicate));
        active.retain(|predicate| decided.contains(predicate));
    }
    let mut emit = |conditions, mut posts: InlineVec<CapturedPost>, reach| {
        weaken_product_collisions(input.state(), &mut posts);
        visit(conditions, posts, reach)
    };
    if active.is_empty() && lane.factors().len() > 1 {
        return visit_sparse_groups::<R>(input, lane, basis, selection, entry, &mut emit);
    }
    visit_captured_sparse_lane(
        input,
        lane,
        basis,
        &active,
        selection,
        &mut |presentation, path, lane_path, _, posts| match presentation.exact_conditions() {
            Some(conditions) => emit(
                conditions,
                posts,
                project_sparse_path::<R>(input, entry, path, lane_path)?,
            ),
            None => Ok(()),
        },
    )
}

fn project_sparse_path<R: ReplayCondition>(
    input: &impl MatchInput,
    entry: R::Entry<'_>,
    basis_path: &[typed::guard::Literal],
    lane_path: &[typed::guard::Literal],
) -> Result<R, InfrastructureFailure> {
    if let Some(entry) = R::projection(entry) {
        project_matched_path(input, entry, basis_path.iter().chain(lane_path).copied())
            .map(R::from_projected)
    } else {
        Ok(R::default())
    }
}

fn visit_sparse_groups<R: ReplayCondition>(
    input: &impl MatchInput,
    lane: &typed::lane::Lane,
    basis: &[typed::guard::Predicate],
    selection: Option<&[typed::SupportId]>,
    entry: R::Entry<'_>,
    visit: &mut impl FnMut(
        InlineVec<GuardCondition>,
        InlineVec<CapturedPost>,
        R,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    let mut omitted = R::default();
    let groups = relevant_caller_groups(input, lane, selection, joint_guard_group, |group| {
        let Some(projection) = R::projection(entry) else {
            return returns_in_presentation(input, group, true, Some(basis));
        };
        let Some(condition) = project_matching_reach(input, projection, group, true, Some(basis))?
        else {
            return Ok(false);
        };
        omitted = omitted.extend(entry, R::from_projected(condition));
        Ok(true)
    })?;
    let Some(groups) = groups else {
        return Ok(());
    };
    let mut visit = |conditions, posts, reach| {
        let reach = omitted.extend(entry, reach);
        visit(conditions, posts, reach)
    };
    match groups {
        InlineVec::Empty => visit(InlineVec::Empty, InlineVec::Empty, R::default()),
        InlineVec::One(group) => visit_captured_sparse_lane(
            input,
            &group,
            basis,
            &[],
            selection,
            &mut |presentation, path, lane_path, _, posts| match presentation.exact_conditions() {
                Some(conditions) => visit(
                    conditions,
                    posts,
                    project_sparse_path::<R>(input, entry, path, lane_path)?,
                ),
                None => Ok(()),
            },
        ),
        InlineVec::Many(groups) => {
            let mut tables = Vec::with_capacity(groups.len());
            for group in groups {
                let mut classes: Vec<SparseGroupRow<R>> = Vec::new();
                visit_captured_sparse_lane(
                    input,
                    &group,
                    basis,
                    &[],
                    selection,
                    &mut |presentation, path, lane_path, components, posts| {
                        let Some(conditions) = presentation.exact_conditions() else {
                            return Ok(());
                        };
                        let supports = components.iter().map(|component| component.support);
                        let reach = project_sparse_path::<R>(input, entry, path, lane_path)?;
                        record_sparse_group_row(&mut classes, conditions, supports, posts, reach);
                        Ok(())
                    },
                )?;
                if classes.is_empty() {
                    return Ok(());
                }
                tables.push((0, classes));
            }
            visit_sparse_group_product::<R>(tables, entry, &mut visit)
        }
    }
}

/// Mixed groups keep the returning fronts borrowed. Each selected row uses one
/// actual refinement for all of its snapshot siblings and ordered streams.
pub(super) fn visit_ordered_tuples<R: ReplayCondition>(
    input: &impl MatchInput,
    lane: &Lane,
    basis: Option<&[typed::guard::Predicate]>,
    selection: Option<&[typed::SupportId]>,
    entry: R::Entry<'_>,
    storage: impl Fn() -> OrderedFreshStorage,
    mut visit: impl FnMut(
        InlineVec<GuardCondition>,
        InlineVec<CapturedPost>,
        R,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    // Keep the proof even when caller-space grouping separates its effects.
    let fresh_certificate = if lane.factors().len() > 1 {
        qualified_ordered_factor(lane, selection).map(|factor| factor.descriptor.as_ref())
    } else {
        None
    };
    use typed::guard::Predicate;
    let active: InlineVec<_> = basis
        .unwrap_or_default()
        .iter()
        .copied()
        .filter(|&test| {
            let Predicate::Equal(kind, left, right) = test else {
                return false;
            };
            [left, right].into_iter().any(|port| {
                input
                    .entry(port)
                    .is_some_and(|capture| has_identity_choices(capture, kind))
            })
        })
        .collect();
    let mut omitted = R::default();
    let groups = if active.is_empty() {
        relevant_caller_groups(
            input,
            lane,
            selection,
            |group| group.iter().copied().collect::<InlineVec<_>>(),
            |group| {
                let Some(projection) = R::projection(entry) else {
                    return returns_in_presentation(input, group, basis.is_some(), basis);
                };
                let Some(condition) =
                    project_matching_reach(input, projection, group, basis.is_some(), basis)?
                else {
                    return Ok(false);
                };
                omitted = omitted.extend(entry, R::from_projected(condition));
                Ok(true)
            },
        )?
    } else {
        // Exact sparse actuals use the complete caller ABI presentation.
        Some(InlineVec::One(InlineVec::One(lane)))
    };
    let Some(groups) = groups else {
        return Ok(());
    };
    let mut emit = |conditions, mut posts: InlineVec<CapturedPost>, reach| {
        if fresh_certificate.is_some()
            && posts.iter().any(|post| {
                post.edits
                    .iter()
                    .any(|edit| matches!(edit, CapturedEdit::OrderedFresh(_)))
            })
        {
            weaken_qualified_product_collisions(input.state(), &mut posts);
        } else {
            weaken_product_collisions(input.state(), &mut posts);
        }
        visit(conditions, posts, omitted.extend(entry, reach))
    };
    match groups {
        InlineVec::Empty => emit(InlineVec::Empty, InlineVec::Empty, R::default()),
        InlineVec::One(group) => visit_ordered_group(
            input,
            &group,
            (basis, &active),
            fresh_certificate,
            selection,
            &storage,
            |conditions, path, _, posts| {
                emit(
                    conditions,
                    posts,
                    project_sparse_path::<R>(input, entry, path, &[])?,
                )
            },
        ),
        InlineVec::Many(groups) => {
            let mut tables = Vec::with_capacity(groups.len());
            for group in groups {
                let mut classes = Vec::new();
                visit_ordered_group(
                    input,
                    &group,
                    (basis, &[]),
                    fresh_certificate,
                    selection,
                    &storage,
                    |conditions, path, supports, posts| {
                        let reach = project_sparse_path::<R>(input, entry, path, &[])?;
                        record_sparse_group_row(
                            &mut classes,
                            conditions,
                            supports.iter().copied(),
                            posts,
                            reach,
                        );
                        Ok(())
                    },
                )?;
                if classes.is_empty() {
                    return Ok(());
                }
                tables.push((0, classes));
            }
            visit_sparse_group_product::<R>(tables, entry, &mut emit)
        }
    }
}

fn visit_ordered_group<I: MatchInput>(
    input: &I,
    group: &[&Lane],
    guard_basis: (
        Option<&[typed::guard::Predicate]>,
        &[typed::guard::Predicate],
    ),
    fresh_certificate: Option<&typed::lane::OrderedDescriptor>,
    selection: Option<&[typed::SupportId]>,
    storage: &impl Fn() -> OrderedFreshStorage,
    mut visit: impl FnMut(
        InlineVec<GuardCondition>,
        &[typed::guard::Literal],
        &[typed::SupportId],
        InlineVec<CapturedPost>,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    use typed::EntryPort;
    use typed::guard::IdentityKind;
    use typed::guard::Predicate;
    let (basis, active) = guard_basis;
    let sparse = basis.is_some();
    let empty = GuardPresentation {
        input,
        entries: FxHashMap::default(),
    };
    visit_sparse_assignments(&empty, active, &mut Vec::new(), &mut |path, marginal| {
        let Some(facts) = input.congruence().close(path) else {
            return Ok(());
        };
        Lane::visit_compatible_factors(
            input.congruence(),
            group.iter().copied(),
            |test| {
                #[cfg(feature = "benchmark_counters")]
                add_frontend_counter(FrontendCounter::BorrowMatcherGuardTests, 1);
                if let Some(truth) = facts.meaning(test) {
                    return Ok(Some(truth));
                }
                let observed = observe_typed_guard(marginal, test)?;
                if observed.is_none() && basis.is_some_and(|basis| !basis.contains(&test)) {
                    return Err(allocation_error(
                        "typed sparse decision is not in the presentation basis",
                    ));
                }
                Ok(observed)
            },
            |lane_path, fronts| {
                #[cfg(feature = "benchmark_counters")]
                add_frontend_counter(FrontendCounter::BorrowOrderedMatcherBranches, 1);
                let full: InlineVec<_> = path
                    .iter()
                    .copied()
                    .chain(
                        lane_path
                            .iter()
                            .copied()
                            .filter(|&(test, _)| facts.meaning(test).is_none()),
                    )
                    .collect();
                let Some(marginal) = guard_presentation(input, &full, &[], sparse)? else {
                    return Ok(());
                };
                let mut components = InlineVec::Empty;
                let mut streams = InlineVec::Empty;
                for front in fronts {
                    match front {
                        ReturningFactor::Snapshot(product) => {
                            for component in selected_components(product, selection) {
                                components.push(component);
                            }
                        }
                        ReturningFactor::Ordered(ordered) => {
                            if selection.is_none_or(|supports| {
                                supports.contains(&ordered.stream().support())
                            }) {
                                streams.push(*ordered);
                            }
                        }
                    }
                }
                components.sort_unstable_by_key(|component| component.support);
                let supports: InlineVec<_> = components
                    .iter()
                    .map(|component| component.support)
                    .chain(streams.iter().map(|ordered| ordered.stream().support()))
                    .collect();
                let mut keys = Vec::new();
                for &(test, _) in &*full {
                    if let Predicate::Equal(kind, left, right) = test {
                        keys.extend([(kind, left), (kind, right)]);
                    }
                }
                let mut ordered_holders = SmallSet::Empty;
                for ordered in streams
                    .iter()
                    .filter(|factor| factor.stream().is_qualified())
                {
                    for (port, _) in ordered.stream().operations() {
                        let EntryPort::Edge(holder, _) = ordered.descriptor.ports[port.0 as usize]
                        else {
                            continue;
                        };
                        let kind = IdentityKind::Allocation;
                        ordered_holders.insert(holder);
                        if let Some(entry) = marginal.entry(holder)
                            && has_identity_choices(entry, kind)
                        {
                            keys.push((kind, holder));
                        }
                    }
                }
                keys.sort_unstable();
                keys.dedup();
                let choices: Vec<_> = keys
                    .into_iter()
                    .filter_map(|key @ (kind, port)| {
                        let (candidates, complete) =
                            observed_candidates(marginal.entry(port)?, kind);
                        (complete && candidates.len() > 1).then_some((key, candidates))
                    })
                    .collect();
                let mut partial_writes = SmallSet::Empty;
                let named = if choices.iter().any(|&((kind, port), _)| {
                    kind == IdentityKind::Allocation && ordered_holders.as_slice().contains(&port)
                }) {
                    let fresh = streams
                        .iter()
                        .find(|factor| factor.stream().is_qualified())
                        .expect("fresh holder choices require a qualified stream");
                    let descriptor = &fresh.descriptor;
                    let mut add_partial = |holder| {
                        if input.entry(holder).is_some_and(|entry| {
                            entry.allocation_coverage == Some(Coverage::Partial)
                                && !entry.value.values.is_empty()
                        }) {
                            partial_writes.insert(holder);
                        }
                    };
                    for &holder in ordered_holders.as_slice() {
                        add_partial(holder);
                    }
                    // Observe certified siblings in this group without adding identity choices.
                    for edge in descriptor
                        .snapshot_cells
                        .iter()
                        .filter_map(|&(owner, edge)| supports.contains(&owner).then_some(edge))
                        .chain(
                            streams
                                .iter()
                                .filter(|factor| {
                                    std::sync::Arc::ptr_eq(descriptor, &factor.descriptor)
                                })
                                .filter_map(|factor| factor.stream().scalar_ports())
                                .flatten()
                                .copied(),
                        )
                    {
                        if let EntryPort::Edge(holder, _) = descriptor.ports[edge.0 as usize] {
                            add_partial(holder);
                        }
                    }
                    Some(NamedWritePredecessors {
                        splitters: ordered_holders.as_slice(),
                        partial_writes: partial_writes.as_slice(),
                        ports: &descriptor.ports,
                    })
                } else {
                    None
                };
                capture_joint_post(
                    &marginal,
                    &full,
                    &choices,
                    &mut Vec::new(),
                    sparse,
                    named,
                    &mut |presentation, partial| {
                        visit_sparse_product(
                            presentation,
                            &components,
                            sparse,
                            &mut InlineVec::Empty,
                            &mut |presentation, rows| {
                                with_coherent_actuals(
                                    presentation,
                                    |visit| {
                                        for factor in group {
                                            factor.visit_entry_ports(&mut *visit);
                                        }
                                    },
                                    |presentation, conditions| {
                                        let mut posts = components
                                            .iter()
                                            .zip(rows)
                                            .map(|(component, post)| {
                                                capture_row(
                                                    presentation,
                                                    component.support,
                                                    post,
                                                    !sparse
                                                        && (!full.is_empty()
                                                            || component.alternatives.len() > 1),
                                                    fresh_certificate
                                                        .map(|descriptor| (descriptor, partial)),
                                                )
                                            })
                                            .collect::<Result<InlineVec<_>, InfrastructureFailure>>(
                                            )?;
                                        for ordered in streams.iter() {
                                            posts.push(capture_ordered_stream(
                                                presentation,
                                                ordered,
                                                fresh_certificate.is_some_and(|descriptor| {
                                                    std::ptr::eq(
                                                        descriptor,
                                                        ordered.descriptor.as_ref(),
                                                    )
                                                }),
                                                partial,
                                                storage,
                                            )?);
                                        }
                                        visit(conditions, &full, &supports, posts)
                                    },
                                )
                            },
                        )
                    },
                )
            },
        )
    })
}

fn record_sparse_group_row<R: ReplayCondition>(
    classes: &mut Vec<SparseGroupRow<R>>,
    conditions: InlineVec<GuardCondition>,
    supports: impl Iterator<Item = typed::SupportId> + Clone,
    posts: InlineVec<CapturedPost>,
    reach: R,
) {
    if let Some(row) = classes.iter_mut().find(|row| {
        row.conditions == conditions
            && row
                .posts
                .iter()
                .map(|(support, post)| (*support, post))
                .eq(supports.clone().zip(posts.iter()))
    }) {
        row.reach = row.reach.unite(reach);
    } else {
        classes.push(SparseGroupRow {
            conditions,
            posts: supports.zip(posts).collect(),
            reach,
        });
    }
}

struct SparseGroupRow<R> {
    conditions: InlineVec<GuardCondition>,
    posts: Vec<(typed::SupportId, CapturedPost)>,
    reach: R,
}

#[cfg(test)]
thread_local! {
    // Coalesced table rows and fully assembled tuples for the current stream.
    pub(in crate::compiler_frontend::analysis::borrow_checker::transfer::access)
        static SPARSE_TUPLE_STREAM_COUNTS: std::cell::Cell<(usize, usize)> = const {
            std::cell::Cell::new((0, 0))
        };
}

/// A table owns the coalesced rows for one group and its current index.
/// Only the selected tuple is assembled, in the original product order.
fn visit_sparse_group_product<R: ReplayCondition>(
    mut tables: Vec<(usize, Vec<SparseGroupRow<R>>)>,
    entry: R::Entry<'_>,
    visit: &mut impl FnMut(
        InlineVec<GuardCondition>,
        InlineVec<CapturedPost>,
        R,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    #[cfg(test)]
    SPARSE_TUPLE_STREAM_COUNTS.with(|counts| {
        counts.set((tables.iter().map(|(_, rows)| rows.len()).sum(), 0));
    });
    let mut conditions = Vec::new();
    let mut posts = Vec::new();
    loop {
        let last = tables.iter().all(|(index, rows)| *index + 1 == rows.len());
        let mut reach = R::default();
        for (index, rows) in &mut tables {
            // Substituted route incidence puts every shared condition key in one group.
            if last {
                let row = rows.pop().expect("each sparse group has a row");
                conditions.extend(row.conditions);
                posts.extend(row.posts);
                reach = reach.extend(entry, row.reach);
            } else {
                let row = &rows[*index];
                conditions.extend(row.conditions.iter().cloned());
                posts.extend(row.posts.iter().cloned());
                reach = reach.extend(entry, row.reach.clone());
            }
        }
        // Collision weakening and publication see the same support order
        // as a joint typed product.
        posts.sort_unstable_by_key(|&(support, _)| support);
        conditions.sort_unstable_by_key(GuardCondition::key);
        debug_assert!(
            conditions
                .windows(2)
                .all(|pair| pair[0].key() != pair[1].key())
        );
        #[cfg(test)]
        SPARSE_TUPLE_STREAM_COUNTS.with(|counts| {
            let (buffered, assembled) = counts.get();
            counts.set((buffered, assembled + 1));
        });
        visit(
            conditions.drain(..).collect(),
            posts.drain(..).map(|(_, post)| post).collect(),
            reach,
        )?;
        if last {
            return Ok(());
        }
        // The final group changes fastest, as in the typed product.
        for (index, rows) in tables.iter_mut().rev() {
            *index += 1;
            if *index < rows.len() {
                break;
            }
            *index = 0;
        }
    }
}

fn visit_captured_sparse_lane<I: MatchInput>(
    input: &I,
    lane: &typed::lane::Lane,
    basis: &[typed::guard::Predicate],
    active: &[typed::guard::Predicate],
    selection: Option<&[typed::SupportId]>,
    visit: &mut impl FnMut(
        &GuardPresentation<'_, I>,
        &[typed::guard::Literal],
        &[typed::guard::Literal],
        &[&typed::lane::Component],
        InlineVec<CapturedPost>,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    visit_sparse_lane(
        input,
        lane,
        basis,
        active,
        selection,
        &mut |presentation, path, lane_path, components, rows| {
            let posts = capture_sparse_posts(presentation, rows.iter().copied())?;
            visit(presentation, path, lane_path, components, posts)
        },
    )
}

fn visit_sparse_lane<I: MatchInput>(
    input: &I,
    lane: &typed::lane::Lane,
    basis: &[typed::guard::Predicate],
    active: &[typed::guard::Predicate],
    selection: Option<&[typed::SupportId]>,
    visit: &mut impl FnMut(
        &GuardPresentation<'_, I>,
        &[typed::guard::Literal],
        &[typed::guard::Literal],
        &[&typed::lane::Component],
        &[&typed::Post],
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    if active.is_empty()
        && let typed::lane::Lane::Returning(product) = lane
    {
        let presentation = GuardPresentation {
            input,
            entries: FxHashMap::default(),
        };
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(FrontendCounter::BorrowMatcherProductVisits, 1);
        let components: InlineVec<_> = selected_components(product, selection).collect();
        return visit_sparse_product(
            &presentation,
            &components,
            true,
            &mut InlineVec::Empty,
            &mut |presentation, rows| visit(presentation, &[], &[], &components, rows),
        );
    }
    // Only the finite identity domains can change physical capture. Unproved
    // roles lack a role-tagged route, and unproved permission or derivation
    // cannot authorise new storage. Keep those predicates symbolic for reach.
    let empty = GuardPresentation {
        input,
        entries: FxHashMap::default(),
    };
    visit_sparse_assignments(&empty, active, &mut Vec::new(), &mut |path, marginal| {
        let choices: Vec<_> = identity_ports(path.iter().map(|&(predicate, _)| predicate))
            .into_iter()
            .filter_map(|key @ (kind, port)| {
                let (candidates, complete) = observed_candidates(marginal.entry(port)?, kind);
                (complete && candidates.len() > 1).then_some((key, candidates))
            })
            .collect();
        capture_joint_post(
            marginal,
            path,
            &choices,
            &mut Vec::new(),
            true,
            None,
            &mut |presentation, _| {
                let Some(facts) = input.congruence().close(path) else {
                    return Ok(());
                };
                lane.visit_compatible(
                    input.congruence(),
                    |predicate| {
                        #[cfg(feature = "benchmark_counters")]
                        add_frontend_counter(FrontendCounter::BorrowMatcherGuardTests, 1);
                        if let Some(truth) = facts.meaning(predicate) {
                            return Ok(Some(truth));
                        }
                        let observed = observe_typed_guard(presentation, predicate)?;
                        if observed.is_none() && !basis.contains(&predicate) {
                            return Err(allocation_error(
                                "typed sparse decision is not in the presentation basis",
                            ));
                        }
                        Ok(observed)
                    },
                    |lane_path, product| {
                        if !lane_path.is_empty() {
                            let residual: InlineVec<_> = lane_path
                                .iter()
                                .copied()
                                .filter(|&(test, _)| facts.meaning(test).is_none())
                                .collect();
                            if !residual.is_empty()
                                && input
                                    .congruence()
                                    .close(
                                        &path
                                            .iter()
                                            .chain(&*residual)
                                            .copied()
                                            .collect::<InlineVec<_>>(),
                                    )
                                    .is_none()
                            {
                                return Ok(());
                            }
                            // Symbolic predicates cannot grant an unobserved route or
                            // authority. Check residual joint feasibility without
                            // turning those predicates into concrete captures.
                            let equalities: InlineVec<_> = residual
                                .iter()
                                .copied()
                                .filter(|&(test, _)| {
                                    matches!(test, typed::guard::Predicate::Equal(..))
                                })
                                .collect();
                            if equalities.len() > 1
                                && guard_presentation(presentation, &equalities, &[], true)?
                                    .is_none()
                            {
                                return Ok(());
                            }
                        }
                        #[cfg(feature = "benchmark_counters")]
                        add_frontend_counter(FrontendCounter::BorrowMatcherProductVisits, 1);
                        let components: InlineVec<_> =
                            selected_components(product, selection).collect();
                        visit_sparse_product(
                            presentation,
                            &components,
                            true,
                            &mut InlineVec::Empty,
                            &mut |presentation, rows| {
                                visit(presentation, path, lane_path, &components, rows)
                            },
                        )
                    },
                )
            },
        )
    })
}

fn visit_sparse_assignments<'a, I: MatchInput>(
    marginal: &GuardPresentation<'a, I>,
    mut basis: &[typed::guard::Predicate],
    path: &mut Vec<typed::guard::Literal>,
    visit: &mut impl FnMut(
        &[typed::guard::Literal],
        &GuardPresentation<'a, I>,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    let start = path.len();
    while let Some((&predicate, rest)) = basis.split_first() {
        basis = rest;
        let known = observe_typed_guard(marginal, predicate)?;
        if let Some(truth) = marginal
            .congruence()
            .close(path)
            .and_then(|facts| facts.meaning(predicate))
        {
            if known.is_some_and(|known| known != truth) {
                path.truncate(start);
                return Ok(());
            }
            continue;
        }
        if known.is_some() {
            continue;
        }
        for truth in [false, true] {
            path.push((predicate, truth));
            if let Some(refined) = guard_presentation(marginal.input, path, &[], true)? {
                visit_sparse_assignments(&refined, basis, path, visit)?;
            }
            path.pop();
        }
        path.truncate(start);
        return Ok(());
    }
    visit(path, marginal)?;
    path.truncate(start);
    Ok(())
}

fn visit_sparse_product<'rows, I: MatchInput>(
    input: &GuardPresentation<'_, I>,
    components: &[&'rows typed::lane::Component],
    split_transport: bool,
    rows: &mut InlineVec<&'rows typed::Post>,
    visit: &mut impl FnMut(
        &GuardPresentation<'_, I>,
        &[&typed::Post],
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    if let Some((component, rest)) = components.split_first() {
        for post in &component.alternatives {
            rows.push(post);
            visit_sparse_product(input, rest, split_transport, rows, visit)?;
            rows.pop();
        }
        return Ok(());
    }
    if !split_transport {
        return visit(input, rows);
    }
    // A value transported to several outputs is one observation, not a
    // separate choice at each result, replacement or family edit.
    let mut ports = InlineVec::Empty;
    for post in rows.iter() {
        let values = post
            .results
            .iter()
            .map(|(_, value)| value)
            .chain(post.cells.iter().flat_map(|(_, edit)| match edit {
                typed::CellPost::Replace(values) | typed::CellPost::WeakJoin(values) => {
                    values.iter().flatten()
                }
            }))
            .chain(post.families.iter().flat_map(|(_, edit)| match edit {
                typed::FamilyPost::Extend(members) | typed::FamilyPost::ReplaceAll(members) => {
                    members.iter().map(|(value, _)| value)
                }
            }));
        for value in values {
            use typed::{ObjectRef, ScalarSource, ValueSource};
            let (port, kind) = match value.source {
                ValueSource::Allocation(ObjectRef::Entry(port)) => {
                    (port, TransportKind::Allocation)
                }
                ValueSource::Scalar(ScalarSource::EntryValue(port)) => {
                    (port, TransportKind::Scalar)
                }
                _ => continue,
            };
            if !ports.contains(&(port, kind))
                && input.entry(port).is_some_and(|entry| match kind {
                    TransportKind::Allocation => {
                        has_identity_choices(entry, typed::guard::IdentityKind::Allocation)
                            && entry
                                .value
                                .alternatives
                                .iter()
                                .all(|alt| matches!(alt.kind, PayloadKind::Allocation(_)))
                    }
                    TransportKind::Scalar => {
                        entry.value.alternatives.len() > 1
                            && entry
                                .address
                                .as_ref()
                                .is_none_or(|address| address.may_coverage() == Coverage::Complete)
                            && entry.value.alternatives.iter().all(|alt| {
                                alt.kind.is_scalar()
                                    && alt.deps.iter().all(|dep| match dep {
                                        ReceiverDependency::Lookup { coverage, .. }
                                        | ReceiverDependency::Graph { coverage, .. } => {
                                            *coverage == Coverage::Complete
                                        }
                                        ReceiverDependency::Selection(_)
                                        | ReceiverDependency::SelectionUnknown => true,
                                    })
                            })
                    }
                })
            {
                ports.push((port, kind));
            }
        }
    }
    let width = ports.iter().fold(1usize, |width, &(port, kind)| {
        let choices = input.entry(port).map_or(1, |entry| match kind {
            TransportKind::Allocation => entry.value.values.len(),
            TransportKind::Scalar => entry.value.alternatives.len(),
        });
        width.saturating_mul(choices)
    });
    if ports.is_empty() || width > MAX_JOINT_PRESENTATIONS {
        visit(input, rows)
    } else {
        visit_sparse_values(input, &ports, &mut InlineVec::Empty, &mut |presentation| {
            visit(presentation, rows)
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TransportKind {
    Allocation,
    Scalar,
}

#[derive(Clone, Copy)]
enum TransportChoice {
    Allocation(AllocId),
    Scalar(usize),
}

fn visit_sparse_values<I: MatchInput>(
    input: &GuardPresentation<'_, I>,
    ports: &[(typed::PortId, TransportKind)],
    chosen: &mut InlineVec<(typed::PortId, TransportChoice)>,
    visit: &mut impl FnMut(&GuardPresentation<'_, I>) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    let Some((&(port, kind), rest)) = ports.split_first() else {
        let mut entries = input.entries.clone();
        for &(port, choice) in chosen.iter() {
            let entry = entries
                .entry(port)
                .or_insert_with(|| input.entry(port).unwrap().clone());
            match choice {
                TransportChoice::Allocation(id) => {
                    entry.value.values.retain(|value| value.id == id);
                    entry.value.alternatives.retain(
                        |alt| matches!(alt.kind, PayloadKind::Allocation(value) if value.id == id),
                    );
                    // A view may still stand for multiple pre-choice allocations.
                    entry.value.views.retain(|&view| view == id);
                }
                TransportChoice::Scalar(index) => {
                    let alternative = entry.value.alternatives.swap_remove(index);
                    entry.value.alternatives.clear();
                    entry.value.alternatives.push(alternative);
                }
            }
        }
        return visit(&GuardPresentation {
            input: input.input,
            entries,
        });
    };
    let entry = required(input.entry(port))?;
    if kind == TransportKind::Scalar {
        for index in 0..entry.value.alternatives.len() {
            chosen.push((port, TransportChoice::Scalar(index)));
            visit_sparse_values(input, rest, chosen, visit)?;
            chosen.pop();
        }
        return Ok(());
    }
    let shared = chosen.iter().find_map(|&(prior, choice)| {
        let id = match choice {
            TransportChoice::Allocation(id) => id,
            TransportChoice::Scalar(_) => return None,
        };
        let prior = input.entry(prior)?;
        let cell = entry.address.as_ref().and_then(AddressSet::definite);
        let same_cell = cell.is_some() && prior.address.as_ref().and_then(AddressSet::definite) == cell;
        if !same_cell
            && !matches!(entry.value.views.as_slice(), [view] if prior.value.views.as_slice() == [*view])
        {
            return None;
        }
        Some(id)
    });
    let mut previous = None;
    for value in &entry.value.values {
        if previous == Some(value.id) || shared.is_some_and(|id| value.id != id) {
            continue;
        }
        previous = Some(value.id);
        chosen.push((port, TransportChoice::Allocation(value.id)));
        visit_sparse_values(input, rest, chosen, visit)?;
        chosen.pop();
    }
    Ok(())
}

fn capture_sparse_posts<'post>(
    input: &impl MatchInput,
    rows: impl IntoIterator<Item = &'post typed::Post>,
) -> Result<InlineVec<CapturedPost>, InfrastructureFailure> {
    let mut tuple = InlineVec::Empty;
    for post in rows {
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(FrontendCounter::BorrowCapturePostVisits, 1);
        tuple.push(capture_typed_post(input, post)?);
    }
    Ok(tuple)
}
