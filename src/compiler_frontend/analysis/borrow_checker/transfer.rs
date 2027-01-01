//! Borrow-checker transfer driver.
//!
//! WHAT: coordinates one-block transfer for the fixed-point borrow analysis.
//! Statement/terminator rules live in submodules so external call semantics,
//! access validation, and fact buffering stay inspectable.
//! WHY: transfer owns borrow-rule effects and side-table fact emission; it must
//! not mutate HIR or perform backend ownership lowering.

pub(super) mod call_publication;
pub(super) mod observations;

use self::access::call_capture::EntryCapture;
use self::access::call_sparse::{SparseCall, replay_sparse_call};
use self::access::operand_index::StatementAccessTracker;
use self::access::statement::{transfer_statement, transfer_statement_operation};
use self::access::terminator::{transfer_terminator, transfer_terminator_operation};
use self::access::{
    AggregateTransferContext, CallTransferContext, transfer_aggregate_expression_ownership,
};
use self::call_publication::CapturedCallBatch;
use self::facts::ValueFactBuffer;
use self::observations::ValueObservations;
use super::BorrowCheckError;
use super::diagnostics::BorrowDiagnostics;
use super::state::allocation_layer::identity::{AllocId, CellId, FieldKey, WrapperId};
use super::state::layout::{FunctionLayout, OrderKey};
use super::state::roots::RootSet;
use super::state::{BorrowState, SmallSet};
#[cfg(any(test, feature = "show_borrow_checker"))]
use super::types::BorrowStateSnapshot;
use super::types::{StatementBorrowFact, TerminatorBorrowFact};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::{CallbackContractId, ExternalPackageRegistry};
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandEdge, CallOperandSchedule, CallOperandSuccessor, HirSideTable,
};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirNodeId, LocalId};
use crate::compiler_frontend::hir::module::HirChoice;
use crate::compiler_frontend::hir::statements::CallOperandSiteId;
use crate::compiler_frontend::hir::structs::HirStruct;
use crate::compiler_frontend::hir::terminators::HirTerminator;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::public_call_summary::typed::guard::{
    Guard, GuardFacts, Literal, ProjectionCongruence,
};
use crate::compiler_frontend::public_call_summary::typed::lane::{
    Lane, OrderedFreshRecipe, OrderedStream,
};
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, PermissionTarget, PortId, SupportId,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedFunctionIdentity, ModulePrivateExecutableIdentity, OriginFunctionId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

pub(super) mod access;

pub(super) mod call_semantics;

pub(super) mod facts;

#[cfg(test)]
mod test_support;

#[cfg(test)]
#[path = "transfer/tests/value_fact_buffer_tests.rs"]
mod value_fact_buffer_tests;

/// Ordered scratch that needs no allocation for zero or one item.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum InlineVec<T> {
    #[default]
    Empty,
    One(T),
    Many(Vec<T>),
}

impl<T> InlineVec<T> {
    pub(super) fn push(&mut self, value: T) {
        match self {
            Self::Empty => *self = Self::One(value),
            Self::Many(values) => values.push(value),
            Self::One(_) => {
                let Self::One(first) = std::mem::take(self) else {
                    unreachable!()
                };
                *self = Self::Many(vec![first, value]);
            }
        }
    }

    pub(super) fn pop(&mut self) -> Option<T> {
        match self {
            Self::Many(values) => values.pop(),
            _ => match std::mem::take(self) {
                Self::One(value) => Some(value),
                _ => None,
            },
        }
    }
}

impl<T> Deref for InlineVec<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        match self {
            Self::Empty => &[],
            Self::One(value) => std::slice::from_ref(value),
            Self::Many(values) => values,
        }
    }
}

impl<T> DerefMut for InlineVec<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        match self {
            Self::Empty => &mut [],
            Self::One(value) => std::slice::from_mut(value),
            Self::Many(values) => values,
        }
    }
}

impl<T> FromIterator<T> for InlineVec<T> {
    fn from_iter<I: IntoIterator<Item = T>>(values: I) -> Self {
        let mut values = values.into_iter();
        match (values.next(), values.next()) {
            (None, _) => Self::Empty,
            (Some(first), None) => Self::One(first),
            (Some(first), Some(second)) => {
                Self::Many([first, second].into_iter().chain(values).collect())
            }
        }
    }
}

impl<T> IntoIterator for InlineVec<T> {
    type Item = T;
    type IntoIter = std::iter::Chain<std::option::IntoIter<T>, std::vec::IntoIter<T>>;

    fn into_iter(self) -> Self::IntoIter {
        let (one, many) = match self {
            Self::Empty => (None, Vec::new()),
            Self::One(value) => (Some(value), Vec::new()),
            Self::Many(values) => (None, values),
        };
        one.into_iter().chain(many)
    }
}

const INLINE_REPLAY_STATES: usize = 3;

/// Execution evidence travels beside the physical state, never into a post or loan.
/// An unresolved presentation may still impose a necessary caller condition.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ReplayReach {
    #[default]
    Any,
    Condition(Lane),
    Unresolved(Lane),
    Incomplete(Box<ReplayReachBounds>),
    Unknown,
}

/// Both bounds include the proved presentations. Their difference is unresolved.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ReplayReachBounds {
    proven: Lane,
    possible: Lane,
}

impl ReplayReach {
    pub(super) fn from_lane(lane: Lane) -> Self {
        match lane.structural_reach() {
            Some(true) => Self::Any,
            Some(false) => Self::Condition(Lane::Bottom),
            None => Self::Condition(lane),
        }
    }

    pub(super) fn guard(literals: InlineVec<Literal>) -> Self {
        if literals.is_empty() {
            return Self::Any;
        }
        Self::Condition(Guard::new(literals).map_or(Lane::Bottom, |guard| {
            Lane::guarded(guard, Default::default())
        }))
    }

    pub(super) fn impossible(&self) -> bool {
        matches!(self, Self::Condition(Lane::Bottom))
    }

    fn unfactored(&self) -> bool {
        let flat = |lane: &Lane| !matches!(lane, Lane::Conjunction(_) | Lane::ReachPrefix(_));
        match self {
            Self::Condition(lane) | Self::Unresolved(lane) => flat(lane),
            Self::Incomplete(bounds) => flat(&bounds.proven) && flat(&bounds.possible),
            Self::Any | Self::Unknown => true,
        }
    }

    pub(super) fn has_unknown(&self) -> bool {
        matches!(
            self,
            Self::Unknown | Self::Unresolved(_) | Self::Incomplete(_)
        )
    }

    pub(super) fn unresolved(necessary: Lane) -> Self {
        match necessary.structural_reach() {
            Some(false) => Self::Condition(Lane::Bottom),
            Some(true) => Self::Unknown,
            None => Self::Unresolved(necessary),
        }
    }

    fn from_bounds(proven: Lane, possible: Lane) -> Self {
        if proven == possible || proven.structural_reach() == Some(true) {
            Self::from_lane(proven)
        } else if proven == Lane::Bottom {
            Self::unresolved(possible)
        } else {
            Self::Incomplete(Box::new(ReplayReachBounds { proven, possible }))
        }
    }

