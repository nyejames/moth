//! Project and replay predecessor supports, including live call effects.

#[cfg(test)]
#[path = "tests/support.rs"]
pub(super) mod tests;

use super::export::{
    BoundaryExport, BoundaryResult, EntryValueViews, boundary_value_alternatives,
    scalar_boundary_sources, visit_boundary_rows,
};
use super::index::{LinearReplay, SparseFunction};
use super::is_heap;
use super::quotient::relay_identity_prefix;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::{
    BindingSpec, BindingTarget,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::WrapperId;
use crate::compiler_frontend::analysis::borrow_checker::state::layout::{
    OrderKey, UNKNOWN_ORDER_KEY,
};
use crate::compiler_frontend::analysis::borrow_checker::state::roots::RootSet;
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::{
    BoundaryChoice, EntryCapture, boundary_child, boundary_choice, capture_entry_edge,
    capture_local_value_port,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_match::entry_contract_admits;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::layer::capture_boundary_value;
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_semantics::CallReturns;
use crate::compiler_frontend::analysis::borrow_checker::transfer::{
    InlineVec, OperationView, ReplayReach, ScopedValuePorts, SparseBlockView,
    SparsePermissionPrerequisite,
};
use crate::compiler_frontend::analysis::borrow_checker::{
    BorrowCheckError, BorrowChecker, state, transfer,
};
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::hir_datatypes::classify_hir_type;
#[cfg(test)]
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::ids::{BlockId, LocalId};
use crate::compiler_frontend::hir::terminators::HirTerminator;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::frontend_counters::{
    FrontendCounter, add_frontend_counter,
};
#[cfg(feature = "detailed_timers")]
use crate::compiler_frontend::public_call_summary::typed::lane::SnapshotTiming;
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, PortId, SupportId,
    guard::{Guard, GuardFacts, Literal, Predicate, ProjectionCongruence, Role},
    lane::{Component, Lane, OrderedFactor, OrderedStream, Product, SnapshotLane},
};
use crate::compiler_frontend::public_call_summary::{CallField, PublicCallParameterAccess, typed};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

const UNPROJECTABLE_CALL_PREREQUISITE: &str =
    "Executed permission has an unprojectable call prerequisite";

#[cfg(test)]
type SnapshotTerms = [Vec<(Guard, Product)>; 2];
#[cfg(test)]
type SnapshotHook = Option<(
    FunctionId,
    Box<dyn Fn(SupportId, &[EntryPort]) -> Option<SnapshotTerms>>,
)>;
#[cfg(test)]
type QuotientProbe = Option<(bool, Vec<(FunctionId, bool)>)>;

#[cfg(test)]
thread_local! {
    static SNAPSHOT_TERMS: RefCell<SnapshotHook> = const { RefCell::new(None) };
    static SNAPSHOT_QUOTIENT: RefCell<QuotientProbe> = const { RefCell::new(None) };
}

#[cfg(feature = "detailed_timers")]
fn snapshot_timing(timing: transfer::BorrowTiming) -> SnapshotTiming {
    use crate::timing::TimingMetric::*;
    let (singleton, insertion, sharing) = match timing.owner {
        transfer::BorrowTimingOwner::BaseConverge => (
            FrontendBorrowSnapshotSingleton,
            FrontendBorrowSnapshotInsertion,
            FrontendBorrowSnapshotSharing,
        ),
        transfer::BorrowTimingOwner::GeneratedRecheck => (
            FrontendGeneratedBorrowSnapshotSingleton,
            FrontendGeneratedBorrowSnapshotInsertion,
            FrontendGeneratedBorrowSnapshotSharing,
        ),
    };
    SnapshotTiming {
        context: timing.context,
        singleton,
        insertion,
        sharing,
    }
}

/// Replace only the guarded term stream for one provider/support in tests.
/// Projection, exit traversal and validation still use the real HIR schema.
#[cfg(test)]
pub(crate) fn with_snapshot_terms_for_test<T>(
    function: FunctionId,
    terms: impl Fn(SupportId, &[EntryPort]) -> Option<SnapshotTerms> + 'static,
    run: impl FnOnce() -> T,
) -> T {
    struct Reset(SnapshotHook);
    impl Drop for Reset {
        fn drop(&mut self) {
            SNAPSHOT_TERMS.replace(self.0.take());
        }
    }
    let _reset = Reset(SNAPSHOT_TERMS.replace(Some((function, Box::new(terms)))));
    run()
}

#[cfg(test)]
pub(crate) fn snapshot_quotient_for_test<T>(
    force_full: bool,
    run: impl FnOnce() -> T,
) -> (T, Vec<(FunctionId, bool)>) {
    struct Reset(QuotientProbe);
    impl Drop for Reset {
        fn drop(&mut self) {
            SNAPSHOT_QUOTIENT.replace(self.0.take());
        }
    }
    let _reset = Reset(SNAPSHOT_QUOTIENT.replace(Some((force_full, Vec::new()))));
    let value = run();
    (value, SNAPSHOT_QUOTIENT.take().unwrap().1)
}

#[derive(Default)]
struct LinearEvents {
    retained: BTreeMap<typed::lane::Lane, BTreeSet<usize>>,
    permissions: BTreeMap<SparsePermissionPrerequisite, BTreeSet<typed::PermissionRequirement>>,
    returning_conditions: BTreeMap<typed::lane::Lane, ReplayReach>,
    after_call: Option<ReplayReach>,
}

#[derive(Default)]
struct LinearTrace(BTreeMap<(OrderKey, SupportId), LinearEvents>);

impl LinearTrace {
    fn finish(
        self,
        checker: &BorrowChecker<'_>,
        ports: &[EntryPort],
        congruence: &ProjectionCongruence,
        retained: &mut BTreeSet<usize>,
        permissions: &mut BTreeSet<typed::PermissionRequirement>,
    ) -> Result<(), BorrowCheckError> {
        let mut prefix = ReplayReach::Any;
        let mut events = self.0.into_iter().peekable();
        while let Some(&((order, _), _)) = events.peek() {
            let mut calls = InlineVec::Empty;
            let mut permissions_at_site = InlineVec::Empty;
            let mut conditions = BTreeMap::new();
            while let Some(((_, _), effects)) = events.next_if(|((site, _), _)| *site == order) {
                for (condition, roots) in effects.retained {
                    let possible = if let Some(prefix) = prefix.possible_lane() {
                        prefix.append_reach(condition)
                    } else {
                        condition
                    };
                    if possible.has_compatible_reach(ports, congruence) {
                        retained.extend(roots);
                    }
                }
                for permissions in effects.permissions {
                    permissions_at_site.push(permissions);
                }
                if let Some(after) = effects.after_call {
                    calls.push(after);
                }
                for (source, caller) in effects.returning_conditions {
                    let current = conditions
                        .entry(source)
                        .or_insert(ReplayReach::Condition(typed::lane::Lane::Bottom));
                    *current = current.union(caller);
                }
            }
            for (prerequisite, requirements) in permissions_at_site {
                let mut inherited = prefix.clone();
                let mut missing = false;
                if let Some(foreign) = prerequisite.foreign {
                    foreign.visit_factors(|factor| {
                        if let Some(caller) = conditions.get(factor) {
                            inherited = inherited.append_reach(caller.clone());
                        } else {
                            missing = true;
                        }
                    });
                }
                let inherited = inherited.append_reach(prerequisite.local);
                for mut requirement in requirements {
                    let seeded = (!requirement.guard.literals().is_empty()).then(|| {
                        typed::lane::Lane::guarded(requirement.guard.clone(), Default::default())
                    });
                    let live = match inherited.permission_prefix(ports, congruence, seeded.as_ref())
                    {
                        Ok(None) => continue,
                        live => live,
                    };
                    if missing {
                        return Err(checker.diagnostics.internal_error(
                            "Projected call permission did not replay its prerequisite",
                        ));
                    }
                    let Ok(Some(live)) = live else {
                        return Err(checker
                            .diagnostics
                            .internal_error(UNPROJECTABLE_CALL_PREREQUISITE));
                    };
                    requirement.prefix = (live.structural_reach() != Some(true)).then_some(live);
                    permissions.insert(requirement);
                }
            }
            // All projections of one dispatch execute before any of its
            // returning conditions gates the following statement.
            // A component's later returning class already implies its earlier
            // classes. Keeping the prefix shared also retains every other
            // returning component without materialising their paths.
            for after in calls {
                if after.impossible() {
                    return Ok(());
                }
                prefix = prefix.append_reach(after);
            }
        }
        Ok(())
    }
}

fn for_each_leaf_with<T: Clone>(guards: &[Guard], value: T, mut emit: impl FnMut(&Guard, T)) {
    let (last, earlier) = guards.split_last().expect("one or more feasible leaves");
    for guard in earlier {
        emit(guard, value.clone());
    }
    emit(last, value);
}

fn emit_permission_guards(
    requirements: &mut BTreeSet<typed::PermissionRequirement>,
    targets: BTreeSet<typed::PermissionTarget>,
    guards: &[Guard],
    prefix: Option<Lane>,
) {
    let (last, earlier) = guards.split_last().expect("one or more feasible leaves");
    for target in targets {
        requirements.extend(earlier.iter().map(|guard| typed::PermissionRequirement {
            target: target.clone(),
            guard: guard.clone(),
            prefix: prefix.clone(),
        }));
        requirements.insert(typed::PermissionRequirement {
            target,
            guard: last.clone(),
            prefix: prefix.clone(),
        });
    }
}

/// Drop every test whose outcomes all ask for the same access.
///
/// WHY: each entry arrangement is replayed apart, so a write that never depended on one would
///      otherwise be checked once per arrangement by every caller.
fn merge_permission_guards(
    mut requirements: BTreeSet<typed::PermissionRequirement>,
) -> Vec<typed::PermissionRequirement> {
    let mut pending: Vec<_> = requirements
        .iter()
        .filter(|requirement| !requirement.guard.literals().is_empty())
        .cloned()
        .collect();
    while let Some(requirement) = pending.pop() {
        if !requirements.contains(&requirement) {
            continue;
        }
        let with = |guard| typed::PermissionRequirement {
            target: requirement.target.clone(),
            guard,
            prefix: requirement.prefix.clone(),
        };
        for index in 0..requirement.guard.literals().len() {
            let (merged, siblings) = requirement.guard.without_test(index);
            let siblings: InlineVec<_> = siblings.map(with).collect();
            if siblings
                .iter()
                .all(|sibling| requirements.contains(sibling))
            {
                for sibling in siblings.iter() {
                    requirements.remove(sibling);
                }
                requirements.remove(&requirement);
                let merged = with(merged);
                requirements.insert(merged.clone());
                pending.push(merged);
                break;
            }
        }
    }
    requirements.into_iter().collect()
}

fn predicate_port(predicate: Predicate) -> PortId {
    match predicate {
        Predicate::Equal(_, port, _)
        | Predicate::Role(port, _)
        | Predicate::Writable(port)
        | Predicate::DerivedFrom(port, _) => port,
    }
}

fn unique_coordinate<K: std::hash::Hash + Eq>(
    coordinates: &mut FxHashMap<K, Option<PortId>>,
    key: K,
    port: PortId,
) {
    coordinates
        .entry(key)
        .and_modify(|existing| {
            if *existing != Some(port) {
                *existing = None;
            }
        })
        .or_insert(Some(port));
}

pub(in crate::compiler_frontend::analysis::borrow_checker) struct ProjectedSupport<'a> {
    function: &'a SparseFunction,
    pub(super) support: SupportId,
    barriers: BTreeSet<usize>,
    visibility: FxHashMap<BlockId, RootSet>,
    last_use: Vec<usize>,
    replay_retirements: Vec<usize>,
    entry_roots: Option<RootSet>,
    #[cfg(test)]
    compress: bool,
    local_ids: Vec<LocalId>,
    pub(super) local_indices: FxHashMap<LocalId, usize>,
    pub(super) mutable: Vec<bool>,
    heap: Vec<bool>,
    first_write: Vec<i32>,
}

