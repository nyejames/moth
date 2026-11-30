//! Rebase immutable donor witnesses at the caller's demanded dispatch frontier.

mod effects;
mod fresh;
mod loads;

use super::super::{join_selectors, outcome_slot};
use super::{
    BoundaryWrites, DemandBuilder, IndexedPlace, InlineVec, Origin, ResultDemand, ValuePredecessor,
    Wanted,
};
use crate::compiler_frontend::analysis::borrow_checker::return_alias::index::{
    AuthoredEvidence, CallContinuation, IndexedSite,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::collection::CallStorage;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirValueId};
use crate::compiler_frontend::instrumentation::AuthoredCounter;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::public_call_summary::{CallField, typed};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use typed::{
    BindingPost, CellPost, Derivation, EntryPort, FamilyPost, ObjectRef, OpaqueClause,
    OpaqueDestination, OpaqueSource, OutputPort, PathAccess, PortId, ReachBound,
    ReceiverDependency, ScalarSource, ScalarSourceBound, ValueRef, ValueSource,
    declaration::AllocationDeclaration,
    guard::{Guard, GuardFacts, IdentityKind, Predicate, ProjectionCongruence},
    lane::{Lane, Product},
};

use effects::edited_locations;
pub(super) use effects::{BindingDemand, DispatchEffects};
pub(super) use fresh::{FreshProof, retained_identity};
use loads::SelectedLoad;

enum EffectDemand<'a> {
    Load(&'a IndexedPlace),
    Edit(OutputPort),
}

enum ActualAddress {
    Whole(usize),
    Projected(PortId),
}