    fn into_bounds(self) -> (Lane, Lane) {
        match self {
            Self::Any => (
                Lane::Returning(Default::default()),
                Lane::Returning(Default::default()),
            ),
            Self::Condition(lane) => (lane.clone(), lane),
            Self::Unknown => (Lane::Bottom, Lane::Returning(Default::default())),
            Self::Unresolved(lane) => (Lane::Bottom, lane),
            Self::Incomplete(bounds) => (bounds.proven, bounds.possible),
        }
    }

    /// This is an upper bound for refutation or a may-effect, not permission evidence.
    pub(super) fn possible_lane(&self) -> Option<&Lane> {
        match self {
            Self::Any | Self::Unknown => None,
            Self::Condition(lane) | Self::Unresolved(lane) => Some(lane),
            Self::Incomplete(bounds) => Some(&bounds.possible),
        }
    }

    pub(super) fn union(&self, other: Self) -> Self {
        match (self, other) {
            (Self::Any, _) | (_, Self::Any) => Self::Any,
            (Self::Condition(Lane::Bottom), other) => other,
            (this, Self::Condition(Lane::Bottom)) => this.clone(),
            (Self::Condition(left), Self::Condition(right)) => Self::from_lane(left.union(&right)),
            (this, other) if *this == other => other,
            (this, other) => {
                let (left_proven, left_possible) = this.clone().into_bounds();
                let (right_proven, right_possible) = other.into_bounds();
                let possible = if left_possible.structural_reach() == Some(true) {
                    left_possible
                } else if right_possible.structural_reach() == Some(true) {
                    right_possible
                } else {
                    left_possible.union(&right_possible)
                };
                Self::from_bounds(left_proven.union(&right_proven), possible)
            }
        }
    }

    fn conjoin(&self, next: Self, intersect: impl Fn(&Lane, Lane) -> Lane) -> Self {
        match (self, next) {
            (Self::Condition(Lane::Bottom), _) | (_, Self::Condition(Lane::Bottom)) => {
                Self::Condition(Lane::Bottom)
            }
            (Self::Any, next) => next,
            (incoming, Self::Any) => incoming.clone(),
            (Self::Condition(earlier), Self::Condition(next)) => {
                Self::from_lane(intersect(earlier, next))
            }
            (incoming, next) => {
                let (earlier_proven, earlier_possible) = incoming.clone().into_bounds();
                let (next_proven, next_possible) = next.into_bounds();
                let possible = intersect(&earlier_possible, next_possible);
                if possible == Lane::Bottom {
                    return Self::Condition(Lane::Bottom);
                }
                let proven = intersect(&earlier_proven, next_proven);
                Self::from_bounds(proven, possible)
            }
        }
    }

    pub(super) fn append_reach(&self, next: Self) -> Self {
        self.conjoin(next, Lane::append_reach)
    }