struct EntryProjection<'a> {
    layout: ProjectedSupport<'a>,
    alias_anchors: InlineVec<(usize, usize, Role)>,
}

fn visit_entry_roles<E>(
    remaining: &[(PortId, usize)],
    roles: &mut Vec<(PortId, usize, Role)>,
    visit: &mut impl FnMut(&[(PortId, usize, Role)]) -> Result<(), E>,
) -> Result<(), E> {
    let Some((&(port, parameter), remaining)) = remaining.split_first() else {
        return visit(roles);
    };
    for role in [Role::Slot, Role::WholeAlias, Role::ProjectedAlias] {
        roles.push((port, parameter, role));
        visit_entry_roles(remaining, roles, visit)?;
        roles.pop();
    }
    Ok(())
}

fn visit_entry_identities<E>(
    congruence: &ProjectionCongruence,
    remaining: &[Predicate],
    literals: &mut Vec<Literal>,
    visit: &mut impl FnMut(&mut Vec<Literal>, GuardFacts) -> Result<(), E>,
) -> Result<(), E> {
    let Some(facts) = congruence.close(literals) else {
        return Ok(());
    };
    let Some((&predicate, remaining)) = remaining.split_first() else {
        return visit(literals, facts);
    };
    if facts.meaning(predicate).is_some() {
        return visit_entry_identities(congruence, remaining, literals, visit);
    }
    for truth in [false, true] {
        literals.push((predicate, truth));
        let result = visit_entry_identities(congruence, remaining, literals, visit);
        literals.pop();
        result?;
    }
    Ok(())
}

fn first_completion(
    congruence: &ProjectionCongruence,
    omitted: &[Predicate],
    literals: &mut Vec<Literal>,
) -> GuardFacts {
    let mut first = None;
    let _ = visit_entry_identities(congruence, omitted, literals, &mut |_, facts| {
        first = Some(facts);
        Err(())
    });
    // A class is a feasible prefix of the original binary visitor.
    first.expect("feasible class has an original leaf")
}

/// A mandatory alternative changes only one independently observed component.
/// The baseline already checks all components in their canonical presentation.
pub(in crate::compiler_frontend::analysis::borrow_checker) struct ValidationEntry<'a> {
    pub aliases: &'a [(usize, usize, Role)],
    pub identity: &'a GuardFacts,
    pub equal_alternative: bool,
}