impl EffectDemand<'_> {
    fn matches(&self, output: &OutputPort) -> bool {
        match self {
            // Only the selected predecessor determines whether an edited
            // holder aliases the load, not its formal spelling.
            Self::Load(_) => true,
            Self::Edit(location) => location == output,
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Certificate {
    Value(ValueRef),
    CutEntry(ValueRef),
    Opaque(OpaqueClause),
    Cell(CellPost),
    Binding(BindingPost),
    Family(FamilyPost, Vec<ObjectRef>),
    Fresh(FreshProof),
    Covered(Box<Certificate>, OpaqueClause),
}

type OperandDemand = (IndexedSite, ResultDemand);
type OperandRow = (Lane, InlineVec<ValueRef>);
type OperandRoutes = Arc<Vec<OperandRow>>;
type OperandQueries = FxHashMap<(IndexedSite, Vec<OperandDemand>), Option<OperandRoutes>>;

struct RouteCoordinates<'a> {
    demands: &'a [OperandDemand],
    values: &'a [ValueRef],
    missing: Option<OperandDemand>,
    split: bool,
    compare: Option<Predicate>,
}

#[derive(Default)]
pub(super) struct DispatchFrontier {
    declarations: BTreeMap<usize, Arc<AllocationDeclaration>>,
    effectful: BTreeSet<usize>,
    has_indirect_writers: bool,
    pub(super) has_opaque_binding_writers: bool,
    statements: BTreeMap<u32, Vec<(usize, usize)>>,
    invokes: BTreeMap<BlockId, usize>,
    certificates: BTreeMap<Arc<Certificate>, usize>,
    by_id: Vec<Arc<Certificate>>,
    pub(super) effects: DispatchEffects,
    entry_coordinates: OperandQueries,
    pub(super) load_observations: BTreeSet<Predicate>,
    pub(super) conditioned_reach: bool,
}

impl DispatchFrontier {
    pub(super) fn statement_before(&self, at: IndexedSite) -> Option<(usize, usize)> {
        let calls = self.statements.get(&at.0)?;
        let index = calls
            .partition_point(|&(site, _)| site < at.1)
            .checked_sub(1)?;
        calls.get(index).copied()
    }

    pub(super) fn invoke(&self, block: BlockId) -> Option<usize> {
        self.invokes.get(&block).copied()
    }

    pub(super) fn intern(&mut self, certificate: Certificate) -> Wanted {
        let key = if let Some(&key) = self.certificates.get(&certificate) {
            key
        } else {
            let certificate = Arc::new(certificate);
            let key = self.by_id.len();
            self.by_id.push(Arc::clone(&certificate));
            self.certificates.insert(certificate, key);
            key
        };
        Wanted::Source(Origin::Certified(key))
    }

    pub(super) fn certificate(&self, key: usize) -> &Certificate {
        &self.by_id[key]
    }
}

pub(super) fn and_reach(left: &Lane, right: Lane) -> Lane {
    match (left, &right) {
        (Lane::Bottom, _) | (_, Lane::Bottom) => return Lane::Bottom,
        (Lane::Returning(product), _) if product.components().is_empty() => return right,
        (_, Lane::Returning(product)) if product.components().is_empty() => return left.clone(),
        _ if *left == right => return right,
        _ => {}
    }
    let mut factors = BTreeSet::new();
    left.visit_factors(|factor| {
        factors.insert(factor.clone());
    });
    right.visit_factors(|factor| {
        factors.insert(factor.clone());
    });
    Lane::compose_supports(factors.into_iter().collect())
}

impl DemandBuilder<'_, '_> {
    fn dispatch_declaration(
        &self,
        target: &CallTarget,
        pending_authored: Option<&FxHashSet<FunctionId>>,
    ) -> Result<Option<Arc<AllocationDeclaration>>, AuthoredCounter> {
        match target {
            CallTarget::Local(id) => match self.callees.get(id).map(|callee| &callee.authored) {
                Some(AuthoredEvidence::Supported(declaration)) => Ok(Some(Arc::clone(declaration))),
                Some(AuthoredEvidence::Unsupported) => {
                    Err(AuthoredCounter::DispatchUnsupportedLocal)
                }
                Some(AuthoredEvidence::NotApplicable) => {
                    // No allocation ports does not certify an empty callee effect.
                    Err(AuthoredCounter::DispatchNotApplicable)
                }
                None | Some(AuthoredEvidence::Pending) => {
                    // An out-of-scope Pending provider cannot justify a partial proof.
                    if pending_authored.is_some_and(|pending| pending.contains(id)) {
                        Ok(None)
                    } else {
                        Err(AuthoredCounter::DispatchUnselectedLocal)
                    }
                }
            },
            CallTarget::CrossModule(_) => self
                .checker
                .call_signatures()
                .summary(target)
                .and_then(|summary| summary.allocation_declaration.clone())
                .map(Some)
                .ok_or(AuthoredCounter::MissingDispatchDeclaration),
            _ => Err(AuthoredCounter::DispatchUnsupportedTarget),
        }
    }

    pub(super) fn authored_dispatches(
        &self,
        pending_authored: Option<&FxHashSet<FunctionId>>,
    ) -> Option<DispatchFrontier> {
        let mut frontier = DispatchFrontier::default();
        for (position, call) in self.snapshot.calls.iter().enumerate() {
            if matches!(CallStorage::for_target(call.target), CallStorage::Get) {
                continue;
            }
            if super::family::append_member(call.target).is_some() {
                if call.continuation != CallContinuation::Statement {
                    return AuthoredCounter::NonStatementAppend.unsupported();
                }
                continue;
            }
            match self.dispatch_declaration(call.target, pending_authored) {
                Ok(Some(declaration)) => {
                    let arms = match call.continuation {
                        CallContinuation::Statement => &declaration.outcome_reach[..1],
                        CallContinuation::Invoke => &declaration.outcome_reach[..],
                        CallContinuation::Never => &[][..],
                    };
                    frontier.conditioned_reach |=
                        arms.iter().any(|arm| arm.structural_reach() != Some(true));
                    let mut effectful = !declaration.permissions.is_empty()
                        || !declaration.executed_retention.is_empty();
                    for post in declaration
                        .boundary
                        .iter()
                        .flatten()
                        .flat_map(|component| &component.alternatives)
                        .map(|witness| &witness.post)
                    {
                        let changes_cells = !post.cells.is_empty() || !post.bindings.is_empty();
                        frontier.has_indirect_writers |= changes_cells || !post.families.is_empty();
                        effectful |= changes_cells || !post.families.is_empty();
                        for cut in post.coverage.clauses() {
                            frontier.has_opaque_binding_writers |= matches!(
                                cut.destination,
                                OpaqueDestination::Location(OutputPort::Binding(_))
                            );
                            let changes_cells = matches!(
                                cut.destination,
                                OpaqueDestination::Location(
                                    OutputPort::Cell(_) | OutputPort::Binding(_)
                                ) | OpaqueDestination::WritableReach(_)
                            );
                            frontier.has_indirect_writers |= changes_cells;
                            effectful |= changes_cells
                                || matches!(
                                    cut.destination,
                                    OpaqueDestination::Location(OutputPort::Family(_))
                                );
                        }
                    }
                    if effectful {
                        frontier.effectful.insert(position);
                    }
                    frontier.declarations.insert(position, declaration);
                }
                Ok(None) => frontier.conditioned_reach = true,
                Err(reason) => return reason.unsupported(),
            }
            match call.continuation {
                CallContinuation::Statement => {
                    frontier
                        .statements
                        .entry(call.site.0)
                        .or_default()
                        .push((call.site.1, position));
                }
                CallContinuation::Invoke => {
                    frontier.invokes.insert(BlockId(call.site.0), position);
                }
                CallContinuation::Never => {}
            }
        }
        Some(frontier)
    }

    pub(super) fn substitute_dispatch(
        &mut self,
        frontier: &mut DispatchFrontier,
        writes: &BoundaryWrites,
        position: usize,
        arm: usize,
        uses: InlineVec<Wanted>,
    ) -> Option<Vec<(Lane, InlineVec<Wanted>)>> {
        let Some(declaration) = frontier.declarations.get(&position).cloned() else {
            return Some(Vec::new());
        };
        let rows = self
            .with_dispatch_routes(
                writes,
                frontier,
                position,
                &declaration,
                |route, entered| {
                    let mut rows = route.substitute_guarded(&uses, arm, entered)?;
                    for (reach, _) in &mut rows {
                        *reach = and_reach(entered, std::mem::replace(reach, Lane::Bottom));
                    }
                    rows.retain(|(reach, _)| reach.can_return());
                    if route.coordinates.split {
                        route.check_operands_on_prefix(&mut rows);
                    }
                    Some(rows)
                },
            )
            .or_else(|| AuthoredCounter::DispatchSubstitute.unsupported())?;
        let mut rows = rows.into_iter();
        let mut first = rows.next().unwrap_or_default();
        first.extend(rows.flatten());
        Some(first)
    }

    fn with_dispatch_routes<T>(
        &mut self,
        writes: &BoundaryWrites,
        frontier: &mut DispatchFrontier,
        position: usize,
        declaration: &AllocationDeclaration,
        mut visit: impl FnMut(&mut DispatchRoute<'_, '_, '_, '_>, &Lane) -> Option<T>,
    ) -> Option<Vec<T>> {
        let site = self.snapshot.calls[position].site;
        let empty = (Lane::Returning(Product::default()), InlineVec::Empty);
        let mut demands = Vec::new();
        let mut rows: Option<OperandRoutes> = None;
        'retry: loop {
            let mut results = Vec::new();
            for (reach, values) in rows
                .as_deref()
                .map_or(std::slice::from_ref(&empty), Vec::as_slice)
            {
                let mut coordinates = RouteCoordinates {
                    demands: &demands,
                    values,
                    missing: None,
                    split: rows.as_ref().is_some_and(|rows| rows.len() > 1),
                    compare: None,
                };
                let result = visit(
                    &mut DispatchRoute {
                        builder: self,
                        frontier,
                        declaration,
                        position,
                        coordinates: &mut coordinates,
                    },
                    reach,
                );
                if let Some(demand) = coordinates.missing {
                    demands.push(demand);
                    rows = Some(
                        self.resolve_dispatch_operands(writes, frontier, site, &demands)
                            .or_else(|| AuthoredCounter::DispatchOperands.unsupported())?,
                    );
                    continue 'retry;
                }
                results.push(
                    result.or_else(|| AuthoredCounter::DispatchUnresolvedRoute.unsupported())?,
                );
            }
            return Some(results);
        }
    }

    fn resolve_dispatch_operands(
        &mut self,
        writes: &BoundaryWrites,
        frontier: &mut DispatchFrontier,
        site: IndexedSite,
        demands: &[OperandDemand],
    ) -> Option<OperandRoutes> {
        let key = (site, demands.to_vec());
        if let Some(cached) = frontier.entry_coordinates.get(&key) {
            return cached
                .as_ref()
                .cloned()
                .or_else(|| AuthoredCounter::DispatchOperandBackedge.unsupported());
        }
        // A backedge into an in-progress query cannot assume its conclusion.
        frontier.entry_coordinates.insert(key.clone(), None);
        let wanted = demands.iter().map(operand_wanted).collect();
        let mut resolved = Vec::new();
        self.visit_joint_writers(
            writes,
            frontier,
            &Guard::default(),
            site,
            wanted,
            |reach, row| {
                resolved.push((reach, row));
            },
        )
        .or_else(|| AuthoredCounter::DispatchOperandWriters.unsupported())?;
        let mut rows = Vec::with_capacity(resolved.len());
        for (reach, row) in resolved {
            let values = row
                .into_iter()
                .map(|wanted| self.dispatch_operand_value(frontier, wanted))
                .collect::<Option<_>>()
                .or_else(|| AuthoredCounter::DispatchOperandValue.unsupported())?;
            rows.push((reach, values));
        }
        let rows = Arc::new(rows);
        frontier
            .entry_coordinates
            .insert(key, Some(Arc::clone(&rows)));
        Some(rows)
    }

    pub(super) fn dispatch_operand_value(
        &self,
        frontier: &DispatchFrontier,
        wanted: Wanted,
    ) -> Option<ValueRef> {
        match wanted {
            Wanted::Source(Origin::Certified(key)) => match frontier.certificate(key) {
                Certificate::Value(value) | Certificate::CutEntry(value)
                    if entry_value_port(value).is_some() =>
                {
                    Some(value.clone())
                }
                _ => None,
            },
            Wanted::Source(origin @ Origin::Entry(..)) => self.authored_exact_value(origin, false),
            _ => None,
        }
    }

    pub(super) fn check_dispatch_operands(
        &self,
        frontier: &DispatchFrontier,
        uses: &mut [Wanted],
    ) -> bool {
        for index in 0..uses.len() {
            let Wanted::RouteCheck { operand, expected } = uses[index] else {
                continue;
            };
            if !uses[operand].resolved() {
                continue;
            }
            let wanted = std::mem::replace(&mut uses[operand], Wanted::Source(Origin::Preserve));
            let Some(value) = self.dispatch_operand_value(frontier, wanted) else {
                return false;
            };
            if frontier.certificate(expected) != &Certificate::Value(value) {
                return false;
            }
            uses[index] = Wanted::Source(Origin::Preserve);
        }
        true
    }
}

