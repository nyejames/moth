//! Project and replay predecessor supports, including live call effects.

#[cfg(test)]
#[path = "tests/support.rs"]
mod tests;

use super::export::{
    BoundaryExport, BoundaryResult, EntryValueViews, boundary_value_alternatives,
    scalar_boundary_sources, visit_boundary_rows,
};
use super::index::{LinearReplay, SparseFunction};
use super::is_heap;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::{
    BindingSpec, BindingTarget,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    CellId, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::layout::{
    OrderKey, UNKNOWN_ORDER_KEY,
};
use crate::compiler_frontend::analysis::borrow_checker::state::roots::RootSet;
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, StoredValue, ValueAlt, ValueKind, ViewedValue,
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
use crate::compiler_frontend::hir::ids::{BlockId, LocalId};
use crate::compiler_frontend::hir::terminators::HirTerminator;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::frontend_counters::{
    FrontendCounter, add_frontend_counter,
};
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, PortId, SupportId,
    guard::{Guard, GuardFacts, IdentityKind, Predicate, ProjectionCongruence, Role},
};
use crate::compiler_frontend::public_call_summary::{CallField, PublicCallParameterAccess, typed};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

#[cfg(test)]
type ReplayRetention = BTreeMap<usize, Vec<typed::lane::Lane>>;

#[cfg(test)]
thread_local! {
    static RETENTION_TRACE: RefCell<Option<ReplayRetention>> = const { RefCell::new(None) };
}