impl SparseFunction {
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn visit_validation_entries(
        &self,
        function: &HirFunction,
        mut visit: impl FnMut(ValidationEntry<'_>) -> Result<(), BorrowCheckError>,
    ) -> Result<(), BorrowCheckError> {
        let mut roles = Vec::new();
        let mut aliases = Vec::new();
        for observation in &*self.validation {
            visit_entry_roles(&observation.wrappers, &mut roles, &mut |roles| {
                aliases.clear();
                let mut literals = Vec::with_capacity(roles.len());
                for &(port, parameter, role) in roles {
                    literals.push((Predicate::Role(port, role), true));
                    if role != Role::Slot {
                        let anchor = self
                            .validation_parameters
                            .binary_search(&parameter)
                            .expect("observed mutable formal has a validation anchor");
                        aliases.push((anchor, parameter, role));
                    }
                }
                visit_entry_identities(
                    &self.congruence,
                    &observation.identities,
                    &mut literals,
                    &mut |_, facts| {
                        let equal_alternative = facts.allocation_members().next().is_some();
                        if equal_alternative && self.entry_sharing(function, &facts).is_none() {
                            return Ok(());
                        }
                        if aliases.is_empty() && !equal_alternative {
                            return Ok(());
                        }
                        visit(ValidationEntry {
                            aliases: &aliases,
                            identity: &facts,
                            equal_alternative,
                        })
                    },
                )
            })?;
        }
        Ok(())
    }

    pub(in super::super) fn evaluate_canonical(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
    ) -> Result<typed::TypedCallAllocationFacts, BorrowCheckError> {
        let mut may_retain = BTreeSet::new();
        let mut trace = LinearTrace::default();
        let mut context = checker.transfer_context(function.id);
        context.retention_ports = Some((&self.ports, &function.params));
        let has_mutable_formals = checker.public_call_summaries[&function.id]
            .parameters
            .iter()
            .any(|parameter| parameter.access == PublicCallParameterAccess::Mutable);
        let signatures = checker.call_signatures();
        // A parameterless body cannot export an entry permission or retain a
        // formal. The matcher still tests each actual presentation, but there
        // is no boundary event for which a caller-relative prefix is needed.
        let needs_reach = !function.params.is_empty()
            && self.call_routes.iter().any(|call| {
                let Some(summary) = signatures.summary(&call.target) else {
                    return false;
                };
                summary.return_alias.facts().is_some_and(|facts| {
                    [&facts.success, &facts.error]
                        .into_iter()
                        .any(|lane| lane.structural_reach().is_none())
                        || facts.permissions.iter().any(|requirement| {
                            !requirement.guard.literals().is_empty() || requirement.prefix.is_some()
                        })
                })
            });
        let mut lanes = [Vec::new(), Vec::new()];
        let mut permissions = BTreeSet::new();
        let mut roles = Vec::new();
        let mut saw_scalar_stream = false;
        let mut pack_qualified_first = false;
        for &support in &self.replay_supports {
            // Certified streams bypass snapshot accumulation and G1 replay.
            if let Some(ordered) = self.ordered_descriptor()
                && let Ok(stream) = ordered
                    .streams
                    .binary_search_by_key(&support, OrderedStream::support)
            {
                self.evaluate_ordered(
                    checker,
                    function,
                    &ordered.streams[stream],
                    &mut permissions,
                )?;
                if ordered.streams[stream].is_qualified() {
                    pack_qualified_first |= saw_scalar_stream;
                } else {
                    saw_scalar_stream = true;
                }
                lanes[0].push(Lane::Ordered(Arc::new(OrderedFactor {
                    descriptor: Arc::clone(ordered),
                    stream,
                })));
                lanes[1].push(Lane::Bottom);
                continue;
            }
            let observations = self.observations.get(&support);
            let wrappers = observations.map_or(&[][..], |entry| entry.wrappers.as_slice());
            let mut identities = observations.map_or(&[][..], |entry| entry.identities.as_slice());
            let mut scoped_values = ScopedValuePorts::new();
            let prepared = self
                .linear()
                .map(|plan| {
                    self.prepare_linear_calls(
                        checker,
                        function,
                        plan,
                        support,
                        &mut identities,
                        needs_reach.then_some(&mut scoped_values),
                    )
                })
                .transpose()?;
            let exports_entry_edits = self
                .ports_by_support
                .get(support.0 as usize)
                .into_iter()
                .flatten()
                .any(|port| {
                    matches!(
                        self.ports[port.0 as usize],
                        EntryPort::Terminal(_) | EntryPort::Wrapper(_) | EntryPort::Edge(..)
                    )
                });
            #[cfg(not(feature = "detailed_timers"))]
            let mut support_lanes: [SnapshotLane; 2] = Default::default();
            #[cfg(feature = "detailed_timers")]
            let mut support_lanes = {
                let timing = checker.timing.map(snapshot_timing);
                std::array::from_fn::<_, 2, _>(|_| SnapshotLane::with_timing(timing))
            };
            #[cfg(test)]
            let supplied = SNAPSHOT_TERMS.with_borrow(|hook| {
                let (provider, terms) = hook.as_ref()?;
                if *provider == function.id {
                    terms(support, &self.ports)
                } else {
                    None
                }
            });
            let mut class_prefix = identities.len();
            if identities.len() >= 3
                && self.replay_supports.as_ref() == [support]
                && prepared.as_ref().is_some_and(BTreeMap::is_empty)
                && let Some(call) = self.generated_relay_candidate()
            {
                #[cfg(feature = "benchmark_counters")]
                add_frontend_counter(FrontendCounter::BorrowSnapshotQuotientAttempts, 1);
                let proof =
                    relay_identity_prefix(checker, function, self, support, call, identities);
                #[cfg(feature = "benchmark_counters")]
                if proof.is_none() {
                    add_frontend_counter(FrontendCounter::BorrowSnapshotQuotientFallbacks, 1);
                }
                #[cfg(test)]
                let proof = SNAPSHOT_QUOTIENT.with_borrow_mut(|probe| {
                    let force_full = probe.as_mut().is_some_and(|(force_full, observations)| {
                        observations.push((function.id, proof.is_some()));
                        *force_full
                    });
                    if force_full || supplied.is_some() {
                        None
                    } else {
                        proof
                    }
                });
                if let Some(prefix) = proof {
                    class_prefix = prefix;
                }
            }
            let (class_identities, omitted) = identities.split_at(class_prefix);
            visit_entry_roles(wrappers, &mut roles, &mut |roles| {
                let projection = self.project_entry(checker, function, support, roles)?;
                let projected = &projection.layout;
                let mut literals = roles
                    .iter()
                    .map(|&(port, _, role)| (Predicate::Role(port, role), true))
                    .collect();
                visit_entry_identities(
                    &self.congruence,
                    class_identities,
                    &mut literals,
                    &mut |literals, facts| {
                        #[cfg(feature = "benchmark_counters")]
                        {
                            add_frontend_counter(FrontendCounter::BorrowEntryGuardPresentations, 1);
                            add_frontend_counter(FrontendCounter::BorrowSnapshotPresentations, 1);
                        }
                        let guard = Guard::new(literals.iter().copied()).expect("feasible guard");
                        let physical = (!omitted.is_empty())
                            .then(|| first_completion(&self.congruence, omitted, literals));
                        let physical_facts = physical.as_ref().unwrap_or(&facts);
                        let (entry, entries) =
                            self.seed_support(checker, function, &projection, physical_facts)?;
                        let mut entry_allocations = FxHashMap::default();
                        for (port, entry) in &entries {
                            for value in &entry.value.values {
                                entry_allocations.entry(value.id).or_insert(*port);
                            }
                        }
                        let entry_views = if physical_facts.allocation_members().next().is_some() {
                            EntryValueViews::new(&entry, &entries)
                        } else {
                            EntryValueViews::default()
                        };
                        let (permission_entries, replay_entry) = self.event_entries(
                            &context,
                            function,
                            projected,
                            &entry,
                            &entries,
                            has_mutable_formals,
                            needs_reach.then_some((&guard, &facts, &scoped_values)),
                        )?;
                        let effects = RefCell::new(BTreeMap::new());
                        let predecessor = exports_entry_edits.then(|| entry.clone());
                        let execution = transfer::SparseExecution {
                            entry: replay_entry.as_ref(),
                            permissions: (!permission_entries.is_empty())
                                .then_some(&permission_entries),
                            ordered: None,
                        };
                        let replay = prepared.as_ref().map(|projected_calls| {
                            transfer::SparseReplayOverrides {
                                projected_calls,
                                statement_effects: &effects,
                            }
                        });
                        let result = checker.evaluate_sparse_support(
                            &context, function, entry, projected, execution, replay,
                        )?;
                        // The class guard and its facts above are symbolic. The
                        // physical completion must never simplify published reach.
                        // Emit exactly the original DFS suffix, in its original order.
                        let guards = if omitted.is_empty() {
                            InlineVec::One(guard)
                        } else {
                            let mut guards = InlineVec::Empty;
                            visit_entry_identities(
                                &self.congruence,
                                omitted,
                                literals,
                                &mut |leaf, _| {
                                    guards.push(
                                        Guard::new(leaf.iter().copied()).expect("feasible leaf"),
                                    );
                                    Ok::<_, std::convert::Infallible>(())
                                },
                            )
                            .unwrap();
                            #[cfg(feature = "benchmark_counters")]
                            {
                                add_frontend_counter(
                                    FrontendCounter::BorrowSnapshotQuotientClasses,
                                    1,
                                );
                                add_frontend_counter(
                                    FrontendCounter::BorrowSnapshotQuotientReplaysAvoided,
                                    guards.len() - 1,
                                );
                            }
                            guards
                        };
                        if let Some(prepared) = &prepared {
                            let view = projected.block_view(function.entry);
                            for &position in view.structural_calls {
                                trace
                                    .0
                                    .entry((view.statement_orders[position], support))
                                    .or_default()
                                    .after_call
                                    .get_or_insert(ReplayReach::Condition(
                                        typed::lane::Lane::Bottom,
                                    ));
                            }
                            for (&position, call) in prepared {
                                let events = trace
                                    .0
                                    .entry((view.statement_orders[position], support))
                                    .or_default();
                                for condition in &call.observed {
                                    events
                                        .returning_conditions
                                        .entry(condition.clone())
                                        .or_insert(ReplayReach::Condition(
                                            typed::lane::Lane::Bottom,
                                        ));
                                }
                            }
                            for (order, effects) in effects.into_inner() {
                                let events = trace.0.entry((order, support)).or_default();
                                let returning = |guard: &Guard, condition| {
                                    let seeded = typed::lane::Lane::guarded(
                                        guard.clone(),
                                        Default::default(),
                                    );
                                    if let Some(condition) = condition {
                                        seeded.append_reach(condition)
                                    } else {
                                        seeded
                                    }
                                };
                                for (condition, roots) in effects.retained {
                                    for_each_leaf_with(&guards, condition, |guard, condition| {
                                        events
                                            .retained
                                            .entry(returning(guard, condition))
                                            .or_default()
                                            .extend(roots.iter().filter_map(|&index| {
                                                self.transfer
                                                    .parameters
                                                    .get(&projected.local_ids[index])
                                                    .copied()
                                            }));
                                    });
                                }
                                for (key, targets) in effects.permissions {
                                    emit_permission_guards(
                                        events.permissions.entry(key).or_default(),
                                        targets,
                                        &guards,
                                        None,
                                    );
                                }
                                for (condition, caller) in effects.returning_conditions {
                                    let live =
                                        events.returning_conditions.entry(condition).or_insert(
                                            ReplayReach::Condition(typed::lane::Lane::Bottom),
                                        );
                                    for_each_leaf_with(&guards, caller, |guard, caller| {
                                        let projected =
                                            ReplayReach::from_lane(returning(guard, None))
                                                .append_reach(caller);
                                        *live = live.union(projected);
                                    });
                                }
                                if effects.returns
                                    && let Some(after) = &mut events.after_call
                                {
                                    for_each_leaf_with(
                                        &guards,
                                        effects.continuation,
                                        |guard, continuation| {
                                            let continuation =
                                                ReplayReach::from_lane(returning(guard, None))
                                                    .append_reach(continuation);
                                            *after = after.union(continuation);
                                        },
                                    );
                                }
                            }
                        }
                        let formal = |index: usize| {
                            self.transfer
                                .parameters
                                .get(&projected.local_ids[index])
                                .copied()
                        };
                        may_retain.extend(result.retained.into_iter().filter_map(formal));
                        for (key, targets) in result.permissions {
                            debug_assert!(key.foreign.is_none());
                            debug_assert!(!key.local.has_unknown());
                            let prefix = key.local.possible_lane().cloned();
                            emit_permission_guards(&mut permissions, targets, &guards, prefix);
                        }
                        let visit_exit = |block,
                                          exit: Rc<BorrowState>,
                                          alternatives: &mut [Vec<typed::Post>; 2]|
                         -> Result<(), BorrowCheckError> {
                            let terminator =
                                &checker.block_by_id_or_error(block, function.id)?.terminator;
                            let (error, values) = match terminator {
                                HirTerminator::Return(values) => {
                                    (false, checker.module.expressions.values(*values))
                                }
                                HirTerminator::ReturnError(value) => {
                                    (true, std::slice::from_ref(value))
                                }
                                _ => return Ok(()),
                            };
                            let mut state =
                                Rc::try_unwrap(exit).unwrap_or_else(|state| state.as_ref().clone());
                            let view = projected.block_view(block).operations;
                            let mut result = Vec::new();
                            for (slot, &value) in values.iter().enumerate() {
                                if self.result_supports.get(&(error, slot)) == Some(&support) {
                                    let ty = checker.module.expressions.expression(value).ty;
                                    let captured = capture_boundary_value(
                                        &context, view, block, &mut state, value,
                                    )?;
                                    let scalar = !is_heap(checker, ty)?;
                                    let varying =
                                        captured.values.len().max(captured.alternatives.len()) > 1;
                                    let needs_choice =
                                        varying || scalar && !captured.alternatives.is_empty();
                                    let (choice, address) = if needs_choice {
                                        let (choice, address) = boundary_choice(
                                            &context, view, &state, value, &captured,
                                        );
                                        (Some(choice), address)
                                    } else {
                                        (None, None)
                                    };
                                    let (values, views) =
                                        boundary_value_alternatives(captured, scalar);
                                    let scalar_sources = if scalar && let Some(address) = &address {
                                        scalar_boundary_sources(&state, address, &values)
                                    } else {
                                        InlineVec::Empty
                                    };
                                    let choice = if scalar && scalar_sources.is_empty() {
                                        varying.then_some(BoundaryChoice::Expression(value))
                                    } else {
                                        choice
                                    };
                                    result.push(BoundaryResult {
                                        slot,
                                        ty,
                                        choice,
                                        values,
                                        views,
                                        scalar_sources,
                                    });
                                }
                            }
                            let export = BoundaryExport {
                                checker,
                                transfer: &context,
                                state: &state,
                                acyclic: self.transfer.recurring.is_empty(),
                                entries: &entries,
                                facts: &facts,
                                entry_ports: &self.ports,
                                entry_allocations: &entry_allocations,
                                entry_views: &entry_views,
                                retained: FxHashMap::default(),
                                retained_cells: FxHashMap::default(),
                                untouched: Vec::new(),
                                loans: Vec::new(),
                                uncovered: BTreeMap::new(),
                                post: typed::Post::default(),
                            };
                            let selected = &mut alternatives[usize::from(error)];
                            visit_boundary_rows(
                                export,
                                &result,
                                &mut InlineVec::Empty,
                                &mut |mut row, choices| {
                                    if let Some(entry) = &predecessor {
                                        self.export_entry_cells(
                                            function, projected, entry, &entries, &mut row, choices,
                                        )?;
                                    }
                                    selected.push(row.finish());
                                    Ok(())
                                },
                            )?;
                            Ok(())
                        };
                        let mut alternatives = [Vec::new(), Vec::new()];
                        for (block, states) in result.exits {
                            for exit in states {
                                visit_exit(block, exit.state, &mut alternatives)?;
                            }
                        }
                        for (lane, alternatives) in support_lanes.iter_mut().zip(alternatives) {
                            #[cfg(test)]
                            if supplied.is_some() {
                                continue;
                            }
                            if !alternatives.is_empty() {
                                #[cfg(feature = "benchmark_counters")]
                                add_frontend_counter(
                                    FrontendCounter::BorrowSnapshotOfferedPosts,
                                    alternatives.len() * guards.len(),
                                );
                                let component = Component {
                                    support,
                                    alternatives,
                                };
                                if let [guard] = &*guards {
                                    lane.push_with(|| (guard.clone(), component));
                                } else {
                                    let product = Product::from_component(component);
                                    for guard in &*guards {
                                        lane.push_with(|| (guard.clone(), product.clone()));
                                    }
                                }
                            }
                        }
                        Ok::<(), BorrowCheckError>(())
                    },
                )
            })?;
            #[cfg(test)]
            if let Some(terms) = supplied {
                for (lane, terms) in support_lanes.iter_mut().zip(terms) {
                    for (guard, product) in terms {
                        lane.push(guard, product);
                    }
                }
            }
            for (lane, projected) in lanes.iter_mut().zip(support_lanes) {
                lane.push(projected.finish());
            }
        }
        trace.finish(
            checker,
            &self.ports,
            &self.congruence,
            &mut may_retain,
            &mut permissions,
        )?;
        if pack_qualified_first {
            lanes[0].sort_unstable_by_key(|lane| match lane {
                Lane::Ordered(factor) => factor.packing_key().expect("authored stream"),
                _ => (true, usize::MAX),
            });
        }
        let [success, error] = lanes.map(typed::lane::Lane::compose_supports);
        Ok(typed::TypedCallAllocationFacts {
            ports: self.ports.clone(),
            support_count: self.support_count,
            success,
            error,
            may_retain: may_retain.into_iter().collect(),
            permissions: merge_permission_guards(permissions),
        })
    }

    fn evaluate_ordered(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
        stream: &OrderedStream,
        permissions: &mut BTreeSet<typed::PermissionRequirement>,
    ) -> Result<(), BorrowCheckError> {
        let mut context = checker.transfer_context(function.id);
        context.retention_ports = Some((&self.ports, &function.params));
        let incompatible = || {
            context.diagnostics.internal_error(
                "Certified store stream did not execute as a closed ordered support",
            )
        };
        let forwarded = self.ordered_callee();
        if self
            .observations
            .get(&stream.support())
            .is_some_and(|observations| {
                !observations.wrappers.is_empty()
                    || forwarded.is_none() && !observations.identities.is_empty()
            })
        {
            return Err(incompatible());
        }
        let projection = self.project_entry(checker, function, stream.support(), &[])?;
        let projected = &projection.layout;
        let view = projected.block_view(function.entry);
        let positions = view.statement_positions;
        let shape_matches = if let Some((target, expected)) = forwarded {
            checker
                .call_signatures()
                .summary(target)
                .and_then(|summary| summary.return_alias.facts())
                .ok_or_else(incompatible)?
                .validate_ordered_binding(expected)?;
            positions == [0] && view.structural_calls == [0]
        } else {
            positions.len() == stream.len() && view.structural_calls.is_empty()
        };
        if !shape_matches || !view.scheduled_positions.is_empty() {
            return Err(incompatible());
        }
        #[cfg(feature = "benchmark_counters")]
        {
            add_frontend_counter(FrontendCounter::BorrowEntryGuardPresentations, 1);
            add_frontend_counter(FrontendCounter::BorrowOrderedExtractionSeeds, 1);
        }
        let (entry, entries) =
            self.seed_support(checker, function, &projection, &GuardFacts::default())?;
        let (permission_entries, _) =
            self.event_entries(&context, function, projected, &entry, &entries, true, None)?;
        let capture = transfer::OrderedCapture {
            positions,
            stream,
            visited: std::cell::Cell::new(0),
            forwarded: forwarded.is_some(),
        };
        let result = checker.evaluate_sparse_support(
            &context,
            function,
            entry,
            projected,
            transfer::SparseExecution {
                permissions: Some(&permission_entries),
                ordered: Some(&capture),
                entry: None,
            },
            None,
        )?;
        let mut exits = result
            .exits
            .into_iter()
            .flat_map(|(block, states)| states.into_iter().map(move |_| block));
        let first = exits.next();
        let remaining = exits.count();
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(
            FrontendCounter::BorrowOrderedExtractionBranches,
            usize::from(first.is_some()) + remaining,
        );
        if capture.visited.get() != stream.len()
            || !result.retained.is_empty()
            || first != Some(function.entry)
            || remaining != 0
        {
            return Err(incompatible());
        }
        let mut evidence = result.permissions.into_iter();
        let (key, targets) = evidence.next().ok_or_else(incompatible)?;
        if evidence.next().is_some()
            || key.foreign.is_some()
            || !matches!(key.local, ReplayReach::Any)
            || !targets.iter().eq(stream
                .permissions()
                .iter()
                .map(|requirement| &requirement.target))
        {
            return Err(incompatible());
        }
        permissions.extend(
            targets
                .into_iter()
                .map(|target| typed::PermissionRequirement {
                    target,
                    guard: Guard::default(),
                    prefix: None,
                }),
        );
        Ok(())
    }

    fn prepare_linear_calls(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
        plan: &LinearReplay,
        support: SupportId,
        identities: &mut &[Predicate],
        mut scoped_values: Option<&mut ScopedValuePorts>,
    ) -> Result<BTreeMap<usize, transfer::SparseCallProjection>, BorrowCheckError> {
        let block = function.entry;
        let orders = &self.transfer.blocks[&block].statements;
        let components = self.call_components.get(&(support, block));
        let mut projected = BTreeMap::new();
        let pure = !identities.is_empty() && plan.pure.contains(&support);
        for &position in plan.calls.get(&support).into_iter().flatten() {
            let selection = plan
                .projected_calls
                .get(&position)
                .zip(components.and_then(|sites| sites.get(&position)));
            if !pure && selection.is_none() {
                continue;
            }
            let order = orders[position];
            let call = &self.call_routes[self
                .call_routes
                .binary_search_by_key(&order, |c| c.order)
                .expect("linear call site has its structural route")];
            let semantics = checker.call_signatures().resolve(
                &call.target,
                call.args.len(),
                &checker.diagnostics,
            )?;
            let CallReturns::Summary(summary) = semantics.returns() else {
                continue;
            };
            let Some(facts) = summary.facts() else {
                if pure {
                    *identities = &[];
                }
                continue;
            };
            let (lane, uniform_prefix) = if let Some((owners, selection)) = selection {
                let owns = |port: PortId| {
                    owners
                        .get(port.0 as usize)
                        .is_some_and(|owner| selection.binary_search(owner).is_ok())
                };
                let lane = facts
                    .success
                    .project_components(selection, |predicate| owns(predicate_port(predicate)))
                    .ok_or_else(|| {
                        checker.diagnostics.internal_error(
                            "Dependent call transfer split across structural supports",
                        )
                    })?;
                #[cfg(feature = "benchmark_counters")]
                add_frontend_counter(FrontendCounter::BorrowSnapshotProjectedCalls, 1);
                let mut permissions = BTreeMap::new();
                let mut observed = BTreeSet::new();
                for (index, requirement) in facts.permissions.iter().enumerate() {
                    let authority = requirement.target.roots().iter().copied().all(owns);
                    let mut local = Vec::new();
                    let mut foreign = Vec::new();
                    let mut crossed = false;
                    if let Some(prefix) = &requirement.prefix {
                        prefix.visit_factors(|factor| {
                            let mut selected = false;
                            let mut omitted = false;
                            factor.visit_entry_ports(|port| {
                                selected |= owns(port);
                                omitted |= !owns(port);
                            });
                            crossed |= selected && omitted;
                            if !omitted {
                                if authority {
                                    local.push(factor.clone());
                                }
                                if selected {
                                    observed.insert(factor.clone());
                                }
                            } else if authority {
                                foreign.push(factor.clone());
                            }
                        });
                    }
                    if crossed {
                        return Err(checker.diagnostics.internal_error(
                            "Dependent call permission split across structural supports",
                        ));
                    }
                    if authority {
                        permissions.insert(
                            index,
                            transfer::SparsePermissionProjection {
                                local: (!local.is_empty())
                                    .then(|| typed::lane::Lane::compose_supports(local)),
                                foreign: (!foreign.is_empty())
                                    .then(|| typed::lane::Lane::compose_supports(foreign)),
                            },
                        );
                    }
                }
                let call = projected
                    .entry(position)
                    .or_insert(transfer::SparseCallProjection {
                        success: lane,
                        ports: Rc::clone(owners),
                        permissions,
                        observed,
                    });
                let uniform_prefix = !pure
                    || call
                        .observed
                        .iter()
                        .all(|condition| condition.structural_reach().is_some());
                (&call.success, uniform_prefix)
            } else {
                (&facts.success, facts.permissions.is_empty())
            };
            // No other operation in this component observes the allocation
            // partition. Its only executed prefix loads whole shared
            // formals, so it neither changes authority nor creates loans or
            // dependencies, and retention depends only on their slot roots.
            // A write before a later bottom can still observe this partition
            // through its permission prefix when the success lane cannot.
            if pure && uniform_prefix && lane.structural_reach().is_some() {
                *identities = &[];
            }
            if pure
                && let Some(scoped_values) = scoped_values.as_deref_mut()
                && (!uniform_prefix || lane.structural_reach().is_none())
            {
                // The index proves this support has no operation between
                // entry and this load that can change the formal's route.
                // A collapsed projection is the whole scoped family, not
                // whichever physical member happens to be its representative.
                let expressions = &checker.module.expressions;
                for (callee, port) in facts.ports.iter().enumerate() {
                    let EntryPort::Value { parameter, path } = port else {
                        continue;
                    };
                    if semantics.is_mutable(*parameter) {
                        continue;
                    }
                    let HirExpressionKind::Load(place) =
                        expressions.expression(call.args[*parameter]).kind
                    else {
                        continue;
                    };
                    if !place.projections.is_empty() {
                        continue;
                    }
                    let Some(&caller) = self.transfer.parameters.get(&place.root) else {
                        continue;
                    };
                    if checker.public_call_summaries[&function.id].parameters[caller].access
                        != PublicCallParameterAccess::Shared
                    {
                        continue;
                    }
                    let Ok(port) = self.ports.binary_search_by(|port| match port {
                        EntryPort::Value {
                            parameter,
                            path: candidate,
                        } => (parameter, candidate).cmp(&(&caller, path)),
                        EntryPort::Edge(..) => std::cmp::Ordering::Greater,
                        _ => std::cmp::Ordering::Less,
                    }) else {
                        continue;
                    };
                    if self.port_supports[port] == support {
                        scoped_values.insert((order, PortId(callee as u32)), PortId(port as u32));
                    }
                }
            }
        }
        Ok(projected)
    }

    #[allow(clippy::too_many_arguments)]
    fn event_entries<'a>(
        &'a self,
        context: &transfer::BorrowTransferContext<'_>,
        function: &HirFunction,
        support: &ProjectedSupport<'_>,
        state: &BorrowState,
        entries: &'a [(PortId, EntryCapture)],
        has_mutable_formals: bool,
        replay_facts: Option<(&Guard, &'a GuardFacts, &'a ScopedValuePorts)>,
    ) -> Result<
        (
            transfer::PermissionEntries,
            Option<transfer::ReplayEntry<'a>>,
        ),
        BorrowCheckError,
    > {
        use state::allocation_layer::identity::CellId;
        let mut replay = replay_facts.map(|(guard, facts, scoped_values)| transfer::ReplayEntry {
            facts,
            congruence: &self.congruence,
            ports: &self.ports,
            seeded: typed::lane::Lane::guarded(guard.clone(), Default::default()),
            wrappers: FxHashMap::default(),
            cells: FxHashMap::default(),
            edges: FxHashMap::default(),
            allocations: FxHashMap::default(),
            views: FxHashMap::default(),
            scoped_values: Some(scoped_values),
            entry_values: entries,
            value_cells: FxHashMap::default(),
        });
        let mut result = transfer::PermissionEntries::default();
        if !has_mutable_formals && replay.is_none() {
            return Ok((result, replay));
        }
        let Some(ports) = self.ports_by_support.get(support.support.0 as usize) else {
            return Ok((result, replay));
        };
        for &port in ports {
            let parameter = port.parameter(&self.ports);
            let index = support.local_indices[&function.params[parameter]];
            let mutable = has_mutable_formals && support.mutable[index];
            if !mutable && replay.is_none() {
                continue;
            }
            match self.ports[port.0 as usize] {
                EntryPort::Terminal(_) => {
                    let address = state.resolve_cells(index);
                    if let Some(replay) = &mut replay
                        && let Some(cell) = address.definite()
                    {
                        unique_coordinate(&mut replay.cells, cell, port);
                    }
                    if mutable {
                        for &cell in address.cells() {
                            result.cells.entry(cell).or_default().insert(port);
                        }
                    }
                }
                EntryPort::Value { .. } => {
                    let position = entries
                        .binary_search_by_key(&port, |(id, _)| *id)
                        .expect("a seeded value has its own capture");
                    let entry = &entries[position].1;
                    if let Some(replay) = &mut replay
                        && entry.allocation_coverage == Some(Coverage::Complete)
                        && let Some(address) = &entry.address
                        && address.may_coverage() == Coverage::Complete
                        && let [cell] = address.cells()
                    {
                        replay
                            .value_cells
                            .entry(*cell)
                            .and_modify(|known| *known = None)
                            .or_insert(Some(position));
                    }
                    for value in &entry.value.values {
                        if mutable {
                            result.allocations.entry(value.id).or_default().insert(port);
                        }
                        if let Some(replay) = &mut replay
                            && entry.allocation_coverage == Some(Coverage::Complete)
                        {
                            unique_coordinate(&mut replay.allocations, value.id, port);
                        }
                    }
                    if let [view] = entry.value.views.as_slice()
                        && *view == state.entry_view_id(port.0)
                    {
                        if mutable {
                            result.views.insert(*view, port);
                        }
                        if let Some(replay) = &mut replay {
                            replay.views.insert(*view, port);
                        }
                    }
                }
                EntryPort::Edge(holder, selector) => {
                    let Ok(index) = entries.binary_search_by_key(&holder, |(id, _)| *id) else {
                        continue;
                    };
                    let entry = &entries[index].1;
                    let (field, _) = boundary_child(context, entry.ty.unwrap(), selector)?;
                    if mutable {
                        result.edges.insert((holder, field), port);
                    }
                    if let Some(replay) = &mut replay {
                        replay.edges.insert((holder, field), port);
                    }
                    for value in &entry.value.values {
                        let cell = CellId::Projected(value.id, field);
                        if mutable {
                            result.cells.entry(cell).or_default().insert(port);
                        }
                        if let Some(replay) = &mut replay {
                            unique_coordinate(&mut replay.cells, cell, port);
                        }
                    }
                }
                EntryPort::Wrapper(_) => {
                    if let Some(replay) = &mut replay {
                        replay.wrappers.insert(WrapperId::current(index), port);
                    }
                }
                EntryPort::Immediate(_) => {
                    if let Some(replay) = &mut replay {
                        let wrapper = WrapperId::current(index);
                        if let [binding] = state.boundary_binding(wrapper).alternatives {
                            let immediate = match binding.target {
                                BindingTarget::OwnSlot => Some(wrapper),
                                BindingTarget::Link(link) => Some(link),
                                BindingTarget::Projected(..) => None,
                            };
                            if let Some(immediate) = immediate {
                                replay.wrappers.entry(immediate).or_insert(port);
                            }
                        }
                    }
                }
            }
        }
        Ok((result, replay))
    }