impl DispatchRoute<'_, '_, '_, '_> {
    #[inline]
    fn rejected<T>(&self, site: AuthoredCounter) -> Option<T> {
        if self.coordinates.missing.is_some() || self.coordinates.compare.is_some() {
            // A missing coordinate requests a replay of this visit, not a rejection.
            return None;
        }
        site.unsupported()
    }

    fn substitute_guarded(
        &mut self,
        uses: &InlineVec<Wanted>,
        arm: usize,
        entered: &Lane,
    ) -> Option<Vec<(Lane, InlineVec<Wanted>)>> {
        let congruence = ProjectionCongruence::new(&self.builder.ports);
        let mut pending = vec![Guard::default()];
        let mut rows = Vec::new();
        while let Some(guard) = pending.pop() {
            let Some(facts) = congruence.close(guard.literals()) else {
                continue;
            };
            let presentation = Lane::guarded(guard.clone(), Product::default());
            let entry_reach = and_reach(entered, presentation.clone());
            if !entry_reach.has_compatible_reach(&self.builder.ports, &congruence) {
                continue;
            }
            let result = self.substitute(uses, arm, &facts, &entry_reach, &congruence);
            if let Some(predicate) = self.coordinates.compare.take() {
                for truth in [false, true] {
                    if let Some(guard) =
                        Guard::new(guard.literals().iter().copied().chain([(predicate, truth)]))
                    {
                        pending.push(guard);
                    }
                }
                continue;
            }
            rows.extend(
                result?
                    .into_iter()
                    .map(|(reach, choice)| (and_reach(&presentation, reach), choice)),
            );
        }
        Some(rows)
    }

    fn compare_load_address(&mut self, facts: &GuardFacts, predicate: Predicate) -> Option<bool> {
        if let Some(meaning) = facts.meaning(predicate) {
            return Some(meaning);
        }
        if self.frontier.load_observations.contains(&predicate) {
            self.coordinates.compare = Some(predicate);
            None
        } else {
            AuthoredCounter::DispatchLoadAddress.unsupported()
        }
    }

