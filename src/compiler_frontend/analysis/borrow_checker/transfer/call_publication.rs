//! Captured call effects and the selected receiving transaction.

mod ordered_fresh;

#[cfg(test)]
mod tests;

use super::super::state::allocation_layer::bindings::{BindingAlt, BindingTarget, Origin};
use super::super::state::allocation_layer::identity::{
    AllocId, CellId, FieldKey, WrapperAge, WrapperId,
};
use super::super::state::allocation_layer::places::{AddressSet, ResolvedPlace};
use super::super::state::allocation_layer::publication::{
    FamilyMember, PublicationCarriers, Replacement,
};
use super::super::state::allocation_layer::retirement::AllocationRetirement;
use super::super::state::layout::OrderKey;
use super::super::state::roots::RootSet;
use super::super::state::store::TypedStore;
use super::super::state::{
    BorrowState, CapturedValue, Coverage, LocalState, SmallSet, StoredValue, ValueAlt, ValueKind,
    remap_dependencies,
};
use super::access::call_capture::{ReachLayout, step_graph};
use super::access::call_match::{
    GuardCondition, MatchedComponent, MatchedLane, canonicalise_capture, merge_capture,
};
use super::access::call_opaque::CapturedUncertainty;
use super::access::overlap::{AccessFootprint, Overlap, PlaceUse, overlap};
use super::facts::Demand;
use super::observations::{ObservationBoundary, ObservationCheckpoint, ValueObservations};
use super::{InlineVec, OperationView};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::ids::TypeId;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::public_call_summary::typed;
#[cfg(feature = "detailed_timers")]
use crate::timing::TimingMetric;
#[cfg(test)]
pub(super) use ordered_fresh::ORDERED_FRESH_TRACE;
pub(super) use ordered_fresh::{OrderedFresh, OrderedFreshStep, OrderedFreshStorage};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::collections::BTreeMap;