#[cfg(test)]
fn observe_retention(roots: impl Iterator<Item = usize>, condition: &typed::lane::Lane) {
    RETENTION_TRACE.with_borrow_mut(|trace| {
        if let Some(trace) = trace {
            for root in roots {
                trace.entry(root).or_default().push(condition.clone());
            }
        }
    });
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
                        #[cfg(test)]
                        observe_retention(roots.iter().copied(), &possible);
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
                        return Err(checker.diagnostics.internal_error(
                            "Executed permission has an unprojectable call prerequisite",
                        ));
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

pub(super) fn visit_entry_identities<E>(
    congruence: &ProjectionCongruence,
    remaining: &[Predicate],
    literals: &mut Vec<typed::guard::Literal>,
    visit: &mut impl FnMut(&[typed::guard::Literal], &GuardFacts) -> Result<(), E>,
) -> Result<(), E> {
    let Some(facts) = congruence.close(literals) else {
        return Ok(());
    };
    let Some((&predicate, remaining)) = remaining.split_first() else {
        return visit(literals, &facts);
    };
    if facts.meaning(predicate).is_some() {
        return visit_entry_identities(congruence, remaining, literals, visit);
    }
    for truth in [false, true] {
        literals.push((predicate, truth));
        visit_entry_identities(congruence, remaining, literals, visit)?;
        literals.pop();
    }
    Ok(())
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
                        if equal_alternative && self.entry_sharing(function, facts).is_none() {
                            return Ok(());
                        }
                        if aliases.is_empty() && !equal_alternative {
                            return Ok(());
                        }
                        visit(ValidationEntry {
                            aliases: &aliases,
                            identity: facts,
                            equal_alternative,
                        })
                    },
                )
            })?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(in super::super) fn evaluate_with_retention_trace(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
    ) -> Result<(typed::TypedCallAllocationFacts, ReplayRetention), BorrowCheckError> {
        RETENTION_TRACE.with_borrow_mut(|trace| {
            assert!(trace.is_none(), "nested replay retention trace");
            *trace = Some(BTreeMap::new());
        });
        let replay = self.evaluate_canonical(checker, function);
        let trace = RETENTION_TRACE.with_borrow_mut(|trace| trace.take().unwrap());
        replay.map(|facts| (facts, trace))
    }

    pub(in super::super) fn evaluate_canonical(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
    ) -> Result<typed::TypedCallAllocationFacts, BorrowCheckError> {
        let mut may_retain = BTreeSet::new();
        let mut trace = LinearTrace::default();
        let context = checker.transfer_context(function.id);
        let has_mutable_formals = checker.public_call_summaries[&function.id]
            .parameters
            .iter()
            .any(|parameter| parameter.access == PublicCallParameterAccess::Mutable);
        let signatures = checker.call_signatures();
        let authored_exits = self.authored.declaration().is_some();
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
                        || summary.allocation_declaration.as_ref().is_some_and(|seal| {
                            facts.may_retain.iter().any(|root| {
                                seal.executed_retention.get(root).is_some_and(|condition| {
                                    condition.structural_reach() != Some(true)
                                })
                            })
                        })
                })
            });
        let mut lanes = [Vec::new(), Vec::new()];
        let mut permissions = BTreeSet::new();
        let mut roles = Vec::new();
        for &support in &self.replay_supports {
            let observations = self.observations.get(&support);
            let wrappers = observations.map_or(&[][..], |entry| entry.wrappers.as_slice());
            let mut identities = observations.map_or(&[][..], |entry| entry.identities.as_slice());
            let mut scoped_values = ScopedValuePorts::new();
            let prepared = self
                .linear
                .as_ref()
                .map(|plan| {
                    self.prepare_linear_calls(
                        checker,
                        function,
                        plan,
                        support,
                        &mut identities,
                        (needs_reach || authored_exits).then_some(&mut scoped_values),
                    )
                })
                .transpose()?;
            let family_occurrences =
                authored_exits.then(|| self.authored_family_occurrences(support, identities));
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
            let mut support_lanes = [typed::lane::Lane::Bottom, typed::lane::Lane::Bottom];
            visit_entry_roles(wrappers, &mut roles, &mut |roles| {
                let projection = self.project_entry(checker, function, support, roles)?;
                let projected = &projection.layout;
                let mut literals = roles
                    .iter()
                    .map(|&(port, _, role)| (Predicate::Role(port, role), true))
                    .collect();
                visit_entry_identities(
                    &self.congruence,
                    identities,
                    &mut literals,
                    &mut |literals, facts| {
                        #[cfg(feature = "benchmark_counters")]
                        add_frontend_counter(FrontendCounter::BorrowEntryGuardPresentations, 1);
                        let guard = Guard::new(literals.iter().copied()).expect("feasible guard");
                        let (entry, entries) = self.seed_support(
                            checker,
                            function,
                            &projection,
                            facts,
                            family_occurrences.as_deref(),
                        )?;
                        let mut entry_allocations = FxHashMap::default();
                        for (port, entry) in &entries {
                            for value in &entry.value.values {
                                entry_allocations.entry(value.id).or_insert(*port);
                            }
                        }
                        let entry_views = if family_occurrences
                            .as_ref()
                            .is_some_and(|occurrences| !occurrences.is_empty())
                            || facts.allocation_members().next().is_some()
                        {
                            EntryValueViews::new(&entry, &entries)
                        } else {
                            EntryValueViews::default()
                        };
                        let cuts =
                            authored_exits.then(|| RefCell::new(transfer::AuthoredCuts::default()));
                        let (permission_entries, replay_entry) = self.event_entries(
                            &context,
                            function,
                            projected,
                            &entry,
                            &entries,
                            has_mutable_formals,
                            (needs_reach || authored_exits).then_some((
                                &guard,
                                facts,
                                &scoped_values,
                                cuts.as_ref(),
                            )),
                        )?;
                        let effects = RefCell::new(BTreeMap::new());
                        let predecessor = exports_entry_edits.then(|| entry.clone());
                        let execution = transfer::SparseExecution {
                            entry: replay_entry.as_ref(),
                            permissions: (!permission_entries.is_empty())
                                .then_some(&permission_entries),
                        };
                        let replay = prepared.as_ref().map(|projected_calls| {
                            transfer::SparseReplayOverrides {
                                projected_calls,
                                statement_effects: &effects,
                            }
                        });
                        let (plain_exits, authored, retained, executed) = if authored_exits {
                            let result = checker.evaluate_authored_sparse_support(
                                &context, function, entry, projected, execution, replay,
                            )?;
                            (
                                None,
                                Some(result.exits),
                                result.retained,
                                result.permissions,
                            )
                        } else {
                            let result = checker.evaluate_sparse_support(
                                &context, function, entry, projected, execution, replay,
                            )?;
                            (
                                Some(result.exits),
                                None,
                                result.retained,
                                result.permissions,
                            )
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
                                let returning = |condition| {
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
                                    events
                                        .retained
                                        .entry(returning(condition))
                                        .or_default()
                                        .extend(roots.into_iter().filter_map(|index| {
                                            self.transfer
                                                .parameters
                                                .get(&projected.local_ids[index])
                                                .copied()
                                        }));
                                }
                                for (key, targets) in effects.permissions {
                                    events.permissions.entry(key).or_default().extend(
                                        targets.into_iter().map(|target| {
                                            typed::PermissionRequirement {
                                                target,
                                                guard: guard.clone(),
                                                prefix: None,
                                            }
                                        }),
                                    );
                                }
                                for (condition, caller) in effects.returning_conditions {
                                    let caller = ReplayReach::from_lane(returning(None))
                                        .append_reach(caller);
                                    let live =
                                        events.returning_conditions.entry(condition).or_insert(
                                            ReplayReach::Condition(typed::lane::Lane::Bottom),
                                        );
                                    *live = live.union(caller);
                                }
                                if effects.returns
                                    && let Some(after) = &mut events.after_call
                                {
                                    let continuation = ReplayReach::from_lane(returning(None))
                                        .append_reach(effects.continuation);
                                    *after = after.union(continuation);
                                }
                            }
                        }
                        let formal = |index: usize| {
                            self.transfer
                                .parameters
                                .get(&projected.local_ids[index])
                                .copied()
                        };
                        #[cfg(test)]
                        if RETENTION_TRACE.with_borrow(Option::is_some) {
                            observe_retention(
                                retained.iter().copied().filter_map(formal),
                                &typed::lane::Lane::guarded(guard.clone(), Default::default()),
                            );
                        }
                        may_retain.extend(retained.into_iter().filter_map(formal));
                        for (key, targets) in executed {
                            debug_assert!(key.foreign.is_none());
                            debug_assert!(!key.local.has_unknown());
                            let prefix = key.local.possible_lane().cloned();
                            permissions.extend(targets.into_iter().map(|target| {
                                typed::PermissionRequirement {
                                    target,
                                    guard: guard.clone(),
                                    prefix: prefix.clone(),
                                }
                            }));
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
                            #[cfg(feature = "benchmark_counters")]
                            if authored_exits {
                                add_frontend_counter(
                                    FrontendCounter::BorrowAuthoredExitAttempts,
                                    1,
                                );
                            }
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
                                    let varying = captured
                                        .values
                                        .len()
                                        .max(captured.alternatives.len())
                                        .max(captured.occurrences().len())
                                        > 1;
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
                                    let (values, views, occurrences) =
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
                                        occurrences,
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
                                entry_ports: &self.ports,
                                cuts: cuts.as_ref(),
                                entry_allocations: &entry_allocations,
                                entry_views: &entry_views,
                                retained: FxHashMap::default(),
                                loans: Vec::new(),
                                uncovered: BTreeMap::new(),
                                post: typed::Post::default(),
                                unproved: None,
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
                                        if row.state.has_binding_alternatives() {
                                            return self.visit_entry_binding_rows(
                                                function,
                                                projected,
                                                entry,
                                                row,
                                                self.ports_by_support
                                                    .get(support.0 as usize)
                                                    .map_or(&[][..], Vec::as_slice),
                                                &mut |row| {
                                                    selected.push(row.finish()?);
                                                    Ok(())
                                                },
                                            );
                                        }
                                    }
                                    selected.push(row.finish()?);
                                    Ok(())
                                },
                            )?;
                            Ok(())
                        };
                        let returning = |alternatives| {
                            typed::lane::Lane::guarded(
                                guard.clone(),
                                typed::lane::Product::new(vec![typed::lane::Component {
                                    support,
                                    alternatives,
                                }])
                                .expect("one projected support"),
                            )
                        };
                        let mut alternatives = [Vec::new(), Vec::new()];
                        if let Some(exits) = plain_exits {
                            for (block, states) in exits {
                                for exit in states {
                                    visit_exit(block, exit.state, &mut alternatives)?;
                                }
                            }
                        }
                        if let Some(exits) = authored {
                            // Only identical complete posts share reach. In
                            // particular, do not join edits from different arms
                            // before attaching their conditions.
                            let mut posts = [BTreeMap::new(), BTreeMap::new()];
                            for (block, states) in exits {
                                for exit in states {
                                    visit_exit(block, exit.state, &mut alternatives)?;
                                    for (posts, alternatives) in
                                        posts.iter_mut().zip(&mut alternatives)
                                    {
                                        for post in alternatives.drain(..) {
                                            posts
                                                .entry(post)
                                                .and_modify(|known: &mut ReplayReach| {
                                                    let union = known.union(exit.reach.clone());
                                                    #[cfg(feature = "benchmark_counters")]
                                                    if *known != union {
                                                        add_frontend_counter(
                                                            FrontendCounter::BorrowAuthoredExitReachGrowth,
                                                            1,
                                                        );
                                                    }
                                                    *known = union;
                                                })
                                                .or_insert_with(|| {
                                                    #[cfg(feature = "benchmark_counters")]
                                                    add_frontend_counter(
                                                        FrontendCounter::BorrowAuthoredExitReachGrowth,
                                                        1,
                                                    );
                                                    exit.reach.clone()
                                                });
                                        }
                                    }
                                }
                            }
                            let entry = replay_entry.as_ref().expect("authored entry");
                            for (lane, posts) in support_lanes.iter_mut().zip(posts) {
                                let mut by_condition = BTreeMap::<_, Vec<_>>::new();
                                for (post, reach) in posts {
                                    let condition = reach
                                        .permission_prefix(entry.ports, entry.congruence, Some(&entry.seeded))
                                        .map_err(|()| {
                                            context.diagnostics.internal_error(
                                                "Cannot prove the residual condition of an authored borrow exit",
                                            )
                                        })?;
                                    if let Some(condition) = condition {
                                        #[cfg(feature = "benchmark_counters")]
                                        add_frontend_counter(
                                            FrontendCounter::BorrowAuthoredExitPosts,
                                            1,
                                        );
                                        by_condition.entry(condition).or_default().push(post);
                                    }
                                }
                                for (condition, alternatives) in by_condition {
                                    let row = returning(alternatives);
                                    let row = if condition.structural_reach() == Some(true) {
                                        row
                                    } else {
                                        typed::lane::Lane::compose_supports(vec![row, condition])
                                    };
                                    *lane = lane.union(&row);
                                }
                            }
                        }
                        for (lane, alternatives) in support_lanes.iter_mut().zip(alternatives) {
                            if !alternatives.is_empty() {
                                *lane = lane.union(&returning(alternatives));
                            }
                        }
                        Ok::<(), BorrowCheckError>(())
                    },
                )
            })?;
            for (lane, projected) in lanes.iter_mut().zip(support_lanes) {
                lane.push(projected);
            }
        }
        trace.finish(
            checker,
            &self.ports,
            &self.congruence,
            &mut may_retain,
            &mut permissions,
        )?;
        let [success, error] = lanes.map(typed::lane::Lane::compose_supports);
        Ok(typed::TypedCallAllocationFacts {
            ports: self.ports.clone(),
            support_count: self.support_count,
            success,
            error,
            may_retain: may_retain.into_iter().collect(),
            permissions: permissions.into_iter().collect(),
        })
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
        replay_facts: Option<(
            &Guard,
            &'a GuardFacts,
            &'a ScopedValuePorts,
            Option<&'a RefCell<transfer::AuthoredCuts>>,
        )>,
    ) -> Result<
        (
            transfer::PermissionEntries,
            Option<transfer::ReplayEntry<'a>>,
        ),
        BorrowCheckError,
    > {
        use state::allocation_layer::identity::CellId;
        let mut replay =
            replay_facts.map(
                |(guard, facts, scoped_values, cuts)| transfer::ReplayEntry {
                    cuts,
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
                },
            );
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
                    let occurrence = if state.has_authored_occurrences() {
                        let authored = match entry.value.occurrences() {
                            [row] => row.view,
                            _ => None,
                        };
                        authored.filter(|&view| state.entry_view_source(view) == Some(port.0))
                    } else if let [view] = entry.value.views.as_slice()
                        && *view == state.entry_view_id(port.0)
                    {
                        Some(*view)
                    } else {
                        None
                    };
                    if let Some(view) = occurrence {
                        if mutable {
                            result.views.insert(view, port);
                        }
                        if let Some(replay) = &mut replay {
                            replay.views.insert(view, port);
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

    fn authored_family_occurrences(
        &self,
        support: SupportId,
        identities: &[Predicate],
    ) -> Vec<PortId> {
        let in_family = |port: PortId| {
            matches!(&self.ports[port.0 as usize], EntryPort::Value { path, .. }
                if path.iter().any(|field| field.is_collapsed()))
        };
        let mut occurrences: Vec<_> = self
            .ports_by_support
            .get(support.0 as usize)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&port| in_family(port))
            .collect();
        if !occurrences.is_empty() {
            // Distinct predecessors still supply exact occurrences. Seed the
            // ordinary entry paths that may be installed into the family as
            // well as the collapsed paths of its predecessor members.
            for &test in identities {
                if let Predicate::Equal(IdentityKind::Allocation, left, right) = test
                    && (in_family(left) || in_family(right))
                {
                    occurrences.extend([left, right]);
                }
            }
            occurrences.sort_unstable();
            occurrences.dedup();
        }
        occurrences
    }

    fn seed_support(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
        projection: &EntryProjection<'_>,
        facts: &GuardFacts,
        family_occurrences: Option<&[PortId]>,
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
        if family_occurrences.is_some() {
            state.track_authored_occurrences();
        }
        state.track_family_resets();
        let view = projected.block_view(function.entry).operations;
        if let Some(family_occurrences) = family_occurrences {
            self.seed_authored_entry_allocations(
                checker,
                function,
                view,
                &mut state,
                facts,
                family_occurrences,
            )?;
        } else {
            self.seed_entry_allocations(checker, function, view, &mut state, facts)?;
        }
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
    /// the authored pairs: projection or a third port can induce equality.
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
        self.seed_entry_allocations_for::<false>(checker, function, view, state, facts, &[])
    }

    #[inline(never)]
    fn seed_authored_entry_allocations(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
        view: OperationView<'_>,
        state: &mut BorrowState,
        facts: &GuardFacts,
        family_occurrences: &[PortId],
    ) -> Result<bool, BorrowCheckError> {
        let shared = self.seed_entry_allocations_for::<true>(
            checker,
            function,
            view,
            state,
            facts,
            family_occurrences,
        )?;
        if !family_occurrences.is_empty() {
            self.seed_family_peer_projections(checker, function, view, state, family_occurrences)?;
        }
        Ok(shared)
    }

    fn seed_family_peer_projections(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
        view: OperationView<'_>,
        state: &mut BorrowState,
        peers: &[PortId],
    ) -> Result<(), BorrowCheckError> {
        for (index, port) in self.ports.iter().enumerate() {
            let EntryPort::Value { parameter, path } = port else {
                continue;
            };
            let Some((_, holder_path)) = path.split_last() else {
                continue;
            };
            if !peers.iter().any(|peer| {
                matches!(
                    &self.ports[peer.0 as usize],
                    EntryPort::Value { parameter: formal, path: prefix }
                        if formal == parameter && holder_path.starts_with(prefix)
                )
            }) {
                continue;
            }
            let entry = capture_entry_value(checker, function, view, state, *parameter, path)?;
            let Some(address) = entry.address else {
                continue;
            };
            let [CellId::Projected(holder, field)] = address.cells() else {
                continue;
            };
            let [parent] = address.holder_views() else {
                continue;
            };
            let [payload] = entry.value.values.as_slice() else {
                continue;
            };
            // A collapsed path and its peer can share one predecessor
            // cell. Add the peer's route without changing the payload
            // already selected for that cell by the guard.
            if address.may_coverage() == Coverage::Complete
                && state
                    .boundary_cell_occurrences(CellId::Projected(*holder, *field))
                    .iter()
                    .any(|row| row.seeded)
            {
                let child = state.entry_view_id(index as u32);
                state.add_view_member(child, payload.id);
                state.seed_authored_projection(*parent, *field, child);
            }
        }
        Ok(())
    }

    fn seed_entry_allocations_for<const AUTHORED: bool>(
        &self,
        checker: &BorrowChecker<'_>,
        function: &HirFunction,
        view: OperationView<'_>,
        state: &mut BorrowState,
        facts: &GuardFacts,
        family_occurrences: &[PortId],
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
        let mut ancestor_occurrences = BTreeSet::new();
        if AUTHORED {
            // Seed parents before children, including named peers of a
            // family member. The child route is projected from its actual
            // parent, even where a guard equates two physical allocations.
            for (path, parameter) in equal_values
                .iter()
                .map(|&(path, parameter, _, _)| (path, parameter))
                .chain(family_occurrences.iter().map(|port| {
                    let EntryPort::Value { parameter, path } = &self.ports[port.0 as usize] else {
                        unreachable!("only entry values can be family occurrences")
                    };
                    (path.as_ref(), *parameter)
                }))
            {
                for length in 0..=path.len() {
                    let coordinate = EntryPort::Value {
                        parameter,
                        path: path[..length].into(),
                    };
                    if let Ok(index) = self.ports.binary_search(&coordinate) {
                        let port = PortId(index as u32);
                        if facts.allocation_members().all(|(member, _)| member != port) {
                            ancestor_occurrences.insert(port);
                        }
                    }
                }
            }
            for &port in &ancestor_occurrences {
                let EntryPort::Value { parameter, path } = &self.ports[port.0 as usize] else {
                    unreachable!("only entry values can be ancestor occurrences")
                };
                equal_values.push((path.as_ref(), *parameter, port, port));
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
            // A collapsed entry path names a predecessor representative, not
            // a singleton writable member. Seed it through the symbolic
            // holder even when that position cannot be strongly updated.
            let family_cell = match address.cells() {
                [cell @ CellId::Projected(..)]
                    if AUTHORED
                        && path.iter().any(|field| field.is_collapsed())
                        && address.may_coverage() == Coverage::Complete =>
                {
                    Some(*cell)
                }
                _ => None,
            };
            let seed_cell = family_cell.or_else(|| address.definite());
            let singleton = if AUTHORED && ancestor_occurrences.contains(&port) {
                let [stored] = entry.value.values.as_slice() else {
                    continue;
                };
                if seed_cell.is_none() {
                    continue;
                }
                Some(stored.id)
            } else {
                None
            };
            let occurrence = AUTHORED.then(|| state.entry_view_id(port.0));
            if let Some(view) = occurrence
                && let (Some(CellId::Projected(_, key)), [holder]) =
                    (seed_cell, address.holder_views())
            {
                state.seed_authored_projection(*holder, key, view);
            }
            if let Some(cell) = seed_cell {
                if seeded.contains(&cell) {
                    continue;
                }
                seeded.push(cell);
            }
            let allocation = singleton.unwrap_or_else(|| state.entry_allocation_id(leader.0));
            let view = state.entry_view_id(port.0);
            state.add_view_member(view, allocation);
            let mut value = CapturedValue::fresh(allocation);
            value.views.push(view);
            if AUTHORED {
                value.extend_occurrences(std::iter::once(ViewedValue {
                    value: ValueAlt::plain(ValueKind::Allocation(StoredValue {
                        id: allocation,
                        writable: true,
                    })),
                    view: occurrence,
                    derivation: None,
                    seeded: !path.is_empty(),
                    read_from: None,
                    family_once: path
                        .last()
                        .is_some_and(|field| field.is_collapsed())
                        .then_some(false),
                }));
            }
            value.restrict_permission(!path.is_empty() && shared.contains(&leader));
            if let Some(CellId::Projected(holder, key)) = family_cell {
                state.seed_authored_family_path(holder, key, &value);
            } else {
                state.seed_entry_cell(
                    &TypedStore::replace_cells(address, value).with_explicit_slot_payload(),
                );
            }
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
        if let Some(plan) = &self.linear {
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
            // Narrowing does not distribute over a join. Keep the authored edge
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
            if self.function.linear.is_some() || coordinates.scheduled_positions.is_empty() {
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
                .linear
                .as_ref()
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
