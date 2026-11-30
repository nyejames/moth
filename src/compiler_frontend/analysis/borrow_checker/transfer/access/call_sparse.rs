//! Fixed caller presentations and streamed exact sparse call tuples.

#[cfg(test)]
mod tests;

use super::super::call_publication::{
    CapturedCallBatch, CapturedDestination, CapturedPost, apply_captured_call_batch_from,
    weaken_product_collisions,
};
use super::super::facts::Demand;
use super::super::{
    BorrowTransferContext, InlineVec, OperationView, ReplayCondition, ReplayEntry, ReplayReach,
};
use super::CallTransferContext;
use super::call_capture::{
    CallMatchSite, CallSite, EntryCapture, MatchedAuthority, with_call_match,
};
use super::call_match::{
    GuardCondition, GuardPresentation, MatchInput, capture_joint_post, capture_typed_post,
    guard_presentation, has_identity_choices, has_sparse_identity_choices, observe_typed_guard,
    observed_candidates, project_call_reach, project_matched_path, project_matching_reach,
    relevant_caller_groups, required, returns_in_presentation, selected_components,
};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::AllocId;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::AddressSet;
use crate::compiler_frontend::analysis::borrow_checker::state::layout::OrderKey;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, Coverage, ValueKind as PayloadKind,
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
use std::sync::Arc;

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
    declaration: Option<Arc<typed::declaration::AllocationDeclaration>>,
}