/// Evaluation fixes the address of an update; a definition instead creates
/// a new slot whose incoming value can still name predecessor storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum CapturedDestination {
    Define(usize),
    Update {
        actor: usize,
        address: crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::AddressSet,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CapturedDetachment {
    pub holders: Vec<AllocId>,
    pub map: bool,
    /// The result ordinal, not the actor spelling of the receiving place.
    pub result: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CapturedCallBatch<Post = crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::CapturedPost> {
    pub post: Post,
    pub destinations: InlineVec<CapturedDestination>,
    pub member_reads: Demand,
    pub checkpoints: Vec<ObservationCheckpoint>,
    pub detachment: Option<CapturedDetachment>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum CallPublicationPhase {
    Mandatory,
    Sparse,
}

#[cfg(test)]
type CallObservationProbe = Box<
    dyn FnMut(CallPublicationPhase, OperationView<'_>, OrderKey, &BorrowState, &ValueObservations),
>;

#[cfg(test)]
thread_local! {
    static CALL_OBSERVATION_PROBE: std::cell::RefCell<Option<CallObservationProbe>> =
        const { std::cell::RefCell::new(None) };
}

/// Observe net receiving transactions for a scoped test run. The view and
/// order identify a site in the caller's already lowered HIR.
#[cfg(test)]
pub(in crate::compiler_frontend::analysis::borrow_checker) fn with_call_observation_probe<T>(
    probe: impl FnMut(
        CallPublicationPhase,
        OperationView<'_>,
        OrderKey,
        &BorrowState,
        &ValueObservations,
    ) + 'static,
    run: impl FnOnce() -> T,
) -> T {
    struct Restore(Option<CallObservationProbe>);
    impl Drop for Restore {
        fn drop(&mut self) {
            drop(CALL_OBSERVATION_PROBE.with(|slot| slot.replace(self.0.take())));
        }
    }
    let _restore = Restore(CALL_OBSERVATION_PROBE.with(|slot| slot.replace(Some(Box::new(probe)))));
    run()
}

#[cfg(test)]
pub(in crate::compiler_frontend::analysis::borrow_checker) fn apply_captured_call_batch(
    view: OperationView<'_>,
    batch: CapturedCallBatch<impl CapturedPosts>,
    outcomes: impl IntoIterator<Item = usize>,
    order: OrderKey,
    state: &mut BorrowState,
) -> Result<ValueObservations, crate::compiler_frontend::compiler_errors::InfrastructureFailure> {
    apply_captured_call_batch_from(
        view,
        Cow::Owned(batch),
        outcomes,
        order,
        state,
        #[cfg(feature = "detailed_timers")]
        None,
    )
}

/// Apply the captures of one selected outcome and no effects from its sibling.
/// Reads use entry coordinates; a receiving destination never supplies a
/// source for another captured operation.
pub(in crate::compiler_frontend::analysis::borrow_checker) fn apply_captured_call_batch_from<
    P: CapturedPosts,
>(
    view: OperationView<'_>,
    batch: Cow<'_, CapturedCallBatch<P>>,
    outcomes: impl IntoIterator<Item = usize>,
    order: OrderKey,
    state: &mut BorrowState,
    #[cfg(feature = "detailed_timers")] timing: Option<
        crate::compiler_frontend::analysis::borrow_checker::transfer::BorrowTiming,
    >,
) -> Result<ValueObservations, crate::compiler_frontend::compiler_errors::InfrastructureFailure> {
    if batch
        .post
        .posts()
        .flat_map(|post| &post.results)
        .any(|result| result.slot >= batch.destinations.len())
    {
        return Err(
            crate::compiler_frontend::public_call_summary::allocation_error(
                "typed call result has no receiving destination",
            ),
        );
    }
    #[cfg(feature = "detailed_timers")]
    let _publication_timing = timing.map(|timing| {
        timing.start(
            TimingMetric::FrontendBorrowConvergePublication,
            TimingMetric::FrontendGeneratedBorrowPublication,
        )
    });
    let layout = view;
    let mut observations = ValueObservations::default();
    let (mut post, mut destinations, mut detachment) = match batch {
        Cow::Owned(batch) => {
            for checkpoint in batch.checkpoints {
                observations.split(ObservationBoundary::Checkpoint(checkpoint));
            }
            observations.tail.read(batch.member_reads);
            (
                Cow::Owned(batch.post),
                Cow::Owned(batch.destinations),
                batch.detachment.map(Cow::Owned),
            )
        }
        Cow::Borrowed(batch) => {
            for checkpoint in &batch.checkpoints {
                observations.split(ObservationBoundary::Checkpoint(checkpoint.clone()));
            }
            observations.tail.read(batch.member_reads.clone());
            (
                Cow::Borrowed(&batch.post),
                Cow::Borrowed(&batch.destinations),
                batch.detachment.as_ref().map(Cow::Borrowed),
            )
        }
    };
    let mut retired = SmallSet::Empty;
    // Include immediate definitions as well as the predecessor's invoke outcomes.
    let slots = 0..destinations.len();
    let retirement_order = outcomes.into_iter().map(Ok).chain(slots.map(Err));
    for next in retirement_order {
        let index = match next {
            Ok(index) => index,
            Err(slot) => match destinations[slot] {
                CapturedDestination::Define(index) => index,
                CapturedDestination::Update { .. } => continue,
            },
        };
        if retired.as_slice().binary_search(&index).is_ok() {
            continue;
        }
        retired.insert(index);
        let wrapper = WrapperId::current(index);
        let retained = post.posts().any(|post| post.names_wrapper(wrapper))
            || destinations.iter().any(|destination| {
                matches!(destination, CapturedDestination::Update { address, .. }
                    if address.cells().contains(&CellId::Slot(wrapper)))
            });
        if !retained
            && layout.local_first_write_order[index] == order
            && state.can_publish_first_definition(index)
            && !post.posts().any(|post| post.names_current_allocation(state, index))
            && !destinations.iter().any(|destination| {
                matches!(destination, CapturedDestination::Update { address, .. }
                    if address.captures_current(index, |id| state.is_current_allocation_of(id, index)))
            })
        {
            continue;
        }
        let before = observations.before_retirement(state, index, true);
        if retained {
            state.retain_captured_wrapper(index);
        }
        let retirement = state.retire_binding_allocation(index, order);
        state.update_local_state(index, LocalState::uninit(layout.local_count()));
        observations.after_retirement(before, state, retirement);
        post.to_mut().remap(state, retirement);
        remap_receivers(&mut destinations, &mut detachment, state, retirement);
    }

    let (mut results, receipt) = P::apply_capture(post, state, layout.local_mutable, order)?;
    observations.publish(receipt);
    // Native definitions can implicitly observe allocations that receiving
    // updates retire. Install those observers before freezing the old contents.
    if results.len() > 1 && !results[0].explicit_slot_payload {
        let is_update = |slot| matches!(destinations[slot], CapturedDestination::Update { .. });
        if results
            .windows(2)
            .any(|pair| is_update(pair[0].slot) && !is_update(pair[1].slot))
        {
            results.sort_unstable_by_key(|result| (is_update(result.slot), result.slot));
        }
    }
    let mut receiving = results.into_iter();
    let mut detached_result = None;
    while let Some(mut result) = receiving.next() {
        let replaced_slot = match &destinations[result.slot] {
            CapturedDestination::Define(_) => None,
            CapturedDestination::Update { address, .. } => address.definite(),
        };
        if let Some(CellId::Slot(wrapper)) = replaced_slot
            && !wrapper.is_call_owned()
            && layout.local_has_in_place_mutation_surface[wrapper.local]
        {
            // Replacing an owned value retires its allocation, not the slot.
            let before = observations.before_retirement(state, wrapper.local, false);
            let retirement = state.retire_slot_value(wrapper.local, order);
            observations.after_retirement(before, state, retirement);
            result.remap(state, retirement);
            for pending in receiving.as_mut_slice() {
                pending.remap(state, retirement);
            }
            remap_receivers(&mut destinations, &mut detachment, state, retirement);
        }
        let (actor, address, definition) = match &destinations[result.slot] {
            CapturedDestination::Define(index) => {
                let local = if result.explicit_slot_payload {
                    LocalState::slot(layout.local_count())
                } else {
                    LocalState::slot_from_value_roots(
                        result
                            .roots
                            .take()
                            .unwrap_or_else(|| RootSet::empty(layout.local_count())),
                    )
                };
                state.update_local_state(*index, local);
                // A native definition without a payload denotes the implicit
                // slot. An update with that same value still publishes a write.
                if !result.explicit_slot_payload && result.value.is_empty() {
                    continue;
                }
                (*index, Cow::Owned(state.resolve_cells(*index)), true)
            }
            CapturedDestination::Update { actor, address } => {
                (*actor, Cow::Borrowed(address), false)
            }
        };
        use self::CapturedDerivation;
        let derivation = match result.derivation {
            Some(CapturedDerivation::Roots(roots)) => roots,
            source => {
                let mut roots = RootSet::empty(layout.local_count());
                if let Some(CapturedDerivation::Wrapper(wrapper)) = source
                    && wrapper.local < layout.local_count()
                    && retired.as_slice().binary_search(&wrapper.local).is_err()
                {
                    roots.insert(wrapper.local);
                }
                roots
            }
        };
        let slot = match address.definite() {
            Some(CellId::Slot(wrapper)) if !wrapper.is_call_owned() => wrapper.local,
            _ => actor,
        };
        let readonly = result.value.readonly();
        if detachment
            .as_ref()
            .is_some_and(|removal| removal.result == Some(result.slot))
        {
            detached_result = match address.definite() {
                Some(CellId::Slot(wrapper))
                    if wrapper.age
                        == crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::WrapperAge::Current =>
                {
                    Some(wrapper.local)
                }
                _ => None,
            };
        }
        let mut store =
            TypedStore::receive_result(address.into_owned(), result.value, actor, readonly);
        if result.explicit_slot_payload {
            store = store.with_explicit_slot_payload();
        }
        if result.explicit_slot_payload || !definition {
            store = store.with_slot_roots(
                result
                    .roots
                    .unwrap_or_else(|| RootSet::empty(layout.local_count())),
            );
        }
        observations.publish(state.publish_store(&store));
        state.mark_slot_derivation(slot, derivation);
    }
    if let Some(detachment) = detachment {
        // Removal observes the newly installed receiver before detaching it.
        observations.publish(state.remove_alloc_element(
            &detachment.holders,
            detachment.map,
            detached_result,
        ));
    }
    observations.prune_retired_wrappers(state);
    #[cfg(test)]
    CALL_OBSERVATION_PROBE.with(|slot| {
        if let Some(probe) = &mut *slot.borrow_mut() {
            probe(P::TEST_PHASE, view, order, state, &observations);
        }
    });
    Ok(observations)
}

fn remap_receivers(
    destinations: &mut Cow<'_, InlineVec<CapturedDestination>>,
    detachment: &mut Option<Cow<'_, CapturedDetachment>>,
    state: &BorrowState,
    retirement: AllocationRetirement,
) {
    if destinations
        .iter()
        .any(|destination| matches!(destination, CapturedDestination::Update { .. }))
    {
        for destination in destinations.to_mut().iter_mut() {
            if let CapturedDestination::Update { address, .. } = destination {
                address.remap_allocations(state, retirement);
            }
        }
    }
    if let Some(detachment) = detachment {
        for holder in &mut detachment.to_mut().holders {
            retirement.remap_id(state, holder);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CapturedBinding {
    pub target: WrapperId,
    pub update: BindingEdit,
    pub replace: Replacement,
    pub roots: Option<RootSet>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum BindingEdit {
    Slot,
    Link {
        targets: SmallSet<WrapperId>,
        writable: bool,
        coverage: Coverage,
        origin: Option<Origin>,
        routes: Option<AddressSet>,
    },
    Projected {
        addresses: AddressSet,
        writable: bool,
        origin: Option<Origin>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum CapturedEdit {
    Cell(TypedStore),
    NamedCell(Box<NamedCellWrite>),
    Family {
        receivers: Vec<AllocId>,
        coverage: Coverage,
        key: FieldKey,
        replace: Replacement,
        members: Vec<FamilyMember>,
    },
    /// Initialises only the named route, not its overlapping backing routes.
    RouteCell {
        holders: Vec<AllocId>,
        key: FieldKey,
        value: CapturedValue,
        distinct_occurrence: bool,
    },
    RouteFamily {
        receivers: Vec<AllocId>,
        key: FieldKey,
        members: Vec<FamilyMember>,
    },
    OrderedScalar(Box<OrderedScalar>),
    NamedOrderedScalar(Box<NamedOrderedScalar>),
    OrderedFresh(Box<OrderedFresh>),
}

/// Each step captures only an address; the stream shares one independent scalar payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct OrderedScalar {
    pub(super) steps: Vec<OrderedScalarStep>,
    pub(super) replace: Replacement,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OrderedScalarStep {
    pub(super) address: AddressSet,
    #[cfg(test)]
    pub(super) port: typed::PortId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct NamedCellWrite {
    pub(super) store: TypedStore,
    pub(super) named: NamedCellFootprint,
}

/// Only a scalar sibling of a qualified fresh stream keeps selector evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct NamedOrderedScalar {
    pub(super) scalar: OrderedScalar,
    pub(super) named: Box<[Option<NamedCellFootprint>]>,
}

#[cfg(test)]
type OrderedScalarTrace = Vec<(typed::PortId, Option<CellId>)>;

#[cfg(test)]
thread_local! {
    pub(super) static ORDERED_SCALAR_TRACE: std::cell::RefCell<Option<OrderedScalarTrace>> =
        const { std::cell::RefCell::new(None) };
}

impl OrderedScalar {
    fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(
            FrontendCounter::BorrowOrderedReceiverRekeys,
            self.steps.len(),
        );
        for step in &mut self.steps {
            step.address.remap_allocations(state, retirement);
        }
    }

    fn apply(&self, state: &mut BorrowState, possible: bool) -> PublicationCarriers {
        let address = AddressSet::from_cells([], Coverage::Complete);
        let scalar = CapturedValue {
            alternatives: vec![ValueAlt::plain(ValueKind::Scalar)],
            ..Default::default()
        };
        let write = if possible || self.replace == Replacement::May {
            TypedStore::write_cells(address, scalar)
        } else {
            TypedStore::replace_cells(address, scalar)
        };
        let mut net = PublicationCarriers::default();
        for step in &self.steps {
            #[cfg(test)]
            ORDERED_SCALAR_TRACE.with(|trace| {
                if let Some(trace) = &mut *trace.borrow_mut() {
                    trace.push((step.port, step.address.definite()));
                }
            });
            // A dep-free projected scalar introduces no carriers and cannot rekey.
            // Only the first kill of an entry carrier can contribute to this receipt.
            state.publish_projected_store_at(&write, &step.address, &mut net);
        }
        debug_assert!(
            net.introduced.is_empty()
                && net.introduced_routes.is_empty()
                && net.definite_old_routes.is_empty()
        );
        #[cfg(feature = "benchmark_counters")]
        {
            add_frontend_counter(
                FrontendCounter::BorrowOrderedReceiverSteps,
                self.steps.len(),
            );
            add_frontend_counter(
                FrontendCounter::BorrowOrderedReceiverReceipts,
                net.definite_old.len(),
            );
        }
        net
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CapturedResult {
    pub slot: usize,
    pub value: CapturedValue,
    pub roots: Option<RootSet>,
    pub explicit_slot_payload: bool,
    pub derivation: Option<CapturedDerivation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum CapturedDerivation {
    Wrapper(WrapperId),
    Roots(RootSet),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CapturedPost {
    pub bindings: Vec<CapturedBinding>,
    pub edits: Vec<CapturedEdit>,
    pub results: Vec<CapturedResult>,
    pub uncertainty: Option<Box<CapturedUncertainty>>,
    pub result_views: Option<CorrelatedResultViews>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct NamedCellFootprint {
    pub(super) selector: FieldKey,
    pub(super) prefixes: SmallSet<FieldKey>,
}

impl NamedCellFootprint {
    fn disjoint(&self, other: &Self) -> bool {
        self.selector != other.selector
            && !self.prefixes.contains(other.selector)
            && !other.prefixes.contains(self.selector)
    }
}

trait CollisionFootprint: From<AccessFootprint> {
    fn access(&self) -> &AccessFootprint;

    fn projected(address: AddressSet, _named: Option<&NamedCellFootprint>, _fresh: bool) -> Self {
        Self::from(AccessFootprint::cells(address, PlaceUse::Replace))
    }

    fn independently_disjoint(&self, _other: &Self) -> bool {
        false
    }
}

impl CollisionFootprint for AccessFootprint {
    fn access(&self) -> &AccessFootprint {
        self
    }
}

struct QualifiedWriteFootprint {
    access: AccessFootprint,
    named: Option<NamedCellFootprint>,
    fresh: bool,
}

impl From<AccessFootprint> for QualifiedWriteFootprint {
    fn from(access: AccessFootprint) -> Self {
        Self {
            access,
            named: None,
            fresh: false,
        }
    }
}

impl CollisionFootprint for QualifiedWriteFootprint {
    fn access(&self) -> &AccessFootprint {
        &self.access
    }

    fn projected(address: AddressSet, named: Option<&NamedCellFootprint>, fresh: bool) -> Self {
        Self {
            access: AccessFootprint::cells(address, PlaceUse::Replace),
            named: named.cloned(),
            fresh,
        }
    }

    fn independently_disjoint(&self, other: &Self) -> bool {
        (self.fresh || other.fresh)
            && self
                .named
                .as_ref()
                .zip(other.named.as_ref())
                .is_some_and(|(left, right)| left.disjoint(right))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct CorrelatedResultViews {
    pub(super) layout: ReachLayout,
    pub(super) row: u32,
    pub(super) support: typed::SupportId,
    pub(super) results: Vec<(usize, TypeId)>,
}

impl CorrelatedResultViews {
    fn install(
        &self,
        state: &mut BorrowState,
        mutable: &[bool],
        order: OrderKey,
        results: &mut [CapturedResult],
    ) {
        let root = state.call_row_view_id(order, self.layout.error, self.support.0, self.row);
        let mut pending = Vec::new();
        let mut seen = FxHashSet::default();
        for &(slot, ty) in &self.results {
            let Some(result) = results.iter_mut().find(|result| result.slot == slot) else {
                continue;
            };
            let view = state.alloc_child(root, FieldKey::Field(slot as u32));
            for value in &result.value.values {
                state.add_view_member(view, value.id);
            }
            pending.push((ty, view, result.value.values.clone()));
            result.value.views.push(view);
        }
        while let Some((ty, view, values)) = pending.pop() {
            for &(key, child) in &self.layout.types[&ty].children {
                if !self.layout.types[&child].allocation {
                    continue;
                }
                let mut child_graph = ResolvedPlace::from_values(&values, Vec::new());
                step_graph(state, mutable, &mut child_graph, key);
                if !child_graph.views.is_empty() {
                    for &child_view in &child_graph.views {
                        state.link_view(view, key, child_view);
                    }
                    continue;
                }
                // An omitted field still denotes the lazy child of this row,
                // not a field installed by another alternative after the join.
                let next_view = state.alloc_child(view, key);
                state.link_view(view, key, next_view);
                let mut children = Vec::new();
                for id in child_graph.ids {
                    state.add_view_member(next_view, id);
                    let explicit = self.layout.types[&child]
                        .children
                        .iter()
                        .any(|&(field, _)| {
                            state.alloc_group_is_explicit(id, field)
                                || state
                                    .interned_child(id, field)
                                    .is_some_and(|child| state.has_retained_facts(child))
                        });
                    if explicit && seen.insert((child, id)) {
                        children.push(StoredValue {
                            id,
                            writable: !child_graph.readonly,
                        });
                    }
                }
                if !children.is_empty() {
                    pending.push((child, next_view, children));
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum CapturedLane {
    Single(CapturedPost),
    Matched(MatchedLane),
    Refined(Vec<RefinedCallTuple>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct RefinedCallTuple {
    pub(super) conditions: InlineVec<GuardCondition>,
    pub(super) posts: InlineVec<CapturedPost>,
}

impl CapturedLane {
    pub(super) fn is_unreachable(&self) -> bool {
        match self {
            Self::Single(_) => false,
            Self::Matched(lane) => lane.is_empty(),
            Self::Refined(lane) => lane.is_empty(),
        }
    }
}

impl CapturedPosts for CapturedLane {
    fn posts(&self) -> impl Iterator<Item = &CapturedPost> {
        let (single, matched, refined) = match self {
            Self::Single(post) => (Some(post), &[][..], &[][..]),
            Self::Matched(lane) => (None, lane.as_slice(), &[][..]),
            Self::Refined(lane) => (None, &[][..], lane.as_slice()),
        };
        single
            .into_iter()
            .chain(matched.iter().flat_map(|stratum| {
                stratum
                    .components
                    .iter()
                    .flat_map(|component| component.alternatives.iter())
            }))
            .chain(refined.iter().flat_map(|tuple| tuple.posts.iter()))
    }

    fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        match self {
            Self::Single(post) => post.remap(state, retirement),
            Self::Matched(lane) => lane.remap(state, retirement),
            Self::Refined(lane) => {
                for tuple in lane {
                    tuple.posts.remap(state, retirement);
                    for condition in tuple.conditions.iter_mut() {
                        condition.remap(state, retirement);
                    }
                }
            }
        }
    }

    fn apply_capture(
        lane: Cow<'_, Self>,
        state: &mut BorrowState,
        mutable: &[bool],
        order: OrderKey,
    ) -> Result<(Vec<CapturedResult>, PublicationCarriers), InfrastructureFailure> {
        match lane {
            Cow::Owned(Self::Single(post)) => {
                CapturedPost::apply_post(Cow::Owned(post), state, mutable, order)
            }
            Cow::Borrowed(Self::Single(post)) => {
                CapturedPost::apply_post(Cow::Borrowed(post), state, mutable, order)
            }
            Cow::Owned(Self::Matched(lane)) => {
                MatchedLane::apply_capture(Cow::Owned(lane), state, mutable, order)
            }
            Cow::Borrowed(Self::Matched(lane)) => {
                MatchedLane::apply_capture(Cow::Borrowed(lane), state, mutable, order)
            }
            Cow::Owned(Self::Refined(lane)) => {
                apply_refined_tuples(lane.into_iter().map(Cow::Owned), state, mutable, order)
            }
            Cow::Borrowed(Self::Refined(lane)) => {
                apply_refined_tuples(lane.iter().map(Cow::Borrowed), state, mutable, order)
            }
        }
    }
}

fn apply_refined_tuples<'a>(
    tuples: impl IntoIterator<Item = Cow<'a, RefinedCallTuple>>,
    state: &mut BorrowState,
    mutable: &[bool],
    order: OrderKey,
) -> Result<(Vec<CapturedResult>, PublicationCarriers), InfrastructureFailure> {
    join_mandatory_alternatives(state, tuples, |tuple, state| {
        for condition in tuple.conditions.iter() {
            condition.apply(state);
        }
        let posts = match tuple {
            Cow::Borrowed(tuple) => Cow::Borrowed(&tuple.posts),
            Cow::Owned(tuple) => Cow::Owned(tuple.posts),
        };
        InlineVec::apply_capture(posts, state, mutable, order)
    })
}

pub(super) trait PostAlternatives {
    fn alternatives(&self) -> &[CapturedPost];
    fn alternatives_mut(&mut self) -> &mut [CapturedPost];
}

impl PostAlternatives for MatchedComponent {
    fn alternatives(&self) -> &[CapturedPost] {
        &self.alternatives
    }
    fn alternatives_mut(&mut self) -> &mut [CapturedPost] {
        &mut self.alternatives
    }
}

impl PostAlternatives for CapturedPost {
    fn alternatives(&self) -> &[CapturedPost] {
        std::slice::from_ref(self)
    }
    fn alternatives_mut(&mut self) -> &mut [CapturedPost] {
        std::slice::from_mut(self)
    }
}

pub(in crate::compiler_frontend::analysis::borrow_checker) trait CapturedPosts:
    Clone
{
    #[cfg(test)]
    const TEST_PHASE: CallPublicationPhase = CallPublicationPhase::Mandatory;

    fn posts(&self) -> impl Iterator<Item = &CapturedPost>;
    fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement);
    fn apply_capture(
        post: Cow<'_, Self>,
        state: &mut BorrowState,
        mutable: &[bool],
        order: OrderKey,
    ) -> Result<(Vec<CapturedResult>, PublicationCarriers), InfrastructureFailure>;
}

impl CapturedPosts for CapturedPost {
    fn posts(&self) -> impl Iterator<Item = &CapturedPost> {
        std::iter::once(self)
    }

    fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        CapturedPost::remap(self, state, retirement);
    }

    fn apply_capture(
        mut post: Cow<'_, Self>,
        state: &mut BorrowState,
        mutable: &[bool],
        order: OrderKey,
    ) -> Result<(Vec<CapturedResult>, PublicationCarriers), InfrastructureFailure> {
        // Qualified tuples have already checked collisions during grouped matching.
        if post.has_collisions::<AccessFootprint>(state) {
            post.to_mut().weaken_writes();
        }
        Self::apply_post(post, state, mutable, order)
    }
}

impl CapturedPosts for InlineVec<CapturedPost> {
    #[cfg(test)]
    const TEST_PHASE: CallPublicationPhase = CallPublicationPhase::Sparse;

    fn posts(&self) -> impl Iterator<Item = &CapturedPost> {
        self.iter()
    }

    fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        for post in self.iter_mut() {
            post.remap(state, retirement);
        }
    }

    fn apply_capture(
        tuple: Cow<'_, Self>,
        state: &mut BorrowState,
        mutable: &[bool],
        order: OrderKey,
    ) -> Result<(Vec<CapturedResult>, PublicationCarriers), InfrastructureFailure> {
        let tuple = match tuple {
            Cow::Owned(InlineVec::One(post)) => {
                return CapturedPost::apply_post(Cow::Owned(post), state, mutable, order);
            }
            Cow::Borrowed(InlineVec::One(post)) => {
                return CapturedPost::apply_post(Cow::Borrowed(post), state, mutable, order);
            }
            tuple => tuple,
        };
        if tuple.iter().any(|post| post.uncertainty.is_some()) {
            // Capture destination reach once over the whole known prefix.
            // In particular, an aliased suffix must not discover the fresh
            // graph allocated by a sibling certificate.
            let prefixes: InlineVec<_> = match tuple {
                Cow::Owned(rows) => rows
                    .into_iter()
                    .map(|post| CapturedPost::apply_prefix(Cow::Owned(post), state))
                    .collect(),
                Cow::Borrowed(rows) => rows
                    .iter()
                    .map(|post| CapturedPost::apply_prefix(Cow::Borrowed(post), state))
                    .collect(),
            };
            let targets = prefixes
                .iter()
                .map(|prefix| prefix.writable_targets(state, mutable))
                .collect::<Result<InlineVec<_>, InfrastructureFailure>>()?;
            let (mut results, mut receipt) = (Vec::new(), PublicationCarriers::default());
            for (prefix, targets) in prefixes.into_iter().zip(targets) {
                let (mut captured, publication) = prefix.finish(targets, state, mutable, order);
                results.append(&mut captured);
                receipt.append(publication);
            }
            results.sort_unstable_by_key(|result| result.slot);
            return Ok((results, receipt));
        }
        let (mut results, mut publication) = (Vec::new(), PublicationCarriers::default());
        let mut apply = |post| {
            let (mut captured, receipt) = CapturedPost::apply_post(post, state, mutable, order)?;
            results.append(&mut captured);
            publication.append(receipt);
            Ok::<_, InfrastructureFailure>(())
        };
        match tuple {
            Cow::Borrowed(tuple) => {
                for post in tuple.iter() {
                    apply(Cow::Borrowed(post))?;
                }
            }
            Cow::Owned(tuple) => {
                for post in tuple {
                    apply(Cow::Owned(post))?;
                }
            }
        }
        if results.windows(2).any(|pair| pair[0].slot > pair[1].slot) {
            results.sort_unstable_by_key(|result| result.slot);
        }
        Ok((results, publication))
    }
}

impl CapturedPosts for MatchedLane {
    fn posts(&self) -> impl Iterator<Item = &CapturedPost> {
        self.iter()
            .flat_map(|stratum| stratum.components.iter())
            .flat_map(|component| component.alternatives.iter())
    }

    fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        for stratum in self {
            for post in stratum
                .components
                .iter_mut()
                .flat_map(|component| component.alternatives.iter_mut())
            {
                post.remap(state, retirement);
            }
        }
    }

    fn apply_capture(
        lane: Cow<'_, Self>,
        state: &mut BorrowState,
        mutable: &[bool],
        order: OrderKey,
    ) -> Result<(Vec<CapturedResult>, PublicationCarriers), InfrastructureFailure> {
        if let [stratum] = lane.as_slice()
            && let [component] = &*stratum.components
            && component.alternatives.len() == 1
        {
            let post = match lane {
                Cow::Borrowed(lane) => Cow::Borrowed(&lane[0].components[0].alternatives[0]),
                Cow::Owned(mut lane) => Cow::Owned(
                    lane.pop()
                        .and_then(|mut stratum| stratum.components.pop())
                        .and_then(|mut component| component.alternatives.pop())
                        .expect("a single post was matched"),
                ),
            };
            let (mut results, receipt) = CapturedPost::apply_capture(post, state, mutable, order)?;
            if results.windows(2).any(|pair| pair[0].slot >= pair[1].slot) {
                // Same slot order and last-write rule as the product merge.
                results = results
                    .into_iter()
                    .map(|row| (row.slot, row))
                    .collect::<BTreeMap<_, _>>()
                    .into_values()
                    .collect();
            }
            return Ok((results, receipt));
        }
        join_mandatory_alternatives(state, lane.into_owned(), |mut stratum, state| {
            weaken_product_collisions(state, &mut stratum.components);
            let mut results = BTreeMap::new();
            let mut receipt = PublicationCarriers::default();
            // The caller joins only alternatives of one support at a time.
            // Applying these disjoint edits does not require their product.
            for component in stratum.components {
                let (component_results, changes) =
                    join_mandatory_alternatives(state, component.alternatives, |post, state| {
                        CapturedPost::apply_post(Cow::Owned(post), state, mutable, order)
                    })?;
                for result in component_results {
                    results.insert(result.slot, result);
                }
                receipt.append(changes);
            }
            Ok((results.into_values().collect(), receipt))
        })
    }
}

fn join_mandatory_alternatives<T>(
    state: &mut BorrowState,
    alternatives: impl IntoIterator<Item = T>,
    mut apply: impl FnMut(
        T,
        &mut BorrowState,
    )
        -> Result<(Vec<CapturedResult>, PublicationCarriers), InfrastructureFailure>,
) -> Result<(Vec<CapturedResult>, PublicationCarriers), InfrastructureFailure> {
    let mut alternatives = alternatives.into_iter().peekable();
    let Some(first) = alternatives.next() else {
        return Ok((Vec::new(), PublicationCarriers::default()));
    };
    if alternatives.peek().is_none() {
        return apply(first, state);
    }
    let base = state.clone();
    let (mut results, mut receipt) = apply(first, state)?;
    for alternative in alternatives {
        let mut branch = base.clone();
        let (incoming, changes) = apply(alternative, &mut branch)?;
        state.join_in_place(&branch);
        receipt.intersect(&changes);
        for source in incoming {
            match results.binary_search_by_key(&source.slot, |result| result.slot) {
                Ok(index) => {
                    let target = &mut results[index];
                    merge_capture(&mut target.value, source.value);
                    union_optional_roots(&mut target.roots, source.roots);
                    if !same_derivation(target.derivation.as_ref(), source.derivation.as_ref()) {
                        target.derivation = None;
                    }
                }
                Err(index) => results.insert(index, source),
            }
        }
    }
    Ok((results, receipt))
}

fn same_derivation(left: Option<&CapturedDerivation>, right: Option<&CapturedDerivation>) -> bool {
    match (left, right) {
        (Some(CapturedDerivation::Wrapper(a)), Some(CapturedDerivation::Wrapper(b))) => a == b,
        (Some(CapturedDerivation::Roots(a)), Some(CapturedDerivation::Roots(b))) => a == b,
        (None, None) => true,
        _ => false,
    }
}

pub(super) fn weaken_product_collisions(
    state: &BorrowState,
    components: &mut [impl PostAlternatives],
) {
    weaken_collisions_for::<AccessFootprint, _>(state, components);
}

pub(super) fn weaken_qualified_product_collisions(
    state: &BorrowState,
    components: &mut [CapturedPost],
) {
    weaken_collisions_for::<QualifiedWriteFootprint, _>(state, components);
}

fn weaken_collisions_for<F: CollisionFootprint, P: PostAlternatives>(
    state: &BorrowState,
    components: &mut [P],
) {
    if let [component] = components {
        for post in component.alternatives_mut() {
            post.weaken_collisions_for::<F>(state);
        }
        return;
    }
    let mut overlapping = FxHashSet::default();
    let mut binding_components = components.iter().enumerate().filter(|(_, component)| {
        component
            .alternatives()
            .iter()
            .any(|post| !post.bindings.is_empty())
    });
    if let Some(first) = binding_components.next()
        && let Some(second) = binding_components.next()
    {
        let mut owners = FxHashMap::default();
        for (index, component) in [first, second].into_iter().chain(binding_components) {
            for binding in component
                .alternatives()
                .iter()
                .flat_map(|post| &post.bindings)
            {
                if let Some(previous) = owners.insert(binding.target, index)
                    && previous != index
                {
                    overlapping.insert(previous);
                    overlapping.insert(index);
                }
            }
        }
    }
    // Weaken before collecting footprints: this can change family coverage.
    for index in overlapping.drain() {
        for post in components[index].alternatives_mut() {
            post.weaken_writes();
        }
    }

    // A component with no edits or suffix cannot contribute a cross-component write.
    let cross_component = components
        .iter()
        .filter(|component| {
            component
                .alternatives()
                .iter()
                .any(|post| !post.edits.is_empty() || post.uncertainty.is_some())
        })
        .take(2)
        .count()
        == 2;
    if !cross_component {
        for post in components
            .iter_mut()
            .flat_map(PostAlternatives::alternatives_mut)
        {
            post.weaken_collisions_for::<F>(state);
        }
        return;
    }

    let mut writes = Vec::new();
    for (index, component) in components.iter_mut().enumerate() {
        for post in component.alternatives_mut() {
            let start = writes.len();
            writes.extend(
                post.exact_write_footprints::<F>()
                    .map(|write| (index, write)),
            );
            if post.has_duplicate_bindings()
                || (post.edits.len() > 1 && has_write_collision(state, &writes[start..]))
            {
                post.weaken_writes();
                // Weakening family coverage can change the exact write footprints.
                writes.truncate(start);
                writes.extend(
                    post.exact_write_footprints::<F>()
                        .map(|write| (index, write)),
                );
            }
            writes.extend(
                post.suffix_write_footprints::<F>()
                    .map(|write| (index, write)),
            );
        }
    }
    visit_write_collisions(
        state,
        &writes,
        |left, right| left != right,
        |left, right| {
            overlapping.insert(left);
            overlapping.insert(right);
            false
        },
    );
    for index in overlapping {
        for post in components[index].alternatives_mut() {
            post.weaken_writes();
        }
    }
}

fn visit_write_collisions(
    state: &BorrowState,
    writes: &[(usize, impl CollisionFootprint)],
    compare: impl Fn(usize, usize) -> bool,
    mut collision: impl FnMut(usize, usize) -> bool,
) -> bool {
    use super::access::operand_index::OperandAccessIndex;
    let mut check = |left: usize, right: usize| {
        let (left_owner, left) = &writes[left];
        let (right_owner, right) = &writes[right];
        if !compare(*left_owner, *right_owner) {
            return false;
        }
        match overlap(state, left.access(), right.access()) {
            Overlap::No => return false,
            // Only independently resolved, certified named destinations
            // can prove disjointness despite an incomplete holder.
            Overlap::Unknown if left.independently_disjoint(right) => return false,
            _ => {}
        }
        collision(*left_owner, *right_owner)
    };
    // Short lists need neither postings nor a deduplication table.
    if writes.len() <= 4 {
        return (0..writes.len())
            .any(|left| ((left + 1)..writes.len()).any(|right| check(left, right)));
    }
    let mut index = OperandAccessIndex::new(
        writes.len(),
        writes
            .iter()
            .enumerate()
            .map(|(position, (_, write))| (position, write.access())),
    );
    writes.iter().enumerate().any(|(position, (_, access))| {
        index.any_later(state, position, access.access(), |later| {
            check(position, later)
        })
    })
}

fn has_write_collision(state: &BorrowState, writes: &[(usize, impl CollisionFootprint)]) -> bool {
    visit_write_collisions(state, writes, |_, _| true, |_, _| true)
}

impl CapturedBinding {
    fn names_wrapper(&self, wrapper: WrapperId) -> bool {
        self.target == wrapper
            || match &self.update {
                BindingEdit::Slot => false,
                BindingEdit::Link {
                    targets,
                    routes,
                    origin,
                    ..
                } => {
                    targets.as_slice().contains(&wrapper)
                        || routes
                            .as_ref()
                            .is_some_and(|route| route.cells().contains(&CellId::Slot(wrapper)))
                        || origin.is_some_and(|origin| {
                            origin.wrapper == wrapper || origin.owner == Some(wrapper)
                        })
                }
                BindingEdit::Projected {
                    addresses, origin, ..
                } => {
                    origin.is_some_and(|origin| {
                        origin.wrapper == wrapper || origin.owner == Some(wrapper)
                    }) || addresses.cells().contains(&CellId::Slot(wrapper))
                }
            }
    }

    fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        self.target = retirement.remap_wrapper(self.target);
        match &mut self.update {
            BindingEdit::Slot => {}
            BindingEdit::Link {
                targets,
                routes,
                origin,
                ..
            } => {
                *targets = SmallSet::from_iter(
                    targets
                        .as_slice()
                        .iter()
                        .copied()
                        .map(|wrapper| retirement.remap_wrapper(wrapper)),
                );
                if let Some(routes) = routes {
                    routes.remap_allocations(state, retirement);
                }
                remap_origin(origin, retirement);
            }
            BindingEdit::Projected {
                addresses, origin, ..
            } => {
                addresses.remap_allocations(state, retirement);
                remap_origin(origin, retirement);
            }
        }
    }

    fn apply(self, state: &mut BorrowState, replacement: Replacement) -> PublicationCarriers {
        let (alts, coverage, routes) = match self.update {
            BindingEdit::Slot => (
                SmallSet::One(BindingAlt {
                    target: BindingTarget::OwnSlot,
                    origin: None,
                    writable: true,
                }),
                Coverage::Complete,
                Vec::new(),
            ),
            BindingEdit::Link {
                targets,
                writable,
                coverage,
                origin,
                routes,
            } => (
                SmallSet::from_iter(targets.as_slice().iter().copied().map(|source| BindingAlt {
                    target: BindingTarget::Link(source),
                    origin,
                    writable,
                })),
                if routes
                    .as_ref()
                    .is_some_and(|addresses| addresses.coverage == Coverage::Partial)
                {
                    Coverage::Partial
                } else {
                    coverage
                },
                routes.map_or_else(Vec::new, AddressSet::into_retained_routes),
            ),
            BindingEdit::Projected {
                addresses,
                writable,
                origin,
            } => (
                SmallSet::from_iter(addresses.cells().iter().copied().map(|cell| BindingAlt {
                    target: match cell {
                        CellId::Projected(holder, key) => BindingTarget::Projected(holder, key),
                        CellId::Slot(_) => {
                            unreachable!("projected bindings capture projected cells")
                        }
                    },
                    origin,
                    writable,
                })),
                addresses.coverage,
                addresses.into_retained_routes(),
            ),
        };
        state.publish_captured_binding(self.target, alts, coverage, routes, replacement, self.roots)
    }
}

fn remap_origin(origin: &mut Option<Origin>, retirement: AllocationRetirement) {
    if let Some(origin) = origin {
        origin.wrapper = retirement.remap_wrapper(origin.wrapper);
        origin.owner = origin.owner.map(|owner| retirement.remap_wrapper(owner));
    }
}

impl CapturedEdit {
    fn names_wrapper(&self, wrapper: WrapperId) -> bool {
        wrapper.age == WrapperAge::Current
            && match self {
                Self::Cell(store) => store.captures_slot(wrapper.local),
                Self::NamedCell(cell) => cell.store.captures_slot(wrapper.local),
                _ => false,
            }
    }

    fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        match self {
            Self::Cell(store) => store.remap(state, retirement),
            Self::NamedCell(edit) => edit.store.remap(state, retirement),
            Self::OrderedScalar(stream) => stream.remap(state, retirement),
            Self::NamedOrderedScalar(stream) => stream.scalar.remap(state, retirement),
            Self::OrderedFresh(stream) => stream.remap(state, retirement),
            Self::RouteCell { holders, value, .. } => {
                let mut changed = false;
                for holder in holders.iter_mut() {
                    let previous = *holder;
                    retirement.remap_id(state, holder);
                    changed |= *holder != previous;
                }
                if changed {
                    holders.sort_unstable();
                    holders.dedup();
                }
                value.remap(state, retirement);
            }
            Self::Family {
                receivers, members, ..
            }
            | Self::RouteFamily {
                receivers, members, ..
            } => {
                for receiver in receivers {
                    retirement.remap_id(state, receiver);
                }
                for member in members {
                    member.value.remap(state, retirement);
                }
            }
        }
    }

    fn apply(
        mut edit: Cow<'_, Self>,
        state: &mut BorrowState,
        possible: bool,
    ) -> PublicationCarriers {
        let owned = matches!(&edit, Cow::Owned(_));
        if let Cow::Owned(Self::Family { receivers, .. } | Self::RouteFamily { receivers, .. }) =
            &mut edit
        {
            receivers.sort_unstable();
            receivers.dedup();
        }
        match edit.as_ref() {
            Self::OrderedScalar(stream) => stream.apply(state, possible),
            Self::NamedOrderedScalar(stream) => stream.scalar.apply(state, possible),
            Self::OrderedFresh(stream) => stream.apply(state, possible),
            Self::RouteCell {
                holders,
                key,
                value,
                distinct_occurrence,
            } => {
                let mut receipt = PublicationCarriers::default();
                for &holder in holders {
                    receipt.append(state.record_constructed_value(
                        holder,
                        *key,
                        value,
                        *distinct_occurrence,
                    ));
                }
                receipt
            }
            Self::RouteFamily {
                receivers,
                key,
                members,
            } => state.publish_route_family_initialisation(receivers, *key, members),
            Self::Cell(store) if !possible => state.publish_store(store),
            Self::Cell(_) => {
                let Self::Cell(store) = edit.into_owned() else {
                    unreachable!()
                };
                state.publish_store(&store.without_kill())
            }
            Self::NamedCell(cell) if !possible => state.publish_store(&cell.store),
            Self::NamedCell(_) => {
                let Self::NamedCell(named) = edit.into_owned() else {
                    unreachable!()
                };
                state.publish_store(&named.store.without_kill())
            }
            Self::Family {
                receivers,
                coverage,
                key,
                replace,
                members,
            } => {
                let mut canonical;
                let receivers = if !owned && receivers.windows(2).any(|pair| pair[0] >= pair[1]) {
                    canonical = receivers.clone();
                    canonical.sort_unstable();
                    canonical.dedup();
                    &canonical
                } else {
                    receivers
                };
                state.publish_family_members(
                    receivers,
                    if possible {
                        Coverage::Partial
                    } else {
                        *coverage
                    },
                    *key,
                    *replace,
                    members,
                )
            }
        }
    }
}

impl CapturedResult {
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn remap(
        &mut self,
        state: &BorrowState,
        retirement: AllocationRetirement,
    ) {
        self.value.remap(state, retirement);
        match &mut self.derivation {
            Some(CapturedDerivation::Wrapper(wrapper))
                if retirement.remap_wrapper(*wrapper) != *wrapper =>
            {
                self.derivation = None;
            }
            Some(CapturedDerivation::Roots(roots)) => {
                let retired = roots
                    .iter_ones()
                    .find(|&root| retirement.retires_local(root));
                if let Some(root) = retired {
                    roots.remove(root);
                }
            }
            _ => {}
        }
    }
}

impl CapturedPost {
    fn exact_write_footprints<'a, F: CollisionFootprint + 'a>(
        &'a self,
    ) -> impl Iterator<Item = F> + 'a {
        Self::edit_footprints::<F>(&self.edits)
    }

    fn edit_footprints<F: CollisionFootprint>(edits: &[CapturedEdit]) -> impl Iterator<Item = F> {
        let unordered = edits.iter().filter_map(|edit| {
            let (address, named) = match edit {
                CapturedEdit::Cell(store) => (store.captured_address()?.clone(), None),
                CapturedEdit::NamedCell(cell) => {
                    (cell.store.captured_address()?.clone(), Some(&cell.named))
                }
                CapturedEdit::Family {
                    receivers,
                    key,
                    coverage,
                    ..
                } => (
                    AddressSet::from_cells(
                        receivers
                            .iter()
                            .map(|&holder| CellId::Projected(holder, *key)),
                        *coverage,
                    ),
                    None,
                ),
                _ => return None,
            };
            Some(F::projected(address, named, false))
        });
        let ordered = edits.iter().flat_map(|edit| {
            let (scalar, named, fresh) = match edit {
                CapturedEdit::OrderedScalar(stream) => (stream.steps.as_slice(), &[][..], &[][..]),
                CapturedEdit::NamedOrderedScalar(stream) => (
                    stream.scalar.steps.as_slice(),
                    stream.named.as_ref(),
                    &[][..],
                ),
                CapturedEdit::OrderedFresh(stream) => (&[][..], &[][..], stream.steps.as_slice()),
                _ => (&[][..], &[][..], &[][..]),
            };
            scalar
                .iter()
                .enumerate()
                .map(move |(position, step)| {
                    F::projected(
                        step.address.clone(),
                        named.get(position).and_then(Option::as_ref),
                        false,
                    )
                })
                .chain(
                    fresh
                        .iter()
                        .map(|step| F::projected(step.address.clone(), step.named.as_ref(), true)),
                )
        });
        unordered.chain(ordered)
    }

    fn suffix_write_footprints<'a, F: CollisionFootprint + 'a>(
        &'a self,
    ) -> impl Iterator<Item = F> + 'a {
        let suffix = self.uncertainty.as_ref();
        let edits = suffix
            .into_iter()
            .flat_map(|suffix| Self::edit_footprints::<F>(&suffix.edits));
        let reach = suffix
            .into_iter()
            .flat_map(|suffix| &suffix.reaches)
            .flat_map(|reach| {
                reach.roots.iter().map(|root| {
                    let direct = reach.region() != typed::ReachKind::Referent;
                    let deep = reach.region() != typed::ReachKind::Cell;
                    let mut access = AccessFootprint::cells(
                        root.address
                            .as_ref()
                            .filter(|_| direct)
                            .cloned()
                            .unwrap_or_else(|| AddressSet::from_cells([], Coverage::Complete)),
                        if deep {
                            PlaceUse::Mutate { deep }
                        } else {
                            PlaceUse::Replace
                        },
                    );
                    if deep && !root.value.is_empty() {
                        access.content = Some(ResolvedPlace::from_capture(&root.value));
                    }
                    access
                })
            });
        let direct_suffix = suffix
            .into_iter()
            .flat_map(|suffix| &suffix.reaches)
            .filter(|reach| !reach.initialises_retained_family())
            .flat_map(|reach| {
                reach
                    .location()
                    .map(|(_, address)| AccessFootprint::cells(address.clone(), PlaceUse::Replace))
            });
        let prefix_reachable = suffix
            .filter(|suffix| {
                suffix
                    .reaches
                    .iter()
                    .any(|reach| reach.region() != typed::ReachKind::Cell)
            })
            .into_iter()
            .flat_map(|_| {
                self.edits.iter().flat_map(|edit| {
                    let (cell, members) = match edit {
                        CapturedEdit::Cell(store) => (store.captured_value(), &[][..]),
                        CapturedEdit::NamedCell(cell) => (cell.store.captured_value(), &[][..]),
                        CapturedEdit::RouteCell { value, .. } => (Some(value), &[][..]),
                        CapturedEdit::OrderedScalar(_)
                        | CapturedEdit::NamedOrderedScalar(_)
                        | CapturedEdit::OrderedFresh(_) => (None, &[][..]),
                        CapturedEdit::Family { members, .. }
                        | CapturedEdit::RouteFamily { members, .. } => (None, members.as_slice()),
                    };
                    cell.into_iter()
                        .chain(members.iter().map(|member| &member.value))
                })
            })
            .filter(|value| !value.values.is_empty())
            .map(|value| {
                let mut footprint = AccessFootprint::cells(
                    AddressSet::from_cells([], Coverage::Complete),
                    PlaceUse::Mutate { deep: true },
                );
                footprint.content = Some(ResolvedPlace::from_capture(value));
                footprint
            });
        edits.chain(
            reach
                .chain(direct_suffix)
                .chain(prefix_reachable)
                .map(F::from),
        )
    }

    fn weaken_collisions_for<F: CollisionFootprint>(&mut self, state: &BorrowState) {
        if self.has_collisions::<F>(state) {
            self.weaken_writes();
        }
    }

    fn has_duplicate_bindings(&self) -> bool {
        if self.bindings.len() < 2 {
            return false;
        }
        let mut bindings = FxHashSet::default();
        self.bindings
            .iter()
            .any(|binding| !bindings.insert(binding.target))
    }

    fn has_collisions<F: CollisionFootprint>(&self, state: &BorrowState) -> bool {
        if self.has_duplicate_bindings() {
            return true;
        }
        if self.edits.len() < 2 {
            return false;
        }
        let writes: InlineVec<_> = self
            .exact_write_footprints::<F>()
            .map(|write| (0, write))
            .collect();
        has_write_collision(state, &writes)
    }

    fn weaken_writes(&mut self) {
        for binding in &mut self.bindings {
            binding.replace = Replacement::May;
        }
        for edit in &mut self.edits {
            match edit {
                CapturedEdit::Cell(store) => store.weaken(),
                CapturedEdit::NamedCell(cell) => cell.store.weaken(),
                CapturedEdit::Family {
                    coverage, members, ..
                } => {
                    *coverage = Coverage::Partial;
                    for member in members {
                        member.at_most_once = false;
                    }
                }
                CapturedEdit::RouteCell { .. } | CapturedEdit::RouteFamily { .. } => {}
                CapturedEdit::OrderedScalar(stream) => stream.replace = Replacement::May,
                CapturedEdit::NamedOrderedScalar(stream) => {
                    stream.scalar.replace = Replacement::May
                }
                CapturedEdit::OrderedFresh(stream) => stream.replace = Replacement::May,
            }
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn names_current_allocation(
        &self,
        state: &BorrowState,
        local: usize,
    ) -> bool {
        let names = |id| state.is_current_allocation_of(id, local);
        self.results.iter().any(|result| {
            result
                .roots
                .as_ref()
                .is_some_and(|roots| roots.contains(local))
                || result.value.names_allocation(&names)
        }) || self.edits.iter().any(|edit| match edit {
            CapturedEdit::Cell(store) => store.captures_current(local, &names),
            CapturedEdit::NamedCell(cell) => cell.store.captures_current(local, &names),
            CapturedEdit::OrderedScalar(stream) => stream
                .steps
                .iter()
                .any(|step| step.address.captures_current(local, names)),
            CapturedEdit::NamedOrderedScalar(stream) => stream
                .scalar
                .steps
                .iter()
                .any(|step| step.address.captures_current(local, names)),
            CapturedEdit::OrderedFresh(stream) => stream
                .steps
                .iter()
                .any(|step| step.address.captures_current(local, names)),
            _ => false,
        })
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn names_wrapper(
        &self,
        wrapper: WrapperId,
    ) -> bool {
        self.bindings
            .iter()
            .any(|binding| binding.names_wrapper(wrapper))
            || self.edits.iter().any(|edit| edit.names_wrapper(wrapper))
            || self.uncertainty.as_ref().is_some_and(|unknown| {
                unknown
                    .bindings
                    .iter()
                    .any(|binding| binding.names_wrapper(wrapper))
                    || unknown.edits.iter().any(|edit| edit.names_wrapper(wrapper))
                    || unknown.reaches.iter().any(|reach| {
                        reach.derivation() == Some(wrapper)
                            || reach.roots.iter().any(|root| {
                                root.wrappers.as_slice().contains(&wrapper)
                                    || root.address.as_ref().is_some_and(|address| {
                                        address.cells().contains(&CellId::Slot(wrapper))
                                    })
                            })
                            || reach.location().is_some_and(|(_, address)| {
                                address.cells().contains(&CellId::Slot(wrapper))
                            })
                    })
            })
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn remap(
        &mut self,
        state: &BorrowState,
        retirement: AllocationRetirement,
    ) {
        for binding in &mut self.bindings {
            binding.remap(state, retirement);
        }
        for edit in &mut self.edits {
            edit.remap(state, retirement);
        }
        for result in &mut self.results {
            result.remap(state, retirement);
        }
        if let Some(unknown) = &mut self.uncertainty {
            for binding in &mut unknown.bindings {
                binding.remap(state, retirement);
            }
            for edit in &mut unknown.edits {
                edit.remap(state, retirement);
            }
            for result in &mut unknown.results {
                result.remap(state, retirement);
            }
            for reach in &mut unknown.reaches {
                for root in &mut reach.roots {
                    if let Some(address) = &mut root.address {
                        address.remap_allocations(state, retirement);
                    }
                    root.value.remap(state, retirement);
                }
                for value in reach.sources.values.values_mut() {
                    value.remap(state, retirement);
                }
                remap_dependencies(&mut reach.sources.dependencies, |mut id| {
                    retirement.remap_id(state, &mut id);
                    id
                });
                super::super::state::remap_dependency_cells(
                    &mut reach.sources.dependencies,
                    |cell| cell.remap(|slot| retirement.remap_wrapper(slot), |id| id),
                );
                reach.remap_derivation(retirement);
                if let Some((_, address)) = reach.location_mut() {
                    address.remap_allocations(state, retirement);
                }
            }
        }
    }

    #[cfg(test)]
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn apply(
        self,
        state: &mut BorrowState,
        mutable: &[bool],
        order: OrderKey,
    ) -> Result<(Vec<CapturedResult>, PublicationCarriers), InfrastructureFailure> {
        Self::apply_post(Cow::Owned(self), state, mutable, order)
    }

    fn apply_post(
        post: Cow<'_, Self>,
        state: &mut BorrowState,
        mutable: &[bool],
        order: OrderKey,
    ) -> Result<(Vec<CapturedResult>, PublicationCarriers), InfrastructureFailure> {
        if post.bindings.is_empty()
            && post.edits.is_empty()
            && post.uncertainty.is_none()
            && post.result_views.is_none()
        {
            let results = match post {
                Cow::Owned(post) => post.results,
                Cow::Borrowed(post) => post.results.clone(),
            };
            return Ok((results, PublicationCarriers::default()));
        }
        let prefix = Self::apply_prefix(post, state);
        let targets = prefix.writable_targets(state, mutable)?;
        Ok(prefix.finish(targets, state, mutable, order))
    }

    fn apply_prefix<'a>(post: Cow<'a, Self>, state: &mut BorrowState) -> PostPrefix<'a> {
        let (bindings, edits, results, uncertainty, result_views) = match post {
            Cow::Owned(post) => (
                Cow::Owned(post.bindings),
                Cow::Owned(post.edits),
                post.results,
                post.uncertainty.map(|unknown| Cow::Owned(*unknown)),
                post.result_views.map(Cow::Owned),
            ),
            Cow::Borrowed(post) => (
                Cow::Borrowed(post.bindings.as_slice()),
                Cow::Borrowed(post.edits.as_slice()),
                post.results.clone(),
                post.uncertainty.as_deref().map(Cow::Borrowed),
                post.result_views.as_ref().map(Cow::Borrowed),
            ),
        };
        let mut receipt = PublicationCarriers::default();
        let links = SmallSet::from_iter(bindings.iter().filter_map(|binding| {
            (binding.replace == Replacement::Must
                && matches!(&binding.update, BindingEdit::Link { .. }))
            .then_some(binding.target)
        }));
        for edit in capture_rows(bindings) {
            let replacement = edit.replace;
            receipt.append(edit.into_owned().apply(state, replacement));
        }
        for &wrapper in links.as_slice() {
            state.refresh_captured_link_derivation(wrapper);
        }
        for edit in capture_rows(edits) {
            receipt.append(CapturedEdit::apply(edit, state, false));
        }
        PostPrefix {
            results,
            uncertainty,
            result_views,
            receipt,
        }
    }
}

struct PostPrefix<'a> {
    results: Vec<CapturedResult>,
    uncertainty: Option<Cow<'a, CapturedUncertainty>>,
    result_views: Option<Cow<'a, CorrelatedResultViews>>,
    receipt: PublicationCarriers,
}

type WritableTargets = InlineVec<FxHashMap<TypeId, Vec<CellId>>>;

impl PostPrefix<'_> {
    fn writable_targets(
        &self,
        state: &BorrowState,
        mutable: &[bool],
    ) -> Result<WritableTargets, InfrastructureFailure> {
        self.uncertainty
            .iter()
            .flat_map(|suffix| &suffix.reaches)
            .map(|reach| reach.writable_targets(state, mutable))
            .collect()
    }

    fn finish(
        self,
        targets: WritableTargets,
        state: &mut BorrowState,
        mutable: &[bool],
        order: OrderKey,
    ) -> (Vec<CapturedResult>, PublicationCarriers) {
        let Self {
            mut results,
            uncertainty,
            result_views,
            mut receipt,
        } = self;
        if let Some(unknown) = uncertainty {
            // Unknown suffixes operate on the prefix's state, and cannot
            // establish a definite replacement of their own.
            let (bindings, edits, mut suffix_results, reaches) = match unknown {
                Cow::Owned(unknown) => (
                    Cow::Owned(unknown.bindings),
                    Cow::Owned(unknown.edits),
                    unknown.results,
                    Cow::Owned(unknown.reaches),
                ),
                Cow::Borrowed(unknown) => (
                    Cow::Borrowed(unknown.bindings.as_slice()),
                    Cow::Borrowed(unknown.edits.as_slice()),
                    unknown.results.clone(),
                    Cow::Borrowed(unknown.reaches.as_slice()),
                ),
            };
            for edit in capture_rows(bindings) {
                receipt.append(edit.into_owned().apply(state, Replacement::May));
            }
            for edit in capture_rows(edits) {
                receipt.append(CapturedEdit::apply(edit, state, true));
            }
            for (reach, targets) in reaches.iter().zip(targets) {
                let (suffix_receipt, bounded_result) = reach.apply(targets, state, order);
                receipt.append(suffix_receipt);
                suffix_results.extend(bounded_result);
            }
            for suffix in suffix_results {
                if let Some(result) = results.iter_mut().find(|result| result.slot == suffix.slot) {
                    merge_capture(&mut result.value, suffix.value);
                    canonicalise_capture(&mut result.value);
                    if result.derivation != suffix.derivation {
                        result.derivation = None;
                    }
                } else {
                    results.push(suffix);
                }
            }
            results.sort_unstable_by_key(|result| result.slot);
        }
        if let Some(views) = result_views {
            views.install(state, mutable, order, &mut results);
        }
        (results, receipt)
    }
}

fn capture_rows<T: Clone>(rows: Cow<'_, [T]>) -> impl Iterator<Item = Cow<'_, T>> {
    let (borrowed, owned) = match rows {
        Cow::Borrowed(rows) => (rows, Vec::new()),
        Cow::Owned(rows) => (&[][..], rows),
    };
    borrowed
        .iter()
        .map(Cow::Borrowed)
        .chain(owned.into_iter().map(Cow::Owned))
}

pub(super) fn union_optional_roots(target: &mut Option<RootSet>, source: Option<RootSet>) {
    if let Some(source) = source {
        match target {
            Some(target) => {
                target.union_with(&source);
            }
            None => *target = Some(source),
        }
    }
}