    /// Refute an event before checking whether every feasible presentation is proved.
    pub(super) fn permission_prefix(
        &self,
        ports: &[EntryPort],
        congruence: &ProjectionCongruence,
        seeded: Option<&Lane>,
    ) -> Result<Option<Lane>, ()> {
        let possible = match (seeded, self.possible_lane()) {
            (Some(seed), Some(lane)) => {
                Some(std::borrow::Cow::Owned(seed.append_reach(lane.clone())))
            }
            (seed, lane) => seed.or(lane).map(std::borrow::Cow::Borrowed),
        };
        // None means bottom; Some(Returning) is exact, unconditional execution.
        if possible
            .as_deref()
            .is_some_and(|lane| !lane.has_compatible_reach(ports, congruence))
        {
            return Ok(None);
        }
        match self {
            Self::Any => Ok(Some(Lane::Returning(Default::default()))),
            Self::Condition(lane) => Ok(Some(lane.clone())),
            Self::Incomplete(bounds)
                if possible
                    .as_deref()
                    .expect("mixed reach has a possible lane")
                    .subtract_reach(&bounds.proven, ports, congruence)
                    .is_empty() =>
            {
                Ok(Some(bounds.proven.clone()))
            }
            Self::Unknown | Self::Unresolved(_) | Self::Incomplete(_) => Err(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReplayState<R = ReplayReach> {
    pub state: Rc<BorrowState>,
    pub reach: R,
}

impl<R: Default> From<Rc<BorrowState>> for ReplayState<R> {
    fn from(state: Rc<BorrowState>) -> Self {
        Self {
            state,
            reach: R::default(),
        }
    }
}

pub(super) type ScopedValuePorts = BTreeMap<(OrderKey, PortId), PortId>;

const _: () =
    assert!(std::mem::size_of::<ReplayState<()>>() == std::mem::size_of::<Rc<BorrowState>>());

pub(super) struct ReplayEntry<'a> {
    pub facts: &'a GuardFacts,
    pub congruence: &'a ProjectionCongruence,
    pub ports: &'a [EntryPort],
    pub seeded: Lane,
    pub wrappers: FxHashMap<WrapperId, PortId>,
    pub cells: FxHashMap<CellId, Option<PortId>>,
    pub edges: FxHashMap<(PortId, FieldKey), PortId>,
    pub allocations: FxHashMap<AllocId, Option<PortId>>,
    pub views: FxHashMap<AllocId, PortId>,
    pub scoped_values: Option<&'a ScopedValuePorts>,
    pub entry_values: &'a [(PortId, EntryCapture)],
    pub value_cells: FxHashMap<CellId, Option<usize>>,
}

impl ReplayEntry<'_> {
    fn admits(&self, condition: &Lane) -> bool {
        self.seeded
            .append_reach(condition.clone())
            .has_compatible_reach(self.ports, self.congruence)
    }

    pub(super) fn extend(&self, incoming: &ReplayReach, next: ReplayReach) -> ReplayReach {
        if matches!(next, ReplayReach::Any) || *incoming == next {
            return incoming.clone();
        }
        // The incoming reach is already checked. Always check the new reach,
        // including its upper bound when its caller spelling is incomplete.
        let result = incoming.conjoin(next, |earlier, next| {
            if *earlier == next {
                return next;
            }
            if *earlier == Lane::Bottom || next == Lane::Bottom {
                return Lane::Bottom;
            }
            let mut factors = Vec::new();
            earlier.visit_factors(|factor| factors.push(factor));
            next.visit_factors(|factor| factors.push(factor));
            factors.sort_unstable();
            factors.dedup();
            Lane::compose_supports(factors.into_iter().cloned().collect())
        });
        match result {
            ReplayReach::Condition(lane) if !self.admits(&lane) => {
                ReplayReach::Condition(Lane::Bottom)
            }
            ReplayReach::Unresolved(lane) if !self.admits(&lane) => {
                ReplayReach::Condition(Lane::Bottom)
            }
            ReplayReach::Incomplete(bounds) => {
                if !self.admits(&bounds.possible) {
                    ReplayReach::Condition(Lane::Bottom)
                } else if !self.admits(&bounds.proven) {
                    ReplayReach::unresolved(bounds.possible)
                } else {
                    ReplayReach::Incomplete(bounds)
                }
            }
            result => result,
        }
    }
}

/// The most alternatives that one program point replays apart.
const MAX_REPLAY_STATES: usize = 16;

pub(super) enum PendingReplayStates<R> {
    Inline([Option<ReplayState<R>>; INLINE_REPLAY_STATES]),
    Many(Vec<ReplayState<R>>),
}

impl<R> Default for PendingReplayStates<R> {
    fn default() -> Self {
        Self::Inline(Default::default())
    }
}

impl<R> PendingReplayStates<R> {
    fn push(&mut self, state: ReplayState<R>) {
        match self {
            Self::Inline(inline) => {
                if let Some(empty) = inline.iter_mut().find(|slot| slot.is_none()) {
                    *empty = Some(state);
                } else {
                    let mut states = Vec::with_capacity(inline.len() * 2);
                    states.extend(inline.iter_mut().filter_map(Option::take));
                    states.push(state);
                    *self = Self::Many(states);
                }
            }
            Self::Many(states) => states.push(state),
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Self::Inline([None, ..]))
    }

    /// Take the newest state once the queue is full.
    fn pop_full(&mut self) -> Option<ReplayState<R>> {
        match self {
            Self::Many(states) if states.len() >= MAX_REPLAY_STATES => states.pop(),
            _ => None,
        }
    }
}

impl PendingReplayStates<ReplayReach> {
    fn push_conditioned(&mut self, state: ReplayState, merge: bool) {
        if merge && state.reach.unfactored() {
            // Joining a conjunction with a disjoint residual can expand its
            // whole decision product. Leave such reaches as separate inputs.
            let can_merge =
                |prior: &&mut ReplayState| prior.state == state.state && prior.reach.unfactored();
            let pending = match self {
                Self::Inline(inline) => inline.iter_mut().flatten().find(can_merge),
                Self::Many(states) => states.iter_mut().find(can_merge),
            };
            if let Some(pending) = pending {
                pending.reach = pending.reach.union(state.reach);
                return;
            }
        }
        self.push(state);
    }

    fn absorb_any(&mut self, state: Rc<BorrowState>) {
        // Keep the first arrival's place relative to other physical states.
        let mut absorbed = false;
        let mut keep = |branch: &mut ReplayState| {
            if branch.state != state {
                return true;
            }
            if absorbed {
                return false;
            }
            branch.reach = ReplayReach::Any;
            absorbed = true;
            true
        };
        match self {
            Self::Inline(inline) => {
                let mut kept = 0;
                for index in 0..inline.len() {
                    if inline[index].as_mut().is_some_and(&mut keep) {
                        inline.swap(kept, index);
                        kept += 1;
                    }
                }
                inline[kept..].fill(None);
            }
            Self::Many(states) => states.retain_mut(keep),
        }
        if !absorbed {
            // A full queue joined every branch of this state into another one, whose reach may
            // be narrower.
            self.push(ReplayState {
                state,
                reach: ReplayReach::Any,
            });
        }
    }

    fn extend_fresh(&mut self, state: Rc<BorrowState>, fresh: InlineVec<Lane>, unresolved: bool) {
        let mut fresh = fresh.into_iter().peekable();
        while let Some(lane) = fresh.next() {
            let reach = if unresolved {
                ReplayReach::unresolved(lane)
            } else {
                ReplayReach::from_lane(lane)
            };
            if fresh.peek().is_none() {
                self.push_conditioned(ReplayState { state, reach }, true);
                return;
            }
            self.push_conditioned(
                ReplayState {
                    state: Rc::clone(&state),
                    reach,
                },
                true,
            );
        }
    }
}

impl<R> IntoIterator for PendingReplayStates<R> {
    type Item = ReplayState<R>;
    type IntoIter = std::iter::Chain<
        std::iter::Flatten<std::array::IntoIter<Option<Self::Item>, INLINE_REPLAY_STATES>>,
        std::vec::IntoIter<Self::Item>,
    >;

    fn into_iter(self) -> Self::IntoIter {
        let (inline, many) = match self {
            Self::Inline(inline) => (inline, Vec::new()),
            Self::Many(states) => (Default::default(), states),
        };
        inline.into_iter().flatten().chain(many)
    }
}

struct SeenReplayState {
    first_batch: usize,
    reaches: InlineVec<ReplayReach>,
}

impl SeenReplayState {
    fn covers(&self, reach: &ReplayReach) -> bool {
        self.reaches
            .iter()
            .any(|old| old == reach || *old == ReplayReach::Any)
    }
}

#[derive(Default)]
pub(super) struct ConditionedReplaySeen {
    states: FxHashMap<Rc<BorrowState>, SeenReplayState>,
    batch: usize,
}

/// Choose once per replay whether executed events need caller-relative
/// conditions. Physical replay has the original `Rc`-sized state and set.
pub(super) trait ReplayCondition: Clone + Default + Eq {
    type Entry<'a>: Copy;
    type Seen: Default;

    fn projection<'a>(entry: Self::Entry<'a>) -> Option<&'a ReplayEntry<'a>>;
    fn event_reach(&self) -> &ReplayReach;
    fn from_projected(reach: ReplayReach) -> Self;
    fn extend(&self, entry: Self::Entry<'_>, next: Self) -> Self;
    fn unite(&self, other: Self) -> Self;
    /// A cheap condition that covers both.
    fn widen(&self, other: Self) -> Self;
    fn advance(_seen: &mut Self::Seen) {}
    /// Whether a queue that outgrew its inline slots already scheduled this state.
    fn covers(seen: &Self::Seen, state: &ReplayState<Self>) -> bool;
    fn enqueue(
        queue: &mut ReplayStates<Self>,
        state: ReplayState<Self>,
        revisits: bool,
        entry: Self::Entry<'_>,
    ) -> bool;
}

impl ReplayCondition for () {
    type Entry<'a> = ();
    type Seen = FxHashSet<Rc<BorrowState>>;

    fn projection<'a>((): ()) -> Option<&'a ReplayEntry<'a>> {
        None
    }

    fn event_reach(&self) -> &ReplayReach {
        &ReplayReach::Any
    }

    fn from_projected(_: ReplayReach) -> Self {}

    fn extend(&self, (): (), (): ()) -> Self {}

    fn unite(&self, (): ()) -> Self {}

    fn widen(&self, (): ()) -> Self {}

    fn covers(seen: &Self::Seen, state: &ReplayState<Self>) -> bool {
        seen.contains(&state.state)
    }

    fn enqueue(
        queue: &mut ReplayStates<Self>,
        state: ReplayState<Self>,
        revisits: bool,
        (): (),
    ) -> bool {
        if queue.seen.is_empty()
            && let PendingReplayStates::Inline(inline) = &mut queue.pending
        {
            if !revisits {
                for slot in inline.iter_mut() {
                    match slot {
                        Some(prior) if prior.state == state.state => return false,
                        Some(_) => continue,
                        None => {
                            *slot = Some(state);
                            return true;
                        }
                    }
                }
            }
            queue
                .seen
                .extend(inline.iter().flatten().map(|prior| Rc::clone(&prior.state)));
        }
        if !queue.seen.insert(Rc::clone(&state.state)) {
            return false;
        }
        queue.pending.push(state);
        true
    }
}

/// Pending replay inputs retain first-arrival order. Small acyclic sets use
/// exact equality; recurring blocks keep processed keys alive.
#[derive(Default)]
pub(super) struct ReplayStates<R: ReplayCondition = ReplayReach> {
    pending: PendingReplayStates<R>,
    seen: R::Seen,
}

impl ReplayCondition for ReplayReach {
    type Entry<'a> = &'a ReplayEntry<'a>;
    type Seen = ConditionedReplaySeen;