    fn project_entry(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
        support: SupportId,
        roles: &[(PortId, usize, Role)],
    ) -> Result<EntryProjection<'_>, BorrowCheckError> {
        let ports = self
            .ports_by_support
            .get(support.0 as usize)
            .map_or(&[][..], Vec::as_slice);
        let anchors = ports
            .iter()
            .map(|&port| function.params[port.parameter(&self.ports)]);
        let mut projected = self.project_support(support, anchors, []);
        let mut alias_anchors = InlineVec::Empty;
        for &(_, parameter, role) in roles {
            if role == Role::Slot {
                continue;
            }
            let local = function.params[parameter];
            let index = projected.local_indices[&local];
            let anchor = projected.local_ids.len();
            projected.local_ids.push(local);
            projected.mutable.push(projected.mutable[index]);
            projected.heap.push(projected.heap[index]);
            projected.first_write.push(UNKNOWN_ORDER_KEY);
            alias_anchors.push((index, anchor, role));
        }
        let mut entry_roots = RootSet::empty(projected.local_ids.len());
        for (index, local) in projected.local_ids.iter().enumerate() {
            if self.transfer.parameters.contains_key(local) {
                entry_roots.insert(index);
            }
        }
        projected.entry_roots = Some(entry_roots);
        projected.add_lexical_visibility(checker)?;
        projected.add_replay_lifetimes();
        Ok(EntryProjection {
            layout: projected,
            alias_anchors,
        })
    }

    fn seed_support(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
        projection: &EntryProjection<'_>,
        facts: &GuardFacts,
    ) -> Result<(BorrowState, Vec<(PortId, EntryCapture)>), BorrowCheckError> {
        let projected = &projection.layout;
        let ports = self
            .ports_by_support
            .get(projected.support.0 as usize)
            .map_or(&[][..], Vec::as_slice);
        let mut state = projected.seed_entry(function.params.iter().copied().filter_map(|local| {
            projected
                .local_indices
                .contains_key(&local)
                .then_some((local, BindingSpec::Slot))
        }));
        for &(index, anchor, role) in &*projection.alias_anchors {
            state.initialize_entry_alias(index, anchor, role, projected.mutable[index]);
        }
        state.track_family_resets();
        let view = projected.block_view(function.entry).operations;
        self.seed_entry_allocations(checker, function, view, &mut state, facts)?;
        let capture = |state: &BorrowState, parameter, path: &[CallField]| {
            capture_entry_value(checker, function, view, state, parameter, path)
        };
        for &port in ports {
            let EntryPort::Value { parameter, path } = &self.ports[port.0 as usize] else {
                continue;
            };
            let entry = capture(&state, *parameter, path)?;
            if entry.allocation_coverage.is_some() {
                continue;
            }
            let address = entry
                .address
                .expect("local path resolves storage before its value");
            state.initialize_entry_scalar(&address, port.0);
        }
        let mut entries = Vec::with_capacity(ports.len());
        for &port in ports {
            if let EntryPort::Value { parameter, path } = &self.ports[port.0 as usize] {
                entries.push((port, capture(&state, *parameter, path)?));
            }
        }
        Ok((state, entries))
    }

    /// If another operand also reads an allocation, no mutable formal may
    /// reach it with write authority. In particular it cannot be the
    /// referent of another mutable root. Check the closed class, not only
    /// the explicit pairs: projection or a third port can induce equality.
    fn entry_sharing(
        &self,
        function: &HirFunction,
        facts: &GuardFacts,
    ) -> Option<InlineVec<PortId>> {
        let mut owners = InlineVec::<(PortId, usize, bool)>::Empty;
        let mut shared = InlineVec::Empty;
        for (port, leader) in facts.allocation_members() {
            let EntryPort::Value { parameter, path } = &self.ports[port.0 as usize] else {
                unreachable!("allocation identity requires an entry value");
            };
            let exclusive = path.is_empty()
                && self.transfer.mutable[self.transfer.local_indices[&function.params[*parameter]]];
            if let Some((_, first, first_exclusive)) =
                owners.iter_mut().find(|entry| entry.0 == leader)
            {
                if *first != *parameter {
                    if *first_exclusive || exclusive {
                        return None;
                    }
                    if !shared.contains(&leader) {
                        shared.push(leader);
                    }
                } else if exclusive {
                    if shared.contains(&leader) {
                        return None;
                    }
                    *first_exclusive = true;
                }
            } else {
                owners.push((leader, *parameter, exclusive));
            }
        }
        Some(shared)
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn seed_entry_allocations(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
        view: OperationView<'_>,
        state: &mut BorrowState,
        facts: &GuardFacts,
    ) -> Result<bool, BorrowCheckError> {
        // Algebraic sparse rows may describe a class that cannot be acquired
        // by a caller. They never grant authority to an admitted shared class.
        let shared = self.entry_sharing(function, facts).unwrap_or_default();
        let mut equal_values = InlineVec::Empty;
        for (port, leader) in facts.allocation_members() {
            let EntryPort::Value { parameter, path } = &self.ports[port.0 as usize] else {
                unreachable!("allocation identity requires an entry value");
            };
            if view.index_of(function.params[*parameter]).is_some() {
                equal_values.push((path.as_ref(), *parameter, leader, port));
            }
        }
        // Seed the holder before resolving a projection on that holder. Several
        // paths can then name the same singular cell; install its one payload.
        equal_values.sort_unstable_by_key(|&(path, _, _, port)| (path.len(), port));
        let mut seeded = InlineVec::Empty;
        for (path, parameter, leader, port) in equal_values {
            let entry = capture_entry_value(checker, function, view, state, parameter, path)?;
            if entry.allocation_coverage.is_none() {
                continue;
            }
            let address = entry
                .address
                .expect("an entry value has its predecessor storage");
            if let Some(cell) = address.definite() {
                if seeded.contains(&cell) {
                    continue;
                }
                seeded.push(cell);
            }
            let allocation = state.entry_allocation_id(leader.0);
            let view = state.entry_view_id(port.0);
            state.add_view_member(view, allocation);
            let mut value = CapturedValue::fresh(allocation);
            value.views.push(view);
            value.restrict_permission(!path.is_empty() && shared.contains(&leader));
            state.publish_store(
                &TypedStore::replace_cells(address, value).with_explicit_slot_payload(),
            );
        }
        Ok(!shared.is_empty())
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn entry_permissions_admit(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
        view: OperationView<'_>,
        state: &BorrowState,
    ) -> Result<bool, BorrowCheckError> {
        let Some(facts) = checker.public_call_summaries[&function.id]
            .return_alias
            .facts()
        else {
            return Ok(true);
        };
        if facts.permissions.is_empty() {
            return Ok(true);
        }
        debug_assert_eq!(facts.ports, self.ports);
        let context = checker.transfer_context(function.id);
        let mut entries: Vec<EntryCapture> = Vec::with_capacity(facts.ports.len());
        for port in &facts.ports {
            let entry = match port {
                EntryPort::Value { parameter, path } => {
                    capture_entry_value(checker, function, view, state, *parameter, path)?
                }
                EntryPort::Edge(holder, selector) => capture_entry_edge(
                    &context,
                    state,
                    view.local_mutable,
                    &entries[holder.0 as usize],
                    *selector,
                )?,
                EntryPort::Wrapper(parameter)
                | EntryPort::Immediate(parameter)
                | EntryPort::Terminal(parameter) => {
                    let mut entry =
                        capture_entry_value(checker, function, view, state, *parameter, &[])?;
                    let wrapper =
                        WrapperId::current(view.local_indices[&function.params[*parameter]]);
                    let binding = state.boundary_binding(wrapper);
                    let [binding] = binding.alternatives else {
                        unreachable!("each concrete entry wrapper is installed exactly once");
                    };
                    let (role, immediate) = match binding.target {
                        BindingTarget::OwnSlot => (Role::Slot, Some(wrapper)),
                        BindingTarget::Link(link) => (Role::WholeAlias, Some(link)),
                        BindingTarget::Projected(..) => (Role::ProjectedAlias, None),
                    };
                    entry.role = Some(role);
                    entry.wrapper_coverage = Some(Coverage::Complete);
                    if let Some(wrapper) = if matches!(port, EntryPort::Immediate(_)) {
                        immediate
                    } else {
                        Some(wrapper)
                    } {
                        entry.wrappers.insert(wrapper);
                    }
                    entry
                }
            };
            entries.push(entry);
        }
        entry_contract_admits(
            &context,
            state,
            view.local_mutable,
            facts,
            &entries,
            &self.congruence,
        )
    }

    pub(super) fn project_support(
        &self,
        support: SupportId,
        anchors: impl IntoIterator<Item = LocalId>,
        visibility: impl IntoIterator<Item = (BlockId, RootSet)>,
    ) -> ProjectedSupport<'_> {
        let coordinates = &self.transfer;
        let mut barriers = coordinates.structural_barriers.clone();
        let mut locals: BTreeMap<_, _> = anchors
            .into_iter()
            .map(|local| (coordinates.local_indices[&local], 0))
            .collect();
        for (&(_, block), positions) in self
            .operations_by_support
            .range((support, BlockId(u32::MIN))..=(support, BlockId(u32::MAX)))
        {
            let rank = coordinates.ranks[&block];
            barriers.insert(rank);
            for &position in positions.iter() {
                for &local in &coordinates.blocks[&block].operands[position].slots {
                    let last = locals.entry(local).or_insert(rank);
                    *last = (*last).min(rank);
                }
            }
        }
        if let Some(plan) = self.linear() {
            if let Some(calls) = plan.calls.get(&support) {
                let block = coordinates
                    .acyclic_entry
                    .expect("linear replay has an entry");
                let rank = coordinates.ranks[&block];
                for &position in calls {
                    for &local in &coordinates.blocks[&block].operands[position].slots {
                        let last = locals.entry(local).or_insert(rank);
                        *last = (*last).min(rank);
                    }
                }
            }
        } else {
            for (&block, positions) in &coordinates.scheduled_positions {
                let rank = coordinates.ranks[&block];
                for &position in positions {
                    for &local in &coordinates.blocks[&block].operands[position].slots {
                        let last = locals.entry(local).or_insert(rank);
                        *last = (*last).min(rank);
                    }
                }
            }
        }
        let mut projected = ProjectedSupport {
            function: self,
            support,
            barriers,
            visibility: FxHashMap::default(),
            last_use: Vec::with_capacity(locals.len()),
            replay_retirements: Vec::new(),
            entry_roots: None,
            #[cfg(test)]
            compress: true,
            local_ids: Vec::with_capacity(locals.len()),
            local_indices: FxHashMap::default(),
            mutable: Vec::with_capacity(locals.len()),
            heap: Vec::with_capacity(locals.len()),
            first_write: Vec::with_capacity(locals.len()),
        };
        projected.local_indices.reserve(locals.len());
        for (i, last) in locals {
            let local = coordinates.local_ids[i];
            projected
                .local_indices
                .insert(local, projected.local_ids.len());
            projected.local_ids.push(local);
            projected.mutable.push(coordinates.mutable[i]);
            projected.heap.push(coordinates.heap[i]);
            projected.first_write.push(coordinates.first_write[i]);
            // Edge feasibility may inspect an already tracked scrutinee even
            // when this support does not transfer the match itself.
            projected
                .last_use
                .push(last.min(coordinates.last_match_read[i]));
        }
        for (target, mask) in visibility {
            assert_eq!(mask.bit_len(), coordinates.local_ids.len());
            let mut visible = RootSet::empty(projected.local_ids.len());
            for (index, local) in projected.local_ids.iter().enumerate() {
                if mask.contains(coordinates.local_indices[local]) {
                    visible.insert(index);
                }
            }
            if visible.covers_all(projected.local_ids.len()) {
                continue;
            }
            projected.visibility.insert(target, visible);
            projected.barriers.insert(coordinates.ranks[&target]);
            // Narrowing does not distribute over a join. Keep the original edge
            // source so all its incoming facts are joined before the mask applies.
            if let Some(predecessors) = coordinates.predecessors.get(&target) {
                projected.barriers.extend(
                    predecessors
                        .iter()
                        .map(|(block, _)| coordinates.ranks[block]),
                );
            }
        }
        projected
    }
}