    fn substitute(
        &mut self,
        uses: &InlineVec<Wanted>,
        arm: usize,
        facts: &GuardFacts,
        entry_reach: &Lane,
        caller_congruence: &ProjectionCongruence,
    ) -> Option<Vec<(Lane, InlineVec<Wanted>)>> {
        let route = self;
        let position = route.position;
        let declaration = route.declaration;
        let congruence = ProjectionCongruence::new(&declaration.ports);
        let reach = route
            .condition(&congruence, &declaration.outcome_reach[arm])
            .or_else(|| route.rejected(AuthoredCounter::DispatchOutcomeCondition))?;
        if !reach.can_return() {
            return Some(Vec::new());
        }
        let mut columns = InlineVec::Empty;
        for (index, wanted) in uses.iter().enumerate() {
            if let Wanted::Source(Origin::Dispatch(dispatch, slot, place, read_only)) = wanted
                && *dispatch == position
                && usize::from(slot.is_none()) == arm
            {
                let outcome = outcome_slot(*slot);
                let &support = declaration
                    .result_supports
                    .get(&outcome)
                    .or_else(|| AuthoredCounter::DispatchResultSupport.unsupported())?;
                columns.push((support, index, outcome.1, place, *read_only));
            }
        }
        let effect_columns: InlineVec<_> = uses
            .iter()
            .enumerate()
            .filter_map(|(index, wanted)| match wanted {
                Wanted::Value(ResultDemand::Place(place)) | Wanted::Bypassed(place) => route
                    .builder
                    .parameter_indices
                    .contains_key(&place.local)
                    .then_some((index, EffectDemand::Load(place))),
                _ => route
                    .builder
                    .demand_location(route.frontier, wanted)
                    .map(|location| (index, EffectDemand::Edit(location))),
            })
            .collect();

        let mut remaining = columns.len();
        let mut tuples = vec![(reach.clone(), uses.clone())];
        for component in &declaration.boundary[arm] {
            let selected: InlineVec<_> = columns
                .iter()
                .filter_map(|&(support, index, slot, place, read_only)| {
                    component
                        .supports
                        .contains(&support)
                        .then_some((index, slot, place, read_only))
                })
                .collect();
            let mut edited = BTreeSet::new();
            if !effect_columns.is_empty() {
                for witness in &component.alternatives {
                    for output in edited_locations(&witness.post) {
                        let output = output?;
                        if let Some(output) = route
                            .published_output(&witness.post, &output)
                            .or_else(|| route.rejected(AuthoredCounter::DispatchOutput))?
                        {
                            edited.insert(output);
                        }
                    }
                }
            }
            let effects: InlineVec<_> = effect_columns
                .iter()
                .filter(|(_, demand)| edited.iter().any(|output| demand.matches(output)))
                .collect();
            if selected.is_empty() && effects.is_empty() {
                continue;
            }
            remaining -= selected.len();
            let mut alternatives = Vec::new();
            for witness in &component.alternatives {
                count_index_work!(route.builder.counts.joint_attempts += 1);
                let condition = route
                    .condition(&congruence, &witness.condition)
                    .or_else(|| route.rejected(AuthoredCounter::DispatchWitnessCondition))?;
                if !condition.can_return() {
                    continue;
                }
                // Keep every demanded column from this same witness.
                let mut replacements = InlineVec::Empty;
                let mut result_columns = Vec::new();
                for &(index, slot, place, read_only) in &*selected {
                    let alternatives = route
                        .result(
                            &witness.post,
                            slot,
                            place,
                            read_only,
                            |route, port, tail| {
                                let peers = declaration.boundary[arm]
                                    .iter()
                                    .filter(|peer| !std::ptr::eq(*peer, component))
                                    .flat_map(|peer| &peer.alternatives)
                                    .map(|peer| (&peer.post, Some(&peer.condition)));
                                route.check_result_tail(
                                    &congruence,
                                    caller_congruence,
                                    [entry_reach, &reach, &condition],
                                    std::iter::once((&witness.post, None)).chain(peers),
                                    port,
                                    tail,
                                )
                            },
                        )
                        .or_else(|| route.rejected(AuthoredCounter::DispatchResultValue))?;
                    result_columns.push((
                        InlineVec::One(index),
                        SelectedLoad::dispatch_result(alternatives),
                    ));
                }
                for (index, demand) in effects.iter().copied() {
                    let index = *index;
                    let location = match demand {
                        EffectDemand::Load(place) => {
                            // Demands which reach this dispatch for the same
                            // unmodified place read one stored alternative.
                            // Group the columns before expanding any choices.
                            if let Some((columns, _)) = result_columns
                                .iter_mut()
                                .find(|(columns, _)| uses[columns[0]] == uses[index])
                            {
                                columns.push(index);
                                continue;
                            }
                            if let Some(load) = route
                                .load(&witness.post, place, facts)
                                .or_else(|| route.rejected(AuthoredCounter::DispatchLoad))?
                            {
                                // Different spellings can resolve to the same
                                // fixed cell in this caller presentation.
                                if let Some((columns, _)) = result_columns
                                    .iter_mut()
                                    .find(|(_, known)| known.same_fixed_storage(&load))
                                {
                                    columns.push(index);
                                } else {
                                    result_columns.push((InlineVec::One(index), load));
                                }
                            }
                            continue;
                        }
                        EffectDemand::Edit(location) => location,
                    };
                    if let Some(edit) = route
                        .edit(&witness.post, location, facts)
                        .or_else(|| route.rejected(AuthoredCounter::DispatchEdit))?
                    {
                        let replacement = match &uses[index] {
                            Wanted::EntryFamily(demand) => {
                                let Wanted::Source(Origin::Certified(key)) = edit else {
                                    return AuthoredCounter::DispatchFamilyCertificate
                                        .unsupported();
                                };
                                let mut demand = demand.clone();
                                demand
                                    .record_dispatch(key, route.frontier.certificate(key))
                                    .or_else(|| {
                                        AuthoredCounter::DispatchFamilyDemand.unsupported()
                                    })?;
                                Wanted::EntryFamily(demand)
                            }
                            wanted if matches!(location, OutputPort::Binding(_)) => {
                                let Wanted::Source(Origin::Certified(key)) = edit else {
                                    return AuthoredCounter::DispatchBindingCertificate
                                        .unsupported();
                                };
                                BindingDemand::record(wanted, key, route.frontier.certificate(key))
                                    .or_else(|| {
                                        AuthoredCounter::DispatchBindingDemand.unsupported()
                                    })?
                            }
                            wanted if matches!(location, OutputPort::Cell(_)) => {
                                let Wanted::Source(Origin::Certified(key)) = edit else {
                                    return AuthoredCounter::DispatchCellCertificate.unsupported();
                                };
                                super::cell::CellDemand::record(
                                    wanted,
                                    key,
                                    route.frontier.certificate(key),
                                )
                                .or_else(|| AuthoredCounter::DispatchCellDemand.unsupported())?
                            }
                            _ => edit,
                        };
                        replacements.push((index, replacement));
                    }
                }
                let mut joint = vec![replacements];
                for (columns, load) in result_columns {
                    let width = joint.len();
                    count_index_work!(
                        route.builder.counts.joint_attempts +=
                            width * (load.choices.len() + usize::from(load.preserves_entry))
                    );
                    let mut choices = load.choices.into_iter().peekable();
                    while let Some(choice) = choices.next() {
                        // For the predecessor arm keep each column's own
                        // demand. Only the newly selected occurrence is shared.
                        if choices.peek().is_some() || load.preserves_entry {
                            for entry in 0..width {
                                let mut row = joint[entry].clone();
                                for &index in &*columns {
                                    row.push((index, choice.clone()));
                                }
                                joint.push(row);
                            }
                        } else {
                            for row in &mut joint[..width] {
                                for &index in &*columns {
                                    row.push((index, choice.clone()));
                                }
                            }
                        }
                    }
                }
                for replacements in joint {
                    if !alternatives
                        .iter()
                        .any(|(known, prior)| *known == condition && *prior == replacements)
                    {
                        alternatives.push((condition.clone(), replacements));
                    }
                }
            }
            if alternatives.is_empty() {
                return Some(Vec::new());
            }
            let width = tuples.len();
            count_index_work!(route.builder.counts.joint_attempts += width * alternatives.len());
            let mut choices = alternatives.into_iter().peekable();
            while let Some((condition, replacements)) = choices.next() {
                if choices.peek().is_some() {
                    for index in 0..width {
                        let (reach, tuple) = &tuples[index];
                        let mut tuple = tuple.clone();
                        install(&mut tuple, replacements.clone());
                        tuples.push((and_reach(reach, condition.clone()), tuple));
                    }
                } else {
                    for (reach, tuple) in &mut tuples[..width - 1] {
                        *reach = and_reach(reach, condition.clone());
                        install(tuple, replacements.clone());
                    }
                    let (reach, tuple) = &mut tuples[width - 1];
                    *reach = and_reach(reach, condition);
                    install(tuple, replacements);
                }
            }
            tuples.retain(|(condition, _)| condition.can_return());
            if tuples.is_empty() {
                break;
            }
        }
        if remaining == 0 || tuples.is_empty() {
            Some(tuples)
        } else {
            AuthoredCounter::DispatchReturns.unsupported()
        }
    }
}