    fn projection<'a>(entry: Self::Entry<'a>) -> Option<&'a ReplayEntry<'a>> {
        Some(entry)
    }

    fn event_reach(&self) -> &ReplayReach {
        self
    }

    fn from_projected(reach: ReplayReach) -> Self {
        reach
    }

    fn extend(&self, entry: &ReplayEntry<'_>, next: Self) -> Self {
        entry.extend(self, next)
    }

    fn unite(&self, other: Self) -> Self {
        self.union(other)
    }

    fn widen(&self, other: Self) -> Self {
        if *self == other || self.unfactored() && other.unfactored() {
            self.union(other)
        } else {
            // Uniting factored conditions can expand their whole product. Running always asks for
            // no less access than running sometimes.
            Self::Any
        }
    }

    fn advance(seen: &mut Self::Seen) {
        seen.batch += 1;
    }

    fn covers(seen: &Self::Seen, state: &ReplayState<Self>) -> bool {
        seen.states
            .get(&state.state)
            .is_some_and(|seen| seen.covers(&state.reach))
    }

    fn enqueue(
        queue: &mut ReplayStates<Self>,
        state: ReplayState,
        revisits: bool,
        entry: &ReplayEntry<'_>,
    ) -> bool {
        if let ReplayReach::Incomplete(bounds) = state.reach {
            let ReplayReachBounds { proven, possible } = *bounds;
            return queue.insert(
                ReplayState {
                    state: Rc::clone(&state.state),
                    reach: ReplayReach::Condition(proven),
                },
                revisits,
                entry,
            ) | queue.insert(
                ReplayState {
                    state: state.state,
                    reach: ReplayReach::unresolved(possible),
                },
                revisits,
                entry,
            );
        }
        if !revisits
            && queue.seen.states.is_empty()
            && let PendingReplayStates::Inline(inline) = &mut queue.pending
        {
            for slot in inline.iter_mut() {
                match slot {
                    Some(prior) if *prior == state => return false,
                    Some(prior) if prior.state == state.state => break,
                    Some(_) => continue,
                    None => {
                        *slot = Some(state);
                        return true;
                    }
                }
            }
        }
        let ConditionedReplaySeen {
            states: seen,
            batch,
        } = &mut queue.seen;
        let batch = *batch;
        if seen.is_empty()
            && let PendingReplayStates::Inline(inline) = &queue.pending
        {
            for prior in inline.iter().flatten() {
                seen.entry(Rc::clone(&prior.state))
                    .or_insert_with(|| SeenReplayState {
                        first_batch: batch,
                        reaches: InlineVec::Empty,
                    })
                    .reaches
                    .push(prior.reach.clone());
            }
        }
        let ReplayState { state, reach } = state;
        let seen = seen
            .entry(Rc::clone(&state))
            .or_insert_with(|| SeenReplayState {
                first_batch: batch,
                reaches: InlineVec::Empty,
            });
        if seen.covers(&reach) {
            return false;
        }
        let repeated = !seen.reaches.is_empty();
        if repeated && reach == ReplayReach::Any && seen.first_batch == batch {
            // Nothing for this physical state has executed yet. Schedule its
            // full reach once, rather than subtracting then reuniting it.
            seen.reaches = InlineVec::One(ReplayReach::Any);
            queue.pending.absorb_any(state);
            return true;
        }
        if !repeated || reach.impossible() {
            seen.reaches.push(reach.clone());
            queue
                .pending
                .push_conditioned(ReplayState { state, reach }, repeated);
            return true;
        }
        let unresolved = reach.has_unknown();
        if unresolved && seen.reaches.contains(&ReplayReach::Unknown) {
            return false;
        }
        let mut fresh = InlineVec::One(
            reach
                .possible_lane()
                .cloned()
                .unwrap_or_else(|| Lane::Returning(Default::default())),
        );
        for old in seen.reaches.iter().filter_map(|old| match old {
            ReplayReach::Condition(lane) => Some(lane),
            ReplayReach::Unresolved(lane) if unresolved => Some(lane),
            _ => None,
        }) {
            fresh = fresh
                .into_iter()
                .flat_map(|lane| lane.subtract_reach(old, entry.ports, entry.congruence))
                .filter(|lane| entry.admits(lane))
                .collect();
            if fresh.is_empty() {
                return false;
            }
        }
        if reach == ReplayReach::Any {
            seen.reaches = InlineVec::One(ReplayReach::Any);
        } else {
            seen.reaches.push(reach);
        }
        queue.pending.extend_fresh(state, fresh, unresolved);
        true
    }
}

impl<R: ReplayCondition> ReplayStates<R> {
    pub(super) fn insert(
        &mut self,
        state: ReplayState<R>,
        revisits: bool,
        entry: R::Entry<'_>,
    ) -> bool {
        let Some(last) = self.pending.pop_full() else {
            return R::enqueue(self, state, revisits, entry);
        };
        if R::covers(&self.seen, &state) {
            self.pending.push(last);
            return false;
        }
        // Each call multiplies the alternatives that reach it, so a run of them must stop
        // somewhere. The joined state covers both, which is all that a summary needs.
        let mut joined = Rc::clone(&last.state);
        Rc::make_mut(&mut joined).join_in_place(&state.state);
        let reach = last.reach.widen(state.reach.clone());
        if joined != last.state {
            return R::enqueue(
                self,
                ReplayState {
                    state: joined,
                    reach,
                },
                revisits,
                entry,
            );
        }
        // The newest state already covers this one, so only its reach can grow. It stays queued,
        // because `seen` lists that reach as scheduled.
        let unchanged = reach == last.reach;
        self.pending.push(last);
        if unchanged {
            return false;
        }
        // Enqueueing would split a union of proven and possible reach and bring both back here.
        let reach = match reach.event_reach() {
            ReplayReach::Incomplete(_) => state.reach,
            _ => reach,
        };
        R::enqueue(
            self,
            ReplayState {
                state: joined,
                reach,
            },
            revisits,
            entry,
        )
    }

    pub(super) fn take_pending(&mut self) -> PendingReplayStates<R> {
        if !self.pending.is_empty() {
            R::advance(&mut self.seen);
        }
        std::mem::take(&mut self.pending)
    }

    pub(super) fn into_pending(self) -> PendingReplayStates<R> {
        self.pending
    }
}

impl<R: ReplayCondition> IntoIterator for ReplayStates<R> {
    type Item = ReplayState<R>;
    type IntoIter = <PendingReplayStates<R> as IntoIterator>::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        self.into_pending().into_iter()
    }
}