fn capture_entry_value(
    checker: &BorrowChecker<'_>,
    function: &HirFunction,
    view: OperationView<'_>,
    state: &BorrowState,
    parameter: usize,
    path: &[CallField],
) -> Result<EntryCapture, BorrowCheckError> {
    let local = function.params[parameter];
    let context = checker.transfer_context(function.id);
    Ok(capture_local_value_port(
        state,
        view.local_mutable,
        (view.local_indices[&local], checker.local_types[&local]),
        path,
        |ty, selector| boundary_child(&context, ty, selector).ok(),
        |ty| {
            classify_hir_type(ty, checker.type_environment)
                .is_ok_and(|shape| shape.has_in_place_mutation_surface())
        },
    )?)
}

impl ProjectedSupport<'_> {
    fn add_lexical_visibility(
        &mut self,
        checker: &BorrowChecker<'_>,
    ) -> Result<(), BorrowCheckError> {
        let coordinates = &self.function.transfer;
        if coordinates.exits_by_region.is_empty() {
            return Ok(());
        }
        let exits: FxHashSet<_> = self
            .local_ids
            .iter()
            .flat_map(|local| {
                coordinates
                    .exits_by_region
                    .get(&coordinates.local_regions[coordinates.local_indices[local]])
                    .into_iter()
                    .flatten()
                    .copied()
            })
            .collect();
        for target in exits {
            let target_region = checker.module.blocks[checker.block_index_by_id[&target]].region;
            let mut visible = RootSet::empty(self.local_ids.len());
            for (index, local) in self.local_ids.iter().enumerate() {
                let region = coordinates.local_regions[coordinates.local_indices[local]];
                if checker.is_region_ancestor_of(region, target_region, target)? {
                    visible.insert(index);
                }
            }
            // Compression must not skip a scope exit and revive an old local
            // when a later edge enters the region again.
            self.visibility.insert(target, visible);
            self.barriers.insert(coordinates.ranks[&target]);
            if let Some(predecessors) = coordinates.predecessors.get(&target) {
                self.barriers.extend(
                    predecessors
                        .iter()
                        .map(|(block, _)| coordinates.ranks[block]),
                );
            }
        }
        Ok(())
    }
    fn add_replay_lifetimes(&mut self) {
        // Acyclic RPO ranks decrease on every traversed edge. After the last
        // selected operation using a local, its storage can remain reachable
        // through other live names but its spelling cannot be observed again.
        if !self.function.transfer.recurring.is_empty() {
            return;
        }
        self.last_use.resize(self.local_ids.len(), 0);
        for local in self
            .entry_roots
            .as_ref()
            .expect("entry projection")
            .iter_ones()
        {
            self.last_use[local] = 0;
        }
        self.replay_retirements
            .extend(self.last_use.iter().copied().filter(|&rank| rank > 0));
        self.replay_retirements.sort_unstable();
        self.replay_retirements.dedup();
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn replay_visibility(
        &self,
        source: BlockId,
        target: BlockId,
    ) -> Option<RootSet> {
        let ranks = &self.function.transfer.ranks;
        let rank = ranks[&target];
        let index = self
            .replay_retirements
            .partition_point(|&last| last <= rank);
        let last = *self.replay_retirements.get(index)?;
        if last > ranks[&source] {
            return None;
        }
        let mut visible = RootSet::empty(self.local_ids.len());
        for (local, &last) in self.last_use.iter().enumerate() {
            if last <= rank {
                visible.insert(local);
            }
        }
        Some(visible)
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn continuation(
        &self,
        mut block: BlockId,
    ) -> BlockId {
        #[cfg(test)]
        if !self.compress {
            return block;
        }
        let transfer = &self.function.transfer;
        let rank = transfer.ranks[&block];
        let barrier = self
            .barriers
            .range(..=rank)
            .next_back()
            .copied()
            .unwrap_or(0);
        // In a DAG an interior block lies strictly between an origin and its
        // postdominator in RPO. Jump only when that whole interval is identity.
        for jumps in transfer.postdom_jumps.iter().rev() {
            if let Some(&next) = jumps.get(&block)
                && transfer.ranks[&next] >= barrier
            {
                block = next;
            }
        }
        block
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn ranks(
        &self,
    ) -> Rc<FxHashMap<BlockId, usize>> {
        Rc::clone(&self.function.transfer.ranks)
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn recurring_blocks(
        &self,
    ) -> Rc<FxHashSet<BlockId>> {
        Rc::clone(&self.function.transfer.recurring)
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn visibility(
        &self,
        block: BlockId,
    ) -> Option<&RootSet> {
        self.visibility.get(&block)
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn block_view(
        &self,
        block: BlockId,
    ) -> SparseBlockView<'_> {
        let coordinates = &self.function.transfer;
        let orders = &coordinates.blocks[&block];
        let positions = self
            .function
            .operations_by_support
            .get(&(self.support, block))
            .map(Box::as_ref)
            .unwrap_or_default();
        let count = orders.statements.len();
        let selected_terminator = positions.last() == Some(&count);
        let scheduled =
            if self.function.linear().is_some() || coordinates.scheduled_positions.is_empty() {
                &[][..]
            } else {
                coordinates
                    .scheduled_positions
                    .get(&block)
                    .map(Box::as_ref)
                    .unwrap_or_default()
            };
        let scheduled_terminator = scheduled.last() == Some(&count);
        SparseBlockView {
            operations: OperationView {
                local_ids: &self.local_ids,
                local_indices: &self.local_indices,
                local_mutable: &self.mutable,
                local_has_in_place_mutation_surface: &self.heap,
                block_successors: &coordinates.successors,
                local_first_write_order: &self.first_write,
                acyclic_entry_block: coordinates.acyclic_entry,
                entry_roots: self.entry_roots.as_ref(),
            },
            statement_orders: &orders.statements,
            statement_positions: if selected_terminator {
                &positions[..positions.len() - 1]
            } else {
                positions
            },
            scheduled_positions: if scheduled_terminator {
                &scheduled[..scheduled.len() - 1]
            } else {
                scheduled
            },
            terminator_order: orders.terminator,
            transfer_terminator: selected_terminator,
            scheduled_terminator,
            structural_calls: self
                .function
                .linear()
                .map_or(orders.structural_calls.as_ref(), |linear| {
                    linear.calls.get(&self.support).map_or(&[][..], Box::as_ref)
                }),
            structural_terminator: orders.structural_terminator,
            call_components: self.function.call_components.get(&(self.support, block)),
            replay: None,
        }
    }

    fn seed_entry(
        &self,
        bindings: impl IntoIterator<Item = (LocalId, BindingSpec)>,
    ) -> BorrowState {
        let mut entry = BorrowState::new_uninitialized(self.local_ids.len());
        for (local, binding) in bindings {
            entry.initialize_entry_binding(self.local_indices[&local], binding);
        }
        entry
    }
}