struct DispatchRoute<'a, 'checker, 'module, 'route> {
    builder: &'a mut DemandBuilder<'checker, 'module>,
    frontier: &'a mut DispatchFrontier,
    declaration: &'a AllocationDeclaration,
    position: usize,
    coordinates: &'a mut RouteCoordinates<'route>,
}

impl DispatchRoute<'_, '_, '_, '_> {
    fn check_operands_on_prefix(&mut self, rows: &mut [(Lane, InlineVec<Wanted>)]) {
        // Repeat only the proof coordinates in the outer tuple. Otherwise a
        // substituted result could pair with a different branch's cell edit.
        for (demand, value) in self.coordinates.demands.iter().zip(self.coordinates.values) {
            let Wanted::Source(Origin::Certified(expected)) =
                self.frontier.intern(Certificate::Value(value.clone()))
            else {
                unreachable!();
            };
            for (_, wanted) in &mut *rows {
                let operand = wanted.len();
                wanted.push(operand_wanted(demand));
                wanted.push(Wanted::RouteCheck { operand, expected });
            }
        }
    }

    fn condition(&mut self, congruence: &ProjectionCongruence, donor: &Lane) -> Option<Lane> {
        match donor.structural_reach() {
            Some(true) => return Some(Lane::Returning(Product::default())),
            Some(false) => return Some(Lane::Bottom),
            None => {}
        }
        let mut factors = Vec::new();
        donor.visit_factors(|factor| factors.push(factor));
        let mut result = Vec::with_capacity(factors.len());
        for factor in factors {
            let mut projected = Lane::Bottom;
            Lane::visit_compatible_guards(
                congruence,
                [factor],
                |_| Ok::<_, ()>(None),
                |path| {
                    #[cfg(feature = "benchmark_counters")]
                    increment_frontend_counter(FrontendCounter::BorrowAuthored(
                        AuthoredCounter::DispatchGuardPaths,
                    ));
                    let mut literals = InlineVec::Empty;
                    for &(predicate, truth) in path {
                        let predicate = self.predicate(predicate).ok_or(())?;
                        if let Predicate::Equal(_, left, right) = predicate
                            && left == right
                        {
                            if !truth {
                                return Ok(());
                            }
                        } else {
                            literals.push((predicate, truth));
                        }
                    }
                    if let Some(guard) = Guard::new(literals) {
                        projected = projected.union(&Lane::guarded(guard, Product::default()));
                    }
                    Ok(())
                },
            )
            .ok()?;
            result.push(projected);
        }
        Some(Lane::compose_supports(result))
    }