#[cfg(feature = "detailed_timers")]
#[derive(Clone, Copy)]
pub(crate) enum BorrowTimingOwner {
    BaseConverge,
    GeneratedRecheck,
}

#[cfg(feature = "detailed_timers")]
#[derive(Clone, Copy)]
pub(crate) struct BorrowTiming {
    pub(crate) owner: BorrowTimingOwner,
    pub(crate) context: Option<crate::timing::TimingContext>,
}

#[cfg(feature = "detailed_timers")]
impl BorrowTiming {
    /// All nested borrow metrics use the same Detailed channel and command scope.
    pub(crate) fn when_detailed(
        owner: BorrowTimingOwner,
        context: Option<crate::timing::TimingContext>,
    ) -> Option<Self> {
        crate::timing::timing_metric_active(
            crate::timing::TimingMetric::FrontendBorrowConvergeFirstExtraction,
        )
        .then_some(Self { owner, context })
    }

    pub(crate) fn for_generated_recheck(self) -> Self {
        Self {
            owner: BorrowTimingOwner::GeneratedRecheck,
            ..self
        }
    }

    pub(crate) fn start(
        self,
        base: crate::timing::TimingMetric,
        generated: crate::timing::TimingMetric,
    ) -> crate::timing::PipelineTimingGuardAttributed {
        let metric = match self.owner {
            BorrowTimingOwner::BaseConverge => base,
            BorrowTimingOwner::GeneratedRecheck => generated,
        };
        crate::timing::PipelineTimingGuardAttributed::new(metric, || self.context)
    }
}

pub(super) struct BorrowTransferContext<'a> {
    // WHAT: shared lookup/diagnostic tables for one function transfer pass.
    // WHY: avoids repeated module scans while statements/terminators are analyzed.
    pub external_package_registry: &'a ExternalPackageRegistry,
    pub public_call_summaries: &'a FxHashMap<FunctionId, PublicCallSummary>,
    pub imported_call_summaries: &'a FxHashMap<OriginFunctionId, PublicCallSummary>,
    pub callback_call_summaries: &'a FxHashMap<CallbackContractId, PublicCallSummary>,
    pub module_private_call_summaries:
        &'a FxHashMap<ModulePrivateExecutableIdentity, PublicCallSummary>,
    pub generated_call_summaries: &'a FxHashMap<GeneratedFunctionIdentity, PublicCallSummary>,
    pub local_types: &'a FxHashMap<LocalId, TypeId>,
    pub structs: &'a [HirStruct],
    pub choices: &'a [HirChoice],
    pub expressions: &'a HirExpressionStore,
    pub call_operands: Option<&'a CallOperandSchedule>,
    pub guard_selections: &'a HirSideTable,
    pub retention_ports: Option<(&'a [EntryPort], &'a [LocalId])>,
    pub scoped_operand_holders: Option<&'a FxHashSet<LocalId>>,
    pub type_environment: &'a TypeEnvironment,
    pub type_projection:
        crate::compiler_frontend::canonical_type_identity::CanonicalTypeProjectionContext<'a>,
    pub diagnostics: BorrowDiagnostics<'a>,
    pub typed_call_cache: crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::TypedCallCache,
    #[cfg(feature = "detailed_timers")]
    pub timing: Option<BorrowTiming>,
}

impl BorrowTransferContext<'_> {
    pub(super) fn is_scoped_operand_holder(&self, local: LocalId) -> bool {
        self.scoped_operand_holders
            .is_some_and(|holders| holders.contains(&local))
    }

    pub(super) fn call_operand_edge_exits(
        &self,
        source: BlockId,
        index: usize,
    ) -> &[CallOperandSiteId] {
        self.call_operands
            .map_or(&[], |schedule| schedule.successor_exits(source, index))
    }
}

/// The storage queries use local indices, not validation's dense liveness tables.
#[derive(Clone, Copy)]
pub(super) struct OperationView<'a> {
    pub local_ids: &'a [LocalId],
    pub local_indices: &'a FxHashMap<LocalId, usize>,
    pub local_mutable: &'a [bool],
    pub local_has_in_place_mutation_surface: &'a [bool],
    pub block_successors: &'a FxHashMap<BlockId, Vec<BlockId>>,
    pub local_first_write_order: &'a [i32],
    pub acyclic_entry_block: Option<BlockId>,
    pub entry_roots: Option<&'a RootSet>,
}

impl<'a> OperationView<'a> {
    pub(super) fn from_layout(layout: &'a FunctionLayout) -> Self {
        Self {
            local_ids: &layout.local_ids,
            local_indices: &layout.local_index_by_id,
            local_mutable: &layout.local_mutable,
            local_has_in_place_mutation_surface: &layout.local_has_in_place_mutation_surface,
            block_successors: &layout.block_successors,
            local_first_write_order: &layout.local_first_write_order,
            acyclic_entry_block: layout.acyclic_entry_block,
            entry_roots: None,
        }
    }

    pub(super) fn index_of(self, local: LocalId) -> Option<usize> {
        self.local_indices.get(&local).copied()
    }

    pub(super) fn local_count(self) -> usize {
        self.local_ids.len()
    }
}

/// Per-block orders are packed alongside the HIR operations, not across every local.
pub(super) struct SparseBlockView<'a> {
    pub operations: OperationView<'a>,
    pub statement_orders: &'a [i32],
    pub statement_positions: &'a [usize],
    pub scheduled_positions: &'a [usize],
    pub terminator_order: i32,
    pub transfer_terminator: bool,
    pub scheduled_terminator: bool,
    pub structural_calls: &'a [usize],
    pub structural_terminator: bool,
    pub call_components: Option<&'a BTreeMap<usize, Vec<SupportId>>>,
    pub replay: Option<SparseReplayOverrides<'a>>,
}

/// Independently replayed linear components retain their executed-prefix
/// effects separately from the post-state that returns from each call.
#[derive(Clone, Copy)]
pub(super) struct SparseReplayOverrides<'a> {
    pub projected_calls: &'a BTreeMap<usize, SparseCallProjection>,
    pub statement_effects: &'a RefCell<BTreeMap<i32, SparseStatementEffects>>,
}

pub(super) struct SparseCallProjection {
    pub success: Lane,
    pub ports: Rc<[SupportId]>,
    pub permissions: BTreeMap<usize, SparsePermissionProjection>,
    pub observed: BTreeSet<Lane>,
}

/// Partition a dispatch prerequisite into this support's factor and foreign
/// factors resolved from the other supports' matching executions.
#[derive(Default, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct SparsePermissionProjection {
    pub local: Option<Lane>,
    pub foreign: Option<Lane>,
}

#[derive(Default, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct SparsePermissionPrerequisite {
    pub local: ReplayReach,
    pub foreign: Option<Lane>,
}

pub(super) type SparsePermissions =
    BTreeMap<SparsePermissionPrerequisite, BTreeSet<PermissionTarget>>;