pub(super) fn prepare_sparse_actuals(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    entries: InlineVec<EntryCapture>,
    parameters: InlineVec<TypeId>,
    facts: &typed::TypedCallAllocationFacts,
    declaration: Option<&Arc<typed::declaration::AllocationDeclaration>>,
) -> Rc<SparseActuals> {
    let projection = input.projected_call.zip(input.call_components);
    let success = projection.map_or(&facts.success, |(projected, _)| &projected.success);
    let unguarded = |lane: &typed::lane::Lane| {
        matches!(
            lane,
            typed::lane::Lane::Bottom | typed::lane::Lane::Returning(_)
        )
    };
    let basis = (!(unguarded(success) && unguarded(&facts.error))
        || entries.len() >= 2 && entries.iter().any(has_sparse_identity_choices))
    .then(|| {
        // The context borrows one immutable set of installed summaries. Its site
        // key names a fixed declaration and port table, not a delivered lane.
        let selected = projection.map_or(InlineVec::Empty, |(_, supports)| {
            supports.iter().copied().collect()
        });
        let site = ((input.block_id, input.current_order), selected);
        let mut bases = input.context.typed_call_cache.bases.borrow_mut();
        Rc::clone(bases.entry(site).or_insert_with(|| {
            presentation_basis(&facts.ports, &entries, |port| {
                projection.is_none_or(|(projected, supports)| {
                    projected
                        .ports
                        .get(port)
                        .is_some_and(|owner| supports.contains(owner))
                })
            })
            .into()
        }))
    });
    Rc::new(SparseActuals {
        entries,
        parameters,
        basis,
        congruence: typed::guard::ProjectionCongruence::new(&facts.ports),
        declaration: declaration.cloned(),
        selection: if input.stats.schedule_only {
            Some(Box::new([]))
        } else {
            input.call_components.map(Into::into)
        },
    })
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
    let order = site.order;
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
        actuals
            .declaration
            .as_deref()
            .map(|declaration| MatchedAuthority {
                declaration,
                error: call.error,
                replay: R::projection(entry).map(|replay| (replay, order)),
            }),
        |matched| {
            visit_sparse_tuples::<R>(
                matched,
                &call.lane,
                actuals.basis.as_deref().unwrap_or_default(),
                selection,
                entry,
                |conditions, posts, reach| {
                    visit(SparseTuple {
                        posts,
                        conditions,
                        reach,
                    })
                },
            )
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
    let active: InlineVec<_> = basis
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
        &ReplayReach::Any,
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
    let groups = relevant_caller_groups(input, lane, selection, |group| {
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
            omitted.event_reach(),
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
            if let Some(replay) = R::projection(entry)
                && let Some(authority) = input.boundary_authority()
            {
                return visit_authored_sparse_groups::<R>(
                    input,
                    &groups,
                    basis,
                    selection,
                    entry,
                    AuthoredGroupReach {
                        replay,
                        authority,
                        omitted: omitted.event_reach(),
                    },
                    &mut visit,
                );
            }
            let mut tables = Vec::with_capacity(groups.len());
            for group in groups {
                let mut classes: Vec<SparseGroupRow<R>> = Vec::new();
                visit_captured_sparse_lane(
                    input,
                    &group,
                    basis,
                    &[],
                    selection,
                    omitted.event_reach(),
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

struct AuthoredGroupReach<'a> {
    replay: &'a ReplayEntry<'a>,
    authority: MatchedAuthority<'a>,
    omitted: &'a ReplayReach,
}

fn visit_authored_sparse_groups<R: ReplayCondition>(
    input: &impl MatchInput,
    groups: &[Cow<'_, typed::lane::Lane>],
    basis: &[typed::guard::Predicate],
    selection: Option<&[typed::SupportId]>,
    entry: R::Entry<'_>,
    AuthoredGroupReach {
        replay,
        authority,
        omitted,
    }: AuthoredGroupReach<'_>,
    visit: &mut impl FnMut(
        InlineVec<GuardCondition>,
        InlineVec<CapturedPost>,
        R,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    struct PendingRow<'a, I> {
        conditions: InlineVec<GuardCondition>,
        presentation: GuardPresentation<'a, I>,
        path: InlineVec<typed::guard::Literal>,
        posts: InlineVec<(typed::SupportId, typed::Post)>,
        reach: ReplayReach,
    }

    let mut pending = Vec::with_capacity(groups.len());
    for group in groups {
        let mut rows = Vec::new();
        let mut reach = ReplayReach::Condition(typed::lane::Lane::Bottom);
        visit_sparse_lane(
            input,
            group,
            basis,
            &[],
            selection,
            &mut |presentation, path, lane_path, components, posts| {
                let Some(conditions) = presentation.exact_conditions() else {
                    return Ok(());
                };
                let path: InlineVec<_> = path.iter().chain(lane_path).copied().collect();
                let local = project_matched_path(input, replay, path.iter().copied())?;
                if reach != ReplayReach::Any && reach != local {
                    reach = reach.union(local.clone());
                }
                rows.push(PendingRow {
                    conditions,
                    presentation: GuardPresentation {
                        input,
                        entries: presentation.entries.clone(),
                    },
                    path,
                    posts: components
                        .iter()
                        .zip(posts)
                        .map(|(component, &post)| (component.support, post.clone()))
                        .collect(),
                    reach: local,
                });
                Ok(())
            },
        )?;
        if rows.is_empty() {
            return Ok(());
        }
        pending.push((rows, reach));
    }

    // A whole boundary component is local to one group, but the possible
    // delivery of each of its rows is constrained by every other group.
    // Conjoin the peers' unions, not a product of their individual paths.
    let mut prefixes = Vec::with_capacity(pending.len());
    let mut prefix = omitted.clone();
    for (_, reach) in &pending {
        let next = prefix.append_reach(reach.clone());
        prefixes.push(prefix);
        prefix = next;
    }
    let mut suffix = ReplayReach::Any;
    for ((rows, reach), prefix) in pending.iter().zip(prefixes).rev() {
        let peers = prefix.append_reach(suffix.clone());
        for row in rows {
            let selected: InlineVec<_> = row.posts.iter().map(|(id, post)| (*id, post)).collect();
            authorize_sparse_tuple(&row.presentation, authority, &selected, &row.path, &peers)?;
        }
        suffix = reach.append_reach(suffix);
    }

    // Lower only after admission, then keep the same physical coalescing
    // and streamed product as the plain replay.
    let mut tables = Vec::with_capacity(pending.len());
    for (rows, _) in pending {
        let mut classes = Vec::new();
        for row in rows {
            let posts = capture_sparse_posts(
                &row.presentation,
                row.posts.iter().map(|(_, post)| post),
                Some(authority),
            )?;
            record_sparse_group_row(
                &mut classes,
                row.conditions,
                row.posts.iter().map(|(support, _)| *support),
                posts,
                R::from_projected(row.reach),
            );
        }
        tables.push((0, classes));
    }
    visit_sparse_group_product::<R>(tables, entry, visit)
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
    omitted_reach: &ReplayReach,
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
            let authority = presentation.boundary_authority();
            if let Some(authority) = authority {
                let literals: InlineVec<_> = path.iter().chain(lane_path).copied().collect();
                let selected: InlineVec<_> = components
                    .iter()
                    .map(|component| component.support)
                    .zip(rows.iter().copied())
                    .collect();
                authorize_sparse_tuple(
                    presentation,
                    authority,
                    &selected,
                    &literals,
                    omitted_reach,
                )?;
            }
            let posts = capture_sparse_posts(presentation, rows.iter().copied(), authority)?;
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
        let mut keys = Vec::new();
        for &(predicate, _) in path {
            if let typed::guard::Predicate::Equal(kind, left, right) = predicate {
                keys.extend([(kind, left), (kind, right)]);
            }
        }
        keys.sort_unstable();
        keys.dedup();
        let choices: Vec<_> = keys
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
            &mut |presentation| {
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
    rows: &mut InlineVec<&'rows typed::Post>,
    visit: &mut impl FnMut(
        &GuardPresentation<'_, I>,
        &[&typed::Post],
    ) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    if let Some((component, rest)) = components.split_first() {
        for post in &component.alternatives {
            rows.push(post);
            visit_sparse_product(input, rest, rows, visit)?;
            rows.pop();
        }
        return Ok(());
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
                        has_viewed_transport_choices(entry)
                            || has_identity_choices(entry, typed::guard::IdentityKind::Allocation)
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
                                    && alt
                                        .deps
                                        .iter()
                                        .all(|dep| dep.coverage == Coverage::Complete)
                            })
                    }
                })
            {
                ports.push((port, kind));
            }
        }
    }
    if ports.is_empty() {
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

fn has_viewed_transport_choices(entry: &EntryCapture) -> bool {
    let rows = entry.value.occurrences();
    rows.len() > 1
        && entry.allocation_coverage == Some(Coverage::Complete)
        && rows
            .iter()
            .all(|row| matches!(row.value.kind, PayloadKind::Allocation(_)))
}

#[derive(Clone, Copy)]
enum TransportChoice {
    Allocation(AllocId),
    Viewed(usize, AllocId),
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
                    entry.value.retain_occurrences(|row| {
                        matches!(row.value.kind, PayloadKind::Allocation(value) if value.id == id)
                    });
                }
                TransportChoice::Viewed(index, id) => {
                    let row = entry.value.select_occurrence(index);
                    let PayloadKind::Allocation(stored) = row.value.kind else {
                        unreachable!("viewed transports are allocations");
                    };
                    let view = row.view;
                    entry.value.values.clear();
                    entry.value.values.push(stored);
                    entry.value.alternatives.retain(
                        |alt| matches!(alt.kind, PayloadKind::Allocation(value) if value.id == id),
                    );
                    entry.value.views.clear();
                    entry.value.views.extend(view);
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
            TransportChoice::Allocation(id) | TransportChoice::Viewed(_, id) => id,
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
        let (mut same_row, mut same_read) = (None, None);
        if let TransportChoice::Viewed(index, _) = choice {
            let prior_rows = prior.value.occurrences();
            let rows = entry.value.occurrences();
            if same_cell && let Some(read) = prior_rows[index].read_from
                && Some(read.0) == cell && rows.iter().any(|row| row.read_from == Some(read))
            {
                same_read = Some(read);
            } else if rows.len() == prior_rows.len()
                && rows.iter().zip(prior_rows).all(|(row, prior)| row.same_route(prior))
            {
                same_row = Some(index);
            }
        }
        Some((id, same_row, same_read))
    });
    if has_viewed_transport_choices(entry) {
        for (index, row) in entry.value.occurrences().iter().enumerate() {
            let PayloadKind::Allocation(value) = row.value.kind else {
                unreachable!()
            };
            if shared.is_some_and(|(id, source, read)| {
                value.id != id
                    || source.is_some_and(|source| index != source)
                    || read.is_some_and(|read| row.read_from != Some(read))
            }) {
                continue;
            }
            chosen.push((port, TransportChoice::Viewed(index, value.id)));
            visit_sparse_values(input, rest, chosen, visit)?;
            chosen.pop();
        }
        return Ok(());
    }
    let mut previous = None;
    for value in &entry.value.values {
        if previous == Some(value.id) || shared.is_some_and(|(id, ..)| value.id != id) {
            continue;
        }
        previous = Some(value.id);
        chosen.push((port, TransportChoice::Allocation(value.id)));
        visit_sparse_values(input, rest, chosen, visit)?;
        chosen.pop();
    }
    Ok(())
}

fn authorize_sparse_tuple(
    input: &impl MatchInput,
    authority: MatchedAuthority<'_>,
    selected: &[(typed::SupportId, &typed::Post)],
    literals: &[typed::guard::Literal],
    peer_reach: &ReplayReach,
) -> Result<(), InfrastructureFailure> {
    let facts = input
        .congruence()
        .close(literals)
        .ok_or_else(|| allocation_error("inconsistent authored sparse presentation"))?;
    // The exact delivered posts are the only footprint. Match them
    // together before lowering anything that can lose its outward route.
    let replay = authority.replay.map(|(replay, _)| replay);
    let mut projected: InlineVec<(_, ReplayReach)> = InlineVec::Empty;
    let mut error = None;
    if !authority.declaration.visit_matched_witnesses(
        authority.error,
        selected,
        &facts,
        |component, witness| {
            let Some(replay) = replay.filter(|_| error.is_none()) else {
                return;
            };
            let owner = component.supports[0];
            if projected
                .last()
                .is_some_and(|(key, coverage)| *key == owner && *coverage == ReplayReach::Any)
            {
                return;
            }
            let witness = match project_call_reach(input, replay, &witness.condition, true) {
                Ok(witness) => witness,
                Err(failure) => {
                    error = Some(failure);
                    return;
                }
            };
            // The matcher visits each component's witnesses contiguously.
            if let Some((key, coverage)) = projected.last_mut()
                && *key == owner
            {
                *coverage = coverage.union(witness);
            } else {
                projected.push((owner, witness));
            }
        },
    ) {
        return Err(unproved_receipt());
    }
    if let Some(error) = error {
        return Err(error);
    }
    if let Some(replay) = replay {
        let local = project_matched_path(input, replay, literals.iter().copied())?;
        let delivery = peer_reach.append_reach(local);
        for (_, coverage) in projected {
            if !replay.covers_delivery(coverage, &delivery) {
                return Err(unproved_receipt());
            }
        }
    }
    Ok(())
}

fn capture_sparse_posts<'post>(
    input: &impl MatchInput,
    rows: impl IntoIterator<Item = &'post typed::Post>,
    authority: Option<MatchedAuthority<'_>>,
) -> Result<InlineVec<CapturedPost>, InfrastructureFailure> {
    let mut tuple = InlineVec::Empty;
    for post in rows {
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(FrontendCounter::BorrowCapturePostVisits, 1);
        tuple.push(capture_typed_post(input, post, authority)?);
    }
    Ok(tuple)
}

fn unproved_receipt() -> InfrastructureFailure {
    allocation_error("delivered sparse tuple has no compatible declared boundary witness")
}