    fn predicate(&mut self, predicate: Predicate) -> Option<Predicate> {
        Some(match predicate {
            Predicate::Role(port, role) => Predicate::Role(self.port(port)?, role),
            Predicate::Writable(port) => Predicate::Writable(self.port(port)?),
            Predicate::DerivedFrom(a, b) => Predicate::DerivedFrom(self.port(a)?, self.port(b)?),
            Predicate::Equal(kind, a, b) => Predicate::Equal(kind, self.port(a)?, self.port(b)?),
        })
    }

    fn operand(&self, formal: usize) -> Option<(HirValueId, IndexedSite)> {
        let call = &self.builder.snapshot.calls[self.position];
        if let Some(stage) = self
            .builder
            .call_operand_schedule(call)
            .into_iter()
            .flat_map(|site| site.stages())
            .find(|stage| stage.key.abi_slot as usize == formal)
        {
            let block = BlockId(call.site.0);
            let block_index = self.builder.checker.block_index_by_id[&block];
            let statements = &self.builder.checker.module.blocks[block_index].statements;
            let position = statements
                .iter()
                .position(|statement| statement.id == stage.statement)?;
            Some((stage.presentation, (block.0, position)))
        } else {
            Some((*call.args.get(formal)?, call.site))
        }
    }

    fn entry_actual(&mut self, at: IndexedSite, demand: ResultDemand) -> Option<Cow<'_, ValueRef>> {
        if !self.frontier.has_indirect_writers
            && let Some(place) = self.pristine_entry(&demand)
        {
            let parameter = self.builder.parameter_indices[&place.local];
            return self
                .builder
                .authored_exact_value(Origin::Entry(parameter, place.path), false)
                .map(Cow::Owned);
        }
        if let Some(index) = self
            .coordinates
            .demands
            .iter()
            .position(|known| known.0 == at && known.1 == demand)
        {
            return Some(Cow::Borrowed(&self.coordinates.values[index]));
        }
        self.coordinates.missing = Some((at, demand));
        None
    }

    fn pristine_entry(&self, demand: &ResultDemand) -> Option<IndexedPlace> {
        let place = match demand {
            ResultDemand::Place(place) => place.clone(),
            ResultDemand::Value(value, path) => {
                let ValuePredecessor::Load(place) = self.builder.value_predecessor(*value, path)
                else {
                    return None;
                };
                place
            }
        };
        let snapshot = &self.builder.snapshot;
        (self.builder.parameter_indices.contains_key(&place.local)
            && !snapshot.definitions.contains_key(&place.local)
            && !snapshot.alias_locals.contains_key(&place.local)
            && !snapshot
                .writes
                .iter()
                .any(|(_, target, _)| target.root == place.local))
        .then_some(place)
    }

    fn actual_address(&mut self, formal: usize) -> Option<Option<ActualAddress>> {
        let (value, at) = self.operand(formal)?;
        let ValuePredecessor::Load(place) = self.builder.value_predecessor(value, &[]) else {
            return Some(None);
        };
        let Some(&caller) = self.builder.parameter_indices.get(&place.local) else {
            return Some(None);
        };
        if self
            .builder
            .snapshot
            .alias_locals
            .contains_key(&place.local)
        {
            return Some(None);
        }
        let Some((&field, holder)) = place.path.split_last() else {
            return Some(Some(ActualAddress::Whole(caller)));
        };
        let holder = IndexedPlace {
            local: place.local,
            path: holder.into(),
        };
        let actual = self.entry_actual(at, ResultDemand::Place(holder))?;
        let ValueSource::Allocation(ObjectRef::Entry(holder)) = actual.source else {
            return None;
        };
        // Reservation captures the address, not the syntactic path which
        // was used to reach it before an earlier replacement.
        let (edge, _) = self.builder.frozen_projected_cell(holder, field)?;
        Some(Some(ActualAddress::Projected(edge)))
    }

    fn port(&mut self, donor: PortId) -> Option<PortId> {
        let coordinate = &self.declaration.ports[donor.0 as usize];
        let caller = match coordinate {
            EntryPort::Value { .. } => {
                return entry_value_port(self.value_operand(donor)?.as_ref());
            }
            EntryPort::Edge(holder, field) => EntryPort::Edge(self.port(*holder)?, *field),
            EntryPort::Terminal(parameter) => match self.actual_address(*parameter)?? {
                ActualAddress::Whole(formal) => EntryPort::Terminal(formal),
                ActualAddress::Projected(edge) => return Some(edge),
            },
            EntryPort::Wrapper(parameter) => {
                // Rebinding affects the contents and mode, not the identity
                // of a formal wrapper passed by address.
                let (value, _) = self.operand(*parameter)?;
                let ValuePredecessor::Load(place) = self.builder.value_predecessor(value, &[])
                else {
                    return None;
                };
                if !place.path.is_empty() {
                    return None;
                }
                EntryPort::Wrapper(*self.builder.parameter_indices.get(&place.local)?)
            }
            EntryPort::Immediate(parameter) => match self.actual_address(*parameter)?? {
                ActualAddress::Whole(formal) => EntryPort::Immediate(formal),
                ActualAddress::Projected(_) => return None,
            },
        };
        self.builder.authored_port(caller)
    }

    fn value_operand(&mut self, donor: PortId) -> Option<Cow<'_, ValueRef>> {
        self.projected_operand(donor, &[])
    }

    fn projected_operand(
        &mut self,
        donor: PortId,
        tail: &[CallField],
    ) -> Option<Cow<'_, ValueRef>> {
        let EntryPort::Value { parameter, path } = &self.declaration.ports[donor.0 as usize] else {
            return None;
        };
        let (value, at) = self.operand(*parameter)?;
        self.entry_actual(at, ResultDemand::Value(value, join_selectors(path, tail)))
    }

    fn bound(&mut self, bound: &mut ReachBound) -> Option<()> {
        for root in &mut bound.roots {
            *root = self.port(*root)?;
        }
        bound.roots.sort_unstable();
        bound.roots.dedup();
        Some(())
    }

    fn access(&mut self, access: &mut PathAccess) -> Option<()> {
        if let Some(derivation) = &mut access.derived_from {
            let Derivation::Entry(port) = derivation else {
                return None;
            };
            *port = self.port(*port)?;
        }
        Some(())
    }

    fn loans(&mut self, loans: &mut Vec<ReceiverDependency>) -> Option<()> {
        for loan in &mut *loans {
            match loan {
                ReceiverDependency::Known(objects) => {
                    for object in &mut *objects {
                        let ObjectRef::Entry(port) = object else {
                            return None;
                        };
                        *port = self.port(*port)?;
                    }
                    objects.sort_unstable();
                    objects.dedup();
                }
                ReceiverDependency::Unresolved(bound) => self.bound(bound)?,
            }
        }
        loans.sort_unstable();
        loans.dedup();
        Some(())
    }

    fn opaque(&mut self, mut clause: OpaqueClause) -> Option<OpaqueClause> {
        self.access(&mut clause.access)?;
        let sources = &mut clause.sources;
        for group in [&mut sources.values, &mut sources.dependencies] {
            for source in &mut *group {
                match source {
                    OpaqueSource::Value(port) => *port = self.port(*port)?,
                    OpaqueSource::Reach(bound) => self.bound(bound)?,
                }
            }
            group.sort_unstable();
            group.dedup();
        }
        for link in &mut sources.links {
            *link = self.port(*link)?;
        }
        sources.links.sort_unstable();
        sources.links.dedup();
        self.loans(&mut sources.loans)?;
        Some(clause)
    }

    fn value(&mut self, mut value: ValueRef) -> Option<ValueRef> {
        match &mut value.source {
            ValueSource::Allocation(ObjectRef::Entry(port))
            | ValueSource::Scalar(ScalarSource::EntryValue(port)) => {
                let mut operand = self.value_operand(*port)?.into_owned();
                self.access(&mut value.access)?;
                self.loans(&mut value.dependencies)?;
                apply_transport(&mut operand, &value.access, &value.dependencies);
                return Some(operand);
            }
            ValueSource::Scalar(ScalarSource::Independent) => {}
            ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Values(ports))) => {
                for port in &mut *ports {
                    *port = self.port(*port)?;
                }
                ports.sort_unstable();
                ports.dedup();
            }
            ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Reach(bound))) => {
                self.bound(bound)?;
            }
            ValueSource::Allocation(_) => return None,
        }
        self.access(&mut value.access)?;
        self.loans(&mut value.dependencies)?;
        Some(value)
    }

    fn check_result_tail<'post>(
        &mut self,
        donor_congruence: &ProjectionCongruence,
        caller_congruence: &ProjectionCongruence,
        prefix: [&Lane; 3],
        posts: impl Iterator<Item = (&'post typed::Post, Option<&'post Lane>)>,
        port: PortId,
        tail: &[CallField],
    ) -> Option<()> {
        let mut selected_reach = None;
        for (post, peer) in posts {
            if post.cells.is_empty()
                && post.families.is_empty()
                && post.coverage.clauses().is_empty()
            {
                continue;
            }
            // Check each compatible edit against the selected result without
            // cross-combining the alternatives of unrelated components.
            let selected = selected_reach.get_or_insert_with(|| {
                prefix[0]
                    .append_reach(prefix[1].clone())
                    .append_reach(prefix[2].clone())
            });
            let peer_reach;
            let compatible = if let Some(peer) = peer {
                peer_reach = selected.append_reach(self.condition(donor_congruence, peer)?);
                &peer_reach
            } else {
                &*selected
            };
            if !compatible.has_compatible_reach(&self.builder.ports, caller_congruence) {
                continue;
            }
            let overlaps = self.edits_captured_descendant(post, port, tail, |route, predicate| {
                let guard = Guard::new([(predicate, true)]).expect("one holder equality");
                Some(
                    compatible
                        .append_reach(Lane::guarded(guard, Product::default()))
                        .has_compatible_reach(&route.builder.ports, caller_congruence),
                )
            });
            if overlaps != Some(false) {
                return self.rejected(AuthoredCounter::DispatchResultMutatedTail);
            }
            self.check_result_tail_access(port, tail, compatible, caller_congruence)?;
        }
        Some(())
    }

    fn check_result_tail_access(
        &mut self,
        port: PortId,
        tail: &[CallField],
        reach: &Lane,
        congruence: &ProjectionCongruence,
    ) -> Option<()> {
        let value = self.projected_operand(port, tail)?;
        let source = match value.source {
            ValueSource::Allocation(ObjectRef::Entry(port)) => port,
            ValueSource::Scalar(_) => return Some(()),
            ValueSource::Allocation(_) => {
                return self.rejected(AuthoredCounter::DispatchResultTailAccess);
            }
        };
        // Different edited cells can expose the same allocation. The
        // operand's access no longer proves the result in that presentation.
        for &predicate in &self.frontier.load_observations {
            if matches!(predicate, Predicate::Equal(IdentityKind::Allocation, a, b)
                if a == source || b == source)
            {
                let guard = Guard::new([(predicate, true)]).expect("one result equality");
                if reach
                    .append_reach(Lane::guarded(guard, Product::default()))
                    .has_compatible_reach(&self.builder.ports, congruence)
                {
                    return self.rejected(AuthoredCounter::DispatchResultTailAccess);
                }
            }
        }
        Some(())
    }

    fn result(
        &mut self,
        post: &typed::Post,
        slot: usize,
        place: &IndexedPlace,
        read_only: bool,
        check_tail: impl FnOnce(&mut Self, PortId, &[CallField]) -> Option<()>,
    ) -> Option<InlineVec<Wanted>> {
        let tail = &place.path;
        if let Some((_, value)) = post.results.iter().find(|(result, _)| *result == slot) {
            if matches!(&value.source, ValueSource::Allocation(object) if !matches!(object, ObjectRef::Entry(_)))
            {
                let proof = self.fresh(post, value, tail)?;
                return Some(InlineVec::One(
                    self.frontier.intern(Certificate::Fresh(proof)),
                ));
            }
            if value.access == PathAccess::default() && value.dependencies.is_empty() {
                let port = match &value.source {
                    ValueSource::Allocation(ObjectRef::Entry(port)) => Some(*port),
                    ValueSource::Scalar(ScalarSource::EntryValue(port)) if tail.is_empty() => {
                        Some(*port)
                    }
                    ValueSource::Scalar(ScalarSource::Independent) if tail.is_empty() => {
                        return Some(InlineVec::One(Wanted::Source(Origin::Independent)));
                    }
                    _ => None,
                };
                if let Some(port) = port
                    && let EntryPort::Value { parameter, path } =
                        &self.declaration.ports[port.0 as usize]
                {
                    let (actual, at) = self.operand(*parameter)?;
                    let ty = self
                        .builder
                        .checker
                        .module
                        .expressions
                        .expression(actual)
                        .ty;
                    let selectors = join_selectors(path, tail);
                    if self.builder.finite_prefix(ty, &selectors) == selectors.len() {
                        if !tail.is_empty() {
                            check_tail(self, port, tail)?;
                        }
                        // An actual constructor is not an entry occurrence.
                        // Forwarding it would require a new capture at operand
                        // evaluation, not the donor's retained-object proof.
                        if matches!(
                            self.builder.value_predecessor(actual, &selectors),
                            super::super::ValuePredecessor::Construction
                        ) {
                            return None;
                        }
                        return Some(InlineVec::One(Wanted::Operand(at, actual, selectors)));
                    }
                }
            }
            if tail.is_empty() {
                let value = self.value(value.clone())?;
                return Some(InlineVec::One(
                    self.frontier.intern(Certificate::Value(value)),
                ));
            }
            return None;
        }
        let donor = post.coverage.clauses().iter().find(|clause| {
            clause.destination == OpaqueDestination::Location(OutputPort::Result(slot))
        })?;
        let mut output_type = self.builder.checker.local_types[&place.local];
        for &field in tail {
            output_type = field.type_child(output_type, self.builder.checker.type_environment)?;
        }
        self.opaque_load(donor, output_type, read_only)
    }

    fn opaque_load(
        &mut self,
        donor: &OpaqueClause,
        output_type: TypeId,
        read_only: bool,
    ) -> Option<InlineVec<Wanted>> {
        let mut clause = self.opaque(donor.clone())?;
        let mut alternatives = InlineVec::Empty;
        if super::super::is_heap(self.builder.checker, output_type).ok()? {
            // Only an allocation backing has a writable/read-only state.
            if read_only {
                clause.access.restriction = Some(typed::Permission::ReadOnly);
            }
            for source in &donor.sources.values {
                let OpaqueSource::Value(port) = source else {
                    continue;
                };
                let value = self.value_operand(*port)?;
                let caller = entry_value_port(&value)?;
                let mut value = value.into_owned();
                if self.port_type(caller) != Some(output_type) {
                    continue;
                }
                apply_transport(&mut value, &clause.access, &clause.sources.loans);
                alternatives.push(self.frontier.intern(Certificate::CutEntry(value)));
            }
        }
        alternatives.push(self.frontier.intern(Certificate::Opaque(clause)));
        Some(alternatives)
    }

    fn port_type(&self, caller: PortId) -> Option<TypeId> {
        let EntryPort::Value { parameter, path } = &self.builder.ports[caller.0 as usize] else {
            return None;
        };
        let local = self.builder.snapshot.function.params[*parameter];
        let mut ty = self.builder.checker.local_types[&local];
        for &field in path {
            ty = field.type_child(ty, self.builder.checker.type_environment)?;
        }
        Some(ty)
    }
}