/// Executed effects precede the returning arm at the same statement.
#[derive(Default)]
pub(super) struct SparseStatementEffects {
    pub retained: BTreeMap<Option<Lane>, BTreeSet<usize>>,
    pub permissions: SparsePermissions,
    pub returning_conditions: BTreeMap<Lane, ReplayReach>,
    pub continuation: ReplayReach,
    pub returns: bool,
}

/// The mutable portion of one seeded predecessor's boundary vocabulary.
#[derive(Default)]
pub(super) struct PermissionEntries {
    pub cells: FxHashMap<CellId, SmallSet<PortId>>,
    pub allocations: FxHashMap<AllocId, SmallSet<PortId>>,
    pub views: FxHashMap<AllocId, PortId>,
    pub edges: FxHashMap<(PortId, FieldKey), PortId>,
}

impl PermissionEntries {
    pub(super) fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.allocations.is_empty()
    }

    /// A quotient identifies storage, not authority. Use a known occurrence
    /// to select its own route, never another entry route to the same allocation.
    fn observed_views(
        &self,
        candidates: &SmallSet<PortId>,
        views: &[AllocId],
    ) -> Option<SmallSet<PortId>> {
        let mut observed = SmallSet::Empty;
        for view in views {
            let &port = self.views.get(view)?;
            if candidates.as_slice().contains(&port) {
                observed.insert(port);
            }
        }
        (!observed.as_slice().is_empty()).then_some(observed)
    }
}

pub(super) type PermissionSink<'a> =
    Option<(&'a PermissionEntries, &'a mut BTreeSet<PermissionTarget>)>;

#[derive(Clone, Copy, Default)]
pub(super) struct SparseExecution<'a> {
    pub entry: Option<&'a ReplayEntry<'a>>,
    pub permissions: Option<&'a PermissionEntries>,
    pub ordered: Option<&'a OrderedCapture<'a>>,
}

/// Qualified-only scratch. The normal assignment's permission sink supplies
/// the resolved predecessor coordinate at each executed statement.
pub(super) struct OrderedCapture<'a> {
    pub positions: &'a [usize],
    pub stream: &'a OrderedStream,
    pub visited: Cell<usize>,
    pub forwarded: bool,
}

impl OrderedCapture<'_> {
    fn next_operation(&self) -> Option<(PortId, Option<&std::sync::Arc<OrderedFreshRecipe>>)> {
        if self.forwarded {
            return None;
        }
        self.stream.operation(self.visited.get())
    }

    fn record(
        &self,
        diagnostics: &BorrowDiagnostics<'_>,
        position: usize,
        targets: &BTreeSet<PermissionTarget>,
        port: Option<PortId>,
    ) -> Result<(), BorrowCheckError> {
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(FrontendCounter::BorrowOrderedExtractionStages, 1);
        if self.forwarded {
            return Ok(());
        }
        let next = self.visited.get();
        if self.positions.get(next) != Some(&position)
            || targets.len() != 1
            || port.is_none_or(|port| !targets.contains(&PermissionTarget::Cell(port)))
        {
            return Err(diagnostics.internal_error(
                "Certified ordered store disagrees with executed predecessor authority",
            ));
        }
        self.visited.set(next + 1);
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(FrontendCounter::BorrowOrderedExtractionSteps, 1);
        Ok(())
    }
}

#[inline]
fn record_sparse_events(
    entry: Option<&ReplayEntry<'_>>,
    incoming: &ReplayReach,
    local: BTreeSet<PermissionTarget>,
    stats: &mut BlockTransferStats,
    permissions: &mut SparsePermissions,
    linear: bool,
    retain: impl FnMut(Option<Lane>, BTreeSet<usize>),
) -> Result<(), BorrowCheckError> {
    if local.is_empty()
        && stats.conditioned_permissions.is_empty()
        && stats.executed_retention.is_empty()
    {
        return Ok(());
    }
    record_nonempty_sparse_events(entry, incoming, local, stats, permissions, linear, retain)
}

fn record_nonempty_sparse_events(
    entry: Option<&ReplayEntry<'_>>,
    incoming: &ReplayReach,
    local: BTreeSet<PermissionTarget>,
    stats: &mut BlockTransferStats,
    permissions: &mut SparsePermissions,
    linear: bool,
    mut retain: impl FnMut(Option<Lane>, BTreeSet<usize>),
) -> Result<(), BorrowCheckError> {
    let compose = |condition| {
        if let Some(entry) = entry {
            entry.extend(incoming, condition)
        } else {
            condition
        }
    };
    let mut record = |mut key: SparsePermissionPrerequisite,
                      targets: BTreeSet<_>|
     -> Result<(), BorrowCheckError> {
        if targets.is_empty() {
            return Ok(());
        }
        key.local = compose(key.local);
        if key.local.impossible() {
            return Ok(());
        }
        if !linear && key.local.has_unknown() {
            let entry = entry.expect("unresolved execution has a replay entry");
            let prefix =
                key.local
                    .permission_prefix(entry.ports, entry.congruence, Some(&entry.seeded));
            key.local = match prefix {
                Ok(Some(lane)) => ReplayReach::from_lane(lane),
                Ok(None) => return Ok(()),
                Err(()) => {
                    // The prerequisite's execution cannot be resolved at
                    // this receiver. Keep its upper bound so the permission
                    // stays enforced, broader than a resolved presentation
                    // would narrow it.
                    match std::mem::take(&mut key.local) {
                        ReplayReach::Unknown => ReplayReach::Any,
                        ReplayReach::Unresolved(lane) => ReplayReach::from_lane(lane),
                        ReplayReach::Incomplete(bounds) => ReplayReach::from_lane(bounds.possible),
                        _ => unreachable!("permission_prefix errors only on unknown reach"),
                    }
                }
            };
        }
        match permissions.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(targets);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                entry.get_mut().extend(targets);
            }
        }
        Ok(())
    };
    record(SparsePermissionPrerequisite::default(), local)?;
    for (key, targets) in std::mem::take(&mut stats.conditioned_permissions) {
        record(key, targets)?;
    }
    let roots = std::mem::take(&mut stats.executed_retention);
    if !roots.is_empty() {
        // The public retention bit is a may-effect. An unspelled
        // prerequisite cannot disprove it, nor can it prove a permission.
        let reach = compose(ReplayReach::Any);
        if !reach.impossible() {
            retain(
                reach
                    .possible_lane()
                    .filter(|lane| lane.structural_reach() != Some(true))
                    .cloned(),
                roots,
            );
        }
    }
    Ok(())
}

impl SparseStatementEffects {
    fn record(
        &mut self,
        entry: Option<&ReplayEntry<'_>>,
        reach: &ReplayReach,
        targets: BTreeSet<PermissionTarget>,
        stats: &mut BlockTransferStats,
    ) -> Result<(), BorrowCheckError> {
        record_sparse_events(
            entry,
            reach,
            targets,
            stats,
            &mut self.permissions,
            true,
            |condition, roots| {
                self.retained.entry(condition).or_default().extend(roots);
            },
        )?;
        for (source, caller) in std::mem::take(&mut stats.returning_conditions) {
            let caller = if let Some(entry) = entry {
                entry.extend(reach, caller)
            } else {
                caller
            };
            let previous = self
                .returning_conditions
                .entry(source)
                .or_insert(ReplayReach::Condition(Lane::Bottom));
            *previous = previous.union(caller);
        }
        Ok(())
    }

    fn returning(&mut self, reach: ReplayReach) {
        if self.returns {
            self.continuation = self.continuation.union(reach);
        } else {
            self.continuation = reach;
            self.returns = true;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn transfer_sparse_block<R: ReplayCondition>(
    context: &BorrowTransferContext<'_>,
    view: SparseBlockView<'_>,
    block: &HirBlock,
    state: ReplayState<R>,
    retained: &mut BTreeSet<usize>,
    entry: R::Entry<'_>,
    permission_entries: Option<&PermissionEntries>,
    permissions: &mut SparsePermissions,
    ordered: Option<&OrderedCapture<'_>>,
) -> Result<InlineVec<(ReplayState<R>, InvokeTransfer)>, BorrowCheckError> {
    if view.scheduled_positions.is_empty() && view.structural_calls.is_empty() {
        let positions = view
            .statement_positions
            .iter()
            .map(|&position| (position, false));
        return transfer_sparse_positions(
            context,
            view,
            block,
            state,
            retained,
            entry,
            permission_entries,
            permissions,
            ordered,
            positions,
        );
    }
    let mut selected = view.statement_positions.iter().copied().peekable();
    let mut scheduled = view.scheduled_positions.iter().copied().peekable();
    let mut structural = view.structural_calls.iter().copied().peekable();
    let positions = std::iter::from_fn(|| {
        let position = selected
            .peek()
            .into_iter()
            .chain(scheduled.peek())
            .chain(structural.peek())
            .copied()
            .min()?;
        scheduled.next_if_eq(&position);
        structural.next_if_eq(&position);
        Some((position, selected.next_if_eq(&position).is_none()))
    });
    transfer_sparse_positions(
        context,
        view,
        block,
        state,
        retained,
        entry,
        permission_entries,
        permissions,
        ordered,
        positions,
    )
}

#[allow(clippy::too_many_arguments)]
fn transfer_sparse_positions<R: ReplayCondition>(
    context: &BorrowTransferContext<'_>,
    view: SparseBlockView<'_>,
    block: &HirBlock,
    state: ReplayState<R>,
    retained: &mut BTreeSet<usize>,
    entry: R::Entry<'_>,
    permission_entries: Option<&PermissionEntries>,
    permissions: &mut SparsePermissions,
    ordered: Option<&OrderedCapture<'_>>,
    positions: impl Iterator<Item = (usize, bool)>,
) -> Result<InlineVec<(ReplayState<R>, InvokeTransfer)>, BorrowCheckError> {
    assert_eq!(block.statements.len(), view.statement_orders.len());
    let projection = R::projection(entry);
    let mut states = PendingReplayStates::Inline([Some(state), None, None]);
    for (position, schedule_only) in positions {
        let statement = &block.statements[position];
        let order = view.statement_orders[position];
        let call_components = view
            .call_components
            .and_then(|calls| calls.get(&position))
            .map(Vec::as_slice);
        let projected_call = view
            .replay
            .and_then(|replay| replay.projected_calls.get(&position));
        let mut effects = SparseStatementEffects::default();
        let mut next = ReplayStates::default();
        for ReplayState { mut state, reach } in states {
            let mut targets = BTreeSet::new();
            let mut stats = BlockTransferStats {
                sparse: true,
                schedule_only,
                ..Default::default()
            };
            let mut transfer = CallTransferContext::new(
                context,
                view.operations,
                Rc::make_mut(&mut state),
                block.id,
                order,
                context.diagnostics.statement_error_span(statement),
                &mut stats,
                None,
            );
            transfer.call_components = call_components;
            transfer.projected_call = projected_call;
            transfer.event_entry = projection;
            transfer.permissions = permission_entries.map(|entries| (entries, &mut targets));
            let operation = ordered.and_then(OrderedCapture::next_operation);
            let fresh = operation.and_then(|(_, recipe)| recipe.map(std::sync::Arc::as_ref));
            transfer_statement_operation(&mut transfer, statement, fresh)?;
            if let Some(ordered) = ordered {
                ordered.record(
                    &context.diagnostics,
                    position,
                    &targets,
                    operation.map(|(port, _)| port),
                )?;
            }
            if view.replay.is_some() {
                effects.record(projection, reach.event_reach(), targets, &mut stats)?;
            } else {
                record_sparse_events(
                    projection,
                    reach.event_reach(),
                    targets,
                    &mut stats,
                    permissions,
                    false,
                    |_, roots| retained.extend(roots),
                )?;
            }
            if !stats.diverges && !stats.deferred {
                if let Some(batch) = stats.sparse_call {
                    replay_sparse_call::<R>(
                        context,
                        block.id,
                        &[],
                        view.operations,
                        batch,
                        &[],
                        order,
                        state,
                        entry,
                        ordered
                            .filter(|capture| capture.forwarded)
                            .map(|capture| &capture.visited),
                        |state, continuation| {
                            let reach = reach.extend(entry, continuation);
                            if view.replay.is_some() {
                                effects.returning(reach.event_reach().clone());
                            }
                            next.insert(ReplayState { state, reach }, false, entry);
                        },
                        #[cfg(feature = "detailed_timers")]
                        context.timing,
                    )?;
                } else {
                    if view.replay.is_some() {
                        effects.returning(reach.event_reach().clone());
                    }
                    next.insert(ReplayState { state, reach }, false, entry);
                }
            }
        }
        states = next.into_pending();
        if let Some(replay) = view.replay {
            debug_assert_eq!(effects.returns, !states.is_empty());
            replay.statement_effects.borrow_mut().insert(order, effects);
        }
        if states.is_empty() {
            return Ok(InlineVec::Empty);
        }
    }
    let mut exits = InlineVec::Empty;
    let call_components = view
        .call_components
        .and_then(|calls| calls.get(&view.statement_orders.len()))
        .map(Vec::as_slice);
    let mut terminal_effects = SparseStatementEffects::default();
    for ReplayState { mut state, reach } in states {
        let mut stats = BlockTransferStats {
            sparse: true,
            schedule_only: !view.transfer_terminator,
            ..Default::default()
        };
        if view.transfer_terminator || view.scheduled_terminator || view.structural_terminator {
            let mut transfer = CallTransferContext::new(
                context,
                view.operations,
                Rc::make_mut(&mut state),
                block.id,
                view.terminator_order,
                context.diagnostics.terminator_error_span(block.id),
                &mut stats,
                None,
            );
            transfer.call_components = call_components;
            let mut targets = BTreeSet::new();
            transfer.event_entry = projection;
            transfer.permissions = permission_entries.map(|entries| (entries, &mut targets));
            transfer_terminator_operation(&mut transfer, context, &block.terminator)?;
            if view.replay.is_some() {
                terminal_effects.record(projection, reach.event_reach(), targets, &mut stats)?;
            } else {
                record_sparse_events(
                    projection,
                    reach.event_reach(),
                    targets,
                    &mut stats,
                    permissions,
                    false,
                    |_, roots| retained.extend(roots),
                )?;
            }
        }
        if !stats.diverges && !stats.deferred {
            if let Some(schedule) = context.call_operands {
                let terminal = schedule.exits(CallOperandEdge {
                    source: block.id,
                    successor: CallOperandSuccessor::Terminal,
                });
                if state.has_call_operand_exits(terminal) {
                    Rc::make_mut(&mut state).close_call_operand_sites(terminal);
                }
            }
            exits.push((ReplayState { state, reach }, stats.invoke));
        }
    }
    if let Some(replay) = view.replay
        && (!terminal_effects.permissions.is_empty() || !terminal_effects.retained.is_empty())
    {
        replay
            .statement_effects
            .borrow_mut()
            .insert(view.terminator_order, terminal_effects);
    }
    Ok(exits)
}

/// Only mandatory validation needs a borrow verdict, liveness or value facts.
pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) struct ValidationSink<
    'a,
    'tracker,
    'facts,
> {
    pub layout: &'a FunctionLayout,
    pub tracker: &'tracker mut StatementAccessTracker,
    pub value_facts: &'facts mut ValueFactBuffer,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum InvokeLane {
    Success,
    Error,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct InvokeLaneTransfer {
    pub captured: Option<CapturedCallBatch<crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::CapturedLane>>,
    pub sparse: Option<SparseCall>,
    pub unreachable: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct InvokeTransfer {
    pub success: InvokeLaneTransfer,
    pub error: InvokeLaneTransfer,
}

impl InvokeTransfer {
    pub(super) fn is_empty(&self) -> bool {
        [&self.success, &self.error]
            .into_iter()
            .all(|lane| lane.captured.is_none() && lane.sparse.is_none() && !lane.unreachable)
    }
}

/// Accumulated statistics and emitted facts for one block transfer.
#[derive(Debug, Default)]
pub(super) struct BlockTransferStats {
    // Counters.
    pub statements_analyzed: usize,
    pub terminators_analyzed: usize,
    pub conflicts_checked: usize,
    pub mutable_call_sites: usize,

    // Per-statement snapshots are diagnostic presentation data, not borrow facts.
    #[cfg(any(test, feature = "show_borrow_checker"))]
    pub statement_entry_states: Vec<(HirNodeId, BorrowStateSnapshot)>,

    // Emitted borrow facts.
    pub statement_facts: Vec<(HirNodeId, StatementBorrowFact)>,
    pub terminator_fact: Option<(BlockId, TerminatorBorrowFact)>,
    // Captured operation payloads are installed only after the outgoing edge kills old outcomes.
    pub invoke: InvokeTransfer,
    pub observations: ValueObservations,
    pub diverges: bool,
    pub deferred: bool,
    pub sparse: bool,
    pub schedule_only: bool,
    pub sparse_call: Option<SparseCall>,
    pub executed_retention: BTreeSet<usize>,
    pub conditioned_permissions: SparsePermissions,
    pub returning_conditions: BTreeMap<Lane, ReplayReach>,
}

/// Executes one forward transfer step for a single basic block.
///
/// The caller owns fixed-point scheduling. This function only applies local
/// transfer rules and emits borrow facts for the processed block.
pub(super) fn transfer_block(
    context: &BorrowTransferContext<'_>,
    layout: &FunctionLayout,
    block: &HirBlock,
    state: &mut BorrowState,
    value_fact_buffer: &mut ValueFactBuffer,
    #[cfg(any(test, feature = "show_borrow_checker"))] capture_snapshots: bool,
) -> Result<BlockTransferStats, BorrowCheckError> {
    let mut stats = BlockTransferStats::default();

    for statement in &block.statements {
        #[cfg(any(test, feature = "show_borrow_checker"))]
        if capture_snapshots {
            stats
                .statement_entry_states
                .push((statement.id, state.to_snapshot(layout.authored_locals())));
        }
        transfer_statement(
            context,
            layout,
            state,
            block.id,
            statement,
            &mut stats,
            value_fact_buffer,
        )?;
        stats.statements_analyzed += 1;
        if stats.diverges {
            #[cfg(test)]
            state.assert_allocation_incidence();
            return Ok(stats);
        }
    }

    transfer_terminator(
        context,
        layout,
        state,
        block.id,
        &block.terminator,
        &mut stats,
        value_fact_buffer,
    )?;
    stats.terminators_analyzed += 1;

    // Aggregate literal children in return terminators receive optional transfer analysis.
    let mut aggregate_context = AggregateTransferContext {
        diagnostics: &context.diagnostics,
        expressions: context.expressions,
        value_fact_buffer,
    };

    match &block.terminator {
        HirTerminator::Return(values) => {
            let terminator_order = layout.terminator_order_or_unknown(block.id);
            let location = context.diagnostics.terminator_error_span(block.id);
            for value in context.expressions.values(*values) {
                transfer_aggregate_expression_ownership(
                    layout,
                    state,
                    *value,
                    block.id,
                    terminator_order,
                    location,
                    &mut aggregate_context,
                )?;
            }
        }
        HirTerminator::ReturnError(value) => {
            let terminator_order = layout.terminator_order_or_unknown(block.id);
            let location = context.diagnostics.terminator_error_span(block.id);
            transfer_aggregate_expression_ownership(
                layout,
                state,
                *value,
                block.id,
                terminator_order,
                location,
                &mut aggregate_context,
            )?;
        }
        HirTerminator::Invoke { operation, .. } => {
            let terminator_order = layout.terminator_order_or_unknown(block.id);
            let location = context.diagnostics.terminator_error_span(block.id);
            for value in operation.operands(context.expressions) {
                transfer_aggregate_expression_ownership(
                    layout,
                    state,
                    value,
                    block.id,
                    terminator_order,
                    location,
                    &mut aggregate_context,
                )?;
            }
        }
        HirTerminator::NeverCall { args, .. } => {
            // Evaluated arguments keep their aggregate ownership and optional-transfer effects
            // before the call diverges, exactly like an ordinary call's arguments.
            let terminator_order = layout.terminator_order_or_unknown(block.id);
            let location = context.diagnostics.terminator_error_span(block.id);
            for value in context.expressions.values(*args) {
                transfer_aggregate_expression_ownership(
                    layout,
                    state,
                    *value,
                    block.id,
                    terminator_order,
                    location,
                    &mut aggregate_context,
                )?;
            }
        }
        _ => {}
    }

    if let Some(schedule) = context.call_operands
        && !stats.deferred
    {
        state.close_call_operand_sites(schedule.exits(CallOperandEdge {
            source: block.id,
            successor: CallOperandSuccessor::Terminal,
        }));
    }
    let (_, terminator_fact) = stats
        .terminator_fact
        .as_mut()
        .expect("a checked terminator should have a fact");
    terminator_fact.values = value_fact_buffer.finish_use(layout);
    #[cfg(test)]
    state.assert_allocation_incidence();
    Ok(stats)
}