fn apply_transport(value: &mut ValueRef, access: &PathAccess, loans: &[ReceiverDependency]) {
    if value.access.restriction != Some(typed::Permission::ReadOnly) {
        value.access.restriction = access.restriction.or(value.access.restriction);
    }
    if let Some(derivation) = &access.derived_from {
        value.access.derived_from = Some(derivation.clone());
    }
    if !loans.is_empty() {
        value.dependencies.extend_from_slice(loans);
        value.dependencies.sort_unstable();
        value.dependencies.dedup();
    }
}

fn operand_wanted((at, demand): &OperandDemand) -> Wanted {
    match demand {
        ResultDemand::Value(value, path) => Wanted::Operand(*at, *value, path.clone()),
        ResultDemand::Place(place) => Wanted::PlaceOperand(*at, place.clone()),
    }
}

fn entry_value_port(value: &ValueRef) -> Option<PortId> {
    match value.source {
        ValueSource::Allocation(ObjectRef::Entry(port))
        | ValueSource::Scalar(ScalarSource::EntryValue(port)) => Some(port),
        _ => None,
    }
}

fn install(tuple: &mut [Wanted], replacements: InlineVec<(usize, Wanted)>) {
    for (index, wanted) in replacements {
        tuple[index] = wanted;
    }
}
